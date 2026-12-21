use crate::Checked;
use serde_json::Value;

const TEXT_ONLY: &str =
    "This endpoint only accepts text. Client tools and tool results are not supported.";

#[derive(Clone, Copy, PartialEq)]
pub enum Protocol {
    Messages,
    Responses,
}

fn string<'a>(v: &'a Value, key: &str) -> Checked<&'a str> {
    v[key].as_str().ok_or("missing or invalid string field")
}

fn text(v: &Value) -> Checked<String> {
    if let Some(s) = v.as_str() {
        return Ok(s.into());
    }
    let mut out = String::new();
    for part in v.as_array().ok_or("expected text content")? {
        match part["type"].as_str() {
            Some("text" | "input_text" | "output_text") => out.push_str(string(part, "text")?),
            _ => return Err("unsupported content block"),
        }
    }
    Ok(out)
}

pub fn validate(p: Protocol, req: &Value) -> Result<bool, std::borrow::Cow<'static, str>> {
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

// Pass exactly one user turn to ACP. Never flatten a tool transcript.
pub fn prompt(protocol: Protocol, body: &Value) -> Checked<String> {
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
        text(input)?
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
        text(&turn["content"]).map_err(|_| TEXT_ONLY)?
    };
    if text.trim().is_empty() || text.trim_start().starts_with('/') {
        return Err("Provide a text prompt, not a CLI command");
    }
    Ok(text)
}
