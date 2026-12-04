use axum::extract::Query;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::http::StatusCode;
use axum::{Json, Router};

use crate::app::AppState;
use crate::error::ApiError;

pub mod imports;
pub mod requests;
pub mod review;
pub mod sync;

const BAD_REQUEST: &str = "That request was not understood. Reload the page and try again.";

fn not_understood() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, BAD_REQUEST)
}

fn query<T>(received: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    received
        .map(|Query(value)| value)
        .map_err(|_| not_understood())
}

fn body<T>(received: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    received
        .map(|Json(value)| value)
        .map_err(|_| not_understood())
}

pub fn router() -> Router<AppState> {
    imports::router()
        .merge(review::router())
        .merge(requests::router())
        .merge(sync::router())
}
