use aws_smithy_types::event_stream::{Header, HeaderValue, Message};
use axum::{Router, body::Body, http::HeaderMap, routing::post};
use bytes::Bytes;
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify};

fn frame(kind: &'static str, body: Value) -> Vec<u8> {
    let msg = Message::new(body.to_string())
        .add_header(Header::new(
            ":message-type",
            HeaderValue::String("event".into()),
        ))
        .add_header(Header::new(":event-type", HeaderValue::String(kind.into())));
    let mut out = Vec::new();
    aws_smithy_eventstream::frame::write_message_to(&msg, &mut out).unwrap();
    out
}
fn stop(reason: &str) -> Vec<u8> {
    frame(
        "messageMetadataEvent",
        json!({"stopReason":reason,"tokenUsage":{"inputTokens":11,"outputTokens":4}}),
    )
}
struct Gateway {
    child: Child,
    data: String,
    admin: String,
    client: Client,
    received: Arc<Mutex<Vec<Value>>>,
    release: Arc<Notify>,
}
impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Gateway {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let seen = received.clone();
        let release = Arc::new(Notify::new());
        let signal = release.clone();
        let upstream=Router::new().route("/",post(move|headers:HeaderMap,body:Bytes|{
            let signal=signal.clone();
            let seen=seen.clone();
            async move{
                assert_eq!(headers["authorization"],"Bearer upstairs");
                assert_eq!(headers["content-type"],"application/x-amz-json-1.0");
                let req:Value=serde_json::from_slice(&body).unwrap();
                let user=&req["conversationState"]["currentMessage"]["userInputMessage"];
                let content=user["content"].as_str().unwrap();
                let mut bytes=match content{
                    "tool"=>[
                        frame("toolUseEvent",json!({"toolUseId":"call-7","name":"read_file","input":"{\"path\":"})),
                        frame("toolUseEvent",json!({"input":"\"例\"}","stop":true})),
                        stop("TOOL_USE")
                    ].concat(),
                    "broken"=>frame("assistantResponseEvent",json!({"content":"incomplete"})),
                    _=>frame("assistantResponseEvent",json!({"content":"已读🙂"})),
                };
                if content=="crc"{let last=bytes.last_mut().unwrap();*last^=1;}
                let wait=content=="wait";
                let add_stop=!matches!(content,"tool"|"broken"|"crc");
                seen.lock().unwrap().push(req);
                let stream=async_stream::stream!{
                    for part in bytes.chunks(3){yield Ok::<_,Infallible>(Bytes::copy_from_slice(part));}
                    if wait{signal.notified().await;}
                    if add_stop{yield Ok(Bytes::from(stop("END_TURN")));}
                };
                Body::from_stream(stream)
            }
        }));
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let mut child = Command::new(env!("CARGO_BIN_EXE_kicooper"))
            .arg("serve")
            .env("KICOOPER_PORT", "0")
            .env("KICOOPER_ADMIN_PORT", "0")
            .env("KICOOPER_MODEL", "demo")
            .env("KICOOPER_API_KEY", "downstairs")
            .env("KICOOPER_ADMIN_TOKEN", "admin")
            .env("KICOOPER_MAX_CONCURRENCY", "1")
            .env("KICOOPER_UPSTREAM_TOKEN", "upstairs")
            .env("KICOOPER_UPSTREAM_URL", format!("http://{addr}"))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stderr.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let (data, admin) = line
            .trim()
            .strip_prefix("data=")
            .unwrap()
            .split_once(" admin=")
            .unwrap();
        Self {
            child,
            data: format!("http://{data}"),
            admin: format!("http://{admin}"),
            received,
            release,
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(6))
                .build()
                .unwrap(),
        }
    }
    async fn send(&self, path: &str, req: Value) -> Response {
        self.client
            .post(format!("{}/v1/{path}", self.data))
            .header("anthropic-version", "2023-06-01")
            .bearer_auth("downstairs")
            .json(&req)
            .send()
            .await
            .unwrap()
    }
    async fn admin_get(&self, path: &str) -> Value {
        self.client
            .get(format!("{}/admin/v1/{path}", self.admin))
            .bearer_auth("admin")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}
fn simple(p: &str, input: &str, stream: bool) -> Value {
    if p == "messages" {
        json!({"max_tokens":100,"messages":[{"role":"user","content":input}],"model":"demo","stream":stream})
    } else {
        json!({"input":input,"model":"demo","stream":stream,"store":false})
    }
}
fn sse(body: &str) -> Vec<Value> {
    body.lines()
        .filter_map(|s| s.strip_prefix("data: "))
        .map(|v| serde_json::from_str(v).unwrap())
        .collect()
}

