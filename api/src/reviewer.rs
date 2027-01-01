//! Individual reviewer accounts, RBAC, optional TOTP MFA, sessions, and CLI provisioning.
//!
//! The shared `REVIEWER_API_KEY` login path is retired. Every reviewer signs in at
//! `POST /api/auth/reviewer-session` with `{ username, password, totp_code? }` and gets a
//! 15-minute HS256 JWT signed with `JWT_REVIEWER_KEY` (kept in memory only on the client):
//!
//! ```text
//! claims  { "aud": "unseen-reviewer", "sub": "<reviewers.id uuid>",
//!           "username": "asha.r", "role": "senior_reviewer", "ver": 1,
//!           "scope": ["review:read", "review:write", "review:approve_second", "review:audit"],
//!           "jti": "<random uuid>", "iat": 1766170000, "exp": 1766170900 }
//! ```
//!
//! Every `/api/review/*` request checks the `reviewers` row in PostgreSQL so suspending an
//! account, changing its role, resetting its password, or enrolling TOTP revokes live tokens
//! immediately. Account management is strictly CLI-only (`unseen-api reviewer ...`).

use std::io::{self, IsTerminal, Write};
use std::sync::LazyLock;

use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{HeaderName, HeaderValue, request::Parts},
};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use totp_rs::{Algorithm as TotpAlgorithm, Builder, Secret, Totp};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{FIRST_LOCK, LOCK_EVERY, MAX_LOCK, NO_STORE};
use crate::client_ip::ClientIp;
use crate::crypto::{ComplaintKey, Purpose, Sealed, key_from_hex};
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::session::{TokenError, bearer_token, check_lifetime, open_jwt, sign_jwt};
use crate::{AppState, audit};

/// The `aud` claim of every reviewer session token.
pub const AUDIENCE: &str = "unseen-reviewer";
/// How long a session lasts: 15 minutes.
pub const SESSION_SECS: i64 = 15 * 60;
/// See the queue (and for reviewers/senior reviewers, open individual cases).
pub const SCOPE_READ: &str = "review:read";
/// Reject cases, approve standard cases, or record a first dual-control approval.
pub const SCOPE_WRITE: &str = "review:write";
/// Finalize a second-person approval on a dual-control case.
pub const SCOPE_APPROVE_SECOND: &str = "review:approve_second";
/// Read-only access to `GET /api/review/audit`.
pub const SCOPE_AUDIT: &str = "review:audit";
/// Longest `username`.
pub const MAX_USERNAME: usize = 64;
/// Minimum password length for reviewer accounts.
pub const MIN_PASSWORD_LEN: usize = 12;
/// Maximum password length for reviewer accounts.
pub const MAX_PASSWORD_LEN: usize = 256;
/// Same error wording for unknown username, suspended account, and wrong password.
pub const WRONG_CREDENTIALS: &str = "wrong username or password";
/// TOTP issuer shown in authenticator apps.
pub const TOTP_ISSUER: &str = "Unseen";

/// A real Argon2id hash of a password nobody has, used to equalize work on unknown usernames.
static DUMMY_PASSWORD_HASH: LazyLock<String> = LazyLock::new(|| {
    hash_password("unseen-dummy-password-never-used-0000").expect("hashing works")
});

fn argon2() -> Argon2<'static> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
}

/// Argon2id PHC string (`$argon2id$v=19$m=19456,t=2,p=1$...`) using the same parameters as
/// recovery PINs in `cases::credentials`. Slow on purpose: call from `spawn_blocking`.
pub fn hash_password(password: &str) -> Result<String, String> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        ));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(format!("password must be at most {MAX_PASSWORD_LEN} bytes"));
    }
    argon2()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| format!("could not hash password: {e}"))
}

/// Verify `password` against `stored`. When `stored` is `None` (unknown/suspended user),
/// performs the same Argon2id work and returns `false`. Call from `spawn_blocking`.
pub fn verify_password(password: &str, stored: Option<&str>) -> bool {
    let hash = stored.unwrap_or(DUMMY_PASSWORD_HASH.as_str());
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    let ok = argon2()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok();
    ok && stored.is_some()
}

/// Reviewer RBAC roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerRole {
    /// Queue, inspect cases, reject, approve standard cases, record first approval on dual-control cases.
    Reviewer,
    /// Everything `reviewer` can do, plus finalize second approvals and read `/api/review/audit`.
    SeniorReviewer,
    /// Read-only access to `/api/review/audit` and minimal queue metadata (no decryption, no decisions).
    Auditor,
}

impl ReviewerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewerRole::Reviewer => "reviewer",
            ReviewerRole::SeniorReviewer => "senior_reviewer",
            ReviewerRole::Auditor => "auditor",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim() {
            "reviewer" => Some(ReviewerRole::Reviewer),
            "senior_reviewer" => Some(ReviewerRole::SeniorReviewer),
            "auditor" => Some(ReviewerRole::Auditor),
            _ => None,
        }
    }

    pub fn scopes(self) -> Vec<String> {
        match self {
            ReviewerRole::Reviewer => vec![SCOPE_READ.into(), SCOPE_WRITE.into()],
            ReviewerRole::SeniorReviewer => vec![
                SCOPE_READ.into(),
                SCOPE_WRITE.into(),
                SCOPE_APPROVE_SECOND.into(),
                SCOPE_AUDIT.into(),
            ],
            ReviewerRole::Auditor => vec![SCOPE_READ.into(), SCOPE_AUDIT.into()],
        }
    }
}

