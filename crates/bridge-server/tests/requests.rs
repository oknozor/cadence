mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bridge_core::candidates::{AlbumCandidate, VARIOUS_ARTISTS_MBID};
use bridge_core::groups::AlbumGroup;
use bridge_core::lidarr_state::LidarrAlbumStats;
use bridge_core::model::{
    AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Approvals, Confidence, ConfirmSummary,
    Decision, Import, LibrarySong, LidarrOptionIds, PlanAction, ProfileSource, RequestsReply,
    SourceTrack, TrackMatch,
};
use bridge_server::BoxFuture;
use bridge_server::app::AppState;
use bridge_server::rate_limit::Clock;
use bridge_server::requests::{Journal, recover_interrupted, run_requests};
use reqwest::{Client, Method, Response};
use serde_json::{Value, json};
use support::fake_lidarr::{
    Failure, FailureKind, FakeLidarr, lidarr_album, lidarr_artist, metadata_profile, queue_item,
};
use support::{TestServer, start_app};

const ID: &str = "spotify-pl-1";
const ALICE: &str = "alice";
const BOB: &str = "bob";
const BUSY: &str = "Albums are being requested. Try again when that has finished.";
const START: u64 = 1_777_593_600;

#[derive(Default)]
struct TestClock {
    passed: Mutex<Duration>,
    waits: Mutex<Vec<Duration>>,
}

impl TestClock {
    fn advance(&self, duration: Duration) {
        *self.passed.lock().unwrap() += duration;
    }

    fn waits(&self) -> Vec<Duration> {
        self.waits.lock().unwrap().clone()
    }
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.passed.lock().unwrap()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
        self.waits.lock().unwrap().push(duration);
        self.advance(duration);
        Box::pin(std::future::ready(()))
    }

    fn time(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(START) + self.now()
    }
}

fn candidate(id: &str, artist: &str) -> AlbumCandidate {
    AlbumCandidate {
        musicbrainz_id: id.into(),
        name: format!("Album {id}"),
        artist: format!("Artist {artist}"),
        artist_mb_id: Some(artist.into()),
        primary_type: Some("Album".into()),
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }
}

fn group(id: &str, chosen: Option<AlbumCandidate>) -> AlbumGroup {
    AlbumGroup {
        id: id.into(),
        album_name: format!("Group {id}"),
        artist_name: "Artist".into(),
        tracks: Vec::new(),
        selected: chosen.as_ref().map(|c| c.musicbrainz_id.clone()),
        candidates: chosen.into_iter().collect(),
        skipped: false,
        last_search: None,
    }
}

fn session(groups: Vec<AlbumGroup>) -> Import {
    Import {
        groups,
        ..support::import(ID)
    }
}

fn one() -> Import {
    session(vec![group("a", Some(candidate("rg-1", "ar-1")))])
}

fn two() -> Import {
    session(vec![
        group("a", Some(candidate("rg-1", "ar-1"))),
        group("b", Some(candidate("rg-2", "ar-1"))),
    ])
}

fn shared() -> Import {
    let several = AlbumCandidate {
        artist: "Nujabes / fat jon".into(),
        artist_mb_id: None,
        ..candidate("rg-1", "ar-1")
    };
    session(vec![group("a", Some(several))])
}

fn existing(lidarr: &FakeLidarr, monitored_artist: bool, monitored_album: bool) {
    lidarr.with(|data| {
        let mut artist = lidarr_artist(1, "ar-1");
        artist.monitored = monitored_artist;
        data.artists = vec![artist];
        data.albums = vec![
            lidarr_album(11, 1, "rg-1", 0, monitored_album),
            lidarr_album(12, 1, "rg-2", 0, false),
            lidarr_album(13, 1, "other", 0, false),
        ];
    });
}

fn populated(lidarr: &FakeLidarr) {
    lidarr.with(|data| {
        let mut artist = lidarr_artist(1, "ar-1");
        artist.monitored = false;
        data.artists = vec![artist];
        data.albums = vec![
            lidarr_album(11, 1, "done", 10, false),
            lidarr_album(12, 1, "queued", 0, false),
            lidarr_album(13, 1, "partial", 4, true),
        ];
        data.queue = vec![queue_item(12)];
    });
}

fn four() -> Import {
    session(vec![
        group("a", Some(candidate("done", "ar-1"))),
        group("b", Some(candidate("queued", "ar-1"))),
        group("c", Some(candidate("partial", "ar-1"))),
        group("d", Some(candidate("new", "ar-2"))),
    ])
}

struct Setup {
    server: TestServer,
    state: AppState,
    lidarr: FakeLidarr,
    clock: Arc<TestClock>,
    client: Client,
}

async fn setup(import: Import) -> Setup {
    let (lidarr, lidarr_url) = FakeLidarr::start().await;
    let clock = Arc::new(TestClock::default());
    let used = clock.clone();
    let (server, state) = start_app(
        |vars| {
            vars.insert("LIDARR_URL".into(), lidarr_url.to_string());
            vars.insert("LIDARR_METADATA_PROFILE".into(), "Chosen".into());
        },
        |state| state.clock = used,
    )
    .await;
    let setup = Setup {
        server,
        state,
        lidarr,
        clock,
        client: Client::new(),
    };
    setup.seed(ALICE, &import);
    setup
}

fn uid(name: &str) -> String {
    format!("uid-{name}")
}

