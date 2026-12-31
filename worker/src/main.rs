//! Starts the webhook worker. The logic lives in `lib.rs`.

use tracing_subscriber::EnvFilter;
use unseen_common::queue::Queue;
use unseen_worker::{Config, Worker, lease_settings_from_env};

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
    let (lease_duration, reap_interval) = lease_settings_from_env(&config);

    let queue = Queue::connect(&redis_url, &prefix).await?;
    queue.ping().await?;
    tracing::info!(
        url = %config.webhook_url,
        max_attempts = config.max_attempts,
        lease_ms = lease_duration.as_millis() as u64,
        reap_interval_ms = reap_interval.as_millis() as u64,
        "worker started, waiting for jobs (Ctrl+C to stop)"
    );

    // Ctrl+C (or a stop from Docker/the host, SIGTERM) flips this to true;
    // the worker finishes the current job and stops.
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        stop_requested().await;
        tracing::info!("stopping after the current job...");
        let _ = stop_tx.send(true);
    });

    Worker::new(queue, config)
        .with_lease_duration(lease_duration)
        .with_reap_interval(reap_interval)
        .run(stop_rx)
        .await;
    Ok(())
}

/// Wait for Ctrl+C, or on Linux also SIGTERM, which is how Docker and hosts ask a program to stop.
async fn stop_requested() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("can listen for SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
