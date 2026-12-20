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
                if headers["x-amz-target"] == "AmazonCodeWhispererService.ListAvailableModels" {
                    assert_eq!(req["origin"], "CLI");
                    let page = if req["nextToken"].is_null() {
                        json!({"models": [], "nextToken": "page2"})
                    } else {
                        assert_eq!(req["nextToken"], "page2");
                        json!({"models":[{"modelId":"demo","rateMultiplier":0.4,
                            "tokenLimits":{"maxInputTokens":200000}}]})
                    };
                    return Body::from(page.to_string());
                }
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
            .env_remove("KICOOPER_MODELS_FILE")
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

#[tokio::test]
async fn usage_outlives_log_eviction_and_counts_reported_tokens() {
    let gw = Gateway::start().await;
    assert_eq!(gw.admin_get("usage").await["requests"], 0);
    for _ in 0..101 {
        let response = gw
            .send("responses", simple("responses", "hello", false))
            .await;
        assert_eq!(response.status(), 200);
    }
    assert!(
        gw.send("messages", simple("messages", "broken", true))
            .await
            .text()
            .await
            .unwrap()
            .contains("event: error")
    );
    let usage = gw.admin_get("usage").await;
    assert_eq!(
        usage,
        json!({
            "requests":102,"completed":101,"failed":1,"cancelled":0,
            "input_tokens":1111,"output_tokens":404,"input_reports":101,"output_reports":101
        })
    );
    let logs = gw.admin_get("requests?limit=100").await;
    let rows = logs["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0]["outcome"], "failed");
    assert!(rows[0]["input_tokens"].is_null());
    assert!(rows[0]["finished_at_ms"].as_u64().unwrap() > 0);
    assert_eq!(rows[1]["output_tokens"], 4);
    let response = gw
        .client
        .get(format!("{}/admin/v1/usage", gw.admin))
        .bearer_auth("downstairs")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn discovery_uses_the_bound_data_address_and_keeps_model_access_private() {
    let gw = Gateway::start().await;
    let discover = |path: &str| {
        gw.client
            .get(format!("{}{path}", gw.data))
            .header("host", "forged.example")
            .header("x-forwarded-host", "forged.example")
            .header("x-forwarded-proto", "https")
            .send()
    };
    let guide = discover("/llms.txt").await.unwrap();
    assert_eq!(guide.status(), 200);
    assert_eq!(guide.headers()["content-type"], "text/plain; charset=utf-8");
    assert_eq!(guide.headers()["cache-control"], "no-cache");
    let text = guide.text().await.unwrap();
    assert!(text.contains(&gw.data));
    assert!(text.contains("anthropic-version: 2023-06-01"));
    assert!(text.contains("store"));

    let card = discover("/.well-known/agent.json").await.unwrap();
    assert_eq!(card.status(), 200);
    assert_eq!(card.headers()["content-type"], "application/json");
    assert_eq!(card.headers()["cache-control"], "no-cache");
    let body = card.text().await.unwrap();
    for private in [
        "forged.example",
        "demo",
        "upstairs",
        "downstairs",
        "admin",
        &gw.admin,
    ] {
        assert!(!body.contains(private) && !text.contains(private));
    }
    let doc: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(doc["base_url"], gw.data);
    assert_eq!(doc["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["docs"]["llms_txt"], format!("{}/llms.txt", gw.data));
    assert_eq!(
        doc["capabilities"]["models_url"],
        format!("{}/v1/models", gw.data)
    );
    assert_eq!(
        doc["capabilities"]["authenticated_endpoints"],
        json!(["/v1/models", "/v1/responses", "/v1/messages"])
    );
    for (method, path) in [
        ("GET", "/v1/models"),
        ("POST", "/v1/responses"),
        ("POST", "/v1/messages"),
    ] {
        assert!(text.contains(&format!("{method} {path}")));
        let response = gw
            .client
            .request(method.parse().unwrap(), format!("{}{path}", gw.data))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
    }
    assert!(gw.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn registered_models_route_both_protocols_and_appear_in_logs() {
    let gw = Gateway::start().await;
    let set = |key: &str, alias: &str, target: &str| {
        gw.client
            .post(format!("{}/admin/v1/models", gw.admin))
            .bearer_auth(key)
            .json(&json!({"alias":alias,"target":target}))
            .send()
    };
    assert_eq!(
        set("downstairs", "quick", "another-model")
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(set("admin", "demo", "other").await.unwrap().status(), 400);
    assert_eq!(
        set("admin", "bad id", "another-model")
            .await
            .unwrap()
            .status(),
        400
    );
    for alias in ["another-model", "quick"] {
        assert_eq!(
            set("admin", alias, "another-model").await.unwrap().status(),
            200
        );
    }
    let models: Value = gw
        .client
        .get(format!("{}/v1/models", gw.data))
        .bearer_auth("downstairs")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["data"].as_array().unwrap().len(), 3);
    assert_eq!(
        gw.admin_get("status").await["model_mappings"]["quick"],
        "another-model"
    );
    for p in ["responses", "messages"] {
        let mut req = simple(p, "ok", false);
        req["model"] = json!("quick");
        let out: Value = gw
            .send(p, req)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(out["model"], "quick");
        let seen = gw.received.lock().unwrap();
        assert_eq!(
            seen.last().unwrap()["conversationState"]["currentMessage"]["userInputMessage"]["modelId"],
            "another-model"
        );
    }
    let logs = gw.admin_get("requests").await;
    assert_eq!(logs["requests"][0]["upstream_model"], "another-model");
    assert_eq!(logs["requests"][0]["model"], "quick");
}

#[tokio::test]
async fn model_panel_matches_gateway_aliases_with_paginated_metadata() {
    let gw = Gateway::start().await;
    let catalog = gw.admin_get("models").await;
    assert_eq!(catalog["mappings"]["demo"], "demo");
    assert_eq!(catalog["details"][0]["modelId"], "demo");
    assert_eq!(catalog["details"][0]["rateMultiplier"], 0.4);
    assert_eq!(
        catalog["details"][0]["tokenLimits"]["maxInputTokens"],
        200000
    );
}
