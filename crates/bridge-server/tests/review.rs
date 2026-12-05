mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bridge_core::candidates::{AlbumCandidate, VARIOUS_ARTISTS_MBID};
use bridge_core::groups::{LastSearch, SearchMode, build_album_groups};
use bridge_core::matching::pick_match;
use bridge_core::model::{
    Decision, Import, LibraryQuery, LibrarySong, LidarrCheck, LidarrCheckState, SourcePlaylist,
    SourceTrack, TrackListReply,
};
use bridge_core::sync_rules::CurrentPlaylist;
use bridge_core::tracklist::{Edition, ReleaseTrack, SongState};
use bridge_server::BoxFuture;
use bridge_server::app::AppState;
use bridge_server::error::ClientError;
use bridge_server::imports::Run;
use bridge_server::musicbrainz::{Catalog, MUSICBRAINZ_INTERVAL, MusicBrainzClient};
use bridge_server::navidrome::{Library, PlaylistEntry};
use bridge_server::rate_limit::RateLimiter;
use bridge_server::review::{Owner, find_owner};
use bridge_server::spotify::{PlaylistSource, PlaylistTracks, SourceError};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use support::fake_lidarr::{
    Failure, FailureKind, FakeLidarr, lidarr_album, lidarr_artist, queue_item,
};
use support::fake_musicbrainz::{FakeClock, FakeMusicBrainz, Reply};
use support::{TestServer, start_app};
use tokio::sync::Notify;

const ID: &str = "spotify-pl-1";
const STALE: &str = "This playlist changed in another tab. Reload it.";
const BUSY: &str = "Albums are being requested. Try again when that has finished.";
const SYNC_BUSY: &str = "A playlist is being synced. Try again when that has finished.";
const RG: &str = "11111111-1111-1111-1111-111111111111";
const RELEASE: &str = "22222222-2222-2222-2222-222222222222";

#[derive(Default)]
struct Answers {
    isrc: HashMap<String, Vec<AlbumCandidate>>,
    recordings: Vec<AlbumCandidate>,
    albums: Vec<AlbumCandidate>,
    editions: Vec<Edition>,
    tracks: Vec<ReleaseTrack>,
    failure: Option<ClientError>,
    calls: Vec<String>,
    held: bool,
}

#[derive(Default)]
struct StubCatalog {
    answers: Mutex<Answers>,
    entered: Notify,
    release: Notify,
}

impl StubCatalog {
    fn with<T>(&self, change: impl FnOnce(&mut Answers) -> T) -> T {
        change(&mut self.answers.lock().unwrap())
    }

    fn calls(&self, kind: &str) -> Vec<String> {
        self.with(|a| {
            a.calls
                .iter()
                .filter_map(|call| call.strip_prefix(kind)?.strip_prefix(' '))
                .map(String::from)
                .collect()
        })
    }

    fn record(&self, call: String) {
        self.with(|a| a.calls.push(call));
    }
}

fn done<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

type Found<'a> = BoxFuture<'a, Result<Vec<AlbumCandidate>, ClientError>>;
type One<'a> = BoxFuture<'a, Result<Option<AlbumCandidate>, ClientError>>;

impl Catalog for StubCatalog {
    fn search_by_isrc<'a>(&'a self, isrc: &'a str) -> Found<'a> {
        self.record(format!("isrc {isrc}"));
        done(Ok(
            self.with(|a| a.isrc.get(isrc).cloned().unwrap_or_default())
        ))
    }

    fn search_recordings<'a>(&'a self, artist: &'a str, title: &'a str) -> Found<'a> {
        self.record(format!("recording {artist}|{title}"));
        done(Ok(self.with(|a| a.recordings.clone())))
    }

    fn search_release_groups<'a>(&'a self, artist: &'a str, album: &'a str) -> Found<'a> {
        self.record(format!("album {artist}|{album}"));
        Box::pin(async move {
            if self.with(|a| std::mem::take(&mut a.held)) {
                self.entered.notify_one();
                self.release.notified().await;
            }
            self.with(|a| match a.failure.take() {
                Some(failure) => Err(failure),
                None => Ok(a.albums.clone()),
            })
        })
    }

    fn artist_release_groups<'a>(&'a self, artist: &'a str) -> Found<'a> {
        self.record(format!("artist {artist}"));
        done(Ok(Vec::new()))
    }

    fn release_group_by_id<'a>(&'a self, _: &'a str) -> One<'a> {
        done(Ok(None))
    }

    fn release_group_of_release<'a>(&'a self, _: &'a str) -> One<'a> {
        done(Ok(None))
    }

    fn editions<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<Edition>, ClientError>> {
        done(Ok(self.with(|a| a.editions.clone())))
    }

    fn release_tracks<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ReleaseTrack>, ClientError>> {
        done(Ok(self.with(|a| a.tracks.clone())))
    }
}

#[derive(Default)]
struct StubLibrary {
    songs: Mutex<Vec<LibrarySong>>,
}

impl Library for StubLibrary {
    fn search<'a>(
        &'a self,
        _: &'a str,
        _: &'a LibraryQuery,
    ) -> BoxFuture<'a, Result<Vec<LibrarySong>, ClientError>> {
        done(Ok(self.songs.lock().unwrap().clone()))
    }

    fn get_playlist<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Option<CurrentPlaylist>, ClientError>> {
        done(Err(ClientError::NotFound))
    }

    fn list_playlists<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PlaylistEntry>, ClientError>> {
        done(Err(ClientError::NotFound))
    }

    fn create_playlist<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a [String],
    ) -> BoxFuture<'a, Result<CurrentPlaylist, ClientError>> {
        done(Err(ClientError::NotFound))
    }

    fn replace_songs<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a [String],
    ) -> BoxFuture<'a, Result<(), ClientError>> {
        done(Err(ClientError::NotFound))
    }
}

