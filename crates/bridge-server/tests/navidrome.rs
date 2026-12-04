mod support;

use std::net::SocketAddr;
use std::time::Duration;

use bridge_core::model::LibraryQuery;
use bridge_server::error::ClientError;
use bridge_server::navidrome::{Library, NavidromeClient, TIMEOUT};
use serde_json::json;
use support::fake_navidrome::{FakeNavidrome, Scripted, failed, ok};
use tokio::net::TcpListener;
use url::Url;

const HEADER: &str = "x-authentik-username";
const USER: &str = "testuser";
const SECRET: &str = "very-secret-password";

fn client(url: &Url) -> NavidromeClient {
    NavidromeClient::new(url, HEADER).unwrap()
}

async fn setup() -> (FakeNavidrome, NavidromeClient) {
    let (fake, url) = FakeNavidrome::start().await;
    let client = client(&url);
    (fake, client)
}

fn query(text: &str) -> LibraryQuery {
    LibraryQuery {
        text: text.to_string(),
        limit: 50,
    }
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[tokio::test]
async fn searches_for_songs() {
    let (fake, client) = setup().await;
    let songs = client.search(USER, &query("Queen")).await.unwrap();
    assert_eq!(songs.len(), 2);
    assert_eq!(songs[0].id, "nd-s1");
    assert_eq!(songs[0].title, "Bohemian Rhapsody");
    assert_eq!(songs[0].artist, "Queen");
    assert_eq!(songs[0].album, "A Night at the Opera");
    assert_eq!(songs[0].album_id, "nd-a1");
    assert_eq!(songs[0].duration_s, 354);
    assert_eq!(songs[0].track, Some(11));
    assert_eq!(songs[0].disc, Some(1));
    assert_eq!(songs[0].musicbrainz_id.as_deref(), Some("mbid-1"));
    assert_eq!(songs[1].track, None);
    assert_eq!(songs[1].musicbrainz_id, None);
    assert_eq!(fake.seen()[0].value("query"), Some("Queen"));
    assert_eq!(fake.seen()[0].value("songCount"), Some("50"));
}

#[tokio::test]
async fn returns_isrc_as_list_or_single_text() {
    let (_fake, client) = setup().await;
    let songs = client.search(USER, &query("Queen")).await.unwrap();
    assert_eq!(songs[0].isrcs, ["GBUM71029604"]);
    assert_eq!(songs[1].isrcs, ["GBUM71029605"]);
}

#[tokio::test]
async fn search_without_results_is_empty() {
    let (fake, client) = setup().await;
    fake.always(Scripted::new(200, ok(json!({ "searchResult3": {} }))));
    assert_eq!(client.search(USER, &query("x")).await.unwrap(), []);
}

#[tokio::test]
async fn creates_a_playlist() {
    let (_fake, client) = setup().await;
    let created = client
        .create_playlist(USER, "Test Playlist", &ids(&["nd-s2", "nd-s1", "nd-s2"]))
        .await
        .unwrap();
    assert!(!created.id.is_empty());
    assert_eq!(created.song_ids, ["nd-s2", "nd-s1", "nd-s2"]);

    let playlists = client.list_playlists(USER).await.unwrap();
    assert!(playlists.contains(&(
        created.id,
        "Test Playlist".to_string(),
        USER.to_string(),
        false
    )));
}

#[tokio::test]
async fn updates_an_existing_playlist_in_place() {
    let (_fake, client) = setup().await;
    let created = client
        .create_playlist(USER, "Update Test", &ids(&["nd-s1"]))
        .await
        .unwrap();
    let count = client.list_playlists(USER).await.unwrap().len();

    client
        .replace_songs(USER, &created.id, &ids(&["nd-s3", "nd-s1", "nd-s2"]))
        .await
        .unwrap();

    let read = client
        .get_playlist(USER, &created.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.id, created.id);
    assert_eq!(read.song_ids, ["nd-s3", "nd-s1", "nd-s2"]);
    assert_eq!(client.list_playlists(USER).await.unwrap().len(), count);
}

#[tokio::test]
async fn a_missing_playlist_is_not_found() {
    let (_fake, client) = setup().await;
    assert_eq!(client.get_playlist(USER, "nope").await.unwrap(), None);
    assert_eq!(
        client.replace_songs(USER, "nope", &ids(&["nd-s1"])).await,
        Err(ClientError::NotFound)
    );
}

#[tokio::test]
async fn replace_updates_by_id_without_a_name() {
    let (fake, client) = setup().await;
    fake.always(Scripted::new(
        200,
        ok(json!({ "playlist": { "id": "pl-1", "name": "Updated" } })),
    ));
    client
        .replace_songs(USER, "pl-1", &ids(&["song-1", "song-2"]))
        .await
        .unwrap();
    let last = fake.seen().pop().unwrap();
    assert_eq!(last.value("playlistId"), Some("pl-1"));
    assert_eq!(last.values("songId"), ["song-1", "song-2"]);
    assert_eq!(last.value("name"), None);
}

#[tokio::test]
async fn create_never_looks_up_a_playlist_by_name() {
    let (fake, client) = setup().await;
    let first = client
        .create_playlist(USER, "My Playlist", &ids(&["song-1"]))
        .await
        .unwrap();
    let before = fake.seen().len();
    let second = client
        .create_playlist(USER, "My Playlist", &ids(&["song-1"]))
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    let seen = fake.seen().split_off(before);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].uri, "/rest/createPlaylist");
    assert_eq!(seen[0].value("playlistId"), None);
}

