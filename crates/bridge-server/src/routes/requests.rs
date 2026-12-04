use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_core::model::{ConfirmRequest, ConfirmSummary, RequestsReply, RetrySearchRequest};

use crate::app::AppState;
use crate::error::ApiError;
use crate::identity::User;
use crate::requests::{self, ConfirmError};
use crate::routes::{body, not_understood};

type Accepted = (StatusCode, Json<RequestsReply>);

fn accepted(reply: RequestsReply) -> Accepted {
    (StatusCode::ACCEPTED, Json(reply))
}

async fn summary(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ConfirmSummary>, ApiError> {
    requests::confirm_summary(&state, &user, &id)
        .await
        .map(Json)
}

async fn confirm(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<Accepted, ConfirmError> {
    let request = body(received)?;
    if request.plan_id.is_empty() {
        return Err(not_understood().into());
    }
    requests::confirm(&state, &user, &id, request)
        .await
        .map(accepted)
}

async fn statuses(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RequestsReply>, ApiError> {
    requests::statuses(&state, &user, &id).await.map(Json)
}

async fn resume(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Accepted, ApiError> {
    requests::resume(&state, &user, &id).await.map(accepted)
}

async fn retry_search(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<RetrySearchRequest>, JsonRejection>,
) -> Result<Accepted, ApiError> {
    let request = body(received)?;
    if request.musicbrainz_id.is_empty() {
        return Err(not_understood());
    }
    requests::retry_search(&state, &user, &id, &request.musicbrainz_id)
        .await
        .map(accepted)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/bridge/imports/{id}/confirm-summary", post(summary))
        .route("/api/bridge/imports/{id}/confirm", post(confirm))
        .route("/api/bridge/imports/{id}/requests", get(statuses))
        .route("/api/bridge/imports/{id}/resume", post(resume))
        .route("/api/bridge/imports/{id}/retry-search", post(retry_search))
}
