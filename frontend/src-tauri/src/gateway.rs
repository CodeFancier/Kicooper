use kicooper::{GatewayConfig, RunningGateway};
use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tauri::{Manager, State};
use tokio::sync::{oneshot, Mutex, MutexGuard};
use uuid::Uuid;

struct Instance {
    gateway: RunningGateway,
    shutdown: Option<oneshot::Sender<()>>,
    admin_token: String,
    api_key: String,
}

#[derive(Default)]
pub(crate) struct DesktopGateway(Mutex<Option<Instance>>);

impl DesktopGateway {
    async fn current(&self) -> MutexGuard<'_, Option<Instance>> {
        let mut guard = self.0.lock().await;
        if guard
            .as_ref()
            .is_some_and(|item| item.gateway.task.is_finished())
        {
            *guard = None;
        }
        guard
    }

    async fn stop(&self, instance_id: &str) -> Result<(), String> {
        let mut guard = self.current().await;
        let item = guard
            .as_mut()
            .filter(|item| item.gateway.instance_id == instance_id)
            .ok_or("内置网关已停止或实例已更换，请刷新")?;
        // A per-instance signal cannot follow a reused port to another process.
        if let Some(shutdown) = item.shutdown.take() {
            let _ = shutdown.send(());
        }
        Ok(())
    }
}

fn offline(resource: &str, config: &GatewayConfig) -> Result<Value, String> {
    if resource != "status" {
        return Err("请先在「网关」面板启动本机网关".into());
    }
    Ok(json!({
        "state": "stopped",
        "model": config.model,
        "port": std::env::var("KICOOPER_PORT").unwrap_or_else(|_| "8317".into()),
        "needs": {
            "model": config.model.trim().is_empty(),
            "upstreamUrl": config.upstream_url.trim().is_empty(),
            "upstreamToken": config.upstream_token.trim().is_empty(),
            "apiKey": config.api_key.trim().is_empty()
        }
    }))
}

#[tauri::command]
pub(crate) async fn start_gateway(
    state: State<'_, DesktopGateway>,
    app: tauri::AppHandle,
    model: String,
    upstream_url: String,
    upstream_token: String,
    api_key: String,
) -> Result<(), String> {
    let mut guard = state.current().await;
    if let Some(item) = guard.as_ref() {
        if item.shutdown.is_none() {
            return Err("网关正在排空，请稍后再启动".into());
        }
        return Ok(());
    }
    let mut config = GatewayConfig::from_env();
    for (setting, input) in [
        (&mut config.model, model),
        (&mut config.upstream_url, upstream_url),
        (&mut config.upstream_token, upstream_token),
        (&mut config.api_key, api_key),
    ] {
        if setting.trim().is_empty() {
            *setting = input.trim().to_owned();
        }
    }
    if config.admin_token.trim().is_empty() {
        config.admin_token = Uuid::new_v4().simple().to_string();
    }
    if config.models_file.is_none() {
        config.models_file = Some(
            app.path()
                .app_config_dir()
                .map_err(|_| "无法定位模型配置目录")?
                .join("models.json"),
        );
    }
    let api_key = config.api_key.clone();
    let admin_token = config.admin_token.clone();
    let (shutdown, stopped) = oneshot::channel();
    let gateway = kicooper::start(config, async move {
        let _ = stopped.await;
    })
    .await
    .map_err(|e| e.to_string())?;
    *guard = Some(Instance {
        gateway,
        shutdown: Some(shutdown),
        api_key,
        admin_token,
    });
    Ok(())
}

#[tauri::command]
pub(crate) async fn stop_gateway(
    state: State<'_, DesktopGateway>,
    instance_id: String,
) -> Result<(), String> {
    state.stop(&instance_id).await
}

#[tauri::command]
pub(crate) async fn read_gateway(
    state: State<'_, DesktopGateway>,
    resource: String,
) -> Result<Value, String> {
    gateway_request(&state, &resource, None).await
}

#[tauri::command]
pub(crate) async fn save_model_mapping(
    state: State<'_, DesktopGateway>,
    alias: String,
    target: String,
) -> Result<Value, String> {
    gateway_request(
        &state,
        "models",
        Some(json!({"alias":alias,"target":target})),
    )
    .await
}

