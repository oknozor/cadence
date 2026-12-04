mod support;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bridge_core::candidates::AlbumCandidate;
use bridge_core::links::new_link;
use bridge_core::model::{
    AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Confidence, Decision, Import,
    SourcePlaylist,
};
use bridge_server::BoxFuture;
use bridge_server::app::AppState;
use bridge_server::imports::Run;
use bridge_server::rate_limit::Clock;
use bridge_server::settings::SpotifyMode;
use bridge_server::spotify::{OwnAppLogin, PlaylistSource, SourceError, SpotifyReader, TokenVault};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};
use support::fake_lidarr::FakeLidarr;
use support::fake_navidrome::{FakeNavidrome, Scripted};
use support::fake_spotify::{FakeSpotify, Reply, track};
use support::{TestServer, start_app, start_with};
use url::Url;

const TOKEN: &str = "spotify-access-token-1";
const REFRESH: &str = "spotify-refresh-token-1";

#[derive(Default)]
struct Waits(Mutex<Vec<Duration>>);

impl Clock for Waits {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
        self.0.lock().unwrap().push(duration);
        Box::pin(async {})
    }
}

fn reader(url: &Url) -> (SpotifyReader, Arc<Waits>) {
    let waits = Arc::new(Waits::default());
    (SpotifyReader::new(url, waits.clone()).unwrap(), waits)
}

struct Setup {
    server: TestServer,
    state: AppState,
    spotify: FakeSpotify,
    navidrome: FakeNavidrome,
    client: Client,
}

fn client() -> Client {
    Client::builder().redirect(Policy::none()).build().unwrap()
}

async fn setup_with(change: impl FnOnce(&mut HashMap<String, String>)) -> Setup {
    let (spotify, spotify_url) = FakeSpotify::start().await;
    let (navidrome, navidrome_url) = FakeNavidrome::start().await;
    let source = reader(&spotify_url).0;
    let (server, state) = start_app(
        |vars| {
            vars.insert("SPOTIFY_LOGIN".into(), "lidarr".into());
            vars.insert("NAVIDROME_URL".into(), navidrome_url.to_string());
            change(vars);
        },
        |state| state.source = Arc::new(source),
    )
    .await;
    Setup {
        server,
        state,
        spotify,
        navidrome,
        client: client(),
    }
}

async fn setup() -> Setup {
    setup_with(|_| {}).await
}

fn signed(client: &Client, method: Method, url: String, user: &str) -> RequestBuilder {
    client
        .request(method, url)
        .header("x-authentik-uid", format!("uid-{user}"))
        .header("x-authentik-username", user)
}

impl Setup {
    fn call(&self, method: Method, path: &str, user: &str) -> RequestBuilder {
        signed(
            &self.client,
            method,
            format!("{}{path}", self.server.url),
            user,
        )
    }

    async fn get(&self, path: &str, user: &str) -> Response {
        self.call(Method::GET, path, user).send().await.unwrap()
    }

    async fn json(&self, path: &str, user: &str) -> Value {
        let response = self.get(path, user).await;
        assert_eq!(response.status(), 200, "{path}");
        response.json().await.unwrap()
    }

    async fn delete(&self, id: &str, user: &str) -> Response {
        self.call(Method::DELETE, &format!("/api/bridge/imports/{id}"), user)
            .send()
            .await
            .unwrap()
    }

    async fn import(&self, playlist: &str, user: &str) -> Response {
        self.call(Method::POST, "/api/bridge/imports", user)
            .json(&json!({ "source": "spotify", "playlistId": playlist }))
            .send()
            .await
            .unwrap()
    }

