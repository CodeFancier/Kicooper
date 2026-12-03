use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq)]
pub enum Protocol {
    Messages,
    Responses,
}
pub type Checked<T> = Result<T, &'static str>;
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

#[derive(Default)]
struct Turn {
    assistant: bool,
    text: String,
    tools: Vec<Value>,
}
impl Turn {
    fn encode(self) -> Value {
        if self.assistant {
            let mut msg = json!({"content": self.text});
            if !self.tools.is_empty() {
                msg["toolUses"] = self.tools.into();
            }
            json!({"assistantResponseMessage":msg})
        } else {
            let mut msg = json!({"content": self.text,"origin":"KIRO_CLI"});
            if !self.tools.is_empty() {
                msg["userInputMessageContext"]["toolResults"] = self.tools.into();
            }
            json!({"userInputMessage":msg})
        }
    }
}

#[derive(Default)]
struct History {
    turns: Vec<Turn>,
    system: Vec<String>,
    calls: HashSet<String>,
    pending: HashSet<String>,
}
impl History {
    fn turn(&mut self, assistant: bool) -> &mut Turn {
        if self.turns.last().is_none_or(|t| t.assistant != assistant) {
            self.turns.push(Turn {
                assistant,
                ..Turn::default()
            });
        }
        self.turns.last_mut().unwrap()
    }
    fn call(&mut self, id: &str, name: &str, args: Value) -> Checked<()> {
        if !args.is_object() || id.is_empty() || name.is_empty() || !self.calls.insert(id.into()) {
            return Err("invalid or duplicate tool call");
        }
        self.pending.insert(id.into());
        self.turn(true)
            .tools
            .push(json!({"toolUseId":id,"name":name,"input":args}));
        Ok(())
    }
    fn result(&mut self, id: &str, content: &Value, error: bool) -> Checked<()> {
        if !self.pending.remove(id) {
            return Err("unmatched tool result");
        }
        self.turn(false).tools.push(
            json!({"toolUseId":id,"status":if error {"error"} else {"success"},
            "content":[{"text":text(content)?}]}),
        );
        Ok(())
    }
    fn message(&mut self, msg: &Value, protocol: Protocol) -> Checked<()> {
        let assistant = match string(msg, "role")? {
            "assistant" => true,
            "user" => false,
            "system" | "developer" if protocol == Protocol::Responses && self.turns.is_empty() => {
                self.system.push(text(&msg["content"])?);
                return Ok(());
            }
            _ => return Err("unsupported message role or instruction placement"),
        };
        let content = &msg["content"];
        if let Some(s) = content.as_str() {
            self.turn(assistant).text.push_str(s);
            return Ok(());
        }
        for part in content.as_array().ok_or("expected content blocks")? {
            match part["type"].as_str() {
                Some("text" | "output_text" | "input_text") => {
                    self.turn(assistant).text.push_str(string(part, "text")?)
                }
                Some("tool_use") if assistant && protocol == Protocol::Messages => {
                    self.call(
                        string(part, "id")?,
                        string(part, "name")?,
                        part["input"].clone(),
                    )?;
                }
                Some("tool_result") if !assistant && protocol == Protocol::Messages => self
                    .result(
                        string(part, "tool_use_id")?,
                        &part["content"],
                        part["is_error"].as_bool().unwrap_or(false),
                    )?,
                _ => return Err("unsupported message content block"),
            }
        }
        Ok(())
    }
}

pub fn payload(
    protocol: Protocol,
    req: &Value,
    model: &str,
    profile: Option<&str>,
) -> Checked<Value> {
    let mut history = History::default();
    let instruction = if protocol == Protocol::Messages {
        "system"
    } else {
        "instructions"
    };
    if !req[instruction].is_null() {
        history.system.push(text(&req[instruction])?);
    }
    let input = if protocol == Protocol::Messages {
        &req["messages"]
    } else {
        &req["input"]
    };
    if protocol == Protocol::Responses && input.is_string() {
        history.turn(false).text = text(input)?;
    } else {
        for item in input.as_array().ok_or("expected conversation array")? {
            match (protocol, item["type"].as_str()) {
                (Protocol::Responses, Some("function_call")) => history.call(
                    string(item, "call_id")?,
                    string(item, "name")?,
                    serde_json::from_str(string(item, "arguments")?)
                        .map_err(|_| "invalid function arguments")?,
                )?,
                (Protocol::Responses, Some("function_call_output")) => {
                    history.result(string(item, "call_id")?, &item["output"], false)?
                }
                (_, None | Some("message")) => history.message(item, protocol)?,
                _ => return Err("unsupported conversation item"),
            }
        }
    }
    if !history.pending.is_empty() {
        return Err("missing tool result");
    }
    let last = history
        .turns
        .pop()
        .filter(|t| !t.assistant)
        .ok_or("expected final user input or tool result")?;
    let mut current = last.encode();
    let user = &mut current["userInputMessage"];
    user["modelId"] = model.into();
    if let Some(tools) = req.get("tools") {
        let mut names = HashSet::new();
        let mut specs = Vec::new();
        for tool in tools.as_array().ok_or("expected tool array")? {
            if protocol == Protocol::Responses && tool["type"] != "function" {
                return Err("only function tools are supported");
            }
            if protocol == Protocol::Messages
                && tool.get("type").is_some()
                && tool["type"] != "custom"
            {
                return Err("unsupported tool type");
            }
            let name = string(tool, "name")?;
            if name.is_empty() || !names.insert(name) {
                return Err("empty or duplicate tool name");
            }
            let schema = &tool[if protocol == Protocol::Messages {
                "input_schema"
            } else {
                "parameters"
            }];
            if !schema.is_object() {
                return Err("expected JSON schema for tool");
            }
            specs.push(json!({"toolSpecification":{"name":name,"description":tool["description"].as_str().unwrap_or(""),"inputSchema":{"json":schema}}}));
        }
        if !specs.is_empty() {
            user["userInputMessageContext"]["tools"] = specs.into();
        }
    }
    let mut turns = Vec::new();
    if !history.system.is_empty() {
        turns.push(
            Turn {
                text: history.system.join("\n\n"),
                ..Turn::default()
            }
            .encode(),
        );
        turns.push(
            Turn {
                assistant: true,
                text: "Understood.".into(),
                ..Turn::default()
            }
            .encode(),
        );
    }
    turns.extend(history.turns.into_iter().map(Turn::encode));
    let mut body = json!({"conversationState":{"conversationId":Uuid::new_v4().to_string(),"chatTriggerType":"MANUAL",
        "agentTaskType":"vibe","history":turns,"currentMessage":current}});
    if let Some(p) = profile {
        body["profileArn"] = p.into();
    }
    Ok(body)
}
