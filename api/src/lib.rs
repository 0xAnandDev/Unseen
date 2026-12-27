//! Unseen API: stores image fingerprints (never images), finds near-duplicates,
//! and queues a job in Redis whenever a case is added or withdrawn.
//!
//! This file builds the app; `main.rs` only reads settings and starts it.
//! Splitting it this way lets the integration tests in `tests/` run the real app.

pub mod audit;
pub mod auth;
pub mod cases;
pub mod client_ip;
pub mod complaint;
pub mod crypto;
pub mod dossier;
pub mod error;
pub mod extract;
pub mod intake;
pub mod limits;
pub mod ncrp;
pub mod openapi;
pub mod reports;
pub mod retention;
pub mod review;
pub mod reviewer;
pub mod routes;
pub mod session;

use std::time::Duration;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware,
    response::Response,
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};
use unseen_common::delivery_log::{DeliveryLogEntry, Stage};
use unseen_common::job::Job;
use unseen_common::queue::Queue;
use uuid::Uuid;

use crate::audit::Actor;
use crate::cases::{CaseStatus, Transitioned};
use crate::crypto::{ComplaintKey, check_distinct};
use crate::error::{ApiError, ErrorCode, error_response};
use crate::limits::RateLimits;
use crate::reviewer::{ReviewerApiKey, ReviewerJwtKey};
use crate::session::CaseJwtKey;

/// The largest request body the API reads: 32 KiB. A case with ten fingerprints and an
/// attestation is about 1 KiB, and a usual complaint a few KiB in any script, so this leaves plenty of room and stops memory abuse.
pub const MAX_BODY_BYTES: usize = 32 * 1024;

/// Everything a request handler needs: the database, the job queue, and the demo links.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub queue: Queue,
    pub demo: DemoLinks,
    pub web: WebSettings,
    pub cases: CaseSettings,
    pub auth: AuthSettings,
    /// Encrypts complaints and takedown reports (`COMPLAINT_ENC_KEY`).
    pub complaint_key: ComplaintKey,
}

/// Keys for signing people in.
#[derive(Clone, Debug)]
pub struct AuthSettings {
    /// Signs case session tokens (`JWT_CASE_KEY`, 64 hex characters). Changing it
    /// ends every open case session.
    pub case_jwt_key: CaseJwtKey,
    /// What reviewers sign in with (`REVIEWER_API_KEY`), kept only as a digest.
    pub reviewer_api_key: ReviewerApiKey,
    /// Signs reviewer session tokens (`JWT_REVIEWER_KEY`). Changing it ends every open
    /// reviewer session.
    pub reviewer_jwt_key: ReviewerJwtKey,
}

impl AuthSettings {
    /// Read `JWT_CASE_KEY`, `REVIEWER_API_KEY` and `JWT_REVIEWER_KEY`. All are required, and
    /// they must differ from each other and from `COMPLAINT_ENC_KEY`: the API won't start
    /// otherwise.
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| std::env::var(name).unwrap_or_default();
        let required = |name: &str| {
            Some(get(name))
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| {
                    format!("{name} must be set: 64 random hex characters (see .env.example)")
                })
        };
        let settings = AuthSettings {
            case_jwt_key: CaseJwtKey::from_hex(&required("JWT_CASE_KEY")?)?,
            reviewer_api_key: ReviewerApiKey::from_hex(&required("REVIEWER_API_KEY")?)?,
            reviewer_jwt_key: ReviewerJwtKey::from_hex(&required("JWT_REVIEWER_KEY")?)?,
        };
        check_distinct(
            &[
                "JWT_CASE_KEY",
                "COMPLAINT_ENC_KEY",
                "REVIEWER_API_KEY",
                "JWT_REVIEWER_KEY",
            ]
            .map(|name| (name, get(name))),
        )?;
        Ok(settings)
    }

    /// Random keys, for tests.
    pub fn random() -> Self {
        AuthSettings {
            case_jwt_key: CaseJwtKey::generate(),
            reviewer_api_key: ReviewerApiKey::generate(),
            reviewer_jwt_key: ReviewerJwtKey::generate(),
        }
    }
}

