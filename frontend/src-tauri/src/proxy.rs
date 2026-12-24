//! Only one explicitly chosen account source can own the loopback proxy.
pub(crate) mod login;
use kicooper::{
    account_usage, app_identity,
    browser::Account,
    cli_identity::{self, Identity},
    cli_proxy::Proxy,
    runtime_log::RuntimeLog,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tauri::{Manager, State};
use tokio::sync::Mutex;
use uuid::Uuid;

fn local_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
}

pub(crate) struct DesktopProxy(Mutex<Controller>);

impl DesktopProxy {
    pub(crate) fn new(log: RuntimeLog) -> Self {
        Self(Mutex::new(Controller {
            log,
            ..Controller::default()
        }))
    }
}

#[derive(Default)]
struct Controller {
    binary: Option<PathBuf>,
    identity: Option<Identity>,
    active: Option<Proxy>,
    browser: Option<Account>,
    browser_error: Option<&'static str>,
    restored: bool,
    attempt: Option<login::Attempt>,
    revision: String,
    notice: Option<&'static str>,
    log: RuntimeLog,
    changed: bool,
    last_read: Option<Instant>,
    last_check_ms: Option<u128>,
}

impl Controller {
    fn uses_app(&self) -> bool {
        self.active.as_ref().is_some_and(Proxy::uses_app)
    }

    fn uses_browser(&self) -> bool {
        self.active.as_ref().is_some_and(Proxy::uses_browser)
    }

    async fn restore_browser(&mut self) {
        if self.restored {
            return;
        }
        match Account::restore().await {
            Ok(account) => {
                self.browser = account;
                self.browser_error = None;
            }
            Err(error) => self.browser_error = Some(error),
        }
        self.restored = true;
    }

    async fn shutdown(&mut self) {
        if let Some(proxy) = self.active.take() {
            if proxy.uses_app() || proxy.uses_browser() {
                self.last_read = None;
            }
            if !proxy.running() {
                self.log.warn(if proxy.uses_app() {
                    "Kiro APP 连接已断开，请重新配对"
                } else if proxy.uses_browser() {
                    "代理已中断，请检查 Kicooper 授权"
                } else {
                    "代理已中断，请重新确认 CLI 登录状态"
                });
            }
            proxy.stop().await;
        }
        self.last_check_ms = None;
        self.revision = Uuid::new_v4().to_string();
    }

    async fn scan(&mut self) {
        // IDE prompts frequently cause window focus events. An unrelated CLI
        // switch, slow login check or missing binary must not interrupt them.
        if self.uses_app() || self.uses_browser() {
            return;
        }
        let binary = cli_identity::locate();
        let (identity, notice) = match binary.as_deref() {
            None => (None, Some("未找到 Kiro CLI，请先安装官方 CLI")),
            Some(path) => match cli_identity::read(path).await {
                Ok(Some(account)) if account.identifiable() => (Some(account), None),
                Ok(Some(account)) => (
                    Some(account),
                    Some("CLI 暂未返回账户标识，请检查网络后重试"),
                ),
                Ok(None) => (None, Some("请在终端完成 kiro-cli login")),
                Err(e) => (None, Some(e)),
            },
        };
        let different = self.binary != binary || self.identity != identity;
        if self.last_read.is_none() || different || self.notice != notice {
            match notice {
                Some(message) => self.log.warn(message),
                None if self.identity.is_some() => self.log.warn("CLI 或登录账户已变化"),
                None => self.log.info("Kiro CLI 登录检测通过"),
            }
        }
        if different || self.active.as_ref().is_some_and(|p| !p.running()) {
            if self.active.is_some() || self.identity.is_some() {
                self.changed = true;
            }
            self.shutdown().await;
        }
        self.binary = binary;
        self.identity = identity;
        self.notice = notice;
        self.last_read = Some(Instant::now());
    }