struct StubSource(Vec<SourceTrack>);

impl PlaylistSource for StubSource {
    fn playlists<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SourcePlaylist>, SourceError>> {
        done(Ok(vec![SourcePlaylist {
            id: "pl-1".into(),
            name: "List".into(),
            track_count: 0,
            image_url: None,
        }]))
    }

    fn tracks<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> BoxFuture<'a, Result<PlaylistTracks, SourceError>> {
        done(Ok(PlaylistTracks {
            tracks: self.0.clone(),
            skipped_count: 2,
        }))
    }
}

fn track(id: &str, name: &str, album_id: &str) -> SourceTrack {
    SourceTrack {
        id: id.into(),
        name: name.into(),
        artists: vec!["Artist".into()],
        album: "Album".into(),
        album_id: album_id.into(),
        duration_ms: 200000,
        isrc: None,
    }
}

fn coded(id: &str, name: &str, isrc: &str) -> SourceTrack {
    SourceTrack {
        isrc: Some(isrc.into()),
        ..track(id, name, "alb-1")
    }
}

fn album_tracks() -> Vec<SourceTrack> {
    vec![
        coded("t1", "Alpha", "USAAA0000001"),
        track("t2", "Beta", "alb-1"),
        coded("t3", "Gamma", "USAAA0000003"),
    ]
}

fn mixed_tracks() -> Vec<SourceTrack> {
    vec![
        track("doubt-1", "Alpha", "shared"),
        track("missing", "Beta", "shared"),
        track("doubt-2", "Gamma", "own"),
        track("sure", "Delta", "sure"),
    ]
}

fn song(id: &str, title: &str, duration_s: u32) -> LibrarySong {
    LibrarySong {
        id: id.into(),
        title: title.into(),
        artist: "Artist".into(),
        album: "Album".into(),
        album_id: "na-1".into(),
        duration_s,
        isrcs: Vec::new(),
        musicbrainz_id: None,
        track: Some(1),
        disc: Some(1),
    }
}

fn mixed_songs() -> Vec<LibrarySong> {
    vec![
        song("n-alpha", "Alpha", 300),
        song("n-gamma", "Gamma", 300),
        song("n-delta", "Delta", 200),
    ]
}

fn candidate(id: &str) -> AlbumCandidate {
    AlbumCandidate {
        musicbrainz_id: id.into(),
        name: "Other".into(),
        artist: "Artist".into(),
        artist_mb_id: None,
        primary_type: Some("Album".into()),
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }
}

fn owned(id: &str, artist_mbid: Option<&str>) -> AlbumCandidate {
    AlbumCandidate {
        artist: "Artist ar-1".into(),
        artist_mb_id: artist_mbid.map(String::from),
        ..candidate(id)
    }
}

fn seeded(tracks: Vec<SourceTrack>, songs: &[LibrarySong]) -> Import {
    let matches: Vec<_> = tracks
        .iter()
        .enumerate()
        .map(|(position, t)| pick_match(position, t, songs))
        .collect();
    Import {
        groups: build_album_groups(&matches, Vec::new()),
        matches,
        tracks,
        ..support::import(ID)
    }
}

fn chosen(entries: Vec<(&str, Option<AlbumCandidate>)>) -> Import {
    let tracks = entries.iter().map(|(id, _)| track(id, id, id)).collect();
    let mut import = seeded(tracks, &[]);
    for (group, (_, choice)) in import.groups.iter_mut().zip(entries) {
        group.selected = choice.as_ref().map(|c| c.musicbrainz_id.clone());
        group.candidates = choice.into_iter().collect();
    }
    import
}

struct Setup {
    server: TestServer,
    state: AppState,
    catalog: Arc<StubCatalog>,
    library: Arc<StubLibrary>,
    lidarr: FakeLidarr,
    client: Client,
}

async fn setup_with(adjust: impl FnOnce(&mut AppState)) -> Setup {
    let (lidarr, lidarr_url) = FakeLidarr::start().await;
    let catalog = Arc::new(StubCatalog::default());
    let library = Arc::new(StubLibrary::default());
    let (stub_catalog, stub_library) = (catalog.clone(), library.clone());
    let (server, state) = start_app(
        |vars| {
            vars.insert("LIDARR_URL".into(), lidarr_url.to_string());
        },
        |state| {
            state.catalog = stub_catalog;
            state.library = stub_library;
            adjust(state);
        },
    )
    .await;
    Setup {
        server,
        state,
        catalog,
        library,
        lidarr,
        client: Client::new(),
    }
}

async fn setup() -> Setup {
    setup_with(|_| {}).await
}

async fn with_import(import: Import) -> Setup {
    let setup = setup().await;
    setup.seed(&import);
    setup
}

async fn send(client: Client, method: Method, url: String, body: Option<Value>) -> Response {
    let request = client
        .request(method, url)
        .header("x-authentik-uid", "uid-alice")
        .header("x-authentik-username", "alice");
    let request = match body {
        Some(body) => request.json(&body),
        None => request,
    };
    request.send().await.unwrap()
}

impl Setup {
    fn seed(&self, import: &Import) {
        self.state
            .store
            .save_import("uid-alice", ID, import, None)
            .unwrap();
    }

    fn saved(&self) -> Import {
        self.state
            .store
            .load_import("uid-alice", ID)
            .unwrap()
            .unwrap()
            .value
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/bridge/imports/{ID}{path}", self.server.url)
    }

