mod accounts;
mod acp;
mod catalog;
pub mod cli_identity;
pub mod cli_proxy;
mod discovery;
mod keys;
mod output;
mod request;
mod upstream;

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bytes::Bytes;
use futures_util::StreamExt;
use output::Output;
use request::Protocol;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    convert::Infallible,
    env,
    error::Error,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
};
use uuid::Uuid;

const MESSAGES_PATH: &str = "/v1/messages";
const RESPONSES_PATH: &str = "/v1/responses";
const MODELS_PATH: &str = "/v1/models";
const ANTHROPIC_VERSION: &str = "2023-06-01";

struct Service {
    client: reqwest::Client,
    upstream: reqwest::Url,
    accounts: Mutex<accounts::Pool>,
    model: String,
    catalog: Mutex<catalog::Catalog>,
    instance: String,
    addr: SocketAddr,
    permits: Arc<Semaphore>,
    capacity: usize,
    drain: watch::Sender<bool>,
    metrics: Mutex<Metrics>,
    keys: Mutex<keys::Store>,
}
type Shared = Arc<Service>;

#[derive(Default)]
struct Metrics {
    recent: VecDeque<Value>,
    completed: u64,
    failed: u64,
    cancelled: u64,
    input_tokens: u64,
    output_tokens: u64,
    input_reports: u64,
    output_reports: u64,
    credits: Option<f64>,
    credit_reports: u64,
}

enum Outcome {
    Cancelled,
    Completed,
    Failed(&'static str),
}

impl Outcome {
    fn stream_failure(error: &str) -> Self {
        // Only expose stable categories to the admin API, never upstream error text.
        let reason = match error {
            "upstream idle timeout" | "Kiro CLI timeout" => "timeout",
            "Kiro CLI authentication required; run kiro-cli login" => "upstream_auth",
            "Kiro CLI tool use and client operations are disabled" => "tool_denied",
            "Kiro CLI connection interrupted" => "interrupted",
            "upstream connection interrupted"
            | "truncated upstream frame"
            | "upstream closed without a stop reason" => "interrupted",
            _ => "protocol",
        };
        Self::Failed(reason)
    }
}

struct Active {
    service: Shared,
    _permit: OwnedSemaphorePermit,
    start: Instant,
    output: Output,
    upstream_model: String,
    account: accounts::Selection,
    outcome: Outcome,
    key: keys::Identity,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.service
            .accounts
            .lock()
            .unwrap()
            .finish(&self.account, &self.outcome);
        let mut metrics = self.service.metrics.lock().unwrap();
        let (outcome, failure_reason) = match self.outcome {
            Outcome::Completed => {
                metrics.completed += 1;
                ("completed", None)
            }
            Outcome::Failed(reason) => {
                metrics.failed += 1;
                ("failed", Some(reason))
            }
            Outcome::Cancelled => {
                metrics.cancelled += 1;
                ("cancelled", None)
            }
        };
        let protocol = match self.output.protocol {
            Protocol::Messages => "messages",
            Protocol::Responses => "responses",
        };
        let (input, output) = self.output.token_usage();
        if let Some(n) = input {
            metrics.input_reports += 1;
            metrics.input_tokens = metrics.input_tokens.saturating_add(n);
        }
        if let Some(n) = output {
            metrics.output_reports += 1;
            metrics.output_tokens = metrics.output_tokens.saturating_add(n);
        }
        if let Some(credits) = self.output.credits {
            metrics.credit_reports += 1;
            *metrics.credits.get_or_insert(0.0) += credits;
        }
        if metrics.recent.len() == 100 {
            metrics.recent.pop_back();
        }
        metrics.recent.push_front(json!({
            "id": Uuid::new_v4().to_string(), "model": self.output.model, "upstream_model": self.upstream_model, "protocol": protocol,
            "finished_at_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            "duration_ms": self.start.elapsed().as_millis() as u64, "outcome": outcome,
            "failure_reason": failure_reason, "credits": self.output.credits,
            "account_id": self.account.id, "account_name": self.account.name,
            "key_id": self.key.id, "key_name": self.key.name,
            "input_tokens": input, "output_tokens": output
        }));
    }
}

