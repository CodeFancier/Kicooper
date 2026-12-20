//! One ACP turn maps to a single assistant text message in either API.
use crate::{
    Checked,
    acp::{self, Event},
    request::Protocol,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct Output {
    pub(super) protocol: Protocol,
    pub(super) model: String,
    pub(super) credits: Option<f64>,
    id: String,
    message_id: String,
    created: u64,
    seq: u64,
    text: String,
    completed: bool,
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
            message_id: id("msg"),
            model,
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            seq: 0,
            text: String::new(),
            completed: false,
            credits: None,
        }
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

    pub fn accept(&mut self, event: Event) -> Checked<Vec<Value>> {
        if self.completed {
            return Err("unexpected event after CLI completion");
        }
        let delta = match event {
            Event::Completed { credits } => {
                self.completed = true;
                self.credits = credits;
                return Ok(Vec::new());
            }
            Event::Text(text) => text,
        };
        if self.text.len().saturating_add(delta.len()) > 4 * 1024 * 1024 {
            return Err("response size limit exceeded");
        }
        let mut events = Vec::new();
        if self.text.is_empty() {
            if self.messages() {
                events.push(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}));
            } else {
                events.push(json!({"type":"response.output_item.added","output_index":0,
                    "item":{"id":self.message_id,"type":"message","role":"assistant","content":[],"status":"in_progress"}}));
                events.push(json!({"type":"response.content_part.added","item_id":self.message_id,
                    "output_index":0,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}));
            }
        }
        self.text.push_str(&delta);
        events.push(if self.messages() {
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":delta}})
        } else {
            json!({"type":"response.output_text.delta","item_id":self.message_id,"output_index":0,"content_index":0,"delta":delta})
        });
        Ok(events)
    }

    pub fn finish(&self) -> Checked<(Vec<Value>, Value)> {
        if !self.completed {
            return Err(acp::CLOSED);
        }
        // ACP reports credits, not exact token counts. Messages requires
        // numeric usage fields; Responses permits a null usage field.
        if self.messages() {
            let usage = json!({"input_tokens":0,"output_tokens":0});
            let body = json!({"id":self.id,"type":"message","role":"assistant","model":self.model,
                "content":[{"type":"text","text":self.text}],"stop_reason":"end_turn","stop_sequence":null,"usage":usage});
            let events = vec![
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":usage}),
                json!({"type":"message_stop"}),
            ];
            Ok((events, body))
        } else {
            let part = json!({"type":"output_text","text":self.text,"annotations":[]});
            let item = json!({"type":"message","id":self.message_id,"role":"assistant","status":"completed","content":[part]});
            let mut body = self.envelope("completed", json!([item]));
            body["usage"] = Value::Null;
            let events = vec![
                json!({"type":"response.output_text.done","item_id":self.message_id,"output_index":0,"content_index":0,"text":self.text}),
                json!({"type":"response.content_part.done","item_id":self.message_id,"output_index":0,"content_index":0,"part":part}),
                json!({"type":"response.output_item.done","output_index":0,"item":item}),
                json!({"type":"response.completed","response":body}),
            ];
            Ok((events, body))
        }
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
