//! A pretend social media platform.
//!
//! It receives Unseen's signed webhooks, keeps a blocklist of fingerprints,
//! and checks "uploads" (their fingerprints) against that blocklist.
//! It also fails on purpose now and then, so we can watch the worker retry.
//!
//! Everything is kept in memory. So that a restart doesn't empty the blocklist,
//! `main.rs` can refill it from the API's list of active cases (see [`fetch_active_cases`]).

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use unseen_common::{
    hash::{DEFAULT_MAX_DISTANCE, hamming_distance, normalize_hash},
    job::{Event, WebhookPayload},
    signing::{IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign, verify},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Config {
    /// Shared with the worker. Used to check webhook signatures.
    pub secret: Vec<u8>,
    /// Chance (0.0 to 1.0) that a valid webhook gets a fake HTTP 500.
    pub failure_rate: f64,
    /// How old a webhook's timestamp may be, in seconds.
    pub tolerance_secs: i64,
}

/// A fingerprint the platform is blocking.
#[derive(Debug, Clone, Serialize)]
pub struct BlockedEntry {
    pub case_id: Uuid,
    pub hash: String,
    pub added_at: DateTime<Utc>,
}

/// Counters, shown at GET /stats.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub received: u64,
    pub accepted: u64,
    pub duplicates: u64,
    pub rejected_signature: u64,
    pub simulated_failures: u64,
}

#[derive(Default)]
struct Store {
    /// By case and fingerprint: one case may hold several.
    blocklist: HashMap<(Uuid, String), BlockedEntry>,
    /// Cases that were withdrawn. If a delayed "added" webhook for one of them
    /// arrives later (retries can reorder things), we ignore it.
    withdrawn: HashSet<Uuid>,
    /// Idempotency keys already processed.
    seen: HashSet<Uuid>,
    stats: Stats,
}

pub struct AppState {
    config: Config,
    store: Mutex<Store>,
}

type Shared = Arc<AppState>;

/// A handle on a running platform's memory, used to refill the blocklist after a restart.
#[derive(Clone)]
pub struct Handle(Shared);

impl Handle {
    /// Block these cases, as if their `hash.added` webhooks had arrived.
    /// Cases already blocked, or withdrawn since, are skipped. Returns how many were added.
    pub fn restore(&self, entries: impl IntoIterator<Item = BlockedEntry>) -> usize {
        let mut store = self.0.store.lock().unwrap();
        let mut added = 0;
        for entry in entries {
            let key = (entry.case_id, entry.hash.clone());
            if store.withdrawn.contains(&entry.case_id) || store.blocklist.contains_key(&key) {
                continue;
            }
            store.blocklist.insert(key, entry);
            added += 1;
        }
        added
    }
}

/// The app, for tests and simple use.
pub fn app(config: Config) -> Router {
    app_with_handle(config).0
}

/// The app plus a [`Handle`] on its memory.
pub fn app_with_handle(config: Config) -> (Router, Handle) {
    let state = Arc::new(AppState {
        config,
        store: Mutex::new(Store::default()),
    });
    let router = Router::new()
        .route("/health", get(|| async { Json(json!({ "status": "ok" })) }))
        .route("/webhooks/unseen", post(receive_webhook))
        .route("/uploads/check", post(check_upload))
        .route("/blocklist", get(blocklist))
        .route("/stats", get(stats))
        .with_state(state.clone());
    (router, Handle(state))
}

/// One row of the API's `GET /internal/active-hashes`.
#[derive(Deserialize)]
struct ActiveCase {
    case_id: Uuid,
    hash: String,
    created_at: DateTime<Utc>,
}