fn error_response(p: Protocol, status: StatusCode, msg: &str) -> Response {
    let code = match status.as_u16() {
        400 | 422 => "invalid_request_error",
        401 => "authentication_error",
        429 => "rate_limit_error",
        _ => "api_error",
    };
    let err = json!({"type":code,"message":msg});
    let body = if p == Protocol::Messages {
        json!({"type":"error","error":err})
    } else {
        json!({"error":err})
    };
    (status, Json(body)).into_response()
}
#[derive(Clone)]
enum Auth {
    Admin(Arc<str>),
    Client(Shared),
}

async fn authenticate(State(auth): State<Auth>, mut req: Request, next: Next) -> Response {
    let headers = req.headers();
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let authorized = match auth {
        Auth::Admin(key) => bearer.is_some_and(|s| bool::from(s.as_bytes().ct_eq(key.as_bytes()))),
        Auth::Client(s) => {
            let token = bearer.or_else(|| headers.get("x-api-key").and_then(|h| h.to_str().ok()));
            let key = token.and_then(|t| s.keys.lock().unwrap().authenticate(t));
            if let Some(key) = key {
                req.extensions_mut().insert(key);
                true
            } else {
                false
            }
        }
    };
    if !authorized {
        let protocol = if req.uri().path() == MESSAGES_PATH {
            Protocol::Messages
        } else {
            Protocol::Responses
        };
        return error_response(protocol, StatusCode::UNAUTHORIZED, "invalid access token");
    }
    next.run(req).await
}
fn wire(value: Value) -> Result<Bytes, Infallible> {
    Ok(format!(
        "event: {}\ndata: {}\n\n",
        value["type"].as_str().unwrap(),
        value
    )
    .into())
}
fn validate(p: Protocol, req: &Value) -> Result<bool, std::borrow::Cow<'static, str>> {
    for key in req.as_object().ok_or("expected object")?.keys() {
        let supported = match p {
            Protocol::Messages => matches!(
                key.as_str(),
                "model" | "stream" | "messages" | "system" | "tools" | "max_tokens" | "metadata"
            ),
            Protocol::Responses => matches!(
                key.as_str(),
                "model"
                    | "stream"
                    | "input"
                    | "instructions"
                    | "tools"
                    | "store"
                    | "metadata"
                    | "max_output_tokens"
            ),
        };
        if !supported {
            return Err(format!("unsupported request field: {key}").into());
        }
    }
    if req.get("store").is_some_and(|v| v != false) {
        return Err("only stateless requests with store=false are supported".into());
    }
    if p == Protocol::Messages && req["max_tokens"].as_u64().is_none_or(|v| v == 0) {
        return Err("max_tokens must be a positive integer".into());
    }
    if req
        .get("max_output_tokens")
        .is_some_and(|v| v.as_u64().is_none_or(|n| n == 0))
    {
        return Err("invalid max_output_tokens".into());
    }
    req.get("stream")
        .map(|v| v.as_bool().ok_or("invalid stream flag".into()))
        .unwrap_or(Ok(false))
}
async fn generate(s: Shared, p: Protocol, mut request: Request) -> Response {
    let Some(key) = request.extensions_mut().remove::<keys::Identity>() else {
        return error_response(p, StatusCode::UNAUTHORIZED, "invalid access token");
    };
    let permit = match s.permits.clone().try_acquire_owned() {
        Ok(v) => v,
        Err(_) => {
            return if s.permits.is_closed() {
                error_response(p, StatusCode::SERVICE_UNAVAILABLE, "service is draining")
            } else {
                error_response(p, StatusCode::TOO_MANY_REQUESTS, "capacity reached")
            };
        }
    };
    let req = match tokio::time::timeout(
        Duration::from_secs(30),
        Json::<Value>::from_request(request, &s),
    )
    .await
    {
        Ok(Ok(Json(value))) => value,
        Ok(Err(err)) => {
            return error_response(
                p,
                err.status(),
                "expected a JSON object within the request size limit",
            );
        }
        Err(_) => return error_response(p, StatusCode::REQUEST_TIMEOUT, "request body timeout"),
    };
    let model = req["model"].as_str().unwrap_or_default();
    let Some(target) = s.catalog.lock().unwrap().entries().get(model).cloned() else {
        return error_response(p, StatusCode::BAD_REQUEST, "unknown model");
    };
    let stream = match validate(p, &req) {
        Ok(v) => v,
        Err(e) => return error_response(p, StatusCode::BAD_REQUEST, &e),
    };
    let mut payload = match request::payload(p, &req, &target) {
        Ok(v) => v,
        Err(e) => return error_response(p, StatusCode::BAD_REQUEST, e),
    };
    if let Some(limit) = req["max_tokens"]
        .as_u64()
        .or(req["max_output_tokens"].as_u64())
    {
        payload["inferenceConfig"] = json!({"maxTokens":limit});
    }
    // A key may have been disabled or revoked while we waited for the body.
    if !s.keys.lock().unwrap().enabled(&key) {
        return error_response(p, StatusCode::UNAUTHORIZED, "invalid access token");
    }
    let account = match s.accounts.lock().unwrap().acquire() {
        Ok(account) => account,
        Err(message) => return error_response(p, StatusCode::SERVICE_UNAVAILABLE, message),
    };
    if let Some(profile) = &account.credentials.profile {
        payload["profileArn"] = profile.as_str().into();
    }
    let mut active = Active {
        _permit: permit,
        output: Output::new(p, model.to_owned()),
        upstream_model: target,
        account,
        service: s.clone(),
        start: Instant::now(),
        outcome: Outcome::Cancelled,
        key,
    };
    s.keys.lock().unwrap().record(&active.key);
    let send = s
        .client
        .post(s.upstream.clone())
        .bearer_auth(&active.account.credentials.token)
        .header(
            "x-amz-target",
            "AmazonCodeWhispererStreamingService.GenerateAssistantResponse",
        )
        .header("content-type", "application/x-amz-json-1.0")
        .header("accept", "application/vnd.amazon.eventstream")
        .json(&payload)
        .send();
    let response = match tokio::time::timeout(Duration::from_secs(30), send).await {
        Ok(Ok(r)) if r.status().is_success() => r,
        Ok(Ok(r)) => {
            active.outcome = Outcome::Failed(match r.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => "upstream_auth",
                StatusCode::TOO_MANY_REQUESTS => "rate_limited",
                StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => "timeout",
                status if status.is_server_error() => "unavailable",
                _ => "rejected",
            });
            let code = if r.status() == StatusCode::TOO_MANY_REQUESTS {
                r.status()
            } else {
                StatusCode::BAD_GATEWAY
            };
            let mut resp = error_response(p, code, "upstream rejected request");
            if code == StatusCode::TOO_MANY_REQUESTS
                && let Some(value) = r.headers().get(header::RETRY_AFTER)
            {
                resp.headers_mut()
                    .insert(header::RETRY_AFTER, value.clone());
            }
            return resp;
        }
        Ok(Err(err)) => {
            active.outcome = Outcome::Failed(if err.is_timeout() {
                "timeout"
            } else {
                "unavailable"
            });
            return error_response(p, StatusCode::BAD_GATEWAY, "upstream unavailable");
        }
        Err(_) => {
            active.outcome = Outcome::Failed("timeout");
            return error_response(p, StatusCode::GATEWAY_TIMEOUT, "upstream header timeout");
        }
    };
    deliver(active, stream, upstream::events(response)).await
}

