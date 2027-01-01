//! One error type for the whole API, turned into a JSON response like
//! `{ "error": "...", "code": "..." }` with the right HTTP status code.
//!
//! `error` is a sentence for people. `code` is a short fixed word for programs, so a
//! client can react to "rate_limited" or "payload_too_large" without parsing English.
//! New codes may be added later; clients should treat an unknown code like its status.

use axum::{
    Json,
    extract::rejection::{JsonRejection, PathRejection, QueryRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use unseen_common::queue::QueueError;
use utoipa::ToSchema;

/// The body of every error answer.
#[derive(Debug, Serialize, ToSchema)]
#[schema(example = json!({ "error": "wrong case number or recovery PIN", "code": "unauthorized" }))]
pub struct ErrorBody {
    /// What went wrong, in words that are fine to show to the user.
    pub error: String,
    /// The same, as a fixed word for programs.
    pub code: ErrorCode,
}

/// Machine-readable error codes. More may be added; unknown ones should be handled by status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 400: a field or header has a wrong value.
    BadRequest,
    /// 400: the body is not valid JSON.
    InvalidJson,
    /// 422: the JSON is valid but doesn't have the expected fields or types.
    InvalidBody,
    /// 400: a value in the path (such as a case ID) has the wrong format.
    InvalidPath,
    /// 415: the body must be sent with `content-type: application/json`.
    UnsupportedMediaType,
    /// 413: the body is larger than the API accepts (32 KiB).
    PayloadTooLarge,
    /// 401: wrong case number or recovery PIN, or wrong reviewer credentials (deliberately
    /// ambiguous on unknown users).
    Unauthorized,
    /// 401: the reviewer account has TOTP enabled and `totp_code` was not provided.
    MfaRequired,
    /// 401: the session token (case or reviewer) is missing, malformed, expired or no longer valid
    /// (for example after a PIN change, suspension, role change, or credential reset). Sign in again.
    InvalidToken,
    /// 403: the session token doesn't carry the scope or role this needs.
    InsufficientScope,
    /// 404: no such thing, or a wrong key (deliberately the same answer).
    NotFound,
    /// 409: the case is not in a state that allows this.
    Conflict,
    /// 422: well formed, but can't be accepted (e.g. attestation not confirmed).
    Unprocessable,
    /// 429: too many requests from this address; see `Retry-After`.
    RateLimited,
    /// 429: too many wrong PINs for this case, so sign-in is paused; see `Retry-After`.
    CaseLocked,
    /// 429: too many failed sign-in attempts for this reviewer account; see `Retry-After`.
    AccountLocked,
    /// 500: something failed on the server. Nothing about it is sent.
    Internal,
    /// 503: a service this endpoint needs is missing or not answering.
    Unavailable,
    /// 503: the queue (Redis) is not answering. Saved changes are kept and sent later.
    QueueUnavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// The client sent something invalid (HTTP 400).
    #[error("{0}")]
    BadRequest(String),

    /// Wrong case number or PIN, or wrong reviewer credentials (HTTP 401, `unauthorized`).
    #[error("{0}")]
    Unauthorized(String),

    /// Reviewer has TOTP enabled and didn't send a code yet (HTTP 401, `mfa_required`).
    #[error("{0}")]
    MfaRequired(String),

    /// No usable session token (HTTP 401, `invalid_token`, with `WWW-Authenticate`).
    #[error("{0}")]
    InvalidToken(String),

    /// The token lacks a scope (HTTP 403, `insufficient_scope`).
    #[error("{0}")]
    InsufficientScope(String),

    /// Too many wrong PINs: sign-in to this case is paused (HTTP 429, `case_locked`,
    /// with `Retry-After`).
    #[error("too many wrong PINs for this case, try again in {}", wait_words(*retry_after_secs))]
    CaseLocked { retry_after_secs: u64 },

    /// Too many failed sign-in attempts for a reviewer account (HTTP 429, `account_locked`,
    /// with `Retry-After`).
    #[error("too many failed sign-in attempts, try again in {}", wait_words(*retry_after_secs))]
    AccountLocked { retry_after_secs: u64 },

    /// The thing asked for does not exist, or the key was wrong (HTTP 404).
    #[error("{0}")]
    NotFound(String),

    /// The request is well formed but can't be accepted as it is (HTTP 422).
    #[error("{0}")]
    Unprocessable(String),

    /// The case is not in a state that allows this, or changed meanwhile (HTTP 409).
    #[error("{0}")]
    Conflict(String),

    /// Something failed on our side that isn't the database or Redis (HTTP 500).
    /// The detail is logged, never sent.
    #[error("internal error")]
    Internal(String),

    /// A service this endpoint needs is missing or not answering (HTTP 503).
    #[error("{0}")]
    Unavailable(String),

    /// The body or path could not be read: bad JSON, wrong content type, too large...
    /// Status and code come from what went wrong.
    #[error("{message}")]
    Rejected {
        status: StatusCode,
        code: ErrorCode,
        message: String,
    },

    /// Something failed in the database (HTTP 500).
    #[error("database error")]
    Database(#[from] sqlx::Error),

    /// Redis is unreachable, so the platform can't be told (HTTP 503).
    /// Nothing is saved in this case, so it is safe to simply try again.
    #[error("the queue is not answering, please try again")]
    Queue(#[from] QueueError),
}

impl ApiError {
    /// The HTTP status and error code for this error.
    pub fn status_and_code(&self) -> (StatusCode, ErrorCode) {
        match self {
            ApiError::BadRequest(_) => (StatusCode::BAD_REQUEST, ErrorCode::BadRequest),
            ApiError::Unauthorized(_) => (StatusCode::UNAUTHORIZED, ErrorCode::Unauthorized),
            ApiError::MfaRequired(_) => (StatusCode::UNAUTHORIZED, ErrorCode::MfaRequired),
            ApiError::InvalidToken(_) => (StatusCode::UNAUTHORIZED, ErrorCode::InvalidToken),
            ApiError::InsufficientScope(_) => (StatusCode::FORBIDDEN, ErrorCode::InsufficientScope),
            ApiError::CaseLocked { .. } => (StatusCode::TOO_MANY_REQUESTS, ErrorCode::CaseLocked),
            ApiError::AccountLocked { .. } => {
                (StatusCode::TOO_MANY_REQUESTS, ErrorCode::AccountLocked)
            }
            ApiError::NotFound(_) => (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            ApiError::Unprocessable(_) => {
                (StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::Unprocessable)
            }
            ApiError::Conflict(_) => (StatusCode::CONFLICT, ErrorCode::Conflict),
            ApiError::Internal(_) | ApiError::Database(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal)
            }
            ApiError::Unavailable(_) => (StatusCode::SERVICE_UNAVAILABLE, ErrorCode::Unavailable),
            ApiError::Rejected { status, code, .. } => (*status, *code),
            ApiError::Queue(_) => (StatusCode::SERVICE_UNAVAILABLE, ErrorCode::QueueUnavailable),
        }
    }
}

/// An error answer with the given status, code and message.
pub fn error_response(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(ErrorBody {
            error: message.into(),
            code,
        }),
    )
        .into_response()
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        // Log the real cause on the server, but don't leak it to clients.
        match &self {
            ApiError::Internal(detail) => tracing::error!(%detail, "internal error"),
            ApiError::Database(e) => tracing::error!(error = %e, "database error"),
            ApiError::Queue(e) => tracing::error!(error = %e, "queue error"),
            _ => {}
        }
        let (status, code) = self.status_and_code();
        let mut res = error_response(status, code, self.to_string());
        match &self {
            ApiError::InvalidToken(_) => {
                res.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    HeaderValue::from_static(r#"Bearer realm="unseen", error="invalid_token""#),
                );
            }
            ApiError::InsufficientScope(_) => {
                res.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    HeaderValue::from_static(
                        r#"Bearer realm="unseen", error="insufficient_scope""#,
                    ),
                );
            }
            ApiError::CaseLocked { retry_after_secs }
            | ApiError::AccountLocked { retry_after_secs } => {
                res.headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from(*retry_after_secs));
            }
            _ => {}
        }
        res
    }
}

