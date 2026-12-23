//! Display-only Kiro IDE metadata. The IDE can retain this snapshot after
//! sign-out, so it must never authorize a proxy or stand in for CLI identity.
mod usage_log;

use rusqlite::{Connection, OpenFlags, OptionalExtension, limits::Limit};
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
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
                THEN length(trim(json_extract(doc, '$.userInfo.userId'))) > 0 ELSE 0 END
      FROM (SELECT CAST(value AS TEXT) AS doc FROM ItemTable
            WHERE key IN ('kiro.kiroAgent', 'kiro.kiroagent'))
"#;

struct Record {
    kind: Option<String>,
    email: Option<String>,
    synced_ms: Option<i64>,
    has_user_id: bool,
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
            has_user_id: row.get(3)?,
        })
    })
    .optional()
}

// A profile name can also be a team name. Never display arbitrary names or
// the profile ARN, or use a profile without an accompanying account record.
fn profile_name(storage: &Path) -> Option<&'static str> {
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
    match profile["name"].as_str()?.to_ascii_lowercase().as_str() {
        "google" => Some("Google"),
        "github" => Some("GitHub"),
        "builderid" | "aws builder id" => Some("AWS Builder ID"),
        "iam identity center" => Some("IAM Identity Center"),
        _ => None,
    }
}

fn empty(state: &str) -> Value {
    json!({"state":state, "email":null, "profile_name":null, "synced_ms":null})
}

/// Read the default IDE profile under the OS configuration directory.
/// No storage paths, raw SQLite errors or private IDs leave this module.
pub fn read(config_dir: &Path) -> Value {
    let storage = config_dir.join("Kiro/User/globalStorage");
    let path = storage.join("state.vscdb");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => (),
        Err(e) if e.kind() == ErrorKind::NotFound => return empty("missing"),
        _ => return empty("unknown"),
    }
    let record = match query(&path) {
        Ok(Some(record)) => record,
        Ok(None) => return empty("missing"),
        Err(_) => return empty("unknown"),
    };
    match record.kind.as_deref() {
        Some("null") => return empty("signed_out"),
        // Kiro 1.7.76 stores the usage snapshot without userInfo. Only this
        // shape can use the log. Never override an explicit null or a read error.
        None if let Some(synced_ms) = record.synced_ms => {
            let email = usage_log::email(&config_dir.join("Kiro/logs"), synced_ms);
            return json!({
                "state": if email.is_some() { "cached" } else { "usage_only" },
                "from_usage_log": email.is_some(),
                "email":email, "profile_name":profile_name(&storage), "synced_ms":synced_ms
            });
        }
        Some("object") => (),
        _ => return empty("unknown"),
    }
    let email = record
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| crate::cli_identity::valid_email(s));
    // The separate profile file may survive a switch. It is a label only,
    // never evidence of a login or of the email's authentication provider.
    if email.is_none() && !record.has_user_id {
        return empty("unknown");
    }
    let profile = profile_name(&storage);
    if email.is_none() && profile.is_none() {
        return empty("unknown");
    }
    json!({"state":"cached", "email":email, "profile_name":profile, "synced_ms":record.synced_ms})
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
            "input":{"origin":"AI_EDITOR","profileArn":"private"},
            "output":{"userInfo":info,"usageBreakdownList":[]},
            "metadata":{"httpStatusCode":200,"requestId":"private"}
        });
        format!("2026-09-18 {time} [info] {event}\r\n")
    }

    #[test]
    fn matches_the_local_sync_and_fills_in_only_the_same_users_email() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, _) = database(&root);
        let synced = usage_snapshot(&db);
        let path = log_path(&root, "window1");
        let earlier = limits(
            "14:31:02.321",
            json!({"userId":"private-A","email":"a@example.org"}),
        );
        let latest = limits("14:31:56.095", json!({"userId":"private-A"}));
        let log = format!("{}\n{earlier}{latest}", "x".repeat(540_000));
        fs::write(&path, &log).unwrap();
        assert_eq!(
            read(&root),
            json!({
                "state":"cached","from_usage_log":true,"email":"a@example.org",
                "profile_name":null,"synced_ms":synced
            })
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), log);
        fs::write(
            &path,
            format!("{earlier}{}", latest.replace("private-A", "private-B")),
        )
        .unwrap();
        assert_eq!(read(&root)["state"], "usage_only");
        assert!(read(&root)["email"].is_null());
        let current = limits(
            "14:31:56.111",
            json!({"userId":"private-B","email":"b@example.org"}),
        );
        fs::write(&path, format!("{earlier}{current}")).unwrap();
        assert_eq!(read(&root)["email"], "b@example.org");
        let (prefix, body) = current.split_once("[info] ").unwrap();
        let request = r#"{"commandName":"GetUsageLimitsCommand","input":{"origin":"AI_EDITOR"}}"#;
        let pretty =
            serde_json::to_string_pretty(&serde_json::from_str::<Value>(body).unwrap()).unwrap();
        fs::write(&path, format!("{prefix}{request}\n{prefix}{pretty}\n")).unwrap();
        assert_eq!(read(&root)["email"], "b@example.org");
        fs::write(log_path(&root, "window2"), latest).unwrap();
        assert_eq!(read(&root)["state"], "usage_only");
    }

    #[test]
    fn never_promotes_unrelated_old_or_redacted_events_to_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (db, _) = database(&root);
        let synced = usage_snapshot(&db);
        let only = json!({"state":"usage_only","from_usage_log":false,"email":null,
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
            entry.replace("AI_EDITOR", "CLI"),
            entry.replace("\"AI_EDITOR\"", "false"),
            entry.replace("200", "403"),
            entry.replace("a@example.org", "***SensitiveInformation***"),
            entry.replace("a@example.org", "a***@example.org"),
            entry.replace("userInfo", "unrelated"),
            entry[23..].to_string(),
            format!(
                "{entry}{}",
                newer.replace("\"httpStatusCode\":200", "\"httpStatusCode\":401")
            ),
            format!(
                "{entry}{}",
                newer.replace("a@example.org", "***SensitiveInformation***")
            ),
            format!("{entry}{}", entry.replace("a@example.org", "b@example.org")),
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
        assert_eq!(read(&root)["email"], "a@example.org");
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
                assert!(record.get("from_usage_log").is_none());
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
