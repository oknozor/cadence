mod support;

use std::net::SocketAddr;
use std::time::Duration;

use bridge_core::lidarr_state::QueueItem;
use bridge_core::model::LidarrOptionIds;
use bridge_server::error::ClientError;
use bridge_server::lidarr::{Downloads, LidarrClient, LidarrNewArtist, TIMEOUT, lidarr_page};
use reqwest::Method;
use serde_json::{Value, json};
use support::fake_lidarr::{
    Failure, FailureKind, FakeLidarr, Scripted, lidarr_album, lidarr_artist, queue_item,
};
use tokio::net::TcpListener;
use url::Url;

const KEY: &str = "secret-api-key";

fn client(url: &Url) -> LidarrClient {
    LidarrClient::new(url, KEY).unwrap()
}

async fn setup() -> (FakeLidarr, LidarrClient) {
    let (fake, url) = FakeLidarr::start().await;
    let client = client(&url);
    (fake, client)
}

fn new_artist() -> LidarrNewArtist {
    LidarrNewArtist {
        foreign_artist_id: "mb".to_string(),
        artist_name: "Name".to_string(),
        root_folder_path: "/music/".to_string(),
        quality_profile_id: 2,
        metadata_profile_id: 3,
    }
}

fn sent(fake: &FakeLidarr) -> Vec<(String, String, Option<Value>)> {
    fake.seen()
        .into_iter()
        .map(|seen| (seen.method, seen.uri, seen.body))
        .collect()
}

fn uris(fake: &FakeLidarr) -> Vec<String> {
    fake.seen().into_iter().map(|seen| seen.uri).collect()
}

fn albums_of(queue: &[QueueItem]) -> Vec<i64> {
    queue.iter().map(|item| item.album_id).collect()
}

#[derive(Debug, PartialEq)]
enum Kind {
    NotApplied,
    Unknown,
    NotFound,
    Unauthorized,
}

fn kind(error: &ClientError) -> Kind {
    match error {
        ClientError::NotApplied(_) => Kind::NotApplied,
        ClientError::Unknown(_) => Kind::Unknown,
        ClientError::NotFound => Kind::NotFound,
        ClientError::Unauthorized => Kind::Unauthorized,
    }
}

fn assert_clean(error: &ClientError) {
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains(KEY), "{shown}");
    assert!(!shown.contains("<html"), "{shown}");
}

#[tokio::test]
async fn sends_exact_bodies_for_every_write() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::json(201, json!({ "id": 1 })),
        Scripted::json(202, json!([])),
        Scripted::json(201, json!({ "id": 2 })),
    ]);

    client.add_artist(&new_artist()).await.unwrap();
    client.set_album_monitored(&[5], true).await.unwrap();
    client.search_albums(&[5]).await.unwrap();

    assert_eq!(
        sent(&fake),
        [
            (
                "POST".to_string(),
                "/api/v1/artist".to_string(),
                Some(json!({
                    "foreignArtistId": "mb",
                    "artistName": "Name",
                    "rootFolderPath": "/music/",
                    "qualityProfileId": 2,
                    "metadataProfileId": 3,
                    "monitored": false,
                    "monitorNewItems": "none",
                    "addOptions": { "monitor": "none", "searchForMissingAlbums": false },
                }))
            ),
            (
                "PUT".to_string(),
                "/api/v1/album/monitor".to_string(),
                Some(json!({ "albumIds": [5], "monitored": true }))
            ),
            (
                "POST".to_string(),
                "/api/v1/command".to_string(),
                Some(json!({ "name": "AlbumSearch", "albumIds": [5] }))
            ),
        ]
    );
    for seen in fake.seen() {
        assert_eq!(seen.header("x-api-key"), Some(KEY));
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(seen.header("authorization"), None);
    }
}

#[tokio::test]
async fn gives_every_call_a_30_second_timeout() {
    assert_eq!(TIMEOUT, Duration::from_secs(30));
    let (fake, url) = FakeLidarr::start().await;
    fake.script([Scripted::json(200, json!({ "id": 4 }))]);
    assert_eq!(client(&url).get_artist(4).await.unwrap().id, 4);
    assert_eq!(uris(&fake), ["/api/v1/artist/4"]);

    let mut slow = Scripted::json(200, json!({ "id": 4 }));
    slow.delay = Duration::from_secs(5);
    fake.always(slow);
    let hasty = LidarrClient::with_timeout(&url, KEY, Duration::from_millis(50)).unwrap();
    let error = hasty.get_artist(4).await.unwrap_err();
    assert_eq!(kind(&error), Kind::Unknown);
    assert_clean(&error);
}

