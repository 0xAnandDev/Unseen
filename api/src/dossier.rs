//! The filing dossier: everything about one case in one document, for the person to take
//! to the police or a reporting portal. `GET /api/cases/me/dossier`.
//!
//! - Without `format` it is the plain `unseen.dossier/v1` document.
//! - `?format=ncrp-in` adds what India's National Cyber Crime Reporting Portal
//!   (cybercrime.gov.in) wants in its own form: the date and time in Indian time, and a
//!   narrative its form accepts (see `ncrp.rs`).
//!
//! Unseen never files anything itself. Every export is written to the audit log.

use axum::{
    Json,
    extract::State,
    http::{HeaderName, HeaderValue},
};
use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::NO_STORE;
use crate::cases::CaseStatus;
use crate::client_ip::ClientIp;
use crate::complaint::{self, Complaint, SavedComplaint};
use crate::error::{ApiError, ErrorBody};
use crate::extract::Query;
use crate::ncrp;
use crate::session::{CaseSession, SCOPE_READ};
use crate::{AppState, audit};

/// The `schema` of every dossier, and the name of the plain format.
pub const SCHEMA: &str = "unseen.dossier/v1";
/// The format for cybercrime.gov.in.
pub const FORMAT_NCRP_IN: &str = "ncrp-in";

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DossierQuery {
    /// `unseen.dossier/v1` (the default), or `ncrp-in` to add the fields for cybercrime.gov.in.
    #[param(example = "ncrp-in")]
    pub format: Option<String>,
}

/// The filing dossier.
#[derive(Serialize, ToSchema)]
pub struct Dossier {
    /// Always `unseen.dossier/v1`.
    #[schema(example = "unseen.dossier/v1")]
    pub schema: &'static str,
    /// The format asked for.
    #[schema(example = "ncrp-in")]
    pub format: &'static str,
    pub generated_at: DateTime<Utc>,
    pub case: DossierCase,
    pub evidence_hashes: Vec<EvidenceHash>,
    pub attestation: AttestationRecord,
    /// The complaint as the person wrote it.
    pub complaint: Complaint,
    pub complaint_created_at: DateTime<Utc>,
    pub complaint_updated_at: DateTime<Utc>,
    /// Only with `format=ncrp-in`: the narrative, ready to paste into the portal's
    /// incident description. Letters, digits, spaces, full stops and commas only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ncrp_safe_narrative: Option<String>,
    /// Only with `format=ncrp-in`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ncrp: Option<NcrpFields>,
}

#[derive(Serialize, sqlx::FromRow, ToSchema)]
pub struct DossierCase {
    pub case_id: Uuid,
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    pub status: CaseStatus,
    pub created_at: DateTime<Utc>,
    pub status_changed_at: DateTime<Utc>,
}

/// One image, known only by its fingerprint.
#[derive(Serialize, ToSchema)]
pub struct EvidenceHash {
    /// Always `PDQ`: a perceptual hash, which also matches resized or re-saved copies.
    #[schema(example = "PDQ")]
    pub algorithm: &'static str,
    /// The 256-bit PDQ hash, 64 hex characters.
    pub pdq: String,
    /// SHA-256 of the image file. Always `null` for now: the image never leaves the
    /// person's device, and the website sends only the PDQ hash.
    pub file_sha256: Option<String>,
    pub recorded_at: DateTime<Utc>,
}

/// What the person confirmed when they opened the case.
#[derive(Serialize, sqlx::FromRow, ToSchema)]
pub struct AttestationRecord {
    /// The wording they were shown.
    #[schema(example = "2027-01-v1")]
    #[sqlx(rename = "attestation_version")]
    pub version: String,
    pub is_depicted_or_authorized: bool,
    /// `null` = not sure (only possible with `2026-12-v1`).
    pub is_over_18_when_taken: Option<bool>,
    pub content_is_intimate: bool,
    /// `false` = threatened, not (yet) shared.
    pub shared_without_consent: bool,
    /// Someone was making threats or demands when the case was opened. `null` = not asked
    /// (`2026-12-v1`).
    pub active_threat: Option<bool>,
    pub good_faith: bool,
    pub attested_at: DateTime<Utc>,
}