    async fn check(&mut self) -> Result<(), &'static str> {
        self.check_models()
            .await
            .inspect_err(|e| self.log.error(e))?;
        self.log.info("本机代理鉴权通过，模型列表可用");
        Ok(())
    }

    async fn check_models(&mut self) -> Result<(), &'static str> {
        let proxy = self.active.as_ref().ok_or("请先启动代理")?;
        let start = Instant::now();
        let models: Value = local_client()
            .map_err(|_| "无法创建本机连接")?
            .get(format!("http://{}/v1/models", proxy.addr))
            .bearer_auth(proxy.local_key())
            .send()
            .await
            .map_err(|_| "连接本机代理失败")?
            .error_for_status()
            .map_err(|_| "本机代理鉴权失败")?
            .json()
            .await
            .map_err(|_| "模型清单格式异常")?;
        if models["data"][0]["id"] != "kiro-default" {
            return Err("未找到默认模型");
        }
        self.last_check_ms = Some(start.elapsed().as_millis());
        Ok(())
    }

    fn view(&self) -> Value {
        let identity = self.identity.as_ref();
        let account = identity.map(Identity::public_profile);
        let app = self.uses_app();
        let browser = self.uses_browser();
        let cli_state = if self.binary.is_none() {
            "missing"
        } else if identity.is_none() {
            "signed_out"
        } else if !identity.is_some_and(Identity::identifiable) {
            "unknown"
        } else if self.changed {
            "changed"
        } else if self.active.is_some() && !app && !browser {
            "running"
        } else {
            "ready"
        };
        json!({"state":if self.active.is_some() { "running" } else { cli_state }, "cli_state":cli_state,
            "source":if app { "app" } else if browser { "browser" } else { "cli" },
            "browser":self.browser.as_ref().map(Account::public_profile), "browser_error":self.browser_error,
            "identity":account,"revision":self.revision,"notice":self.notice,
            "service": self.active.as_ref().map(Proxy::snapshot), "checked_ms":self.last_check_ms})
    }

    async fn activate(&mut self, proxy: Proxy) -> Result<(), String> {
        self.attempt = None;
        if !proxy.uses_app() && !proxy.uses_browser() {
            self.changed = false;
        }
        self.active = Some(proxy);
        self.revision = Uuid::new_v4().to_string();
        if let Err(error) = self.check().await {
            self.shutdown().await;
            return Err(error.into());
        }
        Ok(())
    }

    async fn start_app(
        &mut self,
        config: PathBuf,
        revision: Option<&str>,
        port: u16,
        pairing: &str,
    ) -> Result<Value, String> {
        if self.active.is_some() || revision != Some(self.revision.as_str()) {
            return Err("代理状态已变化，请刷新后重试".into());
        }
        if port < 1024 {
            return Err("请使用 1024 至 65535 之间的端口".into());
        }
        let proxy = Proxy::start_app(config, pairing, port, self.log.clone()).await?;
        self.activate(proxy).await?;
        self.log.info("已连接 Kiro APP，请在 IDE 中逐次确认请求");
        Ok(self.view())
    }

    async fn execute(
        &mut self,
        action: &str,
        revision: Option<&str>,
        port: Option<u16>,
    ) -> Result<Value, String> {
        if !matches!(action, "status" | "scan") && revision != Some(self.revision.as_str()) {
            return Err("代理状态已变化，请刷新后重试".into());
        }
        if action == "scan" && self.browser_error.is_some() {
            self.restored = false;
        }
        self.restore_browser().await;
        match action {
            "start_browser" => {
                if self.active.is_some() {
                    return Err("请先停止当前代理".into());
                }
                let port = port.unwrap_or(8337);
                if port < 1024 {
                    return Err("请使用 1024 至 65535 之间的端口".into());
                }
                let account = self.browser.clone().ok_or("请先在 Kicooper 中登录")?;
                let binary = cli_identity::installed()
                    .ok_or("请在默认目录安装官方 Kiro CLI 3.9 或以上版本")?;
                let proxy =
                    Proxy::start_browser(binary.clone(), account, port, self.log.clone()).await?;
                self.binary = Some(binary);
                self.activate(proxy).await?;
                self.log.info("已使用 Kicooper 登录账户启动代理");
            }
            "forget_browser" => {
                if self.active.is_some() {
                    return Err("请先停止当前代理".into());
                }
                if self.browser.is_none() && self.browser_error.is_none() {
                    return Err("没有已保存的 Kicooper 账户".into());
                }
                Account::forget(self.browser.as_ref()).await?;
                self.browser = None;
                self.browser_error = None;
                self.attempt = None;
                self.revision = Uuid::new_v4().to_string();
            }
            "status" => {
                let interval = if self.active.is_some() { 30 } else { 60 };
                if self
                    .last_read
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(interval))
                {
                    self.scan().await;
                }
            }
            "scan" => self.scan().await,
            "stop" => self.shutdown().await,
            "start" => {
                self.scan().await;
                if self.active.is_some() || revision != Some(self.revision.as_str()) {
                    return Ok(self.view());
                }
                let Some(binary) = self.binary.clone() else {
                    return Ok(self.view());
                };
                let Some(account) = self.identity.clone().filter(Identity::identifiable) else {
                    return Ok(self.view());
                };
                let port = port.unwrap_or(8337);
                if port < 1024 {
                    return Err("请使用 1024 至 65535 之间的端口".into());
                }
                self.log.info("正在启动本机代理");
                let proxy = Proxy::start_with_log(binary, account, port, self.log.clone())
                    .await
                    .inspect_err(|e| self.log.error(e))?;
                self.activate(proxy).await?;
            }
            "check" => self.check().await?,
            _ => return Err("未知代理操作".into()),
        }
        if self.active.as_ref().is_some_and(|p| !p.running()) {
            if !self.uses_app() && !self.uses_browser() {
                self.changed = true;
            }
            self.shutdown().await;
        }
        Ok(self.view())
    }
}