    async fn post(&self, path: &str, body: Value) -> Response {
        send(
            self.client.clone(),
            Method::POST,
            self.url(path),
            Some(body),
        )
        .await
    }

    async fn get(&self, path: &str) -> Response {
        send(self.client.clone(), Method::GET, self.url(path), None).await
    }

    async fn change(&self, path: &str, mut body: Value) -> Response {
        body["expectedRevision"] = json!(self.saved().revision);
        self.post(path, body).await
    }

    async fn changed(&self, path: &str, body: Value) -> Import {
        let response = self.change(path, body).await;
        assert_eq!(response.status(), 200, "{path}");
        let import: Import = response.json().await.unwrap();
        assert_eq!(import, self.saved());
        import
    }

    async fn search(&self, body: Value) -> Import {
        self.changed("/groups/alb-1/search", body).await
    }

    async fn checks(&self) -> Vec<LidarrCheck> {
        let response = self.change("/check-lidarr", json!({})).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn page(&self, path: &str) -> String {
        let response = self.get(path).await;
        assert_eq!(response.status(), 200, "{path}");
        let body: Value = response.json().await.unwrap();
        body["url"].as_str().unwrap().to_string()
    }
}

async fn error(response: Response) -> (u16, String) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap();
    (status, body["error"].as_str().unwrap().to_string())
}

fn listed(import: &Import) -> Vec<&str> {
    import.groups[0]
        .candidates
        .iter()
        .map(|c| c.musicbrainz_id.as_str())
        .collect()
}

fn grouped(import: &Import) -> Vec<(&str, Vec<usize>)> {
    import
        .groups
        .iter()
        .map(|g| (g.id.as_str(), g.tracks.iter().map(|t| t.position).collect()))
        .collect()
}

fn two_releases() -> Vec<AlbumCandidate> {
    vec![
        candidate("X"),
        AlbumCandidate {
            name: "Another".into(),
            ..candidate("Y")
        },
    ]
}

async fn searched() -> Setup {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    setup.catalog.with(|a| a.albums = two_releases());
    setup.search(json!({ "mode": "album" })).await;
    setup
}

#[tokio::test]
async fn refuses_unusable_searches() {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    for body in [
        json!({ "mode": "other" }),
        json!({ "mode": "song", "title": " " }),
        json!({ "mode": "album", "album": 5 }),
        json!({ "mode": "album", "album": "x".repeat(301) }),
        json!({ "mode": "song", "trackId": "unknown" }),
        json!({ "mode": "mbid" }),
        json!({ "mode": "mbid", "mbid": "https://example.test/release/1" }),
    ] {
        let response = setup.change("/groups/alb-1/search", body.clone()).await;
        assert_eq!(error(response).await.0, 400, "{body}");
    }
    assert_eq!(setup.saved().revision, 1);
    assert!(setup.catalog.with(|a| a.calls.is_empty()));
}

#[tokio::test]
async fn refuses_unusable_review_requests() {
    let setup = searched().await;
    let revision = setup.saved().revision;
    for (path, body) in [
        ("/groups/nope/search", json!({})),
        ("/groups/alb-1/select", json!({ "musicbrainzId": 5 })),
        ("/groups/alb-1/select", json!({})),
        ("/groups/nope/select", json!({ "musicbrainzId": null })),
        (
            "/groups/alb-1/select",
            json!({ "musicbrainzId": "not-listed" }),
        ),
        ("/groups/alb-1/skip", json!({ "skipped": "yes" })),
        ("/groups/alb-1/skip", json!({})),
        ("/groups/nope/skip", json!({ "skipped": true })),
    ] {
        let response = setup.change(path, body.clone()).await;
        assert_eq!(error(response).await.0, 400, "{path} {body}");
    }
    let unchecked = setup
        .post("/groups/alb-1/skip", json!({ "skipped": true }))
        .await;
    assert_eq!(unchecked.status(), 400);
    assert_eq!(setup.saved().revision, revision);
}

#[tokio::test]
async fn searches_selects_clears_and_saves_each_step() {
    let setup = searched().await;
    assert_eq!(listed(&setup.saved()), ["X", "Y"]);
    assert_eq!(setup.saved().groups[0].selected, None);

    let selected = setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": "Y" }))
        .await;
    assert_eq!(selected.groups[0].selected.as_deref(), Some("Y"));

    let cleared = setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": null }))
        .await;
    assert_eq!(cleared.groups[0].selected, None);
    assert_eq!(cleared.revision, 4);
}

#[tokio::test]
async fn skips_a_group_and_undoes_the_skip_keeping_the_choice() {
    let setup = searched().await;
    setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": "X" }))
        .await;

    for skipped in [true, false] {
        let import = setup
            .changed("/groups/alb-1/skip", json!({ "skipped": skipped }))
            .await;
        assert_eq!(import.groups[0].skipped, skipped);
        assert_eq!(import.groups[0].selected.as_deref(), Some("X"));
    }
}

