use crate::request::Checked;
use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::time::Duration;

pub enum Event {
    Text(String),
    Tool {
        id: Option<String>,
        name: Option<String>,
        args: Option<String>,
        stop: bool,
    },
    Metadata {
        reason: Option<String>,
        usage: TokenUsage,
        credits: Option<f64>,
    },
    Auxiliary,
}

#[derive(Default)]
pub struct TokenUsage {
    input: Option<u64>,
    uncached: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

impl TokenUsage {
    fn parse(body: &Value) -> Self {
        let usage = body
            .get("tokenUsage")
            .filter(|v| v.is_object())
            .or_else(|| body.get("usage").filter(|v| v.is_object()))
            .unwrap_or(body);
        let count = |names: &[&str]| names.iter().find_map(|name| usage[*name].as_u64());
        Self {
            input: count(&["inputTokens", "input_tokens"]),
            uncached: count(&["uncachedInputTokens", "uncached_input_tokens"]),
            output: count(&["outputTokens", "output_tokens"]),
            cache_read: count(&["cacheReadInputTokens", "cache_read_input_tokens"]),
            cache_write: count(&[
                "cacheWriteInputTokens",
                "cacheCreationInputTokens",
                "cache_write_input_tokens",
                "cache_creation_input_tokens",
            ]),
        }
    }

    // Each counter is a snapshot. A later frame may omit any of the counters.
    pub fn merge(&mut self, next: Self) {
        self.input = next.input.or(self.input);
        self.uncached = next.uncached.or(self.uncached);
        self.output = next.output.or(self.output);
        self.cache_read = next.cache_read.or(self.cache_read);
        self.cache_write = next.cache_write.or(self.cache_write);
    }

    fn cache_tokens(&self) -> u64 {
        self.cache_read
            .unwrap_or(0)
            .saturating_add(self.cache_write.unwrap_or(0))
    }

    pub fn total_input(&self) -> Option<u64> {
        self.uncached
            .map(|count| count.saturating_add(self.cache_tokens()))
            .or(self.input)
    }

