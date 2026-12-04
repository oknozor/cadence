mod support;

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bridge_core::decisions::match_counts;
use bridge_core::links::{PendingWrite, PlaylistLink};
use bridge_core::model::{
    Decision, Import, LibraryQuery, LibrarySong, SourcePlaylist, SourceTrack, SyncResult,
    SyncStatus,
};
use bridge_core::sync_rules::{CurrentPlaylist, SyncApprovals, SyncMode, SyncPreview};
use bridge_server::BoxFuture;
use bridge_server::app::AppState;
use bridge_server::error::ClientError;
use bridge_server::imports::Run;
use bridge_server::navidrome::{Library, PlaylistEntry};
use bridge_server::spotify::{PlaylistSource, PlaylistTracks, SourceError};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use support::fake_navidrome::FakeNavidrome;
use support::{TestServer, start_app};
use tokio::sync::Semaphore;

const ID: &str = "spotify-sp-list";
const SOURCE: &str = "sp-list";
const ALICE: &str = "alice";
const BOB: &str = "bob";
const TITLES: [&str; 3] = ["Alpha", "Beta", "Gamma"];
const ALL: [&str; 3] = ["n-Alpha", "n-Beta", "n-Gamma"];
const BUSY: &str = "A playlist is being synced. Try again when that has finished.";
const REQUESTING: &str = "Albums are being requested. Try again when that has finished.";

#[derive(Clone, Copy, PartialEq)]
enum Failure {
    NotApplied,
    Lost,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
struct Write {
    method: &'static str,
    user: String,
    target: String,
    song_ids: Vec<String>,
}

type Hook = Arc<dyn Fn(&mut Data) + Send + Sync>;

#[derive(Default)]
struct Data {
    songs: Vec<LibrarySong>,
    playlists: Vec<CurrentPlaylist>,
    writes: Vec<Write>,
    reads: Vec<String>,
    dropped: HashSet<String>,
    write_failure: Option<Failure>,
    read_failure: bool,
    before_write: Option<Hook>,
    hold: Option<Arc<Semaphore>>,
    next_id: u32,
}

impl Data {
    fn add(&mut self, name: &str, owner: &str, song_ids: &[&str]) -> String {
        self.next_id += 1;
        let id = format!("pl-{}", self.next_id);
        self.playlists.push(CurrentPlaylist {
            id: id.clone(),
            name: name.into(),
            owner: owner.into(),
            readonly: false,
            song_ids: strings(song_ids),
        });
        id
    }

    fn check_read(&self) -> Result<(), ClientError> {
        if self.read_failure {
            return Err(ClientError::Unknown("fake unknown".into()));
        }
        Ok(())
    }
}

#[derive(Default)]
struct FakeLibrary {
    data: Mutex<Data>,
}

impl FakeLibrary {
    fn with<T>(&self, change: impl FnOnce(&mut Data) -> T) -> T {
        change(&mut self.data.lock().unwrap())
    }

    fn writes(&self) -> Vec<Write> {
        self.with(|data| data.writes.clone())
    }

    fn songs_of(&self, id: &str) -> Vec<String> {
        self.with(|data| {
            data.playlists
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .song_ids
                .clone()
        })
    }

    async fn write(
        &self,
        method: &'static str,
        user: &str,
        target: &str,
        song_ids: &[String],
    ) -> Result<CurrentPlaylist, ClientError> {
        let hold = self.with(|data| {
            data.writes.push(Write {
                method,
                user: user.into(),
                target: target.into(),
                song_ids: song_ids.to_vec(),
            });
            if let Some(hook) = data.before_write.clone() {
                hook(data);
            }
            data.hold.clone()
        });
        if let Some(hold) = hold {
            hold.acquire().await.unwrap().forget();
        }
        self.with(|data| {
            match data.write_failure {
                Some(Failure::NotApplied) => {
                    return Err(ClientError::NotApplied("fake not applied.".into()));
                }
                Some(Failure::Unknown) => {
                    return Err(ClientError::Unknown("fake unknown.".into()));
                }
                _ => {}
            }
            let id = if method == "create" {
                data.add(target, user, &[])
            } else {
                target.to_string()
            };
            let stored: Vec<String> = song_ids
                .iter()
                .filter(|id| !data.dropped.contains(*id))
                .cloned()
                .collect();
            let playlist = data
                .playlists
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or(ClientError::NotFound)?;
            playlist.song_ids = stored;
            let content = playlist.clone();
            if data.write_failure == Some(Failure::Lost) {
                return Err(ClientError::Unknown("fake lost.".into()));
            }
            Ok(content)
        })
    }
}

impl Library for FakeLibrary {
    fn search<'a>(
        &'a self,
        _user: &'a str,
        q: &'a LibraryQuery,
    ) -> BoxFuture<'a, Result<Vec<LibrarySong>, ClientError>> {
        let found = self.with(|data| {
            data.songs
                .iter()
                .filter(|s| q.text.contains(&s.title))
                .cloned()
                .collect()
        });
        Box::pin(async move { Ok(found) })
    }

    fn get_playlist<'a>(
        &'a self,
        _user: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<CurrentPlaylist>, ClientError>> {
        let found = self.with(|data| {
            data.reads.push(id.into());
            data.check_read()?;
            Ok(data.playlists.iter().find(|p| p.id == id).cloned())
        });
        Box::pin(async move { found })
    }

    fn list_playlists<'a>(
        &'a self,
        _user: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PlaylistEntry>, ClientError>> {
        let found = self.with(|data| {
            data.check_read()?;
            Ok(data
                .playlists
                .iter()
                .map(|p| (p.id.clone(), p.name.clone(), p.owner.clone(), p.readonly))
                .collect())
        });
        Box::pin(async move { found })
    }

    fn create_playlist<'a>(
        &'a self,
        user: &'a str,
        name: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<CurrentPlaylist, ClientError>> {
        Box::pin(self.write("create", user, name, song_ids))
    }

    fn replace_songs<'a>(
        &'a self,
        user: &'a str,
        id: &'a str,
        song_ids: &'a [String],
    ) -> BoxFuture<'a, Result<(), ClientError>> {
        Box::pin(async move { self.write("replace", user, id, song_ids).await.map(drop) })
    }
}

