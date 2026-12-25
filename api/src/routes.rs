//! The HTTP endpoints (also called "handlers").

use axum::{
    Json,
    extract::State,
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
use utoipa::ToSchema;
use uuid::Uuid;

use crate::cases::{self, CaseStatus};
use crate::client_ip::ClientIp;
use crate::error::{ApiError, ErrorBody};
use crate::extract::{Json as Body, Path};
use crate::{AppState, audit, queue_platform_event};

/// How many matches a search returns at most.
const SEARCH_LIMIT: i64 = 10;

// ---------- GET /health ----------

#[derive(Serialize, ToSchema)]
#[schema(example = json!({ "status": "ok", "database": "ok", "redis": "ok" }))]
pub struct Health {
    status: &'static str,
    database: &'static str,
    redis: &'static str,
}

/// "Are you alive?" Also checks the database and Redis answer.
#[utoipa::path(
    get,
    path = "/health",
    tag = "service",
    responses(
        (status = 200, description = "The server, database and Redis are up", body = Health),
        (status = 500, description = "The database is not answering", body = ErrorBody),
        (status = 503, description = "Redis is not answering", body = ErrorBody),
    )
)]
pub async fn health(State(state): State<AppState>) -> Result<Json<Health>, ApiError> {
    sqlx::query("SELECT 1").execute(&state.pool).await?;
    state.queue.ping().await?;
    Ok(Json(Health {
        status: "ok",
        database: "ok",
        redis: "ok",
    }))
}

// ---------- POST /api/hashes ----------

#[derive(Deserialize, ToSchema)]
pub struct SubmitHash {
    /// A 256-bit perceptual hash as 64 hex characters (any case).
    #[schema(example = "f8f8f0cee0f4a84f06370a32038f67f0b36e2ed596623e1d33e6339c4e9c9b22")]
    hash: String,
}

#[derive(Serialize, ToSchema)]
pub struct Submitted {
    case_id: Uuid,
    /// Shown once. The user needs it to withdraw the case later.
    secret_key: String,
    created_at: DateTime<Utc>,
}

/// Save a fingerprint as a sandbox (demo) case and queue a `hash.added` webhook for
/// the demo platform. Returns a case ID plus a secret key.
///
/// Sandbox cases skip review on purpose: they only ever reach sandbox platforms and
/// expire after `CASE_TTL_HOURS`. Real reports go through `POST /api/cases`.
#[utoipa::path(
    post,
    path = "/api/hashes",
    tag = "sandbox",
    request_body = SubmitHash,
    responses(
        (status = 201, description = "Saved. The secret key is shown only this once", body = Submitted),
        (status = 400, description = "Not a 64-character hex hash", body = ErrorBody),
        (status = 503, description = "The platform notification could not be queued; nothing was saved", body = ErrorBody),
    )
)]
pub async fn submit_hash(
    State(state): State<AppState>,
    ip: ClientIp,
    Body(body): Body<SubmitHash>,
) -> Result<(StatusCode, Json<Submitted>), ApiError> {
    let hash = normalize_hash(&body.hash).map_err(ApiError::BadRequest)?;

    let case_id = Uuid::new_v4();
    let secret_key = new_secret_key();

    // A transaction: the rows are only really saved at `commit()`. If queueing the
    // job fails first, the transaction is dropped and the inserts are undone, so we
    // never keep a case the platform was never told about.
    let mut tx = state.pool.begin().await?;
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        r#"
        INSERT INTO cases (id, kind, status, secret_hash, expires_at)
        VALUES ($1, 'sandbox', 'approved', $2, now() + make_interval(hours => $3))
        RETURNING created_at
        "#,
    )
    .bind(case_id)
    .bind(sha256_hex(&secret_key))
    .bind(state.cases.sandbox_ttl_hours.map(|h| h as i32))
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO hashes (case_id, hash_hex, hash_bits) VALUES ($1, $2, ('x' || $2)::bit(256))",
    )
    .bind(case_id)
    .bind(&hash)
    .execute(&mut *tx)
    .await?;
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.created",
        Some(case_id),
        json!({ "kind": "sandbox", "status": "approved", "hashes": 1 }),
    )
    .await?;

    // Written before the job, so "queued" always comes first in the history.
    note_queued(&state, case_id, Event::HashAdded).await;
    state
        .queue
        .push(&Job::new(Event::HashAdded, case_id, &hash))
        .await?;
    tx.commit().await?;

    tracing::info!(%case_id, "new sandbox case submitted");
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