#[tokio::test]
async fn sends_every_request_as_a_form_post_without_anything_in_the_url() {
    let (fake, client) = setup().await;
    client.search(USER, &query("Queen")).await.unwrap();
    client.list_playlists(USER).await.unwrap();
    let many: Vec<String> = (0..500).map(|i| format!("song-{i}")).collect();
    client.create_playlist(USER, "New", &many).await.unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 3);
    for entry in &seen {
        assert_eq!(entry.method, "POST");
        assert!(!entry.uri.contains('?'));
        assert!(
            entry
                .header("content-type")
                .unwrap()
                .contains("application/x-www-form-urlencoded")
        );
    }
    assert_eq!(seen[2].values("songId").len(), 500);
}

#[tokio::test]
async fn navidrome_sends_user_header_and_no_password() {
    let (fake, url) = FakeNavidrome::start().await;
    let client = NavidromeClient::new(&url, "x-remote-user").unwrap();
    client.list_playlists("alice").await.unwrap();
    client.list_playlists("Émilie").await.unwrap();
    let seen = fake.seen();
    assert_eq!(seen[0].header("x-remote-user"), Some("alice"));
    assert_eq!(seen[0].value("u"), Some("alice"));
    assert_eq!(seen[0].value("c"), Some("cadence-bridge"));
    assert_eq!(seen[0].value("v"), Some("1.16.1"));
    assert_eq!(seen[0].value("f"), Some("json"));
    for name in ["p", "t", "s", "apiKey"] {
        assert_eq!(seen[0].value(name), None, "{name}");
    }
    assert_eq!(seen[0].header("authorization"), None);
    assert_eq!(
        seen[1].headers["x-remote-user"].as_bytes(),
        "Émilie".as_bytes()
    );
    assert_eq!(seen[1].value("u"), Some("Émilie"));
}