#[tokio::test]
async fn concurrent_select_gets_409() {
    let setup = searched().await;
    let revision = setup.saved().revision;
    let select = |id: &str| {
        setup.post(
            "/groups/alb-1/select",
            json!({ "musicbrainzId": id, "expectedRevision": revision }),
        )
    };

    let (first, second) = tokio::join!(select("X"), select("Y"));

    let (winner, loser) = if first.status() == 200 {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(winner.status(), 200);
    let won: Import = winner.json().await.unwrap();
    assert_eq!(error(loser).await, (409, STALE.to_string()));
    assert_eq!(setup.saved(), won);
}

#[tokio::test]
async fn every_change_refuses_a_stale_revision() {
    let setup = searched().await;
    let before = setup.saved();
    for (path, body) in [
        ("/decisions", json!({ "position": 0, "decision": null })),
        ("/groups/alb-1/search", json!({ "mode": "album" })),
        ("/groups/alb-1/select", json!({ "musicbrainzId": "X" })),
        ("/groups/alb-1/skip", json!({ "skipped": true })),
        ("/rematch", json!({})),
        ("/check-lidarr", json!({})),
    ] {
        let mut body = body;
        body["expectedRevision"] = json!(before.revision - 1);
        let response = setup.post(path, body).await;
        assert_eq!(error(response).await, (409, STALE.to_string()), "{path}");
    }
    assert_eq!(setup.saved(), before);
    assert_eq!(setup.catalog.calls("album").len(), 1);
    assert!(setup.lidarr.seen().is_empty());
}

#[tokio::test]
async fn changes_are_refused_while_albums_are_requested() {
    let setup = searched().await;
    let before = setup.saved();
    let guard = setup
        .state
        .activity
        .start("uid-alice", ID, Run::Requests)
        .unwrap();
    for (path, body) in [
        (
            "/decisions",
            json!({ "position": 0, "decision": "accepted" }),
        ),
        ("/groups/alb-1/search", json!({ "mode": "album" })),
        ("/groups/alb-1/select", json!({ "musicbrainzId": null })),
        ("/groups/alb-1/skip", json!({ "skipped": true })),
        ("/rematch", json!({})),
    ] {
        let response = setup.change(path, body).await;
        assert_eq!(error(response).await, (409, BUSY.to_string()), "{path}");
    }
    let tracks = setup.get("/groups/alb-1/releases/X/tracks").await;
    assert_eq!(error(tracks).await, (409, BUSY.to_string()));
    setup.checks().await;
    assert_eq!(setup.saved(), before);
    drop(guard);
}

#[tokio::test]
async fn changes_queued_before_a_sync_started_are_refused() {
    let setup = searched().await;
    let before = setup.saved();
    let revision = before.revision;
    for (method, path, body) in [
        (
            Method::POST,
            "/groups/alb-1/select",
            Some(json!({ "musicbrainzId": "Y", "expectedRevision": revision })),
        ),
        (
            Method::POST,
            "/groups/alb-1/skip",
            Some(json!({ "skipped": true, "expectedRevision": revision })),
        ),
        (Method::GET, "/groups/alb-1/releases/X/tracks", None),
    ] {
        let held = setup.state.store.user_lock("uid-alice").await;
        let waiting = tokio::spawn(send(setup.client.clone(), method, setup.url(path), body));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let sync = setup
            .state
            .activity
            .start("uid-alice", ID, Run::Sync)
            .unwrap();
        drop(held);

        let response = waiting.await.unwrap();

        assert_eq!(
            error(response).await,
            (409, SYNC_BUSY.to_string()),
            "{path}"
        );
        assert_eq!(setup.saved(), before, "{path}");
        drop(sync);
    }
}

#[tokio::test]
async fn searches_by_isrc_then_by_recording_only_for_songs_not_found() {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    setup.catalog.with(|a| {
        a.isrc
            .insert("USAAA0000001".into(), vec![candidate("rg-1")]);
    });

    setup.search(json!({})).await;

    assert_eq!(
        setup.catalog.calls("isrc"),
        ["USAAA0000001", "USAAA0000003"]
    );
    assert_eq!(
        setup.catalog.calls("recording"),
        ["Artist|Beta", "Artist|Gamma"]
    );
    assert!(setup.catalog.calls("album").is_empty());
}

#[tokio::test]
async fn merges_candidates_joins_songs_and_fills_missing_fields() {
    let tracks = album_tracks()[..2].to_vec();
    let setup = with_import(seeded(tracks, &[])).await;
    setup.catalog.with(|a| {
        let bare = AlbumCandidate {
            artist: String::new(),
            ..candidate("rg-1")
        };
        a.isrc.insert("USAAA0000001".into(), vec![bare]);
        a.recordings = vec![AlbumCandidate {
            year: Some(2001),
            artist_mb_id: Some("artist-1".into()),
            ..candidate("rg-1")
        }];
    });

    let import = setup.search(json!({ "mode": "auto" })).await;

    assert_eq!(
        import.groups[0].candidates,
        [AlbumCandidate {
            year: Some(2001),
            artist_mb_id: Some("artist-1".into()),
            matched_track_ids: vec!["t1".into()],
            probable_track_ids: vec!["t2".into()],
            ..candidate("rg-1")
        }]
    );
    assert_eq!(import.groups[0].selected.as_deref(), Some("rg-1"));
}

#[tokio::test]
async fn auto_search_falls_back_to_the_album() {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    setup.catalog.with(|a| a.albums = two_releases());

    let import = setup.search(json!({})).await;

    assert_eq!(setup.catalog.calls("album"), ["Artist|Album"]);
    assert_eq!(listed(&import), ["X", "Y"]);
    assert_eq!(
        import.groups[0].last_search,
        Some(LastSearch {
            mode: SearchMode::Auto,
            found: 2
        })
    );
}

#[tokio::test]
async fn searches_only_the_chosen_song_by_code_and_by_name() {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    setup.catalog.with(|a| {
        a.isrc
            .insert("USAAA0000003".into(), vec![candidate("rg-1")]);
    });

    setup
        .search(json!({ "mode": "song", "trackId": "t3" }))
        .await;

    assert_eq!(setup.catalog.calls("isrc"), ["USAAA0000003"]);
    assert_eq!(setup.catalog.calls("recording"), ["Artist|Gamma"]);
    assert!(setup.catalog.calls("album").is_empty());
}

#[tokio::test]
async fn uses_the_edited_texts_and_never_the_code_of_the_original_song() {
    let setup = with_import(seeded(album_tracks()[..1].to_vec(), &[])).await;
    setup
        .catalog
        .with(|a| a.recordings = vec![candidate("rg-1")]);

    setup
        .search(json!({ "mode": "song", "trackId": "t1", "artist": " Else ", "title": "Other" }))
        .await;
    setup
        .search(json!({ "mode": "album", "artist": "", "album": "Best of" }))
        .await;

    assert!(setup.catalog.calls("isrc").is_empty());
    assert_eq!(setup.catalog.calls("recording"), ["Else|Other"]);
    assert_eq!(setup.catalog.calls("album"), ["|Best of"]);
}

#[tokio::test]
async fn keeps_the_list_when_a_search_finds_nothing_and_says_so() {
    let setup = searched().await;
    setup.catalog.with(|a| a.albums.clear());

    let import = setup.search(json!({ "mode": "album" })).await;

    assert_eq!(listed(&import), ["X", "Y"]);
    assert_eq!(
        import.groups[0].last_search,
        Some(LastSearch {
            mode: SearchMode::Album,
            found: 0
        })
    );
}

#[tokio::test]
async fn keeps_the_old_candidates_and_choice_when_a_search_fails() {
    let setup = searched().await;
    setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": "X" }))
        .await;
    let before = setup.saved();
    setup
        .catalog
        .with(|a| a.failure = Some(ClientError::Unknown("MusicBrainz answered 503.".into())));

    let response = setup.change("/groups/alb-1/search", json!({})).await;

    assert_eq!(
        error(response).await,
        (502, "MusicBrainz answered 503.".to_string())
    );
    assert_eq!(setup.saved(), before);
}

async fn overtaken(change: impl FnOnce(&mut Import)) {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    setup.catalog.with(|a| {
        a.albums = two_releases();
        a.held = true;
    });
    let body = json!({ "mode": "album", "expectedRevision": 1 });
    let pending = tokio::spawn(send(
        setup.client.clone(),
        Method::POST,
        setup.url("/groups/alb-1/search"),
        Some(body),
    ));
    setup.catalog.entered.notified().await;
    let mut other = setup.saved();
    change(&mut other);
    setup
        .state
        .store
        .save_import("uid-alice", ID, &other, Some(1))
        .unwrap();
    let kept = setup.saved();
    setup.catalog.release.notify_one();

    assert_eq!(
        error(pending.await.unwrap()).await,
        (409, STALE.to_string())
    );
    assert_eq!(setup.saved(), kept);
}

#[tokio::test]
async fn changes_nothing_when_the_import_is_saved_again_during_the_search() {
    overtaken(|import| import.name = "Second".into()).await;
}

#[tokio::test]
async fn changes_nothing_when_the_group_is_removed_during_the_search() {
    overtaken(|import| import.groups.clear()).await;
}

#[tokio::test]
async fn a_new_import_waits_for_a_running_search_and_keeps_its_results() {
    let setup = setup_with(|state| state.source = Arc::new(StubSource(album_tracks()))).await;
    setup
        .state
        .vault
        .store("uid-alice", "token".into(), Duration::from_secs(600));
    setup.seed(&seeded(album_tracks(), &[]));
    setup.catalog.with(|a| {
        a.albums = two_releases();
        a.held = true;
    });
    let search = tokio::spawn(send(
        setup.client.clone(),
        Method::POST,
        setup.url("/groups/alb-1/search"),
        Some(json!({ "mode": "album", "expectedRevision": 1 })),
    ));
    setup.catalog.entered.notified().await;
    let import = tokio::spawn(send(
        setup.client.clone(),
        Method::POST,
        format!("{}/api/bridge/imports", setup.server.url),
        Some(json!({ "source": "spotify", "playlistId": "pl-1" })),
    ));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!import.is_finished());
    setup.catalog.release.notify_one();

    assert_eq!(search.await.unwrap().status(), 200);
    assert_eq!(import.await.unwrap().status(), 200);
    assert_eq!(listed(&setup.saved()), ["X", "Y"]);
    assert_eq!(setup.saved().revision, 3);
}