    async fn imported(&self, playlist: &str, user: &str) -> Import {
        let response = self.import(playlist, user).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn nonce(&self, user: &str) -> String {
        let body = self.json("/api/bridge/spotify/login", user).await;
        let url = Url::parse(body["url"].as_str().unwrap()).unwrap();
        let state = url
            .query_pairs()
            .find(|(name, _)| name == "state")
            .unwrap()
            .1
            .into_owned();
        state
            .strip_prefix("https://cadence.test/api/bridge/spotify/callback/")
            .unwrap()
            .strip_suffix("/oauth.html")
            .unwrap()
            .to_string()
    }

    async fn callback(&self, nonce: &str, query: &str, user: &str) -> Response {
        self.get(
            &format!("/api/bridge/spotify/callback/{nonce}/oauth.html?{query}"),
            user,
        )
        .await
    }

    async fn connect(&self, user: &str) {
        let nonce = self.nonce(user).await;
        let query = format!("access_token={TOKEN}&expires_in=3600&refresh_token={REFRESH}");
        assert_eq!(self.callback(&nonce, &query, user).await.status(), 303);
    }

    fn road_trip(&self) {
        self.spotify.playlist(
            "pl1",
            "Road Trip",
            vec![vec![
                track(
                    "t1",
                    "Bohemian Rhapsody",
                    "Queen",
                    "A Night at the Opera",
                    354000,
                ),
                track("t2", "Imagine", "John Lennon", "Other", 240000),
                track("t3", "Africa", "Toto", "Toto IV", 295000),
                track("t4", "Dreams", "Fleetwood Mac", "Rumours", 257000),
            ]],
        );
    }
}

async fn error(response: Response) -> (u16, String) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap();
    (status, body["error"].as_str().unwrap().to_string())
}

fn files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

fn request() -> AlbumRequest {
    AlbumRequest {
        musicbrainz_id: "mb-1".into(),
        album_name: "Album".into(),
        artist_name: "Artist".into(),
        artist_mb_id: "artist-1".into(),
        status: AlbumRequestStatus::Completed,
        step: AlbumRequestStep::Done,
        add_artist: None,
        approved_artist_id: None,
        approved_existing: false,
        artist_added: false,
        monitor_started: false,
        lidarr_artist_id: None,
        lidarr_album_id: None,
        search_command_id: None,
        search_completed_at: None,
        seen_in_queue: false,
        track_file_count: None,
        total_track_count: None,
        message: None,
        read_error: None,
    }
}

#[tokio::test]
async fn relay_login_url_has_lidarr_client_and_state() {
    let setup = setup().await;

    let body = setup.json("/api/bridge/spotify/login", "alice").await;

    let url = Url::parse(body["url"].as_str().unwrap()).unwrap();
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://accounts.spotify.com"
    );
    assert_eq!(url.path(), "/authorize");
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(query["client_id"], "848082790c32436d8a0405fddca0aa18");
    assert_eq!(query["redirect_uri"], "https://spotify.lidarr.audio/auth");
    assert_eq!(query["response_type"], "code");
    assert_eq!(
        query["scope"],
        "playlist-read-private playlist-read-collaborative"
    );
    assert_eq!(query["show_dialog"], "true");
    let state = &query["state"];
    assert!(!state.contains('?'), "{state}");
    let nonce = state
        .strip_prefix("https://cadence.test/api/bridge/spotify/callback/")
        .unwrap()
        .strip_suffix("/oauth.html")
        .unwrap();
    assert_eq!(nonce.len(), 64);
    assert!(nonce.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(setup.nonce("alice").await, nonce);
}