impl Setup {
    fn seed(&self, name: &str, import: &Import) {
        self.state
            .store
            .save_import(&uid(name), ID, import, None)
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

    fn edit(&self, change: impl FnOnce(&mut Import)) {
        let mut import = self.saved();
        change(&mut import);
        self.state
            .store
            .save_import(&uid(ALICE), ID, &import, Some(import.revision))
            .unwrap();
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

    async fn summary_as(&self, name: &str) -> ConfirmSummary {
        let response = self.post_as(name, "/confirm-summary", json!({})).await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn summary(&self) -> ConfirmSummary {
        self.summary_as(ALICE).await
    }

    async fn status_as(&self, name: &str) -> RequestsReply {
        let response = self
            .send(name, Method::GET, &format!("/{ID}/requests"), None)
            .await;
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn status(&self) -> RequestsReply {
        self.status_as(ALICE).await
    }

    async fn idle_as(&self, name: &str) {
        for _ in 0..500 {
            if self.state.activity.running(&uid(name), ID).is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the run did not finish");
    }

    async fn idle(&self) {
        self.idle_as(ALICE).await;
    }

    async fn accepted(&self, name: &str, path: &str, body: Value) -> RequestsReply {
        let response = self.post_as(name, path, body).await;
        assert_eq!(response.status(), 202, "{path}");
        response.json().await.unwrap()
    }

    async fn confirm_as(&self, name: &str, approvals: Value) {
        let plan = self.summary_as(name).await.plan_id;
        self.accepted(
            name,
            "/confirm",
            json!({ "planId": plan, "approvals": approvals }),
        )
        .await;
        self.idle_as(name).await;
    }

    async fn confirm_with(&self, approvals: Value) {
        self.confirm_as(ALICE, approvals).await;
    }

    async fn confirm(&self) {
        self.confirm_with(json!({})).await;
    }

    async fn resume(&self) {
        self.accepted(ALICE, "/resume", json!({})).await;
        self.idle().await;
    }

    async fn retry(&self, mbid: &str) {
        self.accepted(ALICE, "/retry-search", json!({ "musicbrainzId": mbid }))
            .await;
        self.idle().await;
    }

    fn requests(&self) -> Vec<AlbumRequest> {
        self.saved().requests
    }

    fn statuses(&self) -> Vec<AlbumRequestStatus> {
        self.requests().iter().map(|r| r.status).collect()
    }

    fn writes(&self) -> Vec<&'static str> {
        self.lidarr
            .with(|data| data.writes.iter().map(|w| w.method).collect())
    }

    fn written(&self, method: &str) -> Vec<Value> {
        self.lidarr.written(method)
    }

    fn imports_dir(&self) -> std::path::PathBuf {
        self.server.data.path().join("users/uid-alice/imports")
    }

    fn lock_folder(&self, mode: u32) {
        fs::set_permissions(self.imports_dir(), fs::Permissions::from_mode(mode)).unwrap();
    }
}

async fn error(response: Response) -> (u16, String) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap();
    (status, body["error"].as_str().unwrap().to_string())
}

fn actions(summary: &ConfirmSummary) -> Vec<(&str, PlanAction)> {
    summary
        .albums
        .iter()
        .map(|a| (a.musicbrainz_id.as_str(), a.action))
        .collect()
}

fn reason(summary: &ConfirmSummary, index: usize) -> &str {
    summary.albums[index].reason.as_deref().unwrap_or_default()
}

fn search_of(album_id: i64) -> Value {
    json!({ "albumIds": [album_id] })
}

#[tokio::test]
async fn gives_each_album_one_action_and_lists_what_needs_approval() {
    let setup = setup(four()).await;
    populated(&setup.lidarr);

    let summary = setup.summary().await;

    assert_eq!(
        actions(&summary),
        [
            ("done", PlanAction::AlreadyDownloaded),
            ("queued", PlanAction::AlreadyOnItsWay),
            ("partial", PlanAction::SearchExisting),
            ("new", PlanAction::AddArtistAndSearch),
        ]
    );
    assert_eq!(
        serde_json::to_value(&summary.artists_to_add).unwrap(),
        json!([{
            "artistMbId": "ar-2",
            "artistName": "Artist ar-2",
            "rootFolder": { "id": 1, "path": "/music/" },
            "qualityProfile": { "id": 2, "name": "Lossless" },
            "metadataProfile": { "id": 3, "name": "Chosen" },
        }])
    );
    assert_eq!(
        serde_json::to_value(&summary.unmonitored_artists).unwrap(),
        json!([{ "lidarrArtistId": 1, "artistName": "Artist ar-1", "musicbrainzIds": ["partial"] }])
    );
    assert!(summary.existing_albums.is_empty());
    let partial = &summary.albums[2];
    let profile = partial.metadata_profile.as_ref().unwrap();
    assert_eq!((profile.id, profile.source), (1, ProfileSource::Artist));
    assert_eq!(
        (partial.track_file_count, partial.total_track_count),
        (Some(4), Some(10))
    );
    assert!(
        summary
            .warnings
            .join(" ")
            .contains("its own metadata profile \"Own\"")
    );
    assert!(setup.writes().is_empty());
}

#[tokio::test]
async fn asks_approval_for_a_monitored_album_only_without_file_or_download() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, true);

    let empty = setup.summary().await;
    assert_eq!(
        serde_json::to_value(&empty.existing_albums).unwrap(),
        json!([{ "musicbrainzId": "rg-1", "albumName": "Album rg-1", "artistName": "Artist ar-1", "lidarrAlbumId": 11 }])
    );

    setup.lidarr.with(|data| {
        data.albums[0].statistics = Some(LidarrAlbumStats {
            track_file_count: 1,
            total_track_count: 10,
        });
    });
    let partial = setup.summary().await;
    assert!(partial.existing_albums.is_empty());
    assert_eq!(partial.albums[0].action, PlanAction::SearchExisting);

    setup.confirm().await;

    assert_eq!(setup.writes(), ["searchAlbums"]);
}

#[tokio::test]
async fn treats_missing_statistics_as_unknown_not_complete() {
    let setup = setup(session(vec![group("a", Some(candidate("done", "ar-1")))])).await;
    populated(&setup.lidarr);
    setup.lidarr.with(|data| data.albums[0].statistics = None);

    assert_eq!(
        setup.summary().await.albums[0].action,
        PlanAction::SearchExisting
    );
}

#[tokio::test]
async fn blocks_albums_that_cannot_be_requested() {
    let base = candidate("x", "ar-9");
    let cases = [
        (None, "Album choice is required"),
        (
            Some(AlbumCandidate {
                artist_mb_id: None,
                ..base.clone()
            }),
            "Lidarr does not know this release",
        ),
        (
            Some(AlbumCandidate {
                artist_mb_id: None,
                artist: "Various Artists".into(),
                ..base.clone()
            }),
            "Various Artists",
        ),
        (
            Some(AlbumCandidate {
                primary_type: Some("EP".into()),
                ..base.clone()
            }),
            "does not allow the type EP",
        ),
        (
            Some(AlbumCandidate {
                secondary_types: vec!["Live".into()],
                ..base.clone()
            }),
            "secondary type Live",
        ),
    ];
    for (choice, expected) in cases {
        let setup = setup(session(vec![group("a", choice)])).await;

        let summary = setup.summary().await;

        assert_eq!(summary.albums[0].action, PlanAction::Blocked, "{expected}");
        assert!(reason(&summary, 0).contains(expected), "{expected}");
        assert!(setup.writes().is_empty());
    }
}

#[tokio::test]
async fn blocks_a_new_artist_when_a_configured_profile_is_unknown() {
    let setup = setup(one()).await;
    setup
        .lidarr
        .with(|data| data.metadata_profiles = vec![metadata_profile(1, "Own", &["Album"], &[])]);

    let summary = setup.summary().await;

    assert_eq!(summary.albums[0].action, PlanAction::Blocked);
    assert!(reason(&summary, 0).contains("LIDARR_METADATA_PROFILE"));
    assert!(summary.artists_to_add.is_empty());
}

#[tokio::test]
async fn uses_the_metadata_profile_of_an_existing_artist() {
    let ep = AlbumCandidate {
        primary_type: Some("EP".into()),
        ..candidate("ep", "ar-1")
    };
    let setup = setup(session(vec![group("a", Some(ep))])).await;
    populated(&setup.lidarr);
    setup
        .lidarr
        .with(|data| data.albums.push(lidarr_album(14, 1, "ep", 0, false)));

    assert_eq!(
        setup.summary().await.albums[0].action,
        PlanAction::SearchExisting
    );

    setup
        .lidarr
        .with(|data| data.metadata_profiles[0] = metadata_profile(1, "Own", &["Album"], &[]));
    assert_eq!(setup.summary().await.albums[0].action, PlanAction::Blocked);
}

#[tokio::test]
async fn blocks_an_inaccessible_root_folder_for_new_and_existing_artists() {
    let setup = setup(four()).await;
    populated(&setup.lidarr);
    setup
        .lidarr
        .with(|data| data.root_folders[0].accessible = false);

    let summary = setup.summary().await;

    let found: Vec<PlanAction> = summary.albums.iter().map(|a| a.action).collect();
    assert_eq!(
        found,
        [
            PlanAction::AlreadyDownloaded,
            PlanAction::AlreadyOnItsWay,
            PlanAction::Blocked,
            PlanAction::Blocked,
        ]
    );
    assert!(reason(&summary, 2).contains("cannot reach the root folder"));
    assert!(reason(&summary, 3).contains("cannot reach the root folder"));
}

#[tokio::test]
async fn lists_an_album_chosen_by_several_groups_once() {
    let setup = setup(session(vec![
        group("a", Some(candidate("rg-1", "ar-1"))),
        group("b", Some(candidate("rg-1", "ar-1"))),
    ]))
    .await;

    let summary = setup.summary().await;

    assert_eq!(summary.albums.len(), 1);
    assert_eq!(summary.albums[0].group_ids, ["a", "b"]);
    assert_eq!(summary.artists_to_add.len(), 1);
}

fn matched(position: usize, doubtful: bool, decision: Option<Decision>) -> TrackMatch {
    TrackMatch {
        position,
        track: SourceTrack {
            id: format!("t{position}"),
            name: "t".into(),
            artists: vec!["a".into()],
            album: "b".into(),
            album_id: "c".into(),
            duration_ms: 1000,
            isrc: None,
        },
        library: Some(LibrarySong {
            id: "n".into(),
            title: "t".into(),
            artist: "a".into(),
            album: "b".into(),
            album_id: "c".into(),
            duration_s: 1,
            isrcs: Vec::new(),
            musicbrainz_id: None,
            track: Some(1),
            disc: Some(1),
        }),
        closest: None,
        confidence: if doubtful {
            Confidence::Low
        } else {
            Confidence::High
        },
        method: None,
        doubtful,
        decision,
    }
}

#[tokio::test]
async fn counts_matches_and_warns_about_undecided_ones_without_blocking() {
    let mut skipped = group("b", None);
    skipped.skipped = true;
    let mut import = session(vec![group("a", Some(candidate("rg-1", "ar-1"))), skipped]);
    import.matches = vec![
        matched(0, false, None),
        matched(1, true, None),
        matched(2, true, Some(Decision::Rejected)),
    ];
    let setup = setup(import).await;

    let summary = setup.summary().await;

    assert_eq!(
        (
            summary.matched_count,
            summary.undecided_count,
            summary.rejected_count,
            summary.skipped_group_count
        ),
        (1, 1, 1, 1)
    );
    assert!(summary.warnings.join(" ").contains("undecided"));
    assert_eq!(
        actions(&summary),
        [("rg-1", PlanAction::AddArtistAndSearch)]
    );
}

#[tokio::test]
async fn keeps_the_plan_id_stable_and_changes_it_for_choices_options_and_lidarr_state() {
    let setup = setup(four()).await;
    populated(&setup.lidarr);
    let mut seen = vec![setup.summary().await.plan_id];
    assert_eq!(setup.summary().await.plan_id, seen[0]);
    assert_eq!(seen[0].len(), 64);
    assert!(seen[0].bytes().all(|b| b.is_ascii_hexdigit()));

    for step in 0..10 {
        match step {
            0 => setup.edit(|i| i.groups[0].skipped = true),
            1 => setup.edit(|i| i.groups[1].selected = None),
            2 => setup.lidarr.with(|d| d.metadata_profiles[1].id = 4),
            3 => setup.lidarr.with(|d| d.artists[0].monitored = true),
            4 => setup.lidarr.with(|d| d.albums[2].monitored = false),
            5 => setup.lidarr.with(|d| {
                d.albums[2].statistics = Some(LidarrAlbumStats {
                    track_file_count: 5,
                    total_track_count: 10,
                })
            }),
            6 => setup.lidarr.with(|d| d.queue.push(queue_item(13))),
            7 => setup
                .lidarr
                .with(|d| d.root_folders[0].path = "/other/".into()),
            8 => setup
                .lidarr
                .with(|d| d.metadata_profiles[0] = metadata_profile(1, "Own", &["Album"], &[])),
            _ => setup
                .lidarr
                .with(|d| d.artists.push(lidarr_artist(2, "ar-2"))),
        }
        seen.push(setup.summary().await.plan_id);
    }

    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), seen.len());
    assert!(setup.writes().is_empty());
}

