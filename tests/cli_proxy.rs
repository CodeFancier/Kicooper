#![cfg(unix)]

use kicooper::{cli_identity, cli_proxy::Proxy};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use tempfile::TempDir;
use tokio::net::TcpStream;

// Sidecar files next to this executable let the test simulate a changed login
// and inspect what actually reached ACP, even though every run has a new cwd.
const CLI: &str = r#"#!/bin/sh
set -eu
if [ "$*" = "whoami --format json" ]; then
    exec cat "$0.identity"
fi
[ "$1" = acp ]
echo connect >> "$0.sessions"
IFS= read -r init
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r new
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"mock","configOptions":[{"id":"model","currentValue":"fast","options":[{"value":"fast"}]}]}}'
IFS= read -r prompt
printf '%s\n' "$prompt" >> "$0.prompts"
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello "}}}}'
case "$prompt" in *'"text":"wait"'*) IFS= read -r wait ;; esac
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"世界"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#;

struct Gateway {
    proxy: Proxy,
    dir: TempDir,
    client: Client,
}

impl Gateway {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("kiro-cli");
        fs::write(&binary, CLI).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.path().join("kiro-cli.prompts"), "").unwrap();
        fs::write(
            dir.path().join("kiro-cli.identity"),
            r#"{"accountType":"SocialGoogle","email":"first@example.org"}"#,
        )
        .unwrap();
        let identity = cli_identity::read(&binary).await.unwrap().unwrap();
        let proxy = Proxy::start(binary, identity, 0).await.unwrap();
        assert!(proxy.addr.ip().is_loopback() && proxy.running());
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap();
        Self { proxy, dir, client }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}/v1/{path}", self.proxy.addr)
    }

    fn post(&self, path: &str) -> RequestBuilder {
        let req = self.client.post(self.url(path));
        if path == "messages" {
            req.header("x-api-key", self.proxy.local_key())
                .header("anthropic-version", "2023-06-01")
        } else {
            req.bearer_auth(self.proxy.local_key())
        }
    }

    fn calls(&self, kind: &str) -> String {
        fs::read_to_string(self.dir.path().join(format!("kiro-cli.{kind}"))).unwrap()
    }

    async fn stop(self) {
        let addr = self.proxy.addr;
        self.proxy.stop().await;
        assert!(TcpStream::connect(addr).await.is_err());
    }
}

fn turn(path: &str, stream: bool) -> Value {
    if path == "messages" {
        json!({"model":"fast","stream":stream,"max_tokens":64,
               "messages":[{"role":"user","content":[{"type":"text","text":"private text"}]}]})
    } else {
        json!({"model":"kiro-default","stream":stream,"input":"private text","store":false})
    }
}

