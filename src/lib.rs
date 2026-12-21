//! Local, authenticated Kiro CLI proxy for Kicooper.
mod acp;
pub mod cli_identity;
pub mod cli_proxy;
mod models;
mod output;
mod request;

type Checked<T> = Result<T, &'static str>;
