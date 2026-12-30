#![cfg(unix)]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kicooper::{cli_identity, cli_proxy::Proxy, runtime_log::RuntimeLog};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{fs, net::SocketAddr, os::unix::fs::PermissionsExt, time::Duration};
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
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"mock","configOptions":[{"id":"model","currentValue":"fast","options":[{"value":"fast"},{"value":"external-1"}]}]}}'
IFS= read -r prompt
id=3
case "$prompt" in
    *'"method":"session/set_config_option"'*'"value":"external-1"'*)
        printf '%s\n' "$prompt" >> "$0.selections"
        if [ -f "$0.throttled" ]; then
            printf '%s\n' '{"jsonrpc":"2.0","id":3,"error":{"code":429,"message":"private model diagnostic"}}'
            exit 0
        fi
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"model","currentValue":"external-1","options":[{"value":"external-1"}]}]}}'
        id=4
        IFS= read -r prompt ;;
esac
printf '%s\n' "$prompt" >> "$0.prompts"
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello "}}}}'
case "$prompt" in
    *'"text":"wait"'*) IFS= read -r wait ;;
    *'"text":"interrupt"'*) exit 1 ;;
    *'"text":"throttle"'*)
        printf '%s\n' '{"jsonrpc":"2.0","id":3,"error":{"code":429,"message":"private-tool login diagnostic"}}'
        exit 0 ;;
    *'"text":"malformed-tools"'*)
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"session_info_update","_meta":{"kiro":{"kind":"turn_completion","promptTurnSummaries":[{"usedTools":{"name":"private-tool"}}]}}}}}'
        ;;
esac
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"世界"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock","update":{"sessionUpdate":"session_info_update","_meta":{"kiro":{"kind":"turn_completion","promptTurnSummaries":[{"unit":"credit","usage":0.25}]}}}}}'
printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
"#;

struct Fixture {
    proxy: Proxy,
    log: RuntimeLog,
    dir: TempDir,
    client: Client,
}

impl Fixture {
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
        let log = RuntimeLog::default();
        let proxy = Proxy::start_with_log(binary, identity, 0, log.clone())
            .await
            .unwrap();
        assert!(proxy.addr.ip().is_loopback() && proxy.running());
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap();
        Self {
            proxy,
            log,
            dir,
            client,
        }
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
        wait_for_port_release(addr).await;
    }
}

