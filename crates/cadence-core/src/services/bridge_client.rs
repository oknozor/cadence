use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    model::bridge::{
        AlbumGroup, AlbumRequest, AppStatus, Approvals, BridgeOverview, ConfirmSummary,
        ImportResult, LidarrCheck, LidarrOptionSelection, LidarrOptions, LidarrPage, MatchDecision,
        SearchRequest, SessionView, SpotifyAuthUrl, SpotifyPlaylist, SyncApprovals, SyncPreview,
        SyncResult, TrackList,
    },
    state::BridgeSettings,
};

const PLAYLIST_HEADER: &str = "X-Playlist-Id";
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);

const NOT_CONFIGURED: &str = "Playlist Bridge is not set up. Add the URL and token in Settings.";
const INVALID_URL: &str = "The Playlist Bridge URL is not valid. It must start with http:// or https://. Check it in Settings.";
const INVALID_REQUEST: &str =
    "The request could not be prepared. Check the Playlist Bridge token in Settings.";
const UNREACHABLE: &str =
    "Playlist Bridge could not be reached. Check the URL in Settings and your connection.";
const REFUSED_TOKEN: &str =
    "Playlist Bridge refused the token. Create a new one in the web app and paste it in Settings.";
const REFUSED_ADDRESS: &str = "Playlist Bridge refused this address. Check the URL in Settings.";
const NOT_UNDERSTOOD: &str =
    "The Playlist Bridge answer was not understood. Check the URL in Settings.";

#[derive(Clone, Debug, PartialEq)]
pub struct BridgeError {
    pub status: Option<u16>,
    pub message: String,
    pub body: Option<Value>,
}

impl BridgeError {
    pub fn conflict<T: DeserializeOwned>(&self, field: &str) -> Option<T> {
        if self.status != Some(409) {
            return None;
        }
        T::deserialize(self.body.as_ref()?.get(field)?).ok()
    }

    fn local(message: &str) -> Self {
        Self {
            status: None,
            message: message.to_string(),
            body: None,
        }
    }

    fn answered(status: u16, text: &str) -> Self {
        let body: Option<Value> = serde_json::from_str(text).ok();
        let given = body
            .as_ref()
            .and_then(|body| body.get("error"))
            .and_then(Value::as_str)
            .filter(|message| !message.is_empty());
        let message = match (status, given) {
            (401, _) => REFUSED_TOKEN.to_string(),
            (403, Some("Forbidden") | None) => REFUSED_ADDRESS.to_string(),
            (_, Some(message)) => message.to_string(),
            (_, None) => format!("Request failed: {status}. Check the URL in Settings."),
        };
        Self {
            status: Some(status),
            message,
            body,
        }
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BridgeError {}

#[derive(Deserialize)]
struct Accepted {
    requests: Vec<AlbumRequest>,
}

#[derive(Deserialize)]
struct Rematched {
    added: u32,
}

#[derive(Deserialize)]
struct Done {}

fn decode<T: DeserializeOwned>(status: u16, text: &str) -> Result<T, BridgeError> {
    if !(200..300).contains(&status) {
        return Err(BridgeError::answered(status, text));
    }
    serde_json::from_str(text).map_err(|_| BridgeError {
        status: Some(status),
        message: NOT_UNDERSTOOD.to_string(),
        body: None,
    })
}

fn base_url(address: &str) -> Result<Url, BridgeError> {
    let url = Url::parse(address.trim().trim_end_matches('/'))
        .map_err(|_| BridgeError::local(INVALID_URL))?;
    let web = matches!(url.scheme(), "http" | "https") && url.has_host();
    if !web || url.query().is_some() || url.fragment().is_some() {
        return Err(BridgeError::local(INVALID_URL));
    }
    Ok(url)
}

#[derive(Clone)]
pub struct BridgeClient {
    client: Client,
    base: Url,
    token: String,
}

impl BridgeClient {
    pub fn new(settings: &BridgeSettings) -> Result<Self, BridgeError> {
        if !settings.is_configured() {
            return Err(BridgeError::local(NOT_CONFIGURED));
        }
        Ok(Self {
            client: Client::new(),
            base: base_url(&settings.url)?,
            token: settings.token.trim().to_string(),
        })
    }

    fn url(&self, segments: &[&str]) -> Result<Url, BridgeError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| BridgeError::local(INVALID_URL))?
            .pop_if_empty()
            .push("api")
            .extend(segments);
        Ok(url)
    }

