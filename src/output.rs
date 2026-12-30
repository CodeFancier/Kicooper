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

// ACP reports credits. Messages requires numeric token counts even when unknown.
fn message_usage() -> Value {
    json!({"input_tokens":0,"output_tokens":0})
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
    fn envelope(&self, status: &str) -> Value {
        json!({"id":self.id,"object":"response","created_at":self.created,"model":self.model,"status":status,
            "output":[],"error":null,"incomplete_details":null})
    }
    pub fn start(&self) -> Value {
        if self.messages() {
            json!({"type":"message_start","message":{"id":self.id,"type":"message","role":"assistant","model":self.model,"content":[],
                "stop_reason":null,"stop_sequence":null,"usage":message_usage()}})
        } else {
            json!({"type":"response.created","response":self.envelope("in_progress")})
        }
    }
    pub fn number(&mut self, mut v: Value) -> Value {
        if !self.messages() {
            v["sequence_number"] = self.seq.into();
            self.seq += 1;
        }
        v
    }

    pub fn accept(&mut self, event: &Event) -> Checked<()> {
        if self.completed {
            return Err("unexpected event after CLI completion");
        }
        match event {
            Event::Completed { credits } => {
                self.completed = true;
                self.credits = *credits;
            }
            Event::Text(delta) => {
                if self.text.len().saturating_add(delta.len()) > 4 * 1024 * 1024 {
                    return Err("response size limit exceeded");
                }
                self.text.push_str(delta);
            }
        }
        Ok(())
    }

    pub fn accept_stream(&mut self, event: &Event) -> Checked<Vec<Value>> {
        let first = self.text.is_empty();
        self.accept(event)?;
        let Event::Text(delta) = event else {
            return Ok(Vec::new());
        };
        let mut events = Vec::new();
        if first {
            if self.messages() {
                events.push(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}));
            } else {
                events.push(json!({"type":"response.output_item.added","output_index":0,
                    "item":{"id":self.message_id,"type":"message","role":"assistant","content":[],"status":"in_progress"}}));
                events.push(json!({"type":"response.content_part.added","item_id":self.message_id,
                    "output_index":0,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}));
            }
        }
        events.push(if self.messages() {
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":delta}})
        } else {
            json!({"type":"response.output_text.delta","item_id":self.message_id,"output_index":0,"content_index":0,"delta":delta})
        });
        Ok(events)
    }

    fn completed_response(&self) -> Value {
        let mut body = self.envelope("completed");
        body["output"] = json!([{
            "type":"message","id":self.message_id,"role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":self.text,"annotations":[]}]
        }]);
        body["usage"] = Value::Null;
        body
    }

    fn ensure_completed(&self) -> Checked<()> {
        self.completed.then_some(()).ok_or(acp::CLOSED)
    }

    pub fn finish_json(&self) -> Checked<Value> {
        self.ensure_completed()?;
        if self.messages() {
            Ok(json!({
                "id":self.id,"type":"message","role":"assistant","model":self.model,
                "content":[{"type":"text","text":self.text}],"stop_reason":"end_turn","stop_sequence":null,
                "usage":message_usage()
            }))
        } else {
            Ok(self.completed_response())
        }
    }

    pub fn finish_stream(&self) -> Checked<Vec<Value>> {
        self.ensure_completed()?;
        if self.messages() {
            Ok(vec![
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":message_usage()}),
                json!({"type":"message_stop"}),
            ])
        } else {
            let mut completed = json!({"type":"response.completed"});
            completed["response"] = self.completed_response();
            let item = &completed["response"]["output"][0];
            Ok(vec![
                json!({"type":"response.output_text.done","item_id":self.message_id,"output_index":0,"content_index":0,"text":self.text}),
                json!({"type":"response.content_part.done","item_id":self.message_id,"output_index":0,"content_index":0,"part":item["content"][0]}),
                json!({"type":"response.output_item.done","output_index":0,"item":item}),
                completed,
            ])
        }
    }

    pub fn failed(&self, reason: &str) -> Value {
        let limited = reason == acp::RATE_LIMITED;
        if self.messages() {
            let kind = if limited {
                "rate_limit_error"
            } else {
                "api_error"
            };
            json!({"type":"error","error":{"type":kind,"message":reason}})
        } else {
            let mut body = self.envelope("failed");
            let code = if limited {
                "rate_limit_exceeded"
            } else {
                "server_error"
            };
            body["error"] = json!({"code":code,"message":reason});
            json!({"type":"response.failed","response":body})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_and_streaming_require_completion_and_reject_late_text() {
        for protocol in [Protocol::Messages, Protocol::Responses] {
            let mut output = Output::new(protocol, "fast".into());
            let text = Event::Text("hello".into());
            output.accept(&text).unwrap();
            assert_eq!(output.finish_json().unwrap_err(), acp::CLOSED);
            assert_eq!(output.finish_stream().unwrap_err(), acp::CLOSED);
            output
                .accept(&Event::Completed {
                    credits: Some(0.25),
                })
                .unwrap();
            assert!(output.accept(&text).is_err());
            assert!(output.accept_stream(&text).is_err());
            assert_eq!(output.text, "hello");
            assert_eq!(output.credits, Some(0.25));
        }
    }
}
