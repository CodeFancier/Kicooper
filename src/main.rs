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
    instance: String,
    addr: SocketAddr,
    permits: Arc<Semaphore>,
    capacity: usize,
    drain: watch::Sender<bool>,
    recent: Mutex<VecDeque<Value>>,
}
type Shared = Arc<Service>;

struct Active {
    service: Shared,
    _permit: OwnedSemaphorePermit,
    start: Instant,
    protocol: &'static str,
    outcome: &'static str,
}
impl Drop for Active {
    fn drop(&mut self) {
        let mut recent = self.service.recent.lock().unwrap();
        if recent.len() == 100 {
            recent.pop_back();
        }
        recent.push_front(json!({"id":Uuid::new_v4().to_string(),"model":self.service.model,"protocol":self.protocol,
            "duration_ms":self.start.elapsed().as_millis() as u64,"outcome":self.outcome}));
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
fn validate(p: Protocol, req: &Value, model: &str) -> Result<bool, std::borrow::Cow<'static, str>> {
    if req["model"] != model {
        return Err("unknown model".into());
    }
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
    let stream = match validate(p, &req, &s.model) {
        Ok(v) => v,
        Err(e) => return error_response(p, StatusCode::BAD_REQUEST, &e),
    };
    let mut payload = match request::payload(p, &req, &s.model, s.profile.as_deref()) {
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
        service: s.clone(),
        start: Instant::now(),
        outcome: "cancelled",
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
    let mut output = Output::new(p, s.model.clone());
    if stream {
        let body = async_stream::stream! {
            let mut active = active;
            let start = output.start();
            yield wire(output.number(start));
            while let Some(event) = events.next().await {
                match event.and_then(|event| output.accept(event)) {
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
        if let Err(e) = event.and_then(|e| output.accept(e)) {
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
    Json(
        json!({"object":"list","data":[{"id":s.model,"type":"model","display_name":s.model,"object":"model","created":0,
        "created_at":"1970-01-01T00:00:00Z","owned_by":"kiro"}],"has_more":false,"first_id":s.model,"last_id":s.model}),
    )
}
async fn status(State(s): State<Shared>) -> Json<Value> {
    Json(
        json!({"api_version":1,"instance_id":s.instance,"state":if s.permits.is_closed(){"draining"}else{"ready"},
        "active_requests":s.capacity-s.permits.available_permits(),"data_url":format!("http://{}",s.addr),
        "config_revision":1,"upstream_check":{"outcome":"unchecked"}}),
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
        json!({"requests":s.recent.lock().unwrap().iter().take(q.get("limit").copied().unwrap_or(20).min(100)).collect::<Vec<_>>()}),
    )
}
fn required(key: &str) -> Result<String, Box<dyn Error>> {
    env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("set {key}").into())
}
async fn listen(key: &str, default: u16) -> Result<TcpListener, Box<dyn Error>> {
    let port = env::var(key).map_or(Ok(default), |s| s.parse::<u16>())?;
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?)
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    if env::args().nth(1).as_deref() != Some("serve") {
        return Err("usage: kicooper serve".into());
    }
    let api = required("KICOOPER_API_KEY")?;
    let admin = required("KICOOPER_ADMIN_TOKEN")?;
    if api == admin {
        return Err("use distinct data and admin tokens".into());
    }
    let upstream = reqwest::Url::parse(&required("KICOOPER_UPSTREAM_URL")?)?;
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
        token: required("KICOOPER_UPSTREAM_TOKEN")?,
        profile: env::var("KICOOPER_PROFILE_ARN").ok(),
        model: required("KICOOPER_MODEL")?,
        instance: Uuid::new_v4().to_string(),
        addr,
        capacity,
        permits: Arc::new(Semaphore::new(capacity)),
        recent: Mutex::default(),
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
        .route("/admin/v1/requests", get(requests))
        .layer(middleware::from_fn_with_state(
            (Arc::<str>::from(admin), true),
            authenticate,
        ))
        .with_state(s.clone());
    eprintln!("data={addr} admin={}", admin_listener.local_addr()?);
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
    tokio::select! {result=&mut servers=>{result?;return Ok(());}, _=draining.changed()=>{}, _=tokio::signal::ctrl_c()=>drain_service(&s)}
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while s.permits.available_permits() != s.capacity && tokio::time::Instant::now() < deadline {
        tokio::select! { result=&mut servers=>{result?;return Ok(());}, _=tokio::time::sleep(Duration::from_millis(25))=>{} }
    }
    shutdown.send_replace(true);
    tokio::select! {result=servers=>{result?;},_=tokio::time::sleep_until(deadline)=>{}}
    Ok(())
}
