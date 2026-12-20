//! Loopback adapter for the Kiro CLI agent. Each prompt gets a fresh ACP
//! session. Nothing from one caller's chat is reused for another caller.
use crate::{
    ANTHROPIC_VERSION, MESSAGES_PATH, MODELS_PATH, Outcome, RESPONSES_PATH, Turn,
    acp::Session,
    cli_identity::{self, Identity},
    deliver, error_response,
    output::Output,
    request::{self, Checked, Protocol},
    validate,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
};
use uuid::Uuid;

const CHANGED: &str = "Kiro CLI 登录已变化，请确认账户后重新启动代理";
const TEXT_ONLY: &str =
    "This endpoint only accepts text. Client tools and tool results are not supported.";
const DEFAULT: &str = "kiro-default";

struct Server {
    binary: PathBuf,
    identity: Identity,
    key: String,
    models: Vec<String>,
    default_model: Option<String>,
    sandbox: bool,
    stop: watch::Sender<bool>,
    permits: Arc<Semaphore>,
    stats: Mutex<Stats>,
}

#[derive(Default)]
struct Stats {
    completed: u64,
    failed: u64,
    cancelled: u64,
    recent: VecDeque<Value>,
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

pub async fn verify_identity(binary: &Path, expected: &Identity) -> Checked<()> {
    if !expected.identifiable() {
        return Err("CLI 未提供可核对的身份，请检查网络并重新登录");
    }
    if cli_identity::read(binary).await?.as_ref() != Some(expected) {
        return Err(CHANGED);
    }
    Ok(())
}

impl Proxy {
    pub async fn start(binary: PathBuf, identity: Identity, port: u16) -> Checked<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|_| "本机代理端口不可用，请在设置中改用其他端口")?;
        let addr = listener.local_addr().map_err(|_| "无法读取本机端口")?;
        let session = Session::connect(&binary).await?;
        verify_identity(&binary, &identity).await?;
        let (stop, mut cancel) = watch::channel(false);
        let mut models = vec![DEFAULT.to_owned()];
        for model in session
            .models()
            .iter()
            .chain(session.model().map(str::to_owned).iter())
        {
            if !models.contains(model) {
                models.push(model.clone());
            }
        }
        let server = Arc::new(Server {
            binary,
            identity,
            key: format!("kp_{}", Uuid::new_v4().simple()),
            models,
            default_model: session.model().map(str::to_owned),
            sandbox: session.sandboxed(),
            stop,
            permits: Arc::new(Semaphore::new(2)),
            stats: Mutex::default(),
        });
        drop(session);
        let routes = Router::new()
            .route(MODELS_PATH, get(list))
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
        }
    }

    pub fn local_key(&self) -> &str {
        &self.server.key
    }
    pub fn identity(&self) -> &Identity {
        &self.server.identity
    }
    pub fn snapshot(&self) -> Value {
        let s = &self.server;
        let stats = s.stats.lock().unwrap();
        json!({
            "url":format!("http://{}", self.addr), "model":s.default_model,
            "models":s.models, "sandbox":s.sandbox, "active":2-s.permits.available_permits(),
            "completed":stats.completed,"failed":stats.failed,"cancelled":stats.cancelled,
            "recent":stats.recent
        })
    }
}

type Shared = Arc<Server>;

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
        _=stop.changed()=>error_response(protocol,StatusCode::SERVICE_UNAVAILABLE,"proxy stopped"),
        response=next.run(req)=>response
    }
}

async fn list(State(s): State<Shared>) -> Json<Value> {
    let items:Vec<_>=s.models.iter().map(|model|json!({
        "id":model,"display_name":model,"owned_by":"kiro-cli","type":"model","object":"model",
        "created":0,"created_at":"1970-01-01T00:00:00Z"
    })).collect();
    Json(
        json!({"data":items,"object":"list","has_more":false,"first_id":s.models.first(),"last_id":s.models.last()}),
    )
}

async fn messages(State(s): State<Shared>, req: Request) -> Response {
    let h = req.headers();
    if !h
        .get("anthropic-version")
        .is_some_and(|v| v == ANTHROPIC_VERSION)
        || h.contains_key("anthropic-beta")
    {
        return error_response(
            Protocol::Messages,
            StatusCode::BAD_REQUEST,
            "expected anthropic-version 2023-06-01 without beta features",
        );
    }
    generate(s, Protocol::Messages, req).await
}

