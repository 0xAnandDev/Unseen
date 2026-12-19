//! Signing in to a case: `POST /api/auth/case-session`.
//!
//! The person sends the case number and recovery PIN they were given when the case
//! was opened, and gets a 15-minute case session token (see `session.rs`).
//!
//! - An unknown case number and a wrong PIN get the same `401`, and take about as long
//!   (an unknown case is checked against a dummy Argon2id hash).
//! - Wrong PINs are counted per case. Every [`LOCK_EVERY`]th one in a row locks the
//!   case: 15 minutes the first time, doubling each time after, never more than 24
//!   hours ([`lock_duration`]). While locked no PIN is checked at all and the answer is
//!   `429 case_locked` with `Retry-After`. A correct PIN resets the count.
//! - The attempt is counted *before* the PIN is checked, in one `UPDATE`, so a burst
//!   of parallel guesses can't slip past the lock.
//! - The route has its own rate limit tier (`auth`, 5 per minute per IP).

use std::time::Duration;

use axum::{
    Json,
    extract::State,
    http::{HeaderValue, header},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::cases::credentials;
use crate::client_ip::ClientIp;
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::session::{self, Issued};
use crate::{AppState, audit};

/// Lock the case after this many wrong PINs in a row (and again after each further
/// this many).
pub const LOCK_EVERY: i32 = 5;
/// The first lock.
pub const FIRST_LOCK: Duration = Duration::from_secs(15 * 60);
/// The longest lock.
pub const MAX_LOCK: Duration = Duration::from_secs(24 * 3600);

/// Same answer for an unknown case and a wrong PIN.
pub const WRONG_CREDENTIALS: &str = "wrong case number or recovery PIN";

/// How long the case is locked after `failures` wrong PINs in a row: `None` unless
/// `failures` is a multiple of [`LOCK_EVERY`]; then 15 min, 30 min, 1 h, 2 h, ... up
/// to 24 h. The SQL in [`case_session`] computes the same.
pub fn lock_duration(failures: i32) -> Option<Duration> {
    if failures <= 0 || failures % LOCK_EVERY != 0 {
        return None;
    }
    let doublings = (failures / LOCK_EVERY - 1).min(20) as u32;
    Some((FIRST_LOCK * 2u32.pow(doublings)).min(MAX_LOCK))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CaseCredentials {
    /// Any case, dashes optional.
    #[schema(example = "UNS-7K4Q-9M2X-ZP3D")]
    pub case_number: String,
    /// Any case, dashes optional; `I`/`L` read as `1`, `O` as `0`.
    #[schema(example = "8F3K-Q2MZ-7TND-W1XA")]
    pub recovery_pin: String,
}

/// A case session token.
#[derive(Debug, Serialize, ToSchema)]
pub struct CaseSessionToken {
    /// A JWT (`HS256`, `aud` = `unseen-case`, `sub` = case ID, `scope` = `["case:read", "case:write"]`).
    /// Send it as `Authorization: Bearer <access_token>`.
    pub access_token: String,
    /// Always `Bearer`.
    #[schema(example = "Bearer")]
    pub token_type: &'static str,
    /// Seconds until it expires: 900.
    #[schema(example = 900)]
    pub expires_in: i64,
}

impl CaseSessionToken {
    pub fn from_issued(issued: &Issued) -> Self {
        CaseSessionToken {
            access_token: issued.token.clone(),
            token_type: "Bearer",
            expires_in: issued.claims.exp - issued.claims.iat,
        }
    }
}

/// `Cache-Control: no-store`, for answers that carry a token or PIN.
pub const NO_STORE: [(header::HeaderName, HeaderValue); 1] =
    [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];

/// The row the attempt `UPDATE` returns.
#[derive(sqlx::FromRow)]
struct Attempt {
    id: Uuid,
    pin_hash: String,
    failed_pin_attempts: i32,
    locked_until: Option<DateTime<Utc>>,
    pin_rotated_at: Option<DateTime<Utc>>,
}

/// Sign in with the case number and recovery PIN. Returns a 15-minute case session token.
#[utoipa::path(
    post,
    path = "/api/auth/case-session",
    tag = "cases",
    request_body = CaseCredentials,
    responses(
        (status = 200, description = "Signed in", body = CaseSessionToken,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "Unknown case number or wrong PIN, same answer for both (`code`: `unauthorized`)", body = ErrorBody),
        (status = 422, description = "The body has the wrong shape", body = ErrorBody),
        (status = 429, description = "Too many requests from this address (`rate_limited`), or too many wrong PINs for this case (`case_locked`: 15 minutes after 5, doubling up to 24 hours). See `Retry-After`", body = ErrorBody,
            headers(("Retry-After" = u64, description = "Seconds until sign-in is possible again"))),
    )
)]
pub async fn case_session(
    State(state): State<AppState>,
    ip: ClientIp,
    Body(body): Body<CaseCredentials>,
) -> Result<
    (
        [(header::HeaderName, HeaderValue); 1],
        Json<CaseSessionToken>,
    ),
    ApiError,
