use serde_json::{json, Value};
use std::env;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

fn cli_path() -> Option<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = env::var_os(var) {
            dirs.push(PathBuf::from(dir).join("Kiro-Cli"));
        }
    }
    #[cfg(unix)]
    {
        if let Some(home) = env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/bin"));
        }
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    let name = if cfg!(windows) {
        "kiro-cli.exe"
    } else {
        "kiro-cli"
    };
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

fn session(stdout: &[u8]) -> Result<Value, String> {
    let info: Value = serde_json::from_slice(stdout)
        .map_err(|_| "无法解析 Kiro CLI 登录状态，请检查 CLI 版本")?;
    let field = |key: &str| info[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let account_type = field("accountType").unwrap_or("");
    let provider = field("provider").unwrap_or("");
    let email = field("email").filter(|value| value.contains('@'));
    let method = format!("{account_type} {provider}").to_ascii_lowercase();
    let provider_name = if method.contains("google") {
        "Google"
    } else if method.contains("github") {
        "GitHub"
    } else if method.contains("builder") {
        "AWS Builder ID"
    } else if method.contains("identity center")
        || method.contains("identitycenter")
        || method.contains("idc")
    {
        "IAM Identity Center"
    } else if method.contains("apikey") || method.contains("api key") {
        "API Key"
    } else if email.is_some() {
        "Kiro"
    } else {
        return Err("无法确认当前账号，请在终端运行 kiro-cli whoami".into());
    };
    Ok(json!({ "provider": provider_name, "email": email }))
}

pub async fn current() -> Result<Value, String> {
    let path = cli_path().ok_or("未找到 Kiro CLI，请先安装并运行 kiro-cli login")?;
    let mut command = Command::new(path);
    // Only execute the CLI binary with fixed arguments, including on Windows.
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    command
        .args(["whoami", "--format", "json"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .map_err(|_| "读取 Kiro CLI 登录状态超时，请重试")?
        .map_err(|_| "无法运行 Kiro CLI，请检查安装")?;
    if !output.status.success() {
        return Err(
            "未能确认 Kiro CLI 登录，请运行 kiro-cli whoami 检查，或用 kiro-cli login 登录".into(),
        );
    }
    session(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_only_public_identity_fields() {
        let response = br#"{"accountType":"SocialGoogle","provider":"Google","email":"test@example.org","unexpected":"ignored"}"#;
        assert_eq!(
            session(response).unwrap(),
            json!({"email":"test@example.org","provider":"Google"})
        );
        assert_eq!(
            session(br#"{"accountType":"IamIdentityCenter"}"#).unwrap(),
            json!({"email":null,"provider":"IAM Identity Center"})
        );
        assert!(session(br#"{"accountType":"NotLoggedIn"}"#).is_err());
    }
}
