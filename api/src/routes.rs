//! The HTTP endpoints (also called "handlers").

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use unseen_common::delivery_log::{DeliveryLogEntry, Stage};
use unseen_common::hash::{DEFAULT_MAX_DISTANCE, MAX_DISTANCE, normalize_hash};
use unseen_common::job::{Event, Job};
use uuid::Uuid;

use crate::AppState;
use crate::error::ApiError;

/// How many matches a search returns at most.
const SEARCH_LIMIT: i64 = 10;

// ---------- GET /health ----------

/// "Are you alive?" Also checks the database and Redis answer.
pub async fn health(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    sqlx::query("SELECT 1").execute(&state.pool).await?;
    state.queue.ping().await?;
    Ok(Json(
        json!({ "status": "ok", "database": "ok", "redis": "ok" }),
    ))
}

// ---------- POST /api/hashes ----------

#[derive(Deserialize)]
pub struct SubmitHash {
    hash: String,
}

#[derive(Serialize)]
pub struct Submitted {
    case_id: Uuid,
    /// Shown once. The user needs it to withdraw the case later.
    secret_key: String,
    created_at: DateTime<Utc>,
}

/// Save a fingerprint and queue a `hash.added` webhook for the platform.
/// Returns a case ID plus a secret key.
pub async fn submit_hash(
    State(state): State<AppState>,
    Json(body): Json<SubmitHash>,
) -> Result<(StatusCode, Json<Submitted>), ApiError> {
    let hash = normalize_hash(&body.hash).map_err(ApiError::BadRequest)?;

    let case_id = Uuid::new_v4();
    let secret_key = new_secret_key();

    // A transaction: the row is only really saved at `commit()`. If queueing the
    // job fails first, the transaction is dropped and the insert is undone, so we
    // never keep a case the platform was never told about.
    let mut tx = state.pool.begin().await?;
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        r#"
        INSERT INTO hashes (case_id, hash_hex, hash_bits, secret_hash)
        VALUES ($1, $2, ('x' || $2)::bit(256), $3)
        RETURNING created_at
        "#,
    )
    .bind(case_id)
    .bind(&hash)
    .bind(sha256_hex(&secret_key))
    .fetch_one(&mut *tx)
    .await?;

    // Written before the job, so "queued" always comes first in the history.
    note_queued(&state, case_id, Event::HashAdded).await;
    state
        .queue
        .push(&Job::new(Event::HashAdded, case_id, &hash))
        .await?;
    tx.commit().await?;

    tracing::info!(%case_id, "new case submitted");
    Ok((
        StatusCode::CREATED,
        Json(Submitted {
            case_id,
            secret_key,
            created_at,
        }),
    ))
}

// ---------- POST /api/hashes/search ----------

