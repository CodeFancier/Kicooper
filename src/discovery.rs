//! Public discovery only needs the bound data address. Client model IDs stay
//! behind the authenticated catalog so saved aliases are always up to date.
use crate::{ANTHROPIC_VERSION, MESSAGES_PATH, MODELS_PATH, RESPONSES_PATH};
use axum::{Json, Router, extract::State, http::header, response::IntoResponse, routing::get};
use serde_json::json;
use std::net::SocketAddr;

const GUIDE: &str = "/llms.txt";
const DESCRIPTOR: &str = "/.well-known/agent.json";
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn router(addr: SocketAddr) -> Router {
    Router::new()
        .route(GUIDE, get(guide))
        .route(DESCRIPTOR, get(descriptor))
        .with_state(addr)
}

async fn guide(State(addr): State<SocketAddr>) -> impl IntoResponse {
    let text = format!(
        r#"# KiCooper {VERSION}

> Local Kiro gateway at `http://{addr}`. Discover its API at [agent.json](http://{addr}{DESCRIPTOR}).

## Client API

Send `Authorization: Bearer <KICOOPER_API_KEY>` or `x-api-key: <KICOOPER_API_KEY>` with every /v1 request.

- `GET {MODELS_PATH}` lists the current client model IDs. Use an ID from `data[].id` as `model`.
- `POST {RESPONSES_PATH}` accepts OpenAI Responses input. Send the full history in `input` and set `store` to false.
- `POST {MESSAGES_PATH}` accepts Anthropic Messages. Set the `anthropic-version: {ANTHROPIC_VERSION}` header and send `messages` and a positive integer `max_tokens` in the body.

Both POST routes accept JSON with text and sequential tool calls. Set `stream` to true for server-sent events or omit it for JSON.
"#
    );
    ([(header::CACHE_CONTROL, "no-cache")], text)
}

async fn descriptor(State(addr): State<SocketAddr>) -> impl IntoResponse {
    let base = format!("http://{addr}");
    let document = json!({
        "schema_version": "1.0",
        "id": "kicooper",
        "name": "KiCooper",
        "version": VERSION,
        "category": "ai-llm",
        "description": "Local Kiro gateway for OpenAI Responses and Anthropic Messages clients.",
        "base_url": base,
        "protocols": ["openai", "anthropic"],
        "auth": "bearer-token",
        "docs": {
            "llms_txt": format!("{base}{GUIDE}"),
            "agent_json": format!("{base}{DESCRIPTOR}")
        },
        "capabilities": {
            "unauthenticated_endpoints": [GUIDE, DESCRIPTOR],
            "authenticated_endpoints": [MODELS_PATH, RESPONSES_PATH, MESSAGES_PATH],
            "auth_header": "Authorization: Bearer <KICOOPER_API_KEY>",
            "alternate_auth_header": "x-api-key: <KICOOPER_API_KEY>",
            "models_url": format!("{base}{MODELS_PATH}"),
            "streaming": "text/event-stream"
        },
        "endpoints": [
            {"method": "GET", "path": GUIDE, "description": "Client guide"},
            {"method": "GET", "path": DESCRIPTOR, "description": "API discovery"},
            {"method": "GET", "path": MODELS_PATH, "description": "Current client model IDs"},
            {"method": "POST", "path": RESPONSES_PATH, "description": "Stateless Responses with store=false"},
            {"method": "POST", "path": MESSAGES_PATH, "description": "Messages with positive max_tokens",
             "required_headers": {"anthropic-version": ANTHROPIC_VERSION}}
        ]
    });
    ([(header::CACHE_CONTROL, "no-cache")], Json(document))
}
