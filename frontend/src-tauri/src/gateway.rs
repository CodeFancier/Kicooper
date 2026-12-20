use kicooper::{GatewayConfig, RunningGateway};
use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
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
            "upstreamToken": config.upstream_url.trim().is_empty() || config.upstream_token.trim().is_empty(),
            "apiKey": config.api_key.trim().is_empty()
        }
    }))
}

fn apply_upstream(config: &mut GatewayConfig, url: &str, token: &str) -> Result<(), String> {
    // Never send a process-provided credential to a form-selected host.
    if config.upstream_url.trim().is_empty() {
        if !config.upstream_token.trim().is_empty() && token.trim().is_empty() {
            return Err(
                "请为当前端点填写上游访问令牌，或同时设置 KICOOPER_UPSTREAM_URL 后重启".into(),
            );
        }
        config.upstream_url = url.trim().to_owned();
        config.upstream_token = token.trim().to_owned();
    } else if config.upstream_token.trim().is_empty() {
        config.upstream_token = token.trim().to_owned();
    }
    if config.upstream_url.is_empty() || config.upstream_token.is_empty() {
        return Err("请填写 Kiro 生成端点和上游访问令牌".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn discover_models(
    upstream_url: String,
    upstream_token: String,
) -> Result<Vec<Value>, String> {
    let mut config = GatewayConfig::from_env();
    apply_upstream(&mut config, &upstream_url, &upstream_token)?;
    kicooper::discover_models(&config.upstream_url, &config.upstream_token).await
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
    apply_upstream(&mut config, &upstream_url, &upstream_token)?;
    for (setting, input) in [(&mut config.model, model), (&mut config.api_key, api_key)] {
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
pub(crate) async fn manage_gateway(
    state: State<'_, DesktopGateway>,
    resource: String,
    operation: Value,
) -> Result<Value, String> {
    if !matches!(resource.as_str(), "accounts" | "keys") {
        return Err("未知的网关管理操作".into());
    }
    if !operation["instance_id"].is_string() || !operation["action"].is_string() {
        return Err("缺少网关实例或管理操作，请刷新后重试".into());
    }
    gateway_request(&state, &resource, Some(operation)).await
}

#[tauri::command]
pub(crate) async fn save_model_mapping(
    state: State<'_, DesktopGateway>,
    alias: String,
    target: String,
    create_only: Option<bool>,
    remove: Option<bool>,
    instance_id: Option<String>,
) -> Result<Value, String> {
    let create_only = create_only.unwrap_or(false);
    let remove = remove.unwrap_or(false);
    if create_only && remove {
        return Err("无法同时启用和停用模型".into());
    }
    gateway_request(
        &state,
        "models",
        Some(json!({
            "alias": alias,
            "target": target,
            "create_only": create_only,
            "remove": remove,
            "instance_id": instance_id
        })),
    )
    .await
}

struct CheckedGateway {
    addr: SocketAddr,
    key: String,
    model_count: usize,
}

fn data_address(
    status: &Value,
    expected_instance: Option<&str>,
    model: &str,
) -> Result<SocketAddr, String> {
    if status["state"] != "ready" {
        return Err("网关未就绪，请先启动网关".into());
    }
    let id = status["instance_id"].as_str().unwrap_or_default();
    if id.is_empty() || expected_instance.is_some_and(|expected| expected != id) {
        return Err("网关实例已更换，请刷新后重试".into());
    }
    if model.trim().is_empty() || !status["model_mappings"][model].is_string() {
        return Err("所选模型已不可用，请刷新后重新选择".into());
    }
    status["data_url"]
        .as_str()
        .and_then(|url| url.strip_prefix("http://"))
        .and_then(|s| s.parse::<SocketAddr>().ok())
        .filter(|addr| addr.ip().is_loopback() && addr.port() != 0)
        .ok_or_else(|| "本机网关地址无效，请检查数据端口".into())
}

fn count_models(data: &Value, model: &str) -> Result<usize, String> {
    let models = data["data"].as_array().ok_or("模型列表格式异常")?;
    let mut ids = models
        .iter()
        .filter_map(|item| item["id"].as_str())
        .filter(|id| !id.trim().is_empty());
    let count = ids.clone().count();
    if count == 0 {
        return Err("本机网关未提供可用模型，请检查模型配置".into());
    }
    if !ids.any(|id| id == model) {
        return Err("本机网关未提供所选模型，请刷新模型列表".into());
    }
    Ok(count)
}

async fn check_gateway(
    state: &DesktopGateway,
    instance_id: Option<&str>,
    model: &str,
) -> Result<CheckedGateway, String> {
    let status = gateway_request(state, "status", None).await?;
    let addr = data_address(&status, instance_id, model)?;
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
    if key.trim().is_empty() {
        return Err("请设置与本机网关匹配的 KICOOPER_API_KEY 后重启应用".into());
    }
    let mut check = local_client()?
        .get(format!("http://{addr}/v1/models"))
        .bearer_auth(&key)
        .send()
        .await
        .map_err(|_| "无法连接本机网关，请检查数据端口")?;
    if matches!(check.status().as_u16(), 401 | 403) {
        return Err("本地 API 密钥验证失败，请核对网关密钥".into());
    }
    if !check.status().is_success() {
        return Err(format!(
            "读取模型列表失败，HTTP {}",
            check.status().as_u16()
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = check
        .chunk()
        .await
        .map_err(|_| "读取模型列表中断，请重试")?
    {
        if body.len().saturating_add(chunk.len()) > 1024 * 1024 {
            return Err("模型列表超过 1 MiB，请检查本机网关配置".into());
        }
        body.extend_from_slice(&chunk);
    }
    let catalog = serde_json::from_slice(&body).map_err(|_| "模型列表格式异常")?;
    let model_count = count_models(&catalog, model)?;
    // The instance or the chosen alias can change while the data request is in flight.
    let current = gateway_request(state, "status", None).await?;
    if data_address(&current, status["instance_id"].as_str(), model)? != addr
        || current["model_mappings"][model] != status["model_mappings"][model]
    {
        return Err("网关配置已更改，请刷新后重试".into());
    }
    Ok(CheckedGateway {
        addr,
        key,
        model_count,
    })
}

#[tauri::command]
pub(crate) async fn diagnose_gateway(
    state: State<'_, DesktopGateway>,
    instance_id: String,
    model: String,
) -> Result<Value, String> {
    let started = Instant::now();
    let check = check_gateway(&state, Some(&instance_id), &model).await?;
    Ok(json!({
        "model": model,
        "model_count": check.model_count,
        "latency_ms": started.elapsed().as_millis() as u64
    }))
}

#[tauri::command]
pub(crate) async fn import_cc_switch(
    state: State<'_, DesktopGateway>,
    client: String,
    model: String,
    instance_id: Option<String>,
) -> Result<(), String> {
    let check = check_gateway(&state, instance_id.as_deref(), &model).await?;
    let link = crate::cc_switch::provider_url(&client, check.addr, &check.key, &model)?;
    crate::cc_switch::open(&link)
}

pub(crate) fn local_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| "无法建立本机连接".into())
}

fn management_error(status: u16, body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let message = parsed
        .as_ref()
        .and_then(|v| v["error"].as_str())
        .unwrap_or(body)
        .trim();
    // Only relay known messages. A different local service may echo a request or a credential.
    match message {
        "网关正在停止"
        | "网关实例已切换，请刷新后重试"
        | "网关实例已更换，请刷新后重试"
        | "账户不存在"
        | "不能移除默认账户"
        | "账户名称无效"
        | "账户名称已存在"
        | "上游令牌无效"
        | "该上游账户已存在"
        | "配置 ARN 无效"
        | "账户暂不可用"
        | "账户数量已达上限"
        | "无效的账户操作"
        | "密钥名称已存在"
        | "默认密钥受保护"
        | "已达到密钥数量上限"
        | "密钥不存在"
        | "密钥名称须为 1 至 40 个可见字符"
        | "无效的密钥操作" => message,
        _ => match status {
            400 | 422 => "管理操作参数无效，请检查输入",
            404 => "管理功能不可用，请检查网关版本并刷新",
            409 => "网关配置已更改，请刷新后重试",
            503 => "网关暂不可用，请稍后重试",
            _ => "管理操作失败，请刷新网关状态",
        },
    }
    .into()
}

fn check_operation(status: &Value, resource: &str, operation: &Value) -> Result<(), String> {
    if status["state"] != "ready" {
        return Err("网关未就绪，请先启动网关".into());
    }
    let id = status["instance_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or("缺少网关实例信息")?;
    if (resource != "models" || !operation["instance_id"].is_null())
        && operation["instance_id"] != id
    {
        return Err("网关实例已更换，请刷新后重试".into());
    }
    // Older gateways ignore unknown action fields and always perform an upsert.
    if resource == "models"
        && (operation["create_only"] == true || operation["remove"] == true)
        && status["model_actions"] != true
    {
        return Err("当前网关版本不支持启用或停用模型，请先升级网关".into());
    }
    Ok(())
}

fn management_result(
    resource: &str,
    operation: Option<&Value>,
    mut data: Value,
) -> Result<Value, String> {
    let id = data["instance_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("缺少网关实例信息")?;
    if operation.is_some_and(|op| op["instance_id"] != id) {
        return Err("网关实例已更换，请刷新后重试".into());
    }
    // Keep the WebView boundary explicit even if a gateway adds new fields.
    let fields: &[&str] = match resource {
        "accounts" => &[
            "id",
            "name",
            "initial",
            "paused",
            "state",
            "active_requests",
            "cooldown_seconds",
            "has_profile",
            "completed",
            "failed",
            "cancelled",
        ],
        "keys" => &[
            "id",
            "name",
            "primary",
            "enabled",
            "requests",
            "last_used_at_ms",
        ],
        _ => return Err("未知的网关管理操作".into()),
    };
    let entries = data
        .get_mut(resource)
        .and_then(Value::as_array_mut)
        .ok_or("管理列表格式异常")?;
    for entry in entries {
        entry
            .as_object_mut()
            .ok_or("管理列表格式异常")?
            .retain(|key, val| {
                fields.contains(&key.as_str()) && !val.is_object() && !val.is_array()
            });
    }
    let creating = resource == "keys" && operation.is_some_and(|op| op["action"] == "create");
    data.as_object_mut()
        .ok_or("管理接口响应格式异常")?
        .retain(|key, val| {
            key == "instance_id"
                || key == resource
                || (resource == "accounts"
                    && key == "pinned_id"
                    && (val.is_string() || val.is_null()))
                || (creating && matches!(key.as_str(), "id" | "token") && val.is_string())
        });
    Ok(data)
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
        "accounts" | "keys" => resource,
        _ => return Err("未知的网关面板".into()),
    };
    let managed = matches!(resource, "accounts" | "keys");
    let config = GatewayConfig::from_env();
    let (addr, token, owned_id) = match state.current().await.as_ref() {
        Some(item) if body.is_some() && item.shutdown.is_none() => {
            return Err("网关正在停止".into())
        }
        Some(item) => (
            item.gateway.admin_addr,
            item.admin_token.clone(),
            Some(item.gateway.instance_id.clone()),
        ),
        None if config.admin_token.trim().is_empty() => return offline(resource, &config),
        None => {
            let port = std::env::var("KICOOPER_ADMIN_PORT")
                .unwrap_or_else(|_| "8318".into())
                .parse::<u16>()
                .map_err(|_| "管理端口配置无效")?;
            // Port 0 asks the embedded server to bind an ephemeral port.
            // Its address only becomes known after startup.
            if port == 0 {
                return offline(resource, &config);
            }
            (
                SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                config.admin_token.clone(),
                None,
            )
        }
    };
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err("本机网关管理地址无效".into());
    }
    let client = local_client()?;
    if let Some(operation) = &body {
        // Check the same loopback endpoint before sending any operation or account secret.
        let response = client
            .get(format!("http://{addr}/admin/v1/status"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|_| "无法连接本机网关，请刷新后重试")?;
        if !response.status().is_success() {
            return Err("无法验证网关状态，请检查管理令牌".into());
        }
        let status: Value = response.json().await.map_err(|_| "网关状态格式异常")?;
        if owned_id
            .as_ref()
            .is_some_and(|id| status["instance_id"] != *id)
        {
            return Err("网关实例已更换，请刷新后重试".into());
        }
        check_operation(&status, resource, operation)?;
    }
    let url = format!("http://{addr}/admin/v1/{path}");
    let request = match &body {
        Some(data) => client.post(url).json(data),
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
            "模型 ID 可使用字母、数字、点、短横线、下划线、冒号、斜杠或 @，默认模型不能停用或重映射"
                .into(),
        );
    }
    if resource == "models" && response.status() == reqwest::StatusCode::CONFLICT {
        if body
            .as_ref()
            .is_some_and(|data| data["create_only"] == true)
        {
            return Err("模型别名已存在，请刷新或使用其他别名".into());
        }
        return Err("模型映射已更改，请刷新后重试".into());
    }
    if !response.status().is_success() {
        if managed {
            return Err(management_error(
                response.status().as_u16(),
                &response.text().await.unwrap_or_default(),
            ));
        }
        return Err(format!("管理接口返回 {}", response.status().as_u16()));
    }
    let mut data: Value = response.json().await.map_err(|_| "管理接口响应格式异常")?;
    if managed {
        if owned_id
            .as_ref()
            .is_some_and(|id| data["instance_id"] != *id)
        {
            return Err("网关实例已更换，请刷新后重试".into());
        }
        return management_result(resource, body.as_ref(), data);
    }
    if resource == "status" {
        // Ownership comes only from the desktop process, never from a remote status field.
        let status = data.as_object_mut().ok_or("网关状态格式异常")?;
        status.remove("owned");
        if owned_id.is_some() {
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

    fn test_config(upstream_url: String) -> GatewayConfig {
        GatewayConfig {
            model: "local-model".to_owned(),
            models_file: None,
            upstream_url,
            upstream_token: "test-only-upstream".to_owned(),
            api_key: "test-only-data".to_owned(),
            admin_token: "test-only-admin".to_owned(),
        }
    }

    async fn serve_catalog(listener: tokio::net::TcpListener) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let (socket, _) = listener.accept().await.unwrap();
        let mut request = BufReader::new(socket);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(request.read_line(&mut head).await.unwrap(), 0);
        }
        assert!(head.contains("ListAvailableModels"));
        assert!(head.contains("Bearer test-only-new-upstream"));
        let size = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(header, _)| header.eq_ignore_ascii_case("content-length"))
            .unwrap()
            .1
            .trim()
            .parse::<usize>()
            .unwrap();
        assert!(size < 1024);
        request.read_exact(&mut vec![0; size]).await.unwrap();
        let data = r#"{"models":[{"modelId":"test-target"}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        );
        request
            .get_mut()
            .write_all(response.as_bytes())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn embedded_gateway_round_trip() {
        // The gateway reads ports and profile settings from the process. Give this test its
        // own environment instead of mutating variables shared with unrelated tests.
        if std::env::var("KICOOPER_ISOLATED_TEST").as_deref() != Ok("1") {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "gateway::tests::embedded_gateway_round_trip"])
                .env_clear()
                .env("KICOOPER_ISOLATED_TEST", "1")
                .env("KICOOPER_PORT", "0")
                .env("KICOOPER_ADMIN_PORT", "0")
                .env("KICOOPER_ADMIN_TOKEN", "test-only-preconfigured-admin")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert_eq!(std::env::var("KICOOPER_PORT").as_deref(), Ok("0"));
        assert_eq!(std::env::var("KICOOPER_ADMIN_PORT").as_deref(), Ok("0"));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let upstream_url = format!("http://{}/generate", listener.local_addr().unwrap());
        let catalog = tokio::spawn(serve_catalog(listener));
        let state = DesktopGateway::default();
        let before = gateway_request(&state, "status", None).await.unwrap();
        assert_eq!(before["state"], "stopped");
        assert_eq!(before["port"], "0");
        assert_eq!(before["needs"]["model"], true);
        let (shutdown, stopped) = oneshot::channel();
        let config = test_config(upstream_url);
        let admin_token = config.admin_token.clone();
        let api_key = config.api_key.clone();
        let gateway = kicooper::start(config, async move {
            let _ = stopped.await;
        })
        .await
        .unwrap();
        let id = gateway.instance_id.clone();
        *state.current().await = Some(Instance {
            gateway,
            shutdown: Some(shutdown),
            admin_token,
            api_key,
        });
        assert_eq!(
            check_gateway(&state, Some(&id), "local-model")
                .await
                .unwrap()
                .model_count,
            1
        );
        assert!(check_gateway(&state, Some("old"), "local-model")
            .await
            .is_err());
        let post = |resource, operation| gateway_request(&state, resource, Some(operation));
        let account = json!({"action":"add","name":"测试账户","token":"test-only-new-upstream","instance_id":id});
        let mut stale = account.clone();
        stale["instance_id"] = json!("old");
        let err = post("accounts", stale).await.unwrap_err();
        assert_eq!(err, "网关实例已更换，请刷新后重试");
        let added = post("accounts", account.clone()).await.unwrap();
        assert_eq!(added["accounts"].as_array().unwrap().len(), 2);
        assert!(!added.to_string().contains("test-only"));
        let accounts = gateway_request(&state, "accounts", None).await.unwrap();
        assert_eq!(accounts, added);
        let duplicate = post("accounts", account).await.unwrap_err();
        assert_eq!(duplicate, "账户名称已存在");
        let pin = json!({"action":"pin","id":accounts["accounts"][1]["id"],"instance_id":id});
        post("accounts", pin).await.unwrap();

        let enable =
            json!({"create_only":true,"alias":"quick","target":"test-target","instance_id": id});
        let saved = post("models", enable).await.unwrap();
        assert_eq!(saved["saved"], true);
        let models = gateway_request(&state, "models", None).await.unwrap();
        assert_eq!(models["mappings"]["quick"], "test-target");
        assert_eq!(models["details"][0]["modelId"], "test-target");
        catalog.await.unwrap();
        assert_eq!(
            check_gateway(&state, Some(&id), "quick")
                .await
                .unwrap()
                .model_count,
            2
        );
        let remove =
            json!({"remove":true,"alias":"quick","target":"test-target","instance_id": id});
        post("models", remove).await.unwrap();
        assert!(check_gateway(&state, Some(&id), "quick").await.is_err());

        let create = json!({"action":"create","name":"测试密钥","instance_id":id});
        let minted = post("keys", create.clone()).await.unwrap();
        assert!(minted["token"].as_str().is_some_and(|t| !t.is_empty()));
        let keys = gateway_request(&state, "keys", None).await.unwrap();
        assert_eq!(keys["keys"], minted["keys"]);
        assert!(!keys.to_string().contains(minted["token"].as_str().unwrap()));
        let duplicate = post("keys", create).await.unwrap_err();
        assert_eq!(duplicate, "密钥名称已存在");
        state.current().await.as_mut().unwrap().api_key = minted["token"].as_str().unwrap().into();
        assert_eq!(
            check_gateway(&state, Some(&id), "local-model")
                .await
                .unwrap()
                .model_count,
            1
        );
        let revoke = json!({"action":"revoke","id":minted["id"],"instance_id":id});
        let revoked = post("keys", revoke).await.unwrap();
        assert_eq!(revoked["keys"].as_array().unwrap().len(), 1);
        let error = check_gateway(&state, Some(&id), "local-model")
            .await
            .err()
            .unwrap();
        assert_eq!(error, "本地 API 密钥验证失败，请核对网关密钥");
        assert_eq!(
            gateway_request(&state, "usage", None).await.unwrap()["requests"],
            0
        );
        state.stop(&id).await.unwrap();
        let item = state.0.lock().await.take().unwrap();
        item.gateway.task.await.unwrap().unwrap();
    }

    #[test]
    fn writes_require_a_current_ready_instance_and_supported_model_actions() {
        let status = json!({"state":"ready", "instance_id":"current"});
        let operation = json!({"action":"add", "instance_id":"current"});
        assert!(check_operation(&status, "accounts", &operation).is_ok());
        assert!(check_operation(&status, "keys", &json!({})).is_err());
        assert!(check_operation(&status, "accounts", &json!({"instance_id":"old"})).is_err());
        assert!(check_operation(
            &json!({"state":"draining","instance_id":"current"}),
            "accounts",
            &operation
        )
        .is_err());
        assert!(check_operation(&status, "models", &json!({"remove":true})).is_err());
        assert!(check_operation(&status, "models", &json!({"create_only":true})).is_err());
    }

    #[test]
    fn management_responses_only_expose_credentials_during_key_creation() {
        let pool = json!({"instance_id":"current", "pinned_id":null, "token":"private",
            "accounts":[{"id":"a","name":"A","token":"private","profile_arn":"private","extra":{"token":"private"}}]});
        let add = json!({"action":"add", "instance_id":"current"});
        for operation in [None, Some(&add)] {
            let result = management_result("accounts", operation, pool.clone()).unwrap();
            assert_eq!(
                result,
                json!({"instance_id":"current","pinned_id":null,"accounts":[{"id":"a","name":"A"}]})
            );
        }
        let keys = json!({"instance_id":"current","id":"k","token":"once","keys":[{"id":"k","token":"private"}]});
        let create = json!({"action":"create","instance_id":"current"});
        let created = management_result("keys", Some(&create), keys.clone()).unwrap();
        assert_eq!(created["token"], "once");
        assert_eq!(created["id"], "k");
        assert_eq!(created["keys"], json!([{"id":"k"}]));
        assert!(management_result("keys", None, keys.clone()).unwrap()["token"].is_null());
        let stale = json!({"action":"create","instance_id":"stale"});
        assert!(management_result("keys", Some(&stale), keys).is_err());
    }

    #[test]
    fn management_errors_only_echo_known_safe_messages() {
        assert_eq!(
            management_error(409, r#"{"error":"密钥名称已存在"}"#),
            "密钥名称已存在"
        );
        assert_eq!(management_error(400, "上游令牌无效"), "上游令牌无效");
        assert!(!management_error(400, r#"{"error":"上游令牌无效 private"}"#).contains("private"));
        assert!(!management_error(409, "private").contains("private"));
    }

    #[test]
    fn environment_credentials_stay_bound_to_their_endpoint() {
        let mut config = test_config("https://configured.example/generate".into());
        config.upstream_token = "configured".into();
        let url = "https://form.example/generate";
        apply_upstream(&mut config, url, "form").unwrap();
        assert_eq!(config.upstream_url, "https://configured.example/generate");
        assert_eq!(config.upstream_token, "configured");

        config.upstream_url.clear();
        let status = offline("status", &config).unwrap();
        assert_eq!(status["needs"]["upstreamToken"], true);
        assert!(apply_upstream(&mut config, url, "").is_err());
        apply_upstream(&mut config, url, "form").unwrap();
        assert_eq!(config.upstream_url, url);
        assert_eq!(config.upstream_token, "form");
    }

    #[test]
    fn diagnostics_require_the_expected_instance_and_loopback_address() {
        let mut status = json!({
            "state": "ready", "instance_id": "current",
            "data_url": "http://127.0.0.1:8317", "model_mappings": {"a":"upstream"}
        });
        assert!(data_address(&status, Some("current"), "a").is_ok());
        assert!(data_address(&status, Some("previous"), "a").is_err());
        assert!(data_address(&status, None, "b").is_err());
        status["data_url"] = json!("http://192.0.2.1:8317");
        assert!(data_address(&status, None, "a").is_err());
        status["data_url"] = json!("http://[::1]:8317");
        assert!(data_address(&status, None, "a").is_ok());
        status["state"] = json!("draining");
        assert!(data_address(&status, None, "a").is_err());
    }

    #[test]
    fn diagnostics_count_usable_ids_and_require_the_chosen_alias() {
        let list = json!({"data":[{"id":"a"},{"id":"b"},{"id":" "},{"id":1},{}]});
        assert_eq!(count_models(&list, "b").unwrap(), 2);
        assert!(count_models(&list, "unknown").is_err());
        assert!(count_models(&json!({"data":[]}), "a").is_err());
        assert!(count_models(&json!({"error":"private"}), "a").is_err());
    }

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
