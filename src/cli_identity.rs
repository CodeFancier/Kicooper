//! Discover Kiro CLI and ask it for the current public login identity.
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

const INVALID: &str = "无法解析 Kiro CLI 登录状态，请检查 CLI 版本";
const UNAVAILABLE: &str = "无法运行 Kiro CLI，请检查安装";
pub(crate) const CHANGED: &str = "Kiro CLI 登录已变化，请确认账户后重新启动代理";
const MAX_OUTPUT: u64 = 64 * 1024;

// Keep account/profile identifiers private and out of logs. A CLI that only
// reports the provider cannot distinguish two users of that provider.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    provider: String,
    email: Option<String>,
    account: Option<String>,
    user: Option<String>,
    profile_id: Option<String>,
    profile_name: Option<String>,
    organization: Option<String>,
    region: Option<String>,
}

impl Identity {
    /// The two desktop views share this allowlist. Keep account and profile IDs private.
    pub fn public_profile(&self) -> Value {
        serde_json::json!({ "provider": self.provider, "email": self.email })
    }

    pub fn identifiable(&self) -> bool {
        self.email.is_some()
            || self.user.is_some()
            || self.account.is_some()
            || self.profile_id.is_some()
    }

    /// For a local profile comparison only. A shared profile need not identify a person.
    pub(crate) fn profile_arn(&self) -> Option<&str> {
        self.profile_id
            .as_deref()
            .filter(|arn| valid_profile_arn(arn))
    }

    pub(crate) async fn verify(&self, binary: &Path) -> crate::Checked<()> {
        if !self.identifiable() {
            return Err("CLI 未提供可核对的身份，请检查网络并重新登录");
        }
        if read(binary).await?.as_ref() != Some(self) {
            return Err(CHANGED);
        }
        Ok(())
    }
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity").finish_non_exhaustive()
    }
}

fn executable(file: &Path) -> bool {
    #[cfg(windows)]
    if !file
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let Ok(meta) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o111 == 0 || mode & 0o002 != 0 {
            return false;
        }
    }
    meta.is_file()
}

fn find_binary(dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "kiro-cli.exe"
    } else {
        "kiro-cli"
    };
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| executable(file))
}

/// Only standard installation directories may receive a browser access
/// token. Do not send it to an executable discovered through an arbitrary PATH.
pub fn installed() -> Option<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = env::var_os(var) {
            dirs.push(PathBuf::from(base).join("Kiro-Cli"));
        }
    }
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/bin"));
        }
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    find_binary(dirs)
}

pub fn locate() -> Option<PathBuf> {
    installed().or_else(|| find_binary(env::split_paths(&env::var_os("PATH")?)))
}

// whoami and ACP must resolve the same login. Pass through only OS paths and
// connectivity settings, never KIRO_API_KEY or the proxy's own credentials.
pub(crate) fn command(binary: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.env_clear().kill_on_drop(true);
    for key in [
        "HOME",
        "USERPROFILE",
        "KIRO_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "APPDATA",
        "LOCALAPPDATA",
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "PATH",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd
}

fn text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
}

pub(crate) fn valid_email(s: &str) -> bool {
    s.len() <= 320
        && !s.contains(char::is_whitespace)
        && !s.contains(char::is_control)
        && s.split_once('@')
            .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty() && !host.contains('@'))
}

// Masked values shared across users cannot support even a display-only label.
pub(crate) fn unmasked_id(id: &str) -> bool {
    id.bytes()
        .any(|b| b.is_ascii_alphanumeric() && !b.eq_ignore_ascii_case(&b'x'))
        && !matches!(
            id.to_ascii_lowercase().as_str(),
            "redacted" | "masked" | "hidden" | "unknown" | "null" | "none" | "sensitiveinformation"
        )
}