#[tokio::test]
async fn callback_needs_same_user_and_fresh_nonce() {
    let setup = setup().await;
    let query = format!("access_token={TOKEN}&expires_in=3600&refresh_token={REFRESH}");
    let connected = |user: &'static str| {
        let setup = &setup;
        async move { setup.json("/api/bridge/spotify/status", user).await }
    };

    let unknown = setup.callback("nothing", &query, "alice").await;
    assert_eq!(unknown.status(), 400);

    let first = setup.nonce("alice").await;
    let second = setup.nonce("alice").await;
    assert_eq!(setup.callback(&first, &query, "alice").await.status(), 400);
    assert_eq!(setup.callback(&second, &query, "bob").await.status(), 400);
    assert_eq!(
        connected("alice").await,
        json!({ "connected": false, "expiresAt": null })
    );
    assert_eq!(connected("bob").await["connected"], false);

    let response = setup.callback(&second, &query, "alice").await;
    assert_eq!(response.status(), 303);
    assert_eq!(response.headers()["location"], "/bridge");
    let status = connected("alice").await;
    assert_eq!(status["connected"], true);
    let expires = status["expiresAt"].as_str().unwrap();
    assert_eq!(expires.len(), 24, "{expires}");
    assert!(expires.ends_with('Z'), "{expires}");
    assert_eq!(connected("bob").await["connected"], false);

    let again = error(setup.callback(&second, &query, "alice").await).await;
    assert_eq!(
        again,
        (
            400,
            "Spotify login failed. Connect Spotify again.".to_string()
        )
    );

    for bad in [
        "expires_in=3600",
        "access_token=&expires_in=3600",
        "access_token=a",
        "access_token=a&expires_in=0",
        "access_token=a&expires_in=soon",
        "access_token=a&access_token=b&expires_in=3600",
        "error=access_denied",
    ] {
        let nonce = setup.nonce("carol").await;
        let response = setup.callback(&nonce, bad, "carol").await;
        assert_eq!(response.status(), 400, "{bad}");
        let text = response.text().await.unwrap();
        assert!(!text.contains("access_denied"), "{text}");
        assert_eq!(setup.callback(&nonce, &query, "carol").await.status(), 400);
    }
    assert_eq!(connected("carol").await["connected"], false);
}

#[tokio::test(start_paused = true)]
async fn pending_login_and_token_expire() {
    let vault = TokenVault::new();
    let nonce = vault.begin_login("uid-1");
    tokio::time::advance(Duration::from_secs(599)).await;
    assert!(vault.take_login(&nonce, "uid-1"));

    let nonce = vault.begin_login("uid-1");
    tokio::time::advance(Duration::from_secs(600)).await;
    assert!(!vault.take_login(&nonce, "uid-1"));

    vault.store("uid-1", TOKEN.to_string(), Duration::from_secs(60));
    tokio::time::advance(Duration::from_secs(59)).await;
    assert_eq!(vault.token("uid-1").as_deref(), Some(TOKEN));
    assert!(vault.expires_at("uid-1").is_some());
    vault.forget("uid-1", "another-token");
    assert!(vault.token("uid-1").is_some());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(vault.token("uid-1"), None);
    assert_eq!(vault.expires_at("uid-1"), None);

    vault.store("uid-1", TOKEN.to_string(), Duration::MAX);
    assert!(vault.token("uid-1").is_some());
    vault.forget("uid-1", TOKEN);
    assert_eq!(vault.token("uid-1"), None);
}

#[tokio::test]
async fn own_app_login_exchanges_the_code_once() {
    let (spotify, url) = FakeSpotify::start().await;
    let (server, _) = start_app(
        |_| {},
        |state| {
            let SpotifyMode::Own {
                client_id,
                client_secret,
            } = &state.settings.spotify
            else {
                panic!("the test settings use an own app");
            };
            let login = OwnAppLogin::new(
                &state.settings.public_url,
                client_id,
                client_secret.clone(),
                &url,
            )
            .unwrap();
            state.login = Arc::new(login);
        },
    )
    .await;
    let client = client();
    let call = |path: String| {
        signed(
            &client,
            Method::GET,
            format!("{}{path}", server.url),
            "alice",
        )
        .send()
    };

    let body: Value = call("/api/bridge/spotify/login".into())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let authorize = Url::parse(body["url"].as_str().unwrap()).unwrap();
    assert!(authorize.as_str().starts_with(url.as_str()));
    let query: HashMap<String, String> = authorize.query_pairs().into_owned().collect();
    assert_eq!(query["client_id"], "client-1");
    assert_eq!(query["response_type"], "code");
    assert_eq!(
        query["redirect_uri"],
        "https://cadence.test/api/bridge/spotify/callback"
    );
    assert!(!authorize.as_str().contains(support::SPOTIFY_SECRET));
    let state: String = url::form_urlencoded::byte_serialize(query["state"].as_bytes()).collect();

    let path = format!("/api/bridge/spotify/callback?code=code-1&state={state}");
    assert_eq!(call(path.clone()).await.unwrap().status(), 303);
    assert_eq!(call(path).await.unwrap().status(), 400);

    let seen = spotify.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/api/token");
    assert!(seen[0].authorization.starts_with("Basic "));
    assert!(seen[0].body.contains("grant_type=authorization_code"));
    assert!(seen[0].body.contains("code=code-1"));
    let status: Value = call("/api/bridge/spotify/status".into())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["connected"], true);
}