> {
    let Some(number) = credentials::normalize_case_number(&body.case_number) else {
        return Err(wrong_credentials(body.recovery_pin).await);
    };

    // Count the attempt first (as if it will fail) and, if this makes a multiple of
    // LOCK_EVERY, lock the case right away. A locked case matches nothing here.
    let attempt: Option<Attempt> = sqlx::query_as(
        r#"
        UPDATE cases SET
            failed_pin_attempts = failed_pin_attempts + 1,
            locked_until = CASE
                WHEN (failed_pin_attempts + 1) % $2 = 0 THEN now() + make_interval(secs =>
                    LEAST($3::float8 * power(2, LEAST((failed_pin_attempts + 1) / $2 - 1, 20)), $4::float8))
                ELSE locked_until
            END
        WHERE case_number = $1 AND kind = 'intake'
          AND (locked_until IS NULL OR locked_until <= now())
        RETURNING id, pin_hash, failed_pin_attempts, locked_until, pin_rotated_at
        "#,
    )
    .bind(&number)
    .bind(LOCK_EVERY)
    .bind(FIRST_LOCK.as_secs_f64())
    .bind(MAX_LOCK.as_secs_f64())
    .fetch_optional(&state.pool)
    .await?;

    let Some(attempt) = attempt else {
        // Locked, or no such case.
        let wait: Option<i64> = sqlx::query_scalar(
            r#"
            SELECT CEIL(EXTRACT(EPOCH FROM locked_until - now()))::int8
            FROM cases
            WHERE case_number = $1 AND kind = 'intake' AND locked_until > now()
            "#,
        )
        .bind(&number)
        .fetch_optional(&state.pool)
        .await?;
        return Err(match wait {
            Some(secs) => ApiError::CaseLocked {
                retry_after_secs: secs.max(1) as u64,
            },
            None => wrong_credentials(body.recovery_pin).await,
        });
    };

    let ok = {
        let pin = body.recovery_pin;
        let stored = attempt.pin_hash.clone();
        tokio::task::spawn_blocking(move || credentials::verify_pin(&pin, Some(&stored)))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
    };
    let actor = ip.victim(&state);

    if !ok {
        // The UPDATE above already counted it; if it also locked the case, say so now.
        if let Some(until) = attempt.locked_until.filter(|u| *u > Utc::now()) {
            let mut tx = state.pool.begin().await?;
            audit::append(
                &mut tx,
                &actor,
                "case.locked",
                Some(attempt.id),
                json!({
                    "failed_pin_attempts": attempt.failed_pin_attempts,
                    "locked_until": until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                }),
            )
            .await?;
            tx.commit().await?;
            tracing::warn!(case_id = %attempt.id, failures = attempt.failed_pin_attempts, "case locked after wrong PINs");
            let secs = (until - Utc::now()).num_milliseconds().max(0) as u64;
            return Err(ApiError::CaseLocked {
                retry_after_secs: secs.div_ceil(1000).max(1),
            });
        }
        return Err(ApiError::Unauthorized(WRONG_CREDENTIALS.into()));
    }

    let issued = session::issue(
        &state.auth.case_jwt_key,
        attempt.id,
        session::pin_version(attempt.pin_rotated_at),
        Utc::now().timestamp(),
    );
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE cases SET failed_pin_attempts = 0, locked_until = NULL WHERE id = $1")
        .bind(attempt.id)
        .execute(&mut *tx)
        .await?;
    audit::append(
        &mut tx,
        &actor,
        "case.session_started",
        Some(attempt.id),
        json!({ "jti": issued.claims.jti, "expires_in": session::SESSION_SECS }),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(case_id = %attempt.id, "case session started");
    Ok((NO_STORE, Json(CaseSessionToken::from_issued(&issued))))
}

/// Spend the same Argon2id work as a real check, then answer like a wrong PIN.
async fn wrong_credentials(pin: String) -> ApiError {
    let _ = tokio::task::spawn_blocking(move || credentials::verify_pin(&pin, None)).await;
    ApiError::Unauthorized(WRONG_CREDENTIALS.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_start_at_15_minutes_and_double_up_to_a_day() {
        let minutes = |n| lock_duration(n).map(|d| d.as_secs() / 60);
        assert_eq!(minutes(0), None);
        assert_eq!(minutes(1), None);
        assert_eq!(minutes(4), None);
        assert_eq!(minutes(5), Some(15));
        assert_eq!(minutes(6), None, "only every 5th failure locks");
        assert_eq!(minutes(10), Some(30));
        assert_eq!(minutes(15), Some(60));
        assert_eq!(minutes(20), Some(120));
        assert_eq!(minutes(35), Some(15 * 64)); // 16 h
        assert_eq!(minutes(40), Some(24 * 60), "capped at 24 h");
        assert_eq!(minutes(500), Some(24 * 60));
        assert_eq!(
            minutes(i32::MAX - i32::MAX % 5),
            Some(24 * 60),
            "no overflow"
        );
    }
}