async fn responses(State(s): State<Shared>, req: Request) -> Response {
    generate(s, Protocol::Responses, req).await
}

// ACP accepts user prompts, not role-bearing model messages. Preserve the
// distinction by accepting just one user turn, never flatten a tool transcript.
fn prompt(protocol: Protocol, body: &Value) -> Checked<String> {
    if body
        .get("tools")
        .is_some_and(|v| v.as_array().is_none_or(|items| !items.is_empty()))
        || body.get("system").is_some()
        || body.get("instructions").is_some()
    {
        return Err(TEXT_ONLY);
    }
    let input = &body[if protocol == Protocol::Responses {
        "input"
    } else {
        "messages"
    }];
    let text = if protocol == Protocol::Responses && input.is_string() {
        request::text(input)?
    } else {
        let [turn] = input.as_array().ok_or(TEXT_ONLY)?.as_slice() else {
            return Err("Only a single user message is supported by this CLI endpoint");
        };
        if turn["role"] != "user"
            || turn.get("type").is_some_and(|v| v != "message")
            || turn.get("tool_calls").is_some()
        {
            return Err(TEXT_ONLY);
        }
        request::text(&turn["content"]).map_err(|_| TEXT_ONLY)?
    };
    if text.trim().is_empty() || text.trim_start().starts_with('/') {
        return Err("Provide a text prompt, not a CLI command");
    }
    Ok(text)
}

struct RequestLog {
    output: Output,
    server: Shared,
    start: Instant,
    outcome: Outcome,
    _permit: OwnedSemaphorePermit,
}

impl Turn for RequestLog {
    fn parts(&mut self) -> (&mut Output, &mut Outcome) {
        (&mut self.output, &mut self.outcome)
    }
}

impl Drop for RequestLog {
    fn drop(&mut self) {
        let mut stats = self.server.stats.lock().unwrap();
        let (outcome, error) = match self.outcome {
            Outcome::Cancelled => {
                stats.cancelled += 1;
                ("cancelled", None)
            }
            Outcome::Completed => {
                stats.completed += 1;
                ("completed", None)
            }
            Outcome::Failed(reason) => {
                stats.failed += 1;
                ("failed", Some(reason))
            }
        };
        let protocol = if self.output.protocol == Protocol::Responses {
            "Responses"
        } else {
            "Messages"
        };
        let (input, output) = self.output.token_usage();
        stats.recent.truncate(29);
        stats.recent.push_front(json!({
            "outcome":outcome,"reason":error,"model":self.output.model,"protocol":protocol,
            "duration_ms":self.start.elapsed().as_millis() as u64,
            "input_tokens":input,"output_tokens":output,"credits":self.output.credits,
            "at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
        }));
    }
}

async fn generate(s: Shared, p: Protocol, req: Request) -> Response {
    let permit = match s.permits.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return error_response(
                p,
                StatusCode::TOO_MANY_REQUESTS,
                "both CLI workers are busy",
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
        Ok(Err(e)) => return error_response(p, e.status(), "expected a JSON request under 1 MiB"),
        Err(_) => return error_response(p, StatusCode::REQUEST_TIMEOUT, "request body timeout"),
    };
    let model = body["model"].as_str().unwrap_or_default();
    if !s.models.iter().any(|m| m == model) {
        return error_response(p, StatusCode::BAD_REQUEST, "unknown CLI model");
    }
    let stream = match validate(p, &body) {
        Ok(v) => v,
        Err(e) => return error_response(p, StatusCode::BAD_REQUEST, &e),
    };
    let mut turn = RequestLog {
        output: Output::new(p, model.to_owned()),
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
    let mut session = match Session::connect(&s.binary).await {
        Ok(session) => session,
        Err(e) => {
            turn.outcome = Outcome::Failed("connection");
            return error_response(p, StatusCode::BAD_GATEWAY, e);
        }
    };
    if model != DEFAULT
        && session.model() != Some(model)
        && let Err(e) = session.select_model(model).await
    {
        turn.outcome = Outcome::Failed("model");
        return error_response(p, StatusCode::BAD_REQUEST, e);
    }
    // Check after session creation, immediately before any user input is sent.
    if verify_identity(&s.binary, &s.identity).await.is_err() {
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