/// Ask the API for every case that is still protected.
pub async fn fetch_active_cases(
    client: &reqwest::Client,
    api_url: &str,
    token: &str,
) -> Result<Vec<BlockedEntry>, reqwest::Error> {
    let url = format!("{}/internal/active-hashes", api_url.trim_end_matches('/'));
    let cases: Vec<ActiveCase> = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(cases
        .into_iter()
        .map(|c| BlockedEntry {
            case_id: c.case_id,
            hash: c.hash,
            added_at: c.created_at,
        })
        .collect())
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// POST /webhooks/unseen
/// The body is read as raw bytes because the signature covers the exact bytes sent.
async fn receive_webhook(State(state): State<Shared>, headers: HeaderMap, body: Bytes) -> Response {
    let config = &state.config;
    // A std Mutex is fine here: we never hold it across an `.await`.
    let mut store = state.store.lock().unwrap();
    store.stats.received += 1;

    // 1. Is it really from Unseen, unchanged, and recent?
    if let Err(e) = verify(
        &config.secret,
        header(&headers, TIMESTAMP_HEADER),
        header(&headers, SIGNATURE_HEADER),
        &body,
        Utc::now().timestamp(),
        config.tolerance_secs,
    ) {
        store.stats.rejected_signature += 1;
        tracing::warn!(error = %e, "rejected webhook with a bad signature");
        return error(StatusCode::UNAUTHORIZED, format!("invalid signature: {e}"));
    }

    // 2. Pretend to have an outage now and then, so the worker has to retry.
    if config.failure_rate > 0.0 && rand::random::<f64>() < config.failure_rate {
        store.stats.simulated_failures += 1;
        tracing::info!("simulating a 500 error");
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "simulated outage, please retry",
        );
    }

    // 3. Read it.
    let payload: WebhookPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => return error(StatusCode::BAD_REQUEST, format!("bad body: {e}")),
    };
    let Ok(key) = header(&headers, IDEMPOTENCY_HEADER).parse::<Uuid>() else {
        return error(
            StatusCode::BAD_REQUEST,
            "missing or invalid idempotency-key header",
        );
    };

    // 4. Already done? Say OK again, but don't do it twice.
    if !store.seen.insert(key) {
        store.stats.duplicates += 1;
        tracing::info!(%key, "duplicate webhook ignored");
        return (StatusCode::OK, Json(json!({ "status": "duplicate" }))).into_response();
    }

    // 5. Apply it.
    match payload.event {
        Event::HashAdded => {
            if store.withdrawn.contains(&payload.case_id) {
                tracing::info!(case_id = %payload.case_id, "late 'added' for a withdrawn case, ignored");
            } else {
                store.blocklist.insert(
                    (payload.case_id, payload.hash.clone()),
                    BlockedEntry {
                        case_id: payload.case_id,
                        hash: payload.hash,
                        added_at: Utc::now(),
                    },
                );
                tracing::info!(case_id = %payload.case_id, "fingerprint blocked");
            }
        }
        Event::HashRemoved => {
            // A case is withdrawn as a whole, so the first of its webhooks clears all of it.
            store
                .blocklist
                .retain(|(case_id, _), _| *case_id != payload.case_id);
            store.withdrawn.insert(payload.case_id);
            tracing::info!(case_id = %payload.case_id, "fingerprint unblocked");
        }
    }
    store.stats.accepted += 1;
    let ack_body = json!({
        "status": "ok",
        "event_id": payload.id,
        "acknowledged_at": Utc::now(),
    });
    let ack_bytes = serde_json::to_vec(&ack_body).expect("ack JSON serializes");
    let ts = Utc::now().timestamp();
    let sig = sign(&config.secret, ts, &ack_bytes);
    (
        StatusCode::OK,
        [
            ("content-type", "application/json".to_string()),
            (SIGNATURE_HEADER, sig),
            (TIMESTAMP_HEADER, ts.to_string()),
            (IDEMPOTENCY_HEADER, key.to_string()),
        ],
        ack_bytes,
    )
        .into_response()
}

/// Send a signed outcome callback (`acknowledged` | `matched` | `removed` | `no_match`) back
/// to the Unseen API's `POST /api/partners/{slug}/callbacks` endpoint.
pub async fn send_callback(
    client: &reqwest::Client,
    callback_url: &str,
    secret: &[u8],
    event_id: Uuid,
    status: &str,
) -> Result<reqwest::Response, reqwest::Error> {
    let body = serde_json::to_vec(&json!({
        "event_id": event_id,
        "status": status,
        "occurred_at": Utc::now(),
    }))
    .expect("callback JSON serializes");
    let ts = Utc::now().timestamp();
    let sig = sign(secret, ts, &body);
    client
        .post(callback_url)
        .header("content-type", "application/json")
        .header(SIGNATURE_HEADER, sig)
        .header(TIMESTAMP_HEADER, ts.to_string())
        .header(IDEMPOTENCY_HEADER, Uuid::new_v4().to_string())
        .body(body)
        .send()
        .await
}

#[derive(Deserialize)]
struct CheckUpload {
    hash: String,
}

#[derive(Serialize)]
struct CheckResult {
    blocked: bool,
    /// The closest blocked case, if any is within `max_distance`.
    case_id: Option<Uuid>,
    distance: Option<u32>,
    max_distance: i32,
}

/// POST /uploads/check: "a user is uploading a picture with this fingerprint, may they?"
async fn check_upload(State(state): State<Shared>, Json(body): Json<CheckUpload>) -> Response {
    let hash = match normalize_hash(&body.hash) {
        Ok(h) => h,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    let store = state.store.lock().unwrap();
    let closest = store
        .blocklist
        .values()
        .filter_map(|e| hamming_distance(&hash, &e.hash).map(|d| (e.case_id, d)))
        .filter(|(_, d)| *d as i32 <= DEFAULT_MAX_DISTANCE)
        .min_by_key(|(_, d)| *d);
    Json(CheckResult {
        blocked: closest.is_some(),
        case_id: closest.map(|(c, _)| c),
        distance: closest.map(|(_, d)| d),
        max_distance: DEFAULT_MAX_DISTANCE,
    })
    .into_response()
}

/// GET /blocklist
async fn blocklist(State(state): State<Shared>) -> Json<Vec<BlockedEntry>> {
    let store = state.store.lock().unwrap();
    let mut list: Vec<_> = store.blocklist.values().cloned().collect();
    list.sort_by_key(|e| e.added_at);
    Json(list)
}

/// GET /stats
async fn stats(State(state): State<Shared>) -> Json<Stats> {
    Json(state.store.lock().unwrap().stats.clone())
}
