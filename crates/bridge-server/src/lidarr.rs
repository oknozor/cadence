use std::time::Duration;

use axum::http::HeaderValue;
use bridge_core::lidarr_state::{LidarrAlbumStats, QueueItem};
use bridge_core::model::LidarrOptionIds;
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use url::form_urlencoded::byte_serialize;

use crate::BoxFuture;
use crate::error::ClientError;

pub const TIMEOUT: Duration = Duration::from_secs(30);

const API_KEY_HEADER: &str = "x-api-key";
const JSON_TYPE: &str = "application/json";
const HTML_TYPE: &str = "text/html";
const QUEUE_PAGE_SIZE: usize = 200;
const MAX_QUEUE_PAGES: usize = 20;
const ID_SEGMENT: &str = "{id}";
const ALLOWED_REQUESTS: [(Method, &str); 13] = [
    (Method::GET, "/api/v1/artist"),
    (Method::GET, "/api/v1/artist/{id}"),
    (Method::POST, "/api/v1/artist"),
    (Method::GET, "/api/v1/album"),
    (Method::GET, "/api/v1/album/lookup"),
    (Method::GET, "/api/v1/album/{id}"),
    (Method::PUT, "/api/v1/album/monitor"),
    (Method::POST, "/api/v1/command"),
    (Method::GET, "/api/v1/command/{id}"),
    (Method::GET, "/api/v1/queue"),
    (Method::GET, "/api/v1/rootfolder"),
    (Method::GET, "/api/v1/qualityprofile"),
    (Method::GET, "/api/v1/metadataprofile"),
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrAddOptions {
    #[serde(default)]
    pub monitor: String,
    #[serde(default)]
    pub search_for_missing_albums: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LidarrArtist {
    pub id: i64,
    pub artist_name: String,
    pub foreign_artist_id: String,
    pub monitored: bool,
    pub monitor_new_items: String,
    pub quality_profile_id: i64,
    pub metadata_profile_id: i64,
    pub path: String,
    pub root_folder_path: Option<String>,
    pub add_options: Option<LidarrAddOptions>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrNewArtist {
    pub foreign_artist_id: String,
    pub artist_name: String,
    pub root_folder_path: String,
    pub quality_profile_id: i64,
    pub metadata_profile_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrAlbum {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub title: String,
    pub foreign_album_id: String,
    #[serde(default)]
    pub artist_id: i64,
    #[serde(default)]
    pub monitored: bool,
    #[serde(default)]
    pub profile_id: i64,
    pub statistics: Option<LidarrAlbumStats>,
    pub artist: Option<LidarrArtist>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrRootFolder {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub accessible: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrQualityProfile {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrAlbumType {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrProfileType {
    pub album_type: LidarrAlbumType,
    pub allowed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrMetadataProfile {
    pub id: i64,
    pub name: String,
    pub primary_album_types: Vec<LidarrProfileType>,
    pub secondary_album_types: Vec<LidarrProfileType>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrCommand {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub queued: String,
    pub started: Option<String>,
    pub ended: Option<String>,
}

#[derive(Deserialize)]
struct StatusMessage {
    title: Option<String>,
    messages: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueRecord {
    album_id: Option<i64>,
    #[serde(default)]
    status: String,
    tracked_download_status: Option<String>,
    tracked_download_state: Option<String>,
    error_message: Option<String>,
    status_messages: Option<Vec<StatusMessage>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuePage {
    records: Vec<QueueRecord>,
    total_records: usize,
}

pub trait Downloads: Send + Sync {
    fn test_connection<'a>(&'a self) -> BoxFuture<'a, bool>;

    fn get_root_folders<'a>(&'a self) -> Answer<'a, Vec<LidarrRootFolder>>;

    fn get_quality_profiles<'a>(&'a self) -> Answer<'a, Vec<LidarrQualityProfile>>;

    fn get_metadata_profiles<'a>(&'a self) -> Answer<'a, Vec<LidarrMetadataProfile>>;

    fn get_artist<'a>(&'a self, artist_id: i64) -> Answer<'a, LidarrArtist>;

    fn get_artist_by_mb_id<'a>(&'a self, mbid: &'a str) -> Answer<'a, Option<LidarrArtist>>;

    fn add_artist<'a>(&'a self, artist: &'a LidarrNewArtist) -> Answer<'a, LidarrArtist>;

    fn get_albums_by_artist<'a>(&'a self, artist_id: i64) -> Answer<'a, Vec<LidarrAlbum>>;

    fn lookup_album<'a>(&'a self, mbid: &'a str) -> Answer<'a, Option<LidarrAlbum>>;

    fn set_album_monitored<'a>(&'a self, album_ids: &'a [i64], monitored: bool) -> Answer<'a, ()>;

    fn search_albums<'a>(&'a self, album_ids: &'a [i64]) -> Answer<'a, LidarrCommand>;

    fn get_queue<'a>(&'a self) -> Answer<'a, Vec<QueueItem>>;

    fn get_command<'a>(&'a self, command_id: i64) -> Answer<'a, LidarrCommand>;

    fn get_album<'a>(&'a self, album_id: i64) -> Answer<'a, LidarrAlbum>;

    fn resolve_options<'a>(
        &'a self,
        root: &'a str,
        quality: &'a str,
        metadata: &'a str,
    ) -> Answer<'a, LidarrOptionIds>;
}

pub type Answer<'a, T> = BoxFuture<'a, Result<T, ClientError>>;

pub struct LidarrClient {
    http: Client,
    base: String,
}

fn refused(message: impl Into<String>) -> ClientError {
    ClientError::NotApplied(message.into())
}

fn no_answer(method: &Method, path: &str) -> ClientError {
    ClientError::Unknown(format!(
        "Lidarr {method} {path} got no answer. Try again later."
    ))
}

fn unreadable(method: &Method, path: &str) -> ClientError {
    ClientError::Unknown(format!(
        "Lidarr {method} {path} gave an unreadable answer. Try again later."
    ))
}

fn matches_pattern(pattern: &str, path: &str) -> bool {
    let mut parts = path.split('/');
    let all_match = pattern.split('/').all(|expected| {
        parts.next().is_some_and(|part| {
            if expected == ID_SEGMENT {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
            } else {
                part == expected
            }
        })
    });
    all_match && parts.next().is_none()
}

fn is_allowed(method: &Method, path: &str) -> bool {
    ALLOWED_REQUESTS
        .iter()
        .any(|(allowed, pattern)| allowed == method && matches_pattern(pattern, path))
}

fn check_status(method: &Method, path: &str, status: StatusCode) -> Result<(), ClientError> {
    if status.is_success() {
        return Ok(());
    }
    if status.is_redirection() {
        return Err(ClientError::Unknown(
            "Lidarr answered with a redirect, which is refused. Ask the administrator to check its address."
                .to_string(),
        ));
    }
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(ClientError::Unauthorized);
    }
    let message = format!(
        "Lidarr {method} {path} answered {}. Try again later.",
        status.as_u16()
    );
    Err(if status.is_client_error() {
        ClientError::NotApplied(message)
    } else {
        ClientError::Unknown(message)
    })
}

async fn read_body(method: &Method, path: &str, response: Response) -> Result<Value, ClientError> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.contains(HTML_TYPE) {
        return Err(ClientError::Unknown(
            "Lidarr sent a web page instead of data. Ask the administrator to check its address."
                .to_string(),
        ));
    }
    if content_type.contains(JSON_TYPE) {
        return response.json().await.map_err(|_| unreadable(method, path));
    }
    if method == Method::PUT {
        return Ok(Value::Null);
    }
    Err(unreadable(method, path))
}

