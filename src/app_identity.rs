//! Display-only Kiro IDE metadata. The IDE can retain this snapshot after
//! sign-out, so it must never authorize a proxy or stand in for CLI identity.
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