#[tauri::command]
pub(crate) async fn proxy_action(
    app: tauri::AppHandle,
    state: State<'_, DesktopProxy>,
    action: String,
    revision: Option<String>,
    port: Option<u16>,
    pairing: Option<String>,
) -> Result<Value, String> {
    if action == "start_app" {
        let config = app
            .path()
            .config_dir()
            .map_err(|_| "无法读取 Kiro APP 账户记录")?;
        return state
            .0
            .lock()
            .await
            .start_app(
                config,
                revision.as_deref(),
                port.unwrap_or(8337),
                pairing.as_deref().ok_or("请填写配对码")?,
            )
            .await;
    }
    state
        .0
        .lock()
        .await
        .execute(&action, revision.as_deref(), port)
        .await
}

// The WebView cannot choose a destination, overwrite a file or install an extension.
#[tauri::command]
pub(crate) fn save_kiro_extension(app: tauri::AppHandle) -> Result<String, &'static str> {
    use std::{fs::File, io::Write};
    const ERROR: &str = "无法保存扩展，请检查下载文件夹的写入权限";
    const PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kicooper-kiro.vsix"));
    let downloads = app.path().download_dir().map_err(|_| ERROR)?;
    let name = format!(
        "Kicooper-Bridge-{}.vsix",
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let mut file = File::create_new(downloads.join(&name)).map_err(|_| ERROR)?;
    file.write_all(PACKAGE).map_err(|_| ERROR)?;
    Ok(name)
}

// Reading diagnostics must not wait for a login scan or startup to finish.
#[tauri::command]
pub(crate) fn proxy_logs(log: State<'_, RuntimeLog>) -> std::collections::VecDeque<Value> {
    log.snapshot()
}

// Independent of the CLI controller, including when CLI is missing or starting.
#[tauri::command]
pub(crate) async fn proxy_app_identity(
    app: tauri::AppHandle,
    state: State<'_, DesktopProxy>,
) -> Result<Value, &'static str> {
    const UNAVAILABLE: &str = "无法读取 Kiro APP 账户记录";
    let config = app.path().config_dir().map_err(|_| UNAVAILABLE)?;
    // Don't delay the independent IDE read if a CLI scan is in flight.
    let cli =
        state.0.try_lock().ok().and_then(|controller| {
            Some((controller.identity.clone()?, controller.revision.clone()))
        });
    tauri::async_runtime::spawn_blocking(move || {
        let snapshot = cli.as_ref().map(|(id, revision)| (id, revision.as_str()));
        app_identity::read_with_cli(&config, snapshot)
    })
    .await
    .map_err(|_| UNAVAILABLE)
}

// Query on demand, outside the controller lock and the local HTTP API.
#[tauri::command]
pub(crate) async fn proxy_account_usage(
    state: State<'_, DesktopProxy>,
    revision: String,
) -> Result<Value, &'static str> {
    let (binary, browser, identity) = {
        let controller = state.0.lock().await;
        if controller.uses_app() || controller.revision != revision {
            return Err("账户或代理状态已变化，请刷新后重试");
        }
        let browser = if controller.uses_browser() {
            Some(controller.browser.clone().ok_or("请先在 Kicooper 中登录")?)
        } else {
            if controller.changed {
                return Err("请重新确认 Kiro CLI 账户");
            }
            None
        };
        (
            controller.binary.clone().ok_or("未找到 Kiro CLI")?,
            browser,
            controller.identity.clone(),
        )
    };
    let usage = match browser {
        Some(account) => account_usage::read_browser(&binary, &account).await?,
        None => account_usage::read(&binary, &identity.ok_or("请先登录 Kiro CLI")?).await?,
    };
    if state.0.lock().await.revision != revision {
        return Err("账户或代理状态已变化，请刷新后重试");
    }
    Ok(usage)
}

