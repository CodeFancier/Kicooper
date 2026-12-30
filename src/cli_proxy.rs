//! Authenticated loopback adapter. A running proxy is bound to one source.
#[cfg(all(test, unix))]
mod browser_tests;
mod discovery;

use crate::{
    Checked,
    acp::{self, Event, Session},
    app_bridge::{self, Bridge},
    browser::Account,
    cli_identity::{CHANGED, Identity},
    output::Output,
    request::{Protocol, prompt, validate},
    runtime_log::{RuntimeLog, now_ms},
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    serve::{Listener, ListenerExt},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, watch},
};
use uuid::Uuid;

const MESSAGES_PATH: &str = "/v1/messages";
const RESPONSES_PATH: &str = "/v1/responses";
const MODELS_PATH: &str = "/v1/models";
const USAGE_PATH: &str = "/v1/usage";
const ANTHROPIC_VERSION: &str = "2023-06-01";
// CC Switch fetches custom icons over public HTTPS and limits them to 256 KiB.
const CC_SWITCH_ICON_URL: &str = "https://raw.githubusercontent.com/CodeFancier/Kicooper/main/frontend/src/assets/kicooper-logo-transparent.png";

/// Resolves to the upstream-selected model when a new session starts.
pub const DEFAULT_MODEL: &str = "kiro-default";

enum Upstream {
    Cli {
        binary: PathBuf,
        identity: Box<Identity>,
    },
    Browser {
        binary: PathBuf,
        account: Account,
    },
    App(Bridge),
}

struct Server {
    upstream: Upstream,
    key: String,
    models: Vec<String>,
    default_model: Option<String>,
    sandbox: bool,
    stop: watch::Sender<bool>,
    permits: Arc<Semaphore>,
    stats: Mutex<Stats>,
    log: RuntimeLog,
}

#[derive(Default)]
struct Stats {
    messages: Usage,
    responses: Usage,
    recent: VecDeque<Value>,
}

#[derive(Default)]
struct Usage {
    model_requests: BTreeMap<String, u64>,
    active: u64,
    completed: u64,
    failed: u64,
    cancelled: u64,
    reported: u64,
    credits: f64,
}

impl Usage {
    fn begin(&mut self, model: &str) {
        self.active += 1;
        *self.model_requests.entry(model.to_owned()).or_default() += 1;
    }

    // A fresh ACP session can have a different default than at startup. Move
    // this one in-flight request once the CLI identifies the selected model.
    fn resolve_default(&mut self, model: &str) {
        let pending = self.model_requests.get_mut(DEFAULT_MODEL).unwrap();
        *pending -= 1;
        if *pending == 0 {
            self.model_requests.remove(DEFAULT_MODEL);
        }
        *self.model_requests.entry(model.to_owned()).or_default() += 1;
    }

    fn snapshot(&self) -> Value {
        json!({
            "requests": self.completed + self.failed + self.cancelled + self.active,
            "model_requests": self.model_requests,
            "active": self.active, "completed": self.completed, "failed": self.failed,
            "cancelled": self.cancelled, "reported": self.reported,
            "credits": (self.reported > 0).then_some(self.credits)
        })
    }
}

impl Stats {
    fn endpoint(&mut self, protocol: Protocol) -> &mut Usage {
        match protocol {
            Protocol::Messages => &mut self.messages,
            Protocol::Responses => &mut self.responses,
        }
    }

    fn total(&self) -> Usage {
        let (a, b) = (&self.messages, &self.responses);
        let mut model_requests = a.model_requests.clone();
        for (model, requests) in &b.model_requests {
            *model_requests.entry(model.clone()).or_default() += requests;
        }
        Usage {
            model_requests,
            active: a.active + b.active,
            completed: a.completed + b.completed,
            failed: a.failed + b.failed,
            cancelled: a.cancelled + b.cancelled,
            reported: a.reported + b.reported,
            credits: a.credits + b.credits,
        }
    }

