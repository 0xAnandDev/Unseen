//! Reviewer sign-in and sessions.
//!
//! `POST /api/auth/reviewer-session` trades a `reviewer_id` and the shared reviewer key
//! (`REVIEWER_API_KEY`) for a 15-minute JWT. Every `/api/review/…` route (see `review.rs`)
//! reads it through the [`ReviewerSession`] extractor.
//!
//! ```text
//! claims  { "aud": "unseen-reviewer", "sub": "<reviewer id>",
//!           "scope": ["review:read", "review:write"],
//!           "jti": "<random uuid>", "iat": 1766170000, "exp": 1766170900 }
//! ```
//!
//! The token has the same form as a case session (see `session.rs`) but its own key
//! (`JWT_REVIEWER_KEY`) and audience, so neither kind is accepted in place of the other.
//!
//! There is one key for all reviewers, so `reviewer_id` is what the person typed, not
//! something the server can prove. The audit log is only as good as that: anyone with the
//! key can sign in under any name. Personal reviewer accounts would close that gap.

use axum::{
    Json,
    extract::{FromRequestParts, State},
    http::{HeaderName, HeaderValue, request::Parts},
};
use chrono::Utc;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::NO_STORE;
use crate::client_ip::ClientIp;
use crate::crypto::key_from_hex;
use crate::error::{ApiError, ErrorBody};
use crate::extract::Json as Body;
use crate::session::{TokenError, bearer_token, check_lifetime, open_jwt, sign_jwt};
use crate::{AppState, audit};

/// The `aud` claim of every reviewer session token.
pub const AUDIENCE: &str = "unseen-reviewer";
/// How long a session lasts: 15 minutes.
pub const SESSION_SECS: i64 = 15 * 60;
/// See the queue and the cases in it.
pub const SCOPE_READ: &str = "review:read";
/// Approve or reject.
pub const SCOPE_WRITE: &str = "review:write";
/// Longest `reviewer_id`.
pub const MAX_REVIEWER_ID: usize = 64;

/// What reviewers sign in with (`REVIEWER_API_KEY`, 64 hex characters). Only its SHA-256
/// is kept in memory. That is enough for a 256-bit random key; no slow hash is needed.
#[derive(Clone)]
pub struct ReviewerApiKey([u8; 32]);

impl ReviewerApiKey {
    pub fn from_hex(input: &str) -> Result<Self, String> {
        key_from_hex("REVIEWER_API_KEY", input).map(|key| Self::digest_of(&key))
    }

    /// A random key nobody knows, for tests that don't sign in as a reviewer.
    pub fn generate() -> Self {
        Self::digest_of(&random_key())
    }

    fn digest_of(key: &[u8; 32]) -> Self {
        ReviewerApiKey(Sha256::digest(key).into())
    }

    /// Is this the key? Compares digests, so the time taken doesn't hint at how much matched.
    pub fn matches(&self, given: &str) -> bool {
        key_from_hex("reviewer_key", given).is_ok_and(|key| Self::digest_of(&key).0 == self.0)
    }
}

impl std::fmt::Debug for ReviewerApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReviewerApiKey(<redacted>)")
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
        ReviewerJwtKey(random_key())
    }
}

impl std::fmt::Debug for ReviewerJwtKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReviewerJwtKey(<redacted>)")
    }
}

fn random_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    key
}

/// What a reviewer session token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerClaims {
    /// Always [`AUDIENCE`].
    pub aud: String,
    /// The reviewer ID given at sign-in.
    pub sub: String,
    /// What the session may do: [`SCOPE_READ`], [`SCOPE_WRITE`].
    pub scope: Vec<String>,
    /// A random ID for this token, also written to the audit log at sign-in.
    pub jti: Uuid,
    /// Issued at (Unix seconds).
    pub iat: i64,
    /// Expires at (Unix seconds).
    pub exp: i64,
}