struct FixedSource(Vec<SourceTrack>);

impl PlaylistSource for FixedSource {
    fn playlists<'a>(
        &'a self,
        _token: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SourcePlaylist>, SourceError>> {
        Box::pin(async {
            Ok(vec![SourcePlaylist {
                id: SOURCE.into(),
                name: "List".into(),
                track_count: 1,
                image_url: None,
            }])
        })
    }

    fn tracks<'a>(
        &'a self,
        _token: &'a str,
        _id: &'a str,
    ) -> BoxFuture<'a, Result<PlaylistTracks, SourceError>> {
        let tracks = self.0.clone();
        Box::pin(async move {
            Ok(PlaylistTracks {
                tracks,
                skipped_count: 0,
            })
        })
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn song(title: &str, duration_s: u32) -> LibrarySong {
    LibrarySong {
        id: format!("n-{title}"),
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

fn tracks(titles: &[&str]) -> Vec<SourceTrack> {
    titles
        .iter()
        .enumerate()
        .map(|(position, title)| SourceTrack {
            id: format!("sp-{position}"),
            name: title.to_string(),
            artists: vec!["Artist".into()],
            album: "Album".into(),
            album_id: "sa-1".into(),
            duration_ms: 200000,
            isrc: None,
        })
        .collect()
}

fn session(titles: &[&str]) -> Import {
    Import {
        source_playlist_id: SOURCE.into(),
        name: "List".into(),
        tracks: tracks(titles),
        ..support::import(ID)
    }
}

fn linked(playlist_id: &str, synced: &[&str]) -> PlaylistLink {
    PlaylistLink {
        navidrome_user: ALICE.into(),
        source_playlist_id: SOURCE.into(),
        navidrome_playlist_id: playlist_id.into(),
        last_synced_song_ids: strings(synced),
        pending: None,
    }
}

fn unconfirmed_create() -> PlaylistLink {
    PlaylistLink {
        pending: Some(PendingWrite::Create {
            name: "List".into(),
            song_ids: strings(&ALL),
            known_playlist_ids: strings(&["pl-1"]),
        }),
        ..linked("", &[])
    }
}

fn everything() -> SyncApprovals {
    SyncApprovals {
        shrink: true,
        recreate: true,
        remove_manual: true,
        create_anyway: true,
    }
}

fn uid(name: &str) -> String {
    format!("uid-{name}")
}

struct Setup {
    server: TestServer,
    state: AppState,
    library: Arc<FakeLibrary>,
    client: Client,
}

async fn setup_with(import: Import) -> Setup {
    let library = Arc::new(FakeLibrary::default());
    library.with(|data| data.songs = TITLES.iter().map(|t| song(t, 200)).collect());
    let used = library.clone();
    let (server, state) = start_app(|_| {}, |state| state.library = used).await;
    let setup = Setup {
        server,
        state,
        library,
        client: Client::new(),
    };
    setup.seed(ALICE, &import);
    setup
}

async fn setup() -> Setup {
    setup_with(session(&TITLES)).await
}

async fn with_link(link: PlaylistLink) -> Setup {
    setup_with(Import {
        link: Some(link),
        ..session(&TITLES)
    })
    .await
}

async fn existing(current: &[&str], synced: &[&str]) -> Setup {
    let setup = with_link(linked("pl-1", synced)).await;
    setup.library.with(|data| data.add("List", ALICE, current));
    setup
}

async fn either(create: bool) -> Setup {
    if create {
        setup().await
    } else {
        existing(&["n-Alpha"], &["n-Alpha"]).await
    }
}

async fn error(response: Response) -> (u16, String) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap();
    (status, body["error"].as_str().unwrap().to_string())
}

impl Setup {
    fn seed(&self, name: &str, import: &Import) {
        self.state
            .store
            .save_import(&uid(name), &import.id, import, None)
            .unwrap();
    }

    fn saved_for(&self, name: &str) -> Import {
        self.state
            .store
            .load_import(&uid(name), ID)
            .unwrap()
            .unwrap()
            .value
    }

    fn saved(&self) -> Import {
        self.saved_for(ALICE)
    }

    fn link(&self) -> PlaylistLink {
        self.saved().link.unwrap()
    }

    fn folder(&self) -> PathBuf {
        self.server
            .data
            .path()
            .join("users")
            .join(uid(ALICE))
            .join("imports")
    }

    fn allow_saving(&self, allowed: bool) {
        let mode = if allowed { 0o700 } else { 0o500 };
        fs::set_permissions(self.folder(), fs::Permissions::from_mode(mode)).unwrap();
    }

    async fn send(&self, name: &str, method: Method, path: &str, body: Option<Value>) -> Response {
        let url = format!("{}/api/bridge/imports{path}", self.server.url);
        let request = self
            .client
            .request(method, url)
            .header("x-authentik-uid", uid(name))
            .header("x-authentik-username", name);
        let request = match body {
            Some(body) => request.json(&body),
            None => request,
        };
        request.send().await.unwrap()
    }

    async fn post_as(&self, name: &str, path: &str, body: Value) -> Response {
        self.send(name, Method::POST, &format!("/{ID}{path}"), Some(body))
            .await
    }

    async fn post(&self, path: &str, body: Value) -> Response {
        self.post_as(ALICE, path, body).await
    }

    async fn preview_response(&self, name: &str) -> Response {
        self.send(name, Method::POST, &format!("/{ID}/sync-preview"), None)
            .await
    }

    async fn preview_as(&self, name: &str) -> SyncPreview {
        let response = self.preview_response(name).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn preview(&self) -> SyncPreview {
        self.preview_as(ALICE).await
    }

    async fn sync_as(&self, name: &str, approvals: SyncApprovals) -> Response {
        let preview = self.preview_as(name).await;
        self.post_as(
            name,
            "/sync",
            json!({ "previewId": preview.preview_id, "approvals": approvals }),
        )
        .await
    }

    async fn sync_with(&self, approvals: SyncApprovals) -> Response {
        self.sync_as(ALICE, approvals).await
    }

    async fn sync(&self) -> Response {
        self.sync_with(SyncApprovals::default()).await
    }

    async fn synced_with(&self, approvals: SyncApprovals) -> SyncResult {
        let response = self.sync_with(approvals).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn synced(&self) -> SyncResult {
        self.synced_with(SyncApprovals::default()).await
    }
}

#[tokio::test]
async fn preview_describes_a_new_playlist_saves_matches_and_writes_nothing() {
    let setup = setup().await;

    let preview = setup.preview().await;

    assert_eq!(preview.mode, SyncMode::Create);
    assert_eq!(preview.name, "List");
    assert_eq!(preview.add, strings(&ALL));
    assert_eq!(preview.required, SyncApprovals::default());
    assert_eq!(preview.preview_id.len(), 64);
    assert!(setup.library.writes().is_empty());
    assert_eq!(setup.saved().matches.len(), 3);
    assert_eq!(setup.saved().link, None);
}

#[tokio::test]
async fn preview_fails_when_the_playlist_cannot_be_read() {
    let setup = existing(&ALL, &ALL).await;
    setup.library.with(|data| data.read_failure = true);

    let (status, message) = error(setup.preview_response(ALICE).await).await;

    assert_eq!(status, 502);
    assert!(message.contains("fake unknown"));
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn blocked_playlists_are_never_written() {
    for (readonly, owner, reason) in [
        (false, "someone", "another Navidrome user"),
        (true, ALICE, "read-only"),
    ] {
        let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
        setup.library.with(|data| {
            data.playlists[0].owner = owner.into();
            data.playlists[0].readonly = readonly;
        });

        assert!(setup.preview().await.blocked.unwrap().contains(reason));
        let (status, message) = error(setup.sync_with(everything()).await).await;

        assert_eq!(status, 409);
        assert!(message.contains(reason));
        assert!(setup.library.writes().is_empty());
    }
}

#[tokio::test]
async fn an_empty_playlist_is_never_written() {
    for create in [true, false] {
        let setup = either(create).await;
        setup.library.with(|data| data.songs.clear());

        let (status, message) = error(setup.sync_with(everything()).await).await;

        assert_eq!(status, 409);
        assert!(message.contains("Refusing to sync an empty playlist"));
        assert!(setup.library.writes().is_empty());
    }
}

#[tokio::test]
async fn recreate_is_needed_for_a_playlist_that_no_longer_exists() {
    let setup = with_link(linked("gone", &ALL)).await;

    assert!(setup.preview().await.required.recreate);
    assert_eq!(setup.sync().await.status(), 409);
    assert!(setup.library.writes().is_empty());
    let result = setup
        .synced_with(SyncApprovals {
            recreate: true,
            ..SyncApprovals::default()
        })
        .await;

    assert_eq!(result.playlist_id, "pl-1");
    assert_eq!(setup.link().navidrome_playlist_id, "pl-1");
}

#[tokio::test]
async fn an_unconfirmed_recreation_needs_both_approvals() {
    let setup = with_link(linked("gone", &ALL)).await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Unknown));
    let recreate = SyncApprovals {
        recreate: true,
        ..SyncApprovals::default()
    };
    assert_eq!(setup.sync_with(recreate.clone()).await.status(), 502);

    let preview = setup.preview().await;

    assert!(preview.required.recreate);
    assert!(preview.required.create_anyway);
    assert_eq!(setup.sync_with(recreate).await.status(), 409);
    assert_eq!(setup.library.writes().len(), 1);
}

#[tokio::test]
async fn shrink_needs_its_approval() {
    let current = ["n-Alpha", "n-Beta", "n-Gamma", "n-Alpha", "n-Beta"];
    let setup = existing(&current, &current).await;
    let other = SyncApprovals {
        remove_manual: true,
        ..SyncApprovals::default()
    };

    assert_eq!(setup.sync_with(other).await.status(), 409);
    assert!(setup.library.writes().is_empty());
    setup
        .synced_with(SyncApprovals {
            shrink: true,
            ..SyncApprovals::default()
        })
        .await;

    assert_eq!(setup.library.songs_of("pl-1"), strings(&ALL));
}

#[tokio::test]
async fn songs_added_by_hand_need_their_approval() {
    let setup = existing(&["n-Alpha", "n-hand", "n-Alpha"], &["n-Alpha"]).await;

    let (status, message) = error(setup.sync().await).await;
    assert_eq!(status, 409);
    assert!(message.contains("removeManual"));
    assert!(setup.library.writes().is_empty());
    setup
        .synced_with(SyncApprovals {
            remove_manual: true,
            ..SyncApprovals::default()
        })
        .await;

    assert_eq!(setup.library.songs_of("pl-1"), strings(&ALL));
}

#[tokio::test]
async fn the_songs_of_the_last_sync_are_remembered() {
    let setup = setup().await;
    setup.synced().await;
    setup
        .library
        .with(|data| data.playlists[0].song_ids.push("n-hand".into()));

    assert_eq!(setup.preview().await.manual, strings(&["n-hand"]));
}

#[tokio::test]
async fn an_old_preview_writes_nothing_and_returns_the_new_one() {
    let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
    let old = setup.preview().await;
    setup
        .library
        .with(|data| data.playlists[0].song_ids = strings(&["n-Beta"]));

    let response = setup
        .post("/sync", json!({ "previewId": old.preview_id }))
        .await;

    assert_eq!(response.status(), 409);
    let body: Value = response.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("preview changed"));
    let new: SyncPreview = serde_json::from_value(body["preview"].clone()).unwrap();
    assert_ne!(new.preview_id, old.preview_id);
    assert_eq!(new.preview_id.len(), 64);
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn a_sync_request_that_is_not_understood_is_refused() {
    let setup = setup().await;

    for body in [
        json!({}),
        json!({ "previewId": 1 }),
        json!({ "previewId": "" }),
        json!({ "previewId": "x", "approvals": [] }),
        json!({ "previewId": "x", "approvals": { "shrink": "yes" } }),
    ] {
        let response = setup.post("/sync", body.clone()).await;
        assert_eq!(response.status(), 400, "{body}");
    }
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn source_order_and_duplicates_are_kept() {
    let setup = setup_with(session(&["Gamma", "Alpha", "Gamma", "Beta"])).await;

    let result = setup.synced().await;

    assert_eq!(result.status, SyncStatus::Synced);
    assert_eq!(result.name, "List");
    assert_eq!(result.total_tracks, 4);
    assert_eq!(result.matched_tracks, 4);
    assert_eq!(
        setup.library.songs_of("pl-1"),
        strings(&["n-Gamma", "n-Alpha", "n-Gamma", "n-Beta"])
    );
}

#[tokio::test]
async fn an_equal_playlist_is_not_written() {
    let setup = existing(&ALL, &ALL).await;

    let result = setup.synced().await;

    assert_eq!(result.status, SyncStatus::Unchanged);
    assert_eq!(result.playlist_id, "pl-1");
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn a_playlist_is_replaced_once_in_place_with_a_save_before_and_after() {
    let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
    let seen = Arc::new(Mutex::new(None));
    let (state, kept) = (setup.state.clone(), seen.clone());
    setup.library.with(|data| {
        data.before_write = Some(Arc::new(move |_| {
            let stored = state.store.load_import(&uid(ALICE), ID).unwrap().unwrap();
            *kept.lock().unwrap() = stored.value.link;
        }));
    });

    setup.synced().await;

    assert_eq!(
        setup.library.writes(),
        [Write {
            method: "replace",
            user: ALICE.into(),
            target: "pl-1".into(),
            song_ids: strings(&ALL),
        }]
    );
    let before = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        before.pending,
        Some(PendingWrite::Update {
            playlist_id: "pl-1".into(),
            song_ids: strings(&ALL),
        })
    );
    assert_eq!(setup.link(), linked("pl-1", &ALL));
}

#[tokio::test]
async fn nothing_is_written_when_the_first_save_fails() {
    for create in [true, false] {
        let setup = either(create).await;
        let preview = setup.preview().await;
        let before = setup.saved();
        setup.allow_saving(false);

        let response = setup
            .post("/sync", json!({ "previewId": preview.preview_id }))
            .await;
        let (status, message) = error(response).await;
        setup.allow_saving(true);

        assert_eq!(status, 500);
        assert!(message.contains("Nothing was written"));
        assert!(setup.library.writes().is_empty());
        assert_eq!(setup.saved(), before);
    }
}

#[tokio::test]
async fn songs_navidrome_dropped_are_reported_and_what_was_stored_is_saved() {
    for create in [true, false] {
        let setup = either(create).await;
        setup
            .library
            .with(|data| data.dropped.insert("n-Beta".into()));

        let result = setup.synced().await;

        assert_eq!(result.dropped, strings(&["n-Beta"]));
        assert!(result.warnings[0].contains("Beta"));
        assert_eq!(result.matched_tracks, 2);
        assert_eq!(
            setup.link().last_synced_song_ids,
            strings(&["n-Alpha", "n-Gamma"])
        );
    }
}

#[tokio::test]
async fn a_refused_write_clears_the_pending_write() {
    for create in [true, false] {
        let setup = either(create).await;
        setup
            .library
            .with(|data| data.write_failure = Some(Failure::NotApplied));
        let before = setup.saved().link;

        let (status, message) = error(setup.sync().await).await;

        assert_eq!(status, 502);
        assert!(message.contains("Nothing was changed"));
        assert_eq!(setup.library.writes().len(), 1);
        assert_eq!(setup.saved().link, before);
    }
}

#[tokio::test]
async fn a_lost_update_answer_is_accepted_when_the_playlist_is_equal() {
    let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Lost));

    let result = setup.synced().await;

    assert_eq!(result.status, SyncStatus::Synced);
    assert_eq!(setup.library.writes().len(), 1);
    assert_eq!(setup.link().pending, None);
}

#[tokio::test]
async fn an_unknown_update_is_not_confirmed_and_never_sent_again() {
    let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Unknown));

    let (status, message) = error(setup.sync().await).await;

    assert_eq!(status, 502);
    assert!(message.contains("not confirmed"));
    assert_eq!(setup.library.writes().len(), 1);
    assert_eq!(setup.link().last_synced_song_ids, strings(&["n-Alpha"]));
    assert!(matches!(
        setup.link().pending,
        Some(PendingWrite::Update { .. })
    ));

    setup
        .library
        .with(|data| data.playlists[0].song_ids = strings(&ALL));
    setup.preview().await;

    assert_eq!(setup.link(), linked("pl-1", &ALL));
}