    fn usage(&self) -> Value {
        json!({
            "total": self.total().snapshot(),
            "endpoints": {
                (MESSAGES_PATH): self.messages.snapshot(),
                (RESPONSES_PATH): self.responses.snapshot()
            }
        })
    }
}

pub struct Proxy {
    server: Arc<Server>,
    pub addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.server.stop.send_replace(true);
    }
}

impl Proxy {
    async fn bind(port: u16) -> Checked<impl Listener<Io = TcpStream, Addr = SocketAddr>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|_| "本机代理端口不可用，请在设置中改用其他端口")?;
        Ok(listener.tap_io(|socket| {
            // Don't hold small SSE deltas for a previous packet's ACK.
            let _ = socket.set_nodelay(true);
        }))
    }

    pub fn uses_app(&self) -> bool {
        matches!(self.server.upstream, Upstream::App(_))
    }

    pub fn uses_browser(&self) -> bool {
        matches!(self.server.upstream, Upstream::Browser { .. })
    }

    pub async fn start_browser(
        binary: PathBuf,
        account: Account,
        port: u16,
        log: RuntimeLog,
    ) -> Checked<Self> {
        let listener = Self::bind(port).await?;
        let session = Session::connect(&binary, Some(&account)).await?;
        let (stop, _) = watch::channel(false);
        Self::serve(
            listener,
            Upstream::Browser { binary, account },
            Some(session),
            stop,
            log,
        )
    }

    /// Pair only on an explicit user action. Never start the CLI as a fallback.
    pub async fn start_app(
        config: PathBuf,
        pairing: &str,
        port: u16,
        log: RuntimeLog,
    ) -> Checked<Self> {
        let listener = Self::bind(port).await?;
        let (stop, _) = watch::channel(false);
        let app = Bridge::connect(config, pairing, stop.clone(), log.clone()).await?;
        Self::serve(listener, Upstream::App(app), None, stop, log)
    }

    pub async fn start(binary: PathBuf, identity: Identity, port: u16) -> Checked<Self> {
        Self::start_with_log(binary, identity, port, RuntimeLog::default()).await
    }

    pub async fn start_with_log(
        binary: PathBuf,
        identity: Identity,
        port: u16,
        log: RuntimeLog,
    ) -> Checked<Self> {
        let listener = Self::bind(port).await?;
        let session = Session::connect(&binary, None).await?;
        identity.verify(&binary).await?;
        let (stop, _) = watch::channel(false);
        Self::serve(
            listener,
            Upstream::Cli {
                binary,
                identity: Box::new(identity),
            },
            Some(session),
            stop,
            log,
        )
    }

    fn serve(
        listener: impl Listener<Addr = SocketAddr>,
        upstream: Upstream,
        session: Option<Session>,
        stop: watch::Sender<bool>,
        log: RuntimeLog,
    ) -> Checked<Self> {
        let addr = listener.local_addr().map_err(|_| "无法读取本机端口")?;
        let mut cancel = stop.subscribe();
        if *cancel.borrow() {
            return Err(app_bridge::CLOSED);
        }
        let mut models = vec![DEFAULT_MODEL.to_owned()];
        let default_model = session.as_ref().and_then(Session::model).map(str::to_owned);
        if let Some(ref session) = session {
            for model in session.models().iter().chain(default_model.iter()) {
                if !models.contains(model) {
                    models.push(model.clone());
                }
            }
        }
        let sandbox = session.as_ref().is_some_and(Session::sandboxed);
        let workers = if session.is_some() { 2 } else { 1 };
        let server = Arc::new(Server {
            upstream,
            key: format!("kp_{}", Uuid::new_v4().simple()),
            models,
            default_model,
            sandbox,
            stop,
            permits: Arc::new(Semaphore::new(workers)),
            stats: Mutex::default(),
            log,
        });
        drop(session);
        let routes = Router::new()
            .route("/llms.txt", get(discovery::llms))
            .route("/.well-known/agent.json", get(discovery::agent))
            .route(MODELS_PATH, get(list))
            .route(USAGE_PATH, get(usage))
            .route("/v1/usage/{endpoint}", get(endpoint_usage))
            .route(MESSAGES_PATH, post(messages))
            .route(RESPONSES_PATH, post(responses))
            .layer(DefaultBodyLimit::max(1024 * 1024))
            .layer(middleware::from_fn_with_state(server.clone(), authenticate))
            .with_state(server.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, routes)
                .with_graceful_shutdown(async move {
                    let _ = cancel.changed().await;
                })
                .await;
        });
        server.log.started(addr.port());
        Ok(Self { server, addr, task })
    }

    pub fn running(&self) -> bool {
        !self.task.is_finished() && !*self.server.stop.borrow()
    }

    pub async fn stop(mut self) {
        self.server.stop.send_replace(true);
        if tokio::time::timeout(Duration::from_secs(2), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
        self.server.log.info("代理已停止");
    }

    pub fn local_key(&self) -> &str {
        &self.server.key
    }

    /// Contains the temporary key. Only hand this URL to the OS on explicit import.
    pub fn cc_switch_url(&self, app: &str, model: &str) -> Checked<reqwest::Url> {
        if !self.running() || !self.server.models.iter().any(|id| id == model) {
            return Err("代理或模型已变化，请重新选择");
        }
        let (suffix, format) = match app {
            "claude" => ("", "anthropic"),
            "codex" => ("/v1", "openai_responses"),
            _ => return Err("不支持的应用类型"),
        };
        let mut url = reqwest::Url::parse("ccswitch://v1/import").unwrap();
        let endpoint = format!("http://{}{suffix}", self.addr);
        let mut params = url.query_pairs_mut();
        params.extend_pairs([
            ("resource", "provider"),
            ("app", app),
            ("name", "Kicooper"),
            ("iconUrl", CC_SWITCH_ICON_URL),
            ("endpoint", endpoint.as_str()),
            ("apiFormat", format),
            ("apiKey", self.local_key()),
        ]);
        if app == "claude" {
            // Let /model discover the proxy catalog without overriding Claude's tiers.
            let config = json!({"env":{"CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY":"1"}});
            params.append_pair("config", &STANDARD.encode(config.to_string()));
        }
        if app == "codex" || model != DEFAULT_MODEL {
            params.append_pair("model", model);
        }
        drop(params);
        Ok(url)
    }

    pub fn snapshot(&self) -> Value {
        let s = &self.server;
        let stats = s.stats.lock().unwrap();
        let usage = stats.usage();
        let total = &usage["total"];
        json!({
            "url":format!("http://{}", self.addr), "model":s.default_model,
            // Only the suffix is sent with periodic status updates.
            "key_suffix": &s.key[s.key.len() - 4..],
            "models":s.models, "sandbox":s.sandbox, "active":total["active"],
            "completed":total["completed"],"failed":total["failed"],"cancelled":total["cancelled"],
            "usage":usage,
            "recent":stats.recent
        })
    }
}