fn parse<T: DeserializeOwned>(method: &Method, path: &str, data: Value) -> Result<T, ClientError> {
    serde_json::from_value(data).map_err(|_| unreadable(method, path))
}

fn with_id<T>(method: &Method, path: &str, id: i64, value: T) -> Result<T, ClientError> {
    if id > 0 {
        Ok(value)
    } else {
        Err(unreadable(method, path))
    }
}

fn to_queue_item(record: QueueRecord) -> Option<QueueItem> {
    let status_messages = record
        .status_messages
        .unwrap_or_default()
        .into_iter()
        .flat_map(|message| {
            message
                .title
                .into_iter()
                .chain(message.messages.unwrap_or_default())
        })
        .collect();
    Some(QueueItem {
        album_id: record.album_id?,
        status: record.status,
        tracked_download_status: record.tracked_download_status,
        tracked_download_state: record.tracked_download_state,
        error_message: record.error_message,
        status_messages,
    })
}

fn named<'a, T>(
    found: Option<&'a T>,
    what: &str,
    name: &str,
    variable: &str,
) -> Result<&'a T, ClientError> {
    found.ok_or_else(|| {
        refused(format!(
            "Lidarr has no {what} named \"{name}\". Ask the administrator to fix {variable}."
        ))
    })
}

