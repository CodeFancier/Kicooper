use reqwest::Url;
use std::net::SocketAddr;

const PROVIDER_ICON_URL: &str = "https://cdn.jsdelivr.net/gh/CodeFancier/Kicooper@d165cb07013dab2e698aa74f7a5af0c0ef9fe63e/frontend/src/assets/kicooper-logo-transparent.png";

pub(crate) fn provider_url(
    app: &str,
    addr: SocketAddr,
    key: &str,
    model: &str,
) -> Result<Url, String> {
    if !addr.ip().is_loopback() || key.trim().is_empty() || model.is_empty() {
        return Err("缺少本机网关配置".into());
    }
    let endpoint = match app {
        "codex" => format!("http://{addr}/v1"),
        "claude" => format!("http://{addr}"),
        _ => return Err("未知的 CC Switch 客户端".into()),
    };
    let mut link = Url::parse("ccswitch://v1/import").unwrap();
    let mut query = link.query_pairs_mut();
    query.extend_pairs([
        ("resource", "provider"),
        ("app", app),
        ("name", "KiCooper"),
        ("homepage", "https://github.com/CodeFancier/Kicooper"),
        ("iconUrl", PROVIDER_ICON_URL),
        ("endpoint", endpoint.as_str()),
        ("apiKey", key),
        ("model", model),
        ("enabled", "false"),
    ]);
    if app == "claude" {
        for slot in ["haikuModel", "sonnetModel", "opusModel"] {
            query.append_pair(slot, model);
        }
    }
    drop(query);
    Ok(link)
}

pub(crate) fn open(link: &Url) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let opened = {
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::{NSString, NSURL};
        let url = NSURL::URLWithString(&NSString::from_str(link.as_str())).ok_or("导入链接无效")?;
        NSWorkspace::sharedWorkspace().openURL(&url)
    };
    #[cfg(windows)]
    let opened = {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let url: Vec<u16> = link.as_str().encode_utf16().chain(Some(0)).collect();
        // ShellExecute resolves the registered protocol without passing the URL through a shell.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            ) as isize
                > 32
        }
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let opened = std::process::Command::new("xdg-open")
        .arg(link.as_str())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if opened {
        Ok(())
    } else {
        Err("无法打开 CC Switch，请确认已安装并注册 ccswitch 导入链接".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn provider_fields_round_trip_for_each_client() {
        let addr = "127.0.0.1:49200".parse().unwrap();
        for app in ["codex", "claude"] {
            let link = provider_url(app, addr, "local+&=%42#", "alias/v2").unwrap();
            let fields: HashMap<_, _> = link.query_pairs().collect();
            assert_eq!(fields["iconUrl"], PROVIDER_ICON_URL);
            assert_eq!(fields["app"], app);
            assert_eq!(fields["apiKey"], "local+&=%42#");
            assert_eq!(fields["model"], "alias/v2");
            assert_eq!(fields["enabled"], "false");
            if app == "codex" {
                assert_eq!(fields["endpoint"], "http://127.0.0.1:49200/v1");
                assert!(!fields.contains_key("opusModel"));
            } else {
                assert_eq!(fields["endpoint"], "http://127.0.0.1:49200");
                for key in ["haikuModel", "sonnetModel", "opusModel"] {
                    assert_eq!(fields[key], "alias/v2");
                }
            }
        }
        assert!(provider_url("other", addr, "key", "alias").is_err());
    }
}