#[tauri::command]
pub(crate) async fn import_cc_switch(
    state: State<'_, DesktopGateway>,
    client: String,
    model: String,
) -> Result<(), String> {
    let status = gateway_request(&state, "status", None).await?;
    if status["state"] != "ready" || status["model_mappings"].get(&model).is_none() {
        return Err("网关未就绪或模型已不可用，请刷新".into());
    }
    let addr: SocketAddr = status["data_url"]
        .as_str()
        .and_then(|url| url.strip_prefix("http://"))
        .and_then(|s| s.parse().ok())
        .ok_or("本机网关地址无效")?;
    let key = match state.current().await.as_ref() {
        Some(item)
            if status["owned"] == true
                && status["instance_id"] == item.gateway.instance_id
                && item.shutdown.is_some() =>
        {
            item.api_key.clone()
        }
        None if status["owned"] != true => GatewayConfig::from_env().api_key,
        _ => return Err("网关实例已更换，请刷新".into()),
    };
    let link = crate::cc_switch::provider_url(&client, addr, &key, &model)?;
    let check = local_client()?
        .get(format!("http://{addr}/v1/models"))
        .bearer_auth(&key)
        .send()
        .await
        .map_err(|_| "无法连接网关数据端口")?;
    if !check.status().is_success() {
        return Err("无法验证本地 API 密钥".into());
    }
    crate::cc_switch::open(&link)
}

fn local_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| "无法建立本机连接".into())
}

async fn gateway_request(
    state: &DesktopGateway,
    resource: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let path = match resource {
        "status" => "status",
        "models" => "models",
        "logs" => "requests?limit=100",
        "usage" => "usage",
        _ => return Err("未知的网关面板".into()),
    };
    let config = GatewayConfig::from_env();
    let owned = state
        .current()
        .await
        .as_ref()
        .map(|item| (item.gateway.admin_addr, item.admin_token.clone()));
    let internal = owned.is_some();
    let (addr, token) = match owned {
        Some(connection) => connection,
        None if config.admin_token.trim().is_empty() => return offline(resource, &config),
        None => {
            let port = std::env::var("KICOOPER_ADMIN_PORT")
                .unwrap_or_else(|_| "8318".into())
                .parse::<u16>()
                .map_err(|_| "管理端口配置无效")?;
            (
                SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                config.admin_token.clone(),
            )
        }
    };
    let client = local_client()?;
    let url = format!("http://{addr}/admin/v1/{path}");
    let request = match body {
        Some(data) => client.post(url).json(&data),
        None if resource == "models" => client.get(url).timeout(Duration::from_secs(12)),
        None => client.get(url),
    };
    let response = match request.bearer_auth(token).send().await {
        Ok(response) => response,
        Err(e) if e.is_connect() => return offline(resource, &config),
        Err(_) => return Err("读取网关数据失败，请重试".into()),
    };
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("管理令牌验证失败".into());
    }
    if resource == "models" && response.status() == reqwest::StatusCode::BAD_REQUEST {
        return Err(
            "模型 ID 可使用字母、数字、点、短横线、下划线、冒号、斜杠或 @，且默认模型不能重映射"
                .into(),
        );
    }
    if !response.status().is_success() {
        return Err(format!("管理接口返回 {}", response.status().as_u16()));
    }
    let mut data: Value = response.json().await.map_err(|_| "管理接口响应格式异常")?;
    if resource == "status" {
        // Ownership comes only from the desktop process, never from a remote status field.
        let status = data.as_object_mut().ok_or("网关状态格式异常")?;
        status.remove("owned");
        if internal {
            let guard = state.current().await;
            let Some(item) = guard.as_ref() else {
                return offline(resource, &config);
            };
            if status.get("instance_id").and_then(Value::as_str)
                != Some(item.gateway.instance_id.as_str())
            {
                return Err("网关实例已更换，请刷新".into());
            }
            status.insert("owned".into(), json!(true));
            if item.shutdown.is_none() {
                status.insert("state".into(), json!("draining"));
            }
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stop_only_signals_the_confirmed_local_instance() {
        let state = DesktopGateway::default();
        assert!(state.stop("external").await.is_err());

        let (shutdown, mut stopped) = oneshot::channel();
        *state.current().await = Some(Instance {
            gateway: RunningGateway {
                admin_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                instance_id: "new".into(),
                task: tokio::spawn(std::future::pending()),
            },
            shutdown: Some(shutdown),
            admin_token: String::new(),
            api_key: String::new(),
        });
        assert!(state.stop("old").await.is_err());
        assert_eq!(stopped.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        state.stop("new").await.unwrap();
        assert_eq!(stopped.try_recv(), Ok(()));
        state.stop("new").await.unwrap();
    }
}