type Shared = Arc<Server>;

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

async fn authenticate(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let h = req.headers();
    let protocol = if req.uri().path() == MESSAGES_PATH {
        Protocol::Messages
    } else {
        Protocol::Responses
    };
    let supplied = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| h.get("x-api-key").and_then(|v| v.to_str().ok()));
    if h.contains_key(header::ORIGIN)
        || h.contains_key("sec-fetch-site")
        || !supplied.is_some_and(|v| bool::from(v.as_bytes().ct_eq(s.key.as_bytes())))
    {
        s.log.warn("401 · 本机接口鉴权失败，已拒绝请求");
        return error_response(
            protocol,
            StatusCode::UNAUTHORIZED,
            "invalid local access key",
        );
    }
    let mut stop = s.stop.subscribe();
    if *stop.borrow() {
        return error_response(protocol, StatusCode::SERVICE_UNAVAILABLE, "proxy stopped");
    }
    tokio::select! {
        biased;
        response=next.run(req)=>response,
        _=stop.changed()=>error_response(protocol,StatusCode::SERVICE_UNAVAILABLE,"proxy stopped")
    }
}

async fn usage(State(s): State<Shared>) -> Json<Value> {
    Json(s.stats.lock().unwrap().usage())
}

async fn endpoint_usage(
    State(s): State<Shared>,
    axum::extract::Path(endpoint): axum::extract::Path<String>,
) -> Response {
    let stats = s.stats.lock().unwrap();
    let counts = match endpoint.as_str() {
        "messages" => &stats.messages,
        "responses" => &stats.responses,
        _ => {
            return error_response(
                Protocol::Responses,
                StatusCode::NOT_FOUND,
                "unknown usage endpoint",
            );
        }
    };
    Json(counts.snapshot()).into_response()
}

