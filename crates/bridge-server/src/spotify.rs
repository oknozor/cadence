use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use bridge_core::model::{SourcePlaylist, SourceTrack};
use rand::RngCore;
use rand::rngs::OsRng;
use reqwest::header::RETRY_AFTER;
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;
use tokio::time::Instant;
use url::Url;

use crate::BoxFuture;
use crate::rate_limit::Clock;
use crate::settings::Secret;

pub const API_URL: &str = "https://api.spotify.com";
pub const ACCOUNTS_URL: &str = "https://accounts.spotify.com";

const LIDARR_CLIENT_ID: &str = "848082790c32436d8a0405fddca0aa18";
const LIDARR_REDIRECT: &str = "https://spotify.lidarr.audio/auth";
const SCOPE: &str = "playlist-read-private playlist-read-collaborative";
const CALLBACK_PATH: &str = "/api/bridge/spotify/callback";
const RELAY_FILE: &str = "/oauth.html";
const TIMEOUT: Duration = Duration::from_secs(30);
const LOGIN_LIFETIME: Duration = Duration::from_secs(600);
const MAX_TOKEN_LIFETIME: Duration = Duration::from_secs(86400);
const NONCE_BYTES: usize = 32;
const PAGE_SIZE: u32 = 50;
const MAX_PAGES: usize = 1000;
const MAX_RATE_LIMIT_RETRIES: u32 = 3;
const MAX_RATE_LIMIT_WAIT: u64 = 30;
const DEFAULT_RATE_LIMIT_WAIT: u64 = 1;
const PLAYLISTS: &str = "your playlists";
const PLAYLIST: &str = "this playlist";

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SourceError {
    #[error("Reconnect to Spotify")]
    Expired,
    #[error("Spotify refused access to {0}. Choose a playlist you own or collaborate on.")]
    Refused(&'static str),
    #[error("Spotify could not find {0}. Reload your playlists and choose again.")]
    NotFound(&'static str),
    #[error("Spotify is busy. Wait a minute and try again.")]
    RateLimited,
    #[error("Spotify returned an unexpected next page address. Try again later.")]
    UnexpectedPage,
    #[error("Spotify did not give a usable answer. Try again later.")]
    Failed,
}

pub struct Grant {
    pub token: String,
    pub lifetime: Duration,
}

pub struct CallbackParams(Vec<(String, String)>);

impl CallbackParams {
    pub fn parse(query: &str) -> Self {
        Self(
            url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect(),
        )
    }

    pub fn single(&self, name: &str) -> Option<&str> {
        let mut values = self.0.iter().filter(|(key, _)| key == name);
        let (_, value) = values.next()?;
        if values.next().is_some() || value.is_empty() {
            return None;
        }
        Some(value)
    }
}

fn callback_prefix(public_url: &Url) -> String {
    format!(
        "{}{CALLBACK_PATH}",
        public_url.as_str().trim_end_matches('/')
    )
}

pub fn relay_callback(public_url: &Url, nonce: &str) -> String {
    format!("{}/{nonce}{RELAY_FILE}", callback_prefix(public_url))
}

pub fn nonce_of<'a>(public_url: &Url, state_callback: &'a str) -> Option<&'a str> {
    state_callback
        .strip_prefix(&callback_prefix(public_url))?
        .strip_prefix('/')?
        .strip_suffix(RELAY_FILE)
}

pub trait SpotifyLogin: Send + Sync {
    fn authorize_url(&self, state_callback: &str) -> String;

    fn grant<'a>(
        &'a self,
        params: &'a CallbackParams,
    ) -> BoxFuture<'a, Result<Option<Grant>, SourceError>>;
}

fn authorize(accounts: &str, client_id: &str, redirect: &str, state: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect)
        .append_pair("scope", SCOPE)
        .append_pair("state", state)
        .append_pair("show_dialog", "true")
        .finish();
    format!("{}/authorize?{query}", accounts.trim_end_matches('/'))
}

