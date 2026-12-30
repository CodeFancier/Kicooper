//! Exercise the browser source through real ACP pipes and loopback HTTP, with
//! a fake CLI that cannot use the user's login or reach any Kiro service.
use super::*;
use crate::account_usage;
use std::{fs, os::unix::fs::PermissionsExt};
use tempfile::TempDir;

const RELAY: &str = r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$0.calls"
[ "$*" = 'acp --agent-engine v3 --auth-method client --workspace-trust untrusted' ]
[ -z "${KIRO_API_KEY+x}" ]
mode=$(cat "$0.mode")
if [ "$mode" = unsupported ]; then exit 2; fi
authenticate() {
    printf '{"jsonrpc":"2.0","id":%s,"method":"_kiro/auth/getAccessToken","params":{}}\n' "$1"
    IFS= read -r reply
    case "$reply" in *refreshToken*|*clientSecret*) exit 1 ;; esac
    case "$reply" in
        *"\"id\":$1,"*'"result":{'*'"accessToken":"test-access-only"'*'"provider":"Enterprise"'*) ;;
        *) exit 1 ;;
    esac
}
IFS= read -r init
case "$init" in *'"method":"initialize"'*) ;; *) exit 1 ;; esac
if [ "$mode" = auth ]; then authenticate '"initial"'; fi
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r request
if [ "$mode" = late ]; then authenticate 42; fi
if [ "$mode" = throttled ]; then
    authenticate 42
    printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":429,"message":"private diagnostic"}}'
    exit 0
fi
if [ "$mode" = error ]; then
    printf '%s\n' '{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"sensitive diagnosis"}}'
    exit 0
fi
case "$request" in
    *'"method":"_kiro/account/getUsage"'*'"params":{}'*)
        printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"success":true,"data":{"email":"private","usageBreakdowns":[{"resourceType":"CREDIT","used":0.25,"limit":50}]}}}'
        exit 0 ;;
    *'"method":"session/new"'*'"mcpServers":[]'*) ;;
    *) exit 1 ;;
esac
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[{"id":"model","currentValue":"fast","options":[{"value":"fast"}]}]}}'
IFS= read -r prompt
touch "$0.prompted"
case "$prompt" in *'"method":"session/prompt"'*'"text":"Hello"'*) ;; *) exit 1 ;; esac
authenticate 17
printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}}}'
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#;

fn relay(mode: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("kiro-cli");
    fs::write(&binary, RELAY).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(binary.with_extension("mode"), mode).unwrap();
    (dir, binary)
}

#[tokio::test]
async fn authenticates_each_browser_process_and_rejects_cli_fallback() {
    let (_dir, binary) = relay("auth");
    let log = RuntimeLog::default();
    let account = Account::fixture();
    let proxy = Proxy::start_browser(binary.clone(), account.clone(), 0, log.clone())
        .await
        .unwrap();
    assert!(proxy.uses_browser() && !proxy.uses_app());
    assert_eq!(proxy.snapshot()["model"], "fast");
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let post = || {
        http.post(format!("http://{}/v1/responses", proxy.addr))
            .bearer_auth(proxy.local_key())
            .json(&json!({"model":"fast","input":"Hello"}))
            .send()
    };

    // A successful startup must not authorize another process silently using
    // a different login. Never submit the user's prompt in that case.
    let mode = binary.with_extension("mode");
    fs::write(&mode, "no-callback").unwrap();
    let response = post().await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert!(response.text().await.unwrap().contains(acp::NO_CALLBACK));
    assert!(!binary.with_extension("prompted").exists());

    fs::write(&mode, "throttled").unwrap();
    let response = post().await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["message"],
        acp::RATE_LIMITED
    );
    assert!(!binary.with_extension("prompted").exists());
    assert_eq!(proxy.snapshot()["recent"][0]["reason"], "rate_limit");

    fs::write(&mode, "late").unwrap();
    let response = post().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let answer: Value = response.json().await.unwrap();
    assert_eq!(answer["output"][0]["content"][0]["text"], "ok");
    let summary = account_usage::read_browser(&binary, &account)
        .await
        .unwrap();
    assert_eq!(summary["pools"][0]["used"], 0.25);
    let public = json!([proxy.snapshot(), log.snapshot(), answer, summary]).to_string();
    for secret in ["test-access-only", "Enterprise", "private"] {
        assert!(!public.contains(secret));
    }
    let calls = fs::read_to_string(binary.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().count(), 5);
    assert!(calls.lines().all(|args| args.starts_with("acp ")));
    proxy.stop().await;
}

#[tokio::test]
async fn browser_startup_and_usage_require_callback_and_never_suggest_cli_login() {
    for (mode, expected) in [
        ("no-callback", acp::NO_CALLBACK),
        ("unsupported", acp::NO_CALLBACK),
        ("error", acp::BROWSER_LOGIN),
    ] {
        let (_dir, binary) = relay(mode);
        let account = Account::fixture();
        assert_eq!(
            Proxy::start_browser(binary.clone(), account.clone(), 0, RuntimeLog::default())
                .await
                .err(),
            Some(expected)
        );
        assert_eq!(
            account_usage::read_browser(&binary, &account).await,
            Err(expected)
        );
        assert!(!binary.with_extension("prompted").exists());
    }
}