/// The claims of a new session, valid for [`SESSION_SECS`] from `now` (Unix seconds).
pub fn new_claims(reviewer_id: &str, now: i64) -> ReviewerClaims {
    ReviewerClaims {
        aud: AUDIENCE.into(),
        sub: reviewer_id.into(),
        scope: vec![SCOPE_READ.into(), SCOPE_WRITE.into()],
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

/// A signed-in reviewer, from `Authorization: Bearer <token>`.
///
/// Refuses (401 `invalid_token`) a missing, malformed, wrongly signed or expired token, and
/// any case session. Handlers then call [`ReviewerSession::require`] for the scope they need.
#[derive(Debug, Clone)]
pub struct ReviewerSession {
    pub reviewer_id: String,
    pub claims: ReviewerClaims,
}

impl ReviewerSession {
    /// 403 `insufficient_scope` unless the token carries `scope`.
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        if self.claims.scope.iter().any(|s| s == scope) {
            Ok(())
        } else {
            Err(ApiError::InsufficientScope(format!(
                "this needs the {scope} scope"
            )))
        }
    }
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
        Ok(ReviewerSession {
            reviewer_id: claims.sub.clone(),
            claims,
        })
    }
}

/// Trimmed and in lowercase, so one reviewer isn't recorded under two spellings.
/// Letters, digits and `. _ - @` only: it goes into the audit log as it is.
fn normalize_reviewer_id(input: &str) -> Option<String> {
    let id = input.trim().to_ascii_lowercase();
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._-@".contains(c);
    (!id.is_empty() && id.len() <= MAX_REVIEWER_ID && id.chars().all(allowed)).then_some(id)
}

// ---------- POST /api/auth/reviewer-session ----------

#[derive(Deserialize, ToSchema)]
pub struct ReviewerCredentials {
    /// Who is signing in, as it should appear in the audit log. 1 to 64 letters, digits or
    /// `. _ - @`; stored in lowercase.
    #[schema(example = "asha.r", min_length = 1, max_length = 64)]
    pub reviewer_id: String,
    /// The shared reviewer key (`REVIEWER_API_KEY`), 64 hex characters.
    pub reviewer_key: String,
}

/// A reviewer session token.
#[derive(Serialize, ToSchema)]
pub struct ReviewerSessionToken {
    /// A JWT (`HS256`, `aud` = `unseen-reviewer`, `sub` = reviewer ID, `scope` =
    /// `["review:read", "review:write"]`). Send it as `Authorization: Bearer <access_token>`.
    pub access_token: String,
    /// Always `Bearer`.
    #[schema(example = "Bearer")]
    pub token_type: &'static str,
    /// Seconds until it expires: 900.
    #[schema(example = 900)]
    pub expires_in: i64,
    /// The reviewer ID as it will be recorded.
    #[schema(example = "asha.r")]
    pub reviewer_id: String,
}