async fn list(State(s): State<Shared>, headers: HeaderMap) -> Json<Value> {
    let owner = match s.upstream {
        Upstream::App(_) => "kiro-app",
        Upstream::Browser { .. } => "kiro-browser",
        Upstream::Cli { .. } => "kiro-cli",
    };
    let discovery = headers.contains_key("anthropic-version");
    let data: Vec<_> = s
        .models
        .iter()
        .map(|id| {
            let wire_id = if discovery {
                crate::models::discovery_id(id)
            } else {
                id.as_str().into()
            };
            json!({
                "id":wire_id,"type":"model","display_name":id,"object":"model","created":0,
                "created_at":"1970-01-01T00:00:00Z","owned_by":owner
            })
        })
        .collect();
    Json(
        json!({"object":"list","first_id":data.first().map(|m| &m["id"]),
        "last_id":data.last().map(|m| &m["id"]),"data":data,"has_more":false}),
    )
}

async fn messages(State(s): State<Shared>, req: Request) -> Response {
    if !req
        .headers()
        .get("anthropic-version")
        .is_some_and(|v| v == ANTHROPIC_VERSION)
    {
        s.log.warn("400 · Messages 缺少有效的 anthropic-version");
        return error_response(
            Protocol::Messages,
            StatusCode::BAD_REQUEST,
            &format!("expected anthropic-version {ANTHROPIC_VERSION}"),
        );
    }
    generate(s, Protocol::Messages, req).await
}

async fn responses(State(s): State<Shared>, req: Request) -> Response {
    generate(s, Protocol::Responses, req).await
}

