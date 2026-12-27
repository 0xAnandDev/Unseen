//! The review queue: a person looks at each intake case before any platform hears of it.
//!
//! - `GET /api/review/cases` lists cases: the waiting ones by priority band (see
//!   [`TriageBand`]) or longest waiting first, decided ones oldest first.
//! - `GET /api/review/cases/{case_number}` shows one, with its fingerprints and the parts
//!   of the complaint a decision needs. Each look is written to the audit log.
//! - `POST /api/review/cases/{case_number}/decision` approves or rejects it, once.
//!
//! Reviewers only see cases the person has sent for review and not withdrawn since
//! ([`REVIEWABLE`]). There is no image to show: Unseen never has one. A case that may show
//! someone under 18 can only be rejected.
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
use chrono::{DateTime, TimeDelta, Utc};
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
/// A case that has waited longer than this moves up to the second band, so that a steady
/// stream of urgent cases can't keep the others waiting forever.
pub const LONG_WAIT: TimeDelta = TimeDelta::hours(48);
/// How long an approval waits for Redis to show it is up.
const REDIS_CHECK: Duration = Duration::from_secs(3);
/// Longest `reason`, in characters.
pub const MAX_REASON: usize = 1000;

/// Why a case was rejected. Unlike the reviewer's own `reason`, the person sees this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[sqlx(type_name = "rejection_code", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum RejectionCode {
    /// Someone shown was, or may have been, under 18. The person is shown services for that.
    PossibleMinor,
    /// The person isn't the one shown, or authorised to act for them.
    NotAuthorized,
    /// What is described isn't an intimate image.
    NotIntimate,
    /// The answers and details are too few, or contradict each other.
    Unclear,
    /// Not a good-faith report.
    Misuse,
    Other,
}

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

/// How urgent a waiting case is, most urgent first. Worked out when the queue is loaded,
/// from the person's own answers and how long they have waited; never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TriageBand {
    /// The age answer isn't a clear "18 or older" (only in cases opened with `2026-12-v1`).
    PossibleMinor,
    /// Someone is making threats, or the case has waited more than 48 hours.
    ActiveThreat,
    /// The images have been shared.
    AlreadyShared,
    Other,
}

impl TriageBand {
    /// The numbers the queue's SQL gives the bands.
    fn from_number(n: i16) -> TriageBand {
        match n {
            1 => TriageBand::PossibleMinor,
            2 => TriageBand::ActiveThreat,
            3 => TriageBand::AlreadyShared,
            _ => TriageBand::Other,
        }
    }
}

/// What put a case in its band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TriageReason {
    /// The person said someone shown was under 18.
    #[serde(rename = "under_18")]
    Under18,
    /// The person wasn't sure everyone shown was 18 or older.
    AgeNotSure,
    ActiveThreat,
    #[serde(rename = "waiting_over_48_hours")]
    WaitingOver48Hours,
    AlreadyShared,
}

#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Triage {
    pub band: TriageBand,
    /// Everything that puts the case in this band. Empty for `other`.
    pub reasons: Vec<TriageReason>,
}