/// The 32-byte key that signs reviewer sessions (`JWT_REVIEWER_KEY`, 64 hex characters).
#[derive(Clone)]
pub struct ReviewerJwtKey([u8; 32]);

impl ReviewerJwtKey {
    pub fn from_hex(input: &str) -> Result<Self, String> {
        key_from_hex("JWT_REVIEWER_KEY", input).map(ReviewerJwtKey)
    }

    /// A fresh random key, for tests.
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        ReviewerJwtKey(key)
    }
}

impl std::fmt::Debug for ReviewerJwtKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReviewerJwtKey(<redacted>)")
    }
}

/// Build an RFC 6238 TOTP verifier/generator (SHA-1, 6 digits, 30 s step, skew 1).
pub fn build_totp(secret_bytes: &[u8], username: &str) -> Result<Totp, String> {
    let secret = Secret::from(secret_bytes.to_vec());
    Builder::new()
        .with_algorithm(TotpAlgorithm::SHA1)
        .with_digits(6)
        .with_step_duration(30)
        .with_skew(1)
        .with_secret(secret)
        .with_account_name(username)
        .with_issuer(Some(TOTP_ISSUER))
        .build()
        .map_err(|e| format!("could not build TOTP: {e}"))
}

/// Generate a fresh random TOTP secret for `username`, returning `(raw_bytes, base32, otpauth_uri)`.
pub fn generate_totp(username: &str) -> Result<(Vec<u8>, String, String), String> {
    let mut raw = [0u8; 20];
    rand::rng().fill_bytes(&mut raw);
    let secret = Secret::new_stack(raw);
    let base32 = secret.to_base32();
    let totp = build_totp(&raw, username)?;
    let url = totp
        .to_url()
        .map_err(|e| format!("could not build otpauth URI: {e}"))?;
    Ok((raw.to_vec(), base32, url))
}

/// Verify a 6-digit TOTP code at Unix timestamp `now_secs`, rejecting any step already used.
/// Returns the matched step (`Some(step)`) on success.
pub fn verify_totp_step(
    secret_bytes: &[u8],
    username: &str,
    code: &str,
    now_secs: u64,
    last_step: Option<i64>,
) -> Option<i64> {
    let clean: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.len() != 6 || !clean.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let totp = build_totp(secret_bytes, username).ok()?;
    let step = totp.check(&clean, now_secs)? as i64;
    if last_step.is_some_and(|prev| step <= prev) {
        return None;
    }
    Some(step)
}

/// What a reviewer session token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerClaims {
    /// Always [`AUDIENCE`].
    pub aud: String,
    /// Immutable `reviewers.id` UUID string.
    pub sub: String,
    /// Lowercase username at issue time.
    pub username: String,
    /// Reviewer role at issue time.
    pub role: ReviewerRole,
    /// `reviewers.token_version` at issue time. Checked against the DB on every request.
    pub ver: i32,
    /// Scopes granted to the session.
    pub scope: Vec<String>,
    /// A random ID for this token, also written to the audit log at sign-in.
    pub jti: Uuid,
    /// Issued at (Unix seconds).
    pub iat: i64,
    /// Expires at (Unix seconds).
    pub exp: i64,
}

/// The claims of a new session, valid for [`SESSION_SECS`] from `now` (Unix seconds).
pub fn new_claims(
    id: Uuid,
    username: &str,
    role: ReviewerRole,
    token_version: i32,
    now: i64,
) -> ReviewerClaims {
    ReviewerClaims {
        aud: AUDIENCE.into(),
        sub: id.to_string(),
        username: username.into(),
        role,
        ver: token_version,
        scope: role.scopes(),
        jti: Uuid::new_v4(),
        iat: now,
        exp: now + SESSION_SECS,
    }
}

/// The compact JWT for `claims`.
pub fn sign(key: &ReviewerJwtKey, claims: &ReviewerClaims) -> String {
    sign_jwt(&key.0, claims)
}

/// Check a token's form, algorithm, signature, audience and lifetime at `now` (Unix seconds).
pub fn verify(key: &ReviewerJwtKey, token: &str, now: i64) -> Result<ReviewerClaims, TokenError> {
    let claims: ReviewerClaims = open_jwt(&key.0, token)?;
    if claims.aud != AUDIENCE {
        return Err(TokenError::Audience);
    }
    check_lifetime(claims.iat, claims.exp, now)?;
    Ok(claims)
}

/// A signed-in, verified active reviewer from `Authorization: Bearer <token>`.
///
/// Refuses (`401 invalid_token`) a missing, malformed, wrongly signed, expired, or revoked
/// token (suspended account, changed `token_version`, or changed role).
#[derive(Debug, Clone)]
pub struct ReviewerSession {
    pub id: Uuid,
    pub username: String,
    pub role: ReviewerRole,
    pub claims: ReviewerClaims,
}

