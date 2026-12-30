//! Account-wide credits for the desktop UI. Keep them separate from proxy counters.
use crate::{Checked, acp, browser::Account, cli_identity::Identity};
use serde_json::{Value, json};
use std::path::Path;

const UNAVAILABLE: &str = "未能读取账户用量，请检查网络和 Kiro CLI 版本后重试";
const THROTTLED: &str = "账户用量查询过于频繁，请稍后重试";

/// Only release a result for the login that the desktop user saw when opening the view.
pub async fn read(binary: &Path, expected: &Identity) -> Checked<Value> {
    expected.verify(binary).await?;
    let reply = acp::Session::account_usage(binary, None)
        .await
        .map_err(|e| match e {
            acp::LOGIN => "请先运行 kiro-cli login 登录",
            acp::RATE_LIMITED => THROTTLED,
            acp::TIMEOUT => "读取账户用量超时，请重试",
            _ => UNAVAILABLE,
        })?;
    expected.verify(binary).await?;
    parse(&reply)
}

/// The browser account is pinned to this ACP process. Never inspect the CLI login.
pub async fn read_browser(binary: &Path, account: &Account) -> Checked<Value> {
    let reply = acp::Session::account_usage(binary, Some(account))
        .await
        .map_err(|e| match e {
            acp::BROWSER_LOGIN | acp::NO_CALLBACK => e,
            acp::RATE_LIMITED => THROTTLED,
            acp::TIMEOUT => "读取账户用量超时，请重试",
            _ => UNAVAILABLE,
        })?;
    parse(&reply)
}