    pub fn uncached_input(&self) -> Option<u64> {
        self.uncached.or_else(|| {
            self.input
                .map(|count| count.saturating_sub(self.cache_tokens()))
        })
    }
}

const MAX_FRAME: usize = 1024 * 1024;

fn metered_credits(body: &Value) -> Option<f64> {
    if !matches!(body["unit"].as_str(), Some("credit" | "credits"))
        || body.get("unitPlural").is_some_and(|v| !v.is_string())
    {
        return None;
    }
    body.get("usage")
        .or_else(|| body.get("amount"))?
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
}

fn decode(bytes: Bytes) -> Checked<Event> {
    let msg = aws_smithy_eventstream::frame::read_message_from(bytes)
        .map_err(|_| "invalid EventStream frame or checksum")?;
    let header = |name: &str| {
        msg.headers()
            .iter()
            .find(|h| h.name().as_str() == name)
            .and_then(|h| h.value().as_string().ok())
            .map(|s| s.as_str())
    };
    if header(":message-type") != Some("event") {
        return Err("upstream exception or invalid event");
    }
    let kind = header(":event-type").ok_or("upstream event has no type")?;
    let body: Value = serde_json::from_slice(msg.payload()).map_err(|_| "invalid upstream JSON")?;
    parse_event(kind, &body)
}

fn parse_event(kind: &str, body: &Value) -> Checked<Event> {
    let body = body.get(kind).unwrap_or(body);
    let field = |k: &str| {
        body.get(k)
            .map(|v| v.as_str().map(str::to_owned).ok_or("invalid event field"))
            .transpose()
    };
    match kind {
        "assistantResponseEvent" => Ok(Event::Text(field("content")?.ok_or("missing text")?)),
        "toolUseEvent" => Ok(Event::Tool {
            id: field("toolUseId")?,
            name: field("name")?,
            args: field("input")?,
            stop: body
                .get("stop")
                .map(|v| v.as_bool().ok_or("invalid tool stop"))
                .transpose()?
                .unwrap_or(false),
        }),
        "messageMetadataEvent" | "messageStopEvent" | "contextUsageEvent" => {
            let reason = if body.get("stopReason").is_some() {
                field("stopReason")?
            } else {
                field("stop_reason")?
            };
            Ok(Event::Metadata {
                reason,
                usage: TokenUsage::parse(body),
                credits: None,
            })
        }
        "meteringEvent" => Ok(Event::Metadata {
            reason: None,
            usage: TokenUsage::parse(body),
            credits: metered_credits(body),
        }),
        "followupPromptEvent" => Ok(Event::Auxiliary),
        _ => Err("unsupported upstream event"),
    }
}

pub fn events(response: reqwest::Response) -> impl Stream<Item = Checked<Event>> {
    async_stream::try_stream! {
        let mut stream = response.bytes_stream();
        let mut buf = BytesMut::new();
        while let Some(chunk) = tokio::time::timeout(Duration::from_secs(60),stream.next()).await.map_err(|_|"upstream idle timeout")? {
            let chunk = chunk.map_err(|error| if error.is_timeout() {
                "upstream idle timeout"
            } else {
                "upstream connection interrupted"
            })?;
            let mut remaining = chunk.as_ref();
            while !remaining.is_empty() {
                let target = if buf.len()<4 {4} else {
                    let size = u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize;
                    if !(16..=MAX_FRAME).contains(&size) {Err("invalid upstream frame length")?;}
                    size
                };
                let take = (target-buf.len()).min(remaining.len());
                buf.extend_from_slice(&remaining[..take]);
                remaining = &remaining[take..];
                if target!=4 && buf.len()==target {yield decode(buf.split().freeze())?;}
            }
        }
        if !buf.is_empty() {Err("truncated upstream frame")?;}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{output::Output, request::Protocol};
    use serde_json::json;

    #[test]
    fn merges_metering_and_metadata_for_both_client_formats() {
        for protocol in [Protocol::Messages, Protocol::Responses] {
            let mut output = Output::new(protocol, "local".into());
            let metering = json!({"cache_read_input_tokens":2, "cache_creation_input_tokens":6});
            let metadata = json!({"messageMetadataEvent":{"tokenUsage":{
                "cacheReadInputTokens":11, "uncachedInputTokens":3, "outputTokens":7
            }}});
            for (kind, body) in [
                ("meteringEvent", metering),
                ("messageMetadataEvent", metadata),
                ("messageStopEvent", json!({"stop_reason":"END_TURN"})),
            ] {
                output.accept(parse_event(kind, &body).unwrap()).unwrap();
            }
            assert_eq!(output.token_usage(), (Some(20), Some(7)));
            let (events, result) = output.finish().unwrap();
            if protocol == Protocol::Messages {
                assert_eq!(
                    result["usage"],
                    json!({
                        "input_tokens":3, "output_tokens":7,
                        "cache_read_input_tokens":11, "cache_creation_input_tokens":6
                    })
                );
                assert_eq!(events[0]["usage"], result["usage"]);
            } else {
                assert_eq!(
                    result["usage"],
                    json!({
                        "input_tokens":20, "output_tokens":7, "total_tokens":27,
                        "input_tokens_details":{"cached_tokens":11}
                    })
                );
                assert_eq!(events[0]["response"]["usage"], result["usage"]);
            }
        }
    }

    #[test]
    fn distinguishes_legacy_totals_from_incomplete_or_zero_counters() {
        let mut usage = TokenUsage::parse(&json!({"cacheReadInputTokens":15}));
        assert_eq!(usage.total_input(), None);
        usage.merge(TokenUsage::parse(
            &json!({"inputTokens":19,"outputTokens":0}),
        ));
        assert_eq!(usage.total_input(), Some(19));
        assert_eq!(usage.uncached_input(), Some(4));
        assert_eq!(usage.output, Some(0));
        usage.merge(TokenUsage::parse(&json!({"uncachedInputTokens":u64::MAX})));
        assert_eq!(usage.total_input(), Some(u64::MAX));
    }

    #[test]
    fn context_percentage_needs_an_explicit_stop_and_never_estimates_tokens() {
        let mut output = Output::new(Protocol::Responses, "local".into());
        let context = json!({"contextUsagePercentage":98.2});
        output
            .accept(parse_event("contextUsageEvent", &context).unwrap())
            .unwrap();
        assert_eq!(output.token_usage(), (None, None));
        assert!(output.finish().is_err());

        let end = json!({
            "contextUsagePercentage":100,
            "stopReason":"MODEL_CONTEXT_WINDOW_EXCEEDED",
            "tokenUsage":{"outputTokens":10}
        });
        output
            .accept(parse_event("contextUsageEvent", &end).unwrap())
            .unwrap();
        assert_eq!(output.token_usage(), (None, Some(10)));
        let (events, result) = output.finish().unwrap();
        assert_eq!(events[0]["type"], "response.incomplete");
        assert_eq!(result["status"], "incomplete");
        assert_eq!(result["usage"], Value::Null);
    }
}
