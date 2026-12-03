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
        input: Option<u64>,
        output: Option<u64>,
    },
    Auxiliary,
}
const MAX_FRAME: usize = 1024 * 1024;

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
    let body = body.get(kind).unwrap_or(&body);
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
        "messageMetadataEvent" | "messageStopEvent" => {
            let usage = &body["tokenUsage"];
            Ok(Event::Metadata {
                reason: field("stopReason")?,
                input: usage["inputTokens"].as_u64(),
                output: usage["outputTokens"].as_u64(),
            })
        }
        "contextUsageEvent" | "meteringEvent" | "followupPromptEvent" => Ok(Event::Auxiliary),
        _ => Err("unsupported upstream event"),
    }
}

pub fn events(response: reqwest::Response) -> impl Stream<Item = Checked<Event>> {
    async_stream::try_stream! {
        let mut stream = response.bytes_stream();
        let mut buf = BytesMut::new();
        while let Some(chunk) = tokio::time::timeout(Duration::from_secs(60),stream.next()).await.map_err(|_|"upstream idle timeout")? {
            let chunk = chunk.map_err(|_|"upstream connection interrupted")?;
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