#[tokio::test]
async fn an_update_that_cannot_be_read_back_is_not_confirmed() {
    let setup = existing(&["n-Alpha"], &["n-Alpha"]).await;
    setup.library.with(|data| {
        data.before_write = Some(Arc::new(|data| data.read_failure = true));
    });

    let (status, message) = error(setup.sync().await).await;

    assert_eq!(status, 502);
    assert!(message.contains("not confirmed"));
    assert_eq!(setup.library.writes().len(), 1);
}

#[tokio::test]
async fn a_playlist_with_the_same_name_is_never_taken_over() {
    let setup = setup().await;
    setup.library.with(|data| data.add("List", ALICE, &ALL));
    assert_eq!(setup.preview().await.name, "List (Playlist Bridge)");
    setup
        .library
        .with(|data| data.add("List (Playlist Bridge)", ALICE, &ALL));

    let result = setup.synced().await;

    assert_eq!(result.name, "List (Playlist Bridge 2)");
    assert_eq!(result.playlist_id, "pl-3");
    let methods: Vec<_> = setup.library.writes().iter().map(|w| w.method).collect();
    assert_eq!(methods, ["create"]);
}

#[tokio::test]
async fn a_new_playlist_id_is_saved_at_once() {
    let setup = setup().await;
    let seen = Arc::new(Mutex::new(None));
    let (state, kept) = (setup.state.clone(), seen.clone());
    setup.library.with(|data| {
        data.before_write = Some(Arc::new(move |_| {
            let stored = state.store.load_import(&uid(ALICE), ID).unwrap().unwrap();
            *kept.lock().unwrap() = stored.value.link;
        }));
    });

    setup.synced().await;

    let before = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        before.pending,
        Some(PendingWrite::Create {
            name: "List".into(),
            song_ids: strings(&ALL),
            known_playlist_ids: Vec::new(),
        })
    );
    assert_eq!(setup.link(), linked("pl-1", &ALL));
}

