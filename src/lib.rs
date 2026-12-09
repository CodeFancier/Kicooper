mod catalog;
mod output;
mod request;
mod upstream;

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{StatusCode, header},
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

struct Service {
    client: reqwest::Client,
    upstream: reqwest::Url,
    token: String,
    profile: Option<String>,
    model: String,
    catalog: Mutex<catalog::Catalog>,
    instance: String,
    addr: SocketAddr,
    permits: Arc<Semaphore>,
    capacity: usize,
    drain: watch::Sender<bool>,
    metrics: Mutex<Metrics>,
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
}

struct Active {
    service: Shared,
    _permit: OwnedSemaphorePermit,
    start: Instant,
    model: String,
    upstream_model: String,
    protocol: &'static str,
    outcome: &'static str,
    tokens: (Option<u64>, Option<u64>),
}
impl Drop for Active {
    fn drop(&mut self) {
        let mut metrics = self.service.metrics.lock().unwrap();
        match self.outcome {
            "completed" => metrics.completed += 1,
            "failed" => metrics.failed += 1,
            _ => metrics.cancelled += 1,
        }
        let (input, output) = self.tokens;
        if let Some(n) = input {
            metrics.input_reports += 1;
            metrics.input_tokens = metrics.input_tokens.saturating_add(n);
        }
        if let Some(n) = output {
            metrics.output_reports += 1;
            metrics.output_tokens = metrics.output_tokens.saturating_add(n);
        }
        if metrics.recent.len() == 100 {
            metrics.recent.pop_back();
        }
        metrics.recent.push_front(json!({
            "id": Uuid::new_v4().to_string(), "model": self.model, "upstream_model": self.upstream_model, "protocol": self.protocol,
            "finished_at_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            "duration_ms": self.start.elapsed().as_millis() as u64, "outcome": self.outcome,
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
async fn authenticate(
    State((key, admin)): State<(Arc<str>, bool)>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let api_key = if !admin {
        headers.get("x-api-key").and_then(|h| h.to_str().ok())
    } else {
        None
    };
    if !bearer
        .or(api_key)
        .is_some_and(|s| bool::from(s.as_bytes().ct_eq(key.as_bytes())))
    {
        let protocol = if req.uri().path() == "/v1/messages" {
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
async fn generate(s: Shared, p: Protocol, request: Request) -> Response {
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
    let mut payload = match request::payload(p, &req, &target, s.profile.as_deref()) {
        Ok(v) => v,
        Err(e) => return error_response(p, StatusCode::BAD_REQUEST, e),
    };
    if let Some(limit) = req["max_tokens"]
        .as_u64()
        .or(req["max_output_tokens"].as_u64())
    {
        payload["inferenceConfig"] = json!({"maxTokens":limit});
    }
    let mut active = Active {
        _permit: permit,
        model: model.to_owned(),
        upstream_model: target,
        service: s.clone(),
        start: Instant::now(),
        outcome: "cancelled",
        tokens: (None, None),
        protocol: if p == Protocol::Messages {
            "messages"
        } else {
            "responses"
        },
    };
    let send = s
        .client
        .post(s.upstream.clone())
        .bearer_auth(&s.token)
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
            active.outcome = "failed";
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
        Ok(Err(_)) => {
            active.outcome = "failed";
            return error_response(p, StatusCode::BAD_GATEWAY, "upstream unavailable");
        }
        Err(_) => {
            active.outcome = "failed";
            return error_response(p, StatusCode::GATEWAY_TIMEOUT, "upstream header timeout");
        }
    };
    let mut events = Box::pin(upstream::events(response));
    let mut output = Output::new(p, model.to_owned());
    if stream {
        let body = async_stream::stream! {
            let mut active = active;
            let start = output.start();
            yield wire(output.number(start));
            while let Some(event) = events.next().await {
                let batch = event.and_then(|event| output.accept(event));
                active.tokens = output.token_usage();
                match batch {
                    Ok(batch) => for value in batch {
                        yield wire(output.number(value));
                    },
                    Err(error) => {
                        active.outcome = "failed";
                        let failure = output.failed(error);
                        yield wire(output.number(failure));
                        return;
                    }
                }
            }
            match output.finish() {
                Ok((batch, _)) => {
                    active.outcome = "completed";
                    for value in batch { yield wire(output.number(value)); }
                }
                Err(error) => {
                    active.outcome = "failed";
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
    while let Some(event) = events.next().await {
        let batch = event.and_then(|e| output.accept(e));
        active.tokens = output.token_usage();
        if let Err(e) = batch {
            active.outcome = "failed";
            return error_response(p, StatusCode::BAD_GATEWAY, e);
        }
    }
    match output.finish() {
        Ok((_, body)) => {
            active.outcome = "completed";
            Json(body).into_response()
        }
        Err(e) => {
            active.outcome = "failed";
            error_response(p, StatusCode::BAD_GATEWAY, e)
        }
    }
}
async fn messages(State(s): State<Shared>, req: Request) -> Response {
    let h = req.headers();
    if !h
        .get("anthropic-version")
        .is_some_and(|v| v == "2023-06-01")
    {
        return error_response(
            Protocol::Messages,
            StatusCode::BAD_REQUEST,
            "expected anthropic-version 2023-06-01",
        );
    }
    if h.contains_key("anthropic-beta") {
        return error_response(
            Protocol::Messages,
            StatusCode::BAD_REQUEST,
            "beta features are not yet supported",
        );
    }
    generate(s, Protocol::Messages, req).await
}
async fn responses(State(s): State<Shared>, req: Request) -> Response {
    generate(s, Protocol::Responses, req).await
}
async fn models(State(s): State<Shared>) -> Json<Value> {
    let catalog = s.catalog.lock().unwrap();
    let data: Vec<_> = catalog
        .entries()
        .keys()
        .map(|id| {
            json!({
                "id":id,"type":"model","display_name":id,"object":"model","created":0,
                "created_at":"1970-01-01T00:00:00Z","owned_by":"kiro"
            })
        })
        .collect();
    Json(
        json!({"object":"list","first_id":data.first().map(|m| &m["id"]),
        "last_id":data.last().map(|m| &m["id"]),"data":data,"has_more":false}),
    )
}

// AWS ListAvailableModels uses the service root and the same bearer identity as generation.
async fn upstream_model_details(s: &Service) -> Option<Vec<Value>> {
    let mut url = s.upstream.join("/").ok()?;
    let mut params = vec![("origin", "CLI".to_owned())];
    if let Some(profile) = &s.profile {
        params.push(("profileArn", profile.clone()));
    }
    let mut details = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        url.query_pairs_mut().clear().extend_pairs(&params);
        let body: std::collections::BTreeMap<_, _> = params.iter().cloned().collect();
        let page: Value = s
            .client
            .post(url.clone())
            .bearer_auth(&s.token)
            .header(
                "x-amz-target",
                "AmazonCodeWhispererService.ListAvailableModels",
            )
            .header("content-type", "application/x-amz-json-1.0")
            .json(&body)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        details.extend(page["models"].as_array()?.iter().cloned());
        let Some(next) = page["nextToken"].as_str().filter(|s| !s.is_empty()) else {
            return Some(details);
        };
        if !seen.insert(next.to_owned()) || seen.len() >= 100 {
            return None;
        }
        params.retain(|(key, _)| *key != "nextToken");
        params.push(("nextToken", next.to_owned()));
    }
}

async fn model_details(State(s): State<Shared>) -> Json<Value> {
    let details = tokio::time::timeout(Duration::from_secs(9), upstream_model_details(&s))
        .await
        .ok()
        .flatten();
    Json(json!({ "mappings": s.catalog.lock().unwrap().entries(), "details": details }))
}

async fn set_model(State(s): State<Shared>, Json(req): Json<Value>) -> Response {
    let (Some(alias), Some(target)) = (req["alias"].as_str(), req["target"].as_str()) else {
        return (StatusCode::BAD_REQUEST, "请填写模型 ID").into_response();
    };
    let alias = alias.to_owned();
    let target = target.to_owned();
    match tokio::task::spawn_blocking(move || s.catalog.lock().unwrap().set(&alias, &target)).await
    {
        Ok(Ok(())) => Json(json!({"saved":true})).into_response(),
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
        "model":s.model, "model_mappings":s.catalog.lock().unwrap().entries(), "config_revision":1,"upstream_check":{"outcome":"unchecked"}}),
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
        "input_reports": m.input_reports, "output_reports": m.output_reports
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
    pub task: tokio::task::JoinHandle<Result<(), GatewayError>>,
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
    let upstream = reqwest::Url::parse(&upstream_url)?;
    let local = upstream
        .host_str()
        .is_some_and(|s| matches!(s, "localhost" | "127.0.0.1" | "[::1]"));
    if !(upstream.scheme() == "https" || upstream.scheme() == "http" && local) {
        return Err("upstream requires HTTPS or loopback HTTP".into());
    }
    let data_listener = listen("KICOOPER_PORT", 8317).await?;
    let admin_listener = listen("KICOOPER_ADMIN_PORT", 8318).await?;
    let addr = data_listener.local_addr()?;
    let (signal, mut draining) = watch::channel(false);
    let capacity = env::var("KICOOPER_MAX_CONCURRENCY").map_or(Ok(32), |v| v.parse::<usize>())?;
    if !(1..=1024).contains(&capacity) {
        return Err("concurrency must be between 1 and 1024".into());
    }
    let client = reqwest::Client::builder();
    let client = if local { client.no_proxy() } else { client };
    let s = Arc::new(Service {
        client: client
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(300))
            .build()?,
        upstream,
        token: upstream_token,
        profile: env::var("KICOOPER_PROFILE_ARN").ok(),
        catalog: Mutex::new(catalog::Catalog::new(model.clone(), models_file)?),
        model,
        instance: Uuid::new_v4().to_string(),
        addr,
        capacity,
        permits: Arc::new(Semaphore::new(capacity)),
        metrics: Mutex::default(),
        drain: signal,
    });
    let data = Router::new()
        .route("/v1/messages", post(messages))
        .route("/v1/responses", post(responses))
        .route("/v1/models", get(models))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            (Arc::<str>::from(api), false),
            authenticate,
        ))
        .with_state(s.clone());
    let control = Router::new()
        .route("/admin/v1/status", get(status))
        .route("/admin/v1/drain", post(drain))
        .route("/admin/v1/models", get(model_details).post(set_model))
        .route("/admin/v1/usage", get(usage))
        .route("/admin/v1/requests", get(requests))
        .layer(middleware::from_fn_with_state(
            (Arc::<str>::from(admin), true),
            authenticate,
        ))
        .with_state(s.clone());
    let admin_addr = admin_listener.local_addr()?;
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
    Ok(RunningGateway { admin_addr, task })
}