    fn request(
        &self,
        method: Method,
        segments: &[&str],
        playlist: Option<&str>,
    ) -> Result<RequestBuilder, BridgeError> {
        let request = self
            .client
            .request(method, self.url(segments)?)
            .bearer_auth(&self.token);
        Ok(match playlist {
            Some(id) => request.header(PLAYLIST_HEADER, id),
            None => request,
        })
    }

    async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T, BridgeError> {
        let response = request.send().await.map_err(|error| {
            BridgeError::local(if error.is_builder() {
                INVALID_REQUEST
            } else {
                UNREACHABLE
            })
        })?;
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|_| BridgeError::local(UNREACHABLE))?;
        decode(status, &text)
    }

    async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        playlist: Option<&str>,
    ) -> Result<T, BridgeError> {
        self.send(self.request(Method::GET, segments, playlist)?)
            .await
    }

    async fn post<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        playlist: Option<&str>,
    ) -> Result<T, BridgeError> {
        self.send(self.request(Method::POST, segments, playlist)?)
            .await
    }

    async fn post_json<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        playlist: Option<&str>,
        body: &impl Serialize,
    ) -> Result<T, BridgeError> {
        self.send(self.request(Method::POST, segments, playlist)?.json(body))
            .await
    }

    pub async fn status(&self) -> Result<AppStatus, BridgeError> {
        self.send(
            self.request(Method::GET, &["status"], None)?
                .timeout(STATUS_TIMEOUT),
        )
        .await
    }

    pub async fn spotify_auth_url(&self) -> Result<SpotifyAuthUrl, BridgeError> {
        self.get(&["spotify", "auth-url"], None).await
    }

    pub async fn playlists(&self) -> Result<Vec<SpotifyPlaylist>, BridgeError> {
        self.get(&["playlists"], None).await
    }

    pub async fn import_playlist(
        &self,
        playlist_id: &str,
        playlist_name: &str,
    ) -> Result<ImportResult, BridgeError> {
        let body = json!({"playlistId": playlist_id, "playlistName": playlist_name});
        self.post_json(&["import"], None, &body).await
    }

    pub async fn session(&self, playlist_id: &str) -> Result<Option<SessionView>, BridgeError> {
        self.get(&["session"], Some(playlist_id)).await
    }

    pub async fn bridges(&self) -> Result<Vec<BridgeOverview>, BridgeError> {
        self.get(&["bridges"], None).await
    }

    pub async fn refresh_bridges(&self) -> Result<Vec<BridgeOverview>, BridgeError> {
        self.post(&["bridges", "refresh"], None).await
    }

    pub async fn remove_bridge(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<BridgeOverview>, BridgeError> {
        let body = json!({"playlistId": playlist_id});
        self.post_json(&["bridges", "remove"], None, &body).await
    }

    pub async fn search_albums(
        &self,
        playlist_id: &str,
        group_id: &str,
        search: &SearchRequest,
    ) -> Result<AlbumGroup, BridgeError> {
        let mut body = json!(search);
        body["groupId"] = json!(group_id);
        self.post_json(&["search-albums"], Some(playlist_id), &body)
            .await
    }

    pub async fn lidarr_page(
        &self,
        playlist_id: &str,
        group_id: &str,
    ) -> Result<LidarrPage, BridgeError> {
        let body = json!({"groupId": group_id});
        self.post_json(&["lidarr-page"], Some(playlist_id), &body)
            .await
    }

    pub async fn track_list(
        &self,
        playlist_id: &str,
        group_id: &str,
        musicbrainz_id: &str,
        edition_id: Option<&str>,
    ) -> Result<TrackList, BridgeError> {
        let mut body = json!({"groupId": group_id, "musicbrainzId": musicbrainz_id});
        if let Some(edition) = edition_id {
            body["editionId"] = json!(edition);
        }
        self.post_json(&["track-list"], Some(playlist_id), &body)
            .await
    }

    pub async fn select_album(
        &self,
        playlist_id: &str,
        group_id: &str,
        musicbrainz_id: Option<&str>,
    ) -> Result<AlbumGroup, BridgeError> {
        let body = json!({"groupId": group_id, "musicbrainzId": musicbrainz_id});
        self.post_json(&["select-album"], Some(playlist_id), &body)
            .await
    }

    pub async fn skip_album(
        &self,
        playlist_id: &str,
        group_id: &str,
        skipped: bool,
    ) -> Result<AlbumGroup, BridgeError> {
        let body = json!({"groupId": group_id, "skipped": skipped});
        self.post_json(&["skip-album"], Some(playlist_id), &body)
            .await
    }

    pub async fn decide_match(
        &self,
        playlist_id: &str,
        position: u32,
        accepted: bool,
    ) -> Result<MatchDecision, BridgeError> {
        let body = json!({"position": position, "accepted": accepted});
        self.post_json(&["match-decision"], Some(playlist_id), &body)
            .await
    }

    pub async fn lidarr_options(&self) -> Result<LidarrOptions, BridgeError> {
        self.get(&["lidarr", "options"], None).await
    }

    pub async fn save_lidarr_options(
        &self,
        playlist_id: &str,
        options: &LidarrOptionSelection,
    ) -> Result<(), BridgeError> {
        self.post_json::<Done>(&["lidarr", "options"], Some(playlist_id), options)
            .await?;
        Ok(())
    }

    pub async fn confirm_summary(&self, playlist_id: &str) -> Result<ConfirmSummary, BridgeError> {
        self.get(&["confirm-summary"], Some(playlist_id)).await
    }

    pub async fn confirm(
        &self,
        playlist_id: &str,
        plan_id: &str,
        approvals: &Approvals,
    ) -> Result<Vec<AlbumRequest>, BridgeError> {
        let body = json!({"planId": plan_id, "approvals": approvals});
        let accepted: Accepted = self
            .post_json(&["confirm"], Some(playlist_id), &body)
            .await?;
        Ok(accepted.requests)
    }

    pub async fn resume(&self, playlist_id: &str) -> Result<Vec<AlbumRequest>, BridgeError> {
        let accepted: Accepted = self.post(&["resume"], Some(playlist_id)).await?;
        Ok(accepted.requests)
    }

    pub async fn retry_search(
        &self,
        playlist_id: &str,
        musicbrainz_id: &str,
    ) -> Result<Vec<AlbumRequest>, BridgeError> {
        let body = json!({"musicbrainzId": musicbrainz_id});
        let accepted: Accepted = self
            .post_json(&["retry-search"], Some(playlist_id), &body)
            .await?;
        Ok(accepted.requests)
    }

    pub async fn request_status(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<AlbumRequest>, BridgeError> {
        self.get(&["request-status"], Some(playlist_id)).await
    }

    pub async fn check_lidarr(&self, playlist_id: &str) -> Result<Vec<LidarrCheck>, BridgeError> {
        self.post(&["check-lidarr"], Some(playlist_id)).await
    }

    pub async fn rematch(&self, playlist_id: &str) -> Result<u32, BridgeError> {
        let rematched: Rematched = self.post(&["rematch"], Some(playlist_id)).await?;
        Ok(rematched.added)
    }

    pub async fn sync_preview(&self, playlist_id: &str) -> Result<SyncPreview, BridgeError> {
        self.post(&["sync-preview"], Some(playlist_id)).await
    }

    pub async fn sync(
        &self,
        playlist_id: &str,
        preview_id: &str,
        approvals: &SyncApprovals,
    ) -> Result<SyncResult, BridgeError> {
        let body = json!({"previewId": preview_id, "approvals": approvals});
        self.post_json(&["sync"], Some(playlist_id), &body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(url: &str, token: &str) -> BridgeSettings {
        BridgeSettings {
            url: url.to_string(),
            token: token.to_string(),
        }
    }

    fn client(url: &str) -> BridgeClient {
        BridgeClient::new(&settings(url, " pb_secret\n")).unwrap()
    }

    fn refusal(url: &str, token: &str) -> String {
        BridgeClient::new(&settings(url, token))
            .err()
            .unwrap()
            .message
    }

    #[test]
    fn joins_the_address_and_the_path() {
        for (address, expected) in [
            (
                "https://bridge.example",
                "https://bridge.example/api/status",
            ),
            (
                " https://bridge.example// ",
                "https://bridge.example/api/status",
            ),
            ("http://localhost:8080/", "http://localhost:8080/api/status"),
            (
                "https://host.example/bridge/",
                "https://host.example/bridge/api/status",
            ),
        ] {
            assert_eq!(client(address).url(&["status"]).unwrap().as_str(), expected);
        }
    }

    #[test]
    fn refuses_unusable_settings() {
        assert_eq!(refusal("", "pb_secret"), NOT_CONFIGURED);
        assert_eq!(refusal("https://bridge.example", ""), NOT_CONFIGURED);
        for address in [
            "bridge.example",
            "localhost:8080",
            "ftp://bridge.example",
            "https://",
            "https://bridge.example?a=1",
        ] {
            assert_eq!(refusal(address, "pb_secret"), INVALID_URL, "{address}");
        }
    }

    #[test]
    fn sends_the_token_and_the_playlist() {
        let request = client("https://bridge.example")
            .request(Method::GET, &["session"], Some("p1"))
            .unwrap()
            .build()
            .unwrap();
        let authorization = &request.headers()["authorization"];
        assert_eq!(authorization, "Bearer pb_secret");
        assert!(authorization.is_sensitive());
        assert_eq!(request.headers()[PLAYLIST_HEADER], "p1");
        assert_eq!(request.url().as_str(), "https://bridge.example/api/session");
    }

    #[test]
    fn sends_no_playlist_outside_playlist_calls() {
        let request = client("https://bridge.example")
            .request(Method::GET, &["status"], None)
            .unwrap()
            .build()
            .unwrap();
        assert!(request.headers().contains_key("authorization"));
        assert!(!request.headers().contains_key(PLAYLIST_HEADER));
    }

    #[test]
    fn points_to_settings_when_the_token_is_refused() {
        let error = decode::<Value>(401, r#"{"error":"Not signed in"}"#).unwrap_err();
        assert_eq!(error.status, Some(401));
        assert_eq!(error.message, REFUSED_TOKEN);
    }

    #[test]
    fn keeps_the_server_message_and_body() {
        let error =
            decode::<Value>(409, r#"{"error":"Reload the page","summary":{}}"#).unwrap_err();
        assert_eq!(error.status, Some(409));
        assert_eq!(error.to_string(), "Reload the page");
        assert!(error.body.unwrap().get("summary").is_some());
        let spotify = decode::<Value>(403, r#"{"error":"Spotify refused"}"#).unwrap_err();
        assert_eq!(spotify.message, "Spotify refused");
    }

    #[test]
    fn reads_what_a_conflict_brings_back() {
        let body = r#"{"error":"Changed","summary":{"added":2}}"#;
        let conflict = decode::<Value>(409, body).unwrap_err();
        assert_eq!(conflict.conflict::<Rematched>("summary").unwrap().added, 2);
        assert!(conflict.conflict::<Rematched>("preview").is_none());
        let other = decode::<Value>(500, body).unwrap_err();
        assert!(other.conflict::<Rematched>("summary").is_none());
    }

    #[test]
    fn explains_answers_from_a_wrong_address() {
        let forbidden = decode::<Value>(403, r#"{"error":"Forbidden"}"#).unwrap_err();
        assert_eq!(forbidden.message, REFUSED_ADDRESS);
        let missing = decode::<Value>(404, "<html></html>").unwrap_err();
        assert_eq!(
            missing.message,
            "Request failed: 404. Check the URL in Settings."
        );
        let page = decode::<AppStatus>(200, "<html></html>").unwrap_err();
        assert_eq!(page.message, NOT_UNDERSTOOD);
    }

    #[test]
    fn decodes_acknowledgements_and_accepted_requests() {
        assert!(decode::<Done>(200, r#"{"ok":true}"#).is_ok());
        let accepted: Accepted = decode(202, r#"{"requests":[]}"#).unwrap();
        assert!(accepted.requests.is_empty());
        let rematched: Rematched = decode(200, r#"{"added":2}"#).unwrap();
        assert_eq!(rematched.added, 2);
    }
}
