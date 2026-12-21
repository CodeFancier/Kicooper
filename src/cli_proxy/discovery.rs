//! Describe the local API without reading account, model or request state.
use super::{
    ANTHROPIC_VERSION, DEFAULT_MODEL, MESSAGES_PATH, MODELS_PATH, RESPONSES_PATH, USAGE_PATH,
};
use axum::Json;
use serde_json::{Value, json};
use std::fmt::Write;

const AUTH: &str = "Send Authorization: Bearer <key> or x-api-key: <key> with every request.";
const ENDPOINTS: &[(&str, &str, &str)] = &[
    ("GET", MODELS_PATH, "List available model IDs."),
    (
        "POST",
        RESPONSES_PATH,
        "OpenAI Responses. Send model and input. Omit store or set it to false.",
    ),
    (
        "POST",
        MESSAGES_PATH,
        "Anthropic Messages. Send model, messages and a positive max_tokens.",
    ),
    (
        "GET",
        USAGE_PATH,
        "Read request counts and reported credits since startup.",
    ),
    ("GET", "/v1/usage/messages", "Read Messages usage."),
    ("GET", "/v1/usage/responses", "Read Responses usage."),
];

pub(super) async fn llms() -> String {
    let mut text = format!(
        "# Kicooper\n\n> Local Kiro CLI proxy for text conversations.\n\n\
         {AUTH}\n\n\
         Send JSON with model `{DEFAULT_MODEL}` or an ID from {MODELS_PATH}. \
         Set stream to true for SSE. Send text history with each request. \
         System and developer instructions are included as labeled text. \
         Tool calls and attachments are unsupported.\n\n\
         {MESSAGES_PATH} requires the header `anthropic-version: {ANTHROPIC_VERSION}`.\n\n\
         ## Endpoints\n\n"
    );
    for (method, path, description) in ENDPOINTS {
        writeln!(text, "- [{method} {path}]({path}) — {description}").unwrap();
    }
    text
}

pub(super) async fn agent() -> Json<Value> {
    let mut endpoints = json!({});
    for &(method, path, description) in ENDPOINTS {
        endpoints[path] = json!({"method": method, "description": description});
    }
    endpoints[MESSAGES_PATH]["required_headers"] = json!({"anthropic-version": ANTHROPIC_VERSION});
    Json(json!({
        "name": "Kicooper",
        "version": env!("CARGO_PKG_VERSION"),
        "authentication": AUTH,
        "default_model": DEFAULT_MODEL,
        "capabilities": {
            "streaming": true, "text_only": true, "multi_turn": true,
            "server_side_history": false, "system_prompts": true, "client_tools": false
        },
        "endpoints": endpoints
    }))
}