/// "45 seconds", "15 minutes", "2 hours": rounded up, for messages.
fn wait_words(secs: u64) -> String {
    let (n, unit) = if secs < 120 {
        (secs.max(1), "second")
    } else if secs < 2 * 3600 {
        (secs.div_ceil(60), "minute")
    } else {
        (secs.div_ceil(3600), "hour")
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        let status = rejection.status();
        let (code, message) = match &rejection {
            JsonRejection::JsonDataError(_) => (ErrorCode::InvalidBody, rejection.body_text()),
            JsonRejection::JsonSyntaxError(_) => (ErrorCode::InvalidJson, rejection.body_text()),
            JsonRejection::MissingJsonContentType(_) => (
                ErrorCode::UnsupportedMediaType,
                "send the body as JSON, with content-type: application/json".to_string(),
            ),
            _ if status == StatusCode::PAYLOAD_TOO_LARGE => (
                ErrorCode::PayloadTooLarge,
                format!(
                    "the request body is larger than {} KiB",
                    crate::MAX_BODY_BYTES / 1024
                ),
            ),
            _ => (ErrorCode::BadRequest, rejection.body_text()),
        };
        ApiError::Rejected {
            status,
            code,
            message,
        }
    }
}

impl From<PathRejection> for ApiError {
    fn from(rejection: PathRejection) -> Self {
        let status = rejection.status();
        let code = if status.is_server_error() {
            ErrorCode::Internal
        } else {
            ErrorCode::InvalidPath
        };
        ApiError::Rejected {
            status,
            code,
            message: rejection.body_text(),
        }
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        ApiError::BadRequest(rejection.body_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_carries_a_code() {
        let cases = [
            (ApiError::BadRequest("x".into()), 400, "bad_request"),
            (ApiError::Unauthorized("x".into()), 401, "unauthorized"),
            (ApiError::MfaRequired("x".into()), 401, "mfa_required"),
            (ApiError::InvalidToken("x".into()), 401, "invalid_token"),
            (
                ApiError::InsufficientScope("x".into()),
                403,
                "insufficient_scope",
            ),
            (
                ApiError::CaseLocked {
                    retry_after_secs: 900,
                },
                429,
                "case_locked",
            ),
            (
                ApiError::AccountLocked {
                    retry_after_secs: 900,
                },
                429,
                "account_locked",
            ),
            (ApiError::NotFound("x".into()), 404, "not_found"),
            (ApiError::Unprocessable("x".into()), 422, "unprocessable"),
            (ApiError::Conflict("x".into()), 409, "conflict"),
            (ApiError::Internal("secret detail".into()), 500, "internal"),
            (ApiError::Unavailable("x".into()), 503, "unavailable"),
        ];
        for (err, status, code) in cases {
            let (s, c) = err.status_and_code();
            assert_eq!(s.as_u16(), status);
            assert_eq!(serde_json::to_value(c).unwrap(), code);
        }
    }

    #[test]
    fn auth_errors_carry_their_headers() {
        let res = ApiError::InvalidToken("x".into()).into_response();
        assert!(
            res.headers()[header::WWW_AUTHENTICATE]
                .to_str()
                .unwrap()
                .starts_with("Bearer ")
        );
        let res = ApiError::CaseLocked {
            retry_after_secs: 900,
        }
        .into_response();
        assert_eq!(res.headers()[header::RETRY_AFTER], "900");
    }

    #[test]
    fn lock_waits_read_naturally() {
        assert_eq!(wait_words(0), "1 second");
        assert_eq!(wait_words(1), "1 second");
        assert_eq!(wait_words(90), "90 seconds");
        assert_eq!(wait_words(900), "15 minutes");
        assert_eq!(wait_words(901), "16 minutes");
        assert_eq!(wait_words(24 * 3600), "24 hours");
        assert_eq!(
            ApiError::CaseLocked {
                retry_after_secs: 900
            }
            .to_string(),
            "too many wrong PINs for this case, try again in 15 minutes"
        );
    }

    #[test]
    fn internal_details_are_never_sent() {
        assert_eq!(
            ApiError::Internal("secret detail".into()).to_string(),
            "internal error"
        );
    }
}
