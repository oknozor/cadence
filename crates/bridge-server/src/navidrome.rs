use std::time::Duration;

use axum::http::{HeaderName, HeaderValue};
use bridge_core::model::{LibraryQuery, LibrarySong};
use bridge_core::sync_rules::CurrentPlaylist;
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use url::Url;

use crate::BoxFuture;
use crate::error::ClientError;

pub const TIMEOUT: Duration = Duration::from_secs(30);

const CLIENT_NAME: &str = "cadence-bridge";
const API_VERSION: &str = "1.16.1";
const WRONG_LOGIN_CODE: i64 = 40;
const NOT_ALLOWED_CODE: i64 = 50;
const NOT_FOUND_CODE: i64 = 70;

pub type PlaylistEntry = (String, String, String, bool);

pub trait Library: Send + Sync {
    fn search<'a>(
        &'a self,
        user: &'a str,
        q: &'a LibraryQuery,
    ) -> BoxFuture<'a, Result<Vec<LibrarySong>, ClientError>>;

    fn get_playlist<'a>(
        &'a self,
        user: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<CurrentPlaylist>, ClientError>>;

    fn list_playlists<'a>(
        &'a self,
        user: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PlaylistEntry>, ClientError>>;

    fn create_playlist<'a>(
        &'a self,
        user: &'a str,
        name: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<CurrentPlaylist, ClientError>>;

    fn replace_songs<'a>(
        &'a self,
        user: &'a str,
        id: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<(), ClientError>>;
}

pub struct NavidromeClient {
    http: Client,
    base: String,
    user_header: HeaderName,
}

fn no_answer(method: &str) -> ClientError {
    ClientError::Unknown(format!(
        "Navidrome {method} got no answer. Try again later."
    ))
}

fn unreadable(method: &str) -> ClientError {
    ClientError::Unknown(format!(
        "Navidrome {method} gave an unreadable answer. Try again later."
    ))
}

fn refused(message: &str) -> ClientError {
    ClientError::NotApplied(message.to_string())
}

fn check_status(method: &str, status: StatusCode) -> Result<(), ClientError> {
    if status.is_success() {
        return Ok(());
    }
    if status.is_redirection() {
        return Err(ClientError::Unknown(format!(
            "Navidrome {method} answered with a redirect, which is refused. Ask the administrator to check its address."
        )));
    }
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(ClientError::Unauthorized);
    }
    let message = format!(
        "Navidrome {method} answered {}. Try again later.",
        status.as_u16()
    );
    Err(if status.is_client_error() {
        ClientError::NotApplied(message)
    } else {
        ClientError::Unknown(message)
    })
}