#[tokio::test]
async fn token_never_written_to_disk() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;

    setup.imported("pl1", "alice").await;

    let written = files(setup.server.data.path());
    assert!(!written.is_empty());
    for file in written {
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains(TOKEN), "{}", file.display());
        assert!(!text.contains(REFRESH), "{}", file.display());
    }
    assert!(
        setup
            .spotify
            .seen()
            .iter()
            .all(|seen| seen.authorization == format!("Bearer {TOKEN}"))
    );
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn callback_query_never_logged() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .unwrap();
    let setup = setup().await;
    setup.road_trip();
    let nonce = setup.nonce("alice").await;
    let query = "access_token=logged-access&expires_in=3600&refresh_token=logged-refresh";

    assert_eq!(setup.callback(&nonce, query, "bob").await.status(), 400);
    assert_eq!(setup.callback(&nonce, query, "alice").await.status(), 303);
    setup.spotify.queue(Reply::new(500, json!({})));
    assert_eq!(setup.import("pl1", "alice").await.status(), 502);
    setup.imported("pl1", "alice").await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("/oauth.html"), "{logs}");
    for secret in ["logged-access", "logged-refresh", "access_token="] {
        assert!(!logs.contains(secret), "{secret} in logs: {logs}");
    }
}

#[tokio::test]
async fn reading_needs_a_spotify_login() {
    let setup = setup().await;
    let expected = (401, "Reconnect to Spotify".to_string());

    assert_eq!(
        error(setup.get("/api/bridge/spotify/playlists", "alice").await).await,
        expected
    );
    assert_eq!(error(setup.import("pl1", "alice").await).await, expected);
    assert!(setup.spotify.seen().is_empty());
    let anonymous = setup
        .client
        .get(format!("{}/api/bridge/spotify/login", setup.server.url))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
}

#[tokio::test]
async fn playlists_are_listed_from_spotify() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;

    let list = setup.json("/api/bridge/spotify/playlists", "alice").await;

    assert_eq!(
        list,
        json!([{ "id": "pl1", "name": "Road Trip", "trackCount": 4, "imageUrl": null }])
    );
}

#[tokio::test]
async fn import_reads_all_pages_keeps_order_duplicates_isrc() {
    let setup = setup().await;
    let mut first = track("t1", "Africa", "Toto", "Toto IV", 295000);
    first["item"]["external_ids"] = json!({ "isrc": "USSM19801941" });
    let mut known = track("t2", "Bohemian Rhapsody", "Someone", "Elsewhere", 100000);
    known["item"]["external_ids"] = json!({ "isrc": "GBUM71029604" });
    setup.spotify.playlist(
        "pl1",
        "Mix",
        vec![vec![first.clone(), known], vec![first.clone()], vec![first]],
    );
    setup.connect("alice").await;

    let import = setup.imported("pl1", "alice").await;

    assert_eq!(import.id, "spotify-pl1");
    assert_eq!(import.source, "spotify");
    assert_eq!(import.source_playlist_id, "pl1");
    assert_eq!(import.name, "Mix");
    assert_eq!(import.snapshot_at.len(), 24);
    assert_eq!(import.revision, 1);
    let ids: Vec<&str> = import.tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["t1", "t2", "t1", "t1"]);
    assert_eq!(import.tracks[0].isrc.as_deref(), Some("USSM19801941"));
    let positions: Vec<usize> = import.matches.iter().map(|m| m.position).collect();
    assert_eq!(positions, [0, 1, 2, 3]);
    assert_eq!(import.matches[1].confidence, Confidence::Exact);
    assert_eq!(import.groups.len(), 1);
    assert_eq!(import.groups[0].tracks.len(), 3);
    let pages = setup
        .spotify
        .seen()
        .iter()
        .filter(|seen| seen.path == "/v1/playlists/pl1/items")
        .count();
    assert_eq!(pages, 3);
    assert!(
        setup
            .navidrome
            .seen()
            .iter()
            .all(|seen| seen.header("x-authentik-username") == Some("alice")
                && seen.uri.ends_with("/rest/search3"))
    );
}