/// Values in the form the portal asks for them.
#[derive(Debug, Serialize, ToSchema)]
pub struct NcrpFields {
    /// Day/month/year, Indian time.
    #[schema(example = "20/12/2026")]
    pub incident_date: String,
    /// 24-hour clock, Indian time.
    #[schema(example = "21:30")]
    pub incident_time: String,
    pub narrative_check: NarrativeCheck,
}

/// How `ncrp_safe_narrative` relates to the portal's limits and to the person's own text.
#[derive(Debug, Serialize, ToSchema)]
pub struct NarrativeCheck {
    /// Length of `ncrp_safe_narrative`.
    pub characters: usize,
    #[schema(example = 200)]
    pub min_characters: usize,
    #[schema(example = 1500)]
    pub max_characters: usize,
    /// `false` = still too short for the portal: the person should write more.
    pub meets_minimum: bool,
    /// How much of it is the person's own narrative.
    pub own_characters: usize,
    /// The person's own text was under the minimum, so sentences with facts already saved in
    /// the case (date, category, platforms, case number) were added after it.
    pub case_facts_added: bool,
    /// The end was cut to fit the maximum.
    pub shortened: bool,
}

/// The signed-in case as one document for filing: case number and dates, fingerprints,
/// attestation and the decrypted complaint. `format=ncrp-in` adds the fields for
/// cybercrime.gov.in. Unseen doesn't file it anywhere.
#[utoipa::path(
    get,
    path = "/api/cases/me/dossier",
    tag = "cases",
    security(("case_session" = ["case:read"])),
    params(DossierQuery),
    responses(
        (status = 200, description = "The dossier", body = Dossier,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 400, description = "Unknown `format`", body = ErrorBody),
        (status = 401, description = "No valid case session (`code`: `invalid_token`)", body = ErrorBody),
        (status = 403, description = "The session lacks `case:read` (`insufficient_scope`)", body = ErrorBody),
        (status = 404, description = "No complaint has been saved for this case", body = ErrorBody),
    )
)]
pub async fn my_dossier(
    State(state): State<AppState>,
    session: CaseSession,
    ip: ClientIp,
    Query(query): Query<DossierQuery>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<Dossier>), ApiError> {
    session.require(SCOPE_READ)?;
    let format = match query.format.as_deref() {
        None | Some(SCHEMA) => SCHEMA,
        Some(FORMAT_NCRP_IN) => FORMAT_NCRP_IN,
        Some(_) => {
            return Err(ApiError::BadRequest(format!(
                "unknown format, expected {FORMAT_NCRP_IN} or {SCHEMA}"
            )));
        }
    };
    let case_id = session.case_id;

    let mut tx = state.pool.begin().await?;
    let saved = complaint::load(&mut *tx, &state.complaint_key, case_id).await?;
    let case: DossierCase = sqlx::query_as(
        r#"
        SELECT id AS case_id, case_number, status, created_at, status_changed_at
        FROM cases WHERE id = $1
        "#,
    )
    .bind(case_id)
    .fetch_one(&mut *tx)
    .await?;
    let attestation: AttestationRecord = sqlx::query_as(
        r#"
        SELECT attestation_version, is_depicted_or_authorized, is_over_18_when_taken,
               content_is_intimate, shared_without_consent, active_threat, good_faith, attested_at
        FROM case_attestations WHERE case_id = $1
        "#,
    )
    .bind(case_id)
    .fetch_one(&mut *tx)
    .await?;
    let hashes: Vec<(String, DateTime<Utc>)> =
        sqlx::query_as("SELECT hash_hex, created_at FROM hashes WHERE case_id = $1 ORDER BY id")
            .bind(case_id)
            .fetch_all(&mut *tx)
            .await?;
    audit::append(
        &mut tx,
        &ip.victim(&state),
        "case.dossier_exported",
        Some(case_id),
        json!({ "format": format }),
    )
    .await?;
    tx.commit().await?;

    let dossier = build(format, Utc::now(), case, hashes, attestation, saved);
    Ok((NO_STORE, Json(dossier)))
}