fn amount(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn pool(entry: &Value, kind: &str) -> Option<Value> {
    if entry["isActive"] == false || entry["daysUntilExpiry"].as_i64().is_some_and(|d| d < 0) {
        return None;
    }
    let used = amount(&entry["used"])?;
    let limit = if entry["hasLimit"] == false {
        None
    } else {
        amount(&entry["total"]).or_else(|| amount(&entry["limit"]))
    };
    let days = entry["daysUntilExpiry"].as_u64();
    Some(json!({"kind":kind, "used":used, "limit":limit, "expires_in_days":days}))
}

// Whitelist fields from the ACP response. In particular, never forward the
// CLI's free-form message, account metadata, grant names or raw errors.
fn parse(reply: &Value) -> Checked<Value> {
    if reply["success"] == false {
        return Err(UNAVAILABLE);
    }
    let data = &reply["data"];
    let plan = data["planName"].as_str().map(str::trim).filter(|s| {
        (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" +-_().".contains(&b))
    });
    let reset = data["billingCycleReset"].as_str().filter(|s| {
        s.len() == 10
            && s.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            })
    });

    let mut pools = Vec::new();
    for entry in data["usageBreakdowns"].as_array().into_iter().flatten() {
        let kind = match entry["resourceType"].as_str() {
            Some("CREDIT") => "plan",
            None if entry["displayName"] == "Credits" => "plan",
            Some("BONUS_CREDIT") => "bonus",
            _ => continue,
        };
        if let Some(row) = pool(entry, kind) {
            pools.push(row);
        }
    }
    for (key, kind) in [("bonusCredits", "bonus"), ("addOnCredits", "addon")] {
        let Some(entries) = data[key].as_array() else {
            continue;
        };
        // Prefer individual grants with expiry dates over the aggregate.
        let grants: Vec<_> = entries
            .iter()
            .filter_map(|entry| pool(entry, kind))
            .collect();
        if !grants.is_empty() {
            pools.retain(|row| row["kind"] != kind);
            pools.extend(grants);
        }
    }
    if pools.is_empty() {
        return Err("Kiro CLI 暂未返回账户额度，请检查登录状态和 CLI 版本");
    }
    Ok(json!({"plan":plan, "reset":reset, "pools":pools}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_credit_pools_and_separates_active_grants() {
        let summary = parse(&json!({"success":true, "message":"private", "data":{
            "planName":"KIRO PRO MAX", "billingCycleReset":"2027-01-01", "email":"private",
            "usageBreakdowns":[
                {"resourceType":"TOKEN","used":400,"limit":500},
                {"resourceType":"CREDIT","used":1868.39,"limit":5000,"percentage":37,"hasLimit":true},
                {"resourceType":"BONUS_CREDIT","used":12,"limit":100}
            ],
            "bonusCredits":[{"name":"private","used":12,"total":100,"daysUntilExpiry":7},
                {"used":0,"total":30,"daysUntilExpiry":-1}],
            "addOnCredits":[{"used":0,"total":50,"isActive":true},{"used":1,"total":30,"isActive":false}]
        }})).unwrap();
        assert_eq!(
            summary,
            json!({
                "plan":"KIRO PRO MAX","reset":"2027-01-01","pools":[
                    {"kind":"plan","used":1868.39,"limit":5000.0,"expires_in_days":null},
                    {"kind":"bonus","used":12.0,"limit":100.0,"expires_in_days":7},
                    {"kind":"addon","used":0.0,"limit":50.0,"expires_in_days":null}
                ]
            })
        );
    }

    #[test]
    fn preserves_overages_and_never_invents_a_limit_or_usage() {
        let data = json!({
            "planName":"private@example.org", "billingCycleReset":"invalid",
            "usageBreakdowns":[
                {"resourceType":"CREDIT","used":10.5,"limit":10},
                {"displayName":"Credits","used":0,"limit":0,"hasLimit":false}
            ]
        });
        let summary = parse(&json!({"data":data})).unwrap();
        assert_eq!(
            summary,
            json!({"plan":null, "reset":null, "pools":[
                {"kind":"plan","used":10.5,"limit":10.0,"expires_in_days":null},
                {"kind":"plan","used":0.0,"limit":null,"expires_in_days":null}
            ]})
        );
        assert!(parse(&json!({"success":false,"data":data})).is_err());
        for entries in [
            json!([]),
            json!([
                {"resourceType":"CREDIT","used":-1},
                {"resourceType":"CREDIT","used":"unavailable"},
                {"resourceType":"CREDIT","limit":100}
            ]),
        ] {
            assert!(parse(&json!({"data":{"usageBreakdowns":entries}})).is_err());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reads_only_the_account_rpc_and_rejects_a_changed_login() {
        use crate::cli_identity;
        use std::{fs, os::unix::fs::PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("kiro-cli");
        let mode = dir.path().join("kiro-cli.mode");
        fs::write(&binary, r#"#!/bin/sh
set -eu
if [ "$*" = "whoami --format json" ]; then
    if [ -f "$0.changed" ]; then echo '{"provider":"Google","userId":"second"}'
    else echo '{"provider":"Google","userId":"first"}'; fi
    exit 0
fi
[ "$*" = 'acp --agent-engine v3 --auth-method cli --workspace-trust untrusted' ]
IFS= read -r init
case "$init" in *'"method":"initialize"'*) ;; *) exit 1 ;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r query
case "$query" in *'"method":"_kiro/account/getUsage"'*'"params":{}'*) ;; *) exit 1 ;; esac
case "$(cat "$0.mode")" in
    switch) touch "$0.changed" ;;
    throttled) echo '{"jsonrpc":"2.0","id":2,"error":{"code":429,"message":"private"}}'; exit 0 ;;
    unsupported) echo '{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"private"}}'; exit 0 ;;
esac
echo '{"jsonrpc":"2.0","id":2,"result":{"success":true,"data":{"usageBreakdowns":[{"resourceType":"CREDIT","used":0.25,"limit":50}]}}}'
"#).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let identity = cli_identity::read(&binary).await.unwrap().unwrap();
        fs::write(&mode, "ok").unwrap();
        let summary = read(&binary, &identity).await.unwrap();
        assert_eq!(summary["pools"][0]["used"], 0.25);
        fs::write(&mode, "unsupported").unwrap();
        assert_eq!(read(&binary, &identity).await, Err(UNAVAILABLE));
        fs::write(&mode, "throttled").unwrap();
        assert_eq!(read(&binary, &identity).await, Err(THROTTLED));
        fs::write(&mode, "switch").unwrap();
        assert_eq!(read(&binary, &identity).await, Err(cli_identity::CHANGED));
    }
}