#[tokio::test]
async fn import_stores_the_skipped_count() {
    let setup = setup().await;
    let mut episode = track("e1", "Talk", "Host", "Show", 100000);
    episode["item"]["type"] = json!("episode");
    setup.spotify.playlist(
        "pl1",
        "Mix",
        vec![
            vec![track("t1", "Africa", "Toto", "Toto IV", 295000), episode],
            vec![json!(null)],
        ],
    );
    setup.connect("alice").await;

    let import = setup.imported("pl1", "alice").await;

    assert_eq!(import.skipped_count, 2);
    let saved = setup.json("/api/bridge/imports/spotify-pl1", "alice").await;
    assert_eq!(saved["skippedCount"], 2);
}

#[test]
fn an_import_without_a_skipped_count_has_none() {
    let mut saved = serde_json::to_value(support::import("spotify-pl1")).unwrap();
    let fields = saved.as_object_mut().unwrap();
    assert!(fields.remove("skippedCount").is_some());
    assert!(fields.remove("awaitingGroupIds").is_some());

    let import: Import = serde_json::from_value(saved).unwrap();

    assert_eq!(import.skipped_count, 0);
    assert!(import.awaiting_group_ids.is_empty());
}

#[tokio::test]
async fn import_and_match_groups_unmatched_songs_by_album() {
    let (lidarr, lidarr_url) = FakeLidarr::start().await;
    let setup = setup_with(|vars| {
        vars.insert("LIDARR_URL".into(), lidarr_url.to_string());
    })
    .await;
    setup.road_trip();
    setup.connect("alice").await;

    let import = setup.imported("pl1", "alice").await;

    assert!(!import.tracks.is_empty());
    assert_eq!(import.matches.len(), import.tracks.len());
    let unmatched = import
        .matches
        .iter()
        .filter(|m| m.confidence == Confidence::None)
        .count();
    assert!(unmatched > 0);
    assert!(unmatched < import.matches.len());
    assert_eq!(import.groups.len(), unmatched);
    for group in &import.groups {
        assert!(!group.album_name.is_empty());
        assert!(!group.artist_name.is_empty());
        assert!(!group.tracks.is_empty());
    }
    assert!(lidarr.seen().is_empty());
}

#[tokio::test]
async fn expired_token_mid_import_keeps_old_copy() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    let before = setup.imported("pl1", "alice").await;
    let path = setup
        .server
        .data
        .path()
        .join("users/uid-alice/imports/spotify-pl1.json");
    let saved = fs::read(&path).unwrap();
    let page = |id: &str| vec![track(id, id, "Artist", "Album", 100000)];
    setup
        .spotify
        .playlist("pl1", "Renamed", vec![page("n1"), page("n2"), page("n3")]);
    setup.spotify.fail_page(2, 401);

    let response = setup.import("pl1", "alice").await;

    assert_eq!(
        error(response).await,
        (401, "Reconnect to Spotify".to_string())
    );
    assert_eq!(fs::read(&path).unwrap(), saved);
    let kept = setup.json("/api/bridge/imports/spotify-pl1", "alice").await;
    assert_eq!(serde_json::from_value::<Import>(kept).unwrap(), before);
    assert_eq!(
        setup.json("/api/bridge/spotify/status", "alice").await["connected"],
        false
    );
}

