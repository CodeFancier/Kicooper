//! Single-turn, text-only ACP client for the local Kiro CLI.
//!
//! Only browser-backed sessions answer Kiro's access-token callback. No filesystem,
//! terminal, MCP or approval service is provided by this client. Kiro's own
//! built-ins run in the agent, outside that client boundary.
//! An untrusted workspace and the optional shell sandbox are not process isolation.

use crate::{Checked, browser::Account};
use futures_util::Stream;
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::mpsc,
    time::{Instant, timeout, timeout_at},
};

const MAX_LINE: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const MAX_INPUT: usize = 4 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const MODEL_UPDATE_WAIT: Duration = Duration::from_millis(1500);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const TURN_TIMEOUT: Duration = Duration::from_secs(300);

const INVALID: &str = "invalid Kiro CLI ACP response";
pub(crate) const CLOSED: &str = "Kiro CLI connection interrupted";
pub(crate) const DENIED: &str = "Kiro CLI tool use and client operations are disabled";
pub(crate) const LOGIN: &str = "Kiro CLI authentication required; run kiro-cli login";
pub(crate) const BROWSER_LOGIN: &str = "Kiro 浏览器登录验证失败，请在 Kicooper 中重新登录";
pub(crate) const NO_CALLBACK: &str =
    "Kiro CLI 未请求浏览器登录授权，请升级至支持 --auth-method client 的版本";
const GET_TOKEN: &str = "_kiro/auth/getAccessToken";
pub(crate) const TIMEOUT: &str = "Kiro CLI timeout";
pub(crate) const RATE_LIMITED: &str = "Kiro rate limit reached, try again later";
const TOO_LARGE: &str = "Kiro CLI response exceeded the size limit";

pub(crate) enum Event {
    Text(String),
    Completed { credits: Option<f64> },
}

struct BrowserAuth {
    account: Account,
    served: bool,
}

/// An isolated CLI instance. Its stdout, stdin and temporary directory are
/// owned by one request, including when the client disconnects mid-stream.
pub struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    cwd: TempDir,
    remaining: usize,
    line: Vec<u8>,
    id: String,
    next_id: u64,
    models: Models,
    sandboxed: bool,
    credits: Option<f64>,
    browser: Option<BrowserAuth>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // On Unix the CLI may launch a separate engine. Kill our private group
        // while its leader is still owned by Child, before its PID can be reused.
        #[cfg(unix)]
        if let Some(pid) = self.child.id().filter(|pid| *pid > 1) {
            // SAFETY: process_group(0) below makes this child its own group leader.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
        // Also handles Windows and a child that exited the group. Tokio reaps it.
        let _ = self.child.start_kill();
    }
}

fn rpc_error(error: &Value, browser: bool) -> &'static str {
    // Never return raw error messages, stderr, session paths or credential data.
    if error["code"].as_i64() == Some(429) {
        return RATE_LIMITED;
    }
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(error["code"].as_i64(), Some(-32000 | 401 | 403))
        || [
            "authentication",
            "unauthorized",
            "unauthenticated",
            "login",
            "log in",
            "sign in",
        ]
        .iter()
        .any(|word| message.contains(word))
    {
        if browser { BROWSER_LOGIN } else { LOGIN }
    } else {
        "Kiro CLI request failed"
    }
}

#[derive(Default)]
struct Models {
    current: Option<String>,
    ids: Vec<String>,
    config_id: Option<String>,
}

fn identifier(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic()))
}

fn completion_credits(meta: &Value) -> Checked<Option<f64>> {
    // Missing or null lists are optional. A malformed list can hide tool use
    // and must fail the turn before a later completion can replace it.
    fn optional_list(value: &Value) -> Checked<&[Value]> {
        match value {
            Value::Null => Ok(&[]),
            Value::Array(items) => Ok(items),
            _ => Err(INVALID),
        }
    }

    let mut total = None;
    for summary in optional_list(&meta["promptTurnSummaries"])? {
        if !summary.is_object() {
            return Err(INVALID);
        }
        if !optional_list(&summary["usedTools"])?.is_empty() {
            return Err(DENIED);
        }
        if matches!(summary["unit"].as_str(), Some("credit" | "credits"))
            && let Some(value) = summary["usage"]
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
        {
            *total.get_or_insert(0.0) += value;
        }
    }
    if matches!(
        meta["status"].as_str(),
        Some("failed" | "cancelled" | "aborted" | "error")
    ) {
        return Err("Kiro CLI did not complete the turn");
    }
    Ok(total.filter(|value| value.is_finite()))
}

