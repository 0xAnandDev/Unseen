//! The review queue: a person looks at each intake case before any platform hears of it.
//!
//! - `GET /api/review/cases` lists cases by status, longest waiting first.
//! - `GET /api/review/cases/{case_number}` shows one, with its fingerprints and the parts
//!   of the complaint a decision needs. Each look is written to the audit log.
//! - `POST /api/review/cases/{case_number}/decision` approves or rejects it, once.
//!
//! Reviewers only see cases the person has sent for review and not withdrawn since
//! ([`REVIEWABLE`]). There is no image to show: Unseen never has one.
//!
//! Approving queues one `hash.added` webhook per fingerprint before the decision is
//! committed. If Redis can't take them, the case stays `pending_review` and the answer is
//! `503`, so a case is never `approved` without its webhooks being queued.

use std::time::Duration;

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::NO_STORE;
use crate::cases::{self, CaseStatus, credentials};
use crate::client_ip::ClientIp;
use crate::complaint::{self, ComplaintCategory, Platform, SavedComplaint};
use crate::dossier::AttestationRecord;
use crate::error::{ApiError, ErrorBody};
use crate::extract::{Json as Body, Path, Query};
use crate::reviewer::{ReviewerSession, SCOPE_READ, SCOPE_WRITE};
use crate::{AppState, audit, queue_platform_event};

/// The statuses reviewers can see: waiting for them, or decided by them. Not `submitted`
/// (not sent for review yet) and not `withdrawn` (the person took it back).
pub const REVIEWABLE: [CaseStatus; 3] = [
    CaseStatus::PendingReview,
    CaseStatus::Approved,
    CaseStatus::Rejected,
];
pub const DEFAULT_LIMIT: i64 = 25;
pub const MAX_LIMIT: i64 = 100;
/// How long an approval waits for Redis to show it is up.
const REDIS_CHECK: Duration = Duration::from_secs(3);
/// Longest `reason`, in characters.
pub const MAX_REASON: usize = 1000;

fn check_reviewable(status: CaseStatus) -> Result<(), ApiError> {
    if REVIEWABLE.contains(&status) {
        return Ok(());
    }
    Err(ApiError::Conflict(format!(
        "the case is {}, so it isn't open to reviewers",
        status.as_str()
    )))
}

// ---------- GET /api/review/cases ----------

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QueueQuery {
    /// `pending_review` (the default), `approved` or `rejected`.
    #[param(inline = false, example = "pending_review")]
    pub status: Option<CaseStatus>,
    /// Cases per page, 1 to 100. Default 25.
    #[param(minimum = 1, maximum = 100, example = 25)]
    pub limit: Option<i64>,
    /// `next_cursor` from the page before.
    pub cursor: Option<String>,
}

/// One page of the queue.
#[derive(Serialize, ToSchema)]
pub struct ReviewQueue {
    /// In the order they reached this status, oldest first.
    pub cases: Vec<QueuedCase>,
    /// Pass as `cursor` for the next page; `null` on the last one.
    pub next_cursor: Option<String>,
}

/// A case in the queue. Never the fingerprints, the complaint or the recovery PIN.
#[derive(Serialize, sqlx::FromRow, ToSchema)]
pub struct QueuedCase {
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
    /// For `pending_review`: when the person sent it for review.
    pub status_changed_at: DateTime<Utc>,
    /// How many fingerprints the case holds.
    pub hash_count: i64,
    /// Whether the person saved a written complaint.
    pub has_complaint: bool,
    #[sqlx(flatten)]
    pub attestation: AttestationRecord,
}

/// Where a page ended: `<microseconds>.<case number>`. The case number breaks ties, and the
/// time is kept in the cursor because a case that gets decided meanwhile changes its own.
fn cursor_after(case: &QueuedCase) -> String {
    format!(
        "{}.{}",
        case.status_changed_at.timestamp_micros(),
        case.case_number
    )
}