fn known(lidarr: &FakeLidarr, artist_mbid: &str) {
    let mut album = lidarr_album(0, 0, "rg-1", 0, false);
    let mut artist = lidarr_artist(0, artist_mbid);
    artist.artist_name = "Nujabes".into();
    album.artist = Some(artist);
    lidarr.with(|data| data.lookups.insert("rg-1".into(), album));
}

#[tokio::test]
async fn requests_a_release_of_several_artists_under_the_artist_lidarr_names() {
    let setup = setup(shared()).await;
    known(&setup.lidarr, "ar-1");

    let summary = setup.summary().await;
    let album = &summary.albums[0];
    assert_eq!(album.action, PlanAction::AddArtistAndSearch);
    assert_eq!(album.artist_mb_id.as_deref(), Some("ar-1"));
    assert_eq!(album.artist_name, "Nujabes");
    assert_eq!(summary.artists_to_add[0].artist_name, "Nujabes");
    assert!(setup.writes().is_empty());

    setup.confirm().await;

    assert_eq!(setup.written("addArtist")[0]["foreignArtistId"], "ar-1");
    assert_eq!(setup.written("searchAlbums").len(), 1);
    let request = &setup.requests()[0];
    assert_eq!(
        (
            request.musicbrainz_id.as_str(),
            request.artist_mb_id.as_str()
        ),
        ("rg-1", "ar-1")
    );
}

#[tokio::test]
async fn uses_the_artist_of_a_shared_release_that_is_already_in_lidarr() {
    let setup = setup(shared()).await;
    known(&setup.lidarr, "ar-1");
    setup.lidarr.with(|data| {
        data.artists = vec![lidarr_artist(1, "ar-1")];
        data.albums = vec![lidarr_album(11, 1, "rg-1", 0, false)];
    });

    assert_eq!(
        setup.summary().await.albums[0].action,
        PlanAction::SearchExisting
    );
    setup.confirm().await;

    assert!(setup.written("addArtist").is_empty());
    assert_eq!(setup.written("searchAlbums"), [search_of(11)]);
}

#[tokio::test]
async fn never_adds_various_artists() {
    let setup = setup(shared()).await;
    known(&setup.lidarr, VARIOUS_ARTISTS_MBID);

    let summary = setup.summary().await;

    assert_eq!(summary.albums[0].action, PlanAction::Blocked);
    assert!(reason(&summary, 0).contains("Various Artists"));
}