fn grant_of(token: Option<&str>, seconds: Option<u64>) -> Option<Grant> {
    Some(Grant {
        token: token.filter(|token| !token.is_empty())?.to_string(),
        lifetime: Duration::from_secs(seconds.filter(|seconds| *seconds > 0)?),
    })
}

pub struct LidarrRelayLogin;

impl SpotifyLogin for LidarrRelayLogin {
    fn authorize_url(&self, state_callback: &str) -> String {
        authorize(
            ACCOUNTS_URL,
            LIDARR_CLIENT_ID,
            LIDARR_REDIRECT,
            state_callback,
        )
    }

    fn grant<'a>(
        &'a self,
        params: &'a CallbackParams,
    ) -> BoxFuture<'a, Result<Option<Grant>, SourceError>> {
        let grant = grant_of(
            params.single("access_token"),
            params
                .single("expires_in")
                .and_then(|seconds| seconds.parse().ok()),
        );
        Box::pin(async move { Ok(grant) })
    }
}

fn http_client() -> Result<Client, SourceError> {
    Client::builder()
        .timeout(TIMEOUT)
        .redirect(Policy::none())
        .build()
        .map_err(|_| SourceError::Failed)
}

pub struct OwnAppLogin {
    http: Client,
    accounts: String,
    client_id: String,
    client_secret: Secret,
    redirect: String,
}

impl OwnAppLogin {
    pub fn new(
        public_url: &Url,
        client_id: &str,
        client_secret: Secret,
        accounts: &Url,
    ) -> Result<Self, SourceError> {
        Ok(Self {
            http: http_client()?,
            accounts: accounts.as_str().trim_end_matches('/').to_string(),
            client_id: client_id.to_string(),
            client_secret,
            redirect: callback_prefix(public_url),
        })
    }

    async fn exchange(&self, code: &str) -> Result<Option<Grant>, SourceError> {
        let response = self
            .http
            .post(format!("{}/api/token", self.accounts))
            .basic_auth(&self.client_id, Some(self.client_secret.expose()))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.redirect.as_str()),
            ])
            .send()
            .await
            .map_err(|_| SourceError::Failed)?;
        if !response.status().is_success() {
            return Err(SourceError::Failed);
        }
        let data: Value = response.json().await.map_err(|_| SourceError::Failed)?;
        Ok(grant_of(
            data["access_token"].as_str(),
            data["expires_in"].as_u64(),
        ))
    }
}

impl SpotifyLogin for OwnAppLogin {
    fn authorize_url(&self, state_callback: &str) -> String {
        authorize(
            &self.accounts,
            &self.client_id,
            &self.redirect,
            state_callback,
        )
    }

    fn grant<'a>(
        &'a self,
        params: &'a CallbackParams,
    ) -> BoxFuture<'a, Result<Option<Grant>, SourceError>> {
        Box::pin(async move {
            match params.single("code") {
                Some(code) => self.exchange(code).await,
                None => Ok(None),
            }
        })
    }
}

struct Token {
    value: String,
    expires: Instant,
    expires_at: SystemTime,
}

struct Pending {
    uid: String,
    created: Instant,
}

#[derive(Default)]
struct Vault {
    tokens: HashMap<String, Token>,
    pending: HashMap<String, Pending>,
}

#[derive(Default)]
pub struct TokenVault {
    inner: Mutex<Vault>,
}

impl TokenVault {
    pub fn new() -> Self {
        Self::default()
    }