fn parse_cursor(cursor: &str) -> Option<(DateTime<Utc>, String)> {
    let (micros, number) = cursor.split_once('.')?;
    Some((
        DateTime::from_timestamp_micros(micros.parse().ok()?)?,
        credentials::normalize_case_number(number)?,
    ))
}

/// Cases waiting for review, longest waiting first. `status` also lists decided ones.
#[utoipa::path(
    get,
    path = "/api/review/cases",
    tag = "review",
    security(("reviewer_session" = ["review:read"])),
    params(QueueQuery),
    responses(
        (status = 200, description = "One page of cases", body = ReviewQueue,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 400, description = "Another `status`, a `limit` outside 1 to 100, or a bad `cursor`", body = ErrorBody),
        (status = 401, description = "No valid reviewer session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `review:read` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn list_cases(
    State(state): State<AppState>,
    session: ReviewerSession,
    Query(query): Query<QueueQuery>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<ReviewQueue>), ApiError> {
    session.require(SCOPE_READ)?;
    let status = query.status.unwrap_or(CaseStatus::PendingReview);
    if !REVIEWABLE.contains(&status) {
        return Err(ApiError::BadRequest(
            "status must be pending_review, approved or rejected".into(),
        ));
    }
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    let after = match query.cursor.as_deref() {
        None => None,
        Some(c) => Some(
            parse_cursor(c)
                .ok_or_else(|| ApiError::BadRequest("cursor is not a next_cursor value".into()))?,
        ),
    };
    let (after_time, after_number) = after.unzip();

    // One more than asked for, to know whether there is a next page.
    let mut cases: Vec<QueuedCase> = sqlx::query_as(
        r#"
        SELECT c.case_number, c.status, c.created_at, c.status_changed_at,
               (SELECT count(*) FROM hashes h WHERE h.case_id = c.id) AS hash_count,
               EXISTS (SELECT 1 FROM case_complaints x WHERE x.case_id = c.id) AS has_complaint,
               a.attestation_version, a.is_depicted_or_authorized, a.is_over_18_when_taken,
               a.content_is_intimate, a.shared_without_consent, a.active_threat, a.good_faith,
               a.attested_at
        FROM cases c
        JOIN case_attestations a ON a.case_id = c.id
        WHERE c.kind = 'intake' AND c.status = $1
          AND ($2::timestamptz IS NULL OR (c.status_changed_at, c.case_number) > ($2, $3))
        ORDER BY c.status_changed_at, c.case_number
        LIMIT $4
        "#,
    )
    .bind(status)
    .bind(after_time)
    .bind(after_number)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let more = cases.len() as i64 > limit;
    cases.truncate(limit as usize);
    let next_cursor = cases.last().filter(|_| more).map(cursor_after);
    Ok((NO_STORE, Json(ReviewQueue { cases, next_cursor })))
}

// ---------- GET /api/review/cases/{case_number} ----------

/// Everything a reviewer sees of one case.
#[derive(Serialize, ToSchema)]
pub struct ReviewCase {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
    pub status_changed_at: DateTime<Utc>,
    /// The PDQ fingerprints, 64 hex characters each.
    pub hashes: Vec<String>,
    pub attestation: AttestationRecord,
    /// `null` if the person didn't write one.
    pub complaint: Option<ComplaintSummary>,
    /// `null` while the case waits.
    pub review: Option<ReviewRecord>,
}

/// The parts of the complaint a decision needs, decrypted. Left out: the person's place and
/// police station, their reason for a delay, and what they wrote about the suspect.
#[derive(Serialize, ToSchema)]
pub struct ComplaintSummary {
    pub category: ComplaintCategory,
    pub sub_category: Option<String>,
    pub incident_at: DateTime<Utc>,
    pub platforms: Vec<Platform>,
    /// What happened, as the person wrote it. Plain text from the public: don't render it as HTML.
    pub narrative: String,
    /// The person wants to report without giving their name.
    pub anonymous: bool,
    /// Whether they wrote anything about who did it.
    pub has_suspect_details: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<SavedComplaint> for ComplaintSummary {
    fn from(saved: SavedComplaint) -> Self {
        let c = saved.complaint;
        ComplaintSummary {
            category: c.category,
            sub_category: c.sub_category,
            incident_at: c.incident_at,
            platforms: c.platforms,
            narrative: c.narrative,
            anonymous: c.anonymous,
            has_suspect_details: c.suspect.is_some(),
            created_at: saved.created_at,
            updated_at: saved.updated_at,
        }
    }
}

/// The decision on a case.
#[derive(Serialize, ToSchema)]
pub struct ReviewRecord {
    #[schema(example = "asha.r")]
    pub reviewed_by: String,
    pub reviewed_at: DateTime<Utc>,
    pub reason: Option<String>,
}

#[derive(sqlx::FromRow)]
struct CaseRow {
    id: Uuid,
    case_number: String,
    status: CaseStatus,
    created_at: DateTime<Utc>,
    status_changed_at: DateTime<Utc>,
    reviewed_by: Option<String>,
    reviewed_at: Option<DateTime<Utc>>,
    review_reason: Option<String>,
    #[sqlx(flatten)]
    attestation: AttestationRecord,
}

fn no_such_case() -> ApiError {
    ApiError::NotFound("no intake case with this number".into())
}

/// One case with its fingerprints, attestation, complaint summary and decision.
/// Opening it is recorded in the audit log.
#[utoipa::path(
    get,
    path = "/api/review/cases/{case_number}",
    tag = "review",
    security(("reviewer_session" = ["review:read"])),
    params(("case_number" = String, Path, description = "Any case, dashes optional", example = "UNS-7K4Q-9M2X-ZP3D")),
    responses(
        (status = 200, description = "The case", body = ReviewCase,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "No valid reviewer session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `review:read` (`insufficient_scope`)", body = ErrorBody),
        (status = 404, description = "No intake case with this number", body = ErrorBody),
        (status = 409, description = "The case hasn't been sent for review, or was withdrawn", body = ErrorBody),
    )
)]
pub async fn get_case(
    State(state): State<AppState>,
    session: ReviewerSession,
    ip: ClientIp,
    Path(case_number): Path<String>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<ReviewCase>), ApiError> {
    session.require(SCOPE_READ)?;
    let number = credentials::normalize_case_number(&case_number).ok_or_else(no_such_case)?;

    let mut tx = state.pool.begin().await?;
    // Share-locked, so the person can't withdraw between the status check and the answer.
    let row: Option<CaseRow> = sqlx::query_as(
        r#"
        SELECT c.id, c.case_number, c.status, c.created_at, c.status_changed_at,
               c.reviewed_by, c.reviewed_at, c.review_reason,
               a.attestation_version, a.is_depicted_or_authorized, a.is_over_18_when_taken,
               a.content_is_intimate, a.shared_without_consent, a.active_threat, a.good_faith,
               a.attested_at
        FROM cases c
        JOIN case_attestations a ON a.case_id = c.id
        WHERE c.case_number = $1 AND c.kind = 'intake'
        FOR SHARE OF c
        "#,
    )
    .bind(&number)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or_else(no_such_case)?;
    check_reviewable(row.status)?;

    let hashes: Vec<String> =
        sqlx::query_scalar("SELECT hash_hex FROM hashes WHERE case_id = $1 ORDER BY id")
            .bind(row.id)
            .fetch_all(&mut *tx)
            .await?;
    let complaint = match complaint::load(&mut *tx, &state.complaint_key, row.id).await {
        Ok(saved) => Some(ComplaintSummary::from(saved)),
        Err(ApiError::NotFound(_)) => None,
        Err(e) => return Err(e),
    };
    // Someone other than the person read their words: that belongs in the log.
    audit::append(
        &mut tx,
        &ip.reviewer(&state, &session.reviewer_id),
        "case.review_opened",
        Some(row.id),
        json!({ "status": row.status.as_str(), "complaint_shown": complaint.is_some() }),
    )
    .await?;
    tx.commit().await?;

    let review = match (row.reviewed_by, row.reviewed_at) {
        (Some(reviewed_by), Some(reviewed_at)) => Some(ReviewRecord {
            reviewed_by,
            reviewed_at,
            reason: row.review_reason,
        }),
        _ => None,
    };
    Ok((
        NO_STORE,
        Json(ReviewCase {
            case_id: row.id,
            case_number: row.case_number,
            status: row.status,
            created_at: row.created_at,
            status_changed_at: row.status_changed_at,
            hashes,
            attestation: row.attestation,
            complaint,
            review,
        }),
    ))
}

