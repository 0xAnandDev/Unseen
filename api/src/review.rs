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
//! Approving commits one `hash.added` webhook per fingerprint together with the decision
//! (see [`crate::outbox`]), so a case is never `approved` without its webhooks, and no
//! webhook is ever sent for a decision that wasn't saved. Redis may be down meanwhile.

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
use crate::reviewer::{
    ReviewerRole, ReviewerSession, SCOPE_APPROVE_SECOND, SCOPE_AUDIT, SCOPE_READ, SCOPE_WRITE,
};
use crate::{AppState, audit};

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
    /// First approver ID when dual-control approval has started.
    pub first_approved_by_id: Option<Uuid>,
    /// First approver username when dual-control approval has started.
    pub first_approved_by: Option<String>,
    /// When the first approval was recorded.
    pub first_approved_at: Option<DateTime<Utc>>,
    /// True when the case requires a second distinct senior reviewer approval.
    pub requires_second_approval: bool,
    /// True when awaiting a second approval while still `pending_review`.
    #[sqlx(skip)]
    pub awaiting_second_approval: bool,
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
                   c.first_approved_by_id, c.first_approved_by, c.first_approved_at,
                   c.requires_second_approval,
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
            case.awaiting_second_approval = case.first_approved_by_id.is_some();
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
    /// First approver details when dual-control approval has been recorded.
    pub first_approved_by_id: Option<Uuid>,
    pub first_approved_by: Option<String>,
    pub first_approved_at: Option<DateTime<Utc>>,
    /// True when the case requires two distinct reviewers to finalize approval.
    pub requires_second_approval: bool,
    /// True when the first approval is recorded and the case awaits a second senior reviewer.
    pub awaiting_second_approval: bool,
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
    /// Immutable reviewer UUID for decisions made after individual identities were added.
    pub reviewed_by_id: Option<Uuid>,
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
    reviewed_by_id: Option<Uuid>,
    reviewed_at: Option<DateTime<Utc>>,
    review_reason: Option<String>,
    rejection_code: Option<RejectionCode>,
    first_approved_by_id: Option<Uuid>,
    first_approved_by: Option<String>,
    first_approved_at: Option<DateTime<Utc>>,
    requires_second_approval: bool,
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
    // Auditors inspect metadata and the audit log only: never decrypt complaints or show hashes.
    session.require_role(&[ReviewerRole::Reviewer, ReviewerRole::SeniorReviewer])?;
    let number = credentials::normalize_case_number(&case_number).ok_or_else(no_such_case)?;

    let mut tx = state.pool.begin().await?;
    // Share-locked, so the person can't withdraw between the status check and the answer.
    let row: Option<CaseRow> = sqlx::query_as(
        r#"
        SELECT c.id, c.case_number, c.status, c.created_at, c.status_changed_at,
               c.reviewed_by, c.reviewed_by_id, c.reviewed_at, c.review_reason, c.rejection_code,
               c.first_approved_by_id, c.first_approved_by, c.first_approved_at,
               c.requires_second_approval,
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
        &ip.reviewer(&state, &session.username),
        "case.review_opened",
        Some(row.id),
        json!({
            "reviewer_id": session.id,
            "role": session.role.as_str(),
            "status": row.status.as_str(),
            "complaint_shown": complaint.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;

    let review = match (row.reviewed_by, row.reviewed_at) {
        (Some(reviewed_by), Some(reviewed_at)) => Some(ReviewRecord {
            reviewed_by,
            reviewed_by_id: row.reviewed_by_id,
            reviewed_at,
            rejection_code: row.rejection_code,
            reason: row.review_reason,
        }),
        _ => None,
    };
    let awaiting_second_approval =
        row.status == CaseStatus::PendingReview && row.first_approved_by_id.is_some();
    let requires_second_approval = row.requires_second_approval
        || (row.attestation.active_threat == Some(true) && state.cases.two_person_active_threat);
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
            first_approved_by_id: row.first_approved_by_id,
            first_approved_by: row.first_approved_by,
            first_approved_at: row.first_approved_at,
            requires_second_approval,
            awaiting_second_approval,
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
    /// Optional on approval: require a second distinct senior reviewer to finalize.
    pub request_second_review: Option<bool>,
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

/// A decision that was made (or a first approval awaiting a second senior reviewer).
#[derive(Serialize, ToSchema)]
pub struct DecisionReceipt {
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    /// `pending_review` (awaiting second approval), `approved`, or `rejected`.
    pub status: CaseStatus,
    #[schema(example = "asha.r")]
    pub reviewed_by: String,
    pub reviewed_at: DateTime<Utc>,
    /// True when this call recorded the first approval of a dual-control case.
    pub awaiting_second_approval: bool,
    pub first_approved_by: Option<String>,
    pub first_approved_at: Option<DateTime<Utc>>,
    /// `hash.added` webhooks saved with the decision: one per fingerprint when finalized as
    /// `approved`, 0 when awaiting second approval or rejected.
    pub webhooks_queued: usize,
}

#[derive(sqlx::FromRow)]
struct DecisionCaseRow {
    id: Uuid,
    status: CaseStatus,
    possible_minor: bool,
    active_threat: Option<bool>,
    first_approved_by_id: Option<Uuid>,
    first_approved_by: Option<String>,
    first_approved_at: Option<DateTime<Utc>>,
    requires_second_approval: bool,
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

    let mut tx = state.pool.begin().await?;
    let case: Option<DecisionCaseRow> = sqlx::query_as(
        r#"
        SELECT c.id, c.status,
               (a.is_over_18_when_taken IS NOT TRUE) AS possible_minor,
               a.active_threat,
               c.first_approved_by_id, c.first_approved_by, c.first_approved_at,
               c.requires_second_approval
        FROM cases c
        LEFT JOIN case_attestations a ON a.case_id = c.id
        WHERE c.case_number = $1 AND c.kind = 'intake'
        FOR UPDATE OF c
        "#,
    )
    .bind(&number)
    .fetch_optional(&mut *tx)
    .await?;
    let case = case.ok_or_else(no_such_case)?;
    if case.status != CaseStatus::PendingReview {
        return Err(ApiError::Conflict(format!(
            "the case is {}, not pending_review",
            case.status.as_str()
        )));
    }
    if case.possible_minor && body.decision == Decision::Approve {
        return Err(ApiError::Unprocessable(
            "this case may show someone under 18, so it can't be approved: reject it with \
             rejection_code possible_minor"
                .into(),
        ));
    }

    let actor = ip.reviewer(&state, &session.username);
    if body.decision == Decision::Approve {
        let dual_control = (case.active_threat == Some(true)
            && state.cases.two_person_active_threat)
            || case.requires_second_approval
            || case.first_approved_by_id.is_some()
            || body.request_second_review.unwrap_or(false);

        if dual_control {
            match case.first_approved_by_id {
                None => {
                    let first_at: DateTime<Utc> = sqlx::query_scalar(
                        r#"
                        UPDATE cases
                        SET first_approved_by_id = $2,
                            first_approved_by = $3,
                            first_approved_at = now(),
                            requires_second_approval = TRUE,
                            review_reason = COALESCE($4, review_reason)
                        WHERE id = $1
                        RETURNING first_approved_at
                        "#,
                    )
                    .bind(case.id)
                    .bind(session.id)
                    .bind(&session.username)
                    .bind(reason)
                    .fetch_one(&mut *tx)
                    .await?;
                    audit::append(
                        &mut tx,
                        &actor,
                        "case.first_approved",
                        Some(case.id),
                        json!({
                            "reviewer_id": session.id,
                            "username": session.username,
                            "role": session.role.as_str(),
                            "reason_present": reason.is_some(),
                        }),
                    )
                    .await?;
                    tx.commit().await?;
                    tracing::info!(
                        case_id = %case.id,
                        reviewer_id = %session.id,
                        username = %session.username,
                        "first dual-control approval recorded"
                    );
                    return Ok(Json(DecisionReceipt {
                        case_number: number,
                        status: CaseStatus::PendingReview,
                        reviewed_by: session.username.clone(),
                        reviewed_at: first_at,
                        awaiting_second_approval: true,
                        first_approved_by: Some(session.username),
                        first_approved_at: Some(first_at),
                        webhooks_queued: 0,
                    }));
                }
                Some(first_id) => {
                    session.require(SCOPE_APPROVE_SECOND)?;
                    if first_id == session.id {
                        return Err(ApiError::InsufficientScope(
                            "a different senior reviewer must finalize this second approval".into(),
                        ));
                    }
                }
            }
        }
    }

    // Writes the audit row and (on final approval) the outbox webhooks too.
    let moved = cases::transition(
        &mut tx,
        case.id,
        Some(CaseStatus::PendingReview),
        body.decision.status(),
        &actor,
    )
    .await?;
    sqlx::query(
        r#"
        UPDATE cases
        SET reviewed_by = $2, reviewed_by_id = $3, reviewed_at = $4,
            review_reason = COALESCE($5, review_reason), rejection_code = $6
        WHERE id = $1
        "#,
    )
    .bind(case.id)
    .bind(&session.username)
    .bind(session.id)
    .bind(moved.status_changed_at)
    .bind(reason)
    .bind(rejection_code)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    tracing::info!(
        case_id = %case.id,
        reviewer_id = %session.id,
        username = %session.username,
        to = moved.to.as_str(),
        "case reviewed"
    );
    Ok(Json(DecisionReceipt {
        case_number: number,
        status: moved.to,
        reviewed_by: session.username,
        reviewed_at: moved.status_changed_at,
        awaiting_second_approval: false,
        first_approved_by: case.first_approved_by,
        first_approved_at: case.first_approved_at,
        webhooks_queued: moved.hashes.len(),
    }))
}

// ---------- GET /api/review/audit ----------

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditQuery {
    /// Entries per page, 1 to 100. Default 50.
    #[param(minimum = 1, maximum = 100, example = 50)]
    pub limit: Option<i64>,
    /// Return entries with `id < before_id` (descending pagination).
    pub before_id: Option<i64>,
    /// Filter by exact audit action, e.g. `case.status_changed`.
    pub action: Option<String>,
    /// Filter by case number.
    pub case_number: Option<String>,
}

/// Safe, read-only audit event metadata: no IP HMAC, no hashes, no plaintext complaint text.
#[derive(Serialize, sqlx::FromRow, ToSchema)]
pub struct AuditEventView {
    pub id: i64,
    pub occurred_at: DateTime<Utc>,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub action: String,
    pub case_number: Option<String>,
    pub details: serde_json::Value,
}

#[derive(Serialize, ToSchema)]
pub struct AuditPage {
    pub events: Vec<AuditEventView>,
    pub next_before_id: Option<i64>,
}

/// Keep only safe scalar audit metadata keys so no complaint text, hash, or secret can ever leak.
fn sanitize_audit_details(raw: serde_json::Value) -> serde_json::Value {
    const ALLOWED: &[&str] = &[
        "from",
        "to",
        "status",
        "role",
        "username",
        "reviewer_id",
        "mfa",
        "complaint_shown",
        "reason_present",
        "failed_attempts",
        "failed_pin_attempts",
        "locked_until",
        "rule",
        "hashes_deleted",
        "expires_in",
        "jti",
    ];
    let serde_json::Value::Object(map) = raw else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for (k, v) in map {
        if ALLOWED.contains(&k.as_str()) {
            out.insert(k, v);
        }
    }
    serde_json::Value::Object(out)
}

/// Read-only paginated audit log metadata for `senior_reviewer` and `auditor`.
#[utoipa::path(
    get,
    path = "/api/review/audit",
    tag = "review",
    security(("reviewer_session" = ["review:audit"])),
    params(AuditQuery),
    responses(
        (status = 200, description = "One page of audit events, newest first", body = AuditPage,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 400, description = "Invalid `limit` or `before_id`", body = ErrorBody),
        (status = 401, description = "No valid reviewer session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `review:audit` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn list_audit(
    State(state): State<AppState>,
    session: ReviewerSession,
    Query(query): Query<AuditQuery>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<AuditPage>), ApiError> {
    session.require(SCOPE_AUDIT)?;
    let limit = query.limit.unwrap_or(50);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    if query.before_id.is_some_and(|id| id <= 0) {
        return Err(ApiError::BadRequest("before_id must be positive".into()));
    }
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let case_number = match query
        .case_number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => Some(
            credentials::normalize_case_number(raw)
                .ok_or_else(|| ApiError::BadRequest("invalid case_number".into()))?,
        ),
    };

    let mut events: Vec<AuditEventView> = sqlx::query_as(
        r#"
        SELECT a.id, a.occurred_at, a.actor_type, a.actor_id, a.action,
               c.case_number, a.details
        FROM audit_logs a
        LEFT JOIN cases c ON c.id = a.case_id
        WHERE ($1::bigint IS NULL OR a.id < $1)
          AND ($2::text IS NULL OR a.action = $2)
          AND ($3::text IS NULL OR c.case_number = $3)
        ORDER BY a.id DESC
        LIMIT $4
        "#,
    )
    .bind(query.before_id)
    .bind(action)
    .bind(case_number.as_deref())
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;

    let more = events.len() as i64 > limit;
    events.truncate(limit as usize);
    for e in &mut events {
        e.details = sanitize_audit_details(std::mem::take(&mut e.details));
    }
    let next_before_id = if more {
        events.last().map(|e| e.id)
    } else {
        None
    };
    Ok((
        NO_STORE,
        Json(AuditPage {
            events,
            next_before_id,
        }),
    ))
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