#[tokio::test]
async fn blocks_when_the_lookup_fails_and_stops_on_a_login_error() {
    let setup = setup(shared()).await;
    known(&setup.lidarr, "ar-1");
    setup
        .lidarr
        .fail("lookupAlbum", Failure::once(FailureKind::Unknown));
    assert!(reason(&setup.summary().await, 0).contains("could not look up"));

    setup
        .lidarr
        .fail("lookupAlbum", Failure::once(FailureKind::Authentication));
    let response = setup.post("/confirm-summary", json!({})).await;
    assert_eq!(response.status(), 502);
}

#[tokio::test]
async fn does_not_look_up_a_known_artist() {
    let setup = setup(one()).await;

    setup.summary().await;

    assert!(setup.lidarr.with(|d| !d.calls.contains(&"lookupAlbum")));
}

#[tokio::test]
async fn refuses_the_confirm_when_lidarr_names_another_artist_than_in_the_summary() {
    let setup = setup(shared()).await;
    known(&setup.lidarr, "ar-1");
    let plan = setup.summary().await.plan_id;
    known(&setup.lidarr, "ar-2");

    let response = setup.post("/confirm", json!({ "planId": plan })).await;

    assert_eq!(response.status(), 409);
    assert!(setup.writes().is_empty());
}

#[tokio::test]
async fn adds_the_artist_once_and_searches_only_the_approved_albums_one_at_a_time() {
    let setup = setup(two()).await;

    setup.confirm().await;

    let ids: Vec<i64> = setup
        .requests()
        .iter()
        .map(|r| r.lidarr_album_id.unwrap())
        .collect();
    assert_eq!(
        setup.writes(),
        [
            "addArtist",
            "setAlbumMonitored",
            "searchAlbums",
            "setAlbumMonitored",
            "searchAlbums"
        ]
    );
    let added = &setup.written("addArtist")[0];
    assert_eq!(added["foreignArtistId"], "ar-1");
    assert_eq!(added["artistName"], "Artist ar-1");
    assert_eq!(added["rootFolderPath"], "/music/");
    assert_eq!(added["qualityProfileId"], 2);
    assert_eq!(added["metadataProfileId"], 3);
    assert_eq!(
        setup.written("setAlbumMonitored"),
        [
            json!({ "albumIds": [ids[0]], "monitored": true }),
            json!({ "albumIds": [ids[1]], "monitored": true }),
        ]
    );
    assert_eq!(
        setup.written("searchAlbums"),
        [search_of(ids[0]), search_of(ids[1])]
    );
    assert!(
        setup
            .requests()
            .iter()
            .all(|r| r.status == AlbumRequestStatus::Searching && r.step == AlbumRequestStep::Done)
    );
    assert_eq!(setup.clock.waits(), [Duration::from_secs(5)]);
}

#[tokio::test]
async fn waits_at_most_ten_minutes_for_lidarr_and_can_resume() {
    let setup = setup(one()).await;
    setup.lidarr.with(|d| d.pending_reads = 1000);

    setup.confirm().await;

    let request = &setup.requests()[0];
    assert_eq!(request.status, AlbumRequestStatus::WaitingForLidarr);
    assert_eq!(request.step, AlbumRequestStep::WaitingForArtist);
    assert_eq!(setup.clock.waits(), vec![Duration::from_secs(5); 120]);
    assert_eq!(setup.writes(), ["addArtist"]);

    setup.lidarr.with(|d| d.pending_reads = 1);
    setup.resume().await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
    assert_eq!(
        setup.writes(),
        ["addArtist", "setAlbumMonitored", "searchAlbums"]
    );
}

#[tokio::test]
async fn does_not_search_a_complete_or_queued_album() {
    let setup = setup(two()).await;
    setup.lidarr.with(|d| {
        d.artists = vec![lidarr_artist(1, "ar-1")];
        d.albums = vec![
            lidarr_album(11, 1, "rg-1", 10, false),
            lidarr_album(12, 1, "rg-2", 0, false),
        ];
        let mut item = queue_item(12);
        item["trackedDownloadState"] = json!("importing");
        d.queue = vec![item];
    });

    setup.confirm().await;

    assert_eq!(
        setup.statuses(),
        [AlbumRequestStatus::Completed, AlbumRequestStatus::Importing]
    );
    assert!(setup.writes().is_empty());
}

#[tokio::test]
async fn checks_completion_again_just_before_searching() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    let plan = setup.summary().await.plan_id;
    setup
        .lidarr
        .with(|d| d.completes_on_queue_read = Some((2, 11)));

    setup
        .accepted(ALICE, "/confirm", json!({ "planId": plan }))
        .await;
    setup.idle().await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Completed]);
    assert!(setup.writes().is_empty());
}

#[tokio::test]
async fn requires_approval_for_an_unmonitored_artist_or_a_monitored_empty_album() {
    for (artist_monitored, album_monitored) in [(false, false), (true, true)] {
        let setup = setup(one()).await;
        existing(&setup.lidarr, artist_monitored, album_monitored);

        setup
            .confirm_with(json!({ "unmonitoredArtists": [999], "existingAlbums": ["other"] }))
            .await;

        assert_eq!(setup.statuses(), [AlbumRequestStatus::NeedsApproval]);
        assert!(setup.writes().is_empty());

        setup
            .confirm_with(json!({ "unmonitoredArtists": [1], "existingAlbums": ["rg-1"] }))
            .await;

        assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
        assert_eq!(setup.written("searchAlbums"), [search_of(11)]);
        let monitored = if album_monitored {
            Vec::new()
        } else {
            vec![json!({ "albumIds": [11], "monitored": true })]
        };
        assert_eq!(setup.written("setAlbumMonitored"), monitored);
        assert_eq!(
            setup.lidarr.with(|d| d.artists[0].monitored),
            artist_monitored
        );
    }
}

#[tokio::test]
async fn confirms_again_only_for_albums_not_already_requested() {
    let mut second = group("b", Some(candidate("rg-2", "ar-1")));
    second.skipped = true;
    let setup = setup(session(vec![
        group("a", Some(candidate("rg-1", "ar-1"))),
        second,
    ]))
    .await;
    existing(&setup.lidarr, true, false);

    setup.confirm().await;
    setup.confirm().await;
    setup.edit(|i| i.groups[1].skipped = false);
    setup.confirm().await;

    assert_eq!(
        setup.written("searchAlbums"),
        [search_of(11), search_of(12)]
    );
    assert_eq!(setup.requests().len(), 2);
}

