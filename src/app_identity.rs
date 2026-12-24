//! Kiro can retain a snapshot after sign-out. Use it for display and to veto
//! changed accounts, never as authorization or as a substitute for IDE pairing.
mod usage_log;

use crate::cli_identity::{Identity, valid_profile_arn};
use rusqlite::{Connection, OpenFlags, OptionalExtension, limits::Limit};
use serde_json::{Value, json};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::{ErrorKind, Read},
    path::Path,
    sync::LazyLock,
    time::Duration,
};

// Only project the account fields from the IDE extension's own entry.
// VS Code storage can contain either BLOB or TEXT values. The dots in the
// usage-state key are literal and the timestamp is milliseconds since epoch.
const ACCOUNT_QUERY: &str = r#"
    SELECT json_type(doc, '$.userInfo'),
           CASE WHEN json_type(doc, '$.userInfo.email') = 'text'
                THEN json_extract(doc, '$.userInfo.email') END,
           json_extract(doc, '$."kiro.resourceNotifications.usageState".timestamp'),
           CASE WHEN json_type(doc, '$.userInfo.userId') = 'text'
                THEN nullif(trim(json_extract(doc, '$.userInfo.userId')), '') END
      FROM (SELECT CAST(value AS TEXT) AS doc FROM ItemTable
            WHERE key IN ('kiro.kiroAgent', 'kiro.kiroagent'))
"#;

struct Record {
    kind: Option<String>,
    email: Option<String>,
    synced_ms: Option<i64>,
    user_id: Option<String>,
}

fn query(path: &Path) -> rusqlite::Result<Option<Record>> {
    // Respect SQLite locks and committed WAL updates while Kiro is running.
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 2 * 1024 * 1024)?;
    db.pragma_update(None, "trusted_schema", false)?;
    db.query_one(ACCOUNT_QUERY, [], |row| {
        Ok(Record {
            kind: row.get(0)?,
            email: row.get(1)?,
            synced_ms: row
                .get::<_, i64>(2)
                .ok()
                .filter(|ms| (1_000_000_000_000..10_000_000_000_000).contains(ms)),
            user_id: row.get(3)?,
        })
    })
    .optional()
}

#[derive(Default)]
struct Profile {
    name: Option<&'static str>,
    arn: Option<String>,
}

