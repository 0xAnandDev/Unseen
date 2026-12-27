//! The written complaint of an intake case: what happened, when, where and on which accounts.
//!
//! The fields follow the incident form of India's National Cyber Crime Reporting Portal
//! (NCRP, cybercrime.gov.in), without its limits on characters: any UTF-8 text is taken
//! as written, and only the export (`dossier.rs`) makes a version the portal accepts.
//!
//! The complaint is encrypted as a whole before it reaches the database (see `crypto.rs`).
//! Its content never goes into logs or the audit log: these types have no useful `Debug`,
//! and error messages name the field, not what was in it.

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue},
};
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgExecutor;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::NO_STORE;
use crate::cases::CaseStatus;
use crate::client_ip::ClientIp;
use crate::crypto::{ComplaintKey, Purpose, Sealed};
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::session::{CaseSession, SCOPE_READ, SCOPE_WRITE};
use crate::{AppState, audit};

/// Longest narrative, in characters (not bytes): the portal's own maximum.
pub const MAX_NARRATIVE: usize = 1500;
/// Longest `delay_reason` and suspect `notes`.
pub const MAX_NOTE: usize = 500;
/// Longest name, place, handle or other one-line field.
pub const MAX_LINE: usize = 200;
/// Longest URL.
pub const MAX_URL: usize = 2048;
/// Most platforms, URLs per platform, and suspect handles.
pub const MAX_ITEMS: usize = 10;

/// What kind of incident it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComplaintCategory {
    /// Intimate images shared, or about to be, without consent.
    NciiIntimateImage,
    /// Threats to share intimate images unless the person pays or does something.
    Sextortion,
    /// A fake profile, or someone pretending to be the person.
    Impersonation,
    /// Stalking, bullying or other harassment online.
    Harassment,
}

impl ComplaintCategory {
    /// In words, for the export.
    pub fn label(self) -> &'static str {
        match self {
            ComplaintCategory::NciiIntimateImage => "non consensual intimate images",
            ComplaintCategory::Sextortion => "sextortion",
            ComplaintCategory::Impersonation => "impersonation",
            ComplaintCategory::Harassment => "online harassment",
        }
    }
}

/// Where the person wants the complaint handled.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Location {
    #[schema(example = "Karnataka", max_length = 200)]
    pub state: String,
    #[schema(example = "Bengaluru Urban", max_length = 200)]
    pub district: String,
    #[schema(max_length = 200)]
    pub police_station: Option<String>,
}

/// One website or app the incident happened on.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Platform {
    #[schema(example = "Instagram", max_length = 200)]
    pub platform_name: String,
    /// Up to 10 `http(s)` addresses of profiles or posts. May be empty, for example for a
    /// threat in a private chat.
    #[serde(default)]
    #[schema(max_items = 10, example = json!(["https://www.instagram.com/p/abc123/"]))]
    pub profile_or_post_urls: Vec<String>,
}

/// What the person knows about who did it. Everything is optional.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Suspect {
    #[schema(max_length = 200)]
    pub name: Option<String>,
    /// Usernames, up to 10.
    #[serde(default)]
    #[schema(max_items = 10)]
    pub handles: Vec<String>,
    #[schema(max_length = 200)]
    pub phone: Option<String>,
    #[schema(max_length = 200)]
    pub email: Option<String>,
    #[schema(max_length = 500)]
    pub notes: Option<String>,
}

/// The complaint. Any UTF-8 text is accepted; lengths are in characters.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Complaint {
    pub category: ComplaintCategory,
    /// More detail on the category, in the person's words.
    #[schema(max_length = 200)]
    pub sub_category: Option<String>,
    /// When it happened, as well as the person knows. Not more than a day in the future.
    pub incident_at: DateTime<Utc>,
    /// Why it wasn't reported sooner.
    #[schema(max_length = 500)]
    pub delay_reason: Option<String>,
    /// Required unless `anonymous` is `true`.
    pub location: Option<Location>,
    /// Up to 10.
    #[serde(default)]
    #[schema(max_items = 10)]
    pub platforms: Vec<Platform>,
    /// What happened, 1 to 1500 characters.
    #[schema(min_length = 1, max_length = 1500)]
    pub narrative: String,
    pub suspect: Option<Suspect>,
    /// The person wants to report without giving their name.
    pub anonymous: bool,
}

/// So a complaint can't end up readable in a log line or panic message by accident.
impl std::fmt::Debug for Complaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Complaint(<redacted>)")
    }
}