#[tokio::test]
async fn a_user_that_cannot_be_a_header_is_refused_without_a_request() {
    let (fake, client) = setup().await;
    let error = client.list_playlists("a\nb").await.unwrap_err();
    assert!(matches!(error, ClientError::NotApplied(_)));
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn create_and_replace_refuse_an_empty_song_list_without_a_request() {
    let (fake, client) = setup().await;
    let created = client.create_playlist(USER, "Empty", &[]).await;
    assert!(matches!(created, Err(ClientError::NotApplied(_))));
    let replaced = client.replace_songs(USER, "pl-1", &[]).await;
    assert!(matches!(replaced, Err(ClientError::NotApplied(_))));
    let nameless = client.replace_songs(USER, "", &ids(&["song-1"])).await;
    assert!(matches!(nameless, Err(ClientError::NotApplied(_))));
    assert!(fake.seen().is_empty());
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

async fn failure(client: &NavidromeClient) -> ClientError {
    let error = client
        .replace_songs("listener", "pl-1", &ids(&["song-1"]))
        .await
        .unwrap_err();
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains(SECRET), "{shown}");
    assert!(!shown.contains("<html"), "{shown}");
    assert!(!shown.contains("t="), "{shown}");
    error
}

#[tokio::test]
async fn classifies_failures() {
    let html = format!("<html>{SECRET}");
    let cases = [
        (
            "HTTP 400",
            400,
            "<html>no</html>".to_string(),
            Kind::NotApplied,
        ),
        (
            "HTTP 404",
            404,
            "<html>no</html>".to_string(),
            Kind::NotApplied,
        ),
        ("HTTP 401", 401, html.clone(), Kind::Unauthorized),
        ("HTTP 403", 403, html.clone(), Kind::Unauthorized),
        ("a Subsonic error", 200, failed(0, &html), Kind::NotApplied),
        ("error code 40", 200, failed(40, &html), Kind::Unauthorized),
        ("error code 50", 200, failed(50, &html), Kind::Unauthorized),
        ("error code 70", 200, failed(70, &html), Kind::NotFound),
        (
            "HTTP 500",
            500,
            "<html>no</html>".to_string(),
            Kind::Unknown,
        ),
        (
            "an HTML page",
            200,
            "<html>login</html>".to_string(),
            Kind::Unknown,
        ),
        (
            "an answer without a playlist",
            200,
            ok(json!({})),
            Kind::Unknown,
        ),
        (
            "a song without an ID",
            200,
            ok(json!({ "playlist": { "id": "pl-1", "name": "n", "entry": [{}] } })),
            Kind::Unknown,
        ),
    ];
    for (label, status, body, expected) in cases {
        let (fake, client) = setup().await;
        fake.always(Scripted::new(status, body));
        assert_eq!(kind(&failure(&client).await), expected, "{label}");
    }
}

#[tokio::test]
async fn classifies_a_dropped_connection_as_unknown() {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            drop(socket);
        }
    });
    assert_eq!(kind(&failure(&client(&url)).await), Kind::Unknown);
}

#[tokio::test]
async fn refuses_redirects() {
    let (fake, client) = setup().await;
    let (other, other_url) = FakeNavidrome::start().await;
    for status in [302, 307] {
        let mut redirect = Scripted::new(status, "");
        redirect.location = Some(format!("{other_url}rest/createPlaylist"));
        fake.always(redirect);
        assert_eq!(kind(&failure(&client).await), Kind::Unknown);
    }
    assert!(other.seen().is_empty());
}

#[tokio::test]
async fn gives_up_after_the_timeout() {
    assert_eq!(TIMEOUT, Duration::from_secs(30));
    let (fake, url) = FakeNavidrome::start().await;
    let mut slow = Scripted::new(200, ok(json!({})));
    slow.delay = Duration::from_secs(5);
    fake.always(slow);
    let client = NavidromeClient::with_timeout(&url, HEADER, Duration::from_millis(100)).unwrap();
    assert_eq!(kind(&failure(&client).await), Kind::Unknown);
}

#[tokio::test]
async fn keeps_the_path_of_the_base_url() {
    let (fake, url) = FakeNavidrome::start().await;
    let nested = url.join("music/").unwrap();
    client(&nested).list_playlists(USER).await.unwrap();
    assert_eq!(fake.seen()[0].uri, "/music/rest/getPlaylists");
}

#[tokio::test]
async fn never_reads_a_failed_playlist_list_as_empty() {
    let (fake, client) = setup().await;
    fake.always(Scripted::new(200, ok(json!({}))));
    let error = client.list_playlists(USER).await.unwrap_err();
    assert!(error.to_string().contains("unreadable"));
    fake.always(Scripted::new(200, ok(json!({ "playlists": {} }))));
    assert!(client.list_playlists(USER).await.unwrap().is_empty());
}
