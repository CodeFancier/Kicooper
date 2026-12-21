//! Bounded desktop diagnostics. Never store headers, bodies, CLI output or account data.
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 200;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Share one buffer across proxy restarts for the lifetime of the desktop app.
#[derive(Clone, Default)]
pub struct RuntimeLog(Arc<Mutex<VecDeque<Value>>>);

impl RuntimeLog {
    pub fn snapshot(&self) -> VecDeque<Value> {
        self.0.lock().unwrap().clone()
    }

    fn push(&self, entry: Value) {
        let mut entries = self.0.lock().unwrap();
        entries.truncate(LIMIT - 1);
        entries.push_front(entry);
    }

    pub fn info(&self, message: &'static str) {
        self.push(json!({"at":now_ms(), "level":"info", "message":message}));
    }

    pub fn warn(&self, message: &'static str) {
        self.push(json!({"at":now_ms(), "level":"warn", "message":message}));
    }

    pub fn error(&self, message: &'static str) {
        self.push(json!({"at":now_ms(), "level":"error", "message":message}));
    }

    pub(crate) fn started(&self, port: u16) {
        self.push(json!({"at":now_ms(), "level":"info",
            "message":format!("代理已启动 · 127.0.0.1:{port}")}));
    }

    pub(crate) fn request(&self, mut activity: Value) {
        activity["level"] = match activity["outcome"].as_str() {
            Some("completed") => "info",
            Some("cancelled") => "warn",
            _ => "error",
        }
        .into();
        self.push(activity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_latest_events_across_handles() {
        let log = RuntimeLog::default();
        let writer = log.clone();
        log.info("first");
        for _ in 0..LIMIT - 1 {
            writer.warn("warning");
        }
        writer.error("last");
        let entries = log.snapshot();
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(entries[0]["message"], "last");
        assert_eq!(entries[0]["level"], "error");
        assert_eq!(entries[LIMIT - 1]["level"], "warn");
    }
}