fn failure(method: &str, code: i64) -> ClientError {
    match code {
        WRONG_LOGIN_CODE | NOT_ALLOWED_CODE => ClientError::Unauthorized,
        NOT_FOUND_CODE => ClientError::NotFound,
        _ => ClientError::NotApplied(format!(
            "Navidrome {method} failed (error {code}). Try again later."
        )),
    }
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

fn number(value: &Value, name: &str) -> Option<u32> {
    value[name]
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
}

fn isrcs(value: &Value) -> Vec<String> {
    let values = match value {
        Value::Array(values) => values.as_slice(),
        single => std::slice::from_ref(single),
    };
    values
        .iter()
        .filter_map(Value::as_str)
        .filter(|isrc| !isrc.is_empty())
        .map(String::from)
        .collect()
}

fn parse_song(value: &Value) -> Option<LibrarySong> {
    Some(LibrarySong {
        id: value["id"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .to_string(),
        title: value["title"].as_str()?.to_string(),
        artist: text(value, "artist"),
        album: text(value, "album"),
        album_id: text(value, "albumId"),
        duration_s: number(value, "duration").unwrap_or_default(),
        isrcs: isrcs(&value["isrc"]),
        musicbrainz_id: Some(text(value, "musicBrainzId")).filter(|id| !id.is_empty()),
        track: number(value, "track").filter(|track| *track > 0),
        disc: number(value, "discNumber").filter(|disc| *disc > 0),
    })
}

fn parse_entry(value: &Value) -> Option<PlaylistEntry> {
    Some((
        value["id"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .to_string(),
        value["name"].as_str()?.to_string(),
        text(value, "owner"),
        value["readonly"].as_bool() == Some(true),
    ))
}

fn parse_playlist(value: &Value) -> Option<CurrentPlaylist> {
    let (id, name, owner, readonly) = parse_entry(value)?;
    let song_ids = match &value["entry"] {
        Value::Null => Vec::new(),
        entries => entries
            .as_array()?
            .iter()
            .map(|entry| entry["id"].as_str().map(String::from))
            .collect::<Option<Vec<_>>>()?,
    };
    Some(CurrentPlaylist {
        id,
        name,
        owner,
        readonly,
        song_ids,
    })
}

fn require_songs(song_ids: &[String]) -> Result<(), ClientError> {
    if song_ids.is_empty() {
        return Err(refused(
            "A playlist without songs is not written. Add or accept songs first.",
        ));
    }
    Ok(())
}

impl NavidromeClient {
    pub fn new(url: &Url, user_header: &str) -> Result<Self, ClientError> {
        Self::with_timeout(url, user_header, TIMEOUT)
    }

    pub fn with_timeout(
        url: &Url,
        user_header: &str,
        timeout: Duration,
    ) -> Result<Self, ClientError> {
        let user_header = HeaderName::from_bytes(user_header.as_bytes()).map_err(|_| {
            refused("The Navidrome user header is not valid. Ask the administrator to fix it.")
        })?;
        let http = Client::builder()
            .timeout(timeout)
            .redirect(Policy::none())
            .build()
            .map_err(|_| refused("The Navidrome client could not start. Try again later."))?;
        Ok(Self {
            http,
            base: url.as_str().trim_end_matches('/').to_string(),
            user_header,
        })
    }

    async fn request(
        &self,
        method: &str,
        user: &str,
        extra: &[(&str, &str)],
    ) -> Result<Value, ClientError> {
        let header = HeaderValue::from_bytes(user.as_bytes())
            .map_err(|_| refused("Your user name cannot be sent to Navidrome. Sign in again."))?;
        let mut form = vec![
            ("u", user),
            ("c", CLIENT_NAME),
            ("v", API_VERSION),
            ("f", "json"),
        ];
        form.extend_from_slice(extra);
        let response = self
            .http
            .post(format!("{}/rest/{method}", self.base))
            .header(self.user_header.clone(), header)
            .form(&form)
            .send()
            .await
            .map_err(|_| no_answer(method))?;
        check_status(method, response.status())?;
        let mut data: Value = response.json().await.map_err(|_| unreadable(method))?;
        let root = data
            .get_mut("subsonic-response")
            .map(Value::take)
            .ok_or_else(|| unreadable(method))?;
        match root["status"].as_str() {
            Some("ok") => Ok(root),
            Some("failed") => Err(failure(
                method,
                root["error"]["code"].as_i64().unwrap_or_default(),
            )),
            _ => Err(unreadable(method)),
        }
    }

    async fn write_playlist(
        &self,
        user: &str,
        target: (&str, &str),
        song_ids: &[String],
    ) -> Result<CurrentPlaylist, ClientError> {
        require_songs(song_ids)?;
        let mut form = vec![target];
        form.extend(song_ids.iter().map(|id| ("songId", id.as_str())));
        let root = self.request("createPlaylist", user, &form).await?;
        parse_playlist(&root["playlist"]).ok_or_else(|| unreadable("createPlaylist"))
    }

    async fn find_songs(
        &self,
        user: &str,
        q: &LibraryQuery,
    ) -> Result<Vec<LibrarySong>, ClientError> {
        let limit = q.limit.to_string();
        let form = [("query", q.text.as_str()), ("songCount", limit.as_str())];
        let root = self.request("search3", user, &form).await?;
        match &root["searchResult3"]["song"] {
            Value::Null => Ok(Vec::new()),
            songs => songs
                .as_array()
                .and_then(|songs| songs.iter().map(parse_song).collect())
                .ok_or_else(|| unreadable("search3")),
        }
    }

    async fn read_playlist(
        &self,
        user: &str,
        id: &str,
    ) -> Result<Option<CurrentPlaylist>, ClientError> {
        let root = match self.request("getPlaylist", user, &[("id", id)]).await {
            Err(ClientError::NotFound) => return Ok(None),
            answer => answer?,
        };
        parse_playlist(&root["playlist"])
            .map(Some)
            .ok_or_else(|| unreadable("getPlaylist"))
    }

    async fn read_playlists(&self, user: &str) -> Result<Vec<PlaylistEntry>, ClientError> {
        let root = self.request("getPlaylists", user, &[]).await?;
        let list = root["playlists"]
            .as_object()
            .ok_or_else(|| unreadable("getPlaylists"))?;
        match list.get("playlist") {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(entries) => entries
                .as_array()
                .and_then(|entries| entries.iter().map(parse_entry).collect())
                .ok_or_else(|| unreadable("getPlaylists")),
        }
    }
}

impl Library for NavidromeClient {
    fn search<'a>(
        &'a self,
        user: &'a str,
        q: &'a LibraryQuery,
    ) -> BoxFuture<'a, Result<Vec<LibrarySong>, ClientError>> {
        Box::pin(self.find_songs(user, q))
    }

    fn get_playlist<'a>(
        &'a self,
        user: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<CurrentPlaylist>, ClientError>> {
        Box::pin(self.read_playlist(user, id))
    }

    fn list_playlists<'a>(
        &'a self,
        user: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PlaylistEntry>, ClientError>> {
        Box::pin(self.read_playlists(user))
    }

    fn create_playlist<'a>(
        &'a self,
        user: &'a str,
        name: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<CurrentPlaylist, ClientError>> {
        Box::pin(self.write_playlist(user, ("name", name), song_ids))
    }

    fn replace_songs<'a>(
        &'a self,
        user: &'a str,
        id: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<(), ClientError>> {
        Box::pin(async move {
            if id.is_empty() {
                return Err(refused("A playlist ID is needed. Preview the sync again."));
            }
            self.write_playlist(user, ("playlistId", id), song_ids)
                .await
                .map(drop)
        })
    }
}
