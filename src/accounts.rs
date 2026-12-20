use super::{Outcome, Shared};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_ACCOUNTS: usize = 64;
const INITIAL_ID: &str = "default";

// Credentials are only retained in memory. Neither requests nor admin responses
// serialize this type. In-flight requests keep the credentials they started with.
pub(crate) struct Credentials {
    pub token: String,
    pub profile: Option<String>,
}

impl Credentials {
    fn new(token: String, profile: Option<String>) -> Result<Self, &'static str> {
        if token.is_empty() || token.len() > 16384 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("上游令牌无效");
        }
        let profile = profile.filter(|p| !p.is_empty());
        if profile
            .as_ref()
            .is_some_and(|p| p.len() > 2048 || !p.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err("配置 ARN 无效");
        }
        Ok(Self { token, profile })
    }
}

#[derive(Clone)]
pub(crate) struct Selection {
    pub id: String,
    pub name: String,
    pub credentials: Arc<Credentials>,
}

#[derive(Default)]
enum Health {
    #[default]
    Ready,
    NeedsToken,
    Cooldown(Instant),
}

struct Account {
    selection: Selection,
    paused: bool,
    health: Health,
    active: usize,
    completed: u64,
    failed: u64,
    cancelled: u64,
}

impl Account {
    fn new(id: String, name: String, credentials: Credentials) -> Self {
        Self {
            selection: Selection {
                id,
                name,
                credentials: Arc::new(credentials),
            },
            paused: false,
            health: Health::Ready,
            active: 0,
            completed: 0,
            failed: 0,
            cancelled: 0,
        }
    }

    fn state(&self, now: Instant) -> &'static str {
        if self.paused {
            return "paused";
        }
        match self.health {
            Health::NeedsToken => "needs_token",
            Health::Cooldown(until) if until > now => "cooldown",
            _ => "ready",
        }
    }

    fn snapshot(&self, now: Instant) -> Value {
        let cooldown = match self.health {
            Health::Cooldown(until) => until.saturating_duration_since(now),
            _ => Duration::ZERO,
        };
        json!({
            "id":self.selection.id, "name":self.selection.name,
            "initial":self.selection.id == INITIAL_ID, "paused":self.paused,
            "state":self.state(now), "active_requests":self.active,
            "cooldown_seconds":cooldown.as_nanos().div_ceil(1_000_000_000),
            "has_profile":self.selection.credentials.profile.is_some(),
            "completed":self.completed, "failed":self.failed, "cancelled":self.cancelled,
        })
    }
}

pub(crate) struct Pool {
    accounts: Vec<Account>,
    pinned_id: Option<String>,
    next: usize,
}