/// Settings for cases and the audit log.
#[derive(Clone, Default)]
pub struct CaseSettings {
    /// Sandbox (demo) cases expire this many hours after they were made (`CASE_TTL_HOURS`).
    /// `None` keeps them until withdrawn.
    pub sandbox_ttl_hours: Option<i64>,
    /// Key for the HMAC of visitors' IPs in the audit log (`AUDIT_IP_KEY`).
    /// `None` records no IP information at all.
    pub audit_ip_key: Option<Vec<u8>>,
}

impl CaseSettings {
    /// Read `CASE_TTL_HOURS` and `AUDIT_IP_KEY`. Empty counts as unset.
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        CaseSettings {
            sandbox_ttl_hours: get("CASE_TTL_HOURS").and_then(|h| h.trim().parse().ok()),
            audit_ip_key: get("AUDIT_IP_KEY").map(|k| k.trim().as_bytes().to_vec()),
        }
    }
}

/// How the API faces the internet.
#[derive(Clone, Default)]
pub struct WebSettings {
    /// Websites allowed to call the API from a browser (CORS), e.g. `https://unseen.pages.dev`.
    /// Empty means none: fine locally, where the website's dev server or nginx forwards
    /// requests so the browser never makes a cross-site call.
    pub allowed_origins: Vec<HeaderValue>,
    /// True when a hosting proxy sits in front of the API. Then the visitor's IP for rate
    /// limiting is read from `X-Forwarded-For`; otherwise everyone would share the proxy's IP.
    /// Leave false when the API is reached directly, or visitors could fake that header.
    pub behind_proxy: bool,
}

impl WebSettings {
    /// Read `ALLOWED_ORIGINS` (comma-separated) and `TRUST_PROXY` (`true`/`1`).
    pub fn from_env() -> Self {
        let allowed_origins = std::env::var("ALLOWED_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|o| o.trim().trim_end_matches('/'))
            .filter(|o| !o.is_empty())
            .filter_map(|o| match HeaderValue::from_str(o) {
                Ok(v) => Some(v),
                Err(_) => {
                    tracing::warn!(origin = o, "ignoring invalid entry in ALLOWED_ORIGINS");
                    None
                }
            })
            .collect();
        let behind_proxy = matches!(
            std::env::var("TRUST_PROXY").as_deref(),
            Ok("true") | Ok("1")
        );
        WebSettings {
            allowed_origins,
            behind_proxy,
        }
    }
}

/// Optional links used by the website's demo panel and by the mock platform.
#[derive(Clone, Default)]
pub struct DemoLinks {
    /// Base address of the mock platform, e.g. `http://localhost:9000`.
    /// When set, `POST /api/demo/upload-check` asks it whether an upload would be blocked,
    /// so the platform itself never needs to be reachable from the internet.
    pub platform_url: Option<String>,
    /// When set, the mock platform can fetch every active case from
    /// `GET /internal/active-hashes` with `authorization: Bearer <token>`,
    /// to rebuild its blocklist after a restart.
    pub internal_token: Option<String>,
    pub http: reqwest::Client,
}

impl DemoLinks {
    /// Read `PLATFORM_URL` and `INTERNAL_TOKEN` from the environment. Empty counts as unset.
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        DemoLinks {
            platform_url: get("PLATFORM_URL").map(|u| u.trim_end_matches('/').to_string()),
            internal_token: get("INTERNAL_TOKEN"),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("HTTP client settings are valid"),
        }
    }
}

