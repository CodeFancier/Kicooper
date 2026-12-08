use kicooper::{GatewayConfig, GatewayError};

#[tokio::main]
async fn main() -> Result<(), GatewayError> {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        return Err("usage: kicooper serve".into());
    }
    let gateway = kicooper::start(GatewayConfig::from_env(), async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    gateway.task.await?
}
