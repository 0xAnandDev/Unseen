//! One error type for the whole API, turned into a JSON response
//! like `{ "error": "..." }` with the right HTTP status code.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use unseen_common::queue::QueueError;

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

    /// Something failed in the database (HTTP 500).
    #[error("database error")]
    Database(#[from] sqlx::Error),

    /// Redis is unreachable, so the platform can't be told (HTTP 503).
    /// Nothing is saved in this case, so it is safe to simply try again.
    #[error("could not queue the platform notification, please try again")]
    Queue(#[from] QueueError),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::Unprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            ApiError::Internal(detail) => {
                tracing::error!(%detail, "internal error");
                StatusCode::INTERNAL_SERVER_ERROR
            }
            ApiError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            ApiError::Database(e) => {
                // Log the real cause on the server, but don't leak it to clients.
                tracing::error!(error = %e, "database error");
                StatusCode::INTERNAL_SERVER_ERROR
            }
            ApiError::Queue(e) => {
                tracing::error!(error = %e, "queue error");
                StatusCode::SERVICE_UNAVAILABLE
            }
        };
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}