impl ReviewerSession {
    /// `403 insufficient_scope` unless the token carries `scope`.
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        if self.claims.scope.iter().any(|s| s == scope) {
            Ok(())
        } else {
            Err(ApiError::InsufficientScope(format!(
                "your role ({}) does not allow this action (needs {scope})",
                self.role.as_str()
            )))
        }
    }

    /// `403 insufficient_scope` unless the reviewer's role is listed in `allowed`.
    pub fn require_role(&self, allowed: &[ReviewerRole]) -> Result<(), ApiError> {
        if allowed.contains(&self.role) {
            Ok(())
        } else {
            Err(ApiError::InsufficientScope(format!(
                "your role ({}) does not allow this action",
                self.role.as_str()
            )))
        }
    }
}

#[derive(sqlx::FromRow)]
struct SessionCheckRow {
    username: String,
    role: String,
    status: String,
    token_version: i32,
}

impl FromRequestParts<AppState> for ReviewerSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = bearer_token(parts).ok_or_else(|| {
            ApiError::InvalidToken(
                "sign in first: send the reviewer session token as Authorization: Bearer <token>"
                    .into(),
            )
        })?;
        let claims =
            verify(&state.auth.reviewer_jwt_key, token, Utc::now().timestamp()).map_err(|e| {
                tracing::debug!(reason = %e, "reviewer session token refused");
                ApiError::InvalidToken(match e {
                    TokenError::Expired => "the session has expired, sign in again".into(),
                    _ => "invalid session token, sign in again".into(),
                })
            })?;
        let reviewer_id: Uuid = claims
            .sub
            .parse()
            .map_err(|_| ApiError::InvalidToken("invalid session token, sign in again".into()))?;
        let row: Option<SessionCheckRow> = sqlx::query_as(
            "SELECT username, role, status, token_version FROM reviewers WHERE id = $1",
        )
        .bind(reviewer_id)
        .fetch_optional(&state.pool)
        .await?;
        let Some(row) = row else {
            return Err(ApiError::InvalidToken(
                "your session is no longer valid, sign in again".into(),
            ));
        };
        let Some(db_role) = ReviewerRole::parse(&row.role) else {
            return Err(ApiError::InvalidToken(
                "your session is no longer valid, sign in again".into(),
            ));
        };
        if row.status != "active" || row.token_version != claims.ver || db_role != claims.role {
            return Err(ApiError::InvalidToken(
                "your session was revoked, sign in again".into(),
            ));
        }
        Ok(ReviewerSession {
            id: reviewer_id,
            username: row.username,
            role: db_role,
            claims,
        })
    }
}

/// Trimmed and lowercased. Letters, digits and `. _ - @` only: goes into the audit log as is.
pub fn normalize_username(input: &str) -> Option<String> {
    let id = input.trim().to_ascii_lowercase();
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._-@".contains(c);
    (!id.is_empty() && id.len() <= MAX_USERNAME && id.chars().all(allowed)).then_some(id)
}

// ---------- POST /api/auth/reviewer-session ----------

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewerCredentials {
    /// Reviewer username (1 to 64 letters, digits or `. _ - @`; stored lowercase).
    #[schema(example = "asha.r", min_length = 1, max_length = 64)]
    pub username: String,
    /// Reviewer account password.
    pub password: String,
    /// 6-digit TOTP authenticator code. Required when the account has MFA enabled.
    #[schema(example = "123456")]
    pub totp_code: Option<String>,
}