// The CLI can use opaque profile IDs for verification. Only a complete
// CodeWhisperer profile ARN can be compared to a separate IDE record.
pub(crate) fn valid_profile_arn(arn: &str) -> bool {
    let Some((region, resource)) = arn
        .strip_prefix("arn:aws:codewhisperer:")
        .and_then(|s| s.split_once(':'))
    else {
        return false;
    };
    let Some((account, id)) = resource.split_once(":profile/") else {
        return false;
    };
    let mut parts = region.split('-');
    let area = parts.next().unwrap_or_default();
    let direction = parts.next().unwrap_or_default();
    let zone = parts.next().unwrap_or_default();
    area.len() == 2
        && area.bytes().all(|b| b.is_ascii_lowercase())
        && !direction.is_empty()
        && direction.bytes().all(|b| b.is_ascii_lowercase())
        && !zone.is_empty()
        && !zone.starts_with('0')
        && zone.bytes().all(|b| b.is_ascii_digit())
        && parts.next().is_none()
        && account.len() == 12
        && account.bytes().all(|b| b.is_ascii_digit())
        && (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && unmasked_id(id)
}

// Kiro CLI 3.13 can append a plain-text profile even with --format json.
// Only accept that block, and keep its ARN for subsequent identity checks.
fn split_profile(stdout: &str) -> Result<(&str, Option<&str>), &'static str> {
    let Some((json, suffix)) = stdout.split_once("\nProfile:") else {
        return Ok((stdout, None));
    };
    let mut lines = suffix.trim_end().lines();
    if lines.next() != Some("") {
        return Err(INVALID);
    }
    let name = lines.next().ok_or(INVALID)?;
    let arn = lines.next().ok_or(INVALID)?;
    if name.trim().is_empty()
        || name.contains(char::is_control)
        || !arn.starts_with("arn:")
        || !arn
            .split_once(":profile/")
            .is_some_and(|(_, id)| !id.is_empty())
        || arn.contains(char::is_whitespace)
        || arn.contains(char::is_control)
        || lines.next().is_some()
    {
        return Err(INVALID);
    }
    Ok((json, Some(arn)))
}

pub(crate) fn parse(stdout: &[u8]) -> Result<Option<Identity>, &'static str> {
    let (json, profile_arn) = split_profile(std::str::from_utf8(stdout).map_err(|_| INVALID)?)?;
    let root: Value = serde_json::from_str(json).map_err(|_| INVALID)?;
    let account = match root.get("account") {
        Some(Value::Null) => return Ok(None),
        Some(a) if a.is_object() => a,
        None if root.is_object() => &root,
        _ => return Err(INVALID),
    };
    let field = |key: &str| text(&account[key]).or_else(|| text(&root[key]));
    let normalize = |s: &str| s.to_ascii_lowercase().replace([' ', '-', '_'], "");
    let method = normalize(
        field("accountType")
            .or_else(|| text(&root["account"]["type"]))
            .unwrap_or_default(),
    );
    if matches!(
        method.as_str(),
        "notloggedin" | "loggedout" | "signedout" | "unauthenticated"
    ) || ["loggedIn", "authenticated"]
        .iter()
        .any(|k| account[*k] == false || root[*k] == false)
    {
        return Ok(None);
    }
    let email = field("email").filter(|s| valid_email(s));
    let provider = normalize(field("provider").unwrap_or_default());
    let provider = [provider.as_str(), method.as_str()]
        .into_iter()
        .find_map(|value| match value {
            "google" | "socialgoogle" => Some("Google"),
            "github" | "socialgithub" => Some("GitHub"),
            "builderid" | "awsbuilderid" => Some("AWS Builder ID"),
            "iamidentitycenter" | "identitycenter" | "idc" => Some("IAM Identity Center"),
            "externalidp" => Some("External IdP"),
            "apikey" => Some("API Key"),
            _ => None,
        })
        .or_else(|| email.map(|_| "Kiro"))
        .ok_or(INVALID)?;
    let profile = account.get("profile").unwrap_or(&root["profile"]);
    let profile_id = field("profileArn")
        .or_else(|| text(&profile["arn"]))
        .or_else(|| text(&profile["profileArn"]))
        .or_else(|| field("profileId"))
        .or_else(|| text(&profile["id"]))
        .or_else(|| text(profile).filter(|p| p.starts_with("arn:")));
    if let (Some(id), Some(arn)) = (profile_id, profile_arn)
        && id != arn
    {
        return Err(INVALID);
    }
    let profile_id = profile_id.or(profile_arn);
    let profile_name = field("profileName")
        .or_else(|| text(profile))
        .or_else(|| text(&profile["name"]));
    // A start URL identifies the organization. Ignore query strings, fragments
    // and user information, which are not part of its identity.
    let organization = field("startUrl")
        .and_then(|s| reqwest::Url::parse(s).ok())
        .and_then(|url| {
            Some(format!(
                "{}{}",
                url.host_str()?,
                url.path().trim_end_matches('/')
            ))
        });
    Ok(Some(Identity {
        provider: provider.to_owned(),
        email: email.map(str::to_owned),
        account: field("accountId")
            .or_else(|| text(&root["account"]["id"]))
            .map(str::to_owned),
        user: field("userId")
            .or_else(|| field("username"))
            .map(str::to_owned),
        profile_id: profile_id.map(str::to_owned),
        profile_name: profile_name
            .filter(|_| profile_id.is_none())
            .map(str::to_owned),
        organization,
        region: field("region").map(str::to_owned),
    }))
}

