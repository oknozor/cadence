use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Redirect;
use axum::routing::{get, post};
use axum::{Json, Router};
use bridge_core::model::{
    Import, ImportRequest, ImportSummary, SourcePlaylist, SpotifyLoginUrl, SpotifyStatus,
};

use crate::app::AppState;
use crate::error::ApiError;
use crate::identity::User;
use crate::imports::{import_playlist, iso_time, list_playlists, load, remove_import};
use crate::requests::recover_interrupted;
use crate::routes::body;
use crate::spotify::{CallbackParams, nonce_of, relay_callback};

const LOGIN_FAILED: &str = "Spotify login failed. Connect Spotify again.";
const HOME: &str = "/bridge";

fn login_failed() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, LOGIN_FAILED)
}

async fn login(user: User, State(state): State<AppState>) -> Json<SpotifyLoginUrl> {
    let nonce = state.vault.begin_login(&user.uid);
    let callback = relay_callback(&state.settings.public_url, &nonce);
    Json(SpotifyLoginUrl {
        url: state.login.authorize_url(&callback),
    })
}

async fn finish_login(
    state: &AppState,
    user: &User,
    nonce: &str,
    params: &CallbackParams,
) -> Result<Redirect, ApiError> {
    if !state.vault.take_login(nonce, &user.uid) {
        return Err(login_failed());
    }
    let grant = state.login.grant(params).await?.ok_or_else(login_failed)?;
    state.vault.store(&user.uid, grant.token, grant.lifetime);
    Ok(Redirect::to(HOME))
}

async fn relay_return(
    user: User,
    State(state): State<AppState>,
    Path(nonce): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Redirect, ApiError> {
    let params = CallbackParams::parse(query.as_deref().unwrap_or_default());
    finish_login(&state, &user, &nonce, &params).await
}

async fn own_return(
    user: User,
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Redirect, ApiError> {
    let params = CallbackParams::parse(query.as_deref().unwrap_or_default());
    let nonce = params
        .single("state")
        .and_then(|callback| nonce_of(&state.settings.public_url, callback))
        .ok_or_else(login_failed)?;
    finish_login(&state, &user, nonce, &params).await
}

async fn status(user: User, State(state): State<AppState>) -> Json<SpotifyStatus> {
    let expires = state.vault.expires_at(&user.uid);
    Json(SpotifyStatus {
        connected: expires.is_some(),
        expires_at: expires.map(iso_time),
    })
}

async fn playlists(
    user: User,
    State(state): State<AppState>,
) -> Result<Json<Vec<SourcePlaylist>>, ApiError> {
    list_playlists(&state, &user).await.map(Json)
}

async fn create(
    user: User,
    State(state): State<AppState>,
    received: Result<Json<ImportRequest>, JsonRejection>,
) -> Result<Json<Import>, ApiError> {
    let request = body(received)?;
    import_playlist(&state, &user, &request.source, &request.playlist_id)
        .await
        .map(Json)
}

async fn list(
    user: User,
    State(state): State<AppState>,
) -> Result<Json<Vec<ImportSummary>>, ApiError> {
    Ok(Json(state.store.list_imports(&user.uid)?))
}

async fn read(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Import>, ApiError> {
    let mut import = load(&state, &user, &id)?;
    if state.activity.running(&user.uid, &id).is_none() {
        recover_interrupted(&mut import.requests);
    }
    Ok(Json(import))
}

async fn remove(
    user: User,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    remove_import(&state, &user, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/bridge/spotify/login", get(login))
        .route("/api/bridge/spotify/callback", get(own_return))
        .route(
            "/api/bridge/spotify/callback/{nonce}/oauth.html",
            get(relay_return),
        )
        .route("/api/bridge/spotify/status", get(status))
        .route("/api/bridge/spotify/playlists", get(playlists))
        .route("/api/bridge/imports", post(create).get(list))
        .route("/api/bridge/imports/{id}", get(read).delete(remove))
}
