//! Independent desktop sign-in. The WebView gets a short-lived user code and
//! public profile labels. Only an explicitly selected ACP client may receive
//! the access token. No credentials are read from another Kiro application.
mod oidc;
mod profiles;
mod vault;

use crate::Checked;
use oidc::{Access, Device, Grant};
use profiles::Profile;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const INVALID: &str = "无法解析 AWS 登录响应，请重新登录";
const NETWORK: &str = "无法连接 AWS 登录服务，请检查网络后重试";
pub(crate) const THROTTLED: &str = "AWS 登录请求过于频繁，请稍后重试";
const RELOGIN: &str = "请移除 Kicooper 中失效的授权并重新登录";

fn client() -> Checked<Client> {
    Client::builder()
        .user_agent(concat!("Kicooper/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| NETWORK)
}

async fn read_json(mut response: reqwest::Response) -> Checked<Value> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if data.len() + chunk.len() > 256 * 1024 {
            return Err(INVALID);
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| INVALID)
}

#[derive(Serialize, Deserialize)]
struct Saved {
    profile: Profile,
    grant: Grant,
}

struct Session {
    saved: Saved,
    access: Option<Access>,
}

#[derive(Clone)]
pub struct Account {
    profile: Profile,
    session: Arc<Mutex<Option<Session>>>,
}

impl Account {
    fn new(saved: Saved, access: Option<Access>) -> Self {
        Self {
            profile: saved.profile.clone(),
            session: Arc::new(Mutex::new(Some(Session { saved, access }))),
        }
    }

    pub async fn restore() -> Checked<Option<Self>> {
        Ok(vault::load().await?.map(|saved| Self::new(saved, None)))
    }

    pub fn public_profile(&self) -> Value {
        json!({"profile":self.profile.name,"region":self.profile.region(),"email":null})
    }

    /// Stop all local users of a grant before deleting it. Also supports
    /// explicitly forgetting an unreadable record.
    pub async fn forget(account: Option<&Self>) -> Checked<()> {
        if let Some(account) = account {
            let mut slot = account.session.lock().await;
            vault::write(None).await?;
            *slot = None;
            Ok(())
        } else {
            vault::write(None).await
        }
    }

    pub(crate) async fn callback(&self) -> Checked<Value> {
        // A proxy request and the usage panel may both need a refresh. Serialize
        // rotation and deletion so a late refresh cannot restore a forgotten login.
        let mut slot = self.session.lock().await;
        let session = slot.as_mut().ok_or(RELOGIN)?;
        if !session.access.as_ref().is_some_and(Access::usable) {
            let (access, rotated) = session.saved.grant.refresh(&client()?).await?;
            if rotated {
                vault::write(Some(&session.saved)).await?;
            }
            session.access = Some(access);
        }
        let access = session.access.as_ref().ok_or(RELOGIN)?;
        Ok(json!({
            "provider":"Enterprise","profileArn":self.profile.arn,
            "accessToken":access.token,"expiresAt":access.expires_at()
        }))
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        let (grant, access) = oidc::fixture();
        let profile = Profile {
            arn: "arn:aws:codewhisperer:us-east-1:000000000000:profile/example".into(),
            name: "Example Team".into(),
        };
        Self::new(Saved { profile, grant }, Some(access))
    }
}

enum Stage {
    Authorizing(Device),
    Authorized {
        grant: Grant,
        access: Access,
        profiles: Vec<Profile>,
    },
}

/// A login attempt is owned by one native window flow. A cancelled attempt
/// cannot write anything. Persistence requires a separate finish call.
pub struct Login {
    client: Client,
    stage: Option<Stage>,
    deadline: Instant,
}

impl Login {
    pub async fn begin(start_url: &str, region: &str) -> Checked<Self> {
        let client = client()?;
        let device = Device::begin(&client, start_url, region).await?;
        Ok(Self {
            client,
            deadline: device.deadline,
            stage: Some(Stage::Authorizing(device)),
        })
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub fn challenge(&self) -> Checked<(&str, &str, u64)> {
        if self.expired() {
            return Err(oidc::EXPIRED);
        }
        let Some(Stage::Authorizing(device)) = &self.stage else {
            return Err(INVALID);
        };
        Ok((
            &device.code,
            device.verification.as_str(),
            self.deadline
                .saturating_duration_since(Instant::now())
                .as_secs(),
        ))
    }

    pub async fn poll(&mut self) -> Checked<Option<Vec<Value>>> {
        if self.expired() {
            return Err(oidc::EXPIRED);
        }
        if let Some(Stage::Authorizing(device)) = self.stage.as_mut() {
            let Some(reply) = device.poll(&self.client).await? else {
                return Ok(None);
            };
            let Some(Stage::Authorizing(device)) = self.stage.take() else {
                return Err(INVALID);
            };
            let (grant, access) = device.authorize(&reply)?;
            let profiles = profiles::list(&self.client, grant.region(), &access.token).await?;
            self.stage = Some(Stage::Authorized {
                grant,
                access,
                profiles,
            });
        }
        let Some(Stage::Authorized { profiles, .. }) = &self.stage else {
            return Err(INVALID);
        };
        Ok(Some(
            profiles
                .iter()
                .map(|p| json!({"name":p.name,"region":p.region()}))
                .collect(),
        ))
    }

    pub async fn finish(self, index: usize) -> Checked<Account> {
        if self.expired() {
            return Err(oidc::EXPIRED);
        }
        let Some(Stage::Authorized {
            profiles,
            grant,
            access,
        }) = self.stage
        else {
            return Err(INVALID);
        };
        let profile = profiles
            .into_iter()
            .nth(index)
            .ok_or("请选择可用的 Kiro 配置")?;
        let saved = Saved { profile, grant };
        vault::write(Some(&saved)).await?;
        Ok(Account::new(saved, Some(access)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorized() -> Login {
        let (grant, access) = oidc::fixture();
        let profiles = ["One", "Two"]
            .into_iter()
            .map(|name| Profile {
                arn: format!("arn:aws:codewhisperer:eu-central-1:000000000000:profile/{name}"),
                name: name.to_owned(),
            })
            .collect();
        Login {
            client: client().unwrap(),
            deadline: Instant::now() + Duration::from_secs(60),
            stage: Some(Stage::Authorized {
                grant,
                access,
                profiles,
            }),
        }
    }

    #[tokio::test]
    async fn bounds_cloud_replies_and_drops_raw_parse_errors() {
        let response = |data: Vec<u8>| reqwest::Response::from(axum::http::Response::new(data));
        let mut data = b"{}".to_vec();
        data.resize(256 * 1024 + 1, b' ');
        assert_eq!(read_json(response(data)).await, Err(INVALID));
        assert_eq!(read_json(response(b"PRIVATE".to_vec())).await, Err(INVALID));
        assert_eq!(read_json(response(b"{}".to_vec())).await, Ok(json!({})));
    }

    #[tokio::test]
    async fn only_a_confirmed_profile_is_saved_and_removal_invalidates_all_clones() {
        let mut attempt = authorized();
        let public = attempt.poll().await.unwrap().unwrap();
        assert_eq!(public[1], json!({"name":"Two","region":"eu-central-1"}));
        drop(attempt);
        assert!(authorized().finish(9).await.is_err());
        let mut expired = authorized();
        expired.deadline = Instant::now();
        assert!(expired.finish(0).await.is_err());
        assert!(Account::restore().await.unwrap().is_none());

        let account = authorized().finish(1).await.unwrap();
        let usage = account.clone();
        let callback = usage.callback().await.unwrap();
        assert!(
            callback["profileArn"]
                .as_str()
                .unwrap()
                .ends_with("profile/Two")
        );
        assert_eq!(callback["provider"], "Enterprise");
        assert_eq!(callback["accessToken"], "test-access-only");
        assert!(!callback.to_string().contains("test-refresh"));
        assert!(!callback.to_string().contains("test-secret"));
        let stored = Account::restore().await.unwrap().unwrap();
        assert!(
            stored
                .session
                .lock()
                .await
                .as_ref()
                .unwrap()
                .access
                .is_none()
        );
        assert_eq!(
            stored.public_profile(),
            json!({"profile":"Two","region":"eu-central-1","email":null})
        );
        Account::forget(Some(&account)).await.unwrap();
        assert!(usage.callback().await.is_err());
        assert!(Account::restore().await.unwrap().is_none());
    }
}