impl Complaint {
    /// Trim every field, drop optional ones left empty, and check the rest.
    /// The error names the field, never its content.
    pub fn checked(mut self, now: DateTime<Utc>) -> Result<Self, String> {
        optional_line("sub_category", &mut self.sub_category)?;
        check_past("incident_at", self.incident_at, now)?;
        optional_text("delay_reason", &mut self.delay_reason, MAX_NOTE)?;
        match &mut self.location {
            Some(l) => {
                required_line("location.state", &mut l.state)?;
                required_line("location.district", &mut l.district)?;
                optional_line("location.police_station", &mut l.police_station)?;
            }
            None if !self.anonymous => {
                return Err("location (state and district) is required unless anonymous".into());
            }
            None => {}
        }
        at_most("platforms", self.platforms.len())?;
        for p in &mut self.platforms {
            required_line("platforms.platform_name", &mut p.platform_name)?;
            at_most(
                "platforms.profile_or_post_urls",
                p.profile_or_post_urls.len(),
            )?;
            for url in &mut p.profile_or_post_urls {
                check_url("platforms.profile_or_post_urls", url)?;
            }
        }
        trim(&mut self.narrative);
        if self.narrative.is_empty() {
            return Err("narrative is required".into());
        }
        no_longer_than("narrative", &self.narrative, MAX_NARRATIVE)?;
        if let Some(s) = &mut self.suspect {
            optional_line("suspect.name", &mut s.name)?;
            at_most("suspect.handles", s.handles.len())?;
            for h in &mut s.handles {
                required_line("suspect.handles", h)?;
            }
            optional_line("suspect.phone", &mut s.phone)?;
            optional_line("suspect.email", &mut s.email)?;
            optional_text("suspect.notes", &mut s.notes, MAX_NOTE)?;
        }
        if self.suspect == Some(Suspect::default()) {
            self.suspect = None;
        }
        Ok(self)
    }
}

/// Not in the future, and not before 1990.
pub(crate) fn check_past(field: &str, at: DateTime<Utc>, now: DateTime<Utc>) -> Result<(), String> {
    let earliest = Utc
        .with_ymd_and_hms(1990, 1, 1, 0, 0, 0)
        .single()
        .expect("a valid date");
    // A day of slack: the time is approximate, and may be a whole day picked in a form.
    if at > now + Duration::days(1) {
        return Err(format!("{field} is in the future"));
    }
    if at < earliest {
        return Err(format!("{field} is too long ago, check the year"));
    }
    Ok(())
}

fn trim(s: &mut String) {
    let t = s.trim();
    if t.len() != s.len() {
        *s = t.to_string();
    }
}

fn no_longer_than(field: &str, s: &str, max: usize) -> Result<(), String> {
    let n = s.chars().count();
    if n > max {
        return Err(format!("{field} is {n} characters long, the most is {max}"));
    }
    Ok(())
}

fn at_most(field: &str, n: usize) -> Result<(), String> {
    if n > MAX_ITEMS {
        return Err(format!("{field} has {n} entries, the most is {MAX_ITEMS}"));
    }
    Ok(())
}

pub(crate) fn required_line(field: &str, s: &mut String) -> Result<(), String> {
    trim(s);
    if s.is_empty() {
        return Err(format!("{field} can't be empty"));
    }
    if s.chars().any(char::is_control) {
        return Err(format!("{field} must be a single line"));
    }
    no_longer_than(field, s, MAX_LINE)
}

pub(crate) fn optional_line(field: &str, value: &mut Option<String>) -> Result<(), String> {
    match value {
        Some(s) if s.trim().is_empty() => *value = None,
        Some(s) => required_line(field, s)?,
        None => {}
    }
    Ok(())
}

fn optional_text(field: &str, value: &mut Option<String>, max: usize) -> Result<(), String> {
    match value {
        Some(s) if s.trim().is_empty() => *value = None,
        Some(s) => {
            trim(s);
            no_longer_than(field, s, max)?;
        }
        None => {}
    }
    Ok(())
}

/// An `http(s)` address with a host. Anything else (`javascript:`, a bare handle) is
/// refused, so whoever opens the dossier only finds web links.
fn check_url(field: &str, url: &mut String) -> Result<(), String> {
    trim(url);
    no_longer_than(field, url, MAX_URL)?;
    let lower = url.to_ascii_lowercase();
    let host = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or("");
    if host.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "every entry in {field} must be a web address starting with https:// or http://"
        ));
    }
    Ok(())
}

