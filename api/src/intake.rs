//! The real intake flow: a person opens a case, confirms the attestation, and sends it
//! for review. Nothing is sent to any platform until a reviewer approves it (see `review.rs`).
//!
//! The person gets a case number and a recovery PIN, shown once. They trade those for
//! a 15-minute case session at `POST /api/auth/case-session` (see `auth.rs`), and use
//! it for everything under `/api/cases/me`.

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use unseen_common::hash::normalize_hash;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{CaseSessionToken, NO_STORE};
use crate::cases::{self, CaseStatus, credentials};
use crate::client_ip::ClientIp;
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::review::RejectionCode;
use crate::session::{self, CaseSession, SCOPE_READ, SCOPE_WRITE};
use crate::{AppState, audit};

/// Attestation wordings the API accepts. The website shows the text for one of these
/// and sends its version back, so we know exactly what the person agreed to.
///
/// `2027-01-v1`: everyone shown was 18 or older, and whether someone is making threats now.
/// `2026-12-v1`, which allowed "not sure" about age, is refused; cases opened with it are
/// kept and can still be read.
pub const ATTESTATION_VERSIONS: &[&str] = &["2027-01-v1"];

/// Most fingerprints one case may hold.
pub const MAX_HASHES_PER_CASE: usize = 10;

/// What the person confirms when opening a case. `is_depicted_or_authorized`,
/// `content_is_intimate` and `good_faith` must be `true`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct Attestation {
    /// The wording the person was shown. Only `2027-01-v1` is accepted.
    #[schema(example = "2027-01-v1")]
    pub version: String,
    /// I am the person shown, or authorised to act for them.
    pub is_depicted_or_authorized: bool,
    /// Must be `true`: this service takes no images of anyone who was, or may have been, under 18.
    pub is_over_18_when_taken: Option<bool>,
    pub content_is_intimate: bool,
    /// `false` = threatened, not (yet) shared.
    pub shared_without_consent: bool,
    /// Someone is threatening the person or demanding something right now. Required.
    pub active_threat: Option<bool>,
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
    /// Shown once. With the case number, signs in at `POST /api/auth/case-session`.
    #[schema(example = "8F3K-Q2MZ-7TND-W1XA")]
    pub recovery_pin: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
}

/// A case's status.
#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct CaseView {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub status_changed_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Everything the person may see about their own case.
#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct CaseDetails {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub status_changed_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    /// How many fingerprints the case holds. 0 once they were deleted, 30 days after it was
    /// withdrawn or rejected.
    pub hash_count: i64,
    /// The attestation wording they agreed to.
    #[schema(example = "2027-01-v1")]
    pub attestation_version: Option<String>,
    pub attested_at: Option<DateTime<Utc>>,
    /// When the recovery PIN was last changed; `null` if never.
    pub pin_rotated_at: Option<DateTime<Utc>>,
    /// Why a reviewer rejected the case: `null` if it isn't rejected, or was before these
    /// codes. The reviewer's own words are never sent here.
    pub rejection_code: Option<RejectionCode>,
    /// When a saved complaint or takedown tracker was last deleted, by the person or by the
    /// 30-day deletion; `null` if never.
    pub details_deleted_at: Option<DateTime<Utc>>,
    /// When the current session ends.
    #[sqlx(skip)]
    pub session_expires_at: DateTime<Utc>,
}

/// A new recovery PIN, and a session to go on with (sessions from before the change end).
#[derive(Debug, Serialize, ToSchema)]
pub struct RotatedPin {
    /// Shown once. The old PIN no longer works.
    #[schema(example = "Q7WD-2M9X-KD4T-H8RA")]
    pub recovery_pin: String,
    pub pin_rotated_at: DateTime<Utc>,
    #[serde(flatten)]
    pub session: CaseSessionToken,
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
        (status = 422, description = "Unknown attestation version, a required confirmation is false, someone shown was or may have been under 18, or the body has the wrong shape", body = ErrorBody),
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
    // Checked before the hashes are looked at. Nothing about the refused request is
    // stored or logged.
    if a.is_over_18_when_taken != Some(true) {
        return Err(ApiError::Unprocessable(
            "this service can't take images of anyone who was, or may have been, under 18: \
             use https://takeitdown.ncmec.org instead (is_over_18_when_taken must be true)"
                .into(),
        ));
    }
    if a.active_threat.is_none() {
        return Err(ApiError::Unprocessable(
            "active_threat is required, true or false".into(),
        ));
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
             content_is_intimate, shared_without_consent, active_threat, good_faith)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        "#,
    )
    .bind(case_id)
    .bind(&a.version)
    .bind(a.is_depicted_or_authorized)
    .bind(a.is_over_18_when_taken)
    .bind(a.content_is_intimate)
    .bind(a.shared_without_consent)
    .bind(a.active_threat)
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

// ---------- GET /api/cases/me ----------

