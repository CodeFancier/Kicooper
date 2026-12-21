//! Opt-in smoke test. Does not read application files or print credentials.
use kicooper::{
    account_usage,
    cli_identity::{self, Identity},
    cli_proxy::Proxy,
};
use serde_json::{Value, json};

#[tokio::test]
#[ignore = "Reads account credits from the signed-in Kiro CLI without a prompt"]
async fn cli_account_usage() {
    let binary = cli_identity::locate().expect("Kiro CLI not found");
    let account = cli_identity::read(&binary)
        .await
        .unwrap()
        .expect("Run kiro-cli login first");
    let usage = account_usage::read(&binary, &account).await.unwrap();
    assert!(usage["pools"][0]["used"].is_number());
}

async fn connect() -> Proxy {
    let binary = cli_identity::locate().expect("Kiro CLI not found");
    let account: Identity = cli_identity::read(&binary)
        .await
        .unwrap()
        .expect("Run kiro-cli login first");
    assert!(
        account.identifiable(),
        "Kiro did not return an account identifier"
    );
    let proxy = Proxy::start(binary, account, 0).await.unwrap();
    let info = proxy.snapshot();
    println!(
        "CLI connected. sandbox={}; model options={}",
        info["sandbox"],
        info["models"].as_array().unwrap().len()
    );
    proxy
}

#[tokio::test]
#[ignore = "Opens a local Kiro CLI session, without a prompt"]
async fn cli_handshake() {
    let proxy = connect().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{}/v1/models", proxy.addr);
    let models: Value = client
        .get(url)
        .bearer_auth(proxy.local_key())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["data"][0]["id"], "kiro-default");
    proxy.stop().await;
}

#[tokio::test]
#[ignore = "Requires explicit opt-in. Sends one real prompt and may consume Kiro credits"]
async fn cli_stream_ok() {
    assert_eq!(
        std::env::var("KICOOPER_LIVE_TEST").as_deref(),
        Ok("send-one-ok")
    );
    let proxy = connect().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let response=client.post(format!("http://{}/v1/responses",proxy.addr))
        .bearer_auth(proxy.local_key())
        .json(&json!({"model":"kiro-default","input":"Reply with only OK. Do not use any tools.","store":false,"stream":true}))
        .send().await.unwrap().error_for_status().unwrap();
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let body = response.text().await.unwrap();
    let mut result = String::new();
    let mut complete = false;
    for line in body.lines().filter_map(|s| s.strip_prefix("data: ")) {
        let item: Value = serde_json::from_str(line).unwrap();
        match item["type"].as_str() {
            Some("response.output_text.delta") => result.push_str(item["delta"].as_str().unwrap()),
            Some("response.completed") => complete = true,
            Some("response.failed") => panic!(
                "ACP stream failed: {}",
                item["response"]["error"]["message"]
            ),
            _ => (),
        }
    }
    assert!(complete, "SSE never completed");
    assert!(result.trim() == "OK", "unexpected response text");
    assert_eq!(proxy.snapshot()["completed"], 1);
    proxy.stop().await;
}