impl Triage {
    fn new(band: TriageBand, case: &QueuedCase, long_wait_before: DateTime<Utc>) -> Triage {
        let mut reasons = Vec::new();
        match band {
            TriageBand::PossibleMinor => {
                reasons.push(match case.attestation.is_over_18_when_taken {
                    Some(_) => TriageReason::Under18,
                    None => TriageReason::AgeNotSure,
                });
            }
            TriageBand::ActiveThreat => {
                if case.attestation.active_threat == Some(true) {
                    reasons.push(TriageReason::ActiveThreat);
                }
                if case.status_changed_at < long_wait_before {
                    reasons.push(TriageReason::WaitingOver48Hours);
                }
            }
            TriageBand::AlreadyShared => reasons.push(TriageReason::AlreadyShared),
            TriageBand::Other => {}
        }
        Triage { band, reasons }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum QueueSort {
    /// By band, and longest waiting first within a band. Only for `pending_review`.
    Triage,
    /// Longest waiting first, whatever the band.
    Oldest,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QueueQuery {
    /// `pending_review` (the default), `approved` or `rejected`.
    #[param(inline = false, example = "pending_review")]
    pub status: Option<CaseStatus>,
    /// `triage` (the default for `pending_review`) or `oldest` (the only order for decided cases).
    #[param(inline = false, example = "triage")]
    pub sort: Option<QueueSort>,
    /// Cases per page, 1 to 100. Default 25.
    #[param(minimum = 1, maximum = 100, example = 25)]
    pub limit: Option<i64>,
    /// `next_cursor` from the page before, with the same `sort` and `status`.
    pub cursor: Option<String>,
}

/// One page of the queue.
#[derive(Serialize, ToSchema)]
pub struct ReviewQueue {
    /// In the order asked for.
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
    /// How urgent it is, and why. `null` once the case is decided.
    #[sqlx(skip)]
    pub triage: Option<Triage>,
    #[sqlx(flatten)]
    pub attestation: AttestationRecord,
    /// Its band's number, 1 to 4.
    #[serde(skip)]
    band: i16,
}

/// Where a page ended. The case number breaks ties, and the time is kept in the cursor
/// because a case that gets decided meanwhile changes its own.
///
/// - `oldest`: `<microseconds>.<case number>`
/// - `triage`: `<loaded at>.<band>.<microseconds>.<case number>`. Every page is worked out
///   as of the moment the first one was loaded. So a case can't change band between two
///   pages, and one sent for review since then waits for the next refresh instead of
///   appearing in some bands and not in others.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cursor {
    /// Only for `triage`: when the first page was loaded, and the last case's band.
    triage: Option<(DateTime<Utc>, i16)>,
    waiting_since: DateTime<Utc>,
    case_number: String,
}

impl Cursor {
    fn encode(&self) -> String {
        let end = format!(
            "{}.{}",
            self.waiting_since.timestamp_micros(),
            self.case_number
        );
        match self.triage {
            Some((loaded_at, band)) => format!("{}.{band}.{end}", loaded_at.timestamp_micros()),
            None => end,
        }
    }

    /// `None` for junk, and for a cursor of the other sort.
    fn parse(cursor: &str, sort: QueueSort) -> Option<Cursor> {
        let parts: Vec<&str> = cursor.split('.').collect();
        let (triage, micros, number) = match (sort, parts.as_slice()) {
            (QueueSort::Oldest, [micros, number]) => (None, micros, number),
            (QueueSort::Triage, [loaded_at, band, micros, number]) => {
                let band = band.parse().ok().filter(|b| (1..=4).contains(b))?;
                (Some((parse_micros(loaded_at)?, band)), micros, number)
            }
            _ => return None,
        };
        Some(Cursor {
            triage,
            waiting_since: parse_micros(micros)?,
            case_number: credentials::normalize_case_number(number)?,
        })
    }
}

/// Microseconds since 1970, up to the year 2100: Postgres can't hold every time chrono can.
fn parse_micros(s: &str) -> Option<DateTime<Utc>> {
    let micros: i64 = s.parse().ok()?;
    (0..4_102_444_800_000_000)
        .contains(&micros)
        .then(|| DateTime::from_timestamp_micros(micros))?
}

/// Cases waiting for review, most urgent first.
///
/// Possible minors come first, then active threats and cases waiting more than 48 hours,
/// then images already shared, then the rest. Within a band, longest waiting first.
/// `sort=oldest` ignores the bands. `status` also lists decided cases.
#[utoipa::path(
    get,
    path = "/api/review/cases",
    tag = "review",
    security(("reviewer_session" = ["review:read"])),
    params(QueueQuery),
    responses(
        (status = 200, description = "One page of cases", body = ReviewQueue,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 400, description = "Another `status`, a `limit` outside 1 to 100, `sort=triage` for decided cases, or a `cursor` that is bad or from another `sort`", body = ErrorBody),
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
    let waiting = status == CaseStatus::PendingReview;
    let sort = match query.sort {
        Some(QueueSort::Triage) if !waiting => {
            return Err(ApiError::BadRequest(
                "sort=triage is only for status=pending_review".into(),
            ));
        }
        Some(sort) => sort,
        None if waiting => QueueSort::Triage,
        None => QueueSort::Oldest,
    };
    let after = match query.cursor.as_deref() {
        None => None,
        Some(c) => Some(
            Cursor::parse(c, sort)
                .ok_or_else(|| ApiError::BadRequest("cursor is not a next_cursor value".into()))?,
        ),
    };

    // By the database's clock, which also set the times it is compared with.
    let loaded_at = match after.as_ref().and_then(|c| c.triage) {
        Some((loaded_at, _)) => loaded_at,
        None => {
            sqlx::query_scalar("SELECT now()")
                .fetch_one(&state.pool)
                .await?
        }
    };
    let long_wait_before = loaded_at - LONG_WAIT;
    let triage = sort == QueueSort::Triage;

    // `$3` turns the bands off: then every case sorts as if it were in the same one.
    // One more than asked for, to know whether there is a next page.
    let mut cases: Vec<QueuedCase> = sqlx::query_as(
        r#"
        SELECT * FROM (
            SELECT c.case_number, c.status, c.created_at, c.status_changed_at,
                   (SELECT count(*) FROM hashes h WHERE h.case_id = c.id) AS hash_count,
                   EXISTS (SELECT 1 FROM case_complaints x WHERE x.case_id = c.id) AS has_complaint,
                   a.attestation_version, a.is_depicted_or_authorized, a.is_over_18_when_taken,
                   a.content_is_intimate, a.shared_without_consent, a.active_threat, a.good_faith,
                   a.attested_at,
                   CASE WHEN a.is_over_18_when_taken IS NOT TRUE THEN 1
                        WHEN a.active_threat IS TRUE OR c.status_changed_at < $2 THEN 2
                        WHEN a.shared_without_consent THEN 3
                        ELSE 4
                   END::smallint AS band
            FROM cases c
            JOIN case_attestations a ON a.case_id = c.id
            WHERE c.kind = 'intake' AND c.status = $1
        ) q
        WHERE (NOT $3 OR status_changed_at <= $4)
          AND ($6::timestamptz IS NULL
               OR (CASE WHEN $3 THEN band ELSE 0 END, status_changed_at, case_number) > ($5, $6, $7))
        ORDER BY CASE WHEN $3 THEN band ELSE 0 END, status_changed_at, case_number
        LIMIT $8
        "#,
    )
    .bind(status)
    .bind(long_wait_before)
    .bind(triage)
    .bind(loaded_at)
    .bind(after.as_ref().and_then(|c| c.triage).map_or(0, |t| t.1))
    .bind(after.as_ref().map(|c| c.waiting_since))
    .bind(after.as_ref().map(|c| c.case_number.as_str()))
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let more = cases.len() as i64 > limit;
    cases.truncate(limit as usize);
    if waiting {
        for case in &mut cases {
            let band = TriageBand::from_number(case.band);
            case.triage = Some(Triage::new(band, case, long_wait_before));
        }
    }
    let next_cursor = cases.last().filter(|_| more).map(|last| {
        Cursor {
            triage: triage.then_some((loaded_at, last.band)),
            waiting_since: last.status_changed_at,
            case_number: last.case_number.clone(),
        }
        .encode()
    });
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
    /// Why it was rejected, as the person is told. `null` for approvals, and for rejections
    /// from before these codes.
    pub rejection_code: Option<RejectionCode>,
    /// The reviewer's own words. The person doesn't see them.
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
    rejection_code: Option<RejectionCode>,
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
               c.reviewed_by, c.reviewed_at, c.review_reason, c.rejection_code,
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
            rejection_code: row.rejection_code,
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
    /// Why the case is rejected. The person is shown what it means. Left out, it is `other`.
    /// Not allowed when approving.
    pub rejection_code: Option<RejectionCode>,
    /// The reviewer's own words, never shown to the person. Required to reject with `other`,
    /// otherwise optional. Stored readable next to the case (unlike the complaint, which is
    /// encrypted), so keep personal details out of it.
    #[schema(
        max_length = 1000,
        example = "The attestation and the complaint contradict each other"
    )]
    pub reason: Option<String>,
}

