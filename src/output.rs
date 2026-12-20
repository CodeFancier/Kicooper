use crate::{
    request::{Checked, Protocol},
    upstream::{Event, TokenUsage},
};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

enum Block {
    Text {
        id: String,
        text: String,
    },
    Tool {
        id: String,
        call: String,
        name: String,
        args: String,
    },
}
pub struct Output {
    pub(super) protocol: Protocol,
    id: String,
    pub(super) model: String,
    created: u64,
    seq: u64,
    open: Option<Block>,
    items: Vec<Value>,
    calls: HashSet<String>,
    reason: Option<&'static str>,
    usage: TokenUsage,
    pub(super) credits: Option<f64>,
    bytes: usize,
}
fn id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}
impl Output {
    pub fn new(protocol: Protocol, model: String) -> Self {
        Self {
            protocol,
            id: id(if protocol == Protocol::Messages {
                "msg"
            } else {
                "resp"
            }),
            model,
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            open: None,
            seq: 0,
            items: Vec::new(),
            calls: HashSet::new(),
            reason: None,
            usage: TokenUsage::default(),
            credits: None,
            bytes: 0,
        }
    }
    pub fn token_usage(&self) -> (Option<u64>, Option<u64>) {
        (self.usage.total_input(), self.usage.output)
    }