/// A reviewer session token.
#[derive(Serialize, ToSchema)]
pub struct ReviewerSessionToken {
    /// A JWT (`HS256`, `aud` = `unseen-reviewer`, `sub` = immutable reviewer UUID).
    /// Send it as `Authorization: Bearer <access_token>`.
    pub access_token: String,
    /// Always `Bearer`.
    #[schema(example = "Bearer")]
    pub token_type: &'static str,
    /// Seconds until it expires: 900.
    #[schema(example = 900)]
    pub expires_in: i64,
    /// Immutable reviewer UUID.
    pub reviewer_id: Uuid,
    /// Reviewer username (lowercase).
    #[schema(example = "asha.r")]
    pub username: String,
    /// Assigned RBAC role.
    pub role: ReviewerRole,
    /// Scopes granted to this session.
    pub scopes: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Attempt {
    id: Uuid,
    username: String,
    role: String,
    password_hash: String,
    totp_secret_enc: Option<Vec<u8>>,
    totp_nonce: Option<Vec<u8>>,
    totp_key_version: Option<i16>,
    totp_enabled: bool,
    totp_last_step: Option<i64>,
    token_version: i32,
    failed_attempts: i32,
    locked_until: Option<DateTime<Utc>>,
}

/// Sign in as an individual reviewer. Returns a 15-minute reviewer session token.
#[utoipa::path(
    post,
    path = "/api/auth/reviewer-session",
    tag = "review",
    request_body = ReviewerCredentials,
    responses(
        (status = 200, description = "Signed in", body = ReviewerSessionToken,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 401, description = "Wrong username or password (`unauthorized`), or authenticator code required (`mfa_required`)", body = ErrorBody),
        (status = 422, description = "The body has the wrong shape", body = ErrorBody),
        (status = 429, description = "Too many requests from this address (`rate_limited`), or account locked after failed attempts (`account_locked`). See `Retry-After`", body = ErrorBody,
            headers(("Retry-After" = u64, description = "Seconds until sign-in is possible again"))),
    )
)]
pub async fn reviewer_session(
    State(state): State<AppState>,
    ip: ClientIp,
    Body(body): Body<ReviewerCredentials>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<ReviewerSessionToken>), ApiError> {
    let Some(username) = normalize_username(&body.username) else {
        return Err(wrong_credentials(body.password).await);
    };

    // Count the attempt first (exact same race-free pattern as case_session).
    let attempt: Option<Attempt> = sqlx::query_as(
        r#"
        UPDATE reviewers SET
            failed_attempts = failed_attempts + 1,
            locked_until = CASE
                WHEN (failed_attempts + 1) % $2 = 0 THEN now() + make_interval(secs =>
                    LEAST($3::float8 * power(2, LEAST((failed_attempts + 1) / $2 - 1, 20)), $4::float8))
                ELSE locked_until
            END
        WHERE username = $1 AND status = 'active'
          AND (locked_until IS NULL OR locked_until <= now())
        RETURNING id, username, role, password_hash,
                  totp_secret_enc, totp_nonce, totp_key_version, totp_enabled, totp_last_step,
                  token_version, failed_attempts, locked_until
        "#,
    )
    .bind(&username)
    .bind(LOCK_EVERY)
    .bind(FIRST_LOCK.as_secs_f64())
    .bind(MAX_LOCK.as_secs_f64())
    .fetch_optional(&state.pool)
    .await?;

    let Some(attempt) = attempt else {
        let wait: Option<i64> = sqlx::query_scalar(
            r#"
            SELECT CEIL(EXTRACT(EPOCH FROM locked_until - now()))::int8
            FROM reviewers
            WHERE username = $1 AND status = 'active' AND locked_until > now()
            "#,
        )
        .bind(&username)
        .fetch_optional(&state.pool)
        .await?;
        return Err(match wait {
            Some(secs) => ApiError::AccountLocked {
                retry_after_secs: secs.max(1) as u64,
            },
            None => wrong_credentials(body.password).await,
        });
    };

    let password_ok = {
        let pw = body.password;
        let stored = attempt.password_hash.clone();
        tokio::task::spawn_blocking(move || verify_password(&pw, Some(&stored)))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
    };
    let actor = ip.reviewer(&state, &attempt.username);

    if !password_ok {
        return Err(handle_failed_attempt(&state, &attempt, &actor, WRONG_CREDENTIALS).await?);
    }

    let mut accepted_step: Option<i64> = None;
    if attempt.totp_enabled {
        let code = body
            .totp_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty());
        let Some(code) = code else {
            // Password was right: don't burn a lockout attempt just for asking for the MFA code.
            sqlx::query(
                r#"
                UPDATE reviewers
                SET failed_attempts = GREATEST(failed_attempts - 1, 0),
                    locked_until = CASE
                        WHEN GREATEST(failed_attempts - 1, 0) % $2 <> 0 THEN NULL
                        ELSE locked_until
                    END
                WHERE id = $1
                "#,
            )
            .bind(attempt.id)
            .bind(LOCK_EVERY)
            .execute(&state.pool)
            .await?;
            return Err(ApiError::MfaRequired(
                "enter your 6-digit authenticator code".into(),
            ));
        };
        let (Some(ciphertext), Some(nonce), Some(key_version)) = (
            attempt.totp_secret_enc.clone(),
            attempt.totp_nonce.clone(),
            attempt.totp_key_version,
        ) else {
            return Err(ApiError::Internal(
                "reviewer TOTP configuration is incomplete".into(),
            ));
        };
        let secret = state
            .complaint_key
            .open(
                Purpose::ReviewerTotp,
                attempt.id,
                &Sealed {
                    ciphertext,
                    nonce,
                    key_version,
                },
            )
            .map_err(|_| ApiError::Internal("could not decrypt reviewer TOTP secret".into()))?;
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let Some(step) = verify_totp_step(
            &secret,
            &attempt.username,
            code,
            now_secs,
            attempt.totp_last_step,
        ) else {
            return Err(handle_failed_attempt(
                &state,
                &attempt,
                &actor,
                "invalid or already used authenticator code",
            )
            .await?);
        };
        accepted_step = Some(step);
    }

    let role = ReviewerRole::parse(&attempt.role)
        .ok_or_else(|| ApiError::Internal("invalid reviewer role in database".into()))?;
    let claims = new_claims(
        attempt.id,
        &attempt.username,
        role,
        attempt.token_version,
        Utc::now().timestamp(),
    );

    let mut tx = state.pool.begin().await?;
    if let Some(step) = accepted_step {
        let updated = sqlx::query(
            r#"
            UPDATE reviewers
            SET failed_attempts = 0, locked_until = NULL, totp_last_step = $2
            WHERE id = $1 AND (totp_last_step IS NULL OR totp_last_step < $2)
            "#,
        )
        .bind(attempt.id)
        .bind(step)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            tx.rollback().await?;
            return Err(ApiError::Unauthorized(
                "invalid or already used authenticator code".into(),
            ));
        }
    } else {
        sqlx::query("UPDATE reviewers SET failed_attempts = 0, locked_until = NULL WHERE id = $1")
            .bind(attempt.id)
            .execute(&mut *tx)
            .await?;
    }

    audit::append(
        &mut tx,
        &actor,
        "reviewer.session_started",
        None,
        json!({
            "reviewer_id": attempt.id,
            "username": attempt.username,
            "role": role.as_str(),
            "jti": claims.jti,
            "expires_in": SESSION_SECS,
            "mfa": attempt.totp_enabled,
        }),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(reviewer_id = %attempt.id, username = %attempt.username, role = role.as_str(), "reviewer session started");
    let scopes = claims.scope.clone();
    Ok((
        NO_STORE,
        Json(ReviewerSessionToken {
            access_token: sign(&state.auth.reviewer_jwt_key, &claims),
            token_type: "Bearer",
            expires_in: SESSION_SECS,
            reviewer_id: attempt.id,
            username: attempt.username,
            role,
            scopes,
        }),
    ))
}