/// Sign in as a reviewer. Returns a 15-minute reviewer session token.
#[utoipa::path(
    post,
    path = "/api/auth/reviewer-session",
    tag = "review",
    request_body = ReviewerCredentials,
    responses(
        (status = 200, description = "Signed in", body = ReviewerSessionToken,
            headers(("Cache-Control" = String, description = "`no-store`"))),
        (status = 400, description = "The key is right but `reviewer_id` is empty, too long or has other characters", body = ErrorBody),
        (status = 401, description = "Wrong reviewer key (`code`: `unauthorized`)", body = ErrorBody),
        (status = 422, description = "The body has the wrong shape", body = ErrorBody),
    )
)]
pub async fn reviewer_session(
    State(state): State<AppState>,
    ip: ClientIp,
    Body(body): Body<ReviewerCredentials>,
) -> Result<([(HeaderName, HeaderValue); 1], Json<ReviewerSessionToken>), ApiError> {
    // The key first, so only someone who has it learns anything else. Failures go to the
    // server log, not the audit log: that can't be trimmed, and anyone could fill it.
    if !state.auth.reviewer_api_key.matches(&body.reviewer_key) {
        tracing::warn!("reviewer sign-in refused: wrong key");
        return Err(ApiError::Unauthorized("wrong reviewer key".into()));
    }
    let reviewer_id = normalize_reviewer_id(&body.reviewer_id).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "reviewer_id must be 1 to {MAX_REVIEWER_ID} letters, digits or . _ - @"
        ))
    })?;

    let claims = new_claims(&reviewer_id, Utc::now().timestamp());
    let mut tx = state.pool.begin().await?;
    audit::append(
        &mut tx,
        &ip.reviewer(&state, &reviewer_id),
        "reviewer.session_started",
        None,
        json!({ "jti": claims.jti, "expires_in": SESSION_SECS }),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%reviewer_id, "reviewer session started");
    Ok((
        NO_STORE,
        Json(ReviewerSessionToken {
            access_token: sign(&state.auth.reviewer_jwt_key, &claims),
            token_type: "Bearer",
            expires_in: SESSION_SECS,
            reviewer_id,
        }),
    ))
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
    fn keys_must_be_64_random_hex_characters_and_are_never_printed() {
        let good = hex_key();
        for bad in [
            String::new(),
            good[..62].into(),
            format!("{}zz", &good[..62]),
            "0".repeat(64),
        ] {
            let err = ReviewerApiKey::from_hex(&bad).unwrap_err();
            assert!(err.starts_with("REVIEWER_API_KEY"), "{err}");
            let err = ReviewerJwtKey::from_hex(&bad).unwrap_err();
            assert!(err.starts_with("JWT_REVIEWER_KEY"), "{err}");
        }
        assert_eq!(
            format!(
                "{:?} {:?}",
                ReviewerApiKey::from_hex(&good).unwrap(),
                ReviewerJwtKey::from_hex(&good).unwrap()
            ),
            "ReviewerApiKey(<redacted>) ReviewerJwtKey(<redacted>)"
        );
    }

    #[test]
    fn only_the_right_key_matches() {
        let key = ReviewerApiKey::from_hex(&hex_key()).unwrap();
        assert!(key.matches(&hex_key()));
        assert!(key.matches(&format!(" {}\n", hex_key().to_uppercase())));
        let mut one_off = hex_key();
        one_off.replace_range(63.., "2");
        for wrong in ["", "x", &one_off, &hex_key()[..63], &"0".repeat(64)] {
            assert!(!key.matches(wrong), "{wrong}");
        }
        assert!(!ReviewerApiKey::generate().matches(&hex_key()));
    }

    #[test]
    fn a_token_has_the_agreed_claims_and_lasts_15_minutes() {
        let key = ReviewerJwtKey::generate();
        let claims = new_claims("asha.r", NOW);
        let v = serde_json::to_value(&claims).unwrap();
        assert_eq!(v["aud"], "unseen-reviewer");
        assert_eq!(v["sub"], "asha.r");
        assert_eq!(v["scope"], json!(["review:read", "review:write"]));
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
        let reviewer = sign(&reviewer_key, &new_claims("asha.r", NOW));
        assert_eq!(
            verify(&reviewer_key, &case, NOW),
            Err(TokenError::Signature)
        );
        assert_eq!(
            session::verify(&case_key, &reviewer, NOW),
            Err(TokenError::Signature)
        );

        // Even if both keys were the same, the audience (or shape) still tells them apart.
        let case_key = CaseJwtKey::from_hex(&hex_key()).unwrap();
        let reviewer_key = ReviewerJwtKey::from_hex(&hex_key()).unwrap();
        let case = session::issue(&case_key, Uuid::new_v4(), 0, NOW).token;
        assert_eq!(verify(&reviewer_key, &case, NOW), Err(TokenError::Audience));
        let reviewer = sign(&reviewer_key, &new_claims("asha.r", NOW));
        assert!(session::verify(&case_key, &reviewer, NOW).is_err());
    }

    #[test]
    fn scopes_are_checked_by_name() {
        let mut claims = new_claims("asha.r", NOW);
        claims.scope = vec![SCOPE_READ.into()];
        let session = ReviewerSession {
            reviewer_id: claims.sub.clone(),
            claims,
        };
        assert!(session.require(SCOPE_READ).is_ok());
        assert!(matches!(
            session.require(SCOPE_WRITE),
            Err(ApiError::InsufficientScope(_))
        ));
    }

    #[test]
    fn reviewer_ids_are_plain_and_lowercase() {
        let ok = |s: &str| normalize_reviewer_id(s);
        assert_eq!(ok(" Asha.R "), Some("asha.r".into()));
        assert_eq!(ok("a_b-c@example.org"), Some("a_b-c@example.org".into()));
        assert_eq!(ok(&"x".repeat(64)), Some("x".repeat(64)));
        for bad in ["", "  ", "a b", "a\nb", "आशा", "<b>", &"x".repeat(65)] {
            assert_eq!(ok(bad), None, "{bad:?}");
        }
    }
}