impl Pool {
    pub fn new(token: String, profile: Option<String>) -> Result<Self, &'static str> {
        let credentials = Credentials::new(token, profile)?;
        Ok(Self {
            accounts: vec![Account::new(
                INITIAL_ID.into(),
                "默认账户".into(),
                credentials,
            )],
            pinned_id: None,
            next: 0,
        })
    }

    fn choose(&self, now: Instant) -> Option<usize> {
        // Rotate the starting point for equal loads. A pinned account is exclusive.
        self.accounts
            .iter()
            .enumerate()
            .cycle()
            .skip(self.next)
            .take(self.accounts.len())
            .filter(|(_, a)| {
                self.pinned_id
                    .as_ref()
                    .is_none_or(|id| id == &a.selection.id)
                    && a.state(now) == "ready"
            })
            .min_by_key(|(_, a)| a.active)
            .map(|(i, _)| i)
    }

    pub fn model_credentials(&self) -> Option<Arc<Credentials>> {
        let i = self.choose(Instant::now())?;
        Some(self.accounts[i].selection.credentials.clone())
    }

    pub fn acquire(&mut self) -> Result<Selection, &'static str> {
        let i = self.choose(Instant::now()).ok_or(if self.pinned_id.is_some() {
            "Pinned upstream account unavailable. Refresh its token, wait for cooldown, or switch to automatic routing."
        } else {
            "No available upstream accounts. Resume an account, refresh its token, or wait for cooldown."
        })?;
        self.next = (i + 1) % self.accounts.len();
        self.accounts[i].active += 1;
        Ok(self.accounts[i].selection.clone())
    }

    pub fn finish(&mut self, selected: &Selection, outcome: &Outcome) {
        let Some(a) = self
            .accounts
            .iter_mut()
            .find(|a| a.selection.id == selected.id)
        else {
            return; // Removed while streaming.
        };
        a.active -= 1;
        match outcome {
            Outcome::Completed => a.completed += 1,
            Outcome::Cancelled => a.cancelled += 1,
            Outcome::Failed(reason) => {
                a.failed += 1;
                // An old in-flight failure must not disable a replacement token.
                if !Arc::ptr_eq(&a.selection.credentials, &selected.credentials)
                    || matches!(a.health, Health::NeedsToken)
                {
                    return;
                }
                let delay = match *reason {
                    "upstream_auth" => {
                        a.health = Health::NeedsToken;
                        return;
                    }
                    "rate_limited" => 30,
                    "timeout" | "unavailable" => 10,
                    _ => return,
                };
                let until = Instant::now() + Duration::from_secs(delay);
                if !matches!(a.health, Health::Cooldown(previous) if previous > until) {
                    a.health = Health::Cooldown(until);
                }
            }
        }
    }

    fn snapshot(&self, instance: &str) -> Value {
        let now = Instant::now();
        let accounts: Vec<_> = self.accounts.iter().map(|a| a.snapshot(now)).collect();
        json!({"instance_id":instance, "pinned_id":self.pinned_id, "accounts":accounts})
    }

    fn save(&mut self, req: &Value, index: Option<usize>) -> Result<(), &'static str> {
        let current = index.map(|i| &self.accounts[i].selection);
        if current.is_none() && self.accounts.len() >= MAX_ACCOUNTS {
            return Err("账户数量已达上限");
        }
        let name = match req.get("name") {
            Some(v) => v.as_str(),
            None => current.map(|a| a.name.as_str()),
        }
        .ok_or("账户名称无效")?
        .trim();
        let token = req["token"].as_str().ok_or("上游令牌无效")?;
        let profile = match req.get("profile_arn") {
            Some(Value::Null) => None,
            Some(v) => Some(v.as_str().ok_or("配置 ARN 无效")?.to_owned()),
            None => current.and_then(|a| a.credentials.profile.clone()),
        };
        let new = Credentials::new(token.to_owned(), profile)?;
        if name.is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || name == token
            || new.profile.as_deref() == Some(name)
        {
            return Err("账户名称无效");
        }
        for (i, a) in self.accounts.iter().enumerate() {
            if Some(i) == index {
                continue;
            }
            if a.selection.name == name {
                return Err("账户名称已存在");
            }
            let other = &a.selection.credentials;
            if new.token == other.token && new.profile == other.profile {
                return Err("该上游账户已存在");
            }
        }
        let name = name.to_owned();
        if let Some(i) = index {
            let a = &mut self.accounts[i];
            a.selection.name = name;
            a.selection.credentials = Arc::new(new);
            a.health = Health::Ready;
        } else {
            self.accounts
                .push(Account::new(Uuid::new_v4().to_string(), name, new));
        }
        Ok(())
    }

    fn change(&mut self, req: &Value) -> Result<(), &'static str> {
        let action = req["action"].as_str().ok_or("无效的账户操作")?;
        match action {
            "add" => return self.save(req, None),
            "auto" => {
                self.pinned_id = None;
                return Ok(());
            }
            "update" | "pin" | "pause" | "resume" | "remove" => {}
            _ => return Err("无效的账户操作"),
        }
        let id = req["id"].as_str().ok_or("账户不存在")?;
        let i = self
            .accounts
            .iter()
            .position(|a| a.selection.id == id)
            .ok_or("账户不存在")?;
        match action {
            "update" => return self.save(req, Some(i)),
            "pin" => {
                if self.accounts[i].state(Instant::now()) != "ready" {
                    return Err("账户暂不可用");
                }
                self.pinned_id = Some(id.to_owned());
            }
            "pause" => self.accounts[i].paused = true,
            "resume" => self.accounts[i].paused = false,
            "remove" => {
                if id == INITIAL_ID {
                    return Err("不能移除默认账户");
                }
                self.accounts.remove(i);
                if self.next > i {
                    self.next -= 1;
                }
            }
            _ => unreachable!(),
        }
        if matches!(action, "pause" | "remove") && self.pinned_id.as_deref() == Some(id) {
            self.pinned_id = None;
        }
        Ok(())
    }
}

fn response(snapshot: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(snapshot)).into_response()
}

pub(super) async fn list(State(s): State<Shared>) -> Response {
    response(s.accounts.lock().unwrap().snapshot(&s.instance))
}