impl Models {
    fn parse(result: &Value) -> Self {
        let config = result["configOptions"]
            .as_array()
            .and_then(|options| {
                options
                    .iter()
                    .find(|opt| opt["id"] == "model" || opt["category"] == "model")
            })
            .unwrap_or(&Value::Null);
        let current = identifier(&config["currentValue"])
            .or_else(|| identifier(&result["models"]["currentModelId"]));
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in config["options"].as_array().into_iter().flatten() {
            // ACP select options may be grouped. Never expose names or metadata as IDs.
            let group = entry["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(entry));
            for option in group {
                if let Some(value) = identifier(&option["value"])
                    && seen.insert(value)
                {
                    ids.push(value.to_owned());
                }
            }
        }
        Self {
            current: current.map(str::to_owned),
            ids,
            config_id: identifier(&config["id"]).map(str::to_owned),
        }
    }
}

impl Session {
    fn spawn(binary: &Path, browser: Option<&Account>) -> Checked<Self> {
        if !binary.is_absolute() {
            return Err("Kiro CLI requires an absolute executable path");
        }
        let cwd = tempfile::Builder::new()
            .prefix("kicooper-acp-")
            .tempdir()
            .map_err(|_| "cannot create Kiro CLI workspace")?;
        let mut command = crate::cli_identity::command(binary);
        command
            .args([
                "acp",
                "--agent-engine",
                "v3",
                "--auth-method",
                if browser.is_some() { "client" } else { "cli" },
                "--workspace-trust",
                "untrusted",
            ])
            .current_dir(cwd.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|_| "cannot start Kiro CLI")?;
        Ok(Self {
            stdin: child.stdin.take().ok_or(CLOSED)?,
            stdout: BufReader::new(child.stdout.take().ok_or(CLOSED)?),
            child,
            cwd,
            remaining: MAX_OUTPUT,
            line: Vec::new(),
            id: String::new(),
            next_id: 3,
            models: Models::default(),
            sandboxed: false,
            credits: None,
            browser: browser.map(|account| BrowserAuth {
                account: account.clone(),
                served: false,
            }),
        })
    }

    /// Start an authenticated ACP session without submitting a prompt.
    pub async fn connect(binary: &Path, browser: Option<&Account>) -> Checked<Self> {
        let mut session = Self::spawn(binary, browser)?;
        timeout(CONNECT_TIMEOUT, async {
            let sandbox = session.initialize().await?;
            session.new_session(sandbox).await
        })
        .await
        .map_err(|_| TIMEOUT)??;
        Ok(session)
    }

    /// This account RPC only needs the handshake. Never send /usage as a prompt.
    pub(crate) async fn account_usage(binary: &Path, browser: Option<&Account>) -> Checked<Value> {
        let mut client = Self::spawn(binary, browser)?;
        timeout(CONNECT_TIMEOUT, async {
            client.initialize().await?;
            client
                .send(json!({
                    "jsonrpc":"2.0", "id":2, "method":"_kiro/account/getUsage", "params":{}
                }))
                .await?;
            client.authenticated_result().await
        })
        .await
        .map_err(|_| TIMEOUT)?
    }

    // Some relays complete initialize and session/new even without a valid
    // credential. Only trust session or usage results after THIS process
    // requested and received the chosen browser account's access token.
    async fn authenticated_result(&mut self) -> Checked<Value> {
        let result = self.receive(2, None).await?;
        if self.awaiting_callback() {
            return Err(NO_CALLBACK);
        }
        Ok(result)
    }

    fn awaiting_callback(&self) -> bool {
        self.browser.as_ref().is_some_and(|auth| !auth.served)
    }