// ---------- POST /api/review/cases/{case_number}/decision ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Approve,
    Reject,
}

impl Decision {
    fn status(self) -> CaseStatus {
        match self {
            Decision::Approve => CaseStatus::Approved,
            Decision::Reject => CaseStatus::Rejected,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionRequest {
    pub decision: Decision,
    /// Required to reject, optional to approve. Stored readable next to the case (unlike the
    /// complaint, which is encrypted), so keep personal details out of it.
    #[schema(
        max_length = 1000,
        example = "The attestation and the complaint contradict each other"
    )]
    pub reason: Option<String>,
}

impl DecisionRequest {
    /// The reason, trimmed; blank counts as none.
    fn checked_reason(&self) -> Result<Option<&str>, ApiError> {
        let reason = self
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        if self.decision == Decision::Reject && reason.is_none() {
            return Err(ApiError::Unprocessable("a rejection needs a reason".into()));
        }
        if let Some(n) = reason
            .map(|r| r.chars().count())
            .filter(|n| *n > MAX_REASON)
        {
            return Err(ApiError::Unprocessable(format!(
                "reason is {n} characters long, the most is {MAX_REASON}"
            )));
        }
        // Postgres text can't hold a NUL.
        if reason.is_some_and(|r| r.contains('\0')) {
            return Err(ApiError::Unprocessable(
                "reason contains a character that can't be stored".into(),
            ));
        }
        Ok(reason)
    }
}

/// A decision that was made.
#[derive(Serialize, ToSchema)]
pub struct DecisionReceipt {
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    /// `approved` or `rejected`.
    pub status: CaseStatus,
    #[schema(example = "asha.r")]
    pub reviewed_by: String,
    pub reviewed_at: DateTime<Utc>,
    /// `hash.added` webhooks queued: one per fingerprint when approved, 0 when rejected.
    pub webhooks_queued: usize,
}

/// Approve or reject a case that is `pending_review`. Each case is decided once: if two
/// reviewers answer at the same time, the second gets `409`. Approving queues a `hash.added`
/// webhook for every fingerprint; rejecting queues nothing.
#[utoipa::path(
    post,
    path = "/api/review/cases/{case_number}/decision",
    tag = "review",
    security(("reviewer_session" = ["review:write"])),
    params(("case_number" = String, Path, description = "Any case, dashes optional", example = "UNS-7K4Q-9M2X-ZP3D")),
    request_body = DecisionRequest,
    responses(
        (status = 200, description = "Decided", body = DecisionReceipt),
        (status = 401, description = "No valid reviewer session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `review:write` (`insufficient_scope`)", body = ErrorBody),
        (status = 404, description = "No intake case with this number", body = ErrorBody),
        (status = 409, description = "The case is not `pending_review`: already decided, withdrawn, or not sent for review", body = ErrorBody),
        (status = 422, description = "A rejection without a `reason`, a `reason` over 1000 characters, or the body has the wrong shape", body = ErrorBody),
        (status = 503, description = "The platform notifications could not be queued; the case is still `pending_review`", body = ErrorBody),
    )
)]
pub async fn decide(
    State(state): State<AppState>,
    session: ReviewerSession,
    ip: ClientIp,
    Path(case_number): Path<String>,
    Body(body): Body<DecisionRequest>,
) -> Result<Json<DecisionReceipt>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let reason = body.checked_reason()?;
    let number = credentials::normalize_case_number(&case_number).ok_or_else(no_such_case)?;
    if body.decision == Decision::Approve {
        // Before anything is locked: waiting for a dead Redis while holding the audit log's
        // lock would stall every other request that writes to it.
        state.queue.ping_within(REDIS_CHECK).await?;
    }

    let mut tx = state.pool.begin().await?;
    let case_id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM cases WHERE case_number = $1 AND kind = 'intake'")
            .bind(&number)
            .fetch_optional(&mut *tx)
            .await?;
    let case_id = case_id.ok_or_else(no_such_case)?;
    // Writes the audit row too, with the reviewer as the actor.
    let moved = cases::transition(
        &mut tx,
        case_id,
        Some(CaseStatus::PendingReview),
        body.decision.status(),
        &ip.reviewer(&state, &session.reviewer_id),
    )
    .await?;
    sqlx::query(
        "UPDATE cases SET reviewed_by = $2, reviewed_at = $3, review_reason = $4 WHERE id = $1",
    )
    .bind(case_id)
    .bind(&session.reviewer_id)
    .bind(moved.status_changed_at)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    queue_platform_event(&state, case_id, &moved).await?;
    tx.commit().await?;

    tracing::info!(%case_id, reviewer_id = %session.reviewer_id, to = moved.to.as_str(), "case reviewed");
    Ok(Json(DecisionReceipt {
        case_number: number,
        status: moved.to,
        reviewed_by: session.reviewer_id,
        reviewed_at: moved.status_changed_at,
        webhooks_queued: moved.hashes.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(v: serde_json::Value) -> Result<DecisionRequest, serde_json::Error> {
        serde_json::from_value(v)
    }

    #[test]
    fn a_rejection_needs_a_reason_and_an_approval_does_not() {
        for body in [
            json!({ "decision": "reject" }),
            json!({ "decision": "reject", "reason": null }),
            json!({ "decision": "reject", "reason": " \n " }),
        ] {
            assert!(request(body).unwrap().checked_reason().is_err());
        }
        let r = request(json!({ "decision": "reject", "reason": " not theirs " })).unwrap();
        assert_eq!(r.checked_reason().unwrap(), Some("not theirs"));
        let r = request(json!({ "decision": "approve" })).unwrap();
        assert_eq!(r.checked_reason().unwrap(), None);
    }

    #[test]
    fn reasons_are_limited_in_characters_and_storable() {
        let r = |s: String| request(json!({ "decision": "reject", "reason": s })).unwrap();
        assert!(r("अ".repeat(1000)).checked_reason().is_ok());
        assert!(r("अ".repeat(1001)).checked_reason().is_err());
        assert!(r("a\0b".into()).checked_reason().is_err());
    }

    #[test]
    fn only_the_two_decisions_and_known_fields_are_read() {
        assert!(request(json!({ "decision": "approved" })).is_err());
        assert!(request(json!({ "reason": "x" })).is_err());
        assert!(request(json!({ "decision": "approve", "resaon": "typo" })).is_err());
        assert_eq!(Decision::Approve.status(), CaseStatus::Approved);
        assert_eq!(Decision::Reject.status(), CaseStatus::Rejected);
    }

    #[test]
    fn cursors_are_read_back_exactly_and_junk_is_refused() {
        let (t, number) = parse_cursor("1766170000123456.UNS-7K4Q-9M2X-ZP3D").unwrap();
        assert_eq!(t.timestamp_micros(), 1_766_170_000_123_456);
        assert_eq!(number, "UNS-7K4Q-9M2X-ZP3D");
        for junk in [
            "",
            "1",
            "x.UNS-7K4Q-9M2X-ZP3D",
            "1.nope",
            "99999999999999999999.UNS-7K4Q-9M2X-ZP3D",
        ] {
            assert!(parse_cursor(junk).is_none(), "{junk}");
        }
    }
}