enum Outcome {
    Cancelled,
    Completed,
    Failed(&'static str),
}

impl Outcome {
    fn stream_failure(error: &str) -> Self {
        // Keep recent activity free of prompt text and CLI diagnostics.
        Self::Failed(match error {
            acp::TIMEOUT | app_bridge::TIMEOUT => "timeout",
            acp::RATE_LIMITED => "rate_limit",
            acp::LOGIN | acp::BROWSER_LOGIN | acp::NO_CALLBACK => "upstream_auth",
            acp::DENIED => "tool_denied",
            app_bridge::TOOLS => "app_tool_output",
            app_bridge::DECLINED => "declined",
            app_bridge::CHANGED => "identity",
            acp::CLOSED | app_bridge::CLOSED => "interrupted",
            _ => "protocol",
        })
    }
}

struct RequestLog {
    output: Output,
    model: String,
    stream: bool,
    server: Shared,
    start: Instant,
    outcome: Outcome,
    _permit: OwnedSemaphorePermit,
}

enum Stage {
    Connect,
    SelectModel,
    Generate,
}

impl RequestLog {
    // Once SSE has started, the error must instead be sent as a terminal event.
    fn upstream_error(&mut self, stage: Stage, error: &'static str) -> Response {
        let (status, outcome) = match (stage, error) {
            (_, acp::RATE_LIMITED) => (
                StatusCode::TOO_MANY_REQUESTS,
                Outcome::stream_failure(error),
            ),
            (Stage::Connect, acp::BROWSER_LOGIN | acp::NO_CALLBACK) => {
                (StatusCode::BAD_GATEWAY, Outcome::Failed("upstream_auth"))
            }
            (Stage::Connect, _) => (StatusCode::BAD_GATEWAY, Outcome::Failed("connection")),
            (Stage::SelectModel, _) => (StatusCode::BAD_REQUEST, Outcome::Failed("model")),
            (Stage::Generate, _) => (StatusCode::BAD_GATEWAY, Outcome::stream_failure(error)),
        };
        self.outcome = outcome;
        error_response(self.output.protocol, status, error)
    }
}

impl Drop for RequestLog {
    fn drop(&mut self) {
        let mut stats = self.server.stats.lock().unwrap();
        let counts = stats.endpoint(self.output.protocol);
        counts.active -= 1;
        if let Some(credits) = self.output.credits {
            counts.reported += 1;
            counts.credits += credits;
        }
        let (outcome, error) = match self.outcome {
            Outcome::Cancelled => {
                counts.cancelled += 1;
                ("cancelled", None)
            }
            Outcome::Completed => {
                counts.completed += 1;
                ("completed", None)
            }
            Outcome::Failed(reason) => {
                counts.failed += 1;
                ("failed", Some(reason))
            }
        };
        let protocol = if self.output.protocol == Protocol::Responses {
            "Responses"
        } else {
            "Messages"
        };
        let activity = json!({
            "outcome":outcome,"reason":error,"model":self.model,"protocol":protocol,
            "stream":self.stream,
            "duration_ms":self.start.elapsed().as_millis() as u64,
            "credits":self.output.credits,
            "at":now_ms()
        });
        stats.recent.truncate(29);
        stats.recent.push_front(activity.clone());
        drop(stats);
        self.server.log.request(activity);
    }
}

async fn generate(s: Shared, p: Protocol, req: Request) -> Response {
    let permit = match s.permits.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            s.log.warn("429 · 代理并发已满，已拒绝请求");
            return error_response(
                p,
                StatusCode::TOO_MANY_REQUESTS,
                "all proxy workers are busy",
            );
        }
    };
    let body = match tokio::time::timeout(
        Duration::from_secs(15),
        Json::<Value>::from_request(req, &s),
    )
    .await
    {
        Ok(Ok(Json(value))) => value,
        Ok(Err(e)) => {
            s.log.warn("请求不是有效的 JSON 或超过 1 MiB");
            return error_response(p, e.status(), "expected a JSON request under 1 MiB");
        }
        Err(_) => {
            s.log.warn("408 · 读取请求超时");
            return error_response(p, StatusCode::REQUEST_TIMEOUT, "request body timeout");
        }
    };
    let requested = body["model"].as_str().unwrap_or_default();
    let Some(model) = crate::models::resolve(&s.models, p, requested) else {
        s.log.warn("400 · 请求的模型不在当前模型列表中");
        return error_response(
            p,
            StatusCode::BAD_REQUEST,
            "unknown model, choose an ID from GET /v1/models",
        );
    };
    let stream = match validate(p, &body) {
        Ok(v) => v,
        Err(e) => {
            // Validation errors can include arbitrary client-supplied field names.
            s.log.warn("400 · 请求参数无效或不受支持");
            return error_response(p, StatusCode::BAD_REQUEST, &e);
        }
    };
    s.stats.lock().unwrap().endpoint(p).begin(model);
    let mut turn = RequestLog {
        output: Output::new(p, model.to_owned()),
        model: model.to_owned(),
        stream,
        server: s.clone(),
        start: Instant::now(),
        outcome: Outcome::Cancelled,
        _permit: permit,
    };
    let text = match prompt(p, &body) {
        Ok(v) => v,
        Err(e) => {
            turn.outcome = Outcome::Failed("unsupported_input");
            return error_response(p, StatusCode::BAD_REQUEST, e);
        }
    };
    let (binary, browser) = match &s.upstream {
        Upstream::App(app) => {
            if !app_bridge::plain_text(&text) {
                turn.outcome = Outcome::Failed("unsupported_input");
                return error_response(
                    p,
                    StatusCode::BAD_REQUEST,
                    "Kiro APP accepts plain text up to 64 KiB without IDE context references",
                );
            }
            let app = app.clone();
            let events = async_stream::stream! {
                match app.prompt(text).await {
                    Ok(answer) => {
                        yield Ok(Event::Text(answer));
                        yield Ok(Event::Completed { credits: None });
                    }
                    Err(error) => yield Err(error),
                }
            };
            return deliver(turn, stream, events).await;
        }
        Upstream::Cli { binary, .. } => (binary, None),
        Upstream::Browser { binary, account } => (binary, Some(account)),
    };
    let mut session = match Session::connect(binary, browser).await {
        Ok(session) => session,
        Err(e) => return turn.upstream_error(Stage::Connect, e),
    };
    if model == DEFAULT_MODEL
        && let Some(selected) = session.model()
    {
        s.stats
            .lock()
            .unwrap()
            .endpoint(p)
            .resolve_default(selected);
        turn.model = selected.to_owned();
        // Preserve the explicit alias on the wire, but report the CLI selection
        // for built-in Claude names that fell back to the default.
        if requested != DEFAULT_MODEL {
            turn.output.model = selected.to_owned();
        }
    }
    if model != DEFAULT_MODEL
        && session.model() != Some(model)
        && let Err(e) = session.select_model(model).await
    {
        return turn.upstream_error(Stage::SelectModel, e);
    }
    // Check after session creation, immediately before any user input is sent.
    if let Upstream::Cli { identity, .. } = &s.upstream
        && identity.verify(binary).await.is_err()
    {
        turn.outcome = Outcome::Failed("identity");
        s.stop.send_replace(true);
        return error_response(p, StatusCode::SERVICE_UNAVAILABLE, CHANGED);
    }
    let mut cancel = s.stop.subscribe();
    let events = async_stream::stream! {
        if *cancel.borrow(){return}
        let mut inner=Box::pin(session.prompt(text));
        loop {
            tokio::select!{
                biased;
                _=cancel.changed()=>return,
                value=inner.next()=>match value {Some(event)=>yield event,None=>return}
            }
        }
    };
    deliver(turn, stream, events).await
}

