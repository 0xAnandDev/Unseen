//! Starts the Unseen API. The app itself is built in `lib.rs`.

use std::{net::SocketAddr, time::Duration};

use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;
use unseen_api::{AppState, DemoLinks, app};
use unseen_common::queue::Queue;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Read settings from a .env file if there is one (handy in development).
    dotenvy::dotenv().ok();

    // Logging. Set RUST_LOG=debug for more detail.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "unseen_api=info,tower_http=debug".into()),
        )
        .init();

    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must be set (see .env.example)");
    let redis_url = std::env::var("REDIS_URL").expect("REDIS_URL must be set (see .env.example)");
    let prefix = std::env::var("QUEUE_PREFIX").unwrap_or_else(|_| "unseen".into());
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);

    // A pool keeps a few database connections open and shares them between requests.
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&database_url)
        .await?;

    // Create or update the tables from the files in ./migrations.
    sqlx::migrate!("./migrations").run(&pool).await?;

    // The Redis job queue the worker reads from.
    let queue = Queue::connect(&redis_url, &prefix).await?;
    queue.ping().await?;

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("Unseen API listening on http://localhost:{port}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    // `with_connect_info` gives the rate limiter each caller's IP address.
    axum::serve(
        listener,
        app(AppState {
            pool,
            queue,
            demo: DemoLinks::from_env(),
        })
        .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