#[tokio::test]
async fn searches_again_after_a_restart() {
    let setup = searched().await;
    setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": "Y" }))
        .await;
    let data = setup.server.data.path().display().to_string();
    let catalog = Arc::new(StubCatalog::default());
    catalog.with(|a| a.albums = two_releases());
    let (restarted, _) = start_app(
        |vars| {
            vars.insert("BRIDGE_DATA_DIR".into(), data);
        },
        |state| state.catalog = catalog,
    )
    .await;

    let response = send(
        setup.client.clone(),
        Method::POST,
        format!(
            "{}/api/bridge/imports/{ID}/groups/alb-1/search",
            restarted.url
        ),
        Some(json!({ "expectedRevision": setup.saved().revision })),
    )
    .await;

    assert_eq!(response.status(), 200);
    let import: Import = response.json().await.unwrap();
    assert_eq!(listed(&import), ["X", "Y"]);
    assert_eq!(import.groups[0].selected.as_deref(), Some("Y"));
}

#[tokio::test]
async fn finds_a_group_without_a_spotify_album_id() {
    let tracks = vec![track("n1", "Alpha", "")];
    let setup = with_import(seeded(tracks, &[])).await;
    let id: String =
        url::form_urlencoded::byte_serialize(setup.saved().groups[0].id.as_bytes()).collect();
    let id = id.replace('+', "%20");

    let import = setup
        .changed(&format!("/groups/{id}/skip"), json!({ "skipped": true }))
        .await;

    assert!(import.groups[0].skipped);
}