/// When the complaint was saved. Its content isn't repeated.
#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct ComplaintReceipt {
    pub case_id: Uuid,
    /// When a complaint was first saved for this case.
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The saved complaint, decrypted.
#[derive(Serialize, ToSchema)]
pub struct SavedComplaint {
    pub complaint: Complaint,
    /// When a complaint was first saved for this case.
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ---------- PUT /api/cases/me/complaint ----------

/// Save the signed-in case's complaint, replacing any earlier one. It is stored encrypted.
/// Possible until the case is final (`rejected`, `withdrawn` or `expired`).
#[utoipa::path(
    put,
    path = "/api/cases/me/complaint",
    tag = "cases",
    security(("case_session" = ["case:write"])),
    request_body = Complaint,
    responses(
        (status = 200, description = "Saved", body = ComplaintReceipt),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:write` (`insufficient_scope`)", body = ErrorBody),
        (status = 409, description = "The case is final", body = ErrorBody),
        (status = 422, description = "A field is missing, unknown, too long or not valid; `error` names it", body = ErrorBody),
    )
)]
pub async fn save_complaint(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
    Body(body): Body<Complaint>,
) -> Result<Json<ComplaintReceipt>, ApiError> {
    session.require(SCOPE_WRITE)?;
    let case_id = session.case_id;
    let complaint = body.checked(Utc::now()).map_err(ApiError::Unprocessable)?;
    let plaintext =
        serde_json::to_vec(&complaint).map_err(|e| ApiError::Internal(e.to_string()))?;
    let sealed = state
        .complaint_key
        .seal(Purpose::Complaint, case_id, &plaintext)
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    let mut tx = state.pool.begin().await?;
    // Locked, so the case can't be withdrawn between this check and the save.
    let status: CaseStatus =
        sqlx::query_scalar("SELECT status FROM cases WHERE id = $1 FOR UPDATE")
            .bind(case_id)
            .fetch_one(&mut *tx)
            .await?;
    if status.is_final() {
        return Err(ApiError::Conflict(format!(
            "the complaint of a case that is {} can't be changed",
            status.as_str()
        )));
    }
    let receipt: ComplaintReceipt = sqlx::query_as(
        r#"
        INSERT INTO case_complaints (case_id, ciphertext, nonce, key_version)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (case_id) DO UPDATE
        SET ciphertext = EXCLUDED.ciphertext, nonce = EXCLUDED.nonce,
            key_version = EXCLUDED.key_version, updated_at = now()
        RETURNING case_id, created_at, updated_at
        "#,
    )
    .bind(case_id)
    .bind(&sealed.ciphertext)
    .bind(&sealed.nonce)
    .bind(sealed.key_version)
    .fetch_one(&mut *tx)
    .await?;
    // That it was saved, and nothing about what it says.
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.complaint_saved",
        Some(case_id),
        json!({
            "replaced": receipt.created_at != receipt.updated_at,
            "key_version": sealed.key_version,
        }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(%case_id, "complaint saved");
    Ok(Json(receipt))
}

// ---------- GET /api/cases/me/complaint ----------

/// The signed-in case's complaint, decrypted.
#[utoipa::path(
    get,
    path = "/api/cases/me/complaint",
    tag = "cases",
    security(("case_session" = ["case:read"])),
    responses(
        (status = 200, description = "The complaint", body = SavedComplaint,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:read` (`insufficient_scope`)", body = ErrorBody),
        (status = 404, description = "No complaint has been saved for this case", body = ErrorBody),
    )
)]
pub async fn my_complaint(
    State(state): State<AppState>,
    session: CaseSession,
) -> Result<([(HeaderName, HeaderValue); 1], Json<SavedComplaint>), ApiError> {
    session.require(SCOPE_READ)?;
    let saved = load(&state.pool, &state.complaint_key, session.case_id).await?;
    Ok((NO_STORE, Json(saved)))
}

