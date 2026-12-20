use kicooper::cli_identity;
use serde_json::{json, Value};

pub async fn current() -> Result<Value, String> {
    let path = cli_identity::locate().ok_or("未找到 Kiro CLI，请先安装并运行 kiro-cli login")?;
    let identity = cli_identity::read(&path)
        .await?
        .ok_or("尚未登录 Kiro CLI，请先运行 kiro-cli login")?;
    Ok(public_profile(
        &identity.provider,
        identity.email.as_deref(),
    ))
}

// Keep the account panel independent of the proxy's private comparison fields.
fn public_profile(provider: &str, email: Option<&str>) -> Value {
    json!({ "provider": provider, "email": email })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_only_public_identity_fields() {
        assert_eq!(
            public_profile("Google", Some("test@example.org")),
            json!({"email":"test@example.org","provider":"Google"})
        );
        assert_eq!(
            public_profile("IAM Identity Center", None),
            json!({"email":null,"provider":"IAM Identity Center"})
        );
    }
}
