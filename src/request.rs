use crate::Checked;
use serde_json::Value;

const TEXT_ONLY: &str = "Only text conversations are supported. Tool calls, tool results and attachments are unavailable.";

#[derive(Clone, Copy, PartialEq)]
pub enum Protocol {
    Messages,
    Responses,
}

fn text(value: &Value) -> Checked<String> {
    if let Some(s) = value.as_str() {
        return Ok(s.into());
    }
    let mut out = String::new();
    for part in value.as_array().ok_or("expected text content")? {
        match part["type"].as_str() {
            Some("text" | "input_text" | "output_text") => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(part["text"].as_str().ok_or("expected text block")?);
            }
            _ => return Err(TEXT_ONLY),
        }
    }
    Ok(out)
}

// Both clients advertise tools even on plain text requests. Only accept choices
// that allow a text reply. Tool schemas are never sent to the CLI.
fn validate_tools(req: &Value) -> Checked<()> {
    if let Some(tools) = req.get("tools")
        && !tools
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_object))
    {
        return Err("expected an array of tool definitions");
    }
    if let Some(choice) = req.get("tool_choice") {
        let kind = choice.as_str().or_else(|| choice["type"].as_str());
        if !matches!(kind, Some("auto" | "none")) {
            return Err("Kiro text mode does not support required tool calls");
        }
    }
    Ok(())
}

pub fn validate(p: Protocol, req: &Value) -> Result<bool, std::borrow::Cow<'static, str>> {
    // ACP controls generation. Accept client hints without forwarding metadata,
    // cache identifiers, sampling settings or reasoning options to the agent.
    for key in req.as_object().ok_or("expected object")?.keys() {
        let supported = match key.as_str() {
            "model" | "stream" | "tools" | "tool_choice" | "metadata" | "temperature" | "top_p"
            | "service_tier" => true,
            "messages" | "system" | "max_tokens" | "thinking" | "output_config"
            | "context_management" | "top_k" | "stop_sequences" | "cache_control" | "speed" => {
                p == Protocol::Messages
            }
            "input"
            | "instructions"
            | "store"
            | "max_output_tokens"
            | "client_metadata"
            | "parallel_tool_calls"
            | "reasoning"
            | "include"
            | "prompt_cache_key"
            | "prompt_cache_retention"
            | "text"
            | "truncation"
            | "stream_options"
            | "safety_identifier"
            | "user" => p == Protocol::Responses,
            _ => false,
        };
        if !supported {
            return Err(format!("unsupported request field: {key}").into());
        }
    }
    validate_tools(req)?;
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

// ACP has one text prompt per isolated session. Keep the roles in the supplied
// history explicit and only copy text, never raw client objects or tool data.
pub fn prompt(protocol: Protocol, body: &Value) -> Checked<String> {
    let (context, input) = match protocol {
        Protocol::Messages => ("system", "messages"),
        Protocol::Responses => ("instructions", "input"),
    };
    let mut turns = Vec::new();
    if let Some(value) = body.get(context).filter(|v| !v.is_null()) {
        turns.push(("system", text(value)?));
    }
    let input = &body[input];
    if protocol == Protocol::Responses && input.is_string() {
        turns.push(("user", text(input)?));
    } else {
        for turn in input.as_array().ok_or(TEXT_ONLY)? {
            if turn.get("type").is_some_and(|v| v != "message")
                || turn.get("tool_calls").is_some()
                || turn.get("function_call").is_some()
            {
                return Err(TEXT_ONLY);
            }
            let role = match turn["role"].as_str() {
                Some(role @ ("system" | "developer" | "assistant" | "user")) => role,
                _ => return Err("expected a text message with a supported role"),
            };
            turns.push((role, text(&turn["content"])?));
        }
    }

    // Claude Code can append a system reminder after the last user message.
    let Some(("user", question)) = turns
        .iter()
        .rev()
        .find(|(role, _)| matches!(*role, "user" | "assistant"))
    else {
        return Err("expected a user message");
    };
    if question.trim().is_empty() || question.trim_start().starts_with('/') {
        return Err("Provide a text prompt, not a CLI command");
    }
    if turns.len() == 1 {
        return Ok(turns.pop().unwrap().1);
    }

    let mut prompt = String::from(
        "Answer the last user message in this conversation as text. Do not use tools.\n",
    );
    for (role, content) in turns {
        prompt.push_str(&format!("\n[{role}]\n{content}\n"));
    }
    Ok(prompt)
}
