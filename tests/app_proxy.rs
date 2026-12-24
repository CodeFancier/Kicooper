//! Exercise the actual Node bridge across a loopback socket with a simulated
//! Kiro API. No Kiro installation, client secrets or external service required.
use kicooper::{cli_proxy::Proxy, runtime_log::RuntimeLog};
use reqwest::{Client, StatusCode};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, Command},
    time::timeout,
};

fn account(root: &Path, email: &str) {
    store(
        root,
        json!({"userInfo":{"email":email,"userId":"original"}}),
    );
}

fn store(root: &Path, doc: Value) {
    let dir = root.join("Kiro/User/globalStorage");
    fs::create_dir_all(&dir).unwrap();
    let db = Connection::open(dir.join("state.vscdb")).unwrap();
    db.execute(
        "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT PRIMARY KEY, value BLOB)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO ItemTable VALUES ('kiro.kiroAgent', ?)",
        [doc.to_string()],
    )
    .unwrap();
}

async fn fixture(root: &Path, log: RuntimeLog) -> (Proxy, Child, Client) {
    if !root.join("Kiro").exists() {
        account(root, "app@example.org");
    }
    let mut child = Command::new("node")
        .arg("tests/fixtures/kiro-ide.cjs")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let code = timeout(
        Duration::from_secs(10),
        BufReader::new(child.stdout.take().unwrap())
            .lines()
            .next_line(),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    let proxy = Proxy::start_app(root.canonicalize().unwrap(), &code, 0, log)
        .await
        .unwrap();
    assert!(proxy.uses_app() && proxy.running());
    assert!(!proxy.snapshot().to_string().contains("KCP1"));
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    (proxy, child, client)
}

fn question(client: &Client, proxy: &Proxy, text: &str) -> reqwest::RequestBuilder {
    client
        .post(format!("http://{}/v1/responses", proxy.addr))
        .bearer_auth(proxy.local_key())
        .json(&json!({"model":"kiro-default","input":text}))
}

#[tokio::test]
async fn app_uses_the_paired_ide_for_both_protocols_and_never_the_cli() {
    let tmp = tempfile::tempdir().unwrap();
    // Reproduce the IDE 1.7.76 usage-only cache and 1 ms local log skew.
    let now = chrono::Local::now();
    let arn = "arn:aws:codewhisperer:us-east-1:000000000000:profile/example";
    store(
        tmp.path(),
        json!({"kiro.resourceNotifications.usageState": {
            "timestamp":now.timestamp_millis()+1
        }}),
    );
    let profile = tmp.path().join("Kiro/User/globalStorage/kiro.kiroagent");
    fs::create_dir_all(&profile).unwrap();
    fs::write(
        profile.join("profile.json"),
        json!({"arn":arn,"name":"Team"}).to_string(),
    )
    .unwrap();
    let window = tmp
        .path()
        .join("Kiro/logs/20261223T195057/window1/exthost/kiro.kiroAgent");
    fs::create_dir_all(&window).unwrap();
    let event = json!({"commandName":"GetUsageLimitsCommand","input":{"origin":"AI_EDITOR","profileArn":arn},
        "metadata":{"httpStatusCode":200},"output":{"userInfo":{"userId":"synthetic-user-A","email":"***SensitiveInformation***"}}});
    fs::write(
        window.join("q-client.log"),
        format!("{} [info] {event}\n", now.format("%Y-%m-%d %H:%M:%S%.3f")),
    )
    .unwrap();
    let log = RuntimeLog::default();
    let (proxy, mut child, client) = fixture(tmp.path(), log.clone()).await;
    let base = format!("http://{}/v1", proxy.addr);
    assert_eq!(
        client
            .get(format!("{base}/models"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let models: Value = client
        .get(format!("{base}/models"))
        .bearer_auth(proxy.local_key())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["data"][0]["owned_by"], "kiro-app");
    assert_eq!(models["data"].as_array().unwrap().len(), 1);
    for bad in [
        "#[[file:example]]",
        "text\u{1b}escape",
        "a\u{202e}b",
        &"x".repeat(65537),
    ] {
        assert_eq!(
            question(&client, &proxy, bad)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    let declined = question(&client, &proxy, "decline").send().await.unwrap();
    assert!(declined.text().await.unwrap().contains("declined"));
    let result: Value = question(&client, &proxy, "问题一\nprivate prompt")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["output"][0]["content"][0]["text"], "IDE答复 1");
    let stream = client.post(format!("{base}/messages")).header("x-api-key",proxy.local_key())
        .header("anthropic-version","2023-06-01")
        .json(&json!({"model":"kiro-default","messages":[{"role":"user","content":"第二个问题"}],"max_tokens":42,"stream":true}))
        .send().await.unwrap().text().await.unwrap();
    assert!(stream.contains("IDE答复 2") && stream.contains("message_stop"));
    assert!(!stream.contains("private"));
    assert_eq!(proxy.snapshot()["completed"], 2);
    for value in [
        "private",
        "IDE答复",
        "app@example.org",
        "synthetic-user-A",
        arn,
        "KCP1",
        proxy.local_key(),
    ] {
        assert!(!format!("{:?}", log.snapshot()).contains(value));
    }
    proxy.stop().await;
    assert!(
        timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn account_change_stops_the_app_before_submitting_another_prompt() {
    let tmp = tempfile::tempdir().unwrap();
    let (proxy, mut child, client) = fixture(tmp.path(), RuntimeLog::default()).await;
    account(tmp.path(), "another@example.org");
    let response = question(&client, &proxy, "never sent")
        .send()
        .await
        .unwrap();
    assert!(response.status().is_server_error());
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(!proxy.running());
    assert!(!tmp.path().join(".kiro/sessions").exists());
    proxy.stop().await;
}

#[tokio::test]
async fn changed_user_id_during_approval_is_rejected_even_with_the_same_email() {
    let tmp = tempfile::tempdir().unwrap();
    let (proxy, mut child, client) = fixture(tmp.path(), RuntimeLog::default()).await;
    let request = tokio::spawn(question(&client, &proxy, "hold for switch").send());
    timeout(Duration::from_secs(5), async {
        while !tmp.path().join("approving").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let db = Connection::open(tmp.path().join("Kiro/User/globalStorage/state.vscdb")).unwrap();
    db.execute(
        "UPDATE ItemTable SET value = ?",
        [json!({"userInfo":{"email":"app@example.org","userId":"switched"}}).to_string()],
    )
    .unwrap();
    fs::write(tmp.path().join("approved"), "").unwrap();
    assert!(request.await.unwrap().unwrap().status().is_server_error());
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(!proxy.running());
    assert!(!tmp.path().join(".kiro/sessions").exists());
    proxy.stop().await;
}

#[tokio::test]
async fn pending_turn_blocks_concurrent_prompts_and_stop_disconnects_the_ide() {
    let tmp = tempfile::tempdir().unwrap();
    let (proxy, mut child, client) = fixture(tmp.path(), RuntimeLog::default()).await;
    let pending = tokio::spawn(question(&client, &proxy, "pending").send());
    timeout(Duration::from_secs(5), async {
        while !tmp.path().join(".kiro/sessions/test/sess_test-1").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        question(&client, &proxy, "other")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    proxy.stop().await;
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !pending
            .await
            .unwrap()
            .is_ok_and(|r| r.status().is_success())
    );
}

#[tokio::test]
async fn an_unpaired_port_never_receives_the_prompt_or_second_half_of_the_code() {
    let tmp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let key = "a".repeat(32);
    let proof = "b".repeat(32);
    let code = format!("KCP1:{port}:{key}:{proof}");
    let start = |token: String| {
        let path = tmp.path().canonicalize().unwrap();
        async move { Proxy::start_app(path, &token, 0, RuntimeLog::default()).await }
    };
    assert!(start(code.clone()).await.is_err());
    account(tmp.path(), "current@example.org");
    for bad in [
        format!("KCP1:80:{key}:{proof}"),
        format!("{code}:extra"),
        format!("KCP1:{port}:{key}:{key}"),
    ] {
        assert!(start(bad).await.is_err());
    }
    let task = tokio::spawn(start(code));
    let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"type":"hello","key":key})
    );
    reader
        .get_mut()
        .write_all(b"{\"type\":\"ready\",\"proof\":\"nope\"}\n")
        .await
        .unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(reader.read_line(&mut line).await.unwrap(), 0);
}
