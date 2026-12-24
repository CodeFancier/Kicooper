//! Native owner of a single device authorization. Do not hold the proxy
//! controller while waiting for AWS, the browser or the user's consent.
use super::DesktopProxy;
use kicooper::browser::Login;
use serde_json::{json, Value};
use tauri::State;
use uuid::Uuid;

const STALE: &str = "本次登录已结束，请重新登录";
const BUSY: &str = "请先停止代理并移除已保存的 Kicooper 账户";

pub(super) struct Attempt {
    id: String,
    // A poll takes the login out while awaiting network I/O. Cancellation
    // invalidates the ID even when the request is already in flight.
    login: Option<Login>,
}

async fn open_browser(url: String) -> bool {
    matches!(
        tokio::task::spawn_blocking(move || open::that_detached(url)).await,
        Ok(Ok(()))
    )
}

#[tauri::command]
pub(crate) async fn browser_login(
    state: State<'_, DesktopProxy>,
    action: String,
    id: Option<String>,
    start_url: Option<String>,
    region: Option<String>,
    index: Option<usize>,
) -> Result<Value, &'static str> {
    let mut controller = state.0.lock().await;
    if action == "begin" {
        controller.restore_browser().await;
        if let Some(error) = controller.browser_error {
            return Err(error);
        }
        if controller.active.is_some() || controller.browser.is_some() {
            return Err(BUSY);
        }
        let id = id.filter(|s| Uuid::try_parse(s).is_ok()).ok_or(STALE)?;
        controller.attempt = Some(Attempt {
            id: id.clone(),
            login: None,
        });
        drop(controller);
        let login = Login::begin(
            start_url.as_deref().unwrap_or_default(),
            region.as_deref().unwrap_or_default(),
        )
        .await?;
        let (code, url, expires_in) = login.challenge()?;
        let (code, url) = (code.to_owned(), url.to_owned());
        let mut controller = state.0.lock().await;
        let attempt = controller
            .attempt
            .as_mut()
            .filter(|a| a.id == id)
            .ok_or(STALE)?;
        attempt.login = Some(login);
        drop(controller);
        let opened = open_browser(url).await;
        return Ok(json!({"id":id,"code":code,"expires_in":expires_in,"opened":opened}));
    }

    let id = id.ok_or(STALE)?;
    let attempt = controller
        .attempt
        .as_mut()
        .filter(|a| a.id == id)
        .ok_or(STALE)?;
    if action == "cancel" {
        controller.attempt = None;
        return Ok(Value::Null);
    }
    let mut login = attempt.login.take().ok_or(STALE)?;
    if action == "open" {
        let url = login.challenge()?.1.to_owned();
        attempt.login = Some(login);
        drop(controller);
        if !open_browser(url).await {
            return Err("无法打开系统浏览器，请检查默认浏览器设置");
        }
        return Ok(Value::Null);
    }
    drop(controller);
    let profiles = match action.as_str() {
        "poll" => login.poll().await?,
        "select" => None,
        _ => return Err("未知登录操作"),
    };
    // Only the still-current request can commit a login. A proxy start
    // invalidates any in-flight attempt, as does starting another login.
    let mut controller = state.0.lock().await;
    let attempt = controller
        .attempt
        .as_mut()
        .filter(|a| a.id == id)
        .ok_or(STALE)?;
    let selected = if action == "select" {
        index.ok_or("请先选择 Kiro 配置")?
    } else {
        match profiles {
            Some(profiles) if profiles.len() == 1 => 0,
            other => {
                attempt.login = Some(login);
                return Ok(match other {
                    Some(profiles) => json!({"state":"profiles","profiles":profiles}),
                    None => json!({"state":"pending"}),
                });
            }
        }
    };
    controller.attempt = None;
    controller.browser = Some(login.finish(selected).await?);
    controller.revision = Uuid::new_v4().to_string();
    Ok(json!({"state":"done"}))
}
