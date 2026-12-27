//! The takedown tracker: the notices a person sent to platforms themselves, and what came
//! of them. Unseen doesn't send these notices and can't see whether a platform got one.
//!
//! The list belongs to the person, not to the review: it can be changed whatever the case's
//! status is, because a notice still counts after a reviewer has rejected the case. Reviewers
//! never see it.
//!
//! It is encrypted as a whole before it reaches the database, like the complaint but with
//! its own context (see `crypto.rs`). Its content never goes into logs or the audit log.

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use crate::auth::NO_STORE;
use crate::client_ip::ClientIp;
use crate::complaint::{check_past, optional_line, required_line};
use crate::crypto::{Purpose, Sealed};
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::session::{CaseSession, SCOPE_READ, SCOPE_WRITE};
use crate::{AppState, audit};

/// Most reports in one case.
pub const MAX_REPORTS: usize = 20;

/// The law a notice was sent under. The website works out the deadline from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportLaw {
    /// India: IT Rules 2021, rule 3(2)(b).
    In,
    /// US: TAKE IT DOWN Act.
    Us,
    /// UK: Crime and Policing Act 2026, section 100.
    Gb,
    /// EU: Digital Services Act, Article 16.
    Eu,
    /// Australia: Online Safety Act 2021, a complaint to eSafety.
    Au,
    /// Copyright: DMCA, 17 U.S.C. 512.
    Dmca,
    /// The platform's own form, or another law.
    Other,
}

/// What came of a report, as the person says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportOutcome {
    Waiting,
    Removed,
    Refused,
    NoReply,
}

/// One notice the person sent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TakedownReport {
    #[schema(example = "Instagram", max_length = 200)]
    pub platform: String,
    pub law: ReportLaw,
    /// When the person sent it. Not more than a day in the future.
    pub sent_at: DateTime<Utc>,
    /// The platform's own reference for it.
    #[schema(max_length = 200)]
    pub reference_number: Option<String>,
    pub outcome: ReportOutcome,
    /// When eSafety sent its removal notice. Only for `law` = `au`, and not before `sent_at`.
    pub esafety_notice_at: Option<DateTime<Utc>>,
}

/// The whole list, replacing the saved one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TakedownReports {
    /// Up to 20, in the person's own order.
    #[schema(max_items = 20)]
    pub reports: Vec<TakedownReport>,
}

/// So a report can't end up readable in a log line or panic message by accident.
impl std::fmt::Debug for TakedownReports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TakedownReports(<redacted>)")
    }
}

impl TakedownReports {
    /// Trim every field, drop a reference left empty, and check the rest.
    /// The error names the field, never its content.
    pub fn checked(mut self, now: DateTime<Utc>) -> Result<Self, String> {
        let n = self.reports.len();
        if n > MAX_REPORTS {
            return Err(format!(
                "reports has {n} entries, the most is {MAX_REPORTS}"
            ));
        }
        for r in &mut self.reports {
            required_line("reports.platform", &mut r.platform)?;
            check_past("reports.sent_at", r.sent_at, now)?;
            optional_line("reports.reference_number", &mut r.reference_number)?;
            if let Some(at) = r.esafety_notice_at {
                if r.law != ReportLaw::Au {
                    return Err("reports.esafety_notice_at is only for the law au".into());
                }
                check_past("reports.esafety_notice_at", at, now)?;
                if at < r.sent_at {
                    return Err("reports.esafety_notice_at is before sent_at".into());
                }
            }
        }
        Ok(self)
    }
}

/// The saved list, decrypted.
#[derive(Serialize, ToSchema)]
pub struct SavedReports {
    pub reports: Vec<TakedownReport>,
    /// When the list was last saved; `null` if it never was.
    pub updated_at: Option<DateTime<Utc>>,
}

type NoStore<T> = ([(HeaderName, HeaderValue); 1], Json<T>);

// ---------- PUT /api/cases/me/reports ----------

/// Save the signed-in case's takedown reports, replacing the whole list. They are stored
/// encrypted. Possible whatever the case's status is, also after it was rejected.
#[utoipa::path(
    put,
    path = "/api/cases/me/reports",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    request_body = TakedownReports,
    responses(
        (status = 200, description = "Saved; the list as it is now", body = SavedReports,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
        (status = 422, description = "More than 20 reports, or a field is missing, unknown, too long or not valid; `error` names it", body = ErrorBody),
    )
)]
pub async fn save_reports(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
    Body(body): Body<TakedownReports>,
) -> Result<NoStore<SavedReports>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
    let list = body.checked(Utc::now()).map_err(ApiError::Unprocessable)?;
    let plaintext = serde_json::to_vec(&list).map_err(|e| ApiError::Internal(e.to_string()))?;
    let sealed = state
        .complaint_key
        .seal(Purpose::Reports, case_id, &plaintext)
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut tx = state.pool.begin().await?;
    let updated_at: DateTime<Utc> = sqlx::query_scalar(
        r#"
        INSERT INTO case_reports (case_id, ciphertext, nonce, key_version)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (case_id) DO UPDATE
        SET ciphertext = EXCLUDED.ciphertext, nonce = EXCLUDED.nonce,
            key_version = EXCLUDED.key_version, updated_at = now()
        RETURNING updated_at
        "#,
    )
    .bind(case_id)
    .bind(&sealed.ciphertext)
    .bind(&sealed.nonce)
    .bind(sealed.key_version)
    .fetch_one(&mut *tx)
    .await?;
    // That it was saved, and nothing about what it says or how long the list is.
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.reports_saved",
        Some(case_id),
        json!({ "key_version": sealed.key_version }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%case_id, "takedown reports saved");
    Ok((
        NO_STORE,
        Json(SavedReports {
            reports: list.reports,
            updated_at: Some(updated_at),
        }),
    ))
}