#[tokio::test]
async fn finds_an_artist_only_by_mbid() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::json(
            200,
            json!([{ "id": 9, "foreignArtistId": "other" }, { "id": 1, "foreignArtistId": "mb" }]),
        ),
        Scripted::json(200, json!([])),
    ]);

    assert_eq!(
        client.get_artist_by_mb_id("mb").await.unwrap().unwrap().id,
        1
    );
    assert_eq!(client.get_artist_by_mb_id("none").await.unwrap(), None);
    assert_eq!(uris(&fake)[0], "/api/v1/artist?mbId=mb");
}

#[tokio::test]
async fn reads_every_queue_page() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::json(
            200,
            json!({ "records": [queue_item(1)], "totalRecords": 2 }),
        ),
        Scripted::json(
            200,
            json!({ "records": [queue_item(2)], "totalRecords": 2 }),
        ),
    ]);

    assert_eq!(albums_of(&client.get_queue().await.unwrap()), [1, 2]);
    assert_eq!(
        uris(&fake),
        [
            "/api/v1/queue?page=1&pageSize=200",
            "/api/v1/queue?page=2&pageSize=200",
        ]
    );
}

#[tokio::test]
async fn stops_after_20_queue_pages_and_reports_it() {
    let (fake, client) = setup().await;
    fake.always(Scripted::json(
        200,
        json!({ "records": [queue_item(1)], "totalRecords": 100 }),
    ));

    let error = client.get_queue().await.unwrap_err();

    assert_eq!(kind(&error), Kind::Unknown);
    assert_eq!(fake.seen().len(), 20);
}

#[tokio::test]
async fn an_unreadable_queue_is_unknown() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::json(200, json!({ "records": [] })),
        Scripted::json(200, json!({ "totalRecords": 0 })),
    ]);

    for _ in 0..2 {
        assert_eq!(kind(&client.get_queue().await.unwrap_err()), Kind::Unknown);
    }
}

#[tokio::test]
async fn queue_items_keep_what_the_state_rules_read() {
    let (fake, client) = setup().await;
    fake.with(|data| {
        data.queue = vec![
            json!({ "id": 1, "title": "no album", "status": "downloading" }),
            json!({
                "id": 2,
                "albumId": 7,
                "title": "item",
                "status": "completed",
                "trackedDownloadStatus": "warning",
                "trackedDownloadState": "importBlocked",
                "errorMessage": "Broken",
                "statusMessages": [{ "title": "File", "messages": ["No match", "Too short"] }, {}],
            }),
        ];
    });

    assert_eq!(
        client.get_queue().await.unwrap(),
        [QueueItem {
            album_id: 7,
            status: "completed".to_string(),
            tracked_download_status: Some("warning".to_string()),
            tracked_download_state: Some("importBlocked".to_string()),
            error_message: Some("Broken".to_string()),
            status_messages: vec![
                "File".to_string(),
                "No match".to_string(),
                "Too short".to_string()
            ],
        }]
    );
}

