//! Multi-partner federation registry, internal worker endpoints, signed callbacks,
//! reviewer health view, victim status summary, and CLI management (`unseen-api partner ...`).
//!
//! Partner signing secrets are encrypted at rest with `COMPLAINT_ENC_KEY` under the
//! domain-separated context `Purpose::PartnerSecret` (`b"unseen/partner-secret"`). Plaintext
//! secrets are never stored in PostgreSQL or Redis; the worker fetches them over the
//! `INTERNAL_TOKEN`-authenticated internal API.

use std::io::{self, IsTerminal, Write};

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use unseen_common::{
    signing::{
        DEFAULT_TOLERANCE_SECS, IDEMPOTENCY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, verify,
    },
    ssrf::{SsrfPolicy, validate_url_syntax},
};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::client_ip::ClientIp;
use crate::crypto::{ComplaintKey, Purpose, Sealed};
use crate::error::{ApiError, ErrorBody};
use crate::extract::Path;
use crate::reviewer::{ReviewerSession, SCOPE_AUDIT};
use crate::{AppState, audit};

/// Default consecutive delivery failures before opening a partner's circuit breaker.
pub const DEFAULT_CIRCUIT_THRESHOLD: i32 = 5;
/// Maximum length of stored sanitized error snippets.
const MAX_ERROR_LEN: usize = 240;

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn require_internal_token(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let allowed = match &state.demo.internal_token {
        Some(token) => sha256_hex(given) == sha256_hex(token),
        None => false,
    };
    if !allowed {
        return Err(ApiError::NotFound("not found".into()));
    }
    Ok(())
}