/// Build the whole app (routes, rate limiting, body size cap, logging, CORS).
pub fn app(state: AppState) -> Router {
    // Per-IP rate limits, in tiers chosen by route (see `limits.rs`).
    let limits = RateLimits::new(state.web.behind_proxy);
    {
        let limits = limits.clone();
        spawn_every_minute(move || limits.forget_idle());
    }

    let api = Router::new()
        .route("/hashes", post(routes::submit_hash))
        .route("/hashes/search", post(routes::search_hash))
        .route("/hashes/{case_id}", delete(routes::withdraw_hash))
        .route("/hashes/{case_id}/deliveries", get(routes::deliveries))
        .route("/demo/upload-check", post(routes::demo_upload_check))
        .route("/cases", post(intake::create_case))
        .route("/auth/case-session", post(auth::case_session))
        .route("/cases/me", get(intake::my_case))
        .route("/cases/me/status", get(intake::case_status))
        .route("/cases/me/submit", post(intake::submit_case))
        .route("/cases/me/withdraw", post(intake::withdraw_case))
        .route("/cases/me/pin", post(intake::rotate_pin))
        .route(
            "/cases/me/complaint",
            get(complaint::my_complaint).put(complaint::save_complaint),
        )
        .route(
            "/cases/me/reports",
            get(reports::my_reports).put(reports::save_reports),
        )
        .route("/cases/me/details", delete(retention::delete_my_details))
        .route("/cases/me/dossier", get(dossier::my_dossier))
        .route("/auth/reviewer-session", post(reviewer::reviewer_session))
        .route("/review/cases", get(review::list_cases))
        .route("/review/cases/{case_number}", get(review::get_case))
        .route("/review/cases/{case_number}/decision", post(review::decide))
        .route("/openapi.json", get(openapi::openapi_json))
        // `route_layer`: only matched routes are counted, and the route is known.
        .route_layer(middleware::from_fn_with_state(limits, limits::enforce));

    // Only the listed websites may call the API from a browser.
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(state.web.allowed_origins.clone()))
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-secret-key"),
        ])
        // So the website can read Retry-After and the X-RateLimit-* headers.
        .expose_headers(limits::EXPOSED_HEADERS)
        .max_age(Duration::from_secs(3600));

    Router::new()
        .route("/health", get(routes::health))
        .route("/internal/active-hashes", get(routes::active_hashes))
        .nest("/api", api)
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(TraceLayer::new_for_http()) // logs every request
        .layer(cors)
        .with_state(state)
}

/// Unknown paths get the usual JSON error too.
async fn not_found() -> Response {
    error_response(StatusCode::NOT_FOUND, ErrorCode::NotFound, "not found")
}

/// Clean old entries out of the rate limiter's memory once a minute.
fn spawn_every_minute(task: impl Fn() + Send + 'static) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            task();
        }
    });
}

/// Expire sandbox (demo) cases created before `cutoff`, queueing a `hash.removed`
/// webhook for each so the platform unblocks them too. Keeps the public demo from
/// filling up. The case rows stay, marked `expired`.
/// Returns how many expired (at most 500 per call).
pub async fn expire_cases_before(
    state: &AppState,
    cutoff: DateTime<Utc>,
) -> Result<usize, ApiError> {
    let mut tx = state.pool.begin().await?;
    // SKIP LOCKED: a case a visitor is withdrawing right now is left for the next round.
    let due: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id FROM cases
        WHERE kind = 'sandbox' AND status = 'approved' AND created_at < $1
        ORDER BY created_at
        LIMIT 500
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .bind(cutoff)
    .fetch_all(&mut *tx)
    .await?;
    let actor = Actor::system();
    for case_id in &due {
        let moved = cases::transition(&mut tx, *case_id, None, CaseStatus::Expired, &actor).await?;
        queue_platform_event(state, *case_id, &moved).await?;
    }
    tx.commit().await?;
    Ok(due.len())
}

/// Queue the webhooks a state change calls for, one per fingerprint: all of them or none.
/// Call before committing, so the change is undone if Redis can't take the jobs.
pub async fn queue_platform_event(
    state: &AppState,
    case_id: Uuid,
    moved: &Transitioned,
) -> Result<(), ApiError> {
    let Some(event) = moved.event else {
        return Ok(());
    };
    // Written before the jobs, so "queued" always comes first in the history.
    for _ in &moved.hashes {
        let entry = DeliveryLogEntry::new(event, Stage::Queued, 0);
        if let Err(e) = state.queue.log_delivery(case_id, &entry).await {
            tracing::warn!(%case_id, error = %e, "could not record delivery history");
            break; // Redis isn't answering: don't wait for it once per fingerprint.
        }
    }
    let jobs: Vec<Job> = moved
        .hashes
        .iter()
        .map(|hash| Job::new(event, case_id, hash))
        .collect();
    // In one command: a case must never be left with only some of its fingerprints queued.
    state.queue.push_all(&jobs).await?;
    Ok(())
}