// Keep the outward SSE sequence, errors and JSON envelopes identical across transports.
trait Turn: Send + 'static {
    fn parts(&mut self) -> (&mut Output, &mut Outcome);
}

impl Turn for Active {
    fn parts(&mut self) -> (&mut Output, &mut Outcome) {
        (&mut self.output, &mut self.outcome)
    }
}

async fn deliver(
    mut active: impl Turn,
    stream: bool,
    events: impl futures_util::Stream<Item = request::Checked<upstream::Event>> + Send + 'static,
) -> Response {
    let mut events = Box::pin(events);
    if stream {
        let body = async_stream::stream! {
            let mut active = active;
            let (output, outcome) = active.parts();
            let start = output.start();
            yield wire(output.number(start));
            while let Some(event) = events.next().await {
                let batch = event.and_then(|event| output.accept(event));
                match batch {
                    Ok(batch) => for value in batch {
                        yield wire(output.number(value));
                    },
                    Err(error) => {
                        *outcome = Outcome::stream_failure(error);
                        let failure = output.failed(error);
                        yield wire(output.number(failure));
                        return;
                    }
                }
            }
            match output.finish() {
                Ok((batch, _)) => {
                    *outcome = Outcome::Completed;
                    for value in batch { yield wire(output.number(value)); }
                }
                Err(error) => {
                    *outcome = Outcome::stream_failure(error);
                    let failure = output.failed(error);
                    yield wire(output.number(failure));
                }
            }
        };
        return (
            [
                (header::CONTENT_TYPE, "text/event-stream"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            Body::from_stream(body),
        )
            .into_response();
    }
    let (output, outcome) = active.parts();
    while let Some(event) = events.next().await {
        let batch = event.and_then(|e| output.accept(e));
        if let Err(e) = batch {
            *outcome = Outcome::stream_failure(e);
            return error_response(output.protocol, StatusCode::BAD_GATEWAY, e);
        }
    }
    match output.finish() {
        Ok((_, body)) => {
            *outcome = Outcome::Completed;
            Json(body).into_response()
        }
        Err(e) => {
            *outcome = Outcome::stream_failure(e);
            error_response(output.protocol, StatusCode::BAD_GATEWAY, e)
        }
    }
}

fn check_message_headers(headers: &HeaderMap) -> Result<(), String> {
    if !headers
        .get("anthropic-version")
        .is_some_and(|v| v == ANTHROPIC_VERSION)
    {
        return Err(format!("expected anthropic-version {ANTHROPIC_VERSION}"));
    }
    if headers.contains_key("anthropic-beta") {
        return Err("beta features are not yet supported".into());
    }
    Ok(())
}

async fn messages(State(s): State<Shared>, req: Request) -> Response {
    if let Err(message) = check_message_headers(req.headers()) {
        return error_response(Protocol::Messages, StatusCode::BAD_REQUEST, &message);
    }
    generate(s, Protocol::Messages, req).await
}
async fn responses(State(s): State<Shared>, req: Request) -> Response {
    generate(s, Protocol::Responses, req).await
}

fn model_list<'a>(ids: impl IntoIterator<Item = &'a String>, owner: &str) -> Json<Value> {
    let data: Vec<_> = ids
        .into_iter()
        .map(|id| {
            json!({
                "id":id,"type":"model","display_name":id,"object":"model","created":0,
                "created_at":"1970-01-01T00:00:00Z","owned_by":owner
            })
        })
        .collect();
    Json(
        json!({"object":"list","first_id":data.first().map(|m| &m["id"]),
        "last_id":data.last().map(|m| &m["id"]),"data":data,"has_more":false}),
    )
}

async fn models(State(s): State<Shared>) -> Json<Value> {
    let catalog = s.catalog.lock().unwrap();
    model_list(catalog.entries().keys(), "kiro")
}

async fn model_details(State(s): State<Shared>) -> Json<Value> {
    let credentials = s.accounts.lock().unwrap().model_credentials();
    let details = match credentials {
        Some(credentials) => {
            catalog::upstream_model_details(
                &s.client,
                &s.upstream,
                &credentials.token,
                credentials.profile.as_deref(),
            )
            .await
        }
        None => Err("没有可用的调度账户"),
    };
    Json(json!({
        "instance_id": s.instance, "model_actions": true, "default_model": s.model,
        "mappings": s.catalog.lock().unwrap().entries(),
        "details": details.as_ref().ok(), "catalog_error": details.as_ref().err()
    }))
}

async fn set_model(State(s): State<Shared>, Json(req): Json<Value>) -> Response {
    let (Some(alias), Some(target)) = (req["alias"].as_str(), req["target"].as_str()) else {
        return (StatusCode::BAD_REQUEST, "请填写模型 ID").into_response();
    };
    if !req["instance_id"].is_null() && req["instance_id"] != s.instance {
        return (StatusCode::CONFLICT, "网关实例已切换").into_response();
    }
    if s.permits.is_closed() {
        return (StatusCode::SERVICE_UNAVAILABLE, "网关正在停止").into_response();
    }
    let flag = |name: &str| req.get(name).map_or(Some(false), Value::as_bool);
    let change = match (flag("create_only"), flag("remove")) {
        (Some(false), Some(false)) => catalog::Change::Save,
        (Some(true), Some(false)) => catalog::Change::Enable,
        (Some(false), Some(true)) => catalog::Change::Disable,
        _ => return (StatusCode::BAD_REQUEST, "模型操作无效").into_response(),
    };
    if change != catalog::Change::Save && req["instance_id"].is_null() {
        return (StatusCode::BAD_REQUEST, "缺少网关实例信息").into_response();
    }
    let alias = alias.to_owned();
    let target = target.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let mut catalog = s.catalog.lock().unwrap();
        catalog.update(change, &alias, &target)?;
        Ok::<_, std::io::Error>(json!({"saved":true, "mappings":catalog.entries()}))
    })
    .await;
    match result {
        Ok(Ok(snapshot)) => Json(snapshot).into_response(),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            (StatusCode::CONFLICT, "模型映射已更改，请刷新后重试").into_response()
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidInput => {
            (StatusCode::BAD_REQUEST, e.to_string()).into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "保存模型配置失败").into_response(),
    }
}
async fn status(State(s): State<Shared>) -> Json<Value> {
    Json(
        json!({"api_version":1,"instance_id":s.instance,"state":if s.permits.is_closed(){"draining"}else{"ready"},
        "active_requests":s.capacity-s.permits.available_permits(),"data_url":format!("http://{}",s.addr),
        "model":s.model, "model_actions":true, "model_mappings":s.catalog.lock().unwrap().entries(), "config_revision":1,"upstream_check":{"outcome":"unchecked"}}),
    )
}
fn drain_service(s: &Service) {
    s.permits.close();
    s.drain.send_replace(true);
}
async fn drain(State(s): State<Shared>) -> impl IntoResponse {
    drain_service(&s);
    (StatusCode::ACCEPTED, status(State(s)).await)
}
async fn requests(
    State(s): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, usize>>,
) -> Json<Value> {
    Json(
        json!({"requests":s.metrics.lock().unwrap().recent.iter().take(q.get("limit").copied().unwrap_or(20).min(100)).collect::<Vec<_>>()}),
    )
}
async fn usage(State(s): State<Shared>) -> Json<Value> {
    let m = s.metrics.lock().unwrap();
    Json(json!({
        "requests": m.completed + m.failed + m.cancelled, "completed": m.completed,
        "failed": m.failed, "cancelled": m.cancelled,
        "input_tokens": m.input_tokens, "output_tokens": m.output_tokens,
        "input_reports": m.input_reports, "output_reports": m.output_reports,
        "credits": m.credits, "credit_reports": m.credit_reports
    }))
}