    fn messages(&self) -> bool {
        self.protocol == Protocol::Messages
    }
    fn envelope(&self, status: &str, output: Value) -> Value {
        json!({"id":self.id,"object":"response","created_at":self.created,"model":self.model,"status":status,
            "output":output,"error":null,"incomplete_details":null})
    }
    pub fn start(&self) -> Value {
        if self.messages() {
            json!({"type":"message_start","message":{"id":self.id,"type":"message","role":"assistant","model":self.model,"content":[],
                "stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":0,"output_tokens":0}}})
        } else {
            json!({"type":"response.created","response":self.envelope("in_progress",json!([]))})
        }
    }
    pub fn number(&mut self, mut v: Value) -> Value {
        if !self.messages() {
            v["sequence_number"] = self.seq.into();
            self.seq += 1;
        }
        v
    }
    fn close(&mut self, events: &mut Vec<Value>) -> Checked<()> {
        let Some(block) = self.open.take() else {
            return Ok(());
        };
        let index = self.items.len();
        let item = match block {
            Block::Text { id, text } if !self.messages() => {
                let part = json!({"type":"output_text","text":text,"annotations":[]});
                events.push(json!({"type":"response.output_text.done","item_id":id,"output_index":index,"content_index":0,"text":text}));
                events.push(json!({"type":"response.content_part.done","item_id":id,"output_index":index,"content_index":0,"part":part}));
                json!({"type":"message","id":id,"role":"assistant","status":"completed","content":[part]})
            }
            Block::Text { text, .. } => json!({"type":"text","text":text}),
            Block::Tool {
                id,
                call,
                name,
                mut args,
            } => {
                if args.is_empty() {
                    args.push_str("{}");
                }
                let input: Value =
                    serde_json::from_str(&args).map_err(|_| "malformed tool arguments")?;
                if !input.is_object() {
                    return Err("expected object tool arguments");
                }
                if self.messages() {
                    json!({"type":"tool_use","id":call,"name":name,"input":input})
                } else {
                    events.push(json!({"type":"response.function_call_arguments.done","item_id":id,"output_index":index,"arguments":args,"name":name}));
                    json!({"type":"function_call","id":id,"call_id":call,"name":name,"arguments":args,"status":"completed"})
                }
            }
        };
        events.push(if self.messages() {
            json!({"type":"content_block_stop","index":index})
        } else {
            json!({"type":"response.output_item.done","output_index":index,"item":item})
        });
        self.items.push(item);
        Ok(())
    }
    fn account(&mut self, n: usize) -> Checked<()> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > 4 * 1024 * 1024 || self.items.len() >= 1024 {
            Err("response size limit exceeded")
        } else {
            Ok(())
        }
    }
    pub fn accept(&mut self, event: Event) -> Checked<Vec<Value>> {
        let mut out = Vec::new();
        let messages = self.messages();
        match event {
            Event::Text(delta) => {
                if self.reason.is_some() || matches!(self.open, Some(Block::Tool { .. })) {
                    return Err("unexpected upstream text");
                }
                self.account(delta.len())?;
                let i = self.items.len();
                if self.open.is_none() {
                    let id = id("msg");
                    if messages {
                        out.push(json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
                    } else {
                        out.push(json!({"type":"response.output_item.added","output_index":i,"item":{"id":id,"type":"message","role":"assistant","content":[],"status":"in_progress"}}));
                        out.push(json!({"type":"response.content_part.added","item_id":id,"output_index":i,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}));
                    }
                    self.open = Some(Block::Text {
                        id,
                        text: String::new(),
                    });
                }
                if let Some(Block::Text { id, text }) = &mut self.open {
                    text.push_str(&delta);
                    out.push(if messages {json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":delta}})}
                        else {json!({"type":"response.output_text.delta","item_id":id,"output_index":i,"content_index":0,"delta":delta})});
                }
            }
            Event::Tool {
                id: call,
                name,
                args,
                stop,
            } => {
                if self.reason.is_some() {
                    return Err("tool after upstream stop");
                }
                self.account(
                    args.as_ref().map_or(0, String::len)
                        + name.as_ref().map_or(0, String::len)
                        + call.as_ref().map_or(0, String::len),
                )?;
                if matches!(self.open, Some(Block::Text { .. })) {
                    self.close(&mut out)?;
                }
                let i = self.items.len();
                if self.open.is_none() {
                    let call = call
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .ok_or("missing tool id")?;
                    let name = name
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .ok_or("missing tool name")?;
                    if !self.calls.insert(call.into()) {
                        return Err("duplicate upstream tool id");
                    }
                    let id = id("fc");
                    out.push(if messages {json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":call,"name":name,"input":{}}})}
                        else {json!({"type":"response.output_item.added","output_index":i,"item":{"type":"function_call","id":id,"call_id":call,"name":name,"arguments":"","status":"in_progress"}})});
                    self.open = Some(Block::Tool {
                        id,
                        call: call.into(),
                        name: name.into(),
                        args: String::new(),
                    });
                }
                if let Some(Block::Tool {
                    id,
                    call: current,
                    name: tool,
                    args: buf,
                }) = &mut self.open
                {
                    if call.as_ref().is_some_and(|c| c != current)
                        || name.as_ref().is_some_and(|n| n != tool)
                    {
                        return Err("interleaved upstream tool calls unsupported");
                    }
                    if let Some(delta) = args {
                        buf.push_str(&delta);
                        out.push(if messages {json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":delta}})}
                            else {json!({"type":"response.function_call_arguments.delta","item_id":id,"output_index":i,"delta":delta})});
                    }
                }
                if stop {
                    self.close(&mut out)?;
                }
            }
            Event::Metadata {
                reason,
                usage,
                credits,
            } => {
                self.usage.merge(usage);
                // Metering reports deltas even when two consecutive values are identical.
                if let Some(amount) = credits {
                    *self.credits.get_or_insert(0.0) += amount;
                }
                if let Some(r) = reason {
                    if self.reason.is_some() || matches!(self.open, Some(Block::Tool { .. })) {
                        return Err("unexpected stop or unfinished tool");
                    }
                    self.reason = Some(match r.trim().to_ascii_uppercase().as_str() {
                        "END_TURN" | "COMPLETE" => "end_turn",
                        "TOOL_USE" if !self.calls.is_empty() => "tool_use",
                        "LENGTH" | "MAX_TOKEN" | "MAX_TOKENS" | "MODEL_CONTEXT_WINDOW_EXCEEDED" => {
                            "max_tokens"
                        }
                        _ => return Err("unsupported stop reason"),
                    });
                }
            }
            Event::Auxiliary => {}
        }
        Ok(out)
    }
    pub fn finish(&mut self) -> Checked<(Vec<Value>, Value)> {
        let mut reason = self.reason.ok_or("upstream closed without a stop reason")?;
        if reason == "end_turn" && !self.calls.is_empty() {
            reason = "tool_use";
        }
        let mut out = Vec::new();
        self.close(&mut out)?;
        let items = std::mem::take(&mut self.items);
        let body = if self.messages() {
            // Messages reports uncached input and the two cache counters separately.
            let mut usage = json!({
                "input_tokens": self.usage.uncached_input().unwrap_or(0),
                "output_tokens": self.usage.output.unwrap_or(0)
            });
            if let Some(read) = self.usage.cache_read {
                usage["cache_read_input_tokens"] = read.into();
            }
            if let Some(written) = self.usage.cache_write {
                usage["cache_creation_input_tokens"] = written.into();
            }
            out.push(json!({"type":"message_delta","delta":{"stop_reason":reason,"stop_sequence":null},"usage":usage}));
            out.push(json!({"type":"message_stop"}));
            json!({"id":self.id,"type":"message","role":"assistant","model":self.model,"content":items,"stop_reason":reason,"stop_sequence":null,"usage":usage})
        } else {
            let incomplete = reason == "max_tokens";
            let mut body = self.envelope(
                if incomplete {
                    "incomplete"
                } else {
                    "completed"
                },
                items.into(),
            );
            if incomplete {
                body["incomplete_details"] = json!({"reason":"max_output_tokens"});
            }
            body["usage"] = match self.token_usage() {
                (Some(i), Some(o)) => {
                    let mut usage = json!({"input_tokens":i,"output_tokens":o,"total_tokens":i.saturating_add(o)});
                    if let Some(read) = self.usage.cache_read {
                        usage["input_tokens_details"] = json!({"cached_tokens":read.min(i)});
                    }
                    usage
                }
                _ => Value::Null,
            };
            out.push(json!({"type":if incomplete{"response.incomplete"}else{"response.completed"},"response":body}));
            body
        };
        Ok((out, body))
    }
    pub fn failed(&self, reason: &str) -> Value {
        if self.messages() {
            json!({"type":"error","error":{"type":"api_error","message":reason}})
        } else {
            let mut body = self.envelope("failed", json!([]));
            body["error"] = json!({"code":"server_error","message":reason});
            json!({"type":"response.failed","response":body})
        }
    }
}