fn release_content(catalog: &StubCatalog) {
    let listed = |number: &str, title: &str, artist: &str, isrcs: &[&str]| ReleaseTrack {
        disc: 1,
        number: number.into(),
        title: title.into(),
        artist: artist.into(),
        length_ms: None,
        isrcs: isrcs.iter().map(|i| i.to_string()).collect(),
    };
    catalog.with(|a| {
        a.albums = vec![candidate("rg-1")];
        a.editions = vec![Edition {
            id: "e1".into(),
            title: "Album".into(),
            date: None,
            country: None,
            format: None,
            track_count: None,
            official: true,
        }];
        a.tracks = vec![
            listed("1", "Other name", "X", &["USAAA0000001"]),
            listed("2", "Beta", "Artist", &[]),
        ];
    });
}

#[tokio::test]
async fn loads_the_songs_of_a_listed_release_and_records_what_it_proves() {
    let setup = with_import(seeded(album_tracks(), &[])).await;
    release_content(&setup.catalog);
    setup.search(json!({ "mode": "album" })).await;

    let response = setup.get("/groups/alb-1/releases/rg-1/tracks").await;

    assert_eq!(response.status(), 200);
    let reply: TrackListReply = response.json().await.unwrap();
    let states: Vec<SongState> = reply.list.songs.iter().map(|s| s.state).collect();
    assert_eq!(
        states,
        [SongState::Found, SongState::Probable, SongState::NotFound]
    );
    assert_eq!(reply.list.tracks[0].matches.len(), 1);
    assert_eq!(reply.list.tracks[0].matches[0].track_id, "t1");
    assert_eq!(reply.list.edition_id.as_deref(), Some("e1"));
    let saved = setup.saved();
    assert_eq!(reply.revision, saved.revision);
    assert_eq!(saved.revision, 3);
    assert_eq!(saved.groups[0].candidates[0].matched_track_ids, ["t1"]);
    assert_eq!(saved.groups[0].candidates[0].probable_track_ids, ["t2"]);

    let again = setup
        .get("/groups/alb-1/releases/rg-1/tracks?editionId=e1")
        .await;
    assert_eq!(again.status(), 200);
    assert_eq!(setup.saved().revision, 3);
    for path in [
        "/groups/alb-1/releases/unlisted/tracks",
        "/groups/alb-1/releases/rg-1/tracks?editionId=e9",
        "/groups/nope/releases/rg-1/tracks",
    ] {
        assert_eq!(error(setup.get(path).await).await.0, 400, "{path}");
    }
}

#[tokio::test]
async fn import_search_and_select_never_write_to_lidarr() {
    let setup = setup_with(|state| state.source = Arc::new(StubSource(album_tracks()))).await;
    setup
        .state
        .vault
        .store("uid-alice", "token".into(), Duration::from_secs(600));
    release_content(&setup.catalog);
    let imported = send(
        setup.client.clone(),
        Method::POST,
        format!("{}/api/bridge/imports", setup.server.url),
        Some(json!({ "source": "spotify", "playlistId": "pl-1" })),
    )
    .await;
    assert_eq!(imported.status(), 200);

    setup.search(json!({})).await;
    setup
        .changed("/groups/alb-1/select", json!({ "musicbrainzId": "rg-1" }))
        .await;

    assert!(setup.lidarr.seen().is_empty());
}

async fn with_musicbrainz() -> (Setup, FakeMusicBrainz) {
    let (fake, url) = FakeMusicBrainz::start().await;
    let limiter = Arc::new(RateLimiter::with_clock(
        MUSICBRAINZ_INTERVAL,
        Arc::new(FakeClock::default()),
    ));
    let client = MusicBrainzClient::new(&url, "admin@cadence.test", limiter).unwrap();
    let setup = setup_with(|state| state.catalog = Arc::new(client)).await;
    setup.seed(&seeded(album_tracks(), &[]));
    (setup, fake)
}

fn release_group(id: &str, title: &str, kind: &str, date: &str) -> Value {
    json!({
        "id": id,
        "title": title,
        "primary-type": kind,
        "first-release-date": date,
        "artist-credit": [{ "name": "Artist", "artist": { "id": "ar-1", "name": "Artist" } }],
    })
}

#[tokio::test]
async fn artist_search_mode() {
    let (setup, fake) = with_musicbrainz().await;
    fake.then(Reply::json(
        json!({ "artists": [{ "id": "ar-1", "name": "Artist" }] }),
    ));
    fake.then(Reply::json(json!({
        "release-group-count": 2,
        "release-groups": [
            release_group("single", "One", "Single", "1990"),
            release_group("full", "Two", "Album", "2000"),
        ],
    })));

    let import = setup.search(json!({ "mode": "artist" })).await;

    assert_eq!(listed(&import), ["full", "single"]);
    assert_eq!(import.groups[0].selected, None);
    assert_eq!(
        import.groups[0].last_search,
        Some(LastSearch {
            mode: SearchMode::Artist,
            found: 2
        })
    );
    let seen = fake.seen();
    assert_eq!(seen[0].query["query"], "artist:\"Artist\"");
    assert_eq!(seen[1].query["artist"], "ar-1");
}

#[tokio::test]
async fn mbid_search_with_link() {
    let (setup, fake) = with_musicbrainz().await;
    fake.then(Reply::json(json!({
        "release-group": release_group(RG, "Album", "Album", "2000"),
    })));

    let import = setup
        .search(
            json!({ "mode": "mbid", "mbid": format!("https://musicbrainz.org/release/{RELEASE}") }),
        )
        .await;

    assert_eq!(listed(&import), [RG]);
    assert_eq!(import.groups[0].selected.as_deref(), Some(RG));
    assert_eq!(fake.seen()[0].path, format!("/ws/2/release/{RELEASE}"));
}

