//! One Kicooper-owned login. Never fall back to a plaintext or mock store.
use super::{Checked, Saved};

const LOCKED: &str = "无法访问系统凭据存储，请解锁后重试";
const INVALID: &str = "保存的登录记录无效，请移除后重新登录";

#[cfg(all(not(test), any(target_os = "macos", windows)))]
mod native {
    use super::*;
    use keyring::{Entry, Error};

    fn entry() -> Checked<Entry> {
        Entry::new("com.codefancier.kicooper", "identity-center-v1").map_err(|_| LOCKED)
    }

    pub(super) fn get() -> Checked<Option<Vec<u8>>> {
        match entry()?.get_secret() {
            Ok(data) => Ok(Some(data)),
            Err(Error::NoEntry) => Ok(None),
            _ => Err(LOCKED),
        }
    }

    pub(super) fn set(value: Option<&[u8]>) -> Checked<()> {
        let entry = entry()?;
        if let Some(bytes) = value {
            entry
                .set_secret(bytes)
                .map_err(|_| "无法安全保存授权，请检查系统凭据存储")
        } else {
            match entry.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                _ => Err(LOCKED),
            }
        }
    }
}

#[cfg(not(any(test, target_os = "macos", windows)))]
mod native {
    use super::*;
    pub(super) fn get() -> Checked<Option<Vec<u8>>> {
        Ok(None)
    }
    pub(super) fn set(_: Option<&[u8]>) -> Checked<()> {
        Err("当前系统不支持安全保存登录")
    }
}

pub(super) async fn load() -> Checked<Option<Saved>> {
    tokio::task::spawn_blocking(|| native::get()?.map(|data| decode(&data)).transpose())
        .await
        .map_err(|_| LOCKED)?
}

fn decode(data: &[u8]) -> Checked<Saved> {
    let login: Saved = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if !login.profile.valid() || !login.grant.valid() {
        return Err(INVALID);
    }
    Ok(login)
}

pub(super) async fn write(saved: Option<&Saved>) -> Checked<()> {
    let bytes = saved
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|_| INVALID)?;
    // Keep writes ordered even when an ACP request is aborted while its
    // blocking keychain write is still running.
    static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let writer = WRITER.lock().await;
    tokio::task::spawn_blocking(move || {
        let _writer = writer;
        native::set(bytes.as_deref())
    })
    .await
    .map_err(|_| LOCKED)?
}

// Unit tests must never access the developer's real keychain.
#[cfg(test)]
mod native {
    use super::*;
    static RECORD: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
    pub(super) fn get() -> Checked<Option<Vec<u8>>> {
        Ok(RECORD.lock().unwrap().clone())
    }
    pub(super) fn set(value: Option<&[u8]>) -> Checked<()> {
        *RECORD.lock().unwrap() = value.map(<[u8]>::to_vec);
        Ok(())
    }
}