pub type GatewayError = Box<dyn Error + Send + Sync>;

pub struct GatewayConfig {
    pub model: String,
    pub models_file: Option<std::path::PathBuf>,
    pub upstream_url: String,
    pub upstream_token: String,
    pub api_key: String,
    pub admin_token: String,
}

impl GatewayConfig {
    pub fn from_env() -> Self {
        let read = |key| env::var(key).unwrap_or_default();
        Self {
            models_file: env::var_os("KICOOPER_MODELS_FILE").map(Into::into),
            model: read("KICOOPER_MODEL"),
            upstream_url: read("KICOOPER_UPSTREAM_URL"),
            upstream_token: read("KICOOPER_UPSTREAM_TOKEN"),
            api_key: read("KICOOPER_API_KEY"),
            admin_token: read("KICOOPER_ADMIN_TOKEN"),
        }
    }
}

pub struct RunningGateway {
    pub admin_addr: SocketAddr,
    pub instance_id: String,
    pub task: tokio::task::JoinHandle<Result<(), GatewayError>>,
}

fn upstream_connection(url: &str) -> Result<(reqwest::Url, reqwest::Client), &'static str> {
    let upstream = reqwest::Url::parse(url).map_err(|_| "请输入完整的 Kiro 生成端点")?;
    if !upstream.username().is_empty() || upstream.password().is_some() {
        return Err("Kiro 生成端点不能包含用户名或密码");
    }
    let local = matches!(
        upstream.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]")
    );
    if !(upstream.scheme() == "https" || upstream.scheme() == "http" && local) {
        return Err("Kiro 生成端点必须使用 HTTPS，本机回环地址可使用 HTTP");
    }
    let client = reqwest::Client::builder();
    let client = if local { client.no_proxy() } else { client };
    let client = client
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "无法初始化上游连接")?;
    Ok((upstream, client))
}