fn folder_path(path: &str) -> &str {
    path.trim_end_matches('/')
}

pub fn lidarr_page(public_url: &str, album_in_lidarr: bool, mbid: &str) -> String {
    let base = public_url.trim_end_matches('/');
    let id: String = byte_serialize(mbid.as_bytes()).collect();
    if album_in_lidarr {
        format!("{base}/album/{id}")
    } else {
        format!("{base}/add/search?term=lidarr%3A{id}")
    }
}

impl LidarrClient {
    pub fn new(url: &Url, api_key: &str) -> Result<Self, ClientError> {
        Self::with_timeout(url, api_key, TIMEOUT)
    }

    pub fn with_timeout(url: &Url, api_key: &str, timeout: Duration) -> Result<Self, ClientError> {
        let mut key = HeaderValue::from_str(api_key).map_err(|_| {
            refused("The Lidarr API key is not valid. Ask the administrator to fix it.")
        })?;
        key.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(API_KEY_HEADER, key);
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON_TYPE));
        let http = Client::builder()
            .default_headers(headers)
            .timeout(timeout)
            .redirect(Policy::none())
            .build()
            .map_err(|_| refused("The Lidarr client could not start. Try again later."))?;
        Ok(Self {
            http,
            base: url.as_str().trim_end_matches('/').to_string(),
        })
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value, ClientError> {
        if !is_allowed(&method, path) {
            return Err(refused(format!(
                "Lidarr request not allowed: {method} {path}"
            )));
        }
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.base));
        if !params.is_empty() {
            request = request.query(params);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| no_answer(&method, path))?;
        check_status(&method, path, response.status())?;
        read_body(&method, path, response).await
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<T, ClientError> {
        let data = self.send(Method::GET, path, params, None).await?;
        parse(&Method::GET, path, data)
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: Value) -> Result<T, ClientError> {
        let data = self.send(Method::POST, path, &[], Some(body)).await?;
        parse(&Method::POST, path, data)
    }

    async fn root_folders(&self) -> Result<Vec<LidarrRootFolder>, ClientError> {
        self.get("/api/v1/rootfolder", &[]).await
    }

    async fn quality_profiles(&self) -> Result<Vec<LidarrQualityProfile>, ClientError> {
        self.get("/api/v1/qualityprofile", &[]).await
    }

    async fn metadata_profiles(&self) -> Result<Vec<LidarrMetadataProfile>, ClientError> {
        self.get("/api/v1/metadataprofile", &[]).await
    }

    async fn artist(&self, artist_id: i64) -> Result<LidarrArtist, ClientError> {
        let path = format!("/api/v1/artist/{artist_id}");
        let artist: LidarrArtist = self.get(&path, &[]).await?;
        with_id(&Method::GET, &path, artist.id, artist)
    }

    async fn artist_by_mb_id(&self, mbid: &str) -> Result<Option<LidarrArtist>, ClientError> {
        let artists: Vec<LidarrArtist> = self.get("/api/v1/artist", &[("mbId", mbid)]).await?;
        Ok(artists
            .into_iter()
            .find(|artist| artist.foreign_artist_id == mbid))
    }

    async fn new_artist(&self, artist: &LidarrNewArtist) -> Result<LidarrArtist, ClientError> {
        let path = "/api/v1/artist";
        let body = json!({
            "foreignArtistId": artist.foreign_artist_id,
            "artistName": artist.artist_name,
            "rootFolderPath": artist.root_folder_path,
            "qualityProfileId": artist.quality_profile_id,
            "metadataProfileId": artist.metadata_profile_id,
            "monitored": false,
            "monitorNewItems": "none",
            "addOptions": { "monitor": "none", "searchForMissingAlbums": false },
        });
        let added: LidarrArtist = self.post(path, body).await?;
        with_id(&Method::POST, path, added.id, added)
    }

    async fn albums_by_artist(&self, artist_id: i64) -> Result<Vec<LidarrAlbum>, ClientError> {
        let id = artist_id.to_string();
        self.get("/api/v1/album", &[("artistId", &id)]).await
    }

    async fn find_album(&self, mbid: &str) -> Result<Option<LidarrAlbum>, ClientError> {
        let term = format!("lidarr:{mbid}");
        let albums: Vec<LidarrAlbum> = self.get("/api/v1/album/lookup", &[("term", &term)]).await?;
        Ok(albums
            .into_iter()
            .find(|album| album.foreign_album_id == mbid))
    }

    async fn monitor(&self, album_ids: &[i64], monitored: bool) -> Result<(), ClientError> {
        let body = json!({ "albumIds": album_ids, "monitored": monitored });
        self.send(Method::PUT, "/api/v1/album/monitor", &[], Some(body))
            .await
            .map(drop)
    }

    async fn search(&self, album_ids: &[i64]) -> Result<LidarrCommand, ClientError> {
        let path = "/api/v1/command";
        let body = json!({ "name": "AlbumSearch", "albumIds": album_ids });
        let command: LidarrCommand = self.post(path, body).await?;
        with_id(&Method::POST, path, command.id, command)
    }

    async fn queue(&self) -> Result<Vec<QueueItem>, ClientError> {
        let size = QUEUE_PAGE_SIZE.to_string();
        let mut items = Vec::new();
        let mut read = 0;
        for page in 1..=MAX_QUEUE_PAGES {
            let number = page.to_string();
            let data: QueuePage = self
                .get("/api/v1/queue", &[("page", &number), ("pageSize", &size)])
                .await?;
            let count = data.records.len();
            read += count;
            items.extend(data.records.into_iter().filter_map(to_queue_item));
            if count == 0 || read >= data.total_records {
                return Ok(items);
            }
        }
        Err(ClientError::Unknown(format!(
            "The Lidarr queue is longer than {MAX_QUEUE_PAGES} pages. Ask the administrator to clear it."
        )))
    }

    async fn command(&self, command_id: i64) -> Result<LidarrCommand, ClientError> {
        let path = format!("/api/v1/command/{command_id}");
        let command: LidarrCommand = self.get(&path, &[]).await?;
        with_id(&Method::GET, &path, command.id, command)
    }

    async fn album(&self, album_id: i64) -> Result<LidarrAlbum, ClientError> {
        let path = format!("/api/v1/album/{album_id}");
        let album: LidarrAlbum = self.get(&path, &[]).await?;
        with_id(&Method::GET, &path, album.id, album)
    }

    async fn options(
        &self,
        root: &str,
        quality: &str,
        metadata: &str,
    ) -> Result<LidarrOptionIds, ClientError> {
        let folders = self.root_folders().await?;
        let folder = named(
            folders
                .iter()
                .find(|f| folder_path(&f.path) == folder_path(root))
                .or_else(|| folders.iter().find(|f| f.name == root)),
            "root folder",
            root,
            "LIDARR_ROOT_FOLDER",
        )?;
        if !folder.accessible {
            return Err(refused(format!(
                "Lidarr cannot reach the root folder \"{}\". Ask the administrator to check it.",
                folder.path
            )));
        }
        let qualities = self.quality_profiles().await?;
        let quality_profile = named(
            qualities.iter().find(|p| p.name == quality),
            "quality profile",
            quality,
            "LIDARR_QUALITY_PROFILE",
        )?;
        let metadatas = self.metadata_profiles().await?;
        let metadata_profile = named(
            metadatas.iter().find(|p| p.name == metadata),
            "metadata profile",
            metadata,
            "LIDARR_METADATA_PROFILE",
        )?;
        Ok(LidarrOptionIds {
            root_folder_path: folder.path.clone(),
            quality_profile_id: quality_profile.id,
            metadata_profile_id: metadata_profile.id,
        })
    }
}