// A profile name can also be a team name. Keep arbitrary names and ARNs private.
fn profile(storage: &Path) -> Option<Profile> {
    const MAX_SIZE: u64 = 16 * 1024;
    let path = storage.join("kiro.kiroagent/profile.json");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_SIZE {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_SIZE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SIZE {
        return None;
    }
    let profile: Value = serde_json::from_slice(&bytes).ok()?;
    let name = match profile["name"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "google" => Some("Google"),
        "github" => Some("GitHub"),
        "builderid" | "aws builder id" => Some("AWS Builder ID"),
        "iam identity center" => Some("IAM Identity Center"),
        _ => None,
    };
    let arn = profile["arn"]
        .as_str()
        .filter(|s| valid_profile_arn(s))
        .map(str::to_owned);
    Some(Profile { name, arn })
}

// A profile can be shared by many users. Compare the full configuration
// identifiers independently of the email and never expose either ARN.
fn compare_profile(mut view: Value, arn: Option<&str>, cli: Option<(&Identity, &str)>) -> Value {
    if let Some(arn) = arn {
        view["cli_revision"] = json!(cli.map(|(_, revision)| revision));
        view["profile_match"] = json!(
            cli.and_then(|(identity, _)| identity.profile_arn())
                .map(|other| other == arn)
        );
    }
    view
}

fn empty(state: &str) -> Value {
    json!({"state":state, "email":null, "profile_name":null, "synced_ms":null})
}

// A display label for distinguishing account changes during this run. The
// random seed is never persisted. Never use a short label for identity checks.
fn account_label(user: &str) -> String {
    static LABELS: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    format!("{:08X}", LABELS.hash_one(user) as u32)
}

/// Read the default IDE profile under the OS configuration directory.
/// No storage paths, raw SQLite errors or private IDs leave this module.
pub fn read(config_dir: &Path) -> Value {
    read_with_cli(config_dir, None)
}

/// Optionally compare against a snapshot from the existing CLI scan.
pub fn read_with_cli(config_dir: &Path, cli: Option<(&Identity, &str)>) -> Value {
    snapshot(config_dir, cli).0
}

// Private, full-length values for detecting changes. Never compare the short
// UI label or assume the same profile represents the same person.
#[derive(PartialEq, Eq)]
pub(crate) struct Account {
    user: Option<String>,
    email: Option<String>,
    profile: Option<String>,
}

pub(crate) async fn account(config_dir: &Path) -> Option<Account> {
    let path = config_dir.to_owned();
    tokio::task::spawn_blocking(move || snapshot(&path, None).1)
        .await
        .ok()?
}

fn snapshot(config_dir: &Path, cli: Option<(&Identity, &str)>) -> (Value, Option<Account>) {
    let unavailable = |state| (empty(state), None);
    let storage = config_dir.join("Kiro/User/globalStorage");
    let path = storage.join("state.vscdb");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => (),
        Err(e) if e.kind() == ErrorKind::NotFound => return unavailable("missing"),
        _ => return unavailable("unknown"),
    }
    let record = match query(&path) {
        Ok(Some(record)) => record,
        Ok(None) => return unavailable("missing"),
        Err(_) => return unavailable("unknown"),
    };
    match record.kind.as_deref() {
        Some("null") => return unavailable("signed_out"),
        // Kiro 1.7.76 stores the usage snapshot without userInfo. Only this
        // shape can use the log. Never override an explicit null or a read error.
        None if let Some(synced_ms) = record.synced_ms => {
            let usage = usage_log::matched(&config_dir.join("Kiro/logs"), synced_ms);
            let profile = profile(&storage).unwrap_or_default();
            // profile.json can survive a switch. On usage-only IDE versions
            // require the same ARN in the matched IDE request as well.
            let arn = profile
                .arn
                .as_deref()
                .filter(|arn| usage.as_ref().and_then(|u| u.profile_arn.as_deref()) == Some(*arn));
            let view = json!({
                "state": if usage.is_some() { "identified" } else { "usage_only" },
                "account_label":usage.as_ref().map(|u| account_label(&u.user)),
                "email":null, "profile_name":profile.name, "synced_ms":synced_ms
            });
            let view = compare_profile(view, arn, cli);
            let account = usage.and_then(|u| {
                if profile.arn.is_some() && profile.arn != u.profile_arn {
                    return None;
                }
                Some(Account {
                    user: Some(u.user),
                    email: None,
                    profile: u.profile_arn,
                })
            });
            return (view, account);
        }
        Some("object") => (),
        _ => return unavailable("unknown"),
    }
    let email = record
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| crate::cli_identity::valid_email(s) && !s.contains(['*', '…']));
    // The separate profile file may survive a switch. It is a label only,
    // never evidence of a login or of the email's authentication provider.
    if email.is_none() && record.user_id.is_none() {
        return unavailable("unknown");
    }
    let profile = profile(&storage).unwrap_or_default();
    if email.is_none() && profile.name.is_none() && profile.arn.is_none() {
        return unavailable("unknown");
    }
    let view = json!({"state":"cached", "email":email, "profile_name":profile.name, "synced_ms":record.synced_ms});
    let view = compare_profile(view, profile.arn.as_deref(), cli);
    (
        view,
        email.map(|address| Account {
            user: record.user_id,
            email: Some(address.to_owned()),
            profile: profile.arn,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn database(root: &Path) -> (Connection, PathBuf) {
        let storage = root.join("Kiro/User/globalStorage");
        fs::create_dir_all(storage.join("kiro.kiroagent")).unwrap();
        let db = Connection::open(storage.join("state.vscdb")).unwrap();
        db.execute_batch("CREATE TABLE ItemTable (key TEXT UNIQUE, value BLOB)")
            .unwrap();
        (db, storage.join("kiro.kiroagent/profile.json"))
    }

    fn store(db: &Connection, doc: &str) {
        db.execute(
            "INSERT OR REPLACE INTO ItemTable VALUES ('kiro.kiroAgent', ?)",
            [doc],
        )
        .unwrap();
    }

    // The 1.7.76 extension persists a usage timestamp but omits userInfo.
    fn usage_snapshot(db: &Connection) -> i64 {
        use chrono::{Local, TimeZone};
        let synced = Local
            .with_ymd_and_hms(2026, 9, 18, 14, 31, 56)
            .unwrap()
            .timestamp_millis()
            + 123;
        store(
            db,
            &json!({"kiro.resourceNotifications.usageState":{
                "timestamp":synced, "usageBreakdowns":[{"resourceType":"CREDIT","currentUsage":1}]
            }})
            .to_string(),
        );
        synced
    }

    fn log_path(root: &Path, window: &str) -> PathBuf {
        let dir = root
            .join("Kiro/logs/20260918T143000")
            .join(window)
            .join("exthost/kiro.kiroAgent");
        fs::create_dir_all(&dir).unwrap();
        dir.join("q-client.log")
    }

    fn limits(time: &str, info: Value) -> String {
        let event = json!({
            "clientName":"CodeWhispererRuntimeClient","commandName":"GetUsageLimitsCommand",
            "input":{"origin":"AI_EDITOR","profileArn":ARN,"isEmailRequired":true},
            "output":{"userInfo":info,"usageBreakdownList":[]},
            "metadata":{"httpStatusCode":200,"requestId":"private"}
        });
        format!("2026-09-18 {time} [info] {event}\r\n")
    }

    const ARN: &str = "arn:aws:codewhisperer:us-east-1:000000000000:profile/example";

    fn cli(arn: Option<&str>) -> Identity {
        let mut whoami = json!({
            "accountType":"IamIdentityCenter","startUrl":"https://example.org/start",
            "region":"us-east-1","email":"cli@example.org"
        })
        .to_string();
        if let Some(arn) = arn {
            whoami.push_str(&format!("\n\nProfile:\nExample Team\n{arn}\n"));
        }
        crate::cli_identity::parse(whoami.as_bytes())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn compares_kiro_1776_profiles_without_attributing_the_cli_email() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, profile) = database(&root);
        let synced = usage_snapshot(&db);
        fs::write(
            profile,
            json!({"arn":ARN,"name":"Example Team"}).to_string(),
        )
        .unwrap();
        fs::write(
            log_path(&root, "window1"),
            limits(
                "14:31:56.122",
                json!({"userId":"synthetic-user-A","email":"***SensitiveInformation***"}),
            ),
        )
        .unwrap();
        let compare = |arn: Option<&str>| read_with_cli(&root, Some((&cli(arn), "current")));
        let view = compare(Some(ARN));
        assert_eq!(
            view,
            json!({
                "state":"identified","email":null,"profile_name":null,"synced_ms":synced,
                "account_label":account_label("synthetic-user-A"),
                "profile_match":true, "cli_revision":"current"
            })
        );
        for other in [
            ARN.replace("us-east-1", "eu-central-1"),
            ARN.replace("000000000000", "000000000001"),
            ARN.replace("example", "Example"),
        ] {
            let different = compare(Some(&other));
            assert_eq!(different["profile_match"], false);
            assert_eq!(different["account_label"], view["account_label"]);
            assert!(different["email"].is_null());
        }
        assert!(compare(None)["profile_match"].is_null());
        let offline = read(&root);
        assert!(offline["cli_revision"].is_null());
        assert!(offline["profile_match"].is_null());
        assert_eq!(offline["account_label"], view["account_label"]);

        // A shared profile remains independent of an older IDE's own cached email.
        store(&db, r#"{"userInfo":{"email":"app@example.org"}}"#);
        let cached = compare(Some(ARN));
        assert_eq!(cached["profile_match"], true);
        assert_eq!(cached["email"], "app@example.org");
        store(&db, r#"{"userInfo":null}"#);
        assert_eq!(compare(Some(ARN)), empty("signed_out"));
    }

    #[test]
    fn suppresses_profile_comparison_when_ide_records_are_missing_or_disagree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, profile) = database(&root);
        usage_snapshot(&db);
        let account = cli(Some(ARN));
        let view = || read_with_cli(&root, Some((&account, "current")));
        let path = log_path(&root, "window1");
        let event = limits("14:31:56.122", json!({"userId":"synthetic-user-A"}));
        fs::write(&path, &event).unwrap();
        assert!(view()["profile_match"].is_null());
        for arn in [
            "",
            "example",
            "***SensitiveInformation***",
            &ARN.replace("example", "other"),
        ] {
            fs::write(
                &profile,
                json!({"arn":arn,"name":"Example Team"}).to_string(),
            )
            .unwrap();
            assert!(view()["profile_match"].is_null());
        }
        fs::write(
            &profile,
            json!({"arn":ARN,"name":"Example Team"}).to_string(),
        )
        .unwrap();
        for unrelated in [
            event.replace("profileArn", "unknown"),
            event.replace(ARN, "private"),
            event.replace("14:31:56", "14:30:56"),
            event.replace("200", "403"),
        ] {
            fs::write(&path, unrelated).unwrap();
            assert!(view()["profile_match"].is_null());
        }
        fs::write(&path, &event).unwrap();
        fs::write(
            log_path(&root, "window2"),
            event.replace("example", "other"),
        )
        .unwrap();
        let conflict = view();
        assert_eq!(conflict["state"], "identified");
        assert!(conflict["profile_match"].is_null());
    }

    #[test]
    fn identifies_a_sync_without_ever_using_log_emails() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, _) = database(&root);
        let synced = usage_snapshot(&db);
        let path = log_path(&root, "window1");
        // 1.7.76 can omit the email or redact it. The last sync differs
        // from the database write by just one millisecond.
        let first = limits("14:31:02.321", json!({"userId":"private-A"}));
        let second = limits(
            "14:31:24.010",
            json!({"userId":"private-A","email":"***SensitiveInformation***"}),
        );
        let latest = limits(
            "14:31:56.122",
            json!({"userId":"private-A","email":"***SensitiveInformation***"}),
        );
        let log = format!("{}\n{first}{second}{latest}", "x".repeat(540_000));
        fs::write(&path, &log).unwrap();
        let label = account_label("private-A");
        assert_eq!(label.len(), 8);
        assert_eq!(
            read(&root),
            json!({
                "state":"identified","email":null,"account_label":label,
                "profile_name":null,"synced_ms":synced
            })
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), log);
        for value in [
            json!(null),
            json!("a@example.org"),
            json!("a***@example.org"),
        ] {
            fs::write(
                &path,
                limits("14:31:56.122", json!({"userId":"private-A","email":value})),
            )
            .unwrap();
            let view = read(&root);
            assert_eq!(view["account_label"], label);
            assert!(view["email"].is_null());
            assert!(!view.to_string().contains("private-A"));
        }
        let current = limits(
            "14:31:56.111",
            json!({"userId":"private-B","email":"b@example.org"}),
        );
        fs::write(&path, format!("{first}{current}")).unwrap();
        assert_eq!(read(&root)["account_label"], account_label("private-B"));
        assert!(read(&root)["email"].is_null());
        let (prefix, body) = current.split_once("[info] ").unwrap();
        let request = r#"{"commandName":"GetUsageLimitsCommand","input":{"origin":"AI_EDITOR"}}"#;
        let pretty =
            serde_json::to_string_pretty(&serde_json::from_str::<Value>(body).unwrap()).unwrap();
        fs::write(&path, format!("{prefix}{request}\n{prefix}{pretty}\n")).unwrap();
        assert_eq!(read(&root)["account_label"], account_label("private-B"));
        fs::write(log_path(&root, "window2"), latest).unwrap();
        assert_eq!(read(&root)["state"], "usage_only");
    }

    #[test]
    fn rejects_unrelated_old_or_conflicting_account_ids() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, _) = database(&root);
        let synced = usage_snapshot(&db);
        let only = json!({"state":"usage_only","account_label":null,"email":null,
                          "profile_name":null,"synced_ms":synced});
        assert_eq!(read(&root), only);
        let path = log_path(&root, "window1");
        let entry = limits(
            "14:31:56.109",
            json!({"email":"a@example.org","userId":"private"}),
        );
        let newer = entry.replace("14:31:56.109", "14:31:57.200");
        for bad in [
            entry.replace("14:31:56", "14:31:42"),
            entry.replace("14:31:56", "14:32:04"),
            entry.replace("GetUsageLimitsCommand", "ChatCommand"),
            entry.replace("CodeWhispererRuntimeClient", "UnrelatedClient"),
            entry.replace("AI_EDITOR", "CLI"),
            entry.replace("origin", "missing"),
            entry.replace("\"AI_EDITOR\"", "false"),
            entry.replace("200", "403"),
            entry.replace(
                "\"userId\":\"private\"",
                "\"userId\":\"***SensitiveInformation***\"",
            ),
            entry.replace("\"userId\":\"private\"", "\"userId\":\"a@example.org\""),
            entry.replace("private", "REDACTED"),
            entry.replace("private", "unknown"),
            entry.replace("private", "xxxx"),
            entry.replace("private", "---"),
            entry.replace("userInfo", "unrelated"),
            entry[23..].to_string(),
            format!(
                "{entry}{}",
                newer.replace("\"httpStatusCode\":200", "\"httpStatusCode\":401")
            ),
            format!(
                "{entry}{}",
                entry.replace("\"userId\":\"private\"", "\"userId\":\"other\"")
            ),
            format!("{entry}{}", entry.replace("14:31:56", "14:32:24")),
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(read(&root), only);
        }
        fs::write(&path, &entry).unwrap();
        fs::create_dir_all(root.join("Kiro/logs/20260918T143200")).unwrap();
        assert_eq!(read(&root), only);
    }

    #[test]
    fn explicit_logout_and_existing_database_identity_take_precedence_over_logs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, _) = database(&root);
        let synced = usage_snapshot(&db);
        fs::write(
            log_path(&root, "window1"),
            limits(
                "14:31:56.005",
                json!({"email":"a@example.org","userId":"private"}),
            ),
        )
        .unwrap();
        assert_eq!(read(&root)["state"], "identified");
        for info in [Value::Null, json!({"email":"db@example.org"})] {
            store(
                &db,
                &json!({"userInfo":info,
                "kiro.resourceNotifications.usageState":{"timestamp":synced}})
                .to_string(),
            );
            let record = read(&root);
            if info.is_null() {
                assert_eq!(record, empty("signed_out"));
            } else {
                assert_eq!(record["email"], "db@example.org");
                assert!(record.get("account_label").is_none());
            }
        }
    }

    #[test]
    fn only_projects_display_fields_from_the_ide_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, profile) = database(&root);
        fs::write(&profile, r#"{"name":"Github","arn":"private"}"#).unwrap();
        db.execute("INSERT INTO ItemTable VALUES ('other', 'not json')", [])
            .unwrap();
        assert_eq!(read(&root), empty("missing"));
        let doc = json!({
            "email":"unrelated@example.org",
            "userInfo":{"email":"  dev@example.org  ","userId":"private"},
            "kiro.resourceNotifications.usageState":{"timestamp":1783480365829_i64},
            "accountId":"private", "subscriptionInfo":{"subscriptionTitle":"private"}
        });
        db.execute(
            "INSERT INTO ItemTable VALUES ('kiro.kiroAgent', ?)",
            [doc.to_string().as_bytes()],
        )
        .unwrap();
        let path = root.join("Kiro/User/globalStorage/state.vscdb");
        let before = fs::read(&path).unwrap();
        assert_eq!(
            read(&root),
            json!({
                "state":"cached", "email":"dev@example.org", "profile_name":"GitHub", "synced_ms":1783480365829_i64
            })
        );
        assert_eq!(fs::read(path).unwrap(), before);
        for name in ["private team", "Google login", ""] {
            fs::write(&profile, json!({"name":name}).to_string()).unwrap();
            assert!(read(&root)["profile_name"].is_null());
        }
    }

    #[test]
    fn sees_committed_switches_and_clears_old_data_even_if_profile_remains() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, profile) = database(&root);
        db.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        store(&db, r#"{"userInfo":{"email":"first@example.org"}}"#);
        assert_eq!(read(&root)["email"], "first@example.org");
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        store(&db, r#"{"userInfo":{"email":"second@example.org"}}"#);
        assert_eq!(read(&root)["email"], "first@example.org");
        db.execute_batch("COMMIT").unwrap();
        assert_eq!(read(&root)["email"], "second@example.org");
        fs::write(profile, r#"{"name":"Google"}"#).unwrap();
        store(&db, r#"{"userInfo":{"userId":"private"}}"#);
        assert_eq!(
            read(&root),
            json!({"state":"cached", "profile_name":"Google", "email":null, "synced_ms":null})
        );
        store(&db, r#"{"userInfo":null,"email":"old@example.org"}"#);
        assert_eq!(read(&root), empty("signed_out"));
        store(&db, "{}");
        assert_eq!(read(&root), empty("unknown"));
        store(&db, r#"{"userInfo":{}}"#);
        assert_eq!(read(&root), empty("unknown"));
    }

    #[test]
    fn missing_locked_corrupt_or_ambiguous_storage_never_returns_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(read(&root), empty("missing"));
        assert!(!root.join("Kiro").exists());
        let (db, _) = database(&root);
        for bad in [
            "not json",
            r#"{"userInfo":"private"}"#,
            r#"{"userInfo":{"email":"user@@example.org"}}"#,
            r#"{"userInfo":{"email":"u***@example.org"}}"#,
            r#"{"userInfo":{"email":"user\nname@example.org"}}"#,
            r#"{"userInfo":{"email":{"name":"user@example.org"}}}"#,
            &json!({"userInfo":{"email":"a".repeat(320)+"@example.org"}}).to_string(),
            &json!({"userInfo":{"email":"dev@example.org"},"padding":" ".repeat(2*1024*1024)})
                .to_string(),
        ] {
            store(&db, bad);
            assert_eq!(read(&root), empty("unknown"));
        }
        store(&db, r#"{"userInfo":{"email":"dev@example.org"}}"#);
        db.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert_eq!(read(&root), empty("unknown"));
        db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(read(&root)["email"], "dev@example.org");
        db.execute(
            "INSERT INTO ItemTable VALUES ('kiro.kiroagent', ?)",
            [r#"{"userInfo":{"email":"other@example.org"}}"#],
        )
        .unwrap();
        assert_eq!(read(&root), empty("unknown"));
        drop(db);
        fs::write(root.join("Kiro/User/globalStorage/state.vscdb"), "broken").unwrap();
        assert_eq!(read(&root), empty("unknown"));
    }
}
