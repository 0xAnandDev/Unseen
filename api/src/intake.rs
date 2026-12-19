//! The real intake flow: a person opens a case, confirms the attestation, and sends it
//! for review. Nothing is sent to any platform until a reviewer approves it (Milestone 5).
//!
//! The person gets a case number and a recovery PIN, shown once. Until case sessions
//! arrive (Milestone 3), the case number goes in the path and the PIN in the
//! `x-recovery-pin` header.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use unseen_common::hash::normalize_hash;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::cases::{self, CaseStatus, credentials};
use crate::client_ip::ClientIp;
use crate::error::{ApiError, ErrorBody};
use crate::extract::{Json as Body, Path};
use crate::{AppState, audit, queue_platform_event};

/// Header carrying the recovery PIN.
pub const PIN_HEADER: &str = "x-recovery-pin";

/// Attestation wordings the API accepts. The website shows the text for one of these
/// and sends its version back, so we know exactly what the person agreed to.
pub const ATTESTATION_VERSIONS: &[&str] = &["2026-12-v1"];

/// Most fingerprints one case may hold.
pub const MAX_HASHES_PER_CASE: usize = 10;

/// Same answer for every way a lookup can fail, so case numbers can't be probed.
const NOT_FOUND: &str = "case not found or wrong recovery PIN";

/// What the person confirms when opening a case. `is_depicted_or_authorized`,
/// `content_is_intimate` and `good_faith` must be `true`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct Attestation {
    /// The wording the person was shown. Currently only `2026-12-v1`.
    #[schema(example = "2026-12-v1")]
    pub version: String,
    /// I am the person shown, or authorised to act for them.
    pub is_depicted_or_authorized: bool,
    /// `None` = not sure.
    pub is_over_18_when_taken: Option<bool>,
    pub content_is_intimate: bool,
    /// `false` = threatened, not (yet) shared.
    pub shared_without_consent: bool,
    /// I am reporting in good faith and the information is true.
    pub good_faith: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct NewCase {
    pub attestation: Attestation,
    /// 1 to 10 hashes, 64 hex characters each. Duplicates are stored once.
    #[schema(min_items = 1, max_items = 10)]
    pub hashes: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CreatedCase {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    /// Shown once. Needed for everything the person does with the case later.
    #[schema(example = "8F3K-Q2MZ-7TND-W1XA")]
    pub recovery_pin: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct CaseView {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub status_changed_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

// ---------- POST /api/cases ----------

/// Open an intake case. Stores the attestation and fingerprints, queues nothing.
#[utoipa::path(
    post,
    path = "/api/cases",
    tag = "cases",
    request_body = NewCase,
    responses(
        (status = 201, description = "Opened as `submitted`. The case number and recovery PIN are shown only this once", body = CreatedCase),
        (status = 400, description = "No hashes, more than 10, or a bad hash", body = ErrorBody),
        (status = 422, description = "Unknown attestation version, a required confirmation is false, or the body has the wrong shape", body = ErrorBody),
    )
)]
pub async fn create_case(
    State(state): State<AppState>,
    ip: ClientIp,
    Body(body): Body<NewCase>,
) -> Result<(StatusCode, Json<CreatedCase>), ApiError> {
    let a = &body.attestation;
    if !ATTESTATION_VERSIONS.contains(&a.version.as_str()) {
        return Err(ApiError::Unprocessable(format!(
            "unknown attestation version, expected one of: {}",
            ATTESTATION_VERSIONS.join(", ")
        )));
    }
    let mut missing = Vec::new();
    if !a.is_depicted_or_authorized {
        missing.push("is_depicted_or_authorized");
    }
    if !a.content_is_intimate {
        missing.push("content_is_intimate");
    }
    if !a.good_faith {
        missing.push("good_faith");
    }
    if !missing.is_empty() {
        return Err(ApiError::Unprocessable(format!(
            "this service can only take a case when these are confirmed: {}",
            missing.join(", ")
        )));
    }

    if body.hashes.is_empty() || body.hashes.len() > MAX_HASHES_PER_CASE {
        return Err(ApiError::BadRequest(format!(
            "send between 1 and {MAX_HASHES_PER_CASE} hashes"
        )));
    }
    let mut hashes = Vec::with_capacity(body.hashes.len());
    for h in &body.hashes {
        let h = normalize_hash(h).map_err(ApiError::BadRequest)?;
        if !hashes.contains(&h) {
            hashes.push(h);
        }
    }

    let case_id = Uuid::new_v4();
    let case_number = credentials::new_case_number();
    let recovery_pin = credentials::new_recovery_pin();
    let pin_hash = {
        let pin = recovery_pin.clone();
        tokio::task::spawn_blocking(move || credentials::hash_pin(&pin))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .map_err(|e| ApiError::Internal(e.to_string()))?
    };

    let mut tx = state.pool.begin().await?;
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        r#"
        INSERT INTO cases (id, kind, status, case_number, pin_hash)
        VALUES ($1, 'intake', 'submitted', $2, $3)
        RETURNING created_at
        "#,
    )
    .bind(case_id)
    .bind(&case_number)
    .bind(&pin_hash)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        r#"
        INSERT INTO case_attestations
            (case_id, attestation_version, is_depicted_or_authorized, is_over_18_when_taken,
             content_is_intimate, shared_without_consent, good_faith)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(case_id)
    .bind(&a.version)
    .bind(a.is_depicted_or_authorized)
    .bind(a.is_over_18_when_taken)
    .bind(a.content_is_intimate)
    .bind(a.shared_without_consent)
    .bind(a.good_faith)
    .execute(&mut *tx)
    .await?;
    for h in &hashes {
        sqlx::query(
            "INSERT INTO hashes (case_id, hash_hex, hash_bits) VALUES ($1, $2, ('x' || $2)::bit(256))",
        )
        .bind(case_id)
        .bind(h)
        .execute(&mut *tx)
        .await?;
    }
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.created",
        Some(case_id),
        json!({
            "kind": "intake",
            "status": "submitted",
            "hashes": hashes.len(),
            "attestation_version": a.version,
        }),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%case_id, "new intake case opened");
    Ok((
        StatusCode::CREATED,
        Json(CreatedCase {
            case_id,
            case_number,
            recovery_pin,
            status: CaseStatus::Submitted,
            created_at,
        }),
    ))
}