#[tokio::test]
async fn rejects_blocked_albums_and_a_stale_plan_without_writing() {
    let setup = setup(session(vec![
        group("a", Some(candidate("rg-1", "ar-1"))),
        group("b", None),
    ]))
    .await;
    existing(&setup.lidarr, true, false);
    let first = setup.summary().await.plan_id;

    let blocked = setup.post("/confirm", json!({ "planId": first })).await;
    let (status, message) = error(blocked).await;
    assert_eq!(status, 409);
    assert!(message.contains("blocked"));
    assert!(message.contains("Album choice is required"));

    setup.lidarr.with(|d| d.albums[0].monitored = true);
    let stale = setup.post("/confirm", json!({ "planId": first })).await;
    assert_eq!(stale.status(), 409);
    let body: Value = stale.json().await.unwrap();
    let renewed = body["summary"]["planId"].as_str().unwrap();
    assert_ne!(renewed, first);

    assert!(setup.requests().is_empty());
    assert!(setup.writes().is_empty());
    assert_eq!(setup.saved().revision, 1);
    assert!(!setup.status().await.running);
}

#[tokio::test]
async fn refuses_a_confirm_while_some_albums_have_no_choice() {
    for groups in [
        vec![group("a", None), group("b", None)],
        vec![
            group("a", Some(candidate("rg-1", "ar-1"))),
            group("b", None),
        ],
    ] {
        let setup = setup(session(groups)).await;
        let plan = setup.summary().await.plan_id;

        let response = setup.post("/confirm", json!({ "planId": plan })).await;

        let (status, message) = error(response).await;
        assert_eq!(status, 409);
        assert!(message.contains("Album choice is required"));
        assert!(setup.writes().is_empty());
    }
}

#[tokio::test]
async fn refuses_unusable_confirm_and_retry_requests() {
    let setup = setup(one()).await;
    for body in [
        json!({}),
        json!({ "planId": 1 }),
        json!({ "planId": "" }),
        json!({ "planId": "x", "approvals": [] }),
        json!({ "planId": "x", "approvals": null }),
        json!({ "planId": "x", "approvals": { "unmonitoredArtists": ["1"] } }),
    ] {
        let response = setup.post("/confirm", body.clone()).await;
        assert_eq!(response.status(), 400, "{body}");
    }
    for body in [json!({}), json!({ "musicbrainzId": "" })] {
        let response = setup.post("/retry-search", body.clone()).await;
        assert_eq!(response.status(), 400, "{body}");
    }
    assert_eq!(setup.saved().revision, 1);
    assert!(setup.lidarr.seen().is_empty());
}

#[tokio::test]
async fn answers_202_once_saved_and_refuses_changes_while_running() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    let plan = setup.summary().await.plan_id;
    let held = setup.state.store.lidarr_lock().await;

    let accepted = setup
        .accepted(ALICE, "/confirm", json!({ "planId": plan }))
        .await;

    assert!(accepted.running);
    assert_eq!(accepted.requests[0].status, AlbumRequestStatus::Pending);
    assert_eq!(accepted.requests[0].step, AlbumRequestStep::Queued);
    assert_eq!(setup.requests(), accepted.requests);
    assert!(setup.writes().is_empty());
    let revision = setup.saved().revision;
    for (path, body) in [
        ("/confirm", json!({ "planId": plan })),
        ("/resume", json!({})),
        ("/retry-search", json!({ "musicbrainzId": "rg-1" })),
        (
            "/decisions",
            json!({ "position": 0, "decision": "accepted", "expectedRevision": revision }),
        ),
        ("/groups/a/search", json!({ "expectedRevision": revision })),
        (
            "/groups/a/select",
            json!({ "musicbrainzId": null, "expectedRevision": revision }),
        ),
        (
            "/groups/a/skip",
            json!({ "skipped": true, "expectedRevision": revision }),
        ),
    ] {
        let response = setup.post(path, body).await;
        assert_eq!(error(response).await, (409, BUSY.to_string()), "{path}");
    }
    let import = setup
        .send(
            ALICE,
            Method::POST,
            "",
            Some(json!({ "source": "spotify", "playlistId": "pl-1" })),
        )
        .await;
    assert_eq!(error(import).await, (409, BUSY.to_string()));
    let removal = setup
        .send(ALICE, Method::DELETE, &format!("/{ID}"), None)
        .await;
    assert_eq!(error(removal).await, (409, BUSY.to_string()));
    assert!(setup.status().await.running);

    drop(held);
    setup.idle().await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
    assert_eq!(setup.written("searchAlbums").len(), 1);
    assert!(!setup.status().await.running);
}

#[tokio::test]
async fn writes_nothing_when_the_plan_cannot_be_saved() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    let plan = setup.summary().await.plan_id;
    setup.lock_folder(0o500);

    let response = setup.post("/confirm", json!({ "planId": plan })).await;

    setup.lock_folder(0o700);
    assert_eq!(response.status(), 500);
    assert!(setup.requests().is_empty());
    assert!(!setup.status().await.running);
    assert!(setup.writes().is_empty());
}

#[tokio::test]
async fn no_lidarr_write_after_failed_save() {
    let setup = setup(two()).await;
    let plan = setup.summary().await.plan_id;
    let held = setup.state.store.lidarr_lock().await;
    setup
        .accepted(ALICE, "/confirm", json!({ "planId": plan }))
        .await;
    setup.lock_folder(0o500);

    drop(held);
    setup.idle().await;
    let reply = setup.status().await;

    setup.lock_folder(0o700);
    assert!(setup.writes().is_empty());
    let message = reply.run_error.unwrap();
    assert!(message.contains("Stopped"), "{message}");
    assert!(message.contains("could not be saved"), "{message}");
    assert!(
        setup
            .requests()
            .iter()
            .all(|r| r.step == AlbumRequestStep::Queued)
    );
}

#[tokio::test]
async fn goes_on_after_one_album_fails() {
    let setup = setup(two()).await;
    existing(&setup.lidarr, true, false);
    setup
        .lidarr
        .fail("setAlbumMonitored", Failure::once(FailureKind::NotApplied));

    setup.confirm().await;

    assert_eq!(
        setup.statuses(),
        [AlbumRequestStatus::Failed, AlbumRequestStatus::Searching]
    );
    assert_eq!(setup.written("searchAlbums"), [search_of(12)]);
}

#[tokio::test]
async fn stops_everything_on_a_login_failure_and_stays_resumable() {
    for method in [
        "getArtistByMbId",
        "addArtist",
        "setAlbumMonitored",
        "searchAlbums",
    ] {
        let setup = setup(two()).await;
        if method != "addArtist" {
            existing(&setup.lidarr, true, false);
        }
        let plan = setup.summary().await.plan_id;
        let mut failure = Failure::once(FailureKind::Authentication);
        failure.skip = u32::from(method == "getArtistByMbId");
        setup.lidarr.fail(method, failure);

        setup
            .accepted(ALICE, "/confirm", json!({ "planId": plan }))
            .await;
        setup.idle().await;

        let stopped = setup.status().await.run_error.unwrap();
        assert!(stopped.contains("Stopped"), "{method}");
        assert!(
            setup.requests().iter().all(|r| {
                r.step != AlbumRequestStep::Done && r.step != AlbumRequestStep::Searching
            }),
            "{method}"
        );
        let limit = if method == "searchAlbums" { 2 } else { 1 };
        assert!(setup.writes().len() <= limit, "{method}");

        setup.resume().await;

        assert_eq!(
            setup.statuses(),
            [AlbumRequestStatus::Searching, AlbumRequestStatus::Searching],
            "{method}"
        );
        assert_eq!(setup.lidarr.with(|d| d.commands.len()), 2, "{method}");
        assert_eq!(setup.status().await.run_error, None);
    }
}

