//! Axum's `Json`, `Path` and `Query` extractors, but a bad body, path or query is answered with the
//! API's usual JSON error (`{ "error", "code" }`) instead of plain text.

use axum::extract::FromRequest;
use axum::extract::FromRequestParts;

use crate::error::ApiError;

/// A JSON request body. Too large (over [`crate::MAX_BODY_BYTES`]), not JSON, or the
/// wrong shape gives 413, 415, 400 or 422 with a `code`.
#[derive(Debug, FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct Json<T>(pub T);

/// Values from the URL path, such as a case ID. A wrong format gives 400 `invalid_path`.
#[derive(Debug, FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub struct Path<T>(pub T);

/// Values after the `?` in the URL. A wrong format gives 400 `bad_request`.
#[derive(Debug, FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(ApiError))]
pub struct Query<T>(pub T);
