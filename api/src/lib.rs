//! Unseen API: stores image fingerprints (never images), finds near-duplicates,
//! and queues a job in Redis whenever a case is added or withdrawn.
//!
//! This file builds the app; `main.rs` only reads settings and starts it.
//! Splitting it this way lets the integration tests in `tests/` run the real app.

pub mod error;
pub mod routes;

use std::time::Duration;

use axum::{
    Router,
    routing::{delete, get, post},
};
use sqlx::PgPool;
use tower_governor::{GovernorLayer, governor::GovernorConfigBuilder};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use unseen_common::queue::Queue;

/// Everything a request handler needs: the database, the job queue, and the demo links.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub queue: Queue,
    pub demo: DemoLinks,
}

/// Optional links used by the website's demo panel and by the mock platform.
#[derive(Clone, Default)]
pub struct DemoLinks {
    /// Base address of the mock platform, e.g. `http://localhost:9000`.
    /// When set, `POST /api/demo/upload-check` asks it whether an upload would be blocked,
    /// so the platform itself never needs to be reachable from the internet.
    pub platform_url: Option<String>,
    /// When set, the mock platform can fetch every active case from
    /// `GET /internal/active-hashes` with `authorization: Bearer <token>`,
    /// to rebuild its blocklist after a restart.
    pub internal_token: Option<String>,
    pub http: reqwest::Client,
}

impl DemoLinks {
    /// Read `PLATFORM_URL` and `INTERNAL_TOKEN` from the environment. Empty counts as unset.
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        DemoLinks {
            platform_url: get("PLATFORM_URL").map(|u| u.trim_end_matches('/').to_string()),
            internal_token: get("INTERNAL_TOKEN"),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("HTTP client settings are valid"),
        }
    }
}

/// Build the whole app (routes, rate limiting, logging, CORS).
pub fn app(state: AppState) -> Router {
    // Rate limiting per IP address: a burst of up to 10 requests,
    // then one more allowed every 500 ms. Extra requests get HTTP 429.
    let governor_conf = GovernorConfigBuilder::default()
        .per_millisecond(500)
        .burst_size(10)
        .finish()
        .expect("valid rate limit config");

    // Clean old entries out of the rate limiter's memory once a minute.
    let limiter = governor_conf.limiter().clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            limiter.retain_recent();
        }
    });

    let api = Router::new()
        .route("/hashes", post(routes::submit_hash))
        .route("/hashes/search", post(routes::search_hash))
        .route("/hashes/{case_id}", delete(routes::withdraw_hash))
        .route("/hashes/{case_id}/deliveries", get(routes::deliveries))
        .route("/demo/upload-check", post(routes::demo_upload_check))
        .layer(GovernorLayer::new(governor_conf));

    Router::new()
        .route("/health", get(routes::health))
        .route("/internal/active-hashes", get(routes::active_hashes))
        .nest("/api", api)
        .layer(TraceLayer::new_for_http()) // logs every request
        .layer(CorsLayer::permissive()) // lets the React dev server call us (tighten before going live)
        .with_state(state)
}