#[derive(Deserialize, ToSchema)]
pub struct SearchQuery {
    /// A 256-bit perceptual hash as 64 hex characters.
    #[schema(example = "f8f8f0cee0f4a84f06370a32038f67f0b36e2ed596623e1d33e6339c4e9c9b22")]
    hash: String,
    /// How many of the 256 bits may differ and still count as a match (0 to 128, default 31).
    #[schema(minimum = 0, maximum = 128, example = 31)]
    max_distance: Option<i32>,
}

#[derive(Serialize, sqlx::FromRow, ToSchema)]
pub struct Match {
    case_id: Uuid,
    /// Hamming distance: how many bits differ.
    distance: i32,
}

#[derive(Serialize, ToSchema)]
pub struct SearchResult {
    matched: bool,
    max_distance: i32,
    matches: Vec<Match>,
}

/// "Have we seen this?" Finds sandbox (demo) hashes that are the same or almost the same.
/// Intake cases are never searched here: that would tell anyone who has a picture
/// whether it was reported.
#[utoipa::path(
    post,
    path = "/api/hashes/search",
    tag = "sandbox",
    request_body = SearchQuery,
    responses(
        (status = 200, description = "The closest sandbox cases (at most 10), nearest first", body = SearchResult),
        (status = 400, description = "Bad hash or max_distance", body = ErrorBody),
    )
)]
pub async fn search_hash(
    State(state): State<AppState>,
    Body(body): Body<SearchQuery>,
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
            SELECT h.case_id,
                   bit_count(h.hash_bits # ('x' || $1)::bit(256))::int4 AS distance
            FROM hashes h
            JOIN cases c ON c.id = h.case_id
            -- Only live demo cases. Real reports must never be findable by the public.
            WHERE c.kind = 'sandbox' AND c.status = 'approved'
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

/// Withdraw a sandbox case and queue a `hash.removed` webhook.
/// Needs the secret key in the `x-secret-key` header. The case is kept, marked `withdrawn`.
#[utoipa::path(
    delete,
    path = "/api/hashes/{case_id}",
    tag = "sandbox",
    params(("case_id" = Uuid, Path, description = "The case ID returned when the hash was saved")),
    security(("secret_key" = [])),
    responses(
        (status = 204, description = "Withdrawn; a `hash.removed` webhook is queued"),
        (status = 400, description = "Missing `x-secret-key` header or malformed case ID", body = ErrorBody),
        (status = 404, description = "No such active case, or wrong secret key (same answer)", body = ErrorBody),
        (status = 503, description = "The platform notification could not be queued; nothing changed", body = ErrorBody),
    )
)]
pub async fn withdraw_hash(
    State(state): State<AppState>,
    Path(case_id): Path<Uuid>,
    ip: ClientIp,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let key = headers
        .get("x-secret-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::BadRequest("missing x-secret-key header".into()))?;

    // Same idea as submit: the change only sticks if the job was queued.
    let mut tx = state.pool.begin().await?;
    let found: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id FROM cases
        WHERE id = $1 AND kind = 'sandbox' AND status = 'approved' AND secret_hash = $2
        "#,
    )
    .bind(case_id)
    .bind(sha256_hex(key))
    .fetch_optional(&mut *tx)
    .await?;
    if found.is_none() {
        // Same answer for "no such case", "already withdrawn" and "wrong key",
        // so nobody can probe for valid IDs.
        return Err(ApiError::NotFound(
            "case not found or wrong secret key".into(),
        ));
    }
    let moved = cases::transition(
        &mut tx,
        case_id,
        Some(CaseStatus::Approved),
        CaseStatus::Withdrawn,
        &ip.victim(&state),
    )
    .await?;
    queue_platform_event(&state, case_id, &moved).await?;
    tx.commit().await?;

    tracing::info!(%case_id, "sandbox case withdrawn");
    Ok(StatusCode::NO_CONTENT)
}

// ---------- GET /api/hashes/{case_id}/deliveries ----------