#[tokio::test]
async fn authenticates_and_serves_json_and_sse_through_fresh_cli_sessions() {
    let gateway = Gateway::start().await;
    let models = || gateway.client.get(gateway.url("models"));
    assert_eq!(models().send().await.unwrap().status(), 401);
    let list: Value = models()
        .bearer_auth(gateway.proxy.local_key())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["data"][0]["id"], "kiro-default");
    assert_eq!(list["data"][1]["id"], "fast");
    assert!(gateway.calls("prompts").is_empty());
    for path in ["messages", "responses"] {
        let body: Value = gateway
            .post(path)
            .json(&turn(path, false))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if path == "messages" {
            assert_eq!(body["stop_reason"], "end_turn");
            assert_eq!(body["content"][0]["text"], "Hello 世界");
        } else {
            assert_eq!(body["status"], "completed");
            assert_eq!(body["output"][0]["content"][0]["text"], "Hello 世界");
        }
        let response = gateway
            .post(path)
            .json(&turn(path, true))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let events: Vec<Value> = response
            .text()
            .await
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        let last = events.last().unwrap();
        let text: String = if path == "messages" {
            assert_eq!(events[0]["type"], "message_start");
            assert_eq!(last["type"], "message_stop");
            events
                .iter()
                .filter_map(|e| e["delta"]["text"].as_str())
                .collect()
        } else {
            assert_eq!(events[0]["type"], "response.created");
            assert_eq!(last["type"], "response.completed");
            events.iter().filter_map(|e| e["delta"].as_str()).collect()
        };
        assert_eq!(text, "Hello 世界");
    }
    assert_eq!(gateway.calls("sessions").lines().count(), 5); // Startup + four turns.
    let prompts = gateway.calls("prompts");
    assert_eq!(prompts.lines().count(), 4);
    for line in prompts.lines() {
        let rpc: Value = serde_json::from_str(line).unwrap();
        assert_eq!(rpc["method"], "session/prompt");
        assert_eq!(
            rpc["params"]["prompt"],
            json!([{"type":"text","text":"private text"}])
        );
    }
    let stats = gateway.proxy.snapshot();
    assert_eq!(stats["completed"], 4);
    assert_eq!(stats["active"], 0);
    for secret in [
        gateway.proxy.local_key(),
        "first@example.org",
        "private text",
        "Hello",
    ] {
        assert!(!stats.to_string().contains(secret));
    }
    gateway.stop().await;
}

#[tokio::test]
async fn rejects_invalid_keys_browser_requests_and_tools_before_opening_acp() {
    let gateway = Gateway::start().await;
    let sessions = gateway.calls("sessions");
    for path in ["messages", "responses"] {
        let mut body = turn(path, false);
        for request in [
            gateway
                .client
                .post(gateway.url(path))
                .bearer_auth("invalid"),
            gateway.post(path).header("Origin", "https://example.org"),
            gateway.post(path).header("sec-fetch-site", "same-origin"),
        ] {
            assert_eq!(request.json(&body).send().await.unwrap().status(), 401);
        }
        body["tools"] = if path == "messages" {
            json!([{"name":"read_file","input_schema":{"type":"object"}}])
        } else {
            json!([{"type":"function","name":"read_file","parameters":{"type":"object"}}])
        };
        assert_eq!(
            gateway
                .post(path)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        let mut history = turn(path, true);
        if path == "messages" {
            history["messages"][0]["content"] =
                json!([{"type":"tool_result","tool_use_id":"call","content":"secret"}]);
        } else {
            history["input"] =
                json!([{"type":"function_call_output","call_id":"call","output":"secret"}]);
        }
        assert_eq!(
            gateway
                .post(path)
                .json(&history)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(gateway.calls("sessions"), sessions);
    assert!(gateway.calls("prompts").is_empty());
    gateway.stop().await;
}

#[tokio::test]
async fn account_switch_stops_proxy_before_sending_the_next_prompt() {
    let gateway = Gateway::start().await;
    fs::write(
        gateway.dir.path().join("kiro-cli.identity"),
        r#"{"account":{"provider":"Google","email":"second@example.org"}}"#,
    )
    .unwrap();
    let response = gateway
        .post("responses")
        .json(&turn("responses", false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert!(!response.text().await.unwrap().contains("example.org"));
    assert!(!gateway.proxy.running());
    assert!(gateway.calls("prompts").is_empty());
    gateway.stop().await;
}

#[tokio::test]
async fn stopping_interrupts_a_live_stream_without_reporting_success() {
    let gateway = Gateway::start().await;
    let mut body = turn("responses", true);
    body["input"] = "wait".into();
    let mut response = gateway
        .post("responses")
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut stream = Vec::new();
    while !String::from_utf8_lossy(&stream).contains("Hello") {
        stream.extend_from_slice(&response.chunk().await.unwrap().unwrap());
    }
    assert_eq!(gateway.proxy.snapshot()["active"], 1);
    gateway.stop().await;
    stream.extend_from_slice(&response.bytes().await.unwrap());
    assert!(!String::from_utf8_lossy(&stream).contains("response.completed"));
}