impl Downloads for LidarrClient {
    fn test_connection<'a>(&'a self) -> BoxFuture<'a, bool> {
        Box::pin(async move { self.root_folders().await.is_ok() })
    }

    fn get_root_folders<'a>(&'a self) -> Answer<'a, Vec<LidarrRootFolder>> {
        Box::pin(self.root_folders())
    }

    fn get_quality_profiles<'a>(&'a self) -> Answer<'a, Vec<LidarrQualityProfile>> {
        Box::pin(self.quality_profiles())
    }

    fn get_metadata_profiles<'a>(&'a self) -> Answer<'a, Vec<LidarrMetadataProfile>> {
        Box::pin(self.metadata_profiles())
    }

    fn get_artist<'a>(&'a self, artist_id: i64) -> Answer<'a, LidarrArtist> {
        Box::pin(self.artist(artist_id))
    }

    fn get_artist_by_mb_id<'a>(&'a self, mbid: &'a str) -> Answer<'a, Option<LidarrArtist>> {
        Box::pin(self.artist_by_mb_id(mbid))
    }

    fn add_artist<'a>(&'a self, artist: &'a LidarrNewArtist) -> Answer<'a, LidarrArtist> {
        Box::pin(self.new_artist(artist))
    }

    fn get_albums_by_artist<'a>(&'a self, artist_id: i64) -> Answer<'a, Vec<LidarrAlbum>> {
        Box::pin(self.albums_by_artist(artist_id))
    }

    fn lookup_album<'a>(&'a self, mbid: &'a str) -> Answer<'a, Option<LidarrAlbum>> {
        Box::pin(self.find_album(mbid))
    }

    fn set_album_monitored<'a>(&'a self, album_ids: &'a [i64], monitored: bool) -> Answer<'a, ()> {
        Box::pin(self.monitor(album_ids, monitored))
    }

    fn search_albums<'a>(&'a self, album_ids: &'a [i64]) -> Answer<'a, LidarrCommand> {
        Box::pin(self.search(album_ids))
    }

    fn get_queue<'a>(&'a self) -> Answer<'a, Vec<QueueItem>> {
        Box::pin(self.queue())
    }

    fn get_command<'a>(&'a self, command_id: i64) -> Answer<'a, LidarrCommand> {
        Box::pin(self.command(command_id))
    }

    fn get_album<'a>(&'a self, album_id: i64) -> Answer<'a, LidarrAlbum> {
        Box::pin(self.album(album_id))
    }

    fn resolve_options<'a>(
        &'a self,
        root: &'a str,
        quality: &'a str,
        metadata: &'a str,
    ) -> Answer<'a, LidarrOptionIds> {
        Box::pin(self.options(root, quality, metadata))
    }
}
