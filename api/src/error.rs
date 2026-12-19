//! One error type for the whole API, turned into a JSON response like
//! `{ "error": "...", "code": "..." }` with the right HTTP status code.
//!
//! `error` is a sentence for people. `code` is a short fixed word for programs, so a
//! client can react to "rate_limited" or "payload_too_large" without parsing English.
//! New codes may be added later; clients should treat an unknown code like its status.

use axum::{
    Json,
    extract::rejection::{JsonRejection, PathRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use unseen_common::queue::QueueError;
use utoipa::ToSchema;

/// The body of every error answer.
#[derive(Debug, Serialize, ToSchema)]
#[schema(example = json!({ "error": "case not found or wrong recovery PIN", "code": "not_found" }))]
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
    /// 404: no such thing, or a wrong key or PIN (deliberately the same answer).
    NotFound,
    /// 409: the case is not in a state that allows this.
    Conflict,
    /// 422: well formed, but can't be accepted (e.g. attestation not confirmed).
    Unprocessable,
    /// 429: too many requests from this address; see `Retry-After`.
    RateLimited,
    /// 500: something failed on the server. Nothing about it is sent.
    Internal,
    /// 503: a service this endpoint needs is missing or not answering.
    Unavailable,
    /// 503: the platform notification could not be queued. Nothing was saved; try again.
    QueueUnavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// The client sent something invalid (HTTP 400).
    #[error("{0}")]
    BadRequest(String),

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
    #[error("could not queue the platform notification, please try again")]
    Queue(#[from] QueueError),
}

impl ApiError {
    /// The HTTP status and error code for this error.
    pub fn status_and_code(&self) -> (StatusCode, ErrorCode) {
        match self {
            ApiError::BadRequest(_) => (StatusCode::BAD_REQUEST, ErrorCode::BadRequest),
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
        error_response(status, code, self.to_string())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_carries_a_code() {
        let cases = [
            (ApiError::BadRequest("x".into()), 400, "bad_request"),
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
    fn internal_details_are_never_sent() {
        assert_eq!(
            ApiError::Internal("secret detail".into()).to_string(),
            "internal error"
        );
    }
}
