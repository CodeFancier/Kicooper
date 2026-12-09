use kicooper::{GatewayConfig, RunningGateway};
use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tauri::{Manager, State};
use tokio::sync::Mutex;
use uuid::Uuid;

struct Instance {
    gateway: RunningGateway,
    admin_token: String,
    api_key: String,
}

#[derive(Default)]
pub(crate) struct DesktopGateway(Mutex<Option<Instance>>);

fn offline(resource: &str, config: &GatewayConfig) -> Result<Value, String> {
    if resource != "status" {
        return Err("网关尚未连接，请先在启动面板启动网关".into());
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
    let mut guard = state.0.lock().await;
    if guard
        .as_ref()
        .is_some_and(|item| !item.gateway.task.is_finished())
    {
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
    let gateway = kicooper::start(config, std::future::pending())
        .await
        .map_err(|e| e.to_string())?;
    *guard = Some(Instance {
        gateway,
        api_key,
        admin_token,
    });
    Ok(())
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
    let key = state
        .0
        .lock()
        .await
        .as_ref()
        .filter(|item| !item.gateway.task.is_finished())
        .map(|item| item.api_key.clone())
        .unwrap_or_else(|| GatewayConfig::from_env().api_key);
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
        .0
        .lock()
        .await
        .as_ref()
        .filter(|item| !item.gateway.task.is_finished())
        .map(|item| (item.gateway.admin_addr, item.admin_token.clone()));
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
    response
        .json()
        .await
        .map_err(|_| "管理接口响应格式异常".into())
}