impl DecisionRequest {
    /// The rejection code, `None` for an approval.
    fn checked_code(&self) -> Result<Option<RejectionCode>, ApiError> {
        match self.decision {
            Decision::Reject => Ok(Some(self.rejection_code.unwrap_or(RejectionCode::Other))),
            Decision::Approve if self.rejection_code.is_some() => Err(ApiError::Unprocessable(
                "an approval has no rejection_code".into(),
            )),
            Decision::Approve => Ok(None),
        }
    }

    /// The reason, trimmed; blank counts as none.
    fn checked_reason(&self) -> Result<Option<&str>, ApiError> {
        let reason = self
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        if self.checked_code()? == Some(RejectionCode::Other) && reason.is_none() {
            return Err(ApiError::Unprocessable(
                "a rejection needs a rejection_code other than \"other\", or a reason".into(),
            ));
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
///
/// A case whose age answer isn't a clear "18 or older" can't be approved.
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
        (status = 422, description = "Approving a case that may show someone under 18, a rejection with neither a `reason` nor a `rejection_code`, a `reason` over 1000 characters, or the body has the wrong shape", body = ErrorBody),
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
    let rejection_code = body.checked_code()?;
    let reason = body.checked_reason()?;
    let number = credentials::normalize_case_number(&case_number).ok_or_else(no_such_case)?;
    if body.decision == Decision::Approve {
        // Before anything is locked: waiting for a dead Redis while holding the audit log's
        // lock would stall every other request that writes to it.
        state.queue.ping_within(REDIS_CHECK).await?;
    }

    let mut tx = state.pool.begin().await?;
    let case: Option<(Uuid, bool)> = sqlx::query_as(
        r#"
        SELECT c.id, a.is_over_18_when_taken IS NOT TRUE
        FROM cases c
        LEFT JOIN case_attestations a ON a.case_id = c.id
        WHERE c.case_number = $1 AND c.kind = 'intake'
        "#,
    )
    .bind(&number)
    .fetch_optional(&mut *tx)
    .await?;
    let (case_id, possible_minor) = case.ok_or_else(no_such_case)?;
    // Writes the audit row too, with the reviewer as the actor.
    let moved = cases::transition(
        &mut tx,
        case_id,
        Some(CaseStatus::PendingReview),
        body.decision.status(),
        &ip.reviewer(&state, &session.reviewer_id),
    )
    .await?;
    // After the move, so that a case that isn't waiting gets its 409. Nothing is committed.
    if possible_minor && body.decision == Decision::Approve {
        return Err(ApiError::Unprocessable(
            "this case may show someone under 18, so it can't be approved: reject it with \
             rejection_code possible_minor"
                .into(),
        ));
    }
    sqlx::query(
        r#"
        UPDATE cases
        SET reviewed_by = $2, reviewed_at = $3, review_reason = $4, rejection_code = $5
        WHERE id = $1
        "#,
    )
    .bind(case_id)
    .bind(&session.reviewer_id)
    .bind(moved.status_changed_at)
    .bind(reason)
    .bind(rejection_code)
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
            json!({ "decision": "reject", "rejection_code": "other" }),
        ] {
            assert!(request(body).unwrap().checked_reason().is_err());
        }
        let r =
            request(json!({ "decision": "reject", "rejection_code": "possible_minor" })).unwrap();
        assert_eq!(r.checked_reason().unwrap(), None, "the code says enough");
        let r = request(json!({ "decision": "reject", "reason": " not theirs " })).unwrap();
        assert_eq!(r.checked_reason().unwrap(), Some("not theirs"));
        let r = request(json!({ "decision": "approve" })).unwrap();
        assert_eq!(r.checked_reason().unwrap(), None);
    }