#[tokio::test]
async fn adds_a_rejected_match_to_groups_and_removes_it_when_accepted_again() {
    let mut import = seeded(mixed_tracks(), &mixed_songs());
    assert_eq!(grouped(&import), [("shared", vec![1])]);
    import.groups[0].candidates = vec![candidate("mb-1")];
    import.groups[0].selected = Some("mb-1".into());
    import.groups[0].skipped = true;
    let setup = with_import(import).await;
    let decide = |position: usize, decision: &'static str| {
        setup.changed(
            "/decisions",
            json!({ "position": position, "decision": decision }),
        )
    };

    decide(0, "rejected").await;
    let rejected = decide(2, "rejected").await;
    assert_eq!(
        grouped(&rejected),
        [("shared", vec![0, 1]), ("own", vec![2])]
    );
    assert_eq!(rejected.matches[0].decision, Some(Decision::Rejected));

    decide(0, "accepted").await;
    let accepted = decide(2, "accepted").await;
    assert_eq!(grouped(&accepted), [("shared", vec![1])]);
    assert_eq!(accepted.groups[0].selected.as_deref(), Some("mb-1"));
    assert!(accepted.groups[0].skipped);
    assert_eq!(listed(&accepted), ["mb-1"]);

    let undecided = setup
        .changed("/decisions", json!({ "position": 0, "decision": null }))
        .await;
    assert_eq!(undecided.matches[0].decision, None);
}

#[tokio::test]
async fn a_decision_keeps_the_skipped_count() {
    let mut import = seeded(mixed_tracks(), &mixed_songs());
    import.skipped_count = 3;
    let setup = with_import(import).await;

    let import = setup
        .changed(
            "/decisions",
            json!({ "position": 0, "decision": "rejected" }),
        )
        .await;

    assert_eq!(import.skipped_count, 3);
    assert_eq!(import.groups[0].tracks.len(), 2);
}

#[tokio::test]
async fn refuses_unusable_decisions() {
    let setup = with_import(seeded(mixed_tracks(), &mixed_songs())).await;
    for body in [
        json!({}),
        json!({ "position": 0 }),
        json!({ "position": "0", "decision": "accepted" }),
        json!({ "position": 0.5, "decision": "accepted" }),
        json!({ "position": -1, "decision": "accepted" }),
        json!({ "position": 0, "decision": "yes" }),
        json!({ "position": 99, "decision": "accepted" }),
        json!({ "position": 3, "decision": "rejected" }),
        json!({ "position": 1, "decision": "accepted" }),
    ] {
        let response = setup.change("/decisions", body.clone()).await;
        assert_eq!(error(response).await.0, 400, "{body}");
    }
    assert_eq!(setup.saved().revision, 1);
}

#[tokio::test]
async fn rematch_finds_new_songs_and_keeps_matches_positions_and_choices() {
    let tracks = ["Alpha", "Beta", "Gamma"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| track(&format!("t{i}"), name, &format!("al-{i}")))
        .collect();
    let songs = vec![song("n-beta", "Beta", 200)];
    let mut import = seeded(tracks, &songs);
    import.groups[1].skipped = true;
    let setup = with_import(import).await;
    let mut songs = songs;
    songs.push(song("n-alpha", "Alpha", 200));
    *setup.library.songs.lock().unwrap() = songs;

    let response = setup.change("/rematch", json!({})).await;

    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["added"], 1);
    let current: Import = serde_json::from_value(body["import"].clone()).unwrap();
    assert_eq!(current, setup.saved());
    let found: Vec<(usize, Option<&str>)> = current
        .matches
        .iter()
        .map(|m| (m.position, m.library.as_ref().map(|s| s.id.as_str())))
        .collect();
    assert_eq!(
        found,
        [(0, Some("n-alpha")), (1, Some("n-beta")), (2, None)]
    );
    let groups: Vec<(&str, bool)> = current
        .groups
        .iter()
        .map(|g| (g.id.as_str(), g.skipped))
        .collect();
    assert_eq!(groups, [("al-2", true)]);
}

fn stocked(lidarr: &FakeLidarr) {
    lidarr.with(|data| {
        data.artists = vec![lidarr_artist(1, "ar-1")];
        data.albums = vec![
            lidarr_album(11, 1, "full", 10, false),
            lidarr_album(12, 1, "some", 4, false),
            lidarr_album(13, 1, "none", 0, false),
            lidarr_album(14, 1, "busy", 0, false),
        ];
        data.queue = vec![queue_item(14)];
    });
}

fn states(checks: &[LidarrCheck]) -> Vec<(&str, LidarrCheckState)> {
    checks
        .iter()
        .map(|c| (c.group_id.as_str(), c.state))
        .collect()
}

#[tokio::test]
async fn check_lidarr_says_what_lidarr_has_and_writes_nothing() {
    let mut entries: Vec<_> = ["full", "some", "none", "busy", "absent"]
        .into_iter()
        .map(|id| (id, Some(owned(id, Some("ar-1")))))
        .collect();
    entries.push(("unknown-artist", Some(owned("x", None))));
    entries.push(("open", None));
    let mut import = chosen(entries);
    import.groups[0].skipped = true;
    let setup = with_import(import).await;
    stocked(&setup.lidarr);

    let checks = setup.checks().await;

    assert_eq!(
        states(&checks),
        [
            ("full", LidarrCheckState::Downloaded),
            ("some", LidarrCheckState::Partial),
            ("none", LidarrCheckState::NotDownloaded),
            ("busy", LidarrCheckState::Downloading),
            ("absent", LidarrCheckState::NotDownloaded),
            ("unknown-artist", LidarrCheckState::Unknown),
        ]
    );
    assert_eq!((checks[1].files, checks[1].total), (Some(4), Some(10)));
    assert!(setup.lidarr.with(|data| data.writes.is_empty()));
    let saved = setup.saved();
    assert!(saved.is_awaiting_library());
    assert_eq!(saved.awaiting_group_ids, ["full", "some", "busy"]);
    setup.checks().await;
    assert_eq!(setup.saved().revision, saved.revision);
}