async fn handle_failed_attempt(
    state: &AppState,
    attempt: &Attempt,
    actor: &audit::Actor,
    message: &str,
) -> Result<ApiError, ApiError> {
    if let Some(until) = attempt.locked_until.filter(|u| *u > Utc::now()) {
        let mut tx = state.pool.begin().await?;
        audit::append(
            &mut tx,
            actor,
            "reviewer.locked",
            None,
            json!({
                "reviewer_id": attempt.id,
                "username": attempt.username,
                "failed_attempts": attempt.failed_attempts,
                "locked_until": until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            }),
        )
        .await?;
        tx.commit().await?;
        tracing::warn!(
            reviewer_id = %attempt.id,
            username = %attempt.username,
            failures = attempt.failed_attempts,
            "reviewer account locked after failed sign-in attempts"
        );
        let secs = (until - Utc::now()).num_milliseconds().max(0) as u64;
        return Ok(ApiError::AccountLocked {
            retry_after_secs: secs.div_ceil(1000).max(1),
        });
    }
    Ok(ApiError::Unauthorized(message.into()))
}

/// Spend the same Argon2id work as a real check, then answer like wrong credentials.
async fn wrong_credentials(password: String) -> ApiError {
    let _ = tokio::task::spawn_blocking(move || verify_password(&password, None)).await;
    ApiError::Unauthorized(WRONG_CREDENTIALS.into())
}

// ---------- CLI provisioning (`unseen-api reviewer ...`) ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewerCommand {
    Create {
        username: String,
        display_name: String,
        role: ReviewerRole,
    },
    List,
    Suspend {
        username: String,
    },
    Activate {
        username: String,
    },
    ResetPassword {
        username: String,
    },
    EnrollTotp {
        username: String,
    },
    SetRole {
        username: String,
        role: ReviewerRole,
    },
}

pub const CLI_USAGE: &str = "\
usage: unseen-api reviewer create --username <u> --display-name <name> --role <reviewer|senior_reviewer|auditor>
       unseen-api reviewer list
       unseen-api reviewer suspend --username <u>
       unseen-api reviewer activate --username <u>
       unseen-api reviewer reset-password --username <u>
       unseen-api reviewer enroll-totp --username <u>
       unseen-api reviewer set-role --username <u> --role <reviewer|senior_reviewer|auditor>";

