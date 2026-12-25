//! Case sessions: short-lived, case-scoped tokens for the person who opened a case.
//!
//! `POST /api/auth/case-session` trades a case number and recovery PIN for a JWT
//! (see `auth.rs`). Every `/api/cases/me/…` route then reads it from
//! `Authorization: Bearer <token>` through the [`CaseSession`] extractor.
//!
//! The token is a compact JWT signed with HMAC-SHA256 (`HS256`) using `JWT_CASE_KEY`:
//!
//! ```text
//! header  { "alg": "HS256", "typ": "JWT" }
//! claims  { "aud": "unseen-case", "sub": "<case id>", "scope": ["case:read", "case:write"],
//!           "jti": "<random uuid>", "iat": 1766170000, "exp": 1766170900, "pv": 0 }
//! ```
//!
//! It is built and checked here with `hmac` + `sha2` (already used for webhooks and the
//! audit log) rather than a general JWT library, so exactly one algorithm exists: a
//! token whose header says anything but `HS256` (including `none`) is refused before
//! its signature is even looked at, and the signature is compared in constant time.
//!
//! `pv` ("PIN version") is the case's `pin_rotated_at` in microseconds (0 = never
//! rotated). The extractor compares it with the database on every request, so
//! changing the PIN ends every session issued before the change.

use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::Sha256;
use uuid::Uuid;

use crate::AppState;
use crate::crypto::key_from_hex;
use crate::error::ApiError;

/// The `aud` claim of every case session token.
pub const AUDIENCE: &str = "unseen-case";
/// How long a session lasts: 15 minutes.
pub const SESSION_SECS: i64 = 15 * 60;
/// Read the case (`GET /api/cases/me`, `/status`).
pub const SCOPE_READ: &str = "case:read";
/// Change the case (submit, withdraw, rotate the PIN).
pub const SCOPE_WRITE: &str = "case:write";

/// The only header this API issues or accepts: `{"alg":"HS256","typ":"JWT"}`.
const HEADER_JSON: &str = r#"{"alg":"HS256","typ":"JWT"}"#;
/// Longer than any token we issue (about 330 bytes), so junk is refused cheaply.
const MAX_TOKEN_LEN: usize = 1024;
/// How far in the future `iat` may be, for clocks that disagree slightly.
const CLOCK_SKEW_SECS: i64 = 60;

/// The 32-byte key that signs case sessions (`JWT_CASE_KEY`, 64 hex characters).
#[derive(Clone)]
pub struct CaseJwtKey([u8; 32]);

impl CaseJwtKey {
    /// Parse 64 hex characters (any case). Anything else is refused, so a short or
    /// mistyped key can't silently weaken the signatures.
    pub fn from_hex(input: &str) -> Result<Self, String> {
        key_from_hex("JWT_CASE_KEY", input).map(CaseJwtKey)
    }

    /// A fresh random key (for tests and throwaway local runs).
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        CaseJwtKey(key)
    }
}

impl std::fmt::Debug for CaseJwtKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CaseJwtKey(<redacted>)")
    }
}

/// What a case session token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// Always [`AUDIENCE`].
    pub aud: String,
    /// The case ID.
    pub sub: Uuid,
    /// What the session may do: [`SCOPE_READ`], [`SCOPE_WRITE`].
    pub scope: Vec<String>,
    /// A random ID for this token, also written to the audit log at sign-in.
    pub jti: Uuid,
    /// Issued at (Unix seconds).
    pub iat: i64,
    /// Expires at (Unix seconds).
    pub exp: i64,
    /// The case's PIN version when the token was issued; see [`pin_version`].
    pub pv: i64,
}

impl Claims {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scope.iter().any(|s| s == scope)
    }
}

/// A freshly signed token and what it says.
#[derive(Debug, Clone)]
pub struct Issued {
    pub token: String,
    pub claims: Claims,
}

/// Why a token was refused. Only logged; clients get one `invalid_token` answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("not a compact JWT")]
    Malformed,
    #[error("algorithm other than HS256")]
    Algorithm,
    #[error("bad signature")]
    Signature,
    #[error("wrong audience")]
    Audience,
    #[error("expired")]
    Expired,
    #[error("issued in the future")]
    NotYetValid,
}

/// The PIN version stored in tokens: `pin_rotated_at` in microseconds, 0 if never rotated.
/// Postgres keeps microseconds, so this round-trips exactly.
pub fn pin_version(pin_rotated_at: Option<DateTime<Utc>>) -> i64 {
    pin_rotated_at.map_or(0, |t| t.timestamp_micros())
}