#[tokio::test]
async fn check_lidarr_reports_one_unreadable_artist_without_failing_the_rest() {
    let import = chosen(vec![
        ("a", Some(owned("x", Some("ar-broken")))),
        ("b", Some(owned("full", Some("ar-1")))),
    ]);
    let setup = with_import(import).await;
    stocked(&setup.lidarr);
    setup
        .lidarr
        .fail("getArtistByMbId", Failure::once(FailureKind::Unknown));

    let checks = setup.checks().await;

    assert_eq!(
        states(&checks),
        [
            ("a", LidarrCheckState::Unknown),
            ("b", LidarrCheckState::Downloaded),
        ]
    );
    assert!(checks[0].message.is_some());
}

#[tokio::test]
async fn check_lidarr_does_not_wait_for_the_library_when_nothing_is_on_its_way() {
    let setup = with_import(chosen(vec![("none", Some(owned("none", Some("ar-1"))))])).await;
    stocked(&setup.lidarr);

    setup.checks().await;

    assert!(!setup.saved().is_awaiting_library());
    assert_eq!(setup.saved().revision, 1);
}

fn several_artists() -> AlbumCandidate {
    AlbumCandidate {
        artist: "Nujabes / fat jon".into(),
        ..candidate("rg-1")
    }
}

fn known_to_lidarr(lidarr: &FakeLidarr, artist_mbid: &str) {
    let mut album = lidarr_album(0, 0, "rg-1", 0, false);
    let mut artist = lidarr_artist(0, artist_mbid);
    artist.artist_name = "Nujabes".into();
    album.artist = Some(artist);
    lidarr.with(|data| data.lookups.insert("rg-1".into(), album));
}

#[tokio::test]
async fn finds_the_owner_lidarr_names_for_a_release_of_several_artists() {
    let setup = setup().await;
    let downloads = setup.state.downloads.as_ref();
    known_to_lidarr(&setup.lidarr, "ar-1");
    assert_eq!(
        find_owner(&several_artists(), downloads).await,
        Ok(Owner::Known {
            mbid: "ar-1".into(),
            name: "Nujabes".into()
        })
    );

    known_to_lidarr(&setup.lidarr, VARIOUS_ARTISTS_MBID);
    let various = find_owner(&several_artists(), downloads).await;
    assert!(matches!(various, Ok(Owner::Blocked(reason)) if reason.contains("Various Artists")));

    setup.lidarr.with(|data| data.lookups.clear());
    let missing = find_owner(&several_artists(), downloads).await;
    assert!(matches!(missing, Ok(Owner::Blocked(reason)) if reason.contains("does not know")));
}

#[tokio::test]
async fn owner_lookup_blocks_on_failure_stops_on_login_error_and_skips_known_artists() {
    let setup = setup().await;
    let downloads = setup.state.downloads.as_ref();
    known_to_lidarr(&setup.lidarr, "ar-1");

    setup
        .lidarr
        .fail("lookupAlbum", Failure::once(FailureKind::Unknown));
    let failed = find_owner(&several_artists(), downloads).await;
    assert!(matches!(failed, Ok(Owner::Blocked(reason)) if reason.contains("could not look up")));

    setup
        .lidarr
        .fail("lookupAlbum", Failure::once(FailureKind::Authentication));
    assert_eq!(
        find_owner(&several_artists(), downloads).await,
        Err(ClientError::Unauthorized)
    );

    let calls = setup.lidarr.seen().len();
    let known = find_owner(&owned("rg-1", Some("ar-1")), downloads).await;
    assert!(matches!(known, Ok(Owner::Known { .. })));
    assert_eq!(setup.lidarr.seen().len(), calls);
}

#[tokio::test]
async fn lidarr_page_never_writes() {
    let setup = with_import(chosen(vec![("a", Some(several_artists())), ("b", None)])).await;
    let path = "/groups/a/lidarr-page";

    assert_eq!(
        setup.page(path).await,
        "https://lidarr.test/add/search?term=lidarr%3Arg-1"
    );
    known_to_lidarr(&setup.lidarr, "ar-1");
    assert_eq!(
        setup.page(path).await,
        "https://lidarr.test/add/search?term=lidarr%3Arg-1"
    );
    setup.lidarr.with(|data| {
        if let Some(album) = data.lookups.get_mut("rg-1") {
            album.id = 7;
        }
    });
    assert_eq!(
        setup.page(&format!("{path}?musicbrainzId=rg-1")).await,
        "https://lidarr.test/album/rg-1"
    );

    for refused in [
        "/groups/b/lidarr-page",
        "/groups/a/lidarr-page?musicbrainzId=unlisted",
        "/groups/nope/lidarr-page",
    ] {
        assert_eq!(error(setup.get(refused).await).await.0, 400, "{refused}");
    }
    assert!(setup.lidarr.with(|data| data.writes.is_empty()));
    assert!(setup.lidarr.seen().iter().all(|seen| seen.method == "GET"));
    assert_eq!(setup.saved().revision, 1);
}