#[tokio::test]
async fn a_new_playlist_id_is_reported_and_recovered_when_saving_it_fails() {
    let setup = setup().await;
    let folder = setup.folder();
    setup.library.with(|data| {
        data.before_write = Some(Arc::new(move |_| {
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
        }));
    });

    let (status, message) = error(setup.sync().await).await;
    setup.allow_saving(true);

    assert_eq!(status, 500);
    assert!(message.contains("pl-1"));
    assert_eq!(setup.preview().await.mode, SyncMode::Update);
    assert_eq!(setup.link(), linked("pl-1", &ALL));
    assert_eq!(setup.library.writes().len(), 1);
}

#[tokio::test]
async fn the_one_new_playlist_is_adopted_after_a_lost_answer() {
    let setup = setup().await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Lost));

    let result = setup.synced().await;

    assert_eq!(result.status, SyncStatus::Synced);
    assert_eq!(result.playlist_id, "pl-1");
    assert_eq!(setup.library.writes().len(), 1);
    assert_eq!(setup.link(), linked("pl-1", &ALL));
}

#[tokio::test]
async fn another_create_needs_create_anyway_after_an_unknown_result() {
    let setup = setup().await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Unknown));
    let (status, message) = error(setup.sync().await).await;
    assert_eq!(status, 502);
    assert!(message.contains("not confirmed"));
    setup.library.with(|data| data.write_failure = None);

    assert_eq!(
        setup.preview().await.required,
        SyncApprovals {
            create_anyway: true,
            ..SyncApprovals::default()
        }
    );
    assert_eq!(setup.sync().await.status(), 409);
    assert_eq!(setup.library.writes().len(), 1);
    setup
        .synced_with(SyncApprovals {
            create_anyway: true,
            ..SyncApprovals::default()
        })
        .await;

    assert_eq!(setup.library.writes().len(), 2);
    assert_eq!(setup.link().pending, None);
}