impl ReviewerCommand {
    /// Parse arguments after `unseen-api reviewer`. Never accepts plaintext passwords as flags.
    pub fn parse(args: &[&str]) -> Result<Self, String> {
        let mut iter = args.iter().copied();
        let sub = iter.next().ok_or_else(|| CLI_USAGE.to_string())?;
        let take_flag = |flag: &str, rest: &[&str]| -> Result<String, String> {
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == flag {
                    return rest
                        .get(i + 1)
                        .map(|v| (*v).to_string())
                        .ok_or_else(|| format!("missing value for {flag}\n{CLI_USAGE}"));
                }
                i += 1;
            }
            Err(format!("missing required flag {flag}\n{CLI_USAGE}"))
        };
        let rest: Vec<&str> = iter.collect();
        match sub {
            "create" => {
                let username = take_flag("--username", &rest)?;
                let display_name = take_flag("--display-name", &rest)?;
                let role_raw = take_flag("--role", &rest)?;
                let username = normalize_username(&username).ok_or_else(|| {
                    format!("invalid username (1..={MAX_USERNAME} of a-z 0-9 . _ - @)")
                })?;
                let display_name = display_name.trim().to_string();
                if display_name.is_empty() || display_name.chars().count() > 120 {
                    return Err("display name must be 1 to 120 characters".into());
                }
                let role = ReviewerRole::parse(&role_raw).ok_or_else(|| {
                    "role must be reviewer, senior_reviewer or auditor".to_string()
                })?;
                Ok(ReviewerCommand::Create {
                    username,
                    display_name,
                    role,
                })
            }
            "list" if rest.is_empty() => Ok(ReviewerCommand::List),
            "suspend" => Ok(ReviewerCommand::Suspend {
                username: normalize_username(&take_flag("--username", &rest)?)
                    .ok_or("invalid username")?,
            }),
            "activate" => Ok(ReviewerCommand::Activate {
                username: normalize_username(&take_flag("--username", &rest)?)
                    .ok_or("invalid username")?,
            }),
            "reset-password" => Ok(ReviewerCommand::ResetPassword {
                username: normalize_username(&take_flag("--username", &rest)?)
                    .ok_or("invalid username")?,
            }),
            "enroll-totp" => Ok(ReviewerCommand::EnrollTotp {
                username: normalize_username(&take_flag("--username", &rest)?)
                    .ok_or("invalid username")?,
            }),
            "set-role" => {
                let username = normalize_username(&take_flag("--username", &rest)?)
                    .ok_or("invalid username")?;
                let role = ReviewerRole::parse(&take_flag("--role", &rest)?)
                    .ok_or("role must be reviewer, senior_reviewer or auditor")?;
                Ok(ReviewerCommand::SetRole { username, role })
            }
            _ => Err(CLI_USAGE.into()),
        }
    }
}