#[tokio::test]
async fn reads_by_mbid_after_an_unknown_add_that_was_applied() {
    let setup = setup(two()).await;
    let mut failure = Failure::once(FailureKind::Unknown);
    failure.applied = true;
    setup.lidarr.fail("addArtist", failure);

    setup.confirm().await;

    assert_eq!(setup.written("addArtist").len(), 1);
    assert_eq!(
        setup.statuses(),
        [AlbumRequestStatus::Searching, AlbumRequestStatus::Searching]
    );
}

#[tokio::test]
async fn never_adds_twice_in_one_run_after_an_unknown_add_and_resume_reads_first() {
    let setup = setup(two()).await;
    setup
        .lidarr
        .fail("addArtist", Failure::once(FailureKind::Unknown));

    setup.confirm().await;

    assert_eq!(setup.written("addArtist").len(), 1);
    assert_eq!(
        setup.statuses(),
        [
            AlbumRequestStatus::AddingArtist,
            AlbumRequestStatus::Pending
        ]
    );

    setup.lidarr.with(|d| d.calls.clear());
    setup.resume().await;

    let calls = setup.lidarr.with(|d| d.calls.clone());
    let first = |name: &str| calls.iter().position(|call| *call == name).unwrap();
    assert!(first("getArtistByMbId") < first("addArtist"));
    assert_eq!(setup.written("addArtist").len(), 2);
    assert_eq!(
        setup.statuses(),
        [AlbumRequestStatus::Searching, AlbumRequestStatus::Searching]
    );
}

#[tokio::test]
async fn marks_a_refused_add_as_failed() {
    let setup = setup(one()).await;
    setup
        .lidarr
        .fail("addArtist", Failure::once(FailureKind::NotApplied));

    setup.confirm().await;

    let request = &setup.requests()[0];
    assert_eq!(request.status, AlbumRequestStatus::Failed);
    assert_eq!(request.step, AlbumRequestStep::Done);
}

#[tokio::test]
async fn reads_back_after_an_unknown_monitor_result() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    let mut failure = Failure::once(FailureKind::Unknown);
    failure.applied = true;
    setup.lidarr.fail("setAlbumMonitored", failure);

    setup.confirm().await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
    assert_eq!(setup.written("setAlbumMonitored").len(), 1);
}

#[tokio::test]
async fn does_not_search_when_an_unknown_monitor_did_not_apply_and_resume_retries() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    setup
        .lidarr
        .fail("setAlbumMonitored", Failure::once(FailureKind::Unknown));

    setup.confirm().await;

    let request = &setup.requests()[0];
    assert_eq!(request.status, AlbumRequestStatus::Pending);
    assert_eq!(request.step, AlbumRequestStep::Monitoring);
    assert!(setup.written("searchAlbums").is_empty());

    setup.resume().await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
    assert_eq!(setup.written("searchAlbums").len(), 1);
}

#[tokio::test]
async fn never_resends_an_unknown_search_automatically() {
    for applied in [true, false] {
        let setup = setup(one()).await;
        existing(&setup.lidarr, true, false);
        let mut failure = Failure::once(FailureKind::Unknown);
        failure.applied = applied;
        setup.lidarr.fail("searchAlbums", failure);

        setup.confirm().await;
        setup.resume().await;
        setup.confirm().await;
        setup.status().await;

        let request = &setup.requests()[0];
        assert_eq!(request.status, AlbumRequestStatus::SearchUnknown);
        assert_eq!(request.step, AlbumRequestStep::Done);
        assert_eq!(setup.written("searchAlbums").len(), 1);

        setup.retry("rg-1").await;

        assert_eq!(setup.statuses(), [AlbumRequestStatus::Searching]);
        assert_eq!(setup.written("searchAlbums").len(), 2);
    }
}

#[tokio::test]
async fn retry_checks_completion_and_queue_before_searching() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    setup
        .lidarr
        .fail("searchAlbums", Failure::once(FailureKind::Unknown));
    setup.confirm().await;
    setup.lidarr.with(|d| d.queue = vec![queue_item(11)]);

    setup.retry("rg-1").await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::Downloading]);
    assert_eq!(setup.written("searchAlbums").len(), 1);
}

#[tokio::test]
async fn retry_is_refused_for_other_states_and_unknown_albums() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    setup.confirm().await;

    for (mbid, status) in [("rg-1", 409), ("nope", 400)] {
        let response = setup
            .post("/retry-search", json!({ "musicbrainzId": mbid }))
            .await;
        assert_eq!(response.status(), status, "{mbid}");
    }
    assert!(!setup.status().await.running);
}