#[tauri::command]
pub(crate) async fn proxy_secret(
    state: State<'_, DesktopProxy>,
    revision: String,
) -> Result<String, String> {
    let controller = state.0.lock().await;
    controller
        .active
        .as_ref()
        .filter(|proxy| proxy.running() && revision == controller.revision)
        .map(|proxy| proxy.local_key().to_owned())
        .ok_or_else(|| "当前接入密钥已失效".into())
}

#[tauri::command]
pub(crate) async fn import_cc_switch(
    state: State<'_, DesktopProxy>,
    revision: String,
    application: String,
    model: String,
) -> Result<(), String> {
    let url = {
        let controller = state.0.lock().await;
        controller
            .active
            .as_ref()
            .filter(|_| controller.revision == revision)
            .ok_or("代理已变化，请重新确认账户")?
            .cc_switch_url(&application, &model)?
    };
    // Launcher errors may contain the URL and key. Keep them out of the UI.
    match tokio::task::spawn_blocking(move || open::that_detached(url.as_str())).await {
        Ok(Ok(())) => Ok(()),
        _ => Err("无法打开 CC Switch，请确认已安装并注册 ccswitch 协议".into()),
    }
}

/// Only invoked by an explicit Send gesture. Do not hold the controller lock
/// while waiting: the user must be able to stop the agent in flight.
#[tauri::command]
pub(crate) async fn proxy_text(
    state: State<'_, DesktopProxy>,
    revision: String,
    model: String,
    text: String,
) -> Result<String, String> {
    if text.trim().is_empty() || text.len() > 65536 {
        return Err("请输入 1 至 65536 字节的文本".into());
    }
    let request = {
        let controller = state.0.lock().await;
        let proxy = controller
            .active
            .as_ref()
            .filter(|p| p.running() && controller.revision == revision)
            .ok_or("代理已变化，请重新确认账户")?;
        local_client()
            .map_err(|_| "无法连接本机代理")?
            .post(format!("http://{}/v1/responses", proxy.addr))
            .timeout(Duration::from_secs(350))
            .bearer_auth(proxy.local_key())
            .json(&json!({"model":model,"input":text,"stream":false,"store":false}))
    };
    let response = request
        .send()
        .await
        .map_err(|_| "本机请求已中断，未自动重试")?;
    let result: Value = response.json().await.map_err(|_| "代理响应格式异常")?;
    if state.0.lock().await.revision != revision {
        return Err("会话已切换，已丢弃之前的回复".into());
    }
    if let Some(answer) = result["output"][0]["content"][0]["text"].as_str() {
        return Ok(answer.to_owned());
    }
    Err(match result["error"]["message"].as_str() {
        Some("Kiro CLI tool use and client operations are disabled") => {
            "该请求需要工具，文本代理已拦截"
        }
        Some("Kiro APP request declined") => "已在 Kiro 中拒绝本次请求",
        Some("Kiro APP timeout") => "Kiro APP 等待超时，请检查 IDE 会话",
        Some("Kiro APP tool output is not supported") => "APP 会话使用了工具，已丢弃回复",
        Some("Kiro APP bridge disconnected" | "Kiro APP could not confirm a text reply") => {
            "无法核对 Kiro APP 回复，请检查 IDE 会话并重新配对"
        }
        Some("unknown model, choose an ID from GET /v1/models") => {
            "所选模型不可用，请重新连接或使用默认模型"
        }
        Some("Kiro CLI timeout") => "Kiro CLI 响应超时，未自动重试",
        _ => "未获得文本回复，请检查账户、模型和最近活动",
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_window_cannot_stop_or_restart_a_new_instance() {
        let mut c = Controller {
            revision: "second".into(),
            ..Controller::default()
        };
        for action in ["stop", "start", "check"] {
            assert!(c.execute(action, Some("first"), None).await.is_err());
        }
        assert_eq!(c.revision, "second");
        let v = c.execute("stop", Some("second"), None).await.unwrap();
        assert_ne!(v["revision"], "second");
        assert!(v["service"].is_null() && v.get("key").is_none());
    }
}