fn sanitize_error(msg: &str) -> String {
    msg.chars()
        .filter(|c| !c.is_control())
        .take(MAX_ERROR_LEN)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn normalize_slug(input: &str) -> Option<String> {
    let slug = input.trim().to_ascii_lowercase();
    let ok = !slug.is_empty()
        && slug.len() <= 64
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(slug)
}

/// Zero-break bootstrap: if `partners` is empty and `PLATFORM_WEBHOOK_URL` + `WEBHOOK_SECRET`
/// are configured, register the default sandbox `mock-platform` partner idempotently.
pub async fn bootstrap_default_partner(
    pool: &PgPool,
    key: &ComplaintKey,
    policy: &SsrfPolicy,
) -> Result<bool, Box<dyn std::error::Error>> {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM partners")
        .fetch_one(pool)
        .await?;
    if count > 0 {
        return Ok(false);
    }
    let url = std::env::var("PLATFORM_WEBHOOK_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let secret = std::env::var("WEBHOOK_SECRET")
        .ok()
        .filter(|s| !s.is_empty());
    let (Some(url), Some(secret)) = (url, secret) else {
        return Ok(false);
    };
    if let Err(e) = validate_url_syntax(&url, policy) {
        tracing::warn!(error = %e, "skipping default mock-platform bootstrap (URL rejected by SSRF policy)");
        return Ok(false);
    }
    let id = Uuid::new_v4();
    let sealed = key.seal(Purpose::PartnerSecret, id, secret.as_bytes())?;
    let res = sqlx::query(
        r#"
        INSERT INTO partners
            (id, slug, display_name, webhook_url, is_sandbox, enabled,
             signing_secret_enc, signing_secret_nonce, signing_secret_key_version)
        VALUES ($1, 'mock-platform', 'Mock Platform (demo)', $2, TRUE, TRUE, $3, $4, $5)
        ON CONFLICT (slug) DO NOTHING
        "#,
    )
    .bind(id)
    .bind(&url)
    .bind(&sealed.ciphertext)
    .bind(&sealed.nonce)
    .bind(sealed.key_version)
    .execute(pool)
    .await?;
    if res.rows_affected() > 0 {
        tracing::info!(partner_id = %id, "bootstrapped default sandbox partner mock-platform");
        return Ok(true);
    }
    Ok(false)
}

// ---------- Internal worker endpoints (INTERNAL_TOKEN required; 404 when unset) ----------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InternalPartnerSummary {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub is_sandbox: bool,
    pub protocol_version: String,
    pub circuit_state: String,
    pub circuit_opened_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
}

/// `GET /internal/partners` — active partners for worker polling (no secrets).
pub async fn internal_list_partners(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<InternalPartnerSummary>>, ApiError> {
    require_internal_token(&state, &headers)?;
    let rows: Vec<InternalPartnerSummary> = sqlx::query_as(
        r#"
        SELECT id, slug, display_name, is_sandbox, protocol_version,
               circuit_state, circuit_opened_at, consecutive_failures
        FROM partners
        WHERE enabled = TRUE
        ORDER BY created_at, id
        "#,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(sqlx::FromRow)]
struct PartnerSecretRow {
    id: Uuid,
    slug: String,
    webhook_url: String,
    protocol_version: String,
    circuit_state: String,
    circuit_opened_at: Option<DateTime<Utc>>,
    consecutive_failures: i32,
    signing_secret_enc: Vec<u8>,
    signing_secret_nonce: Vec<u8>,
    signing_secret_key_version: i16,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DeliveryConfig {
    pub partner_id: Uuid,
    pub slug: String,
    pub webhook_url: String,
    pub signing_secret: String,
    pub protocol_version: String,
    pub circuit_state: String,
    pub circuit_opened_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
}

/// `GET /internal/partners/{partner_id}/delivery-config` — returns decrypted signing secret
/// strictly to the worker over the `INTERNAL_TOKEN`-protected internal API.
pub async fn internal_delivery_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(partner_id): Path<Uuid>,
) -> Result<Json<DeliveryConfig>, ApiError> {
    require_internal_token(&state, &headers)?;
    let row: Option<PartnerSecretRow> = sqlx::query_as(
        r#"
        SELECT id, slug, webhook_url, protocol_version, circuit_state, circuit_opened_at,
               consecutive_failures, signing_secret_enc, signing_secret_nonce,
               signing_secret_key_version
        FROM partners
        WHERE id = $1 AND enabled = TRUE
        "#,
    )
    .bind(partner_id)
    .fetch_optional(&state.pool)
    .await?;
    let row = row.ok_or_else(|| ApiError::NotFound("partner not found or disabled".into()))?;
    let raw = state
        .complaint_key
        .open(
            Purpose::PartnerSecret,
            row.id,
            &Sealed {
                ciphertext: row.signing_secret_enc,
                nonce: row.signing_secret_nonce,
                key_version: row.signing_secret_key_version,
            },
        )
        .map_err(|_| ApiError::Internal("could not decrypt partner signing secret".into()))?;
    let signing_secret = String::from_utf8(raw)
        .map_err(|_| ApiError::Internal("partner signing secret is not valid UTF-8".into()))?;
    Ok(Json(DeliveryConfig {
        partner_id: row.id,
        slug: row.slug,
        webhook_url: row.webhook_url,
        signing_secret,
        protocol_version: row.protocol_version,
        circuit_state: row.circuit_state,
        circuit_opened_at: row.circuit_opened_at,
        consecutive_failures: row.consecutive_failures,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedDeliveryState {
    Dispatched,
    Acknowledged,
    Failed,
    DeadLettered,
    SkippedStale,
    /// Signals that the worker is probing an `open` partner after cooldown elapsed.
    HalfOpenProbe,
}

#[derive(Debug, Deserialize)]
pub struct DeliveryStatusReport {
    pub state: ReportedDeliveryState,
    #[serde(default)]
    pub attempt: i32,
    pub error: Option<String>,
    pub failure_threshold: Option<i32>,
}

/// `POST /internal/deliveries/{delivery_id}/status` — worker reports delivery results and
/// updates per-partner circuit-breaker state atomically.
pub async fn internal_report_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(delivery_id): Path<Uuid>,
    Json(body): Json<DeliveryStatusReport>,
) -> Result<StatusCode, ApiError> {
    require_internal_token(&state, &headers)?;
    let threshold = body
        .failure_threshold
        .unwrap_or(DEFAULT_CIRCUIT_THRESHOLD)
        .max(1);
    let sanitized_err = body.error.as_deref().map(sanitize_error);

    let mut tx = state.pool.begin().await?;
    let partner_id: Option<Uuid> =
        sqlx::query_scalar("SELECT partner_id FROM partner_deliveries WHERE id = $1 FOR UPDATE")
            .bind(delivery_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(partner_id) = partner_id else {
        return Err(ApiError::NotFound("delivery not found".into()));
    };

    match body.state {
        ReportedDeliveryState::HalfOpenProbe => {
            sqlx::query(
                "UPDATE partners SET circuit_state = 'half_open', updated_at = now() WHERE id = $1",
            )
            .bind(partner_id)
            .execute(&mut *tx)
            .await?;
        }
        ReportedDeliveryState::Dispatched | ReportedDeliveryState::Acknowledged => {
            let db_state = if body.state == ReportedDeliveryState::Acknowledged {
                "acknowledged"
            } else {
                "dispatched"
            };
            sqlx::query(
                r#"
                UPDATE partner_deliveries
                SET state = CASE WHEN state = 'acknowledged' THEN 'acknowledged' ELSE $2 END,
                    outcome = CASE WHEN $2 = 'acknowledged' AND outcome IS NULL THEN 'received' ELSE outcome END,
                    outcome_at = CASE WHEN $2 = 'acknowledged' AND outcome_at IS NULL THEN now() ELSE outcome_at END,
                    acknowledged_at = CASE WHEN $2 = 'acknowledged' THEN COALESCE(acknowledged_at, now()) ELSE acknowledged_at END,
                    attempts = GREATEST(attempts, $3),
                    last_error = NULL,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(delivery_id)
            .bind(db_state)
            .bind(body.attempt.max(0))
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"
                UPDATE partners
                SET circuit_state = 'closed',
                    consecutive_failures = 0,
                    circuit_opened_at = NULL,
                    last_success_at = now(),
                    last_error = NULL,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(partner_id)
            .execute(&mut *tx)
            .await?;
        }
        ReportedDeliveryState::Failed | ReportedDeliveryState::DeadLettered => {
            let db_state = if body.state == ReportedDeliveryState::DeadLettered {
                "dead_lettered"
            } else {
                "failed"
            };
            sqlx::query(
                r#"
                UPDATE partner_deliveries
                SET state = CASE WHEN state = 'acknowledged' THEN 'acknowledged' ELSE $2 END,
                    attempts = GREATEST(attempts, $3),
                    last_error = $4,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(delivery_id)
            .bind(db_state)
            .bind(body.attempt.max(0))
            .bind(&sanitized_err)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                r#"
                UPDATE partners
                SET consecutive_failures = consecutive_failures + 1,
                    circuit_state = CASE
                        WHEN circuit_state = 'half_open' OR consecutive_failures + 1 >= $2 THEN 'open'
                        ELSE circuit_state
                    END,
                    circuit_opened_at = CASE
                        WHEN circuit_state = 'half_open' OR consecutive_failures + 1 >= $2 THEN now()
                        ELSE circuit_opened_at
                    END,
                    last_failure_at = now(),
                    last_error = $3,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(partner_id)
            .bind(threshold)
            .bind(&sanitized_err)
            .execute(&mut *tx)
            .await?;
        }
        ReportedDeliveryState::SkippedStale => {
            sqlx::query(
                r#"
                UPDATE partner_deliveries
                SET state = CASE WHEN state = 'acknowledged' THEN 'acknowledged' ELSE 'skipped_stale' END,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(delivery_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- POST /api/partners/{slug}/callbacks ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallbackStatus {
    Acknowledged,
    Matched,
    Removed,
    NoMatch,
}

impl CallbackStatus {
    fn outcome_str(self) -> &'static str {
        match self {
            CallbackStatus::Acknowledged => "received",
            CallbackStatus::Matched => "matched",
            CallbackStatus::Removed => "removed",
            CallbackStatus::NoMatch => "no_match",
        }
    }

    pub fn rank(outcome: &str) -> u8 {
        match outcome {
            "received" | "no_match" | "acknowledged" => 1,
            "matched" => 2,
            "removed" => 3,
            _ => 0,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PartnerCallbackRequest {
    /// Original `event_id` from the webhook Unseen sent.
    pub event_id: Uuid,
    /// Outcome reported by the partner. Monotonic: `removed` cannot be downgraded.
    pub status: CallbackStatus,
    /// When the partner recorded this outcome.
    pub occurred_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PartnerCallbackAck {
    pub status: &'static str,
    pub outcome: String,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// Receive a signed delivery/outcome callback from a partner platform.
#[utoipa::path(
    post,
    path = "/api/partners/{slug}/callbacks",
    tag = "partners",
    params(("slug" = String, Path, description = "Partner slug")),
    request_body = PartnerCallbackRequest,
    responses(
        (status = 200, description = "Callback accepted (or duplicate / older outcome ignored)", body = PartnerCallbackAck),
        (status = 400, description = "Bad slug, missing idempotency-key, or invalid JSON", body = ErrorBody),
        (status = 401, description = "Invalid or expired HMAC signature", body = ErrorBody),
        (status = 404, description = "Unknown partner or event_id", body = ErrorBody),
    )
)]
pub async fn partner_callback(
    State(state): State<AppState>,
    ip: ClientIp,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<PartnerCallbackAck>, ApiError> {
    let slug =
        normalize_slug(&slug).ok_or_else(|| ApiError::NotFound("partner not found".into()))?;
    let row: Option<PartnerSecretRow> = sqlx::query_as(
        r#"
        SELECT id, slug, webhook_url, protocol_version, circuit_state, circuit_opened_at,
               consecutive_failures, signing_secret_enc, signing_secret_nonce,
               signing_secret_key_version
        FROM partners
        WHERE slug = $1 AND enabled = TRUE
        "#,
    )
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await?;
    let partner = row.ok_or_else(|| ApiError::NotFound("partner not found".into()))?;
    let secret = state
        .complaint_key
        .open(
            Purpose::PartnerSecret,
            partner.id,
            &Sealed {
                ciphertext: partner.signing_secret_enc,
                nonce: partner.signing_secret_nonce,
                key_version: partner.signing_secret_key_version,
            },
        )
        .map_err(|_| ApiError::Internal("could not decrypt partner signing secret".into()))?;

    verify(
        &secret,
        header_str(&headers, TIMESTAMP_HEADER),
        header_str(&headers, SIGNATURE_HEADER),
        &body,
        Utc::now().timestamp(),
        DEFAULT_TOLERANCE_SECS,
    )
    .map_err(|_| ApiError::Unauthorized("invalid or expired partner signature".into()))?;

    let _idem_key: Uuid = header_str(&headers, IDEMPOTENCY_HEADER)
        .parse()
        .map_err(|_| ApiError::BadRequest("missing or invalid idempotency-key header".into()))?;

    let payload: PartnerCallbackRequest = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid callback body: {e}")))?;

    let mut tx = state.pool.begin().await?;
    let delivery: Option<(Uuid, Uuid, Option<String>)> = sqlx::query_as(
        r#"
        SELECT id, case_id, outcome
        FROM partner_deliveries
        WHERE partner_id = $1 AND event_id = $2
        FOR UPDATE
        "#,
    )
    .bind(partner.id)
    .bind(payload.event_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((delivery_id, case_id, current_outcome)) = delivery else {
        return Err(ApiError::NotFound("delivery event not found".into()));
    };

    let incoming = payload.status.outcome_str();
    let incoming_rank = CallbackStatus::rank(incoming);
    let current_rank = current_outcome
        .as_deref()
        .map(CallbackStatus::rank)
        .unwrap_or(0);

    // Monotonic: never downgrade a higher outcome (e.g. `removed` -> `acknowledged`/`matched`).
    if incoming_rank <= current_rank {
        let kept = current_outcome.unwrap_or_else(|| incoming.to_string());
        tx.commit().await?;
        return Ok(Json(PartnerCallbackAck {
            status: "duplicate",
            outcome: kept,
        }));
    }

    sqlx::query(
        r#"
        UPDATE partner_deliveries
        SET state = 'acknowledged',
            acknowledged_at = COALESCE(acknowledged_at, now()),
            outcome = $2,
            outcome_at = $3,
            last_error = NULL,
            updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(delivery_id)
    .bind(incoming)
    .bind(payload.occurred_at)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        UPDATE partners
        SET circuit_state = 'closed',
            consecutive_failures = 0,
            circuit_opened_at = NULL,
            last_success_at = now(),
            updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(partner.id)
    .execute(&mut *tx)
    .await?;

    audit::append(
        &mut tx,
        &audit::Actor {
            kind: audit::ActorType::Partner,
            id: Some(partner.slug.clone()),
            ip_hmac: ip.hmac(&state),
        },
        "partner.callback_received",
        Some(case_id),
        json!({
            "partner": partner.slug,
            "event_id": payload.event_id,
            "outcome": incoming,
        }),
    )
    .await?;
    tx.commit().await?;

    Ok(Json(PartnerCallbackAck {
        status: "ok",
        outcome: incoming.to_string(),
    }))
}

// ---------- GET /api/review/partners ----------

#[derive(Debug, Serialize, sqlx::FromRow, ToSchema)]
pub struct PartnerHealthView {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
    pub is_sandbox: bool,
    pub enabled: bool,
    pub protocol_version: String,
    pub supported_algorithms: serde_json::Value,
    pub circuit_state: String,
    pub consecutive_failures: i32,
    pub circuit_opened_at: Option<DateTime<Utc>>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub last_failure_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub pending_count: i64,
    pub dispatched_count: i64,
    pub acknowledged_count: i64,
    pub failed_count: i64,
    pub dead_lettered_count: i64,
    pub removed_outcomes: i64,
    pub matched_outcomes: i64,
}

/// Read-only partner health & circuit-breaker view for `senior_reviewer` and `auditor`.
/// Never exposes signing secrets or webhook URLs.
#[utoipa::path(
    get,
    path = "/api/review/partners",
    tag = "review",
    security(("reviewer_session" = ["review:audit"])),
    responses(
        (status = 200, description = "Registered partners and delivery health", body = Vec<PartnerHealthView>),
        (status = 401, description = "No valid reviewer session", body = ErrorBody),
        (status = 403, description = "The session lacks `review:audit`", body = ErrorBody),
    )
)]
pub async fn review_list_partners(
    State(state): State<AppState>,
    session: ReviewerSession,
) -> Result<Json<Vec<PartnerHealthView>>, ApiError> {
    session.require(SCOPE_AUDIT)?;
    let rows: Vec<PartnerHealthView> = sqlx::query_as(
        r#"
        SELECT p.id, p.slug, p.display_name, p.is_sandbox, p.enabled,
               p.protocol_version, p.supported_algorithms,
               p.circuit_state, p.consecutive_failures, p.circuit_opened_at,
               p.last_success_at, p.last_failure_at, p.last_error,
               count(d.id) FILTER (WHERE d.state = 'pending')       AS pending_count,
               count(d.id) FILTER (WHERE d.state = 'dispatched')    AS dispatched_count,
               count(d.id) FILTER (WHERE d.state = 'acknowledged')  AS acknowledged_count,
               count(d.id) FILTER (WHERE d.state = 'failed')        AS failed_count,
               count(d.id) FILTER (WHERE d.state = 'dead_lettered') AS dead_lettered_count,
               count(d.id) FILTER (WHERE d.outcome = 'removed')     AS removed_outcomes,
               count(d.id) FILTER (WHERE d.outcome = 'matched')     AS matched_outcomes
        FROM partners p
        LEFT JOIN partner_deliveries d ON d.partner_id = p.id
        GROUP BY p.id
        ORDER BY p.is_sandbox, p.display_name
        "#,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

// ---------- Victim per-partner status summary ----------

/// Public-safe per-partner status for `/api/cases/me/status` (no URLs, secrets, or stack traces).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PartnerCaseStatus {
    pub partner_name: String,
    /// One of: `queued`, `sent`, `acknowledged`, `matched`, `removed`, `failed`.
    pub state: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct PartnerStatusRow {
    display_name: String,
    state: String,
    outcome: Option<String>,
    updated_at: DateTime<Utc>,
}

pub async fn case_partner_statuses(
    pool: &PgPool,
    case_id: Uuid,
) -> Result<Vec<PartnerCaseStatus>, sqlx::Error> {
    let rows: Vec<PartnerStatusRow> = sqlx::query_as(
        r#"
        SELECT DISTINCT ON (d.partner_id)
               p.display_name, d.state, d.outcome, d.updated_at
        FROM partner_deliveries d
        JOIN partners p ON p.id = d.partner_id
        WHERE d.case_id = $1
        ORDER BY d.partner_id, d.event_version DESC, d.updated_at DESC
        "#,
    )
    .bind(case_id)
    .fetch_all(pool)
    .await?;

    let mut out: Vec<PartnerCaseStatus> = rows
        .into_iter()
        .map(|r| {
            let state = match (r.outcome.as_deref(), r.state.as_str()) {
                (Some("removed"), _) => "removed",
                (Some("matched"), _) => "matched",
                (_, "acknowledged") => "acknowledged",
                (_, "dispatched") => "sent",
                (_, "failed" | "dead_lettered") => "failed",
                _ => "queued",
            };
            PartnerCaseStatus {
                partner_name: r.display_name,
                state: state.to_string(),
                updated_at: r.updated_at,
            }
        })
        .collect();
    out.sort_by(|a, b| a.partner_name.cmp(&b.partner_name));
    Ok(out)
}

// ---------- CLI provisioning (`unseen-api partner ...`) ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartnerCommand {
    Create {
        slug: String,
        display_name: String,
        webhook_url: String,
        is_sandbox: bool,
        protocol_version: String,
    },
    List,
    Enable {
        slug: String,
    },
    Disable {
        slug: String,
    },
    RotateSecret {
        slug: String,
    },
    ResetCircuit {
        slug: String,
    },
}

pub const CLI_USAGE: &str = "\
usage: unseen-api partner create --slug <s> --display-name <name> --webhook-url <url> [--sandbox] [--protocol-version <v>]
       unseen-api partner list
       unseen-api partner enable --slug <s>
       unseen-api partner disable --slug <s>
       unseen-api partner rotate-secret --slug <s>
       unseen-api partner reset-circuit --slug <s>";

impl PartnerCommand {
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        let Some((&sub, rest)) = args.split_first() else {
            return Err(CLI_USAGE.into());
        };
        let take_flag = |flag: &str| -> Result<String, String> {
            for i in 0..rest.len() {
                if rest[i] == flag {
                    return rest
                        .get(i + 1)
                        .map(|v| (*v).to_string())
                        .ok_or_else(|| format!("missing value for {flag}\n{CLI_USAGE}"));
                }
            }
            Err(format!("missing required flag {flag}\n{CLI_USAGE}"))
        };
        let opt_flag = |flag: &str| -> Option<String> {
            for i in 0..rest.len() {
                if rest[i] == flag {
                    return rest.get(i + 1).map(|v| (*v).to_string());
                }
            }
            None
        };
        match sub {
            "create" => {
                let slug = normalize_slug(&take_flag("--slug")?)
                    .ok_or("slug must be 1..=64 lowercase letters, digits or -")?;
                let display_name = take_flag("--display-name")?.trim().to_string();
                if display_name.is_empty() || display_name.chars().count() > 120 {
                    return Err("display name must be 1 to 120 characters".into());
                }
                let webhook_url = take_flag("--webhook-url")?.trim().to_string();
                let is_sandbox = rest.contains(&"--sandbox");
                let protocol_version = opt_flag("--protocol-version").unwrap_or_else(|| "1".into());
                Ok(PartnerCommand::Create {
                    slug,
                    display_name,
                    webhook_url,
                    is_sandbox,
                    protocol_version,
                })
            }
            "list" if rest.is_empty() => Ok(PartnerCommand::List),
            "enable" => Ok(PartnerCommand::Enable {
                slug: normalize_slug(&take_flag("--slug")?).ok_or("invalid slug")?,
            }),
            "disable" => Ok(PartnerCommand::Disable {
                slug: normalize_slug(&take_flag("--slug")?).ok_or("invalid slug")?,
            }),
            "rotate-secret" => Ok(PartnerCommand::RotateSecret {
                slug: normalize_slug(&take_flag("--slug")?).ok_or("invalid slug")?,
            }),
            "reset-circuit" => Ok(PartnerCommand::ResetCircuit {
                slug: normalize_slug(&take_flag("--slug")?).ok_or("invalid slug")?,
            }),
            _ => Err(CLI_USAGE.into()),
        }
    }
}

fn read_secret_for_cli() -> Result<String, Box<dyn std::error::Error>> {
    if let Ok(secret) = std::env::var("UNSEEN_PARTNER_SECRET")
        && !secret.trim().is_empty()
    {
        return Ok(secret);
    }
    if io::stdin().is_terminal() {
        eprint!("Partner signing secret (min 16 chars; input may echo): ");
        io::stderr().flush()?;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let secret = line.trim_end_matches(['\r', '\n']).to_string();
    if secret.len() < 16 {
        return Err("signing secret must be at least 16 characters".into());
    }
    Ok(secret)
}

#[derive(sqlx::FromRow)]
struct PartnerListRow {
    id: Uuid,
    slug: String,
    display_name: String,
    is_sandbox: bool,
    enabled: bool,
    circuit_state: String,
    consecutive_failures: i32,
}

pub async fn run_cli(
    pool: &PgPool,
    cmd: PartnerCommand,
    complaint_key: Option<&ComplaintKey>,
    ssrf_policy: &SsrfPolicy,
) -> Result<(), Box<dyn std::error::Error>> {
    let admin = audit::Actor {
        kind: audit::ActorType::Admin,
        id: Some("cli".into()),
        ip_hmac: None,
    };
    match cmd {
        PartnerCommand::Create {
            slug,
            display_name,
            webhook_url,
            is_sandbox,
            protocol_version,
        } => {
            validate_url_syntax(&webhook_url, ssrf_policy)?;
            let key = complaint_key.ok_or("COMPLAINT_ENC_KEY is required")?;
            let secret = read_secret_for_cli()?;
            let id = Uuid::new_v4();
            let sealed = key.seal(Purpose::PartnerSecret, id, secret.as_bytes())?;
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"
                INSERT INTO partners
                    (id, slug, display_name, webhook_url, is_sandbox, enabled,
                     protocol_version, signing_secret_enc, signing_secret_nonce,
                     signing_secret_key_version)
                VALUES ($1, $2, $3, $4, $5, TRUE, $6, $7, $8, $9)
                "#,
            )
            .bind(id)
            .bind(&slug)
            .bind(&display_name)
            .bind(&webhook_url)
            .bind(is_sandbox)
            .bind(&protocol_version)
            .bind(&sealed.ciphertext)
            .bind(&sealed.nonce)
            .bind(sealed.key_version)
            .execute(&mut *tx)
            .await?;
            audit::append(
                &mut tx,
                &admin,
                "partner.created",
                None,
                json!({ "partner": slug, "is_sandbox": is_sandbox }),
            )
            .await?;
            tx.commit().await?;
            println!("Created partner {slug} ({id}) sandbox={is_sandbox}");
        }
        PartnerCommand::List => {
            let rows: Vec<PartnerListRow> = sqlx::query_as(
                r#"
                SELECT id, slug, display_name, is_sandbox, enabled, circuit_state, consecutive_failures
                FROM partners
                ORDER BY is_sandbox, slug
                "#,
            )
            .fetch_all(pool)
            .await?;
            if rows.is_empty() {
                println!("No partners registered.");
                return Ok(());
            }
            for r in rows {
                println!(
                    "{}\tsandbox={}\tenabled={}\tcircuit={}\tfailures={}\t{}\t{}",
                    r.slug,
                    r.is_sandbox,
                    r.enabled,
                    r.circuit_state,
                    r.consecutive_failures,
                    r.display_name,
                    r.id
                );
            }
        }
        PartnerCommand::Enable { slug } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                "UPDATE partners SET enabled = TRUE, updated_at = now() WHERE slug = $1 RETURNING id",
            )
            .bind(&slug)
            .fetch_optional(&mut *tx)
            .await?;
            id.ok_or_else(|| format!("no partner named {slug}"))?;
            audit::append(
                &mut tx,
                &admin,
                "partner.enabled",
                None,
                json!({ "partner": slug }),
            )
            .await?;
            tx.commit().await?;
            println!("Enabled partner {slug}");
        }
        PartnerCommand::Disable { slug } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                "UPDATE partners SET enabled = FALSE, updated_at = now() WHERE slug = $1 RETURNING id",
            )
            .bind(&slug)
            .fetch_optional(&mut *tx)
            .await?;
            id.ok_or_else(|| format!("no partner named {slug}"))?;
            audit::append(
                &mut tx,
                &admin,
                "partner.disabled",
                None,
                json!({ "partner": slug }),
            )
            .await?;
            tx.commit().await?;
            println!("Disabled partner {slug}");
        }
        PartnerCommand::RotateSecret { slug } => {
            let key = complaint_key.ok_or("COMPLAINT_ENC_KEY is required")?;
            let secret = read_secret_for_cli()?;
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM partners WHERE slug = $1")
                .bind(&slug)
                .fetch_optional(&mut *tx)
                .await?;
            let id = id.ok_or_else(|| format!("no partner named {slug}"))?;
            let sealed = key.seal(Purpose::PartnerSecret, id, secret.as_bytes())?;
            sqlx::query(
                r#"
                UPDATE partners
                SET signing_secret_enc = $2,
                    signing_secret_nonce = $3,
                    signing_secret_key_version = $4,
                    updated_at = now()
                WHERE id = $1
                "#,
            )
            .bind(id)
            .bind(&sealed.ciphertext)
            .bind(&sealed.nonce)
            .bind(sealed.key_version)
            .execute(&mut *tx)
            .await?;
            audit::append(
                &mut tx,
                &admin,
                "partner.secret_rotated",
                None,
                json!({ "partner": slug }),
            )
            .await?;
            tx.commit().await?;
            println!("Rotated signing secret for partner {slug}");
        }
        PartnerCommand::ResetCircuit { slug } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE partners
                SET circuit_state = 'closed',
                    consecutive_failures = 0,
                    circuit_opened_at = NULL,
                    updated_at = now()
                WHERE slug = $1
                RETURNING id
                "#,
            )
            .bind(&slug)
            .fetch_optional(&mut *tx)
            .await?;
            id.ok_or_else(|| format!("no partner named {slug}"))?;
            audit::append(
                &mut tx,
                &admin,
                "partner.circuit_reset",
                None,
                json!({ "partner": slug }),
            )
            .await?;
            tx.commit().await?;
            println!("Reset circuit breaker for partner {slug}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_ranks_are_monotonic() {
        assert!(CallbackStatus::rank("removed") > CallbackStatus::rank("matched"));
        assert!(CallbackStatus::rank("matched") > CallbackStatus::rank("received"));
        assert_eq!(
            CallbackStatus::rank("received"),
            CallbackStatus::rank("no_match")
        );
    }

    #[test]
    fn cli_parser_covers_partner_subcommands() {
        assert_eq!(
            PartnerCommand::parse(&[
                "create",
                "--slug",
                "Demo-Net",
                "--display-name",
                "Demo Net",
                "--webhook-url",
                "https://example.com/hook",
                "--sandbox"
            ])
            .unwrap(),
            PartnerCommand::Create {
                slug: "demo-net".into(),
                display_name: "Demo Net".into(),
                webhook_url: "https://example.com/hook".into(),
                is_sandbox: true,
                protocol_version: "1".into(),
            }
        );
        assert_eq!(
            PartnerCommand::parse(&["list"]).unwrap(),
            PartnerCommand::List
        );
        assert_eq!(
            PartnerCommand::parse(&["reset-circuit", "--slug", "demo-net"]).unwrap(),
            PartnerCommand::ResetCircuit {
                slug: "demo-net".into()
            }
        );
        assert!(PartnerCommand::parse(&["create", "--slug", "bad_slug"]).is_err());
    }
}
