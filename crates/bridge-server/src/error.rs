use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::store::StoreError;

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        let status = match error {
            StoreError::Stale => StatusCode::CONFLICT,
            StoreError::BadId => StatusCode::BAD_REQUEST,
            StoreError::Corrupt | StoreError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        if let StoreError::Io(cause) = &error {
            tracing::error!(%cause, "storage failed");
        }
        Self::new(status, error.to_string())
    }
}
