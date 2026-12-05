use std::time::Duration;

use cadence_core::{
    model::bridge::{
        AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Approvals, ConfirmSummary,
        LidarrOptionSelection, SearchMode, SearchRequest, SessionView, SyncApproval, SyncApprovals,
        SyncMode, SyncPreview, SyncStatus,
    },
    services::bridge_client::{BridgeClient, BridgeError},
    state::BridgeSettings,
};
use reqwest::{Client, Method};
use serde_json::{Value, json};

const URL_VARIABLE: &str = "CADENCE_BRIDGE_URL";
const MAIN: &str = "demo-pl-1";
const OTHER: &str = "demo-pl-3";
const UNKNOWN: &str = "not-imported";
const WALL: &str = "sa-4";
const POLLS: usize = 60;
const POLL_PAUSE: Duration = Duration::from_millis(250);

async fn call(url: &str, method: Method, path: &str, token: Option<&str>, body: Value) -> Value {
    let mut request = Client::new()
        .request(method, format!("{}/api/{path}", url.trim_end_matches('/')))
        .json(&body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.expect("the backend answers");
    assert!(
        response.status().is_success(),
        "{path}: {}",
        response.status()
    );
    response.json().await.expect("the backend answers in JSON")
}

fn client(url: &str, token: &str) -> BridgeClient {
    BridgeClient::new(&BridgeSettings {
        url: url.to_string(),
        token: token.to_string(),
    })
    .unwrap()
}

fn refusal<T>(answer: Result<T, BridgeError>) -> BridgeError {
    answer.err().expect("the backend refuses")
}

async fn session(client: &BridgeClient, playlist: &str) -> SessionView {
    client
        .session(playlist)
        .await
        .unwrap()
        .expect("the playlist is imported")
}

async fn completed(client: &BridgeClient, playlist: &str) -> Vec<AlbumRequest> {
    for _ in 0..POLLS {
        let requests = client.request_status(playlist).await.unwrap();
        let done = requests.iter().all(|request| {
            request.status == AlbumRequestStatus::Completed
                && request.step == AlbumRequestStep::Done
        });
        if done && !session(client, playlist).await.requesting {
            return requests;
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
    panic!(
        "the requests did not complete: {:?}",
        client.request_status(playlist).await
    );
}

fn every_approval(preview: &SyncPreview) -> SyncApprovals {
    let mut approvals = SyncApprovals::default();
    for approval in &preview.required_approvals {
        match approval {
            SyncApproval::Recreate => approvals.recreate = true,
            SyncApproval::Shrink => approvals.shrink = true,
            SyncApproval::RemoveManual => approvals.remove_manual = true,
            SyncApproval::CreateAnyway => approvals.create_anyway = true,
        }
    }
    approvals
}

#[tokio::test]
#[ignore = "needs a running Playlist Bridge with BRIDGE_DEV_USER, set CADENCE_BRIDGE_URL"]
async fn runs_a_playlist_against_a_running_backend() {
    let url = std::env::var(URL_VARIABLE).expect("CADENCE_BRIDGE_URL is set");
    call(&url, Method::POST, "connect", None, json!({"demo": true})).await;
    let created = call(
        &url,
        Method::POST,
        "tokens",
        None,
        json!({"name": "Cadence test"}),
    )
    .await;
    let token = created["token"].as_str().expect("a token is returned");
    let client = client(&url, token);

    let status = client.status().await.unwrap();
    assert!(status.demo, "the test only runs in demo mode");
    assert!(status.spotify_connected);
    assert!(!status.username.is_empty());
    assert!(!client.spotify_auth_url().await.unwrap().url.is_empty());
    let playlists = client.playlists().await.unwrap();
    let name = |id: &str| {
        playlists
            .iter()
            .find(|playlist| playlist.id == id)
            .expect("the demo playlist is listed")
            .name
            .clone()
    };

    let imported = client.import_playlist(MAIN, &name(MAIN)).await.unwrap();
    assert_eq!(imported.tracks.len(), 5);
    assert!(!imported.album_groups.is_empty());
    client.import_playlist(OTHER, &name(OTHER)).await.unwrap();
    let main = session(&client, MAIN).await;
    let other = session(&client, OTHER).await;
    assert_eq!(main.playlist_id.as_deref(), Some(MAIN));
    assert_eq!(other.playlist_id.as_deref(), Some(OTHER));
    assert_eq!(client.bridges().await.unwrap().len(), 2);
    assert_eq!(client.refresh_bridges().await.unwrap().len(), 2);

    let doubtful = other
        .matches
        .iter()
        .find(|found| found.doubtful)
        .expect("the demo has a doubtful match");
    for accepted in [false, true] {
        let decided = client
            .decide_match(OTHER, doubtful.position, accepted)
            .await
            .unwrap();
        let found = decided
            .matches
            .iter()
            .find(|found| found.position == doubtful.position)
            .unwrap();
        assert_eq!(found.user_accepted, Some(accepted));
    }

    for group in &main.album_groups {
        let id = group.spotify_album_id.as_str();
        let searched = client
            .search_albums(MAIN, id, &SearchRequest::default())
            .await
            .unwrap();
        let release = searched
            .candidates
            .first()
            .expect("the search finds a release")
            .musicbrainz_id
            .clone();
        let list = client.track_list(MAIN, id, &release, None).await.unwrap();
        assert!(!list.tracks.is_empty());
        let edition = list.editions.first().expect("the release has an edition");
        let chosen = client
            .track_list(MAIN, id, &release, Some(&edition.id))
            .await
            .unwrap();
        assert_eq!(chosen.edition_id.as_deref(), Some(edition.id.as_str()));
        let cleared = client.select_album(MAIN, id, None).await.unwrap();
        assert_eq!(cleared.selected_candidate_id, None);
        let selected = client.select_album(MAIN, id, Some(&release)).await.unwrap();
        assert_eq!(
            selected.selected_candidate_id.as_deref(),
            Some(release.as_str())
        );
        let linked = client.lidarr_page(MAIN, id).await.unwrap();
        assert!(linked.url.ends_with(&release), "{}", linked.url);
        assert!(client.skip_album(MAIN, id, true).await.unwrap().skipped);
        assert!(!client.skip_album(MAIN, id, false).await.unwrap().skipped);
        client.select_album(MAIN, id, Some(&release)).await.unwrap();
    }

    let by_artist = SearchRequest {
        mode: SearchMode::Artist,
        ..Default::default()
    };
    let searched = client
        .search_albums(OTHER, "sa-9", &by_artist)
        .await
        .unwrap();
    assert_eq!(searched.last_search.unwrap().mode, SearchMode::Artist);
    assert!(!searched.candidates.is_empty());
    let by_id = |text: &str| SearchRequest {
        mode: SearchMode::Mbid,
        mbid: Some(text.to_string()),
        ..Default::default()
    };
    let link = "https://musicbrainz.org/release/00000000-0000-0000-0000-000000000000";
    let searched = client
        .search_albums(OTHER, "sa-9", &by_id(link))
        .await
        .unwrap();
    let last = searched.last_search.unwrap();
    assert_eq!((last.mode, last.found), (SearchMode::Mbid, 0));
    let invalid = refusal(
        client
            .search_albums(OTHER, "sa-9", &by_id("not an id"))
            .await,
    );
    assert_eq!(invalid.status, Some(400));

    let options = client.lidarr_options().await.unwrap();
    let selection = LidarrOptionSelection {
        root_folder_id: options.root_folders[0].id,
        quality_profile_id: options.quality_profiles[0].id,
        metadata_profile_id: options.metadata_profiles[0].id,
    };
    client.save_lidarr_options(MAIN, &selection).await.unwrap();
    assert_eq!(session(&client, MAIN).await.lidarr_options, Some(selection));

    let summary = client.confirm_summary(MAIN).await.unwrap();
    assert!(summary.albums.iter().any(|album| {
        album.group_ids.iter().any(|group| group == WALL) && !album.already_requested
    }));
    let approvals = Approvals::default();
    let stale = refusal(client.confirm(MAIN, "stale", &approvals).await);
    let fresh: ConfirmSummary = stale.conflict("summary").expect("a new summary comes back");
    assert_eq!(fresh.plan_id, summary.plan_id);
    assert!(session(&client, MAIN).await.requested_albums.is_empty());

    let requests = client
        .confirm(MAIN, &summary.plan_id, &approvals)
        .await
        .unwrap();
    assert_eq!(requests.len(), summary.albums.len());
    let requests = completed(&client, MAIN).await;
    let release = requests[0].musicbrainz_id.clone();
    assert_eq!(
        refusal(client.retry_search(MAIN, &release).await).status,
        Some(409)
    );
    assert_eq!(client.resume(MAIN).await.unwrap().len(), requests.len());
    completed(&client, MAIN).await;
    client.check_lidarr(MAIN).await.unwrap();
    client.rematch(MAIN).await.unwrap();

    let preview = client.sync_preview(MAIN).await.unwrap();
    assert_eq!(preview.mode, SyncMode::Create);
    assert_eq!(preview.add_count, 5);
    assert_eq!(preview.blocked, None);
    let stale = refusal(client.sync(MAIN, "stale", &every_approval(&preview)).await);
    assert_eq!(stale.status, Some(409));
    let preview: SyncPreview = stale.conflict("preview").expect("a new preview comes back");
    let synced = client
        .sync(MAIN, &preview.preview_id, &every_approval(&preview))
        .await
        .unwrap();
    assert_eq!(synced.status, SyncStatus::Synced);
    assert_eq!(synced.matched_tracks, 5);
    assert_eq!(
        session(&client, MAIN).await.navidrome_playlist_id,
        Some(synced.playlist_id.clone())
    );
    let preview = client.sync_preview(MAIN).await.unwrap();
    assert_eq!(preview.mode, SyncMode::Update);
    let again = client
        .sync(MAIN, &preview.preview_id, &every_approval(&preview))
        .await
        .unwrap();
    assert_eq!(again.status, SyncStatus::Unchanged);

    let left = client.remove_bridge(OTHER).await.unwrap();
    assert!(left.iter().all(|bridge| bridge.playlist_id != OTHER));
    for playlist in [OTHER, UNKNOWN] {
        assert_eq!(refusal(client.session(playlist).await).status, Some(409));
    }

    call(
        &url,
        Method::DELETE,
        "tokens/current",
        Some(token),
        json!({}),
    )
    .await;
    let revoked = refusal(client.status().await);
    assert_eq!(revoked.status, Some(401));
    assert!(revoked.message.contains("Settings"));
}
