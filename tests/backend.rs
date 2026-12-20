use aws_smithy_types::event_stream::{Header, HeaderValue, Message};
use axum::{Router, body::Body, http::HeaderMap, response::IntoResponse, routing::post};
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
                assert_eq!(headers["content-type"],"application/x-amz-json-1.0");
                let req:Value=serde_json::from_slice(&body).unwrap();
                let (auth, model) = match req["profileArn"].as_str() {
                    Some("initial-profile") => ("Bearer upstairs", "demo"),
                    Some("backup-profile") => ("Bearer standby", "backup-model"),
                    Some("new-profile") => ("Bearer renewed", "renewed-model"),
                    _ => panic!("unrecognized account profile"),
                };
                assert_eq!(headers["authorization"], auth);
                if headers["x-amz-target"] == "AmazonCodeWhispererService.ListAvailableModels" {
                    assert_eq!(req["origin"], "CLI");
                    let page = if req["nextToken"].is_null() {
                        json!({"models": [], "nextToken": "page2"})
                    } else {
                        assert_eq!(req["nextToken"], "page2");
                        json!({"models":[{"modelId":model,"rateMultiplier":0.4,
                            "tokenLimits":{"maxInputTokens":200000}}]})
                    };
                    return page.to_string().into_response();
                }
                let user=&req["conversationState"]["currentMessage"]["userInputMessage"];
                let content=user["content"].as_str().unwrap();
                if let Some(code) = content.strip_prefix("reject-") {
                    let status = code.parse::<axum::http::StatusCode>().unwrap();
                    seen.lock().unwrap().push(req);
                    return (status, "private upstream message").into_response();
                }
                let mut bytes=match content{
                    "tool"=>[
                        frame("toolUseEvent",json!({"toolUseId":"call-7","name":"read_file","input":"{\"path\":"})),
                        frame("toolUseEvent",json!({"input":"\"例\"}","stop":true})),
                        stop("TOOL_USE")
                    ].concat(),
                    "broken"=>frame("assistantResponseEvent",json!({"content":"incomplete"})),
                    "metered"=>[
                        frame("meteringEvent", json!({"unit":"credit","usage":0.25,"inputTokens":11})),
                        frame("assistantResponseEvent", json!({"content":"ok"})),
                        frame("meteringEvent", json!({"meteringEvent":{"unit":"credits","amount":0.25}})),
                        frame("meteringEvent", json!({"unit":"credit","usage":0})),
                        frame("meteringEvent", json!({"unit":"tokens","usage":99})),
                        frame("meteringEvent", json!({"unit":"credit","usage":-1})),
                    ].concat(),
                    "free"=>frame("meteringEvent",json!({"unit":"credit","usage":0})),
                    "metered-error"=>frame("meteringEvent",json!({"unit":"credits","usage":0.125})),
                    _=>frame("assistantResponseEvent",json!({"content":"已读🙂"})),
                };
                if content=="crc"{let last=bytes.last_mut().unwrap();*last^=1;}
                let wait=content=="wait";
                let add_stop=!matches!(content,"tool"|"broken"|"crc"|"metered-error");
                seen.lock().unwrap().push(req);
                let stream=async_stream::stream!{
                    for part in bytes.chunks(3){yield Ok::<_,Infallible>(Bytes::copy_from_slice(part));}
                    if wait{signal.notified().await;}
                    if add_stop{yield Ok(Bytes::from(stop("END_TURN")));}
                };
                Body::from_stream(stream).into_response()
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
            .env("KICOOPER_PROFILE_ARN", "initial-profile")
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
            let recent = gw.admin_get("requests?limit=2").await;
            for row in recent["requests"].as_array().unwrap() {
                let expected = if input == "crc" {
                    "protocol"
                } else {
                    "interrupted"
                };
                assert_eq!(row["failure_reason"], expected);
            }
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
            "input_tokens":1111,"output_tokens":404,"input_reports":101,"output_reports":101,
            "credits":null,"credit_reports":0
        })
    );
    let logs = gw.admin_get("requests?limit=100").await;
    let rows = logs["requests"].as_array().unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0]["outcome"], "failed");
    assert!(rows[0]["credits"].is_null());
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
async fn credit_reports_count_requests_and_preserve_zero_and_partial_usage() {
    let gw = Gateway::start().await;
    for (protocol, stream) in [("messages", false), ("responses", true)] {
        for input in ["metered", "free", "metered-error"] {
            let response = gw.send(protocol, simple(protocol, input, stream)).await;
            let failed = input == "metered-error";
            assert_eq!(response.status(), if failed && !stream { 502 } else { 200 });
            let _ = response.bytes().await.unwrap();
            let row = &gw.admin_get("requests?limit=1").await["requests"][0];
            if failed {
                assert_eq!(row["credits"], 0.125);
                assert_eq!(row["failure_reason"], "interrupted");
            } else {
                assert_eq!(row["credits"], if input == "free" { 0.0 } else { 0.5 });
                assert!(row["failure_reason"].is_null());
                assert_eq!(row["input_tokens"], 11);
            }
        }
    }
    let usage = gw.admin_get("usage").await;
    assert_eq!(usage["credits"], 1.25);
    assert_eq!(usage["credit_reports"], 6);
    assert_eq!(usage["input_tokens"], 44);
    assert_eq!(usage["input_reports"], 4);
}