/// Fetch the upstream model catalogue before starting either gateway listener.
pub async fn discover_models(
    upstream_url: &str,
    upstream_token: &str,
) -> Result<Vec<Value>, String> {
    if upstream_token.trim().is_empty() || upstream_token.chars().any(char::is_control) {
        return Err("请输入有效的上游访问令牌".into());
    }
    let (upstream, client) = upstream_connection(upstream_url)?;
    let profile = env::var("KICOOPER_PROFILE_ARN").ok();
    let models =
        catalog::upstream_model_details(&client, &upstream, upstream_token, profile.as_deref())
            .await?;
    if models.is_empty() {
        return Err("上游未返回可用模型，请检查账户的模型权限".into());
    }
    Ok(models)
}

async fn listen(key: &str, default: u16) -> Result<TcpListener, GatewayError> {
    let port = env::var(key).map_or(Ok(default), |s| s.parse::<u16>())?;
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| format!("无法监听 127.0.0.1:{port} ({key}): {e}"))?)
}

pub async fn start(
    config: GatewayConfig,
    shutdown_signal: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<RunningGateway, GatewayError> {
    let GatewayConfig {
        model,
        models_file,
        upstream_url,
        upstream_token,
        api_key: api,
        admin_token: admin,
    } = config;
    for (key, value) in [
        ("KICOOPER_MODEL", &model),
        ("KICOOPER_UPSTREAM_URL", &upstream_url),
        ("KICOOPER_UPSTREAM_TOKEN", &upstream_token),
        ("KICOOPER_API_KEY", &api),
        ("KICOOPER_ADMIN_TOKEN", &admin),
    ] {
        if value.trim().is_empty() {
            return Err(format!("set {key}").into());
        }
    }
    if api == admin {
        return Err("use distinct data and admin tokens".into());
    }
    let (upstream, client) = upstream_connection(&upstream_url)?;
    let data_listener = listen("KICOOPER_PORT", 8317).await?;
    let admin_listener = listen("KICOOPER_ADMIN_PORT", 8318).await?;
    let addr = data_listener.local_addr()?;
    let (signal, mut draining) = watch::channel(false);
    let capacity = env::var("KICOOPER_MAX_CONCURRENCY").map_or(Ok(32), |v| v.parse::<usize>())?;
    if !(1..=1024).contains(&capacity) {
        return Err("concurrency must be between 1 and 1024".into());
    }
    let s = Arc::new(Service {
        client,
        upstream,
        accounts: Mutex::new(accounts::Pool::new(
            upstream_token,
            env::var("KICOOPER_PROFILE_ARN").ok(),
        )?),
        catalog: Mutex::new(catalog::Catalog::new(model.clone(), models_file)?),
        model,
        instance: Uuid::new_v4().to_string(),
        addr,
        capacity,
        permits: Arc::new(Semaphore::new(capacity)),
        metrics: Mutex::default(),
        keys: Mutex::new(keys::Store::new(api)),
        drain: signal,
    });
    let data = Router::new()
        .route(MESSAGES_PATH, post(messages))
        .route(RESPONSES_PATH, post(responses))
        .route(MODELS_PATH, get(models))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            Auth::Client(s.clone()),
            authenticate,
        ))
        .with_state(s.clone())
        .merge(discovery::router(addr));
    let control = Router::new()
        .route("/admin/v1/status", get(status))
        .route("/admin/v1/drain", post(drain))
        .route("/admin/v1/models", get(model_details).post(set_model))
        .route(
            "/admin/v1/accounts",
            get(accounts::list).post(accounts::change),
        )
        .route("/admin/v1/usage", get(usage))
        .route("/admin/v1/keys", get(keys::list).post(keys::update))
        .route("/admin/v1/requests", get(requests))
        .layer(middleware::from_fn_with_state(
            Auth::Admin(Arc::from(admin)),
            authenticate,
        ))
        .with_state(s.clone());
    let admin_addr = admin_listener.local_addr()?;
    let instance_id = s.instance.clone();
    eprintln!("data={addr} admin={admin_addr}");
    let task = tokio::spawn(async move {
        let (shutdown, stop) = watch::channel(false);
        let mut stop_data = stop.clone();
        let mut stop_admin = stop;
        let servers = async {
            tokio::try_join!(
                axum::serve(data_listener, data).with_graceful_shutdown(async move {
                    let _ = stop_data.changed().await;
                }),
                axum::serve(admin_listener, control).with_graceful_shutdown(async move {
                    let _ = stop_admin.changed().await;
                })
            )
        };
        tokio::pin!(servers);
        tokio::select! {result=&mut servers=>{result?;return Ok(());}, _=draining.changed()=>{}, _=shutdown_signal=>drain_service(&s)}
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while s.permits.available_permits() != s.capacity && tokio::time::Instant::now() < deadline
        {
            tokio::select! { result=&mut servers=>{result?;return Ok(());}, _=tokio::time::sleep(Duration::from_millis(25))=>{} }
        }
        shutdown.send_replace(true);
        tokio::select! {result=servers=>{result?;},_=tokio::time::sleep_until(deadline)=>{}}
        Ok(())
    });
    Ok(RunningGateway {
        admin_addr,
        instance_id,
        task,
    })
}