pub async fn read(binary: &Path) -> Result<Option<Identity>, &'static str> {
    if !binary.is_absolute() || !executable(binary) {
        return Err(UNAVAILABLE);
    }
    // Match ACP's clean workspace so project settings cannot change the login.
    let cwd = tempfile::tempdir().map_err(|_| UNAVAILABLE)?;
    let mut child = command(binary)
        .current_dir(cwd.path())
        .args(["whoami", "--format", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut out = Vec::new();
        child
            .stdout
            .take()
            .ok_or(UNAVAILABLE)?
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut out)
            .await
            .map_err(|_| UNAVAILABLE)?;
        if out.len() as u64 > MAX_OUTPUT {
            return Err(INVALID);
        }
        if !child.wait().await.map_err(|_| UNAVAILABLE)?.success() {
            return Err("未能确认 Kiro CLI 登录，请运行 kiro-cli whoami 检查");
        }
        parse(&out)
    })
    .await
    .map_err(|_| "读取 Kiro CLI 登录状态超时，请重试")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(json: &str) -> Identity {
        parse(json.as_bytes()).unwrap().unwrap()
    }

    #[test]
    fn exposes_only_public_identity_fields() {
        let account = identity(
            r#"{"provider":"Google","email":"test@example.org","accountId":"A","profileArn":"arn:example:1","userId":"U"}"#,
        );
        assert_eq!(
            account.public_profile(),
            serde_json::json!({"email":"test@example.org","provider":"Google"})
        );
        let idc = identity(r#"{"accountType":"IamIdentityCenter","userId":"U"}"#);
        assert_eq!(
            idc.public_profile(),
            serde_json::json!({"email":null,"provider":"IAM Identity Center"})
        );
    }

    #[test]
    fn signed_out_is_distinct_from_unreadable_or_incomplete_identity() {
        for doc in [
            r#"{"account":null}"#,
            r#"{"accountType":"NotLoggedIn"}"#,
            r#"{"loggedIn":false,"email":"previous@example.org"}"#,
        ] {
            assert!(parse(doc.as_bytes()).unwrap().is_none());
        }
        for doc in [r#"{"account":{}}"#, r#"{"provider":"private"}"#, "private"] {
            assert!(matches!(parse(doc.as_bytes()), Err(INVALID)));
        }
        let partial =
            identity(r#"{"accountType":"SocialGoogle","provider":"Google","email":null}"#);
        assert_eq!(partial.provider, "Google");
        assert!(!partial.identifiable());
        let idc = identity(
            r#"{"accountType":"IamIdentityCenter","startUrl":"https://example.org/start","profileName":"default"}"#,
        );
        assert_eq!(idc.provider, "IAM Identity Center");
        assert!(!idc.identifiable());
    }

    #[test]
    fn compares_stable_public_fields_across_flat_and_nested_formats() {
        let flat = identity(
            r#"{"accountType":"SocialGithub","email":"test@example.org","accountId":"A","profileArn":"arn:example:1","extra":"ignored"}"#,
        );
        let nested = r#"{"account":{"provider":"GitHub","id":"A","email":" test@example.org "},"profile":{"arn":"arn:example:1","name":"test"},"expires":123}"#;
        assert!(flat == identity(nested));
        assert_eq!(flat.provider, "GitHub");
        assert_eq!(flat.email.as_deref(), Some("test@example.org"));
        assert!(!format!("{flat:?}").contains("example.org"));
        assert!(flat.identifiable());
        for (from, to) in [
            ("\"A\"", "\"B\""),
            ("example:1", "example:2"),
            ("test@", "other@"),
        ] {
            assert!(flat != identity(&nested.replace(from, to)));
        }
        let builder = identity(r#"{"accountType":"BuilderId","userId":"user"}"#);
        assert_eq!(builder.provider, "AWS Builder ID");
        assert!(builder.identifiable());
    }

    #[test]
    fn recognizes_identity_center_profile_after_whoami_json() {
        let account = r#"{"accountType":"IamIdentityCenter","startUrl":"https://example.org/start","region":"us-east-1","email":"test@example.org"}"#;
        let arn = "arn:aws:codewhisperer:us-east-1:123456789012:profile/EXAMPLE";
        let output = format!("{account}\n\nProfile:\nTeam profile\n{arn}\n\n");
        let login = identity(&output);
        assert!(login.identifiable());
        assert_eq!(
            login.public_profile(),
            serde_json::json!({"provider":"IAM Identity Center","email":"test@example.org"})
        );
        assert_eq!(login.profile_arn(), Some(arn));
        assert_eq!(login, identity(&output.replace('\n', "\r\n")));
        assert_ne!(login, identity(&output.replace("EXAMPLE", "OTHER")));
    }

    #[test]
    fn only_full_profile_arns_are_available_for_display_comparison() {
        let arn = "arn:aws:codewhisperer:us-east-1:000000000000:profile/example";
        let account =
            r#"{"accountType":"SocialGoogle","provider":"Google","email":"test@example.org"}"#;
        let login = identity(&format!("{account}\n\nProfile:\nGoogle\n{arn}\n"));
        assert_eq!(login.profile_arn(), Some(arn));
        assert_eq!(login.public_profile(), identity(account).public_profile());
        assert!(!format!("{login:?}").contains(arn));
        let nested = identity(&format!(
            r#"{{"provider":"Google","profile":{{"arn":"{arn}"}}}}"#
        ));
        assert_eq!(nested.profile_arn(), Some(arn));
        for doc in [
            r#"{"provider":"Google","profileName":"Google"}"#,
            r#"{"provider":"Google","profileId":"example"}"#,
            r#"{"provider":"Google","profile":{"id":"example","name":"Google"}}"#,
        ] {
            assert_eq!(identity(doc).profile_arn(), None);
        }
        for bad in [
            arn.replace("codewhisperer", "iam"),
            arn.replace("us-east-1", "us-east"),
            arn.replace("us-east-1", ""),
            arn.replace("000000000000", "12345"),
            arn.replace("000000000000", "************"),
            arn.replace(":profile/", ":user/"),
            arn.replace("example", ""),
            arn.replace("example", "REDACTED"),
            arn.replace("example", "xxxx"),
            arn.replace("example", "ex***"),
            format!("{arn}/other"),
            format!("{arn}, {arn}"),
            format!("{arn}?key=value"),
        ] {
            let doc = serde_json::json!({"provider":"Google","profileArn":bad});
            let login = identity(&doc.to_string());
            assert!(login.identifiable());
            assert_eq!(login.profile_arn(), None);
        }
    }

    #[test]
    fn rejects_ambiguous_or_malformed_whoami_output() {
        let account = r#"{"provider":"Google","email":"test@example.org"}"#;
        let profile = "\n\nProfile:\nTeam\narn:aws:codewhisperer:us-east-1:123456789012:profile/A";
        for output in [
            format!("{account}\nwarning"),
            format!("{account}\n{account}"),
            format!("{account}\nProfile:\nTeam"),
            format!("{account}\nProfile:\nTeam\ninvalid"),
            format!("{account}{profile}\nextra"),
            format!(r#"{{"provider":"Google","profileArn":"arn:other"}}{profile}"#),
        ] {
            assert_eq!(parse(output.as_bytes()), Err(INVALID));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn only_runs_fixed_whoami_with_bounded_output_and_no_proxy_secrets() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("kiro-cli");
        let dirs = || [PathBuf::from("."), dir.path().to_owned()];
        fs::write(
            &binary,
            r#"#!/bin/sh
test "$#" = 3 && test "$*" = "whoami --format json" || exit 1
test -z "$KIRO_API_KEY$KICOOPER_API_KEY" || exit 2
printf '%s' '{"account":{"provider":"Google","email":"test@example.org"}}'
"#,
        )
        .unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(find_binary(dirs()).is_none());
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(find_binary(dirs()).as_deref(), Some(binary.as_path()));
        assert!(read(&binary).await.unwrap().unwrap().identifiable());
        fs::write(&binary, "#!/bin/sh\necho private >&2\nexit 1\n").unwrap();
        assert!(
            read(&binary)
                .await
                .is_err_and(|err| !err.contains("private"))
        );
        fs::write(&binary, "#!/bin/sh\nprintf '%65537s' ' '\n").unwrap();
        assert!(matches!(read(&binary).await, Err(INVALID)));
    }
}