// ---------- GET /api/cases/{case_number}/status ----------

/// The case's current status.
#[utoipa::path(
    get,
    path = "/api/cases/{case_number}/status",
    tag = "cases",
    params(("case_number" = String, Path, description = "e.g. `UNS-7K4Q-9M2X-ZP3D`; any case, dashes optional")),
    security(("recovery_pin" = [])),
    responses(
        (status = 200, description = "The case", body = CaseView),
        (status = 400, description = "Missing `x-recovery-pin` header", body = ErrorBody),
        (status = 404, description = "Unknown case number or wrong PIN (same answer)", body = ErrorBody),
    )
)]
pub async fn case_status(
    State(state): State<AppState>,
    Path(case_number): Path<String>,
    headers: HeaderMap,
) -> Result<Json<CaseView>, ApiError> {
    let case_id = authenticate(&state, &case_number, &headers).await?;
    Ok(Json(load_view(&state, case_id).await?))
}

// ---------- POST /api/cases/{case_number}/submit ----------

/// Send the case for review: `submitted -> pending_review`.
#[utoipa::path(
    post,
    path = "/api/cases/{case_number}/submit",
    tag = "cases",
    params(("case_number" = String, Path, description = "e.g. `UNS-7K4Q-9M2X-ZP3D`")),
    security(("recovery_pin" = [])),
    responses(
        (status = 200, description = "Now `pending_review`", body = CaseView),
        (status = 400, description = "Missing `x-recovery-pin` header", body = ErrorBody),
        (status = 404, description = "Unknown case number or wrong PIN (same answer)", body = ErrorBody),
        (status = 409, description = "The case is not `submitted`", body = ErrorBody),
        (status = 422, description = "The case has no attestation or no fingerprint", body = ErrorBody),
    )
)]
pub async fn submit_case(
    State(state): State<AppState>,
    Path(case_number): Path<String>,
    ip: ClientIp,
    headers: HeaderMap,
) -> Result<Json<CaseView>, ApiError> {
    let case_id = authenticate(&state, &case_number, &headers).await?;
    let mut tx = state.pool.begin().await?;
    let (attested, hashes): (bool, i64) = sqlx::query_as(
        r#"
        SELECT EXISTS (SELECT 1 FROM case_attestations WHERE case_id = $1),
               (SELECT count(*) FROM hashes WHERE case_id = $1)
        "#,
    )
    .bind(case_id)
    .fetch_one(&mut *tx)
    .await?;
    if !attested || hashes == 0 {
        return Err(ApiError::Unprocessable(
            "a case needs an attestation and at least one fingerprint before review".into(),
        ));
    }
    cases::transition(
        &mut tx,
        case_id,
        Some(CaseStatus::Submitted),
        CaseStatus::PendingReview,
        &ip.victim(&state),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%case_id, "intake case sent for review");
    Ok(Json(load_view(&state, case_id).await?))
}

