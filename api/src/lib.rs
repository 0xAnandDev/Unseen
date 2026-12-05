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

/// Everything a request handler needs: the database and the job queue.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub queue: Queue,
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
        .layer(GovernorLayer::new(governor_conf));

    Router::new()
        .route("/health", get(routes::health))
        .nest("/api", api)
        .layer(TraceLayer::new_for_http()) // logs every request
        .layer(CorsLayer::permissive()) // lets the React dev server call us (tighten before going live)
        .with_state(state)
}