    fn connection_error(&self) -> &'static str {
        // Older relays can exit immediately on an unsupported --auth-method.
        if self.awaiting_callback() {
            NO_CALLBACK
        } else {
            CLOSED
        }
    }

    pub fn model(&self) -> Option<&str> {
        self.models.current.as_deref()
    }

    pub fn models(&self) -> &[String] {
        &self.models.ids
    }

    pub async fn select_model(&mut self, model: &str) -> Checked<()> {
        if self.model() == Some(model) {
            return Ok(());
        }
        if !self.models.ids.iter().any(|id| id == model) {
            return Err("Kiro CLI model not available");
        }
        let config_id = self.models.config_id.as_deref().ok_or(INVALID)?;
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({
            "jsonrpc":"2.0", "id":id, "method":"session/set_config_option",
            "params":{"sessionId":self.id, "configId":config_id, "value":model}
        }))
        .await?;
        let result = timeout(CONNECT_TIMEOUT, self.receive(id, None))
            .await
            .map_err(|_| TIMEOUT)??;
        self.models = Models::parse(&result);
        if self.model() != Some(model) {
            return Err("Kiro CLI did not confirm the requested model");
        }
        Ok(())
    }

    /// Whether the agent advertised sessionSandbox and accepted a session
    /// requesting localSandbox. This applies to shell commands only.
    pub fn sandboxed(&self) -> bool {
        self.sandboxed
    }

    async fn initialize(&mut self) -> Checked<bool> {
        self.send(json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{
                "protocolVersion":1,
                "clientInfo":{"name":"Kicooper","version":env!("CARGO_PKG_VERSION")},
                "clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}
            }
        })).await?;
        let init = self.receive(1, None).await?;
        if init["protocolVersion"] != 1 {
            return Err(INVALID);
        }
        Ok(init["agentCapabilities"]["_meta"]["kiro"]["sessionSandbox"] == true)
    }

    async fn new_session(&mut self, sandbox: bool) -> Checked<()> {
        let mut params = json!({"cwd":self.cwd.path().to_str().ok_or(INVALID)?,
            "mcpServers":[], "additionalDirectories":[]});
        if sandbox {
            params["_meta"] = json!({"kiro":{"localSandbox":true}});
        }
        self.send(json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":params}))
            .await?;
        let result = self.authenticated_result().await?;
        let id = result["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
            .ok_or(INVALID)?;
        if !self.id.is_empty() && self.id != id {
            return Err(INVALID);
        }
        self.id = id.to_owned();
        let models = Models::parse(&result);
        if !models.ids.is_empty() || self.models.ids.is_empty() {
            self.models = models;
        }
        self.sandboxed = sandbox;
        // Some V3 launches publish the model list asynchronously, either side
        // of the session/new response. Never submit a prompt to discover it.
        let deadline = Instant::now() + MODEL_UPDATE_WAIT;
        while self.models.ids.is_empty() && Instant::now() < deadline {
            let Ok(message) = timeout_at(deadline, self.read()).await else {
                break;
            };
            if self.notification(&message?).await?.is_some() {
                return Err(INVALID);
            }
        }
        Ok(())
    }

    async fn send(&mut self, message: Value) -> Checked<()> {
        let mut line = serde_json::to_vec(&message).map_err(|_| INVALID)?;
        if line.len() > MAX_INPUT {
            return Err("Kiro CLI request exceeded the size limit");
        }
        line.push(b'\n');
        timeout(Duration::from_secs(10), self.stdin.write_all(&line))
            .await
            .map_err(|_| TIMEOUT)?
            .map_err(|_| self.connection_error())
    }

    async fn read(&mut self) -> Checked<Value> {
        // read_until is cancellation-safe if partial bytes stay with the session
        // when our short model-discovery window expires between pipe writes.
        let mut reader = (&mut self.stdout).take((MAX_LINE + 1 - self.line.len()) as u64);
        timeout(IDLE_TIMEOUT, reader.read_until(b'\n', &mut self.line))
            .await
            .map_err(|_| TIMEOUT)?
            .map_err(|_| self.connection_error())?;
        self.remaining = self
            .remaining
            .checked_sub(self.line.len())
            .ok_or(TOO_LARGE)?;
        if self.line.len() > MAX_LINE {
            return Err(TOO_LARGE);
        }
        if self.line.last() != Some(&b'\n') {
            return Err(self.connection_error());
        }
        let message: Value = serde_json::from_slice(&self.line).map_err(|_| INVALID)?;
        self.line.clear();
        if message["jsonrpc"] != "2.0" {
            return Err(INVALID);
        }
        Ok(message)
    }

    async fn refuse(&mut self, method: &str, id: &Value) -> &'static str {
        // Cancellation cannot accidentally select a persistent permission.
        let reply = if method == "session/request_permission" {
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not available"}})
        };
        let _ = self.send(reply).await;
        if method == GET_TOKEN { LOGIN } else { DENIED }
    }

    async fn token_request(&mut self, request: &Value) -> Checked<()> {
        let id = &request["id"];
        if !(id.is_i64() || id.is_u64() || id.is_string())
            || !request["params"]
                .as_object()
                .is_some_and(|params| params.is_empty())
            || request.get("result").is_some()
            || request.get("error").is_some()
        {
            return Err(INVALID);
        }
        let auth = self.browser.as_ref().ok_or(LOGIN)?;
        let result = match auth.account.callback().await {
            Ok(result) => result,
            Err(error) => {
                let (code, message, reason) = if error == crate::browser::THROTTLED {
                    (-32603, "Token temporarily unavailable", RATE_LIMITED)
                } else {
                    (-32000, "Browser sign-in required", BROWSER_LOGIN)
                };
                let _ = self
                    .send(json!({
                        "jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}
                    }))
                    .await;
                return Err(reason);
            }
        };
        self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await?;
        if let Some(auth) = &mut self.browser {
            auth.served = true;
        }
        Ok(())
    }

    async fn receive(
        &mut self,
        id: u64,
        output: Option<&mpsc::Sender<Checked<Event>>>,
    ) -> Checked<Value> {
        let mut sent_text = false;
        loop {
            let mut message = self.read().await?;
            if message.get("method").is_some() {
                if let Some(text) = self.notification(&message).await? {
                    output
                        .ok_or(INVALID)?
                        .send(Ok(Event::Text(text)))
                        .await
                        .map_err(|_| CLOSED)?;
                    sent_text = true;
                }
                continue;
            }
            if message["id"] != id {
                return Err(INVALID);
            }
            if let Some(error) = message.get("error") {
                return Err(rpc_error(error, self.browser.is_some()));
            }
            if output.is_some() && !sent_text {
                return Err("Kiro CLI returned no text");
            }
            return message
                .get_mut("result")
                .filter(|r| r.is_object())
                .map(Value::take)
                .ok_or(INVALID);
        }
    }

    async fn notification(&mut self, message: &Value) -> Checked<Option<String>> {
        let method = message["method"].as_str().ok_or(INVALID)?;
        if method == GET_TOKEN && self.browser.is_some() {
            self.token_request(message).await?;
            return Ok(None);
        }
        if let Some(request_id) = message.get("id") {
            return Err(self.refuse(method, request_id).await);
        }
        if method == GET_TOKEN {
            return Err(LOGIN);
        }
        if method == "session/request_permission"
            || method.starts_with("fs/")
            || method.starts_with("terminal/")
            || method == "_kiro/openExternalUrl"
        {
            return Err(DENIED);
        }
        if method != "session/update" {
            return Ok(None);
        }
        let params = &message["params"];
        let update = &params["update"];
        let kind = update["sessionUpdate"].as_str().ok_or(INVALID)?;
        if kind.starts_with("tool_call") {
            return Err(DENIED);
        }
        if !self.id.is_empty() && params["sessionId"] != self.id {
            return Err(INVALID);
        }
        if kind == "config_option_update" {
            if self.id.is_empty() {
                self.id = params["sessionId"].as_str().ok_or(INVALID)?.to_owned();
            }
            self.models = Models::parse(update);
        }
        let meta = &update["_meta"]["kiro"];
        if kind == "session_info_update" && meta["kind"] == "turn_completion" {
            // A repeated turn snapshot replaces the earlier one. Context-window
            // percentages are not token counts and must never become usage.
            self.credits = completion_credits(meta)?;
        }
        // Never relay user echoes, thought chunks, status or other metadata.
        if kind != "agent_message_chunk" {
            return Ok(None);
        }
        let content = &update["content"];
        if content["type"] != "text" {
            return Err(DENIED);
        }
        let text = content["text"].as_str().ok_or(INVALID)?;
        Ok((!text.is_empty()).then(|| text.to_owned()))
    }

    async fn run(&mut self, text: String, output: &mpsc::Sender<Checked<Event>>) -> Checked<Event> {
        if text.len() > MAX_INPUT {
            return Err("Kiro CLI request exceeded the size limit");
        }
        self.credits = None;
        self.send(json!({
            "jsonrpc":"2.0", "id":self.next_id, "method":"session/prompt",
            "params":{"sessionId":self.id, "prompt":[{"type":"text","text":text}]}
        }))
        .await?;
        let result = self.receive(self.next_id, Some(output)).await?;
        if result["stopReason"] != "end_turn" {
            return Err("Kiro CLI did not complete the turn");
        }
        Ok(Event::Completed {
            credits: self.credits,
        })
    }

    pub(crate) fn prompt(
        mut self,
        text: String,
    ) -> impl Stream<Item = Checked<Event>> + Send + 'static {
        async_stream::stream! {
            let (tx, mut rx) = mpsc::channel(8);
            // Keep the deadline effective even when downstream stops reading.
            // Dropping the stream closes rx and cancels the in-flight CLI turn.
            tokio::spawn(async move {
                let result = tokio::select! {
                    biased;
                    _ = tx.closed() => return,
                    result = timeout(TURN_TIMEOUT, self.run(text, &tx)) => result.unwrap_or(Err(TIMEOUT)),
                };
                drop(self);
                let _ = tx.send(result).await;
            });
            while let Some(event) = rx.recv().await {
                yield event;
            }
        }
    }
}