#[tokio::test]
async fn types_a_failed_answer_without_leaking_secrets() {
    let html = format!("<html>{KEY}</html>");
    let redirect = |location: String| {
        let mut reply = Scripted::new(302, "");
        reply.location = Some(location);
        reply
    };
    let cases = [
        ("400", Scripted::new(400, &html), Kind::NotApplied),
        (
            "404",
            Scripted::json(404, json!({ "message": KEY })),
            Kind::NotApplied,
        ),
        ("500", Scripted::new(500, &html), Kind::Unknown),
        ("502", Scripted::new(502, ""), Kind::Unknown),
        ("401", Scripted::new(401, &html), Kind::Unauthorized),
        ("403", Scripted::new(403, &html), Kind::Unauthorized),
        (
            "redirect",
            redirect(format!("https://x/?k={KEY}")),
            Kind::Unknown,
        ),
        (
            "HTML page",
            Scripted::new(200, &html).typed("text/html; charset=utf-8"),
            Kind::Unknown,
        ),
        (
            "broken JSON",
            Scripted::new(200, "{").typed("application/json"),
            Kind::Unknown,
        ),
        (
            "plain text",
            Scripted::new(200, r#"{"id":1}"#).typed("text/plain"),
            Kind::Unknown,
        ),
        (
            "command without ID",
            Scripted::json(201, json!({ "name": "AlbumSearch" })),
            Kind::Unknown,
        ),
    ];
    for (label, reply, expected) in cases {
        let (fake, client) = setup().await;
        fake.always(reply);
        let error = client.search_albums(&[1]).await.unwrap_err();
        assert_eq!(kind(&error), expected, "{label}");
        assert_clean(&error);
        assert_eq!(fake.seen().len(), 1, "{label}");
    }
}

#[tokio::test]
async fn an_artist_without_an_id_is_unknown() {
    let (fake, client) = setup().await;
    fake.always(Scripted::json(201, json!({})));

    let added = client.add_artist(&new_artist()).await.unwrap_err();
    assert_eq!(kind(&added), Kind::Unknown);
    assert_eq!(
        kind(&client.get_artist(4).await.unwrap_err()),
        Kind::Unknown
    );
    assert_eq!(kind(&client.get_album(4).await.unwrap_err()), Kind::Unknown);
    assert_eq!(
        kind(&client.get_command(4).await.unwrap_err()),
        Kind::Unknown
    );
}

#[tokio::test]
async fn monitoring_accepts_an_empty_answer_but_not_a_web_page() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::new(202, ""),
        Scripted::new(200, "<html>").typed("text/html"),
        Scripted::new(202, "{").typed("application/json"),
    ]);

    client.set_album_monitored(&[1], true).await.unwrap();
    for _ in 0..2 {
        let error = client.set_album_monitored(&[1], true).await.unwrap_err();
        assert_eq!(kind(&error), Kind::Unknown);
        assert_clean(&error);
    }
}

#[tokio::test]
async fn types_no_answer_as_unknown() {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let client = client(&url);

    let error = client.set_album_monitored(&[1], true).await.unwrap_err();

    assert_eq!(kind(&error), Kind::Unknown);
    assert_clean(&error);
    assert!(!client.test_connection().await);
}