#[tokio::test]
async fn failed_library_search_saves_nothing() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    setup.navidrome.always(Scripted::new(500, "broken"));

    let response = setup.import("pl1", "alice").await;

    assert_eq!(response.status(), 502);
    assert_eq!(setup.json("/api/bridge/imports", "alice").await, json!([]));
}

#[tokio::test]
async fn reimport_keeps_decisions_choices_and_requests() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    let mut import = setup.imported("pl1", "alice").await;
    assert!(import.matches[1].doubtful);
    import.matches[1].decision = Some(Decision::Accepted);
    assert_eq!(import.groups.len(), 2);
    import.groups[0].candidates = vec![AlbumCandidate {
        musicbrainz_id: "mb-1".into(),
        name: "Toto IV".into(),
        artist: "Toto".into(),
        artist_mb_id: None,
        primary_type: None,
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }];
    import.groups[0].selected = Some("mb-1".into());
    import.groups[1].skipped = true;
    import.requests = vec![request()];
    import.link = Some(new_link("alice", "pl1"));
    setup
        .state
        .store
        .save_import("uid-alice", "spotify-pl1", &import, Some(1))
        .unwrap();

    let again = setup.imported("pl1", "alice").await;

    assert_eq!(again.revision, 3);
    assert_eq!(again.matches[1].decision, Some(Decision::Accepted));
    assert_eq!(again.groups, import.groups);
    assert_eq!(again.requests, import.requests);
    assert_eq!(again.link, import.link);
    assert_eq!(
        setup
            .json("/api/bridge/imports", "alice")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn keeps_every_playlist_over_a_restart_and_removes_one() {
    let setup = setup().await;
    setup.road_trip();
    setup.spotify.playlist(
        "pl2",
        "Jazz",
        vec![vec![track("j1", "So What", "Miles Davis", "Kind", 500000)]],
    );
    setup.connect("alice").await;
    setup.imported("pl1", "alice").await;
    setup.imported("pl2", "alice").await;

    let data = setup.server.data.path().display().to_string();
    let restarted = start_with(|vars| {
        vars.insert("BRIDGE_DATA_DIR".into(), data);
    })
    .await;
    let client = client();
    let list = || async {
        signed(
            &client,
            Method::GET,
            format!("{}/api/bridge/imports", restarted.url),
            "alice",
        )
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()
    };
    let ids: Vec<Value> = list()
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|summary| summary["id"].clone())
        .collect();
    assert_eq!(ids, [json!("spotify-pl2"), json!("spotify-pl1")]);

    assert_eq!(
        setup
            .get("/api/bridge/imports/spotify-nope", "alice")
            .await
            .status(),
        404
    );
    assert_eq!(setup.delete("spotify-nope", "alice").await.status(), 404);
    assert_eq!(setup.delete("spotify-pl2", "alice").await.status(), 204);
    assert_eq!(list().await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn unusable_import_requests_are_refused() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    for body in [
        json!({ "source": "deezer", "playlistId": "pl1" }),
        json!({ "source": "spotify", "playlistId": "../pl1" }),
        json!({ "source": "spotify", "playlistId": "" }),
        json!({ "source": "spotify", "playlistId": "a".repeat(121) }),
        json!({ "source": "spotify" }),
    ] {
        let response = setup
            .call(Method::POST, "/api/bridge/imports", "alice")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(error(response).await.0, 400, "{body}");
    }
    let unlisted = error(setup.import("other", "alice").await).await;
    assert_eq!(unlisted.0, 404);
    assert_eq!(setup.json("/api/bridge/imports", "alice").await, json!([]));
}

#[tokio::test]
async fn user_cannot_read_other_users_import() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    setup.imported("pl1", "alice").await;

    let read = setup.get("/api/bridge/imports/spotify-pl1", "bob").await;

    assert_eq!(read.status(), 404);
    assert_eq!(setup.json("/api/bridge/imports", "bob").await, json!([]));
    assert_eq!(setup.delete("spotify-pl1", "bob").await.status(), 404);
    assert_eq!(setup.import("pl1", "bob").await.status(), 401);
    setup.json("/api/bridge/imports/spotify-pl1", "alice").await;
}