fn build(
    format: &'static str,
    generated_at: DateTime<Utc>,
    case: DossierCase,
    hashes: Vec<(String, DateTime<Utc>)>,
    attestation: AttestationRecord,
    saved: SavedComplaint,
) -> Dossier {
    let (ncrp_safe_narrative, ncrp) = if format == FORMAT_NCRP_IN {
        let (text, fields) = ncrp_fields(&case, hashes.len(), &saved.complaint);
        (Some(text), Some(fields))
    } else {
        (None, None)
    };
    Dossier {
        schema: SCHEMA,
        format,
        generated_at,
        case,
        evidence_hashes: hashes
            .into_iter()
            .map(|(pdq, recorded_at)| EvidenceHash {
                algorithm: "PDQ",
                pdq,
                file_sha256: None,
                recorded_at,
            })
            .collect(),
        attestation,
        complaint: saved.complaint,
        complaint_created_at: saved.created_at,
        complaint_updated_at: saved.updated_at,
        ncrp_safe_narrative,
        ncrp,
    }
}

fn ncrp_fields(case: &DossierCase, hash_count: usize, c: &Complaint) -> (String, NcrpFields) {
    let at = c.incident_at.with_timezone(&india());

    // For narratives under the portal's minimum. Only what the case already says, and
    // nothing about the suspect or place, which have their own fields in the portal.
    let mut facts = vec![
        format!(
            "The incident took place on or about {} Indian time",
            at.format("%-d %B %Y at %H:%M")
        ),
        format!("The complaint category is {}", c.category.label()),
    ];
    if let Some(sub) = &c.sub_category {
        facts.push(format!("The sub category is {sub}"));
    }
    if !c.platforms.is_empty() {
        let names: Vec<&str> = c
            .platforms
            .iter()
            .map(|p| p.platform_name.as_str())
            .collect();
        facts.push(format!("It involved {}", names.join(", ")));
    }
    facts.push(format!(
        "This is recorded with the Unseen image fingerprint service under case number {}, opened on {}",
        case.case_number,
        case.created_at
            .with_timezone(&india())
            .format("%-d %B %Y")
    ));
    facts.push(format!(
        "Number of image fingerprints recorded in that case is {hash_count}"
    ));

    let n = ncrp::safe_narrative(&c.narrative, &facts);
    let characters = ncrp::count(&n.text);
    let fields = NcrpFields {
        incident_date: at.format("%d/%m/%Y").to_string(),
        incident_time: at.format("%H:%M").to_string(),
        narrative_check: NarrativeCheck {
            characters,
            min_characters: ncrp::MIN_CHARS,
            max_characters: ncrp::MAX_CHARS,
            meets_minimum: characters >= ncrp::MIN_CHARS,
            own_characters: n.own_characters,
            case_facts_added: n.facts_added,
            shortened: n.shortened,
        },
    };
    (n.text, fields)
}

/// UTC+05:30. India has one time zone and no summer time.
fn india() -> FixedOffset {
    FixedOffset::east_opt(5 * 3600 + 1800).expect("a valid offset")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case() -> DossierCase {
        DossierCase {
            case_id: Uuid::nil(),
            case_number: "UNS-7K4Q-9M2X-ZP3D".into(),
            status: CaseStatus::Submitted,
            created_at: "2026-12-24T20:00:00Z".parse().unwrap(),
            status_changed_at: "2026-12-24T20:00:00Z".parse().unwrap(),
        }
    }

    fn complaint(narrative: &str) -> Complaint {
        serde_json::from_value(json!({
            "category": "harassment",
            "incident_at": "2026-12-20T20:00:00Z",
            "narrative": narrative,
            "anonymous": true,
        }))
        .unwrap()
    }

    #[test]
    fn times_are_in_indian_time() {
        let (_, f) = ncrp_fields(&case(), 1, &complaint("x"));
        assert_eq!(f.incident_date, "21/12/2026", "already the next day there");
        assert_eq!(f.incident_time, "01:30");
    }

    #[test]
    fn even_the_shortest_complaint_reaches_the_minimum_with_real_facts() {
        let (text, f) = ncrp_fields(&case(), 1, &complaint("😟"));
        assert!(f.narrative_check.meets_minimum, "{text}");
        assert!(f.narrative_check.case_facts_added);
        assert_eq!(f.narrative_check.own_characters, 0);
        assert_eq!(f.narrative_check.characters, text.chars().count());
        assert!(text.contains("21 December 2026 at 01.30 Indian time."));
        assert!(text.contains("case number UNS 7K4Q 9M2X ZP3D, opened on 25 December 2026"));
    }
}