fn interrupted(status: AlbumRequestStatus, step: AlbumRequestStep) -> AlbumRequest {
    AlbumRequest {
        musicbrainz_id: "rg-1".into(),
        album_name: "a".into(),
        artist_name: "b".into(),
        artist_mb_id: "ar-1".into(),
        status,
        step,
        add_artist: None,
        approved_artist_id: None,
        approved_existing: false,
        artist_added: false,
        monitor_started: false,
        lidarr_artist_id: None,
        lidarr_album_id: Some(11),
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
async fn turns_an_interrupted_search_into_search_unknown_on_load() {
    let mut import = session(Vec::new());
    import.requests = vec![interrupted(
        AlbumRequestStatus::Searching,
        AlbumRequestStep::Searching,
    )];
    let setup = setup(import).await;
    existing(&setup.lidarr, true, false);

    let response = setup
        .send(ALICE, Method::GET, &format!("/{ID}"), None)
        .await;
    let loaded: Import = response.json().await.unwrap();

    assert_eq!(loaded.requests[0].status, AlbumRequestStatus::SearchUnknown);
    assert_eq!(loaded.requests[0].step, AlbumRequestStep::Done);
    assert!(setup.lidarr.seen().is_empty());
}

#[tokio::test]
async fn sends_nothing_after_a_restart_until_resume_is_called() {
    let mut import = one();
    import.requests = vec![interrupted(
        AlbumRequestStatus::Pending,
        AlbumRequestStep::Queued,
    )];
    let setup = setup(import).await;
    existing(&setup.lidarr, true, false);
    setup.status().await;
    setup.summary().await;

    assert!(setup.writes().is_empty());

    setup.resume().await;

    assert_eq!(setup.writes(), ["setAlbumMonitored", "searchAlbums"]);
}

#[tokio::test]
async fn retries_an_interrupted_search_only_through_retry_search() {
    let mut import = one();
    import.requests = vec![interrupted(
        AlbumRequestStatus::Searching,
        AlbumRequestStep::Searching,
    )];
    let setup = setup(import).await;
    existing(&setup.lidarr, true, false);

    setup.resume().await;
    assert!(setup.writes().is_empty());
    assert_eq!(setup.statuses(), [AlbumRequestStatus::SearchUnknown]);

    setup.retry("rg-1").await;

    assert_eq!(setup.written("searchAlbums"), [search_of(11)]);
}

async fn searched() -> Setup {
    let setup = setup(one()).await;
    setup.lidarr.with(|d| {
        d.artists = vec![lidarr_artist(1, "ar-1")];
        d.albums = vec![lidarr_album(11, 1, "rg-1", 0, false)];
    });
    setup.confirm().await;
    setup.lidarr.with(|d| d.writes.clear());
    setup
}

impl Setup {
    async fn poll(&self) -> AlbumRequest {
        let reply = self.status().await;
        assert_eq!(reply.requests, self.requests());
        reply.requests[0].clone()
    }

    fn command(&self, status: &str) {
        self.lidarr
            .with(|d| d.commands[0].status = status.to_string());
    }

    fn files(&self, count: u32) {
        self.lidarr.with(|d| {
            d.albums[0].statistics = Some(LidarrAlbumStats {
                track_file_count: count,
                total_track_count: 10,
            })
        });
    }
}

#[tokio::test]
async fn maps_queue_items_to_request_statuses() {
    use AlbumRequestStatus::{Downloading, Importing, NeedsAttention};
    for (key, value, status) in [
        ("trackedDownloadState", "downloading", Downloading),
        ("trackedDownloadState", "importing", Importing),
        ("trackedDownloadState", "importPending", Importing),
        ("trackedDownloadState", "importBlocked", NeedsAttention),
        ("trackedDownloadState", "importFailed", NeedsAttention),
        ("trackedDownloadState", "downloadFailed", NeedsAttention),
        ("trackedDownloadStatus", "warning", NeedsAttention),
        ("trackedDownloadStatus", "error", NeedsAttention),
    ] {
        let setup = searched().await;
        let mut item = queue_item(11);
        item[key] = json!(value);
        item["errorMessage"] = json!("bad");
        item["statusMessages"] = json!([{ "title": "file", "messages": ["why"] }]);
        setup.lidarr.with(|d| d.queue = vec![item]);

        let request = setup.poll().await;

        assert_eq!(request.status, status, "{value}");
        if status == NeedsAttention {
            assert_eq!(request.message.as_deref(), Some("bad; file; why"));
        }
        assert!(setup.writes().is_empty());
    }
}

#[tokio::test]
async fn lets_complete_files_win_over_the_queue() {
    let setup = searched().await;
    setup.files(10);
    let mut item = queue_item(11);
    item["trackedDownloadStatus"] = json!("error");
    setup.lidarr.with(|d| d.queue = vec![item]);

    assert_eq!(setup.poll().await.status, AlbumRequestStatus::Completed);
}

#[tokio::test]
async fn maps_command_statuses() {
    use AlbumRequestStatus::{Failed, Searching};
    for (command, status) in [
        ("queued", Searching),
        ("started", Searching),
        ("failed", Failed),
        ("aborted", Failed),
        ("cancelled", Failed),
        ("orphaned", Failed),
    ] {
        let setup = searched().await;
        setup.command(command);

        assert_eq!(setup.poll().await.status, status, "{command}");
    }
}

#[tokio::test]
async fn reports_not_found_only_two_minutes_after_a_completed_command() {
    let setup = searched().await;
    setup.command("completed");

    assert_eq!(setup.poll().await.status, AlbumRequestStatus::Searching);
    setup.clock.advance(Duration::from_secs(119));
    assert_eq!(setup.poll().await.status, AlbumRequestStatus::Searching);
    setup.clock.advance(Duration::from_secs(1));
    assert_eq!(setup.poll().await.status, AlbumRequestStatus::NotFound);
    assert!(setup.writes().is_empty());

    setup.retry("rg-1").await;
    assert_eq!(setup.written("searchAlbums").len(), 1);
}

#[tokio::test]
async fn counts_the_two_minutes_from_the_end_lidarr_reports() {
    let setup = searched().await;
    setup.command("completed");
    setup
        .lidarr
        .with(|d| d.commands[0].ended = Some("2026-04-30T23:58:00Z".to_string()));

    let request = setup.poll().await;

    assert_eq!(request.status, AlbumRequestStatus::NotFound);
    assert_eq!(
        request.search_completed_at.as_deref(),
        Some("2026-04-30T23:58:00.000Z")
    );
}

#[tokio::test]
async fn marks_a_vanished_download_as_needing_attention() {
    let setup = searched().await;
    setup.lidarr.with(|d| d.queue = vec![queue_item(11)]);
    setup.poll().await;
    setup.lidarr.with(|d| d.queue.clear());
    setup.command("completed");
    setup.files(3);

    let request = setup.poll().await;

    assert_eq!(request.status, AlbumRequestStatus::NeedsAttention);
    assert_eq!(
        (request.track_file_count, request.total_track_count),
        (Some(3), Some(10))
    );
    setup.files(10);
    assert_eq!(setup.poll().await.status, AlbumRequestStatus::Completed);
}

#[tokio::test]
async fn keeps_the_last_status_when_a_read_fails() {
    for (method, path) in [
        ("getQueue", "/api/v1/queue"),
        ("getAlbum", "/api/v1/album/11"),
        ("getCommand", "/api/v1/command/"),
    ] {
        let setup = searched().await;
        setup.command("completed");
        setup.poll().await;
        setup.clock.advance(Duration::from_secs(600));
        setup
            .lidarr
            .fail(method, Failure::once(FailureKind::Unknown));

        let request = setup.poll().await;

        assert_eq!(request.status, AlbumRequestStatus::Searching, "{method}");
        assert!(request.read_error.unwrap().contains(path), "{method}");
        setup.lidarr.recover();
        assert_eq!(setup.poll().await.read_error, None);
    }
}

#[tokio::test]
async fn second_user_sees_already_on_its_way_and_nothing_is_written() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, true, false);
    setup.confirm().await;
    setup.seed(BOB, &one());
    let writes = setup.writes().len();

    let waiting = setup.summary_as(BOB).await;
    assert_eq!(waiting.existing_albums.len(), 1);

    setup.lidarr.with(|d| d.queue = vec![queue_item(11)]);
    let response = setup.post_as(BOB, "/confirm-summary", json!({})).await;
    let text = response.text().await.unwrap();
    assert!(!text.contains(ALICE));
    let summary: ConfirmSummary = serde_json::from_str(&text).unwrap();
    assert_eq!(actions(&summary), [("rg-1", PlanAction::AlreadyOnItsWay)]);
    assert!(summary.existing_albums.is_empty());
    assert!(summary.unmonitored_artists.is_empty());

    setup.confirm_as(BOB, json!({})).await;
    assert_eq!(
        setup.saved_for(BOB).requests[0].status,
        AlbumRequestStatus::Downloading
    );

    setup.lidarr.with(|d| d.queue.clear());
    setup.files(10);
    setup.seed("carol", &one());
    assert_eq!(
        actions(&setup.summary_as("carol").await),
        [("rg-1", PlanAction::AlreadyDownloaded)]
    );
    setup.confirm_as("carol", json!({})).await;
    assert_eq!(setup.writes().len(), writes);
}

