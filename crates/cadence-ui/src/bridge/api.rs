use bridge_core::model::{
    ConfirmRequest, ConfirmSummary, DecisionRequest, Import, ImportRequest, ImportSummary,
    LidarrCheck, LidarrPage, RematchResult, RequestsReply, RetrySearchRequest, RevisionRequest,
    SearchRequest, SelectRequest, SkipRequest, SourcePlaylist, SpotifyLoginUrl, SpotifyStatus,
    SyncRequest, SyncResult, TrackListReply,
};
use bridge_core::sync_rules::SyncPreview;
use reqwest::{Client, Method, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const UNREACHABLE: &str =
    "Playlist Bridge could not be reached. Check your connection, then reload the page.";
const NOT_UNDERSTOOD: &str = "The server answer was not understood. Reload the page.";

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    pub body: Option<Value>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Me {
    pub uid: String,
    pub username: String,
}

fn failure(status: u16, message: &str) -> ApiError {
    ApiError {
        status,
        message: message.to_string(),
        body: None,
    }
}

pub fn error_from(status: u16, text: &str) -> ApiError {
    let body: Option<Value> = serde_json::from_str(text).ok();
    let message = body
        .as_ref()
        .and_then(|body| body.get("error"))
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map_or_else(
            || {
                format!(
                    "The server answered with an error ({status}). Reload the page and try again."
                )
            },
            String::from,
        );
    ApiError {
        status,
        message,
        body,
    }
}

pub fn endpoint(origin: &str, segments: &[&str], query: &[(&str, &str)]) -> Option<Url> {
    let mut url = Url::parse(origin).ok()?;
    url.path_segments_mut()
        .ok()?
        .clear()
        .extend(["api", "bridge"])
        .extend(segments);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Some(url)
}

async fn origin() -> Result<String, ApiError> {
    dioxus::document::eval("return window.location.origin;")
        .join::<String>()
        .await
        .map_err(|_| failure(0, UNREACHABLE))
}

async fn exchange<B: Serialize>(
    method: Method,
    segments: &[&str],
    query: &[(&str, &str)],
    body: Option<&B>,
) -> Result<(u16, String), ApiError> {
    let url = endpoint(&origin().await?, segments, query).ok_or_else(|| failure(0, UNREACHABLE))?;
    let mut request = Client::new().request(method, url);
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request.send().await.map_err(|_| failure(0, UNREACHABLE))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|_| failure(status.as_u16(), UNREACHABLE))?;
    if status.is_success() {
        Ok((status.as_u16(), text))
    } else {
        Err(error_from(status.as_u16(), &text))
    }
}

fn decode<T: DeserializeOwned>((status, text): (u16, String)) -> Result<T, ApiError> {
    serde_json::from_str(&text).map_err(|_| failure(status, NOT_UNDERSTOOD))
}

async fn get<T: DeserializeOwned>(
    segments: &[&str],
    query: &[(&str, &str)],
) -> Result<T, ApiError> {
    decode(exchange::<()>(Method::GET, segments, query, None).await?)
}

async fn post<T: DeserializeOwned, B: Serialize>(
    segments: &[&str],
    body: &B,
) -> Result<T, ApiError> {
    decode(exchange(Method::POST, segments, &[], Some(body)).await?)
}

async fn post_empty<T: DeserializeOwned>(segments: &[&str]) -> Result<T, ApiError> {
    decode(exchange::<()>(Method::POST, segments, &[], None).await?)
}

pub async fn me() -> Result<Me, ApiError> {
    get(&["me"], &[]).await
}

pub async fn spotify_login() -> Result<SpotifyLoginUrl, ApiError> {
    get(&["spotify", "login"], &[]).await
}

pub async fn spotify_status() -> Result<SpotifyStatus, ApiError> {
    get(&["spotify", "status"], &[]).await
}

pub async fn spotify_playlists() -> Result<Vec<SourcePlaylist>, ApiError> {
    get(&["spotify", "playlists"], &[]).await
}

pub async fn imports() -> Result<Vec<ImportSummary>, ApiError> {
    get(&["imports"], &[]).await
}

pub async fn create_import(request: &ImportRequest) -> Result<Import, ApiError> {
    post(&["imports"], request).await
}

pub async fn read_import(id: &str) -> Result<Import, ApiError> {
    get(&["imports", id], &[]).await
}

pub async fn remove_import(id: &str) -> Result<(), ApiError> {
    exchange::<()>(Method::DELETE, &["imports", id], &[], None).await?;
    Ok(())
}

pub async fn decide(id: &str, request: &DecisionRequest) -> Result<Import, ApiError> {
    post(&["imports", id, "decisions"], request).await
}

pub async fn search_group(
    id: &str,
    group: &str,
    request: &SearchRequest,
) -> Result<Import, ApiError> {
    post(&["imports", id, "groups", group, "search"], request).await
}

pub async fn select_release(
    id: &str,
    group: &str,
    request: &SelectRequest,
) -> Result<Import, ApiError> {
    post(&["imports", id, "groups", group, "select"], request).await
}

pub async fn skip_group(id: &str, group: &str, request: &SkipRequest) -> Result<Import, ApiError> {
    post(&["imports", id, "groups", group, "skip"], request).await
}

pub async fn release_tracks(
    id: &str,
    group: &str,
    release: &str,
    edition: Option<&str>,
) -> Result<TrackListReply, ApiError> {
    let query: Vec<_> = edition
        .map(|edition| ("editionId", edition))
        .into_iter()
        .collect();
    get(
        &[
            "imports", id, "groups", group, "releases", release, "tracks",
        ],
        &query,
    )
    .await
}

pub async fn lidarr_page(
    id: &str,
    group: &str,
    release: Option<&str>,
) -> Result<LidarrPage, ApiError> {
    let query: Vec<_> = release
        .map(|release| ("musicbrainzId", release))
        .into_iter()
        .collect();
    get(&["imports", id, "groups", group, "lidarr-page"], &query).await
}

pub async fn rematch(id: &str, request: &RevisionRequest) -> Result<RematchResult, ApiError> {
    post(&["imports", id, "rematch"], request).await
}

pub async fn check_lidarr(
    id: &str,
    request: &RevisionRequest,
) -> Result<Vec<LidarrCheck>, ApiError> {
    post(&["imports", id, "check-lidarr"], request).await
}

pub async fn confirm_summary(id: &str) -> Result<ConfirmSummary, ApiError> {
    post_empty(&["imports", id, "confirm-summary"]).await
}

pub async fn confirm(id: &str, request: &ConfirmRequest) -> Result<RequestsReply, ApiError> {
    post(&["imports", id, "confirm"], request).await
}

pub async fn requests(id: &str) -> Result<RequestsReply, ApiError> {
    get(&["imports", id, "requests"], &[]).await
}

pub async fn resume(id: &str) -> Result<RequestsReply, ApiError> {
    post_empty(&["imports", id, "resume"]).await
}

pub async fn retry_search(
    id: &str,
    request: &RetrySearchRequest,
) -> Result<RequestsReply, ApiError> {
    post(&["imports", id, "retry-search"], request).await
}

pub async fn sync_preview(id: &str) -> Result<SyncPreview, ApiError> {
    post_empty(&["imports", id, "sync-preview"]).await
}

pub async fn sync(id: &str, request: &SyncRequest) -> Result<SyncResult, ApiError> {
    post(&["imports", id, "sync"], request).await
}