/// Read and decrypt a case's complaint; 404 if there is none.
pub async fn load(
    db: impl PgExecutor<'_>,
    key: &ComplaintKey,
    case_id: Uuid,
) -> Result<SavedComplaint, ApiError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        sealed: Sealed,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }
    let row: Option<Row> = sqlx::query_as(
        r#"
        SELECT ciphertext, nonce, key_version, created_at, updated_at
        FROM case_complaints WHERE case_id = $1
        "#,
    )
    .bind(case_id)
    .fetch_optional(db)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::NotFound(
            "no complaint has been saved for this case yet".into(),
        ));
    };
    let plaintext = key
        .open(Purpose::Complaint, case_id, &row.sealed)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // serde's message can quote the content, so only its position goes to the log.
    let complaint = serde_json::from_slice(&plaintext).map_err(|e| {
        ApiError::Internal(format!(
            "a stored complaint doesn't have the expected fields (at byte {})",
            e.column()
        ))
    })?;
    Ok(SavedComplaint {
        complaint,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn now() -> DateTime<Utc> {
        "2026-12-25T12:00:00Z".parse().unwrap()
    }

    fn sample() -> Value {
        json!({
            "category": "sextortion",
            "sub_category": "  threat over chat ",
            "incident_at": "2026-12-20T21:30:00+05:30",
            "delay_reason": "",
            "location": { "state": "Karnataka", "district": "Bengaluru Urban", "police_station": " " },
            "platforms": [{ "platform_name": "Instagram", "profile_or_post_urls": ["https://instagram.com/x"] }],
            "narrative": "\n वह मुझे धमका रहा है! 😟 #help @me <b>\"quotes\"</b> \n",
            "suspect": { "name": " ", "handles": [] },
            "anonymous": false,
        })
    }

    fn check(v: Value) -> Result<Complaint, String> {
        serde_json::from_value::<Complaint>(v)
            .map_err(|e| e.to_string())?
            .checked(now())
    }

    #[test]
    fn text_is_kept_as_written_and_blanks_are_dropped() {
        let c = check(sample()).unwrap();
        assert_eq!(
            c.narrative,
            "वह मुझे धमका रहा है! 😟 #help @me <b>\"quotes\"</b>"
        );
        assert_eq!(c.sub_category.as_deref(), Some("threat over chat"));
        assert_eq!(c.incident_at.to_rfc3339(), "2026-12-20T16:00:00+00:00");
        assert!(c.delay_reason.is_none());
        assert!(c.location.as_ref().unwrap().police_station.is_none());
        assert!(c.suspect.is_none());
        assert_eq!(format!("{c:?}"), "Complaint(<redacted>)");
    }

    #[test]
    fn only_the_needed_fields_are_required() {
        let c = check(json!({
            "category": "harassment",
            "incident_at": "2026-12-20T00:00:00Z",
            "narrative": "x",
            "anonymous": true,
        }))
        .unwrap();
        assert!(c.location.is_none() && c.platforms.is_empty());
    }

    #[test]
    fn the_narrative_limit_counts_characters_not_bytes() {
        let mut v = sample();
        v["narrative"] = json!("अ".repeat(1500));
        assert!(check(v.clone()).is_ok());
        v["narrative"] = json!("अ".repeat(1501));
        assert!(check(v).unwrap_err().contains("1501"));
    }

    #[test]
    fn bad_fields_are_named_and_never_quoted() {
        let long = "SECRET".repeat(400);
        let cases = [
            ("/narrative", json!("  \n "), "narrative"),
            ("/location", Value::Null, "location"),
            ("/location/state", json!(""), "location.state"),
            ("/location/district", json!(long), "location.district"),
            ("/location/district", json!("SECRET\nx"), "single line"),
            ("/incident_at", json!("2026-12-27T00:00:00Z"), "incident_at"),
            ("/incident_at", json!("1970-01-01T00:00:00Z"), "incident_at"),
            ("/delay_reason", json!(long), "delay_reason"),
            ("/platforms/0/platform_name", json!(" "), "platform_name"),
            (
                "/platforms/0/profile_or_post_urls",
                json!(vec!["https://a.example"; 11]),
                "11 entries",
            ),
            (
                "/platforms",
                json!(vec![json!({ "platform_name": "x" }); 11]),
                "platforms",
            ),
            (
                "/suspect",
                json!({ "handles": vec!["x"; 11] }),
                "suspect.handles",
            ),
            ("/suspect", json!({ "notes": long }), "suspect.notes"),
        ];
        for (path, value, expected) in cases {
            let mut v = sample();
            *v.pointer_mut(path).unwrap() = value;
            let err = check(v).unwrap_err();
            assert!(err.contains(expected), "{path}: {err}");
            assert!(!err.contains("SECRET"), "{path}: {err}");
        }
        for url in [
            "javascript:alert(1)",
            "SECRET",
            "https://",
            "https:///x",
            "https://a.example/ b",
        ] {
            let mut v = sample();
            v["platforms"][0]["profile_or_post_urls"] = json!([url]);
            let err = check(v).unwrap_err();
            assert!(err.contains("web address"), "{url}: {err}");
        }
        let mut v = sample();
        v["narative"] = json!("typo");
        assert!(check(v).is_err(), "unknown fields are refused, not lost");
        let mut v = sample();
        v["category"] = json!("other");
        assert!(check(v).is_err());
    }
}