#[test]
fn rpc_rate_limits_require_a_numeric_code() {
    for browser in [false, true] {
        let error = json!({"code":429,"message":"private login diagnostic"});
        assert_eq!(rpc_error(&error, browser), RATE_LIMITED);
        for code in [json!("429"), json!(-32603), Value::Null] {
            let error = json!({"code":code,"message":"429 Too Many Requests"});
            assert_eq!(rpc_error(&error, browser), "Kiro CLI request failed");
        }
        let auth = json!({"code":-32000,"message":"429 Too Many Requests"});
        assert_eq!(
            rpc_error(&auth, browser),
            if browser { BROWSER_LOGIN } else { LOGIN }
        );
    }
}

#[test]
fn completion_requires_well_formed_tool_metadata() {
    for meta in [
        json!({}),
        json!({"promptTurnSummaries": null}),
        json!({"promptTurnSummaries": []}),
    ] {
        assert_eq!(completion_credits(&meta), Ok(None));
    }
    let valid = json!({"promptTurnSummaries":[
        {"unit":"credit","usage":0.25,"usedTools":null},
        {"unit":"credit","usage":0.5,"usedTools":[]}
    ]});
    assert_eq!(completion_credits(&valid), Ok(Some(0.75)));
    for summaries in [
        json!({"usedTools":["read_file"]}),
        json!([null]),
        json!([{"unit":"credit","usage":1}, {"usedTools":"read_file"}]),
    ] {
        let meta = json!({"promptTurnSummaries":summaries});
        assert_eq!(completion_credits(&meta), Err(INVALID));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    // An executable fixture exercises the real pipes, process lifetime and cwd.
    // It never starts the installed CLI or contacts a remote service.
    fn fake(script: &str) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake kiro-cli");
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        (dir, path)
    }

    async fn ready(script: &str) -> Session {
        let handshake = r#"
[ "$*" = 'acp --agent-engine v3 --auth-method cli --workspace-trust untrusted' ]
[ -z "${KIRO_API_KEY+x}" ]
IFS= read -r init
case "$init" in *'"method":"initialize"'*) ;; *) exit 1 ;; esac
case "$init" in *'"clientInfo":{"name":"Kicooper"'*) ;; *) exit 1 ;; esac
case "$init" in *'"readTextFile":false'*'"writeTextFile":false'*'"terminal":false'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"_meta":{"kiro":{"sessionSandbox":true}}}}}'
IFS= read -r new
case "$new" in *'"method":"session/new"'*'"localSandbox":true'*'"mcpServers":[]'*) ;; *) exit 1 ;; esac
case "$new" in *"kicooper-acp-"*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"available_commands_update"}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[{"id":"model","currentValue":"auto","options":[{"value":"auto"},{"group":"other","name":"Do not expose","options":[{"value":"small"},{"value":"auto"}]}]}]}}'
IFS= read -r request
"#;
        let (_temp, binary) = fake(&format!("{handshake}\n{script}"));
        Session::connect(&binary, None).await.unwrap()
    }

    #[tokio::test]
    async fn selects_advertised_models_and_relays_text_only() {
        let mut session = ready(r#"
case "$request" in *'"method":"session/set_config_option"'*'"configId":"model"'*'"value":"small"'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","currentValue":"small","options":[{"value":"small"}]}]}}'
IFS= read -r prompt
case "$prompt" in *'"method":"session/prompt"'*'"text":"Hello 中文"'*'"sessionId":"s"'*) ;; *) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"internal"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello "}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"世界"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"session_info_update","_meta":{"kiro":{"kind":"context_usage","usagePercentage":31}}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"session_info_update","_meta":{"kiro":{"kind":"turn_completion","promptTurnSummaries":[{"unit":"credit","usage":0.25},{"unit":"credit","usage":0.5},{"unit":"token","usage":500}]}}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
"#).await;
        assert!(session.sandboxed());
        assert_eq!(session.model(), Some("auto"));
        assert_eq!(session.models(), ["auto", "small"]);
        assert!(session.select_model("not-offered").await.is_err());
        session.select_model("small").await.unwrap();
        assert_eq!(session.model(), Some("small"));
        let mut output = Box::pin(session.prompt("Hello 中文".into()));
        for expected in ["Hello ", "世界"] {
            assert!(matches!(output.next().await, Some(Ok(Event::Text(text))) if text == expected));
        }
        assert!(matches!(
            output.next().await,
            Some(Ok(Event::Completed {
                credits: Some(0.75)
            }))
        ));
        assert!(output.next().await.is_none());
    }

    #[tokio::test]
    async fn captures_model_updates_before_and_after_the_session_reply() {
        let init = r#"
IFS= read -r init
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r new
"#;
        let update = r#"printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"config_option_update","configOptions":[{"id":"model","currentValue":"late","options":[{"value":"late"}]}]}}}'"#;
        let reply = r#"printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[]}}'"#;
        for (first, second) in [(update, reply), (reply, update)] {
            let (_temp, binary) = fake(&format!("{init}\n{first}\n{second}\nIFS= read -r request"));
            let session = Session::connect(&binary, None).await.unwrap();
            assert_eq!(session.models(), ["late"]);
            assert_eq!(session.model(), Some("late"));
            assert!(!session.sandboxed());
        }
    }

    #[tokio::test]
    async fn model_timeout_keeps_partial_pipe_bytes_for_the_next_read() {
        let (_temp, binary) = fake(
            r#"
IFS= read -r init
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r new
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'
printf '%s' '{"jsonrpc":"2.0","method":"session/'
IFS= read -r prompt
printf '%s\n' 'update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#,
        );
        let session = Session::connect(&binary, None).await.unwrap();
        assert!(session.models().is_empty());
        let mut stream = Box::pin(session.prompt("hello".into()));
        assert!(matches!(stream.next().await, Some(Ok(Event::Text(text))) if text == "ok"));
        assert!(matches!(
            stream.next().await,
            Some(Ok(Event::Completed { credits: None }))
        ));
    }

    #[tokio::test]
    async fn denies_client_requests_and_tool_notifications() {
        for message in [
            json!({"id":"q", "method":"session/request_permission", "params":{"options":[{"kind":"allow_once","optionId":"yes"}]}}),
            json!({"id":19, "method":"fs/read_text_file", "params":{"path":"/unreadable"}}),
            json!({"id":20, "method":"terminal/create", "params":{"command":"blocked"}}),
            json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call"}}}),
            json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call_update"}}}),
            json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"session_info_update","_meta":{"kiro":{"kind":"turn_completion","promptTurnSummaries":[{"usedTools":["read_file"]}]}}}}}),
        ] {
            let mut message = message;
            message["jsonrpc"] = json!("2.0");
            let session = ready(&format!("printf '%s\\n' '{message}'\nIFS= read -r reply")).await;
            let mut stream = Box::pin(session.prompt("request".into()));
            assert!(matches!(stream.next().await, Some(Err(DENIED))));
            assert!(stream.next().await.is_none());
        }
    }

    #[tokio::test]
    async fn never_converts_truncation_or_invalid_frames_to_success() {
        for response in [
            "",
            "not-json",
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"sensitive"}}"#,
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"cross-session"}}}}"#,
        ] {
            let session = ready(&format!("echo '{response}'")).await;
            let mut stream = Box::pin(session.prompt("text".into()));
            assert!(
                matches!(stream.next().await, Some(Err(error)) if !error.contains("sensitive"))
            );
        }
        let session = ready("dd if=/dev/zero bs=65536 count=17 2>/dev/null").await;
        let mut stream = Box::pin(session.prompt("text".into()));
        assert!(matches!(stream.next().await, Some(Err(TOO_LARGE))));
    }

    #[tokio::test]
    async fn refuses_malformed_browser_callbacks_and_all_cli_token_requests() {
        let account = Account::fixture();
        for request in [
            json!({"id":1, "params":{"sessionId":"s"}}),
            json!({"id":1, "params":[]}),
            json!({"id":1, "params":null}),
            json!({"id":1}),
            json!({"id":1, "params":{}, "result":{}}),
            json!({"id":1, "params":{}, "error":{}}),
            json!({"id":null, "params":{}}),
            json!({"id":{}, "params":{}}),
            json!({"params":{}}),
        ] {
            let mut request = request;
            request["jsonrpc"] = json!("2.0");
            request["method"] = json!(GET_TOKEN);
            let (_temp, binary) = fake(&format!(
                "IFS= read -r init\nprintf '%s\\n' '{request}'\nIFS= read -r answer"
            ));
            assert!(matches!(
                Session::connect(&binary, Some(&account)).await,
                Err(INVALID)
            ));
        }
        let (_temp, binary) = fake(
            r#"
IFS= read -r init
printf '%s\n' '{"jsonrpc":"2.0","method":"_kiro/auth/getAccessToken","id":"q","params":{}}'
IFS= read -r answer
"#,
        );
        assert!(matches!(Session::connect(&binary, None).await, Err(LOGIN)));
    }

    #[tokio::test]
    async fn signed_out_cli_reports_an_actionable_static_error() {
        let (_temp, binary) = fake(
            r#"
IFS= read -r init
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r new
case "$new" in *localSandbox*) exit 1 ;; esac
printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"sensitive"}}'
"#,
        );
        assert!(matches!(Session::connect(&binary, None).await, Err(LOGIN)));
    }

    #[tokio::test]
    async fn dropping_a_stream_kills_the_process_and_removes_its_workspace() {
        let session = ready(r#"
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"started"}}}}'
exec sleep 60
"#).await;
        let cwd = session.cwd.path().to_owned();
        let pid = session.child.id().unwrap();
        let mut stream = Box::pin(session.prompt("text".into()));
        assert!(matches!(stream.next().await, Some(Ok(Event::Text(_)))));
        drop(stream);
        timeout(Duration::from_secs(3), async {
            loop {
                // SAFETY: signal 0 only tests for the existence of the child.
                if !cwd.exists() && unsafe { libc::kill(pid as libc::pid_t, 0) } == -1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