#[tokio::test]
async fn delete_refused_while_running() {
    let setup = setup().await;
    setup.road_trip();
    setup.connect("alice").await;
    setup.imported("pl1", "alice").await;

    for (run, message) in [
        (
            Run::Requests,
            "Albums are being requested. Try again when that has finished.",
        ),
        (
            Run::Sync,
            "A playlist is being synced. Try again when that has finished.",
        ),
    ] {
        let guard = setup
            .state
            .activity
            .start("uid-alice", "spotify-pl1", run)
            .unwrap();
        assert!(
            setup
                .state
                .activity
                .start("uid-alice", "spotify-pl1", run)
                .is_none()
        );
        let expected = (409, message.to_string());
        assert_eq!(
            error(setup.delete("spotify-pl1", "alice").await).await,
            expected
        );
        assert_eq!(error(setup.import("pl1", "alice").await).await, expected);
        setup.json("/api/bridge/imports/spotify-pl1", "alice").await;
        drop(guard);
    }

    assert_eq!(setup.delete("spotify-pl1", "alice").await.status(), 204);
}

#[tokio::test]
async fn reads_counts_from_items_and_falls_back_to_tracks() {
    let (spotify, url) = FakeSpotify::start().await;
    spotify.queue(Reply::new(
        200,
        json!({ "items": [
            { "id": "1", "name": "New", "items": { "total": 7 }, "images": [{ "url": "https://img.test/1" }] },
            null,
            { "id": "2", "name": "Old", "tracks": { "total": 4 } },
        ], "next": null }),
    ));

    let playlists = reader(&url).0.playlists(TOKEN).await.unwrap();

    assert_eq!(
        playlists,
        [
            SourcePlaylist {
                id: "1".into(),
                name: "New".into(),
                track_count: 7,
                image_url: Some("https://img.test/1".into()),
            },
            SourcePlaylist {
                id: "2".into(),
                name: "Old".into(),
                track_count: 4,
                image_url: None,
            },
        ]
    );
    let seen = spotify.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/v1/me/playlists");
    assert_eq!(seen[0].query, "limit=50");
}

#[tokio::test]
async fn reads_items_in_order_with_duplicates_and_counts_skipped_entries() {
    let (spotify, url) = FakeSpotify::start().await;
    let entry = |id: &str, key: &str, kind: &str| json!({ "is_local": false, key: { "id": id, "type": kind, "name": id, "artists": [{ "name": "A" }] } });
    let next = format!("{url}v1/playlists/p/items?offset=50");
    spotify.queue(Reply::new(
        200,
        json!({ "items": [
            entry("b", "item", "track"),
            entry("a", "track", "track"),
            entry("episode", "item", "episode"),
            { "is_local": true, "item": { "id": null, "type": "track", "name": "local" } },
            { "is_local": false, "item": { "id": "inner", "type": "track", "name": "inner", "is_local": true } },
            null,
            { "is_local": false, "item": null },
        ], "next": next }),
    ));
    spotify.queue(Reply::new(
        200,
        json!({ "items": [entry("b", "item", "track")], "next": null }),
    ));

    let read = reader(&url).0.tracks(TOKEN, "p").await.unwrap();

    assert_eq!(read.skipped_count, 5);
    let tracks = read.tracks;
    let ids: Vec<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["b", "a", "b"]);
    assert_eq!(tracks[0].artists, ["A"]);
    assert_eq!(tracks[0].isrc, None);
    let seen = spotify.seen();
    assert_eq!(seen[0].path, "/v1/playlists/p/items");
    assert_eq!(seen[0].query, "limit=50&additional_types=track");
    assert_eq!(seen[1].query, "offset=50");
}