/// The signed-in case: status, fingerprint count, attestation and PIN dates.
#[utoipa::path(
    get,
    path = "/api/cases/me",
    tag = "cases",
    security(("case_session" = ["case:read"])),
    responses(
        (status = 200, description = "The case", body = CaseDetails),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:read` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn my_case(
    State(state): State<AppState>,
    session: CaseSession,
) -> Result<Json<CaseDetails>, ApiError> {
    session.require(SCOPE_READ)?;
    let mut details: CaseDetails = sqlx::query_as(
        r#"
        SELECT c.id AS case_id, c.case_number, c.status, c.status_changed_at, c.created_at,
               (SELECT count(*) FROM hashes h WHERE h.case_id = c.id) AS hash_count,
               a.attestation_version, a.attested_at, c.pin_rotated_at, c.rejection_code, c.details_deleted_at
        FROM cases c
        LEFT JOIN case_attestations a ON a.case_id = c.id
        WHERE c.id = $1
        "#,
    )
    .bind(session.case_id)
    .fetch_one(&state.pool)
    .await?;
    details.session_expires_at = session.expires_at();
    Ok(Json(details))
}

// ---------- GET /api/cases/me/status ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct CaseStatusView {
    #[serde(flatten)]
    pub view: CaseView,
    /// Truthful per-partner delivery and outcome states (no internal URLs or stack traces).
    #[serde(default)]
    pub partners: Vec<crate::partners::PartnerCaseStatus>,
}

/// The signed-in case's current status and per-partner delivery states.
#[utoipa::path(
    get,
    path = "/api/cases/me/status",
    tag = "cases",
    security(("case_session" = ["case:read"])),
    responses(
        (status = 200, description = "The case", body = CaseStatusView),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:read` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn case_status(
    State(state): State<AppState>,
    session: CaseSession,
) -> Result<Json<CaseStatusView>, ApiError> {
    session.require(SCOPE_READ)?;
    let view = load_view(&state, session.case_id).await?;
    let partners = crate::partners::case_partner_statuses(&state.pool, session.case_id).await?;
    Ok(Json(CaseStatusView { view, partners }))
}

// ---------- POST /api/cases/me/submit ----------

/// Send the signed-in case for review: `submitted -> pending_review`.
#[utoipa::path(
    post,
    path = "/api/cases/me/submit",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    responses(
        (status = 200, description = "Now `pending_review`", body = CaseView),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
        (status = 409, description = "The case is not `submitted`", body = ErrorBody),
        (status = 422, description = "The case has no attestation or no fingerprint", body = ErrorBody),
    )
)]
pub async fn submit_case(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
) -> Result<Json<CaseView>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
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

// ---------- POST /api/cases/me/withdraw ----------

/// Withdraw the signed-in case from any state that isn't final. If it was approved,
/// platforms are told to unblock its fingerprints.
#[utoipa::path(
    post,
    path = "/api/cases/me/withdraw",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    responses(
        (status = 200, description = "Now `withdrawn`", body = CaseView),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
        (status = 409, description = "The case is already final", body = ErrorBody),
    )
)]
pub async fn withdraw_case(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
) -> Result<Json<CaseView>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
    let mut tx = state.pool.begin().await?;
    let moved = cases::transition(
        &mut tx,
        case_id,
        None,
        CaseStatus::Withdrawn,
        &ip.victim(&state),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%case_id, from = moved.from.as_str(), "intake case withdrawn");
    Ok(Json(load_view(&state, case_id).await?))
}

// ---------- POST /api/cases/me/pin ----------

/// Replace the recovery PIN with a new random one, shown only in this answer.
/// The old PIN stops working, every earlier session ends, and any lock or count of
/// wrong PINs is cleared. A new session comes back with it, so the person can go on.
#[utoipa::path(
    post,
    path = "/api/cases/me/pin",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    responses(
        (status = 200, description = "The new PIN (shown only this once) and a new session", body = RotatedPin,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn rotate_pin(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
) -> Result<([(HeaderName, HeaderValue); 1], Json<RotatedPin>), ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
    let recovery_pin = credentials::new_recovery_pin();
    let pin_hash = {
        let pin = recovery_pin.clone();
        tokio::task::spawn_blocking(move || credentials::hash_pin(&pin))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .map_err(|e| ApiError::Internal(e.to_string()))?
    };

    let mut tx = state.pool.begin().await?;
    // Guarded by the PIN version the session was issued for, so two rotations racing
    // with the same session can't both succeed.
    let rotated_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        r#"
        UPDATE cases
        SET pin_hash = $2, pin_rotated_at = clock_timestamp(),
            failed_pin_attempts = 0, locked_until = NULL
        WHERE id = $1 AND kind = 'intake'
          AND COALESCE((EXTRACT(EPOCH FROM pin_rotated_at) * 1000000)::int8, 0) = $3
        RETURNING pin_rotated_at
        "#,
    )
    .bind(case_id)
    .bind(&pin_hash)
    .bind(session.claims.pv)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(pin_rotated_at) = rotated_at else {
        return Err(ApiError::InvalidToken(
            "this session ended because the recovery PIN changed, sign in again".into(),
        ));
    };
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.pin_rotated",
        Some(case_id),
        json!({ "ended_session": session.claims.jti }),
    )
    .await?;
    tx.commit().await?;

    let issued = session::issue(
        &state.auth.case_jwt_key,
        case_id,
        session::pin_version(Some(pin_rotated_at)),
        Utc::now().timestamp(),
    );
    tracing::info!(%case_id, "recovery PIN rotated");
    Ok((
        NO_STORE,
        Json(RotatedPin {
            recovery_pin,
            pin_rotated_at,
            session: CaseSessionToken::from_issued(&issued),
        }),
    ))
}

// ---------- helpers ----------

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