    fn current(&self) -> MutexGuard<'_, Vault> {
        let mut vault = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        vault.tokens.retain(|_, token| now < token.expires);
        vault
            .pending
            .retain(|_, login| now.duration_since(login.created) < LOGIN_LIFETIME);
        vault
    }

    pub fn begin_login(&self, uid: &str) -> String {
        let mut bytes = [0u8; NONCE_BYTES];
        OsRng.fill_bytes(&mut bytes);
        let nonce = hex::encode(bytes);
        let mut vault = self.current();
        vault.pending.retain(|_, login| login.uid != uid);
        vault.pending.insert(
            nonce.clone(),
            Pending {
                uid: uid.to_string(),
                created: Instant::now(),
            },
        );
        nonce
    }

    pub fn take_login(&self, nonce: &str, uid: &str) -> bool {
        let mut vault = self.current();
        let owned = vault
            .pending
            .get(nonce)
            .is_some_and(|login| login.uid == uid);
        if owned {
            vault.pending.remove(nonce);
        }
        owned
    }

    pub fn store(&self, uid: &str, token: String, lifetime: Duration) {
        let lifetime = lifetime.min(MAX_TOKEN_LIFETIME);
        self.current().tokens.insert(
            uid.to_string(),
            Token {
                value: token,
                expires: Instant::now() + lifetime,
                expires_at: SystemTime::now() + lifetime,
            },
        );
    }

    pub fn token(&self, uid: &str) -> Option<String> {
        self.current()
            .tokens
            .get(uid)
            .map(|token| token.value.clone())
    }

    pub fn expires_at(&self, uid: &str) -> Option<SystemTime> {
        self.current().tokens.get(uid).map(|token| token.expires_at)
    }

    pub fn forget(&self, uid: &str, value: &str) {
        let mut vault = self.current();
        if vault.tokens.get(uid).is_some_and(|t| t.value == value) {
            vault.tokens.remove(uid);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistTracks {
    pub tracks: Vec<SourceTrack>,
    pub skipped_count: u32,
}

pub trait PlaylistSource: Send + Sync {
    fn playlists<'a>(
        &'a self,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SourcePlaylist>, SourceError>>;

    fn tracks<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<PlaylistTracks, SourceError>>;
}

pub struct SpotifyReader {
    http: Client,
    api: Url,
    clock: Arc<dyn Clock>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn count(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|number| u32::try_from(number).ok())
}

fn parse_playlist(value: &Value) -> Option<SourcePlaylist> {
    Some(SourcePlaylist {
        id: value["id"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .to_string(),
        name: text(&value["name"]),
        track_count: count(&value["items"]["total"])
            .or_else(|| count(&value["tracks"]["total"]))
            .unwrap_or_default(),
        image_url: value["images"][0]["url"].as_str().map(String::from),
    })
}

fn parse_track(entry: &Value) -> Option<SourceTrack> {
    let track = match &entry["item"] {
        Value::Null => &entry["track"],
        item => item,
    };
    let local = [entry, track]
        .iter()
        .any(|value| value["is_local"].as_bool() == Some(true));
    if local || track["type"].as_str().is_some_and(|kind| kind != "track") {
        return None;
    }
    let artists = track["artists"]
        .as_array()
        .map(|artists| {
            artists
                .iter()
                .filter_map(|artist| artist["name"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some(SourceTrack {
        id: track["id"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .to_string(),
        name: track["name"].as_str()?.to_string(),
        artists,
        album: text(&track["album"]["name"]),
        album_id: text(&track["album"]["id"]),
        duration_ms: count(&track["duration_ms"]).unwrap_or_default(),
        isrc: track["external_ids"]["isrc"]
            .as_str()
            .filter(|isrc| !isrc.is_empty())
            .map(String::from),
    })
}

fn rate_limit_wait(response: &Response) -> Duration {
    let seconds = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_RATE_LIMIT_WAIT);
    Duration::from_secs(seconds.min(MAX_RATE_LIMIT_WAIT))
}

fn failure(status: StatusCode, subject: &'static str) -> SourceError {
    match status {
        StatusCode::UNAUTHORIZED => SourceError::Expired,
        StatusCode::FORBIDDEN => SourceError::Refused(subject),
        StatusCode::NOT_FOUND => SourceError::NotFound(subject),
        StatusCode::TOO_MANY_REQUESTS => SourceError::RateLimited,
        _ => SourceError::Failed,
    }
}

impl SpotifyReader {
    pub fn new(api: &Url, clock: Arc<dyn Clock>) -> Result<Self, SourceError> {
        Ok(Self {
            http: http_client()?,
            api: api.clone(),
            clock,
        })
    }

    fn address(&self, segments: &[&str], query: &str) -> Result<Url, SourceError> {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|()| SourceError::Failed)?
            .pop_if_empty()
            .extend(segments);
        url.set_query(Some(query));
        Ok(url)
    }

    async fn read(
        &self,
        token: &str,
        url: Url,
        subject: &'static str,
    ) -> Result<Value, SourceError> {
        let mut retries = 0;
        loop {
            let response = self
                .http
                .get(url.clone())
                .bearer_auth(token)
                .send()
                .await
                .map_err(|_| SourceError::Failed)?;
            let status = response.status();
            if status.is_success() {
                return response.json().await.map_err(|_| SourceError::Failed);
            }
            if status != StatusCode::TOO_MANY_REQUESTS || retries >= MAX_RATE_LIMIT_RETRIES {
                return Err(failure(status, subject));
            }
            retries += 1;
            self.clock.sleep(rate_limit_wait(&response)).await;
        }
    }

    fn next_page(&self, page: &Value) -> Result<Option<Url>, SourceError> {
        match &page["next"] {
            Value::Null => Ok(None),
            Value::String(next) if next.is_empty() => Ok(None),
            next => next
                .as_str()
                .and_then(|next| Url::parse(next).ok())
                .filter(|next| next.origin() == self.api.origin())
                .map(Some)
                .ok_or(SourceError::UnexpectedPage),
        }
    }

    async fn all_items(
        &self,
        token: &str,
        first: Value,
        subject: &'static str,
    ) -> Result<Vec<Value>, SourceError> {
        let mut items = Vec::new();
        let mut page = first;
        for _ in 0..MAX_PAGES {
            let next = self.next_page(&page)?;
            match page["items"].take() {
                Value::Array(found) => items.extend(found),
                _ => return Err(SourceError::Failed),
            }
            let Some(next) = next else {
                return Ok(items);
            };
            page = self.read(token, next, subject).await?;
        }
        Err(SourceError::Failed)
    }

    async fn read_playlists(&self, token: &str) -> Result<Vec<SourcePlaylist>, SourceError> {
        let url = self.address(&["v1", "me", "playlists"], &format!("limit={PAGE_SIZE}"))?;
        let first = self.read(token, url, PLAYLISTS).await?;
        let items = self.all_items(token, first, PLAYLISTS).await?;
        Ok(items.iter().filter_map(parse_playlist).collect())
    }

    async fn read_tracks(&self, token: &str, id: &str) -> Result<PlaylistTracks, SourceError> {
        if matches!(id, "" | "." | "..") {
            return Err(SourceError::NotFound(PLAYLIST));
        }
        let query = format!("limit={PAGE_SIZE}&additional_types=track");
        let items = self.address(&["v1", "playlists", id, "items"], &query)?;
        let first = match self.read(token, items, PLAYLIST).await {
            Err(SourceError::NotFound(_)) => {
                let tracks = self.address(&["v1", "playlists", id, "tracks"], &query)?;
                self.read(token, tracks, PLAYLIST).await?
            }
            answer => answer?,
        };
        let entries = self.all_items(token, first, PLAYLIST).await?;
        let tracks: Vec<SourceTrack> = entries.iter().filter_map(parse_track).collect();
        let skipped_count = u32::try_from(entries.len() - tracks.len()).unwrap_or(u32::MAX);
        Ok(PlaylistTracks {
            tracks,
            skipped_count,
        })
    }
}

impl PlaylistSource for SpotifyReader {
    fn playlists<'a>(
        &'a self,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SourcePlaylist>, SourceError>> {
        Box::pin(self.read_playlists(token))
    }

    fn tracks<'a>(
        &'a self,
        token: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<PlaylistTracks, SourceError>> {
        Box::pin(self.read_tracks(token, id))
    }
}
