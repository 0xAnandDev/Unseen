//! Starts the mock platform. The app itself is in `lib.rs`.

use std::net::SocketAddr;

use mock_platform::{Config, Handle, app_with_handle, fetch_active_cases};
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
    // MOCK_PLATFORM_PORT, or PORT when a host sets that.
    let port: u16 = std::env::var("MOCK_PLATFORM_PORT")
        .or_else(|_| std::env::var("PORT"))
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
    let (router, handle) = app_with_handle(config);

    // Refill the blocklist from the API, if it's configured. Done in the background,
    // with retries, because the API may still be starting.
    let api_url = std::env::var("UNSEEN_API_URL")
        .ok()
        .filter(|v| !v.is_empty());
    let token = std::env::var("INTERNAL_TOKEN")
        .ok()
        .filter(|v| !v.is_empty());
    match (api_url, token) {
        (Some(api_url), Some(token)) => {
            tokio::spawn(restore_blocklist(handle, api_url, token));
        }
        _ => tracing::info!(
            "UNSEEN_API_URL or INTERNAL_TOKEN not set: starting with an empty blocklist"
        ),
    }

    axum::serve(listener, router.layer(TraceLayer::new_for_http())).await?;
    Ok(())
}

/// Try for about a minute to load the active cases from the API.
async fn restore_blocklist(handle: Handle, api_url: String, token: String) {
    let client = reqwest::Client::new();
    for attempt in 1..=20 {
        match fetch_active_cases(&client, &api_url, &token).await {
            Ok(entries) => {
                let total = entries.len();
                let added = handle.restore(entries);
                tracing::info!(total, added, "blocklist restored from the API");
                return;
            }
            Err(e) => {
                tracing::warn!(attempt, error = %e, "could not load active cases yet, retrying in 3s");
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        }
    }
    tracing::error!("gave up restoring the blocklist; it fills again as new webhooks arrive");
}