    #[test]
    fn only_rejections_have_a_code_and_the_old_form_counts_as_other() {
        let code = |v| request(v).unwrap().checked_code();
        assert_eq!(
            code(json!({ "decision": "reject", "reason": "x" })).unwrap(),
            Some(RejectionCode::Other)
        );
        assert_eq!(
            code(json!({ "decision": "reject", "rejection_code": "misuse" })).unwrap(),
            Some(RejectionCode::Misuse)
        );
        assert_eq!(code(json!({ "decision": "approve" })).unwrap(), None);
        assert!(code(json!({ "decision": "approve", "rejection_code": "misuse" })).is_err());
        assert!(request(json!({ "decision": "reject", "rejection_code": "nope" })).is_err());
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
        let number = "UNS-7K4Q-9M2X-ZP3D";
        let time = |micros| DateTime::from_timestamp_micros(micros).unwrap();
        let oldest = Cursor {
            triage: None,
            waiting_since: time(1_766_170_000_123_456),
            case_number: number.into(),
        };
        let triage = Cursor {
            triage: Some((time(1_766_180_000_654_321), 3)),
            ..oldest.clone()
        };
        assert_eq!(oldest.encode(), format!("1766170000123456.{number}"));
        for (cursor, sort, other) in [
            (oldest, QueueSort::Oldest, QueueSort::Triage),
            (triage, QueueSort::Triage, QueueSort::Oldest),
        ] {
            let text = cursor.encode();
            assert_eq!(Cursor::parse(&text, sort).unwrap(), cursor);
            assert_eq!(Cursor::parse(&text, other), None, "from the other sort");
        }
        for junk in [
            "",
            "1",
            "x.UNS-7K4Q-9M2X-ZP3D",
            "1.nope",
            "-1.UNS-7K4Q-9M2X-ZP3D",
            "9000000000000000000.UNS-7K4Q-9M2X-ZP3D",
            "1.0.1.UNS-7K4Q-9M2X-ZP3D",
            "1.5.1.UNS-7K4Q-9M2X-ZP3D",
            "9000000000000000000.1.1.UNS-7K4Q-9M2X-ZP3D",
            "1.1.1.1.UNS-7K4Q-9M2X-ZP3D",
        ] {
            for sort in [QueueSort::Oldest, QueueSort::Triage] {
                assert_eq!(Cursor::parse(junk, sort), None, "{junk}");
            }
        }
    }
}