#[tokio::test]
async fn falls_back_to_the_tracks_address_on_404() {
    let (spotify, url) = FakeSpotify::start().await;
    spotify.queue(Reply::new(404, json!({})));
    spotify.queue(Reply::new(
        200,
        json!({ "items": [{ "track": { "id": "a", "type": "track", "name": "a" } }], "next": null }),
    ));

    let tracks = reader(&url).0.tracks(TOKEN, "p").await.unwrap();

    assert_eq!(tracks.tracks.len(), 1);
    let seen = spotify.seen();
    assert_eq!(seen[1].path, "/v1/playlists/p/tracks");
    assert_eq!(seen[1].query, "limit=50&additional_types=track");
}

#[tokio::test]
async fn encodes_the_playlist_id() {
    let (spotify, url) = FakeSpotify::start().await;
    spotify.queue(Reply::new(200, json!({ "items": [], "next": null })));

    reader(&url).0.tracks(TOKEN, "a/b?c#d").await.unwrap();

    assert_eq!(spotify.seen()[0].path, "/v1/playlists/a%2Fb%3Fc%23d/items");
}

#[tokio::test]
async fn does_not_follow_a_next_page_elsewhere() {
    let (spotify, url) = FakeSpotify::start().await;
    let (other, other_url) = FakeSpotify::start().await;
    let port = url.port().unwrap();
    for next in [
        format!("{other_url}next"),
        format!("https://127.0.0.1:{port}/v1/next"),
        format!("http://127.0.0.1.evil.test:{port}/v1/next"),
    ] {
        spotify.queue(Reply::new(200, json!({ "items": [], "next": next })));

        let failure = reader(&url).0.playlists(TOKEN).await.unwrap_err();

        assert!(
            failure.to_string().contains("unexpected next page"),
            "{next}: {failure}"
        );
    }
    assert_eq!(spotify.seen().len(), 3);
    assert!(other.seen().is_empty());
}

#[tokio::test]
async fn gives_a_clear_error_for_403_and_404() {
    let (spotify, url) = FakeSpotify::start().await;
    spotify.queue(Reply::new(403, json!({})));
    let failure = reader(&url).0.tracks(TOKEN, "p").await.unwrap_err();
    assert_eq!(failure, SourceError::Refused("this playlist"));
    assert!(failure.to_string().contains("this playlist"));

    spotify.queue(Reply::new(404, json!({})));
    spotify.queue(Reply::new(404, json!({})));
    let failure = reader(&url).0.tracks(TOKEN, "p").await.unwrap_err();
    assert_eq!(failure, SourceError::NotFound("this playlist"));
    assert!(failure.to_string().contains("this playlist"));

    spotify.queue(Reply::new(401, json!({})));
    let failure = reader(&url).0.playlists(TOKEN).await.unwrap_err();
    assert_eq!(failure, SourceError::Expired);
}

#[tokio::test]
async fn caps_the_wait_and_limits_429_retries() {
    let (spotify, url) = FakeSpotify::start().await;
    for _ in 0..4 {
        spotify.queue(Reply::limited("9999"));
    }
    let (source, waits) = reader(&url);

    let failure = source.playlists(TOKEN).await.unwrap_err();

    assert_eq!(failure, SourceError::RateLimited);
    assert_eq!(*waits.0.lock().unwrap(), [Duration::from_secs(30); 3]);
    assert_eq!(spotify.seen().len(), 4);
}

#[tokio::test]
async fn waits_as_told_by_retry_after_and_goes_on() {
    let (spotify, url) = FakeSpotify::start().await;
    spotify.queue(Reply::limited("2"));
    spotify.queue(Reply::limited("soon"));
    let (source, waits) = reader(&url);

    assert!(source.playlists(TOKEN).await.unwrap().is_empty());

    assert_eq!(
        *waits.0.lock().unwrap(),
        [Duration::from_secs(2), Duration::from_secs(1)]
    );
}
