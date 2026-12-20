use super::Shared;
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const PRIMARY_ID: &str = "default";
const MAX_NAMED_KEYS: usize = 64;

// Only the public identity travels with a request, including after revocation.
#[derive(Clone)]
pub(super) struct Identity {
    pub id: String,
    pub name: String,
}

struct Key {
    identity: Identity,
    token: String,
    enabled: bool,
    requests: u64,
    last_used_at_ms: Option<u64>,
}

impl Key {
    fn new(id: String, name: String, token: String) -> Self {
        Self {
            identity: Identity { id, name },
            token,
            enabled: true,
            requests: 0,
            last_used_at_ms: None,
        }
    }
}

pub(super) struct Store {
    keys: Vec<Key>,
}

impl Store {
    pub fn new(primary: String) -> Self {
        Self {
            keys: vec![Key::new(PRIMARY_ID.into(), "默认密钥".into(), primary)],
        }
    }

    pub fn authenticate(&self, token: &str) -> Option<Identity> {
        self.keys
            .iter()
            .find(|k| k.enabled && bool::from(k.token.as_bytes().ct_eq(token.as_bytes())))
            .map(|k| k.identity.clone())
    }

    pub fn enabled(&self, identity: &Identity) -> bool {
        self.keys
            .iter()
            .any(|k| k.enabled && k.identity.id == identity.id)
    }

    pub fn record(&mut self, identity: &Identity) {
        if let Some(k) = self.keys.iter_mut().find(|k| k.identity.id == identity.id) {
            k.requests = k.requests.saturating_add(1);
            k.last_used_at_ms = Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            );
        }
    }

    fn snapshot(&self, instance: &str) -> Value {
        let keys = self
            .keys
            .iter()
            .map(|k| {
                json!({
                    "id": k.identity.id, "name": k.identity.name,
                    "primary": k.identity.id == PRIMARY_ID, "enabled": k.enabled,
                    "requests": k.requests, "last_used_at_ms": k.last_used_at_ms
                })
            })
            .collect::<Vec<_>>();
        json!({"instance_id": instance, "keys": keys})
    }

    fn change(&mut self, instance: &str, req: &Value) -> Result<Value, (StatusCode, &'static str)> {
        let action = req["action"].as_str().unwrap_or_default();
        match action {
            "create" => {
                let name = req["name"].as_str().unwrap_or_default().trim();
                if name.is_empty()
                    || name.chars().count() > 40
                    || name.contains(char::is_control)
                    || self.keys.iter().any(|k| k.token == name)
                {
                    return Err((StatusCode::BAD_REQUEST, "密钥名称须为 1 至 40 个可见字符"));
                }
                // The first key is the protected startup credential.
                if self.keys.len() > MAX_NAMED_KEYS {
                    return Err((StatusCode::CONFLICT, "已达到密钥数量上限"));
                }
                if self
                    .keys
                    .iter()
                    .any(|k| k.identity.name.eq_ignore_ascii_case(name))
                {
                    return Err((StatusCode::CONFLICT, "密钥名称已存在"));
                }
                // The public ID must be independent from the bearer credential.
                let id = Uuid::new_v4().to_string();
                let token = format!("kc_{}", Uuid::new_v4().simple());
                self.keys
                    .push(Key::new(id.clone(), name.to_owned(), token.clone()));
                let mut result = self.snapshot(instance);
                result["id"] = id.into();
                result["token"] = token.into();
                Ok(result)
            }
            "disable" | "enable" | "revoke" => {
                let id = req["id"].as_str().unwrap_or_default();
                if id == PRIMARY_ID {
                    return Err((StatusCode::CONFLICT, "默认密钥受保护"));
                }
                let Some(index) = self.keys.iter().position(|k| k.identity.id == id) else {
                    return Err((StatusCode::NOT_FOUND, "密钥不存在"));
                };
                if action == "revoke" {
                    self.keys.remove(index);
                } else {
                    self.keys[index].enabled = action == "enable";
                }
                Ok(self.snapshot(instance))
            }
            _ => Err((StatusCode::BAD_REQUEST, "无效的密钥操作")),
        }
    }
}

fn response(status: StatusCode, body: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

pub(super) async fn list(State(s): State<Shared>) -> Response {
    let data = s.keys.lock().unwrap().snapshot(&s.instance);
    response(StatusCode::OK, data)
}

pub(super) async fn update(
    State(s): State<Shared>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let result = match body {
        Err(_) => Err((StatusCode::BAD_REQUEST, "无效的密钥操作")),
        Ok(Json(req)) if req["instance_id"] != s.instance => {
            Err((StatusCode::CONFLICT, "网关实例已更换，请刷新后重试"))
        }
        Ok(_) if s.permits.is_closed() => Err((StatusCode::SERVICE_UNAVAILABLE, "网关正在停止")),
        Ok(Json(req)) => s.keys.lock().unwrap().change(&s.instance, &req),
    };
    match result {
        Ok(data) => response(StatusCode::OK, data),
        Err((status, message)) => response(status, json!({"error": message})),
    }
}
