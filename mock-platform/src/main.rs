//! Starts the mock platform. The app itself is in `lib.rs`.

use std::net::SocketAddr;

use mock_platform::{Config, app};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;
use unseen_common::signing::DEFAULT_TOLERANCE_SECS;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "mock_platform=info".into()),
        )
        .init();

    let secret =
        std::env::var("WEBHOOK_SECRET").expect("WEBHOOK_SECRET must be set (see .env.example)");
    let failure_rate: f64 = std::env::var("MOCK_FAILURE_RATE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.2);
    let port: u16 = std::env::var("MOCK_PLATFORM_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(9000);

    let config = Config {
        secret: secret.into_bytes(),
        failure_rate: failure_rate.clamp(0.0, 1.0),
        tolerance_secs: DEFAULT_TOLERANCE_SECS,
    };

    tracing::info!(
        "mock platform listening on http://localhost:{port} (fails {:.0}% of webhooks on purpose)",
        config.failure_rate * 100.0
    );
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await?;
    axum::serve(listener, app(config).layer(TraceLayer::new_for_http())).await?;
    Ok(())
}