#[tokio::test]
async fn refuses_other_requests_before_sending() {
    let (fake, client) = setup().await;
    let cases = [
        (Method::DELETE, "/api/v1/artist/1"),
        (Method::PUT, "/api/v1/artist/1"),
        (Method::PUT, "/api/v1/artist"),
        (Method::POST, "/api/v1/album"),
        (Method::DELETE, "/api/v1/album/1"),
        (Method::GET, "/api/v1/artist/1/../../config"),
        (Method::GET, "/api/v1/artist/x"),
        (Method::GET, "/api/v1/artist?mbId=mb"),
    ];
    for (method, path) in cases {
        let error = client
            .send(method.clone(), path, &[], None)
            .await
            .unwrap_err();
        assert_eq!(kind(&error), Kind::NotApplied, "{method} {path}");
    }
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn reads_artists_albums_and_commands() {
    let (fake, client) = setup().await;
    fake.with(|data| {
        data.artists.push(lidarr_artist(1, "ar-1"));
        data.albums.push(lidarr_album(10, 1, "rg-1", 3, true));
    });

    assert_eq!(
        client.get_artist(1).await.unwrap(),
        lidarr_artist(1, "ar-1")
    );
    assert_eq!(
        client.get_albums_by_artist(1).await.unwrap(),
        [lidarr_album(10, 1, "rg-1", 3, true)]
    );
    client.set_album_monitored(&[10], false).await.unwrap();
    assert!(!client.get_album(10).await.unwrap().monitored);
    let command = client.search_albums(&[10]).await.unwrap();
    assert_eq!(client.get_command(command.id).await.unwrap(), command);
    assert_eq!(fake.written("searchAlbums"), [json!({ "albumIds": [10] })]);
    assert!(client.test_connection().await);
    assert_eq!(uris(&fake)[1], "/api/v1/album?artistId=1");
}

#[tokio::test]
async fn an_added_artist_is_prepared_after_a_read() {
    let (_fake, client) = setup().await;
    let mut request = new_artist();
    request.foreign_artist_id = "ar-1".to_string();

    let added = client.add_artist(&request).await.unwrap();

    assert!(!added.monitored);
    assert!(
        client
            .get_artist(added.id)
            .await
            .unwrap()
            .add_options
            .is_some()
    );
    assert!(
        client
            .get_artist(added.id)
            .await
            .unwrap()
            .add_options
            .is_none()
    );
    assert_eq!(
        client.get_albums_by_artist(added.id).await.unwrap().len(),
        2
    );
}

#[tokio::test]
async fn an_injected_failure_can_still_apply_the_write() {
    let (fake, client) = setup().await;
    let mut failure = Failure::once(FailureKind::Unknown);
    failure.applied = true;
    fake.fail("addArtist", failure);

    let error = client.add_artist(&new_artist()).await.unwrap_err();

    assert_eq!(kind(&error), Kind::Unknown);
    assert!(client.get_artist_by_mb_id("mb").await.unwrap().is_some());
    fake.fail("getQueue", Failure::once(FailureKind::Authentication));
    assert_eq!(
        kind(&client.get_queue().await.unwrap_err()),
        Kind::Unauthorized
    );
    fake.fail("getQueue", Failure::once(FailureKind::NotApplied));
    fake.recover();
    assert!(client.get_queue().await.unwrap().is_empty());
}

#[tokio::test]
async fn looks_up_an_album_by_release_group() {
    let (fake, client) = setup().await;
    fake.script([
        Scripted::json(
            200,
            json!([
                { "title": "Other", "foreignAlbumId": "rg-0" },
                {
                    "title": "Wanted",
                    "foreignAlbumId": "rg-9",
                    "artist": { "artistName": "Owner", "foreignArtistId": "ar-9" },
                },
            ]),
        ),
        Scripted::json(200, json!([{ "title": "Other", "foreignAlbumId": "rg-0" }])),
    ]);

    let album = client.lookup_album("rg-9").await.unwrap().unwrap();
    assert_eq!(album.id, 0);
    assert_eq!(album.title, "Wanted");
    let artist = album.artist.unwrap();
    assert_eq!(artist.artist_name, "Owner");
    assert_eq!(artist.foreign_artist_id, "ar-9");
    assert_eq!(client.lookup_album("rg-9").await.unwrap(), None);
    assert_eq!(uris(&fake)[0], "/api/v1/album/lookup?term=lidarr%3Arg-9");
}

#[tokio::test]
async fn options_resolved_by_name() {
    let (fake, client) = setup().await;
    let expected = LidarrOptionIds {
        root_folder_path: "/music/".to_string(),
        quality_profile_id: 2,
        metadata_profile_id: 3,
    };

    for root in ["/music", "/music/", "Music"] {
        let found = client.resolve_options(root, "Lossless", "Chosen").await;
        assert_eq!(found, Ok(expected.clone()), "{root}");
    }
    assert!(fake.seen().iter().all(|seen| seen.method == "GET"));
}

#[tokio::test]
async fn unknown_profile_name_is_a_clear_error() {
    let (fake, client) = setup().await;
    let cases = [
        (
            "/films",
            "Lossless",
            "Chosen",
            "root folder",
            "/films",
            "LIDARR_ROOT_FOLDER",
        ),
        (
            "/music",
            "Best",
            "Chosen",
            "quality profile",
            "Best",
            "LIDARR_QUALITY_PROFILE",
        ),
        (
            "/music",
            "Lossless",
            "None",
            "metadata profile",
            "None",
            "LIDARR_METADATA_PROFILE",
        ),
    ];
    for (root, quality, metadata, what, name, variable) in cases {
        let error = client
            .resolve_options(root, quality, metadata)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ClientError::NotApplied(format!(
                "Lidarr has no {what} named \"{name}\". Ask the administrator to fix {variable}."
            ))
        );
    }

    fake.with(|data| data.root_folders[0].accessible = false);
    let error = client
        .resolve_options("/music", "Lossless", "Chosen")
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ClientError::NotApplied(
            "Lidarr cannot reach the root folder \"/music/\". Ask the administrator to check it."
                .to_string()
        )
    );
}

#[test]
fn lidarr_page_for_known_and_unknown_album() {
    for base in ["https://lidarr.test", "https://lidarr.test/"] {
        assert_eq!(
            lidarr_page(base, true, "rg-1"),
            "https://lidarr.test/album/rg-1"
        );
        assert_eq!(
            lidarr_page(base, false, "rg-1"),
            "https://lidarr.test/add/search?term=lidarr%3Arg-1"
        );
    }
    assert_eq!(
        lidarr_page("https://host.test/lidarr", true, "a/b?c"),
        "https://host.test/lidarr/album/a%2Fb%3Fc"
    );
}