#[derive(Deserialize)]
pub struct SearchQuery {
    hash: String,
    /// Optional. How many bits may differ and still count as a match.
    max_distance: Option<i32>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Match {
    case_id: Uuid,
    distance: i32,
}

#[derive(Serialize)]
pub struct SearchResult {
    matched: bool,
    max_distance: i32,
    matches: Vec<Match>,
}

/// "Have we seen this?" Finds stored hashes that are the same or almost the same.
pub async fn search_hash(
    State(state): State<AppState>,
    Json(body): Json<SearchQuery>,
) -> Result<Json<SearchResult>, ApiError> {
    let hash = normalize_hash(&body.hash).map_err(ApiError::BadRequest)?;
    let max_distance = body.max_distance.unwrap_or(DEFAULT_MAX_DISTANCE);
    if !(0..=MAX_DISTANCE).contains(&max_distance) {
        return Err(ApiError::BadRequest(format!(
            "max_distance must be between 0 and {MAX_DISTANCE}"
        )));
    }

    // `#` is XOR on bit strings: it leaves a 1 wherever the two hashes differ.
    // bit_count() then counts those 1s, which is the Hamming distance.
    let matches: Vec<Match> = sqlx::query_as(
        r#"
        SELECT case_id, distance FROM (
            SELECT case_id,
                   bit_count(hash_bits # ('x' || $1)::bit(256))::int4 AS distance
            FROM hashes
        ) scored
        WHERE distance <= $2
        ORDER BY distance ASC
        LIMIT $3
        "#,
    )
    .bind(&hash)
    .bind(max_distance)
    .bind(SEARCH_LIMIT)
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(SearchResult {
        matched: !matches.is_empty(),
        max_distance,
        matches,
    }))
}

// ---------- DELETE /api/hashes/{case_id} ----------

/// Withdraw a case and queue a `hash.removed` webhook.
/// Needs the secret key in the `x-secret-key` header.
pub async fn withdraw_hash(
    State(state): State<AppState>,
    Path(case_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let key = headers
        .get("x-secret-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::BadRequest("missing x-secret-key header".into()))?;

    // Same idea as submit: the delete only sticks if the job was queued.
    let mut tx = state.pool.begin().await?;
    let deleted: Option<String> = sqlx::query_scalar(
        "DELETE FROM hashes WHERE case_id = $1 AND secret_hash = $2 RETURNING hash_hex",
    )
    .bind(case_id)
    .bind(sha256_hex(key))
    .fetch_optional(&mut *tx)
    .await?;

    let Some(hash) = deleted else {
        // Same answer for "no such case" and "wrong key", so nobody can probe for valid IDs.
        return Err(ApiError::NotFound(
            "case not found or wrong secret key".into(),
        ));
    };
    note_queued(&state, case_id, Event::HashRemoved).await;
    state
        .queue
        .push(&Job::new(Event::HashRemoved, case_id, hash))
        .await?;
    tx.commit().await?;

    tracing::info!(%case_id, "case withdrawn");
    Ok(StatusCode::NO_CONTENT)
}

// ---------- GET /api/hashes/{case_id}/deliveries ----------

/// What happened to this case's webhooks so far: queued, each try, delivered.
/// Case IDs are random UUIDs and the history holds no fingerprint or key,
/// so knowing the case ID is enough to read it. Kept for 24 hours.
pub async fn deliveries(
    State(state): State<AppState>,
    Path(case_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let deliveries = state.queue.delivery_log(case_id).await?;
    Ok(Json(
        json!({ "case_id": case_id, "deliveries": deliveries }),
    ))
}

// ---------- POST /api/demo/upload-check ----------

/// Most fingerprints one demo request may check.
const UPLOAD_CHECK_LIMIT: usize = 10;

#[derive(Deserialize)]
pub struct UploadCheck {
    hashes: Vec<String>,
}

/// "If someone uploaded pictures with these fingerprints to the platform, would they be blocked?"
/// Each is passed on to the mock platform's `/uploads/check`; only fingerprints are sent.
/// Several at once, so the demo's six copies count as one request against the rate limit.
pub async fn demo_upload_check(
    State(state): State<AppState>,
    Json(body): Json<UploadCheck>,
) -> Result<Json<Value>, ApiError> {
    if body.hashes.is_empty() || body.hashes.len() > UPLOAD_CHECK_LIMIT {
        return Err(ApiError::BadRequest(format!(
            "send between 1 and {UPLOAD_CHECK_LIMIT} hashes"
        )));
    }
    let hashes = body
        .hashes
        .iter()
        .map(|h| normalize_hash(h))
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::BadRequest)?;
    let Some(base) = &state.demo.platform_url else {
        return Err(ApiError::Unavailable(
            "the demo platform is not connected (set PLATFORM_URL)".into(),
        ));
    };
    let unavailable = |e: reqwest::Error| {
        tracing::warn!(error = %e, "mock platform did not answer");
        ApiError::Unavailable("the demo platform is not answering, try again in a moment".into())
    };
    let mut results = Vec::with_capacity(hashes.len());
    for hash in hashes {
        let answer: Value = state
            .demo
            .http
            .post(format!("{base}/uploads/check"))
            .json(&json!({ "hash": hash }))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(unavailable)?
            .json()
            .await
            .map_err(unavailable)?;
        results.push(answer);
    }
    Ok(Json(json!({ "results": results })))
}

// ---------- GET /internal/active-hashes ----------

#[derive(Serialize, sqlx::FromRow)]
pub struct ActiveCase {
    case_id: Uuid,
    hash: String,
    created_at: DateTime<Utc>,
}

/// Every case that is currently protected. Only for the mock platform, which calls
/// it at start-up to rebuild its in-memory blocklist. Needs `authorization: Bearer <INTERNAL_TOKEN>`;
/// answers 404 when the token is wrong or not configured, so the endpoint can't be found by probing.
pub async fn active_hashes(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ActiveCase>>, ApiError> {
    let given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let allowed = match &state.demo.internal_token {
        // Compare fingerprints of the two tokens, so the time taken doesn't hint at how much matched.
        Some(token) => sha256_hex(given) == sha256_hex(token),
        None => false,
    };
    if !allowed {
        return Err(ApiError::NotFound("not found".into()));
    }
    let cases: Vec<ActiveCase> = sqlx::query_as(
        "SELECT case_id, hash_hex AS hash, created_at FROM hashes ORDER BY created_at",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(cases))
}

// ---------- small helpers ----------

/// Start a case's delivery history with "queued". Only for display, so a failure is just logged.
async fn note_queued(state: &AppState, case_id: Uuid, event: Event) {
    let entry = DeliveryLogEntry::new(event, Stage::Queued, 0);
    if let Err(e) = state.queue.log_delivery(case_id, &entry).await {
        tracing::warn!(%case_id, error = %e, "could not record delivery history");
    }
}

/// 32 random bytes from the OS's secure random source, as 64 hex characters.
fn new_secret_key() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// We store only this fingerprint of the secret key, like a password hash.
fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}
