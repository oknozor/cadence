use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_core::model::{
    DecisionRequest, Import, LidarrCheck, LidarrPage, RematchResult, RevisionRequest,
    SearchRequest, SelectRequest, SkipRequest, TrackListReply,
};
use serde::Deserialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::identity::User;
use crate::review;
use crate::routes::{body, query};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditionQuery {
    edition_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseQuery {
    musicbrainz_id: Option<String>,
}

async fn decisions(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<DecisionRequest>, JsonRejection>,
) -> Result<Json<Import>, ApiError> {
    let request = body(received)?;
    review::decide(&state, &user, &id, request).await.map(Json)
}

async fn search(
    user: User,
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    received: Result<Json<SearchRequest>, JsonRejection>,
) -> Result<Json<Import>, ApiError> {
    let request = body(received)?;
    review::search(&state, &user, &id, &group, request)
        .await
        .map(Json)
}

async fn select(
    user: User,
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    received: Result<Json<SelectRequest>, JsonRejection>,
) -> Result<Json<Import>, ApiError> {
    let request = body(received)?;
    review::select(&state, &user, &id, &group, request)
        .await
        .map(Json)
}

async fn skip(
    user: User,
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    received: Result<Json<SkipRequest>, JsonRejection>,
) -> Result<Json<Import>, ApiError> {
    let request = body(received)?;
    review::skip(&state, &user, &id, &group, request)
        .await
        .map(Json)
}

async fn tracks(
    user: User,
    State(state): State<AppState>,
    Path((id, group, release)): Path<(String, String, String)>,
    received: Result<Query<EditionQuery>, QueryRejection>,
) -> Result<Json<TrackListReply>, ApiError> {
    let edition = query(received)?.edition_id;
    review::track_list(&state, &user, &id, &group, &release, edition.as_deref())
        .await
        .map(Json)
}

async fn lidarr_page(
    user: User,
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    received: Result<Query<ReleaseQuery>, QueryRejection>,
) -> Result<Json<LidarrPage>, ApiError> {
    let release = query(received)?.musicbrainz_id;
    review::page_in_lidarr(&state, &user, &id, &group, release.as_deref())
        .await
        .map(Json)
}

async fn rematch(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<RevisionRequest>, JsonRejection>,
) -> Result<Json<RematchResult>, ApiError> {
    let request = body(received)?;
    review::rematch(&state, &user, &id, request.expected_revision)
        .await
        .map(Json)
}

async fn check_lidarr(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
    received: Result<Json<RevisionRequest>, JsonRejection>,
) -> Result<Json<Vec<LidarrCheck>>, ApiError> {
    let request = body(received)?;
    review::check_lidarr(&state, &user, &id, request.expected_revision)
        .await
        .map(Json)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/bridge/imports/{id}/decisions", post(decisions))
        .route("/api/bridge/imports/{id}/groups/{gid}/search", post(search))
        .route("/api/bridge/imports/{id}/groups/{gid}/select", post(select))
        .route("/api/bridge/imports/{id}/groups/{gid}/skip", post(skip))
        .route(
            "/api/bridge/imports/{id}/groups/{gid}/releases/{mbid}/tracks",
            get(tracks),
        )
        .route(
            "/api/bridge/imports/{id}/groups/{gid}/lidarr-page",
            get(lidarr_page),
        )
        .route("/api/bridge/imports/{id}/rematch", post(rematch))
        .route("/api/bridge/imports/{id}/check-lidarr", post(check_lidarr))
}