fn wire(value: Value) -> Result<Bytes, Infallible> {
    Ok(format!(
        "event: {}\ndata: {}\n\n",
        value["type"].as_str().unwrap(),
        value
    )
    .into())
}

async fn deliver(
    mut turn: RequestLog,
    stream: bool,
    events: impl futures_util::Stream<Item = Checked<Event>> + Send + 'static,
) -> Response {
    let mut events = Box::pin(events);
    if stream {
        let body = async_stream::stream! {
            let mut turn = turn;
            let (output, outcome) = (&mut turn.output, &mut turn.outcome);
            let start = output.start();
            yield wire(output.number(start));
            while let Some(event) = events.next().await {
                let batch = event.and_then(|event| output.accept_stream(&event));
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
            match output.finish_stream() {
                Ok(batch) => {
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
    while let Some(event) = events.next().await {
        if let Err(e) = event.and_then(|e| turn.output.accept(&e)) {
            return turn.upstream_error(Stage::Generate, e);
        }
    }
    match turn.output.finish_json() {
        Ok(body) => {
            turn.outcome = Outcome::Completed;
            Json(body).into_response()
        }
        Err(e) => turn.upstream_error(Stage::Generate, e),
    }
}

#[cfg(test)]
mod tests {
    use super::Proxy;
    use axum::serve::Listener;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn proxy_disables_nagle_on_each_accepted_connection() {
        let mut listener = Proxy::bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback());
        for _ in 0..2 {
            let client = TcpStream::connect(addr).await.unwrap();
            let (socket, peer) = Listener::accept(&mut listener).await;
            assert_eq!(peer, client.local_addr().unwrap());
            assert!(socket.nodelay().unwrap());
        }
    }
}