async fn wait_for_port_release(addr: SocketAddr) {
    // A parallel fixture can still have a fork in progress until exec
    // closes inherited sockets. Bound the time allowed for port release.
    tokio::time::timeout(Duration::from_secs(1), async {
        while TcpStream::connect(addr).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("proxy port remained open after stop");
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
async fn discovery_is_authenticated_and_does_not_open_a_cli_session() {
    let fixture = Fixture::start().await;
    let key = fixture.proxy.local_key();
    let get = |path: &str| {
        fixture
            .client
            .get(format!("http://{}{path}", fixture.proxy.addr))
    };
    let sessions = fixture.calls("sessions");
    let before = fixture.proxy.snapshot();
    for path in ["/llms.txt", "/.well-known/agent.json"] {
        for request in [
            get(path),
            get(path).bearer_auth("invalid"),
            get(path)
                .bearer_auth(key)
                .header("Origin", "https://example.org"),
        ] {
            assert_eq!(request.send().await.unwrap().status(), 401);
        }
    }
    let plain = get("/llms.txt").bearer_auth(key).send().await.unwrap();
    assert_eq!(plain.status(), 200);
    assert_eq!(plain.headers()["content-type"], "text/plain; charset=utf-8");
    let text = plain.text().await.unwrap();
    let response = get("/.well-known/agent.json")
        .header("x-api-key", key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "application/json");
    let info: Value = response.json().await.unwrap();
    assert_eq!(info["name"], "Kicooper");
    assert_eq!(info["capabilities"]["streaming"], true);
    assert_eq!(info["capabilities"]["multi_turn"], true);
    assert_eq!(info["capabilities"]["server_side_history"], false);
    assert_eq!(info["capabilities"]["system_prompts"], true);
    assert_eq!(info["capabilities"]["client_tools"], false);
    for (method, path) in [
        ("GET", "/v1/models"),
        ("GET", "/v1/usage"),
        ("GET", "/v1/usage/messages"),
        ("GET", "/v1/usage/responses"),
        ("POST", "/v1/messages"),
        ("POST", "/v1/responses"),
    ] {
        assert!(text.contains(&format!("{method} {path}")));
        assert_eq!(info["endpoints"][path]["method"], method);
    }
    for doc in [text, info.to_string()] {
        assert!(doc.contains("anthropic-version") && doc.contains("2023-06-01"));
        assert!(!doc.contains(key) && !doc.contains("first@example.org"));
    }
    assert_eq!(fixture.calls("sessions"), sessions);
    assert_eq!(fixture.proxy.snapshot(), before);
    fixture.stop().await;
}

#[tokio::test]
async fn authenticates_and_serves_json_and_sse_through_fresh_cli_sessions() {
    let fixture = Fixture::start().await;
    let models = || fixture.client.get(fixture.url("models"));
    assert_eq!(models().send().await.unwrap().status(), 401);
    let list: Value = models()
        .bearer_auth(fixture.proxy.local_key())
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
    assert_eq!(list["data"].as_array().unwrap().len(), 3);
    assert_eq!(list["first_id"], "kiro-default");
    assert_eq!(list["last_id"], "external-1");
    assert!(fixture.calls("prompts").is_empty());
    for path in ["messages", "responses"] {
        let response = fixture
            .post(path)
            .json(&turn(path, false))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let length = response.content_length().unwrap();
        let bytes = response.bytes().await.unwrap();
        assert_eq!(length, bytes.len() as u64);
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        if path == "messages" {
            assert_eq!(body["stop_reason"], "end_turn");
            assert_eq!(body["content"][0]["text"], "Hello 世界");
            assert_eq!(body["usage"], json!({"input_tokens":0,"output_tokens":0}));
        } else {
            assert_eq!(body["model"], "kiro-default");
            assert_eq!(body["status"], "completed");
            assert_eq!(body["output"][0]["content"][0]["text"], "Hello 世界");
            assert_eq!(body.get("usage"), Some(&Value::Null));
        }
        let response = fixture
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
            assert_eq!(events[1]["type"], "content_block_start");
            assert_eq!(events[4]["type"], "content_block_stop");
            assert_eq!(events[5]["delta"]["stop_reason"], "end_turn");
            assert_eq!(events[5]["usage"], body["usage"]);
            assert_eq!(last["type"], "message_stop");
            events
                .iter()
                .filter_map(|e| e["delta"]["text"].as_str())
                .collect()
        } else {
            assert_eq!(events[0]["type"], "response.created");
            assert_eq!(last["type"], "response.completed");
            assert_eq!(events[0]["response"]["id"], last["response"]["id"]);
            assert_eq!(events[1]["item"]["id"], last["response"]["output"][0]["id"]);
            let item = &last["response"]["output"][0];
            assert_eq!(item["content"], body["output"][0]["content"]);
            assert_eq!(events[5]["text"], item["content"][0]["text"]);
            assert_eq!(events[6]["part"], item["content"][0]);
            assert_eq!(events[7]["item"], *item);
            for (i, event) in events.iter().enumerate() {
                assert_eq!(event["sequence_number"], i);
            }
            events.iter().filter_map(|e| e["delta"].as_str()).collect()
        };
        assert_eq!(text, "Hello 世界");
    }
    assert_eq!(fixture.calls("sessions").lines().count(), 5); // Startup + four turns.
    let prompts = fixture.calls("prompts");
    assert_eq!(prompts.lines().count(), 4);
    for line in prompts.lines() {
        let rpc: Value = serde_json::from_str(line).unwrap();
        assert_eq!(rpc["method"], "session/prompt");
        assert_eq!(
            rpc["params"]["prompt"],
            json!([{"type":"text","text":"private text"}])
        );
    }
    let stats = fixture.proxy.snapshot();
    let key = fixture.proxy.local_key();
    assert_eq!(stats["key_suffix"], &key[key.len() - 4..]);
    assert_eq!(stats["completed"], 4);
    assert_eq!(stats["usage"]["total"]["credits"], 1.0);
    assert_eq!(stats["usage"]["total"]["model_requests"], json!({"fast":4}));
    for path in ["/v1/messages", "/v1/responses"] {
        assert_eq!(
            stats["usage"]["endpoints"][path]["model_requests"],
            json!({"fast":2})
        );
        assert_eq!(stats["usage"]["endpoints"][path]["reported"], 2);
        assert_eq!(stats["usage"]["endpoints"][path]["credits"], 0.5);
    }
    assert_eq!(stats["active"], 0);
    assert_eq!(stats["recent"][0]["credits"], 0.25);
    assert!(stats["recent"][0].get("input_tokens").is_none());
    assert!(stats["recent"][0].get("output_tokens").is_none());
    let log = fixture.log.clone();
    let entries = log.snapshot();
    assert_eq!(entries[0]["model"], "fast");
    assert_eq!(entries[0]["stream"], true);
    assert_eq!(entries[0]["level"], "info");
    assert_eq!(entries[1]["stream"], false);
    assert_eq!(entries[4]["level"], "warn");
    assert!(entries[4]["message"].as_str().unwrap().contains("401"));
    for secret in [key, "first@example.org", "private text", "Hello"] {
        assert!(!stats.to_string().contains(secret));
        assert!(!json!(entries).to_string().contains(secret));
    }
    fixture.stop().await;
    assert_eq!(log.snapshot()[0]["message"], "代理已停止");
}

#[tokio::test]
async fn rejects_invalid_keys_browser_requests_and_forced_tools_before_opening_acp() {
    let fixture = Fixture::start().await;
    let sessions = fixture.calls("sessions");
    for path in ["messages", "responses"] {
        let mut body = turn(path, false);
        for request in [
            fixture.client.post(fixture.url(path)),
            fixture
                .client
                .post(fixture.url(path))
                .header("x-api-key", "invalid"),
            fixture
                .client
                .post(fixture.url(path))
                .bearer_auth("invalid"),
            fixture.post(path).header("Origin", "https://example.org"),
            fixture.post(path).header("sec-fetch-site", "same-origin"),
        ] {
            assert_eq!(request.json(&body).send().await.unwrap().status(), 401);
        }
        body["tool_choice"] = if path == "messages" {
            json!({"type":"any"})
        } else {
            json!("required")
        };
        body["tools"] = if path == "messages" {
            json!([{"name":"read_file","input_schema":{"type":"object"}}])
        } else {
            json!([{"type":"function","name":"read_file","parameters":{"type":"object"}}])
        };
        assert_eq!(
            fixture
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
            fixture
                .post(path)
                .json(&history)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(fixture.calls("sessions"), sessions);
    assert!(fixture.calls("prompts").is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn rejects_invalid_protocol_fields_and_headers_before_opening_acp() {
    let fixture = Fixture::start().await;
    let sessions = fixture.calls("sessions");
    for (path, field, value) in [
        ("messages", "max_tokens", json!(0)),
        ("messages", "system", json!([{"type":"image"}])),
        ("messages", "model", json!("claude-kicooper-unlisted")),
        ("messages", "tools", json!("invalid")),
        (
            "messages",
            "messages",
            json!([{"role":"assistant","content":[{"type":"tool_use","name":"Read"}]},{"role":"user","content":"ok"}]),
        ),
        ("responses", "model", json!("not-listed")),
        ("responses", "previous_response_id", json!("resp_old")),
        ("responses", "store", json!(true)),
        ("responses", "stream", json!(42)),
        ("responses", "input", json!(" /quit")),
        (
            "responses",
            "input",
            json!([{"role":"user","content":"one"},{"role":"assistant","content":"two"}]),
        ),
    ] {
        let mut body = turn(path, false);
        body[field] = value;
        let response = fixture.post(path).json(&body).send().await.unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["type"],
            "invalid_request_error"
        );
    }
    let messages = turn("messages", false);
    for request in [
        fixture
            .client
            .post(fixture.url("messages"))
            .bearer_auth(fixture.proxy.local_key())
            .json(&messages),
        fixture
            .client
            .post(fixture.url("messages"))
            .bearer_auth(fixture.proxy.local_key())
            .header("anthropic-version", "unknown")
            .json(&messages),
        fixture
            .post("messages")
            .header("content-type", "application/json")
            .body("{"),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 400);
        assert_eq!(response.json::<Value>().await.unwrap()["type"], "error");
    }
    assert_eq!(fixture.calls("sessions"), sessions);
    assert!(fixture.calls("prompts").is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn partial_cli_text_never_becomes_a_successful_response() {
    assert_failed_turn("interrupt", "interrupted").await;
}

#[tokio::test]
async fn malformed_tool_metadata_cannot_be_overwritten_by_a_later_success() {
    assert_failed_turn("malformed-tools", "protocol").await;
}

#[tokio::test]
async fn upstream_429_ends_json_and_streams_without_replaying_the_prompt() {
    assert_failed_turn("throttle", "rate_limit").await;
}

#[tokio::test]
async fn throttled_model_selection_returns_429_before_sse_or_prompt_submission() {
    let fixture = Fixture::start().await;
    fs::write(fixture.dir.path().join("kiro-cli.throttled"), "").unwrap();
    let mut body = turn("responses", true);
    body["model"] = "external-1".into();
    let response = fixture.post("responses").json(&body).send().await.unwrap();
    assert_eq!(response.status(), 429);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["type"],
        "rate_limit_error"
    );
    assert_eq!(fixture.calls("selections").lines().count(), 1);
    assert!(fixture.calls("prompts").is_empty());
    assert_eq!(
        fixture.proxy.snapshot()["recent"][0]["reason"],
        "rate_limit"
    );
    fixture.stop().await;
}

async fn assert_failed_turn(prompt: &str, reason: &str) {
    let fixture = Fixture::start().await;
    for (path, failure) in [("messages", "error"), ("responses", "response.failed")] {
        for stream in [false, true] {
            let mut body = turn(path, stream);
            if path == "messages" {
                body["messages"][0]["content"] = prompt.into();
            } else {
                body["input"] = prompt.into();
            }
            let response = fixture.post(path).json(&body).send().await.unwrap();
            let status = response.status();
            let text = response.text().await.unwrap();
            assert!(!text.contains("private-tool"));
            if stream {
                assert_eq!(status, 200);
                let last = text
                    .lines()
                    .filter_map(|line| line.strip_prefix("event: "))
                    .next_back();
                assert_eq!(last, Some(failure));
                assert!(!text.contains("message_stop") && !text.contains("response.completed"));
                if reason == "rate_limit" {
                    let data = text
                        .lines()
                        .filter_map(|line| line.strip_prefix("data: "))
                        .next_back()
                        .unwrap();
                    let event: Value = serde_json::from_str(data).unwrap();
                    if path == "messages" {
                        assert_eq!(event["error"]["type"], "rate_limit_error");
                    } else {
                        assert_eq!(event["response"]["error"]["code"], "rate_limit_exceeded");
                    }
                }
            } else {
                if reason == "rate_limit" {
                    assert_eq!(status, 429);
                    let body: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(body["error"]["type"], "rate_limit_error");
                } else {
                    assert_eq!(status, 502);
                }
                assert!(!text.contains("Hello"));
            }
        }
    }
    assert_eq!(fixture.calls("prompts").lines().count(), 4);
    let stats = fixture.proxy.snapshot();
    assert_eq!(stats["failed"], 4);
    assert_eq!(stats["usage"]["total"]["model_requests"], json!({"fast":4}));
    let log = json!(fixture.log.snapshot());
    assert_eq!(log[0]["level"], "error");
    assert_eq!(log[0]["reason"], reason);
    assert_eq!(stats["usage"]["total"]["reported"], 0);
    assert_eq!(stats["usage"]["total"].get("credits"), Some(&Value::Null));
    assert_eq!(stats["completed"], 0);
    assert_eq!(stats["recent"][0]["reason"], reason);
    assert!(!stats.to_string().contains("private-tool"));
    assert!(!log.to_string().contains("private-tool"));
    fixture.stop().await;
}

#[tokio::test]
async fn account_switch_stops_proxy_before_sending_the_next_prompt() {
    let fixture = Fixture::start().await;
    fs::write(
        fixture.dir.path().join("kiro-cli.identity"),
        r#"{"account":{"provider":"Google","email":"second@example.org"}}"#,
    )
    .unwrap();
    let response = fixture
        .post("responses")
        .json(&turn("responses", false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert!(!response.text().await.unwrap().contains("example.org"));
    assert!(!fixture.proxy.running());
    assert!(fixture.calls("prompts").is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn restarting_on_the_same_port_invalidates_the_previous_key() {
    let fixture = Fixture::start().await;
    let binary = fixture.dir.path().join("kiro-cli");
    let identity = cli_identity::read(&binary).await.unwrap().unwrap();
    let addr = fixture.proxy.addr;
    let key = fixture.proxy.local_key().to_owned();
    fixture.proxy.stop().await;
    wait_for_port_release(addr).await;
    let proxy = Proxy::start(binary, identity, addr.port()).await.unwrap();
    assert_eq!(proxy.addr, addr);
    let models = || fixture.client.get(format!("http://{addr}/v1/models"));
    assert_eq!(
        models().bearer_auth(key).send().await.unwrap().status(),
        401
    );
    let current = models()
        .bearer_auth(proxy.local_key())
        .send()
        .await
        .unwrap();
    assert_eq!(current.status(), 200);
    proxy.stop().await;
}

#[tokio::test]
async fn stopping_interrupts_a_live_stream_without_reporting_success() {
    let fixture = Fixture::start().await;
    let mut body = turn("responses", true);
    body["input"] = "wait".into();
    let mut response = fixture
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
    assert_eq!(fixture.proxy.snapshot()["active"], 1);
    assert_eq!(
        fixture.proxy.snapshot()["usage"]["total"]["model_requests"],
        json!({"fast":1})
    );
    assert_eq!(
        fixture.proxy.snapshot()["usage"]["endpoints"]["/v1/responses"]["active"],
        1
    );
    fixture.stop().await;
    stream.extend_from_slice(&response.bytes().await.unwrap());
    assert!(!String::from_utf8_lossy(&stream).contains("response.completed"));
}

#[tokio::test]
async fn cancelled_streams_count_once_and_busy_rejections_only_appear_in_logs() {
    let fixture = Fixture::start().await;
    let mut body = turn("responses", true);
    body["input"] = "wait".into();
    let send = || fixture.post("responses").json(&body).send();
    let (first, second) = tokio::join!(send(), send());
    let streams = [first.unwrap(), second.unwrap()];
    assert!(streams.iter().all(|s| s.status() == 200));
    assert_eq!(send().await.unwrap().status(), 429);
    let snapshot = fixture.proxy.snapshot();
    assert_eq!(snapshot["active"], 2);
    assert_eq!(
        snapshot["usage"]["total"]["model_requests"],
        json!({"fast":2})
    );
    assert!(
        fixture.log.snapshot()[0]["message"]
            .as_str()
            .unwrap()
            .contains("429")
    );

    drop(streams);
    tokio::time::timeout(Duration::from_secs(2), async {
        while fixture.proxy.snapshot()["active"] != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let snapshot = fixture.proxy.snapshot();
    assert_eq!(snapshot["cancelled"], 2);
    assert_eq!(snapshot["usage"]["total"]["requests"], 2);
    assert_eq!(
        snapshot["usage"]["total"]["model_requests"],
        json!({"fast":2})
    );
    let entries = fixture.log.snapshot();
    assert_eq!(entries[0]["outcome"], "cancelled");
    assert_eq!(entries[0]["level"], "warn");
    fixture.stop().await;
}

#[tokio::test]
async fn usage_is_authenticated_and_outlives_recent_activity() {
    let fixture = Fixture::start().await;
    let get = |path: &str| fixture.client.get(fixture.url(path));
    let query = |path: &str| get(path).header("x-api-key", fixture.proxy.local_key());
    for path in ["usage", "usage/messages", "usage/responses"] {
        assert_eq!(get(path).send().await.unwrap().status(), 401);
    }
    assert_eq!(query("usage/unknown").send().await.unwrap().status(), 404);
    for _ in 0..31 {
        fixture
            .post("messages")
            .json(&turn("messages", false))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let snapshot = fixture.proxy.snapshot();
    assert_eq!(snapshot["recent"].as_array().unwrap().len(), 30);
    let usage: Value = get("usage")
        .bearer_auth(fixture.proxy.local_key())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(usage, snapshot["usage"]);
    assert_eq!(
        usage["total"],
        json!({"requests":31,"completed":31,"failed":0,"cancelled":0,"active":0,"reported":31,"credits":7.75,"model_requests":{"fast":31}})
    );
    assert_eq!(usage["endpoints"]["/v1/responses"]["requests"], 0);
    assert_eq!(
        usage["endpoints"]["/v1/responses"]["model_requests"],
        json!({})
    );
    for name in ["messages", "responses"] {
        let counts: Value = query(&format!("usage/{name}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(counts, usage["endpoints"][format!("/v1/{name}")]);
    }
    assert_eq!(fixture.calls("sessions").lines().count(), 32);
    fixture.stop().await;
}

#[tokio::test]
async fn model_counts_use_cli_selections_and_exclude_rejected_requests() {
    let fixture = Fixture::start().await;
    for (path, model) in [
        ("messages", "claude-kicooper-external-1"),
        ("messages", "claude-opus-5-5"),
        ("responses", "external-1"),
    ] {
        let mut body = turn(path, false);
        body["model"] = model.into();
        fixture
            .post(path)
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    for invalid in [
        json!({"model":"private-model","input":"private prompt"}),
        json!({"model":"fast","input":"private prompt","private-field":"sensitive"}),
    ] {
        assert_eq!(
            fixture
                .post("responses")
                .json(&invalid)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    let snapshot = fixture.proxy.snapshot();
    let usage = &snapshot["usage"];
    assert_eq!(usage["total"]["requests"], 3);
    assert_eq!(
        usage["total"]["model_requests"],
        json!({"fast":1,"external-1":2})
    );
    assert_eq!(
        usage["endpoints"]["/v1/messages"]["model_requests"],
        json!({"fast":1,"external-1":1})
    );
    assert_eq!(
        usage["endpoints"]["/v1/responses"]["model_requests"],
        json!({"external-1":1})
    );
    let entries = fixture.log.snapshot();
    assert_eq!(entries[0]["level"], "warn");
    assert!(!json!(entries).to_string().contains("private"));
    assert!(usage.get("logs").is_none());
    fixture.stop().await;
}

#[tokio::test]
async fn cc_switch_import_uses_the_live_proxy_and_application_base_url() {
    let fixture = Fixture::start().await;
    let proxy = &fixture.proxy;
    assert!(proxy.cc_switch_url("other", "fast").is_err());
    assert!(proxy.cc_switch_url("codex", "unknown").is_err());
    for (app, suffix, format, model) in [
        ("claude", "", "anthropic", "kiro-default"),
        ("claude", "", "anthropic", "fast"),
        ("codex", "/v1", "openai_responses", "kiro-default"),
    ] {
        let url = proxy.cc_switch_url(app, model).unwrap();
        assert_eq!(url.scheme(), "ccswitch");
        assert_eq!(url.host_str(), Some("v1"));
        assert_eq!(url.path(), "/import");
        let params = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(params["resource"], "provider");
        assert_eq!(params["name"], "Kicooper");
        assert_eq!(
            params["iconUrl"],
            "https://raw.githubusercontent.com/CodeFancier/Kicooper/main/frontend/src/assets/kicooper-logo-transparent.png"
        );
        assert_eq!(params["app"], app);
        assert_eq!(params["endpoint"], format!("http://{}{suffix}", proxy.addr));
        assert_eq!(params["apiFormat"], format);
        assert!(params["apiKey"] == proxy.local_key());
        if app == "claude" && model == "kiro-default" {
            assert!(!params.contains_key("model"));
        } else {
            assert_eq!(params["model"], model);
        }
        for alias in ["haikuModel", "sonnetModel", "opusModel", "fableModel"] {
            assert!(!params.contains_key(alias));
        }
        if app == "claude" {
            let config = STANDARD.decode(params["config"].as_bytes()).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&config).unwrap(),
                json!({"env":{"CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY":"1"}})
            );
        } else {
            assert!(!params.contains_key("config"));
        }
    }
    fixture.stop().await;
}

#[tokio::test]
async fn claude_code_discovers_and_selects_a_kiro_model_with_text_history() {
    let fixture = Fixture::start().await;
    let catalog: Value = fixture
        .client
        .get(fixture.url("models?limit=1000"))
        .bearer_auth(fixture.proxy.local_key())
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let external = &catalog["data"][2];
    assert_eq!(external["display_name"], "external-1");
    assert!(external["id"].as_str().unwrap().contains("claude"));
    assert_eq!(catalog["last_id"], external["id"]);
    let payload = json!({
        "model":external["id"], "stream":true, "max_tokens":64000,
        "system":[{"type":"text","text":"Answer briefly","cache_control":{"type":"ephemeral"}}],
        "messages":[
            {"role":"user","content":"first"},
            {"role":"assistant","content":[{"type":"text","text":"reply"}]},
            {"role":"user","content":[{"type":"text","text":"question"}]},
            {"role":"system","content":[{"type":"text","text":"reminder"}]}],
        "metadata":{"user_id":"private-user"},
        "tools":[{"name":"private-tool","input_schema":{"type":"object"}}],
        "thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"context_management":{"edits":[]}
    });
    let stream = fixture
        .post("messages?beta=true")
        .header("anthropic-version", "2023-06-01")
        .header(
            "anthropic-beta",
            "claude-code-20250219,interleaved-thinking-2025-05-14",
        )
        .json(&payload)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(stream.contains("event: message_stop"));
    let selection: Value = serde_json::from_str(&fixture.calls("selections")).unwrap();
    assert_eq!(selection["params"]["value"], "external-1");
    let prompt: Value = serde_json::from_str(&fixture.calls("prompts")).unwrap();
    let text = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.contains("[system]\nAnswer briefly"));
    assert!(text.contains("[user]\nfirst\n\n[assistant]\nreply\n\n[user]\nquestion"));
    assert!(!text.contains("private-"));
    assert_eq!(fixture.proxy.snapshot()["recent"][0]["model"], "external-1");
    fixture.stop().await;
}

#[tokio::test]
async fn codex_accepts_client_metadata_and_tools_without_forwarding_them_to_acp() {
    let fixture = Fixture::start().await;
    let payload = json!({
        "model":"kiro-default","store":false,"stream":true,
        "instructions":"Respond concisely",
        "input":[
            {"type":"message","role":"developer","content":[{"type":"input_text","text":"context"}]},
            {"type":"message","role":"user","content":[{"type":"input_text","text":"environment"}]},
            {"type":"message","role":"user","content":[{"type":"input_text","text":"question"}]}],
        "tools":[{"type":"function","name":"private-tool","parameters":{"type":"object"}},{"type":"web_search"}],
        "tool_choice":"auto","parallel_tool_calls":true,
        "reasoning":{"effort":"high"},"include":["reasoning.encrypted_content"],
        "prompt_cache_key":"private-cache","client_metadata":{"session":"private-id"}
    });
    let stream = fixture
        .post("responses")
        .json(&payload)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(stream.contains("event: response.completed"));
    let prompt: Value = serde_json::from_str(&fixture.calls("prompts")).unwrap();
    let text = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.contains("[system]\nRespond concisely"));
    assert!(text.contains("[developer]\ncontext"));
    assert!(text.contains("[user]\nenvironment\n\n[user]\nquestion"));
    assert!(!text.contains("private-"));
    fixture.stop().await;
}