#[tokio::test]
async fn the_unconfirmed_create_is_kept_when_the_next_one_is_refused() {
    let setup = setup().await;
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::Unknown));
    assert_eq!(setup.sync().await.status(), 502);
    setup
        .library
        .with(|data| data.write_failure = Some(Failure::NotApplied));

    let (_, message) = error(setup.sync_with(everything()).await).await;

    assert!(message.contains("Nothing was changed"));
    assert!(matches!(
        setup.link().pending,
        Some(PendingWrite::Create { .. })
    ));
}

#[tokio::test]
async fn a_saved_unconfirmed_create_is_adopted() {
    let setup = with_link(unconfirmed_create()).await;
    setup.library.with(|data| {
        data.add("List", ALICE, &ALL);
        data.add("List", ALICE, &ALL);
        data.add("List", ALICE, &["n-Alpha"]);
        data.add("List", "someone", &ALL);
        data.add("Other", ALICE, &ALL);
    });

    let preview = setup.preview().await;

    assert_eq!(preview.mode, SyncMode::Update);
    assert_eq!(setup.link(), linked("pl-2", &ALL));
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn nothing_is_adopted_without_exactly_one_candidate() {
    for candidates in [0, 2] {
        let setup = with_link(unconfirmed_create()).await;
        setup.library.with(|data| {
            for _ in 0..=candidates {
                data.add("List", ALICE, &ALL);
            }
        });

        let preview = setup.preview().await;

        assert_eq!(preview.mode, SyncMode::Create);
        assert!(preview.required.create_anyway);
        assert_eq!(setup.link(), unconfirmed_create());
        assert!(setup.library.writes().is_empty());
    }
}

#[tokio::test]
async fn a_playlist_linked_by_another_import_is_not_adopted() {
    let setup = with_link(unconfirmed_create()).await;
    setup.library.with(|data| {
        data.add("List", ALICE, &ALL);
        data.add("List", ALICE, &ALL);
    });
    setup.seed(
        ALICE,
        &Import {
            id: "spotify-other".into(),
            source_playlist_id: "other".into(),
            link: Some(PlaylistLink {
                source_playlist_id: "other".into(),
                ..linked("pl-2", &ALL)
            }),
            ..session(&TITLES)
        },
    );

    assert_eq!(setup.preview().await.mode, SyncMode::Create);
    assert_eq!(setup.link(), unconfirmed_create());
}

#[tokio::test]
async fn the_playlist_is_kept_through_a_new_import_and_a_restart() {
    let first = setup().await;
    assert_eq!(first.synced().await.playlist_id, "pl-1");
    first
        .state
        .vault
        .store(&uid(ALICE), "token".into(), Duration::from_secs(600));
    let mut state = first.state.clone();
    state.source = Arc::new(FixedSource(tracks(&["Alpha"])));
    let data = first.server.data.path().display().to_string();
    let used = state.source.clone();
    let vault = state.vault.clone();
    let library = first.library.clone();
    let (server, state) = start_app(
        |vars| {
            vars.insert("BRIDGE_DATA_DIR".into(), data);
        },
        |state| {
            state.source = used;
            state.vault = vault;
            state.library = library;
        },
    )
    .await;
    let restarted = Setup {
        server,
        state,
        library: first.library.clone(),
        client: Client::new(),
    };

    let imported = restarted
        .send(
            ALICE,
            Method::POST,
            "",
            Some(json!({ "source": "spotify", "playlistId": SOURCE })),
        )
        .await;
    assert_eq!(imported.status(), 200);
    let preview = restarted.preview().await;

    assert_eq!(preview.mode, SyncMode::Update);
    assert_eq!(restarted.link().navidrome_playlist_id, "pl-1");
    assert_eq!(restarted.library.writes().len(), 1);
}

#[tokio::test]
async fn link_of_one_user_never_used_for_another() {
    for link in [
        PlaylistLink {
            navidrome_user: "someone".into(),
            ..linked("pl-1", &ALL)
        },
        PlaylistLink {
            source_playlist_id: "other-list".into(),
            ..linked("pl-1", &ALL)
        },
    ] {
        let setup = with_link(link).await;
        setup
            .library
            .with(|data| data.add("List", "someone", &["n-Alpha"]));

        let preview = setup.preview().await;
        assert_eq!(preview.mode, SyncMode::Create);
        assert_eq!(preview.name, "List (Playlist Bridge)");
        assert_eq!(preview.required, SyncApprovals::default());
        let result = setup.synced().await;

        assert_eq!(result.playlist_id, "pl-2");
        assert_eq!(setup.library.songs_of("pl-1"), strings(&["n-Alpha"]));
        assert!(
            !setup
                .library
                .with(|data| data.reads.contains(&"pl-1".into()))
        );
        assert_eq!(setup.link().navidrome_user, ALICE);
        assert_eq!(setup.link().source_playlist_id, SOURCE);
    }
}

#[tokio::test]
async fn sync_writes_only_as_requesting_user() {
    let (navidrome, url) = FakeNavidrome::start().await;
    let (server, state) = start_app(
        |vars| {
            vars.insert("NAVIDROME_URL".into(), url.to_string());
        },
        |_| {},
    )
    .await;
    let setup = Setup {
        server,
        state,
        library: Arc::default(),
        client: Client::new(),
    };
    let import = Import {
        tracks: vec![SourceTrack {
            name: "Imagine".into(),
            artists: vec!["John Lennon".into()],
            album: "Imagine".into(),
            duration_ms: 183000,
            ..tracks(&["Imagine"]).remove(0)
        }],
        ..session(&[])
    };
    setup.seed(ALICE, &import);
    setup.seed(BOB, &import);

    for user in [ALICE, BOB] {
        let from = navidrome.seen().len();

        let response = setup.sync_as(user, SyncApprovals::default()).await;

        assert_eq!(response.status(), 200);
        let seen = navidrome.seen().split_off(from);
        assert!(seen.iter().any(|s| s.uri.ends_with("createPlaylist")));
        for request in &seen {
            assert_eq!(request.value("u"), Some(user));
            assert_eq!(request.header("x-authentik-username"), Some(user));
            assert!(!request.uri.contains("deletePlaylist"));
        }
    }
    let alice = setup.saved_for(ALICE).link.unwrap();
    let bob = setup.saved_for(BOB).link.unwrap();
    assert_eq!(alice.navidrome_user, ALICE);
    assert_eq!(bob.navidrome_user, BOB);
    assert_ne!(alice.navidrome_playlist_id, bob.navidrome_playlist_id);
}

#[tokio::test]
async fn changes_runs_and_other_syncs_are_refused_while_syncing() {
    let setup = with_link(linked("gone", &ALL)).await;
    let preview = setup.preview().await;
    let hold = Arc::new(Semaphore::new(0));
    setup.library.with(|data| data.hold = Some(hold.clone()));
    let body = json!({ "previewId": preview.preview_id, "approvals": { "recreate": true } });
    let running = setup.post("/sync", body);
    let refused = async {
        for _ in 0..500 {
            if !setup.library.writes().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(setup.library.writes().len(), 1);
        let revision = setup.saved().revision;
        let import = json!({ "source": "spotify", "playlistId": SOURCE });
        let answers = [
            setup.post("/sync", json!({ "previewId": "x" })).await,
            setup.preview_response(ALICE).await,
            setup.send(ALICE, Method::POST, "", Some(import)).await,
            setup
                .post(
                    "/decisions",
                    json!({ "position": 0, "decision": "accepted", "expectedRevision": revision }),
                )
                .await,
            setup
                .post("/groups/a/search", json!({ "expectedRevision": revision }))
                .await,
            setup
                .post(
                    "/groups/a/select",
                    json!({ "musicbrainzId": null, "expectedRevision": revision }),
                )
                .await,
            setup
                .post(
                    "/groups/a/skip",
                    json!({ "skipped": true, "expectedRevision": revision }),
                )
                .await,
            setup
                .post("/rematch", json!({ "expectedRevision": revision }))
                .await,
            setup.post("/confirm", json!({ "planId": "x" })).await,
            setup.post("/resume", json!({})).await,
            setup
                .post("/retry-search", json!({ "musicbrainzId": "rg-1" }))
                .await,
            setup
                .send(ALICE, Method::DELETE, &format!("/{ID}"), None)
                .await,
        ];
        for answer in answers {
            assert_eq!(error(answer).await, (409, BUSY.to_string()));
        }
        let status: Value = setup
            .send(ALICE, Method::GET, &format!("/{ID}/requests"), None)
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(status["running"], false);
        hold.add_permits(1);
    };

    let (response, ()) = tokio::join!(running, refused);

    assert_eq!(response.status(), 200);
    assert_eq!(setup.state.activity.running(&uid(ALICE), ID), None);
    assert_eq!(setup.library.writes().len(), 1);
}

#[tokio::test]
async fn preview_and_sync_are_refused_during_a_request_run() {
    let setup = setup().await;
    let _guard = setup
        .state
        .activity
        .start(&uid(ALICE), ID, Run::Requests)
        .unwrap();

    let expected = (409, REQUESTING.to_string());
    assert_eq!(error(setup.preview_response(ALICE).await).await, expected);
    let sync = setup.post("/sync", json!({ "previewId": "x" })).await;
    assert_eq!(error(sync).await, expected);
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn nothing_is_written_without_a_sync() {
    let setup = setup().await;

    setup.preview().await;
    let status = setup
        .send(ALICE, Method::GET, &format!("/{ID}/requests"), None)
        .await;

    assert_eq!(status.status(), 200);
    assert!(setup.library.writes().is_empty());
}

#[tokio::test]
async fn only_certain_and_accepted_matches_are_written() {
    let setup = setup_with(session(&["Alpha", "Beta", "Gamma", "Delta"])).await;
    setup.library.with(|data| {
        data.songs = vec![song("Alpha", 300), song("Gamma", 300), song("Delta", 200)];
    });

    let preview = setup.preview().await;
    assert_eq!(preview.undecided, [0, 2]);
    assert_eq!(preview.missing, [1]);
    let first = setup.synced().await;
    assert_eq!(first.missing, [1, 0, 2]);
    for (position, decision) in [(0, "accepted"), (2, "rejected")] {
        let revision = setup.saved().revision;
        let body =
            json!({ "position": position, "decision": decision, "expectedRevision": revision });
        assert_eq!(setup.post("/decisions", body).await.status(), 200);
    }
    let second = setup.synced().await;

    assert_eq!(second.playlist_id, first.playlist_id);
    let written: Vec<_> = setup
        .library
        .writes()
        .into_iter()
        .map(|w| (w.method, w.song_ids))
        .collect();
    assert_eq!(
        written,
        [
            ("create", strings(&["n-Delta"])),
            ("replace", strings(&["n-Alpha", "n-Delta"])),
        ]
    );
    assert_eq!(setup.library.with(|data| data.playlists.len()), 1);
}

#[tokio::test]
async fn a_decision_is_kept_by_a_preview_only_for_the_same_song() {
    let setup = setup_with(session(&["Alpha", "Gamma"])).await;
    setup
        .library
        .with(|data| data.songs = vec![song("Alpha", 300), song("Gamma", 300)]);
    setup.preview().await;
    for (position, decision) in [(0, "accepted"), (1, "rejected")] {
        let revision = setup.saved().revision;
        let body =
            json!({ "position": position, "decision": decision, "expectedRevision": revision });
        assert_eq!(setup.post("/decisions", body).await.status(), 200);
    }
    setup
        .library
        .with(|data| data.songs[0].id = "n-Alpha-new".into());

    setup.preview().await;

    let saved = setup.saved();
    assert_eq!(saved.matches[0].decision, None);
    assert_eq!(saved.matches[1].decision, Some(Decision::Rejected));
    assert!(!saved.matches.iter().any(match_counts));
    let grouped: Vec<_> = saved
        .groups
        .iter()
        .flat_map(|g| g.tracks.iter().map(|t| t.position))
        .collect();
    assert_eq!(grouped, [1]);
}