#[tokio::test]
async fn request_logs_record_categories_without_upstream_error_text() {
    for (code, reason) in [
        (401, "upstream_auth"),
        (403, "upstream_auth"),
        (429, "rate_limited"),
        (504, "timeout"),
        (503, "unavailable"),
        (400, "rejected"),
    ] {
        // Each case starts with an eligible account. Some errors now suspend it.
        let gw = Gateway::start().await;
        let req = simple("responses", &format!("reject-{code}"), false);
        let response = gw.send("responses", req).await;
        assert_eq!(response.status(), if code == 429 { 429 } else { 502 });
        let logs = gw.admin_get("requests?limit=1").await;
        assert_eq!(logs["requests"][0]["failure_reason"], reason);
        assert!(!logs.to_string().contains("private upstream message"));
        let accounts = gw.admin_get("accounts").await;
        let expected = match code {
            401 | 403 => "needs_token",
            400 => "ready",
            _ => "cooldown",
        };
        assert_eq!(accounts["accounts"][0]["state"], expected);
        assert_eq!(accounts["accounts"][0]["failed"], 1);
    }
}

#[tokio::test]
async fn accounts_route_once_per_request_and_isolate_unusable_credentials() {
    let gw = Gateway::start().await;
    let accounts = gw.admin_get("accounts").await;
    let instance = &accounts["instance_id"];
    let default = &accounts["accounts"][0]["id"];
    let change = |op: Value| {
        gw.client
            .post(format!("{}/admin/v1/accounts", gw.admin))
            .bearer_auth("admin")
            .json(&op)
            .send()
    };
    for wrong in [Value::Null, json!("stale")] {
        let op = json!({"action":"pause", "id":default, "instance_id":wrong});
        assert_eq!(change(op).await.unwrap().status(), 409);
    }
    let add = json!({"action":"add", "name":"后备", "token":"standby",
                     "profile_arn":"backup-profile", "instance_id":instance});
    let result: Value = change(add).await.unwrap().json().await.unwrap();
    assert_eq!(result["accounts"][0]["state"], "ready");
    assert_eq!(result["accounts"][1]["has_profile"], true);
    let backup = &result["accounts"][1]["id"];
    assert!(backup.is_string());
    let rejected = simple("messages", "reject-401", false);
    assert_eq!(gw.send("messages", rejected).await.status(), 502);
    assert_eq!(gw.received.lock().unwrap().len(), 1); // No replay on the backup.
    let message = simple("messages", "next request", false);
    assert_eq!(gw.send("messages", message.clone()).await.status(), 200);
    assert_eq!(
        gw.received.lock().unwrap()[1]["profileArn"],
        "backup-profile"
    );
    let logs = gw.admin_get("requests").await;
    assert_eq!(logs["requests"][0]["account_id"], *backup);
    assert_eq!(logs["requests"][0]["account_name"], "后备");
    assert_eq!(logs["requests"][1]["account_id"], *default);
    assert_eq!(
        gw.admin_get("models").await["details"][0]["modelId"],
        "backup-model"
    );
    let pause = json!({"action":"pause", "id":backup, "instance_id":instance});
    let paused: Value = change(pause).await.unwrap().json().await.unwrap();
    assert_eq!(paused["accounts"][0]["state"], "needs_token");
    assert_eq!(paused["accounts"][1]["completed"], 1);
    assert_eq!(paused["accounts"][1]["state"], "paused");
    assert_eq!(gw.send("messages", message.clone()).await.status(), 503);
    assert_eq!(gw.received.lock().unwrap().len(), 2);
    assert!(gw.admin_get("models").await["details"].is_null());
    let update = json!({"action":"update", "id":default, "token":"renewed",
                        "profile_arn":"new-profile", "instance_id":instance});
    let renewed: Value = change(update).await.unwrap().json().await.unwrap();
    assert_eq!(renewed["accounts"][0]["state"], "ready");
    assert_eq!(gw.send("messages", message).await.status(), 200);
    assert_eq!(gw.received.lock().unwrap()[2]["profileArn"], "new-profile");
    for data in [&logs, &result, &paused, &renewed] {
        for secret in [
            "upstairs",
            "standby",
            "renewed",
            "initial-profile",
            "backup-profile",
            "new-profile",
        ] {
            assert!(!data.to_string().contains(secret));
        }
    }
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
async fn catalog_actions_preserve_defaults_and_reject_stale_changes() {
    let gw = Gateway::start().await;
    let status = gw.admin_get("status").await;
    let instance = &status["instance_id"];
    assert_eq!(status["model_actions"], true);
    let action = |body: Value| {
        gw.client
            .post(format!("{}/admin/v1/models", gw.admin))
            .bearer_auth("admin")
            .json(&body)
            .send()
    };
    for (change, expected) in [
        (
            json!({"alias":"demo","target":"demo","instance_id":instance,"remove":true}),
            400,
        ),
        (
            json!({"alias":"extra","target":"extra","create_only":true}),
            400,
        ),
        (
            json!({"alias":"extra","target":"extra","instance_id":"old","create_only":true}),
            409,
        ),
        (
            json!({"alias":"extra","target":"extra","instance_id":instance,"create_only":true}),
            200,
        ),
        (
            json!({"alias":"extra","target":"new","instance_id":instance,"create_only":true}),
            409,
        ),
        (
            json!({"alias":"extra","target":"new","instance_id":instance,"remove":true}),
            409,
        ),
        (
            json!({"alias":"extra","target":"extra","instance_id":instance,"remove":"true"}),
            400,
        ),
        (
            json!({"alias":"extra","target":"extra","instance_id":instance,"remove":true,"create_only":true}),
            400,
        ),
    ] {
        assert_eq!(action(change).await.unwrap().status(), expected);
    }
    let models = gw.admin_get("models").await;
    assert_eq!(models["instance_id"], *instance);
    assert_eq!(models["mappings"], json!({"demo":"demo","extra":"extra"}));
    let removed: Value =
        action(json!({"alias":"extra","target":"extra","instance_id":instance,"remove":true}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
    assert_eq!(removed["mappings"], json!({"demo":"demo"}));
    assert_eq!(
        gw.admin_get("status").await["model_mappings"],
        removed["mappings"]
    );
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

#[tokio::test]
async fn client_keys_require_admin_and_protect_the_startup_key() {
    let gw = Gateway::start().await;
    let before = gw.admin_get("keys").await;
    assert_eq!(
        before["keys"],
        json!([{"id":"default","name":"默认密钥","primary":true,"enabled":true,
                "requests":0,"last_used_at_ms":null}])
    );
    let instance = &before["instance_id"];
    let change = |token: &str, body: Value| {
        gw.client
            .post(format!("{}/admin/v1/keys", gw.admin))
            .bearer_auth(token)
            .json(&body)
            .send()
    };
    let create = json!({"instance_id":instance,"action":"create","name":"editor"});
    assert_eq!(change("downstairs", create).await.unwrap().status(), 401);
    for (body, status) in [
        (json!({"action":"create","name":"editor"}), 409),
        (
            json!({"instance_id":"stale","action":"create","name":"editor"}),
            409,
        ),
        (
            json!({"instance_id":instance,"action":"create","name":"  "}),
            400,
        ),
        (
            json!({"instance_id":instance,"action":"disable","id":"default"}),
            409,
        ),
        (
            json!({"instance_id":instance,"action":"revoke","id":"default"}),
            409,
        ),
    ] {
        assert_eq!(change("admin", body).await.unwrap().status(), status);
    }
    assert_eq!(gw.admin_get("keys").await, before);
    assert_eq!(
        gw.send("responses", simple("responses", "ok", false))
            .await
            .status(),
        200
    );
    assert_eq!(
        gw.admin_get("requests").await["requests"][0]["key_id"],
        "default"
    );
    assert_eq!(gw.admin_get("keys").await["keys"][0]["requests"], 1);
}

#[tokio::test]
async fn named_key_is_shown_once_attributed_paused_and_revoked() {
    let gw = Gateway::start().await;
    let instance = gw.admin_get("status").await["instance_id"].clone();
    let url = format!("{}/admin/v1/keys", gw.admin);
    let change = |action: &str, id: &Value| {
        gw.client
            .post(&url)
            .bearer_auth("admin")
            .json(&json!({"instance_id":instance,"action":action,"id":id,"name":" 编辑器 "}))
            .send()
    };
    let created = change("create", &Value::Null)
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(created.headers()["cache-control"], "no-store");
    let created: Value = created.json().await.unwrap();
    let id = &created["id"];
    let token = created["token"].as_str().unwrap();
    assert_ne!(id, token);
    assert_eq!(created["keys"][1]["id"], *id);
    assert_eq!(created["keys"][1]["name"], "编辑器");
    assert_eq!(change("create", id).await.unwrap().status(), 409);
    assert_eq!(
        gw.client
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    let models = || {
        gw.client
            .get(format!("{}/v1/models", gw.data))
            .bearer_auth(token)
            .send()
    };
    assert_eq!(models().await.unwrap().status(), 200);
    assert_eq!(gw.admin_get("keys").await["keys"][1]["requests"], 0);
    let infer = || {
        gw.client
            .post(format!("{}/v1/messages", gw.data))
            .header("anthropic-version", "2023-06-01")
            .header("x-api-key", token)
            .json(&simple("messages", "ok", false))
            .send()
    };
    assert_eq!(infer().await.unwrap().status(), 200);
    let list = gw.admin_get("keys").await;
    assert_eq!(list["keys"][0]["requests"], 0);
    assert_eq!(list["keys"][1]["requests"], 1);
    assert!(list["keys"][1]["last_used_at_ms"].is_u64());
    assert!(!list.to_string().contains(token));

    for (action, expected) in [("disable", 401), ("enable", 200), ("revoke", 401)] {
        let result: Value = change(action, id)
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!result.to_string().contains(token));
        assert_eq!(infer().await.unwrap().status(), expected);
    }
    assert_eq!(change("enable", id).await.unwrap().status(), 404);
    assert_eq!(models().await.unwrap().status(), 401);
    assert_eq!(
        gw.admin_get("keys").await["keys"].as_array().unwrap().len(),
        1
    );
    let logs = gw.admin_get("requests").await;
    assert_eq!(logs["requests"].as_array().unwrap().len(), 2);
    assert_eq!(logs["requests"][0]["key_id"], *id);
    assert_eq!(logs["requests"][0]["key_name"], "编辑器");
    assert!(!logs.to_string().contains(token));
}

#[tokio::test]
async fn revocation_while_uploading_stops_dispatch() {
    let gw = Gateway::start().await;
    let instance = gw.admin_get("status").await["instance_id"].clone();
    let change = |action: &str, id: &Value| {
        gw.client
            .post(format!("{}/admin/v1/keys", gw.admin))
            .bearer_auth("admin")
            .json(&json!({"instance_id":instance,"action":action,"id":id,"name":"agent"}))
            .send()
    };
    let created: Value = change("create", &Value::Null)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let release = gw.release.clone();
    let body = reqwest::Body::wrap_stream(async_stream::stream! {
        yield Ok::<_, Infallible>(Bytes::from_static(b" "));
        release.notified().await;
        yield Ok(Bytes::from(simple("responses", "ok", false).to_string()));
    });
    let pending = tokio::spawn(
        gw.client
            .post(format!("{}/v1/responses", gw.data))
            .bearer_auth(created["token"].as_str().unwrap())
            .header("content-type", "application/json")
            .body(body)
            .send(),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while gw.admin_get("status").await["active_requests"] != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        change("revoke", &created["id"]).await.unwrap().status(),
        200
    );
    gw.release.notify_one();
    assert_eq!(pending.await.unwrap().unwrap().status(), 401);
    assert!(gw.received.lock().unwrap().is_empty());
    assert_eq!(gw.admin_get("usage").await["requests"], 0);
}