/// What happened to this case's webhooks so far: queued, each try, delivered.
/// Case IDs are random UUIDs and the history holds no fingerprint or key,
/// so knowing the case ID is enough to read it. Kept for 24 hours.
#[utoipa::path(
    get,
    path = "/api/hashes/{case_id}/deliveries",
    tag = "sandbox",
    params(("case_id" = Uuid, Path, description = "The sandbox case ID")),
    responses(
        (status = 200, description = "Oldest first; empty for an unknown case", body = Deliveries),
        (status = 400, description = "Malformed case ID", body = ErrorBody),
        (status = 503, description = "Redis is not answering", body = ErrorBody),
    )
)]
pub async fn deliveries(
    State(state): State<AppState>,
    Path(case_id): Path<Uuid>,
) -> Result<Json<Deliveries>, ApiError> {
    let deliveries = state.queue.delivery_log(case_id).await?;
    Ok(Json(Deliveries {
        case_id,
        deliveries,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct Deliveries {
    case_id: Uuid,
    #[schema(value_type = Vec<crate::openapi::DeliveryEntry>)]
    deliveries: Vec<DeliveryLogEntry>,
}

// ---------- POST /api/demo/upload-check ----------

/// Most fingerprints one demo request may check.
const UPLOAD_CHECK_LIMIT: usize = 10;

#[derive(Deserialize, ToSchema)]
pub struct UploadCheck {
    /// 1 to 10 hashes, 64 hex characters each.
    #[schema(min_items = 1, max_items = 10)]
    hashes: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct UploadCheckResults {
    /// One per hash sent, in the same order, as the platform answered.
    #[schema(value_type = Vec<crate::openapi::UploadVerdict>)]
    results: Vec<Value>,
}

/// "If someone uploaded pictures with these fingerprints to the platform, would they be blocked?"
/// Each is passed on to the mock platform's `/uploads/check`; only fingerprints are sent.
/// A match with a real (intake) case is answered as not blocked: this endpoint is public, and
/// would otherwise tell anyone who has a picture whether it was reported.
/// Several at once, so the demo's six copies count as one request against the rate limit.
#[utoipa::path(
    post,
    path = "/api/demo/upload-check",
    tag = "sandbox",
    request_body = UploadCheck,
    responses(
        (status = 200, description = "The mock platform's verdict for each hash", body = UploadCheckResults),
        (status = 400, description = "No hashes, more than 10, or a bad hash", body = ErrorBody),
        (status = 503, description = "The demo platform is not connected or not answering", body = ErrorBody),
    )
)]
pub async fn demo_upload_check(
    State(state): State<AppState>,
    Body(body): Body<UploadCheck>,
) -> Result<Json<UploadCheckResults>, ApiError> {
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
        let mut answer: Value = state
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
        hide_intake_match(&state, &mut answer).await?;
        results.push(answer);
    }
    Ok(Json(UploadCheckResults { results }))
}

// ---------- GET /internal/active-hashes ----------

#[derive(Serialize, sqlx::FromRow)]
pub struct ActiveCase {
    case_id: Uuid,
    hash: String,
    created_at: DateTime<Utc>,
}

/// Every sandbox case that is currently protected. Only for the mock platform (a sandbox
/// platform: live platforms get their own list in a later milestone), which calls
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
        r#"
        SELECT h.case_id, h.hash_hex AS hash, h.created_at
        FROM hashes h
        JOIN cases c ON c.id = h.case_id
        WHERE c.kind = 'sandbox' AND c.status = 'approved'
        ORDER BY h.created_at
        "#,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(cases))
}

// ---------- small helpers ----------

/// Turn a verdict that points at an intake case into "not blocked".
async fn hide_intake_match(state: &AppState, answer: &mut Value) -> Result<(), ApiError> {
    let Some(case_id) = answer["case_id"]
        .as_str()
        .and_then(|id| id.parse::<Uuid>().ok())
    else {
        return Ok(());
    };
    let intake: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM cases WHERE id = $1 AND kind = 'intake')")
            .bind(case_id)
            .fetch_one(&state.pool)
            .await?;
    if intake {
        answer["blocked"] = json!(false);
        answer["case_id"] = Value::Null;
        answer["distance"] = Value::Null;
    }
    Ok(())
}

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
