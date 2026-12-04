use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use bridge_core::model::{SyncRequest, SyncResult};
use bridge_core::sync_rules::SyncPreview;

use crate::app::AppState;
use crate::error::ApiError;
use crate::identity::User;
use crate::routes::{body, not_understood};
use crate::sync::{self, SyncError};

async fn preview(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SyncPreview>, ApiError> {
    sync::preview(&state, &user, &id).await.map(Json)
}

async fn write(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<SyncRequest>, JsonRejection>,
) -> Result<Json<SyncResult>, SyncError> {
    let request = body(received)?;
    if request.preview_id.is_empty() {
        return Err(not_understood().into());
    }
    sync::sync(state, user, id, request).await.map(Json)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/bridge/imports/{id}/sync-preview", post(preview))
        .route("/api/bridge/imports/{id}/sync", post(write))
}