/// Sign a new session for `case_id`, valid for [`SESSION_SECS`] from `now` (Unix seconds).
pub fn issue(key: &CaseJwtKey, case_id: Uuid, pin_version: i64, now: i64) -> Issued {
    let claims = Claims {
        aud: AUDIENCE.into(),
        sub: case_id,
        scope: vec![SCOPE_READ.into(), SCOPE_WRITE.into()],
        jti: Uuid::new_v4(),
        iat: now,
        exp: now + SESSION_SECS,
        pv: pin_version,
    };
    Issued {
        token: sign(key, &claims),
        claims,
    }
}

/// The compact JWT for `claims`. [`issue`] is the normal way in; this is public so
/// tests can make tokens with other scopes or times.
pub fn sign(key: &CaseJwtKey, claims: &Claims) -> String {
    sign_jwt(&key.0, claims)
}

fn mac(key: &[u8; 32]) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a 32-byte key")
}

/// A compact HS256 JWT. Shared by case and reviewer sessions, which differ in key and claims.
pub(crate) fn sign_jwt(key: &[u8; 32], claims: &impl Serialize) -> String {
    let payload = serde_json::to_vec(claims).expect("claims serialize");
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(HEADER_JSON),
        URL_SAFE_NO_PAD.encode(payload)
    );
    let mut mac = mac(key);
    mac.update(signing_input.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signing_input}.{signature}")
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    typ: Option<String>,
    #[serde(default)]
    crit: Option<serde_json::Value>,
}

/// Check a token's form, algorithm, signature, audience and lifetime at `now`
/// (Unix seconds). Does not look at the database: [`CaseSession`] does that.
pub fn verify(key: &CaseJwtKey, token: &str, now: i64) -> Result<Claims, TokenError> {
    let claims: Claims = open_jwt(&key.0, token)?;
    if claims.aud != AUDIENCE {
        return Err(TokenError::Audience);
    }
    check_lifetime(claims.iat, claims.exp, now)?;
    Ok(claims)
}

/// Not expired, and not issued in the future.
pub(crate) fn check_lifetime(iat: i64, exp: i64, now: i64) -> Result<(), TokenError> {
    if now >= exp {
        return Err(TokenError::Expired);
    }
    if iat > now + CLOCK_SKEW_SECS {
        return Err(TokenError::NotYetValid);
    }
    Ok(())
}

/// Check a token's form, algorithm and signature, and read its claims. The caller still
/// has to check the audience and [`check_lifetime`].
pub(crate) fn open_jwt<T: DeserializeOwned>(key: &[u8; 32], token: &str) -> Result<T, TokenError> {
    if token.len() > MAX_TOKEN_LEN {
        return Err(TokenError::Malformed);
    }
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(TokenError::Malformed);
    };

    // The header first, so a token claiming another algorithm is refused outright.
    let header: Header = URL_SAFE_NO_PAD
        .decode(header_b64)
        .ok()
        .and_then(|h| serde_json::from_slice(&h).ok())
        .ok_or(TokenError::Malformed)?;
    if header.alg != "HS256" || header.crit.is_some() {
        return Err(TokenError::Algorithm);
    }
    if header.typ.as_deref().is_some_and(|t| t != "JWT") {
        return Err(TokenError::Malformed);
    }

    let signature = URL_SAFE_NO_PAD
        .decode(signature_b64)
        .map_err(|_| TokenError::Malformed)?;
    let mut mac = mac(key);
    mac.update(header_b64.as_bytes());
    mac.update(b".");
    mac.update(payload_b64.as_bytes());
    // Constant-time comparison.
    mac.verify_slice(&signature)
        .map_err(|_| TokenError::Signature)?;

    URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()
        .and_then(|p| serde_json::from_slice(&p).ok())
        .ok_or(TokenError::Malformed)
}

/// A signed-in case, from `Authorization: Bearer <token>`.
///
/// Refuses (401 `invalid_token`) a missing, malformed, wrongly signed or expired token,
/// and one issued before the case's PIN last changed. Handlers then call
/// [`CaseSession::require`] for the scope they need.
#[derive(Debug, Clone)]
pub struct CaseSession {
    pub case_id: Uuid,
    pub claims: Claims,
}

impl CaseSession {
    /// 403 `insufficient_scope` unless the token carries `scope`.
    pub fn require(&self, scope: &str) -> Result<(), ApiError> {
        if self.claims.has_scope(scope) {
            Ok(())
        } else {
            Err(ApiError::InsufficientScope(format!(
                "this needs the {scope} scope"
            )))
        }
    }

    /// When the session ends.
    pub fn expires_at(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.claims.exp, 0).unwrap_or_default()
    }
}