pub(super) async fn change(
    State(s): State<Shared>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Ok(Json(req)) = body else {
        return (StatusCode::BAD_REQUEST, "无效的账户操作").into_response();
    };
    if req["instance_id"] != s.instance {
        return (StatusCode::CONFLICT, "网关实例已切换，请刷新后重试").into_response();
    }
    if s.permits.is_closed() {
        return (StatusCode::SERVICE_UNAVAILABLE, "网关正在停止").into_response();
    }
    let mut pool = s.accounts.lock().unwrap();
    match pool.change(&req) {
        Ok(()) => response(pool.snapshot(&s.instance)),
        Err(message) => (StatusCode::BAD_REQUEST, message).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Pool, String) {
        let mut pool = Pool::new("first-token".into(), Some("first-profile".into())).unwrap();
        pool.change(&json!({"action":"add","name":"二号","token":"second-token"}))
            .unwrap();
        let second = pool.accounts[1].selection.id.clone();
        assert!(pool.accounts[1].selection.credentials.profile.is_none());
        (pool, second)
    }

    #[test]
    fn ties_rotate_but_less_busy_accounts_win() {
        let (mut pool, second) = pair();
        let first = pool.acquire().unwrap();
        assert_eq!(first.id, INITIAL_ID);
        let other = pool.acquire().unwrap();
        assert_eq!(other.id, second);
        pool.finish(&other, &Outcome::Cancelled);
        let less_busy = pool.acquire().unwrap();
        assert_eq!(less_busy.id, second);
        pool.finish(&less_busy, &Outcome::Completed);
        pool.finish(&first, &Outcome::Completed);
        for expected in [INITIAL_ID, &second, INITIAL_ID, &second] {
            let chosen = pool.acquire().unwrap();
            assert_eq!(chosen.id, expected);
            pool.finish(&chosen, &Outcome::Completed);
        }
        let snapshot = pool.snapshot("instance");
        let backup = &snapshot["accounts"][1];
        assert_eq!(backup["active_requests"], 0);
        assert_eq!(backup["cancelled"], 1);
        assert_eq!(backup["completed"], 3);
    }

    #[test]
    fn pinned_account_never_falls_back_until_unpinned() {
        let (mut pool, second) = pair();
        pool.change(&json!({"action":"pin","id":second})).unwrap();
        let active = pool.acquire().unwrap();
        assert_eq!(active.id, second);
        assert_eq!(pool.model_credentials().unwrap().token, "second-token");
        pool.finish(&active, &Outcome::Failed("rate_limited"));
        assert!(pool.acquire().is_err());
        assert!(pool.model_credentials().is_none());
        let now = Instant::now();
        assert_eq!(pool.choose(now + Duration::from_secs(15)), None);
        assert_eq!(pool.choose(now + Duration::from_secs(31)), Some(1));
        pool.change(&json!({"action":"auto"})).unwrap();
        assert_eq!(pool.choose(now), Some(0));
        pool.change(&json!({"action":"pin","id":INITIAL_ID}))
            .unwrap();
        pool.change(&json!({"action":"pause","id":INITIAL_ID}))
            .unwrap();
        assert!(pool.pinned_id.is_none());
        assert!(pool.acquire().is_err());
        pool.change(&json!({"action":"resume","id":INITIAL_ID}))
            .unwrap();
        assert_eq!(pool.choose(now), Some(0));
    }

    #[test]
    fn late_failures_do_not_disable_updated_or_removed_accounts() {
        let (mut pool, second) = pair();
        let stale = pool.acquire().unwrap();
        let renewal = json!({"action":"update","id":INITIAL_ID,"token":"rotated-token"});
        pool.change(&renewal).unwrap();
        pool.finish(&stale, &Outcome::Failed("upstream_auth"));
        let first = &pool.accounts[0];
        assert_eq!(first.state(Instant::now()), "ready");
        assert_eq!(first.active, 0);
        assert_eq!(
            first.selection.credentials.profile.as_deref(),
            Some("first-profile")
        );
        pool.change(&json!({"action":"pin","id":second})).unwrap();
        let removed = pool.acquire().unwrap();
        pool.change(&json!({"action":"remove","id":second}))
            .unwrap();
        assert!(pool.pinned_id.is_none());
        pool.finish(&removed, &Outcome::Failed("timeout"));
        assert_eq!(pool.accounts.len(), 1);
        let live = pool.acquire().unwrap();
        assert_eq!(live.credentials.token, "rotated-token");
        pool.finish(&live, &Outcome::Completed);
    }

    #[test]
    fn invalid_edits_are_atomic_and_do_not_echo_secrets() {
        let (mut pool, second) = pair();
        let before = pool.snapshot("instance");
        for req in [
            json!({"action":"remove","id":INITIAL_ID}),
            json!({"action":"add","name":"重复","token":"second-token"}),
            json!({"action":"add","name":"二号","token":"other-token"}),
            json!({"action":"update","id":second,"token":"bad\nsecret"}),
            json!({"action":"update","id":second,"token":"test","profile_arn":"bad\nsecret"}),
        ] {
            let error = pool.change(&req).unwrap_err();
            assert!(!error.contains("secret") && !error.contains("token"));
            assert_eq!(pool.snapshot("instance"), before);
        }
    }
}
