//! Local, authenticated Kiro proxy for Kicooper.
pub mod account_usage;
mod acp;
mod app_bridge;
pub mod app_identity;
pub mod browser;
pub mod cli_identity;
pub mod cli_proxy;
mod models;
mod output;
mod request;
pub mod runtime_log;

type Checked<T> = Result<T, &'static str>;