// ---------- GET /api/cases/me/reports ----------

/// The signed-in case's takedown reports, decrypted. An empty list if none were saved.
#[utoipa::path(
    get,
    path = "/api/cases/me/reports",
    tag = "cases",
    security(("case_session" = ["case:read"])),
    responses(
        (status = 200, description = "The list", body = SavedReports,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:read` (`insufficient_scope`)", body = ErrorBody),
    )
)]
pub async fn my_reports(
    State(state): State<AppState>,
    session: CaseSession,
) -> Result<NoStore<SavedReports>, ApiError> {
    session.require(SCOPE_READ)?;
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        sealed: Sealed,
        updated_at: DateTime<Utc>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT ciphertext, nonce, key_version, updated_at FROM case_reports WHERE case_id = $1",
    )
    .bind(session.case_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Ok((
            NO_STORE,
            Json(SavedReports {
                reports: Vec::new(),
                updated_at: None,
            }),
        ));
    };
    let plaintext = state
        .complaint_key
        .open(Purpose::Reports, session.case_id, &row.sealed)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // serde's message can quote the content, so only its position goes to the log.
    let list: TakedownReports = serde_json::from_slice(&plaintext).map_err(|e| {
        ApiError::Internal(format!(
            "stored takedown reports don't have the expected fields (at byte {})",
            e.column()
        ))
    })?;
    Ok((
        NO_STORE,
        Json(SavedReports {
            reports: list.reports,
            updated_at: Some(row.updated_at),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn check(v: Value) -> Result<TakedownReports, String> {
        serde_json::from_value::<TakedownReports>(v)
            .map_err(|e| e.to_string())?
            .checked("2026-12-27T12:00:00Z".parse().unwrap())
    }

    fn sample() -> Value {
        json!({ "reports": [{
            "platform": "  Instagram ",
            "law": "au",
            "sent_at": "2026-12-26T09:30:00+05:30",
            "reference_number": " ",
            "outcome": "no_reply",
            "esafety_notice_at": "2026-12-27T00:00:00Z",
        }] })
    }

    #[test]
    fn fields_are_tidied_and_optional_ones_may_be_left_out() {
        let list = check(sample()).unwrap();
        let r = &list.reports[0];
        assert_eq!(r.platform, "Instagram");
        assert_eq!(r.sent_at.to_rfc3339(), "2026-12-26T04:00:00+00:00");
        assert!(r.reference_number.is_none());
        assert_eq!(format!("{list:?}"), "TakedownReports(<redacted>)");

        for law in ["in", "us", "gb", "eu", "au", "dmca", "other"] {
            let list = check(json!({ "reports": [{
                "platform": "x", "law": law, "sent_at": "2026-12-26T00:00:00Z", "outcome": "waiting",
            }] }));
            assert!(list.is_ok(), "{law}");
        }
        assert!(check(json!({ "reports": [] })).is_ok());
    }

    #[test]
    fn at_most_twenty() {
        let row = sample()["reports"][0].clone();
        assert!(check(json!({ "reports": vec![row.clone(); 20] })).is_ok());
        let err = check(json!({ "reports": vec![row; 21] })).unwrap_err();
        assert!(err.contains("21 entries"), "{err}");
    }

    #[test]
    fn bad_fields_are_named_and_never_quoted() {
        let long = "SECRET".repeat(40);
        for (field, value, expected) in [
            ("platform", json!(""), "reports.platform"),
            ("platform", json!(long), "reports.platform"),
            ("platform", json!("SECRET\nx"), "single line"),
            ("reference_number", json!(long), "reports.reference_number"),
            ("sent_at", json!("2026-12-29T00:00:00Z"), "in the future"),
            ("sent_at", json!("1980-01-01T00:00:00Z"), "too long ago"),
            ("sent_at", json!("2026-12-27T01:00:00Z"), "before sent_at"),
            (
                "esafety_notice_at",
                json!("2026-12-29T00:00:00Z"),
                "in the future",
            ),
            ("law", json!("us"), "only for the law au"),
        ] {
            let mut v = sample();
            v["reports"][0][field] = value;
            let err = check(v).unwrap_err();
            assert!(err.contains(expected), "{field}: {err}");
            assert!(!err.contains("SECRET"), "{field}: {err}");
        }
        for (field, value) in [
            ("law", json!("fr")),
            ("outcome", json!("won")),
            ("sent_at", Value::Null),
            ("url", json!("https://example.com")),
        ] {
            let mut v = sample();
            v["reports"][0][field] = value;
            assert!(check(v).is_err(), "{field}");
        }
    }
}