#[tokio::test]
async fn tool_roundtrip_both_protocols() {
    let gw = Gateway::start().await;
    for p in ["responses", "messages"] {
        let mut req = simple(p, "tool", true);
        let schema = json!({"type":"object","properties":{"path":{"type":"string"}}});
        req["tools"] = if p == "responses" {
            json!([{"type":"function","name":"read_file","parameters":schema}])
        } else {
            json!([{"name":"read_file","input_schema":schema}])
        };
        let body = gw
            .send(p, req)
            .await
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        let events = sse(&body);
        let mut second = simple(p, "", false);
        if p == "responses" {
            for (i, event) in events.iter().enumerate() {
                assert_eq!(event["sequence_number"], i);
            }
            let item = &events.last().unwrap()["response"]["output"][0];
            assert_eq!(item["call_id"], "call-7");
            assert_eq!(
                serde_json::from_str::<Value>(item["arguments"].as_str().unwrap()).unwrap(),
                json!({"path":"例"})
            );
            second["input"] = json!([{"role":"user","content":"tool"},item,{"type":"function_call_output","call_id":item["call_id"],"output":"42"}]);
        } else {
            assert_eq!(events.first().unwrap()["type"], "message_start");
            assert_eq!(events.last().unwrap()["type"], "message_stop");
            let mut call = events[1]["content_block"].clone();
            assert_eq!(call["id"], "call-7");
            let args: String = events
                .iter()
                .filter_map(|e| e["delta"]["partial_json"].as_str())
                .collect();
            call["input"] = serde_json::from_str(&args).unwrap();
            second["messages"] = json!([{"role":"user","content":"tool"},{"role":"assistant","content":[call]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"call-7","content":"42"}]}]);
        }
        let result: Value = gw
            .send(p, second)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let text = if p == "messages" {
            &result["content"][0]["text"]
        } else {
            &result["output"][0]["content"][0]["text"]
        };
        assert_eq!(text, "已读🙂");
        let reqs = gw.received.lock().unwrap();
        let state = &reqs.last().unwrap()["conversationState"];
        assert_eq!(
            state["history"][1]["assistantResponseMessage"]["toolUses"][0]["toolUseId"],
            "call-7"
        );
        let tool = &state["currentMessage"]["userInputMessage"]["userInputMessageContext"]["toolResults"]
            [0];
        assert_eq!(tool["toolUseId"], "call-7");
        assert_eq!(tool["content"][0]["text"], "42");
    }
}
#[tokio::test]
async fn truncation_and_checksum_errors_are_terminal_failures() {
    let gw = Gateway::start().await;
    for p in ["responses", "messages"] {
        for input in ["broken", "crc"] {
            let events = sse(&gw
                .send(p, simple(p, input, true))
                .await
                .text()
                .await
                .unwrap());
            assert_eq!(
                events.last().unwrap()["type"],
                if p == "messages" {
                    "error"
                } else {
                    "response.failed"
                }
            );
            assert!(
                !events
                    .iter()
                    .any(|e| e["type"] == "response.completed" || e["type"] == "message_stop")
            );
            assert_eq!(gw.send(p, simple(p, input, false)).await.status(), 502);
        }
    }
}
#[tokio::test]
async fn drain_keeps_open_stream_and_rejects_new_work() {
    let gw = Gateway::start().await;
    let mut stream = gw
        .send("responses", simple("responses", "wait", true))
        .await;
    let mut body = Vec::new();
    while !String::from_utf8_lossy(&body).contains("response.output_text.delta") {
        body.extend(stream.chunk().await.unwrap().unwrap());
    }
    assert_eq!(gw.admin_get("status").await["active_requests"], 1);
    assert_eq!(
        gw.send("messages", simple("messages", "new", false))
            .await
            .status(),
        429
    );
    let url = format!("{}/admin/v1/drain", gw.admin);
    assert_eq!(
        gw.client
            .post(&url)
            .bearer_auth("downstairs")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        gw.client
            .post(url)
            .bearer_auth("admin")
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    assert_eq!(gw.admin_get("status").await["state"], "draining");
    assert_eq!(
        gw.send("messages", simple("messages", "new", false))
            .await
            .status(),
        503
    );
    gw.release.notify_one();
    while let Some(chunk) = stream.chunk().await.unwrap() {
        body.extend(chunk);
    }
    assert_eq!(
        sse(std::str::from_utf8(&body).unwrap()).last().unwrap()["type"],
        "response.completed"
    );
}
#[tokio::test]
async fn disconnect_releases_capacity_and_records_cancellation() {
    let gw = Gateway::start().await;
    let mut stream = gw.send("messages", simple("messages", "wait", true)).await;
    assert!(stream.chunk().await.unwrap().is_some());
    drop(stream);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let recent = gw.admin_get("requests?limit=1").await;
            if recent["requests"][0]["outcome"] == "cancelled" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(gw.admin_get("status").await["active_requests"], 0);
    assert_eq!(
        gw.send("responses", simple("responses", "again", false))
            .await
            .status(),
        200
    );
}
#[tokio::test]
async fn invalid_requests_never_reach_upstream() {
    let gw = Gateway::start().await;
    let mut req = simple("responses", "hi", false);
    req["previous_response_id"] = "resp_old".into();
    let r = gw.send("responses", req).await;
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("previous_response_id"));
    let mut req = simple("messages", "", false);
    req["messages"] = json!([{"role":"user","content":[{"type":"tool_result","tool_use_id":"unknown","content":"test"}]}]);
    assert_eq!(gw.send("messages", req).await.status(), 400);
    let unsupported = gw
        .client
        .post(format!("{}/v1/messages", gw.data))
        .header("anthropic-version", "2023-06-01")
        .bearer_auth("downstairs")
        .header("content-type", "application/json")
        .body("{")
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported.status(), 400);
    assert_eq!(unsupported.json::<Value>().await.unwrap()["type"], "error");
    assert!(gw.received.lock().unwrap().is_empty());
}