#[tokio::test]
async fn two_users_confirm_one_after_the_other() {
    let setup = setup(two()).await;
    setup.seed(
        BOB,
        &session(vec![
            group("c", Some(candidate("rg-3", "ar-2"))),
            group("d", Some(candidate("rg-4", "ar-2"))),
        ]),
    );
    existing(&setup.lidarr, true, false);
    setup.lidarr.with(|d| {
        d.artists.push(lidarr_artist(2, "ar-2"));
        d.albums.push(lidarr_album(21, 2, "rg-3", 0, false));
        d.albums.push(lidarr_album(22, 2, "rg-4", 0, false));
    });
    let alice = setup.summary().await.plan_id;
    let bob = setup.summary_as(BOB).await.plan_id;
    let held = setup.state.store.lidarr_lock().await;
    setup
        .accepted(ALICE, "/confirm", json!({ "planId": alice }))
        .await;
    setup
        .accepted(BOB, "/confirm", json!({ "planId": bob }))
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(setup.writes().is_empty());

    drop(held);
    setup.idle().await;
    setup.idle_as(BOB).await;

    let searched: Vec<i64> = setup
        .written("searchAlbums")
        .iter()
        .map(|body| body["albumIds"][0].as_i64().unwrap())
        .collect();
    assert!(
        searched == [11, 12, 21, 22] || searched == [21, 22, 11, 12],
        "{searched:?}"
    );
}

#[derive(Default)]
struct Disk {
    saved: Vec<AlbumRequest>,
    count: usize,
    log: Vec<String>,
}

struct CrashingJournal<'a> {
    disk: Mutex<Disk>,
    point: usize,
    persisted: bool,
    lidarr: &'a FakeLidarr,
}

impl<'a> CrashingJournal<'a> {
    fn new(
        lidarr: &'a FakeLidarr,
        saved: Vec<AlbumRequest>,
        point: usize,
        persisted: bool,
    ) -> Self {
        let disk = Disk {
            saved,
            ..Disk::default()
        };
        Self {
            disk: Mutex::new(disk),
            point,
            persisted,
            lidarr,
        }
    }
}

impl Journal for CrashingJournal<'_> {
    fn record<'a>(&'a self, changed: &'a [AlbumRequest]) -> BoxFuture<'a, Result<(), String>> {
        let writes = self.lidarr.with(|d| d.writes.len());
        let mut disk = self.disk.lock().unwrap();
        disk.count += 1;
        let step = serde_json::to_value(changed[0].step).unwrap();
        disk.log
            .push(format!("{}:{writes}", step.as_str().unwrap()));
        if disk.count < self.point || (disk.count == self.point && self.persisted) {
            for request in changed {
                for saved in &mut disk.saved {
                    if saved.musicbrainz_id == request.musicbrainz_id {
                        *saved = request.clone();
                    }
                }
            }
        }
        let result = if disk.count >= self.point {
            Err("disk full".to_string())
        } else {
            Ok(())
        };
        Box::pin(std::future::ready(result))
    }
}

fn queued(mbid: &str) -> AlbumRequest {
    AlbumRequest {
        musicbrainz_id: mbid.into(),
        add_artist: Some(LidarrOptionIds {
            root_folder_path: "/music/".into(),
            quality_profile_id: 2,
            metadata_profile_id: 3,
        }),
        lidarr_album_id: None,
        ..interrupted(AlbumRequestStatus::Pending, AlbumRequestStep::Queued)
    }
}

fn ids() -> Vec<String> {
    vec!["rg-1".into(), "rg-2".into()]
}

async fn run(setup: &Setup, journal: &CrashingJournal<'_>) -> Option<String> {
    let requests = journal.disk.lock().unwrap().saved.clone();
    run_requests(
        setup.state.downloads.as_ref(),
        setup.clock.as_ref(),
        journal,
        requests,
        &ids(),
    )
    .await
}

#[tokio::test]
async fn saves_a_step_before_and_after_every_write() {
    let setup = setup(one()).await;
    let journal = CrashingJournal::new(&setup.lidarr, vec![queued("rg-1")], usize::MAX, true);

    assert_eq!(run(&setup, &journal).await, None);

    assert_eq!(
        journal.disk.lock().unwrap().log,
        [
            "addingArtist:0",
            "waitingForArtist:1",
            "waitingForArtist:1",
            "monitoring:1",
            "readyToSearch:2",
            "searching:2",
            "done:3",
        ]
    );
}

#[tokio::test]
async fn never_sends_a_duplicate_write_after_a_crash() {
    for persisted in [true, false] {
        let mut point = 1;
        while point < 40 {
            let setup = setup(one()).await;
            let start = vec![queued("rg-1"), queued("rg-2")];
            let first = CrashingJournal::new(&setup.lidarr, start, point, persisted);
            run(&setup, &first).await;
            let (mut saved, count) = {
                let disk = first.disk.lock().unwrap();
                (disk.saved.clone(), disk.count)
            };
            let before = setup.writes().len();
            recover_interrupted(&mut saved);
            assert_eq!(setup.writes().len(), before);
            let second = CrashingJournal::new(&setup.lidarr, saved, usize::MAX, true);
            assert_eq!(run(&setup, &second).await, None);
            if count < point {
                break;
            }

            assert!(setup.written("addArtist").len() <= 1, "add at {point}");
            for method in ["searchAlbums", "setAlbumMonitored"] {
                let sent: Vec<String> =
                    setup.written(method).iter().map(Value::to_string).collect();
                let mut unique = sent.clone();
                unique.sort();
                unique.dedup();
                assert_eq!(unique.len(), sent.len(), "{method} at {point}");
            }
            for request in &second.disk.lock().unwrap().saved {
                assert!(
                    matches!(
                        request.status,
                        AlbumRequestStatus::Searching | AlbumRequestStatus::SearchUnknown
                    ),
                    "status at {point}: {:?}",
                    request.status
                );
            }
            point += 1;
        }
        assert!(point > 10);
    }
}

#[tokio::test]
async fn sends_nothing_after_a_save_fails() {
    let setup = setup(one()).await;
    let start = vec![queued("rg-1"), queued("rg-2")];
    let journal = CrashingJournal::new(&setup.lidarr, start, 1, false);

    let stopped = run(&setup, &journal).await.unwrap();

    assert!(setup.writes().is_empty());
    assert!(stopped.contains("disk full"));
    assert!(
        journal
            .disk
            .lock()
            .unwrap()
            .saved
            .iter()
            .all(|r| r.step == AlbumRequestStep::Queued)
    );
}

#[tokio::test]
async fn ignores_approvals_that_name_nothing() {
    let setup = setup(one()).await;
    existing(&setup.lidarr, false, false);

    setup
        .confirm_with(serde_json::to_value(Approvals::default()).unwrap())
        .await;

    assert_eq!(setup.statuses(), [AlbumRequestStatus::NeedsApproval]);
}