fn read_password_for_cli() -> Result<String, Box<dyn std::error::Error>> {
    if let Ok(pw) = std::env::var("UNSEEN_REVIEWER_PASSWORD")
        && !pw.is_empty()
    {
        return Ok(pw);
    }
    if io::stdin().is_terminal() {
        eprint!("Password (min {MIN_PASSWORD_LEN} chars; input may echo in this terminal): ");
        io::stderr().flush()?;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let pw = line.trim_end_matches(['\r', '\n']).to_string();
    if pw.is_empty() {
        return Err("password is required (pipe via stdin or set UNSEEN_REVIEWER_PASSWORD)".into());
    }
    Ok(pw)
}

#[derive(sqlx::FromRow)]
struct ReviewerListRow {
    id: Uuid,
    username: String,
    display_name: String,
    role: String,
    status: String,
    totp_enabled: bool,
    token_version: i32,
    created_at: DateTime<Utc>,
}

/// Run a `unseen-api reviewer ...` CLI command.
pub async fn run_cli(
    pool: &PgPool,
    cmd: ReviewerCommand,
    complaint_key: Option<&ComplaintKey>,
) -> Result<(), Box<dyn std::error::Error>> {
    let admin = audit::Actor {
        kind: audit::ActorType::Admin,
        id: Some("cli".into()),
        ip_hmac: None,
    };
    match cmd {
        ReviewerCommand::Create {
            username,
            display_name,
            role,
        } => {
            let password = read_password_for_cli()?;
            let password_hash =
                tokio::task::spawn_blocking(move || hash_password(&password)).await??;
            let id = Uuid::new_v4();
            let mut tx = pool.begin().await?;
            sqlx::query(
                r#"
                INSERT INTO reviewers (id, username, display_name, role, password_hash)
                VALUES ($1, $2, $3, $4, $5)
                "#,
            )
            .bind(id)
            .bind(&username)
            .bind(&display_name)
            .bind(role.as_str())
            .bind(&password_hash)
            .execute(&mut *tx)
            .await?;
            audit::append(
                &mut tx,
                &admin,
                "reviewer.created",
                None,
                json!({ "reviewer_id": id, "username": username, "role": role.as_str() }),
            )
            .await?;
            tx.commit().await?;
            println!(
                "Created reviewer {username} ({id}) with role {}",
                role.as_str()
            );
        }
        ReviewerCommand::List => {
            let rows: Vec<ReviewerListRow> = sqlx::query_as(
                r#"
                SELECT id, username, display_name, role, status, totp_enabled, token_version, created_at
                FROM reviewers
                ORDER BY username
                "#,
            )
            .fetch_all(pool)
            .await?;
            if rows.is_empty() {
                println!("No reviewers.");
                return Ok(());
            }
            for r in rows {
                println!(
                    "{}\t{}\t{}\tmfa={}\tver={}\t{}\t{}\t{}",
                    r.username,
                    r.role,
                    r.status,
                    r.totp_enabled,
                    r.token_version,
                    r.display_name,
                    r.created_at
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    r.id
                );
            }
        }
        ReviewerCommand::Suspend { username } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE reviewers
                SET status = 'suspended',
                    disabled_at = COALESCE(disabled_at, now()),
                    token_version = token_version + 1
                WHERE username = $1
                RETURNING id
                "#,
            )
            .bind(&username)
            .fetch_optional(&mut *tx)
            .await?;
            let id = id.ok_or_else(|| format!("no reviewer named {username}"))?;
            audit::append(
                &mut tx,
                &admin,
                "reviewer.suspended",
                None,
                json!({ "reviewer_id": id, "username": username }),
            )
            .await?;
            tx.commit().await?;
            println!("Suspended reviewer {username} (active sessions revoked)");
        }
        ReviewerCommand::Activate { username } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE reviewers
                SET status = 'active',
                    disabled_at = NULL,
                    failed_attempts = 0,
                    locked_until = NULL
                WHERE username = $1
                RETURNING id
                "#,
            )
            .bind(&username)
            .fetch_optional(&mut *tx)
            .await?;
            let id = id.ok_or_else(|| format!("no reviewer named {username}"))?;
            audit::append(
                &mut tx,
                &admin,
                "reviewer.activated",
                None,
                json!({ "reviewer_id": id, "username": username }),
            )
            .await?;
            tx.commit().await?;
            println!("Activated reviewer {username}");
        }
        ReviewerCommand::ResetPassword { username } => {
            let password = read_password_for_cli()?;
            let password_hash =
                tokio::task::spawn_blocking(move || hash_password(&password)).await??;
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE reviewers
                SET password_hash = $2,
                    failed_attempts = 0,
                    locked_until = NULL,
                    token_version = token_version + 1
                WHERE username = $1
                RETURNING id
                "#,
            )
            .bind(&username)
            .bind(&password_hash)
            .fetch_optional(&mut *tx)
            .await?;
            let id = id.ok_or_else(|| format!("no reviewer named {username}"))?;
            audit::append(
                &mut tx,
                &admin,
                "reviewer.password_reset",
                None,
                json!({ "reviewer_id": id, "username": username }),
            )
            .await?;
            tx.commit().await?;
            println!("Reset password for {username} (lockout cleared, active sessions revoked)");
        }
        ReviewerCommand::EnrollTotp { username } => {
            let key =
                complaint_key.ok_or("COMPLAINT_ENC_KEY is required to encrypt the TOTP secret")?;
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM reviewers WHERE username = $1")
                    .bind(&username)
                    .fetch_optional(&mut *tx)
                    .await?;
            let id = id.ok_or_else(|| format!("no reviewer named {username}"))?;
            let (raw, base32, uri) = generate_totp(&username)?;
            let sealed = key.seal(Purpose::ReviewerTotp, id, &raw)?;
            sqlx::query(
                r#"
                UPDATE reviewers
                SET totp_secret_enc = $2,
                    totp_nonce = $3,
                    totp_key_version = $4,
                    totp_enabled = TRUE,
                    totp_last_step = NULL,
                    token_version = token_version + 1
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
                "reviewer.totp_enrolled",
                None,
                json!({ "reviewer_id": id, "username": username }),
            )
            .await?;
            tx.commit().await?;
            println!("Enrolled TOTP for {username} (shown once, active sessions revoked):");
            println!("Secret (base32): {base32}");
            println!("otpauth URI:     {uri}");
        }
        ReviewerCommand::SetRole { username, role } => {
            let mut tx = pool.begin().await?;
            let id: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE reviewers
                SET role = $2,
                    token_version = token_version + 1
                WHERE username = $1
                RETURNING id
                "#,
            )
            .bind(&username)
            .bind(role.as_str())
            .fetch_optional(&mut *tx)
            .await?;
            let id = id.ok_or_else(|| format!("no reviewer named {username}"))?;
            audit::append(
                &mut tx,
                &admin,
                "reviewer.role_changed",
                None,
                json!({ "reviewer_id": id, "username": username, "role": role.as_str() }),
            )
            .await?;
            tx.commit().await?;
            println!(
                "Updated role for {username} to {} (active sessions revoked)",
                role.as_str()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{self, CaseJwtKey};

    const NOW: i64 = 1_766_170_000;

    fn hex_key() -> String {
        "9f".repeat(16) + &"a1".repeat(16)
    }

    #[test]
    fn jwt_key_must_be_64_random_hex_characters_and_is_never_printed() {
        let good = hex_key();
        for bad in [
            String::new(),
            good[..62].into(),
            format!("{}zz", &good[..62]),
            "0".repeat(64),
        ] {
            let err = ReviewerJwtKey::from_hex(&bad).unwrap_err();
            assert!(err.starts_with("JWT_REVIEWER_KEY"), "{err}");
        }
        assert_eq!(
            format!("{:?}", ReviewerJwtKey::from_hex(&good).unwrap()),
            "ReviewerJwtKey(<redacted>)"
        );
    }

    #[test]
    fn password_hashing_and_dummy_verification() {
        assert!(hash_password("short").is_err());
        let hash = hash_password("correct-horse-battery-staple").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password("correct-horse-battery-staple", Some(&hash)));
        assert!(!verify_password("wrong-password-12345", Some(&hash)));
        assert!(!verify_password("correct-horse-battery-staple", None));
    }

    #[test]
    fn totp_verifies_within_skew_and_rejects_replay() {
        let (raw, base32, uri) = generate_totp("asha.r").unwrap();
        assert!(!base32.is_empty());
        assert!(uri.starts_with("otpauth://totp/"));
        let totp = build_totp(&raw, "asha.r").unwrap();
        let now = 1_766_170_020u64; // inside step 58872334
        let code = totp.generate(now).to_string();
        let step = verify_totp_step(&raw, "asha.r", &code, now, None).unwrap();
        assert_eq!(step, (now / 30) as i64);
        // Same step (replay) or older step must be refused.
        assert_eq!(
            verify_totp_step(&raw, "asha.r", &code, now, Some(step)),
            None
        );
        // Skew +1 (30s later) works if step > last_step.
        let next_code = totp.generate(now + 30).to_string();
        assert_eq!(
            verify_totp_step(&raw, "asha.r", &next_code, now, Some(step)),
            Some(step + 1)
        );
        // Wrong format refused.
        assert_eq!(verify_totp_step(&raw, "asha.r", "12ab56", now, None), None);
        assert_eq!(verify_totp_step(&raw, "asha.r", "12345", now, None), None);
    }

    #[test]
    fn a_token_has_the_agreed_claims_and_lasts_15_minutes() {
        let key = ReviewerJwtKey::generate();
        let id = Uuid::new_v4();
        let claims = new_claims(id, "asha.r", ReviewerRole::SeniorReviewer, 3, NOW);
        let v = serde_json::to_value(&claims).unwrap();
        assert_eq!(v["aud"], "unseen-reviewer");
        assert_eq!(v["sub"], id.to_string());
        assert_eq!(v["username"], "asha.r");
        assert_eq!(v["role"], "senior_reviewer");
        assert_eq!(v["ver"], 3);
        assert_eq!(
            v["scope"],
            json!([
                "review:read",
                "review:write",
                "review:approve_second",
                "review:audit"
            ])
        );
        assert_eq!(claims.exp - claims.iat, 900);

        let token = sign(&key, &claims);
        assert_eq!(verify(&key, &token, NOW + 899), Ok(claims));
        assert_eq!(verify(&key, &token, NOW + 900), Err(TokenError::Expired));
        assert_eq!(verify(&key, &token, NOW - 61), Err(TokenError::NotYetValid));
        assert_eq!(
            verify(&ReviewerJwtKey::generate(), &token, NOW),
            Err(TokenError::Signature)
        );
    }

    #[test]
    fn case_and_reviewer_tokens_are_not_interchangeable() {
        let (case_key, reviewer_key) = (CaseJwtKey::generate(), ReviewerJwtKey::generate());
        let case = session::issue(&case_key, Uuid::new_v4(), 0, NOW).token;
        let reviewer = sign(
            &reviewer_key,
            &new_claims(Uuid::new_v4(), "asha.r", ReviewerRole::Reviewer, 1, NOW),
        );
        assert_eq!(
            verify(&reviewer_key, &case, NOW),
            Err(TokenError::Signature)
        );
        assert_eq!(
            session::verify(&case_key, &reviewer, NOW),
            Err(TokenError::Signature)
        );
    }

    #[test]
    fn roles_grant_expected_scopes() {
        assert_eq!(
            ReviewerRole::Reviewer.scopes(),
            vec!["review:read", "review:write"]
        );
        assert_eq!(
            ReviewerRole::SeniorReviewer.scopes(),
            vec![
                "review:read",
                "review:write",
                "review:approve_second",
                "review:audit"
            ]
        );
        assert_eq!(
            ReviewerRole::Auditor.scopes(),
            vec!["review:read", "review:audit"]
        );
    }

    #[test]
    fn usernames_are_plain_and_lowercase() {
        assert_eq!(normalize_username(" Asha.R "), Some("asha.r".into()));
        assert_eq!(
            normalize_username("a_b-c@example.org"),
            Some("a_b-c@example.org".into())
        );
        assert_eq!(normalize_username(&"x".repeat(64)), Some("x".repeat(64)));
        for bad in ["", "  ", "a b", "a\nb", "आशा", "<b>", &"x".repeat(65)] {
            assert_eq!(normalize_username(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn cli_parser_covers_all_subcommands() {
        assert_eq!(
            ReviewerCommand::parse(&[
                "create",
                "--username",
                "Asha.R",
                "--display-name",
                "Asha Rao",
                "--role",
                "senior_reviewer"
            ])
            .unwrap(),
            ReviewerCommand::Create {
                username: "asha.r".into(),
                display_name: "Asha Rao".into(),
                role: ReviewerRole::SeniorReviewer,
            }
        );
        assert_eq!(
            ReviewerCommand::parse(&["list"]).unwrap(),
            ReviewerCommand::List
        );
        assert_eq!(
            ReviewerCommand::parse(&["suspend", "--username", "asha.r"]).unwrap(),
            ReviewerCommand::Suspend {
                username: "asha.r".into()
            }
        );
        assert_eq!(
            ReviewerCommand::parse(&["set-role", "--username", "asha.r", "--role", "auditor"])
                .unwrap(),
            ReviewerCommand::SetRole {
                username: "asha.r".into(),
                role: ReviewerRole::Auditor
            }
        );
        assert!(ReviewerCommand::parse(&["create", "--username", "x"]).is_err());
        assert!(ReviewerCommand::parse(&["delete", "--username", "x"]).is_err());
    }
}