/// The token from an `Authorization: Bearer ...` header (scheme in any case).
pub(crate) fn bearer_token(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.trim().split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

impl FromRequestParts<AppState> for CaseSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = bearer_token(parts).ok_or_else(|| {
            ApiError::InvalidToken(
                "sign in first: send the case session token as Authorization: Bearer <token>"
                    .into(),
            )
        })?;
        let claims =
            verify(&state.auth.case_jwt_key, token, Utc::now().timestamp()).map_err(|e| {
                tracing::debug!(reason = %e, "case session token refused");
                match e {
                    TokenError::Expired => {
                        ApiError::InvalidToken("the session has expired, sign in again".into())
                    }
                    _ => ApiError::InvalidToken("invalid session token, sign in again".into()),
                }
            })?;

        // Still an intake case, and the PIN hasn't changed since the token was issued.
        let rotated: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
            "SELECT pin_rotated_at FROM cases WHERE id = $1 AND kind = 'intake'",
        )
        .bind(claims.sub)
        .fetch_optional(&state.pool)
        .await?;
        match rotated {
            Some(rotated) if pin_version(rotated) == claims.pv => Ok(CaseSession {
                case_id: claims.sub,
                claims,
            }),
            Some(_) => Err(ApiError::InvalidToken(
                "this session ended because the recovery PIN changed, sign in again".into(),
            )),
            None => Err(ApiError::InvalidToken(
                "invalid session token, sign in again".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_766_170_000;

    fn b64(s: &str) -> String {
        URL_SAFE_NO_PAD.encode(s)
    }

    /// A token with any header and claims, signed (or not) as given.
    fn forge(key: Option<&CaseJwtKey>, header: &str, claims: &serde_json::Value) -> String {
        let input = format!("{}.{}", b64(header), b64(&claims.to_string()));
        let sig = match key {
            Some(k) => {
                let mut mac = mac(&k.0);
                mac.update(input.as_bytes());
                URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
            }
            None => String::new(),
        };
        format!("{input}.{sig}")
    }

    fn claims_json(issued: &Issued) -> serde_json::Value {
        serde_json::to_value(&issued.claims).unwrap()
    }

    #[test]
    fn keys_must_be_64_random_hex_characters() {
        let good = "9f".repeat(16) + &"a1".repeat(16);
        assert!(CaseJwtKey::from_hex(&good).is_ok());
        assert!(CaseJwtKey::from_hex(&good.to_uppercase()).is_ok());
        assert!(CaseJwtKey::from_hex(&format!(" {good}\n")).is_ok());
        assert!(CaseJwtKey::from_hex("").is_err());
        assert!(CaseJwtKey::from_hex(&good[..62]).is_err());
        assert!(CaseJwtKey::from_hex(&format!("{}zz", &good[..62])).is_err());
        assert!(CaseJwtKey::from_hex(&"0".repeat(64)).is_err(), "all zero");
        assert_eq!(
            format!("{:?}", CaseJwtKey::from_hex(&good).unwrap()),
            "CaseJwtKey(<redacted>)"
        );
    }

    #[test]
    fn an_issued_token_has_the_agreed_shape_and_verifies() {
        let key = CaseJwtKey::generate();
        let case_id = Uuid::new_v4();
        let issued = issue(&key, case_id, 42, NOW);

        let parts: Vec<&str> = issued.token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, serde_json::json!({ "alg": "HS256", "typ": "JWT" }));
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "unseen-case");
        assert_eq!(claims["sub"], case_id.to_string());
        assert_eq!(
            claims["scope"],
            serde_json::json!(["case:read", "case:write"])
        );
        assert_eq!(
            claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
            900
        );
        assert!(claims["jti"].as_str().unwrap().parse::<Uuid>().is_ok());

        let checked = verify(&key, &issued.token, NOW + 10).unwrap();
        assert_eq!(checked, issued.claims);
        assert_ne!(
            issue(&key, case_id, 42, NOW).claims.jti,
            issued.claims.jti,
            "every token has its own jti"
        );
    }

    #[test]
    fn tokens_expire_after_15_minutes() {
        let key = CaseJwtKey::generate();
        let t = issue(&key, Uuid::new_v4(), 0, NOW).token;
        assert!(verify(&key, &t, NOW + SESSION_SECS - 1).is_ok());
        assert_eq!(
            verify(&key, &t, NOW + SESSION_SECS),
            Err(TokenError::Expired)
        );
        assert_eq!(
            verify(&key, &t, NOW - CLOCK_SKEW_SECS - 1),
            Err(TokenError::NotYetValid)
        );
    }

    #[test]
    fn another_key_or_a_changed_byte_is_refused() {
        let key = CaseJwtKey::generate();
        let issued = issue(&key, Uuid::new_v4(), 0, NOW);
        assert_eq!(
            verify(&CaseJwtKey::generate(), &issued.token, NOW),
            Err(TokenError::Signature)
        );

        // Same signature, but the claims now point at another case.
        let mut claims = claims_json(&issued);
        claims["sub"] = serde_json::json!(Uuid::new_v4());
        let sig = issued.token.rsplit('.').next().unwrap();
        let swapped = format!("{}.{}.{sig}", b64(HEADER_JSON), b64(&claims.to_string()));
        assert_eq!(verify(&key, &swapped, NOW), Err(TokenError::Signature));

        // Flip one bit of the signature itself.
        let mut bytes = issued.token.clone().into_bytes();
        let last = bytes.len() - 2;
        bytes[last] = if bytes[last] == b'A' { b'B' } else { b'A' };
        let flipped = String::from_utf8(bytes).unwrap();
        assert!(verify(&key, &flipped, NOW).is_err());
    }

    #[test]
    fn other_algorithms_and_none_are_refused() {
        let key = CaseJwtKey::generate();
        let claims = claims_json(&issue(&key, Uuid::new_v4(), 0, NOW));
        for header in [
            r#"{"alg":"none","typ":"JWT"}"#,
            r#"{"alg":"None"}"#,
            r#"{"alg":"HS512","typ":"JWT"}"#,
            r#"{"alg":"RS256","typ":"JWT"}"#,
            r#"{"alg":"hs256","typ":"JWT"}"#,
            r#"{"alg":"HS256","crit":["exp"]}"#,
        ] {
            // Unsigned, and signed with our own key: both refused on the header alone.
            assert_eq!(
                verify(&key, &forge(None, header, &claims), NOW),
                Err(TokenError::Algorithm),
                "{header}"
            );
            assert_eq!(
                verify(&key, &forge(Some(&key), header, &claims), NOW),
                Err(TokenError::Algorithm),
                "{header}"
            );
        }
        // A correctly signed HS256 token without `typ` is fine.
        assert!(verify(&key, &forge(Some(&key), r#"{"alg":"HS256"}"#, &claims), NOW).is_ok());
    }

    #[test]
    fn the_audience_must_be_unseen_case() {
        let key = CaseJwtKey::generate();
        let mut claims = claims_json(&issue(&key, Uuid::new_v4(), 0, NOW));
        claims["aud"] = serde_json::json!("unseen-staff");
        assert_eq!(
            verify(&key, &forge(Some(&key), HEADER_JSON, &claims), NOW),
            Err(TokenError::Audience)
        );
        claims["aud"] = serde_json::json!(["unseen-case"]);
        assert_eq!(
            verify(&key, &forge(Some(&key), HEADER_JSON, &claims), NOW),
            Err(TokenError::Malformed),
            "only the string form we issue"
        );
    }

    #[test]
    fn junk_is_malformed() {
        let key = CaseJwtKey::generate();
        let good = issue(&key, Uuid::new_v4(), 0, NOW).token;
        for junk in [
            String::new(),
            "abc".into(),
            "a.b".into(),
            "a.b.c.d".into(),
            format!("{good}.x"),
            format!("{good}="),
            "x".repeat(MAX_TOKEN_LEN + 1),
        ] {
            assert!(verify(&key, &junk, NOW).is_err(), "{junk:.40}");
        }
        // A signed body that isn't our claims.
        let other = forge(
            Some(&key),
            HEADER_JSON,
            &serde_json::json!({ "aud": "unseen-case" }),
        );
        assert_eq!(verify(&key, &other, NOW), Err(TokenError::Malformed));
    }

    #[test]
    fn scopes_are_checked_by_name() {
        let key = CaseJwtKey::generate();
        let mut claims = issue(&key, Uuid::new_v4(), 0, NOW).claims;
        claims.scope = vec![SCOPE_READ.into()];
        let session = CaseSession {
            case_id: claims.sub,
            claims,
        };
        assert!(session.require(SCOPE_READ).is_ok());
        assert!(matches!(
            session.require(SCOPE_WRITE),
            Err(ApiError::InsufficientScope(_))
        ));
    }

    #[test]
    fn pin_versions_round_trip_at_microsecond_precision() {
        assert_eq!(pin_version(None), 0);
        let t = DateTime::from_timestamp_micros(1_766_170_000_123_456).unwrap();
        assert_eq!(pin_version(Some(t)), 1_766_170_000_123_456);
    }
}