// ---------- POST /api/cases/{case_number}/withdraw ----------

/// Withdraw the case from any state that isn't final. If it was approved,
/// platforms are told to unblock its fingerprints.
#[utoipa::path(
    post,
    path = "/api/cases/{case_number}/withdraw",
    tag = "cases",
    params(("case_number" = String, Path, description = "e.g. `UNS-7K4Q-9M2X-ZP3D`")),
    security(("recovery_pin" = [])),
    responses(
        (status = 200, description = "Now `withdrawn`", body = CaseView),
        (status = 400, description = "Missing `x-recovery-pin` header", body = ErrorBody),
        (status = 404, description = "Unknown case number or wrong PIN (same answer)", body = ErrorBody),
        (status = 409, description = "The case is already final", body = ErrorBody),
        (status = 503, description = "The platform notification could not be queued; nothing changed", body = ErrorBody),
    )
)]
pub async fn withdraw_case(
    State(state): State<AppState>,
    Path(case_number): Path<String>,
    ip: ClientIp,
    headers: HeaderMap,
) -> Result<Json<CaseView>, ApiError> {
    let case_id = authenticate(&state, &case_number, &headers).await?;
    let mut tx = state.pool.begin().await?;
    let moved = cases::transition(
        &mut tx,
        case_id,
        None,
        CaseStatus::Withdrawn,
        &ip.victim(&state),
    )
    .await?;
    queue_platform_event(&state, case_id, &moved).await?;
    tx.commit().await?;
    tracing::info!(%case_id, from = moved.from.as_str(), "intake case withdrawn");
    Ok(Json(load_view(&state, case_id).await?))
}

// ---------- helpers ----------

/// Check the case number and the PIN in the `x-recovery-pin` header.
/// Every failure gives the same 404 and takes about as long (one Argon2id check).
async fn authenticate(
    state: &AppState,
    case_number: &str,
    headers: &HeaderMap,
) -> Result<Uuid, ApiError> {
    let pin = headers
        .get(PIN_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::BadRequest(format!("missing {PIN_HEADER} header")))?
        .to_string();
    let found: Option<(Uuid, String)> = match credentials::normalize_case_number(case_number) {
        Some(number) => {
            sqlx::query_as(
                "SELECT id, pin_hash FROM cases WHERE case_number = $1 AND kind = 'intake'",
            )
            .bind(number)
            .fetch_optional(&state.pool)
            .await?
        }
        None => None,
    };
    let stored = found.as_ref().map(|(_, h)| h.clone());
    let ok = tokio::task::spawn_blocking(move || credentials::verify_pin(&pin, stored.as_deref()))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    match found {
        Some((id, _)) if ok => Ok(id),
        _ => Err(ApiError::NotFound(NOT_FOUND.into())),
    }
}

async fn load_view(state: &AppState, case_id: Uuid) -> Result<CaseView, ApiError> {
    Ok(sqlx::query_as(
        r#"
        SELECT id AS case_id, case_number, status, status_changed_at, created_at
        FROM cases WHERE id = $1
        "#,
    )
    .bind(case_id)
    .fetch_one(&state.pool)
    .await?)
}
