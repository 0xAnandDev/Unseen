//! Starts the webhook worker. The logic lives in `lib.rs`.

use tracing_subscriber::EnvFilter;
use unseen_common::queue::Queue;
use unseen_worker::{Config, Worker};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| "unseen_worker=info".into()),
        )
        .init();

    let redis_url = std::env::var("REDIS_URL").expect("REDIS_URL must be set (see .env.example)");
    let prefix = std::env::var("QUEUE_PREFIX").unwrap_or_else(|_| "unseen".into());
    let config = Config::from_env();

    let queue = Queue::connect(&redis_url, &prefix).await?;
    queue.ping().await?;
    tracing::info!(
        url = %config.webhook_url,
        max_attempts = config.max_attempts,
        "worker started, waiting for jobs (Ctrl+C to stop)"
    );

    // Ctrl+C flips this to true; the worker finishes the current job and stops.
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("stopping after the current job...");
        let _ = stop_tx.send(true);
    });

    Worker::new(queue, config).run(stop_rx).await;
    Ok(())
}
