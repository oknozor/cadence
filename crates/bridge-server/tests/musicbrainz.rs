mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bridge_core::candidates::{AlbumCandidate, VARIOUS_ARTISTS_MBID};
use bridge_core::tracklist::ReleaseTrack;
use bridge_server::error::ClientError;
use bridge_server::musicbrainz::{
    Catalog, MUSICBRAINZ_INTERVAL, MusicBrainzClient, find_release_group,
};
use bridge_server::rate_limit::RateLimiter;
use serde_json::{Value, json};
use support::fake_musicbrainz::{FakeClock, FakeMusicBrainz, Reply};

const CONTACT: &str = "admin@cadence.test";
const ARTIST: &str = "0383dadf-2a4e-4d10-a46a-e9e041da8eb3";
const GROUP: &str = "6b9a9f0e-6a1b-3c8e-9d53-1b6f2a3c4d5e";
const RELEASE: &str = "b84ee12a-09ef-421b-82de-0441a926375b";

async fn setup() -> (FakeMusicBrainz, Arc<FakeClock>, MusicBrainzClient) {
    let (fake, url) = FakeMusicBrainz::start().await;
    let clock = Arc::new(FakeClock::default());
    let limiter = Arc::new(RateLimiter::with_clock(MUSICBRAINZ_INTERVAL, clock.clone()));
    let client = MusicBrainzClient::new(&url, CONTACT, limiter).unwrap();
    (fake, clock, client)
}

fn group(id: &str, extra: Value) -> Value {
    let mut value = json!({ "id": id, "title": format!("Title {id}"), "primary-type": "Album" });
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    value
}

fn recording(releases: Value) -> Value {
    json!({ "id": "rec", "releases": releases })
}

fn credit(name: &str, id: &str) -> Value {
    json!([{ "name": name, "artist": { "id": id, "name": name } }])
}

fn recordings(count: u32, list: Vec<Value>) -> Reply {
    Reply::json(json!({ "count": count, "recordings": list }))
}

fn groups(list: Vec<Value>) -> Reply {
    Reply::json(json!({ "release-groups": list }))
}

fn ids(candidates: &[AlbumCandidate]) -> Vec<&str> {
    candidates
        .iter()
        .map(|c| c.musicbrainz_id.as_str())
        .collect()
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

#[tokio::test]
async fn identifies_the_app_with_its_version_and_contact() {
    let (fake, _clock, client) = setup().await;
    client.search_by_isrc("GBUM71029604").await.unwrap();
    let seen = &fake.seen()[0];
    assert_eq!(
        seen.headers["user-agent"],
        format!("cadence-bridge/{} ( {CONTACT} )", env!("CARGO_PKG_VERSION")).as_str()
    );
    assert_eq!(seen.headers["accept"], "application/json");
}

#[tokio::test(start_paused = true)]
async fn waits_between_requests_including_simultaneous_calls() {
    assert_eq!(MUSICBRAINZ_INTERVAL, ms(1100));
    let limiter = RateLimiter::new(MUSICBRAINZ_INTERVAL);
    let start = tokio::time::Instant::now();
    let turn = || async {
        limiter.acquire().await;
        start.elapsed()
    };
    let times = tokio::join!(turn(), turn(), turn());
    assert_eq!(times, (ms(0), ms(1100), ms(2200)));
}

#[tokio::test]
async fn keeps_the_spacing_for_calls_made_one_after_another() {
    let (_fake, clock, client) = setup().await;
    client.search_by_isrc("GBUM71029604").await.unwrap();
    client.search_by_isrc("USAT20701447").await.unwrap();
    assert_eq!(clock.waits(), [ms(1100)]);
}

#[tokio::test]
async fn musicbrainz_two_users_share_one_rate_limit() {
    let (fake, url) = FakeMusicBrainz::start().await;
    let limiter = Arc::new(RateLimiter::new(Duration::from_secs(1)));
    let first = MusicBrainzClient::new(&url, CONTACT, limiter.clone()).unwrap();
    let second = MusicBrainzClient::new(&url, CONTACT, limiter).unwrap();
    let start = Instant::now();
    let (a, b) = tokio::join!(
        first.search_recordings("Queen", "One"),
        second.search_recordings("Queen", "Two")
    );
    a.unwrap();
    b.unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(fake.seen().len(), 2);
}

#[tokio::test]
async fn retries_after_the_time_it_is_told() {
    let (fake, clock, client) = setup().await;
    fake.then(Reply::busy(503, Some("5")));
    client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(fake.seen().len(), 2);
    assert!(clock.waits().contains(&ms(5000)));
}

#[tokio::test]
async fn caps_retry_after_at_30_seconds() {
    let (fake, clock, client) = setup().await;
    fake.then(Reply::busy(429, Some("600")));
    client.search_by_isrc("GBUM71029604").await.unwrap();
    assert!(clock.waits().contains(&ms(30000)));
    assert!(!clock.waits().contains(&ms(600000)));
}

#[tokio::test]
async fn waits_2_seconds_without_a_usable_retry_after() {
    for value in [None, Some("soon"), Some("-4")] {
        let (fake, clock, client) = setup().await;
        fake.then(Reply::busy(503, value));
        client.search_by_isrc("GBUM71029604").await.unwrap();
        assert!(clock.waits().contains(&ms(2000)), "{value:?}");
    }
}

#[tokio::test]
async fn stops_after_3_retries_and_reports_the_status() {
    let (fake, _clock, client) = setup().await;
    fake.always(Reply::busy(503, None));
    let error = client.search_by_isrc("GBUM71029604").await.unwrap_err();
    assert!(matches!(error, ClientError::Unknown(_)));
    assert!(error.to_string().contains("503"));
    assert_eq!(fake.seen().len(), 4);
}

#[tokio::test]
async fn does_not_retry_other_errors() {
    let (fake, _clock, client) = setup().await;
    fake.always(Reply::status(400, "<html>"));
    let error = client.search_by_isrc("GBUM71029604").await.unwrap_err();
    assert!(matches!(error, ClientError::NotApplied(_)));
    assert!(error.to_string().contains("400"));
    assert!(!error.to_string().contains("<html"));
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn an_unreadable_answer_is_unknown() {
    let (fake, _clock, client) = setup().await;
    fake.always(Reply::status(200, "<html>"));
    let error = client.search_by_isrc("GBUM71029604").await.unwrap_err();
    assert!(matches!(error, ClientError::Unknown(_)));
}

#[tokio::test]
async fn escapes_lucene_special_characters() {
    let (fake, _clock, client) = setup().await;
    client
        .search_recordings("AC/DC", "Rock \"n\" Roll (Live) [2011]: a+b && c | d")
        .await
        .unwrap();
    let seen = &fake.seen()[0];
    assert_eq!(seen.path, "/ws/2/recording");
    assert_eq!(
        seen.query["query"],
        "recording:\"Rock \\\"n\\\" Roll \\(Live\\) \\[2011\\]\\: a\\+b \\&\\& c \\| d\" AND artist:\"AC\\/DC\""
    );
    assert_eq!(seen.query["fmt"], "json");
    assert_eq!(seen.query["limit"], "100");
}

#[tokio::test]
async fn escapes_lucene_special_characters_in_release_group_searches() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![]));
    client
        .search_release_groups("Sigur Rós", "Ágætis byrjun? ~ *")
        .await
        .unwrap();
    let seen = &fake.seen()[0];
    assert_eq!(seen.path, "/ws/2/release-group");
    assert_eq!(
        seen.query["query"],
        "releasegroup:\"Ágætis byrjun\\? \\~ \\*\" AND artist:\"Sigur Rós\""
    );
    assert_eq!(seen.query["limit"], "25");
}

#[tokio::test]
async fn leaves_the_artist_out_of_the_search_when_it_is_empty() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![]));
    client.search_release_groups(" ", "Best").await.unwrap();
    assert_eq!(fake.seen()[0].query["query"], "releasegroup:\"Best\"");
}

#[tokio::test]
async fn ignores_case_and_hyphens_in_a_valid_isrc() {
    let (fake, _clock, client) = setup().await;
    client.search_by_isrc("gb-um7-10-29604").await.unwrap();
    assert_eq!(fake.seen()[0].query["query"], "isrc:GBUM71029604");
}

#[tokio::test]
async fn makes_no_request_for_an_invalid_isrc() {
    let (fake, _clock, client) = setup().await;
    for isrc in [
        "",
        "GB",
        "GBUM7102960",
        "GBUM710296045",
        "1234567890AB",
        "GBUM71029604 ",
        "GB\\UM71029604",
    ] {
        assert!(
            client.search_by_isrc(isrc).await.unwrap().is_empty(),
            "{isrc}"
        );
    }
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn reads_isrc_pages_of_100_until_every_recording_is_read() {
    let (fake, _clock, client) = setup().await;
    for count in [100, 100, 50] {
        let page = (0..count)
            .map(|i| {
                recording(json!([{ "status": "Official", "release-group": group(&format!("rg-{count}-{i}"), json!({})) }]))
            })
            .collect();
        fake.then(recordings(250, page));
    }
    let results = client.search_by_isrc("GBUM71029604").await.unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 3);
    let offsets: Vec<&str> = seen.iter().map(|s| s.query["offset"].as_str()).collect();
    assert_eq!(offsets, ["0", "100", "200"]);
    assert!(seen.iter().all(|s| s.query["limit"] == "100"));
    assert_eq!(results.len(), 250);
}

#[tokio::test]
async fn reads_at_most_5_isrc_pages() {
    let (fake, _clock, client) = setup().await;
    let full = (0..100).map(|_| recording(json!([]))).collect();
    fake.always(recordings(1000, full));
    client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(fake.seen().len(), 5);
}

#[tokio::test]
async fn uses_only_official_releases_and_keeps_a_missing_status() {
    let (fake, _clock, client) = setup().await;
    fake.then(recordings(
        1,
        vec![recording(json!([
            { "status": "Official", "release-group": group("rg-official", json!({})) },
            { "release-group": group("rg-no-status", json!({})) },
            { "status": null, "release-group": group("rg-null-status", json!({})) },
            { "status": "Bootleg", "release-group": group("rg-bootleg", json!({})) },
            { "status": "Promotion", "release-group": group("rg-promo", json!({})) },
        ]))],
    ));
    let results = client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(
        ids(&results),
        ["rg-official", "rg-no-status", "rg-null-status"]
    );
}

#[tokio::test]
async fn maps_release_group_fields_and_starts_with_no_matched_tracks() {
    let (fake, _clock, client) = setup().await;
    fake.then(recordings(
        1,
        vec![recording(json!([{
            "status": "Official",
            "release-group": group("rg-1", json!({
                "title": "Live Thing",
                "secondary-types": ["Live"],
                "first-release-date": "1984-05-01",
                "artist-credit": credit("Queen", "artist-1"),
            })),
        }]))],
    ));
    let results = client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(
        results,
        [AlbumCandidate {
            musicbrainz_id: "rg-1".to_string(),
            name: "Live Thing".to_string(),
            artist: "Queen".to_string(),
            artist_mb_id: Some("artist-1".to_string()),
            primary_type: Some("Album".to_string()),
            secondary_types: vec!["Live".to_string()],
            year: Some(1984),
            matched_track_ids: Vec::new(),
            probable_track_ids: Vec::new(),
        }]
    );
}

#[tokio::test]
async fn searches_recordings_with_one_request_of_at_most_100() {
    let (fake, _clock, client) = setup().await;
    fake.always(recordings(500, vec![]));
    client
        .search_recordings("Queen", "Bohemian Rhapsody")
        .await
        .unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].query["query"],
        "recording:\"Bohemian Rhapsody\" AND artist:\"Queen\""
    );
    assert_eq!(seen[0].query["limit"], "100");
    assert_eq!(seen[0].query["offset"], "0");
}

#[tokio::test]
async fn sets_the_artist_id_for_a_single_credited_artist() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![group(
        "rg-1",
        json!({ "artist-credit": credit("Queen", "artist-1") }),
    )]));
    let results = client
        .search_release_groups("Queen", "Album")
        .await
        .unwrap();
    assert_eq!(results[0].artist, "Queen");
    assert_eq!(results[0].artist_mb_id.as_deref(), Some("artist-1"));
}

#[tokio::test]
async fn leaves_the_artist_id_empty_for_several_credited_artists() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![group(
        "rg-1",
        json!({ "artist-credit": [
            { "name": "Queen", "joinphrase": " & ", "artist": { "id": "artist-1", "name": "Queen" } },
            { "name": "David Bowie", "artist": { "id": "artist-2", "name": "David Bowie" } },
        ] }),
    )]));
    let results = client
        .search_release_groups("Queen", "Album")
        .await
        .unwrap();
    assert_eq!(results[0].artist, "Queen & David Bowie");
    assert_eq!(results[0].artist_mb_id, None);
}

#[tokio::test]
async fn takes_the_artist_from_the_release_when_the_group_has_no_credit() {
    let (fake, _clock, client) = setup().await;
    fake.then(recordings(
        1,
        vec![recording(json!([{
            "status": "Official",
            "artist-credit": credit("Queen", "artist-1"),
            "release-group": group("rg-1", json!({})),
        }]))],
    ));
    let results = client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(results[0].artist, "Queen");
    assert_eq!(results[0].artist_mb_id.as_deref(), Some("artist-1"));
}

#[tokio::test]
async fn uses_the_credit_of_the_recording_when_the_release_has_none() {
    let (fake, _clock, client) = setup().await;
    fake.then(recordings(
        1,
        vec![json!({
            "id": "rec",
            "artist-credit": credit("Queen", "artist-1"),
            "releases": [{ "status": "Official", "release-group": group("rg-1", json!({})) }],
        })],
    ));
    let results = client.search_by_isrc("GBUM71029604").await.unwrap();
    assert_eq!(results[0].artist, "Queen");
    assert_eq!(results[0].artist_mb_id.as_deref(), Some("artist-1"));
}

#[tokio::test]
async fn never_sets_an_artist_id_for_various_artists() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![
        group(
            "rg-va",
            json!({ "artist-credit": credit("Various Artists", VARIOUS_ARTISTS_MBID) }),
        ),
        group(
            "rg-va-name",
            json!({ "artist-credit": credit("Various Artists", "other-id") }),
        ),
    ]));
    let results = client
        .search_release_groups("Queen", "Album")
        .await
        .unwrap();
    assert_eq!(results[0].artist, "Various Artists");
    assert_eq!(results[0].artist_mb_id, None);
    assert_eq!(results[1].artist_mb_id, None);
}

#[tokio::test]
async fn reads_the_year_from_the_first_release_date() {
    let (fake, _clock, client) = setup().await;
    fake.then(groups(vec![
        group("rg-1", json!({ "first-release-date": "" })),
        group("rg-2", json!({ "first-release-date": "2011" })),
    ]));
    let results = client
        .search_release_groups("Queen", "Album")
        .await
        .unwrap();
    assert_eq!(results[0].year, None);
    assert_eq!(results[1].year, Some(2011));
}

#[tokio::test]
async fn lists_official_versions_first_oldest_first() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::json(json!({ "releases": [
        { "id": "boot", "status": "Bootleg", "date": "1960" },
        { "id": "undated", "status": "Official", "date": "" },
        { "id": "new", "status": "Official", "date": "2004" },
        { "id": "old", "status": "Official", "date": "1975", "country": null, "media": [
            { "format": "CD", "track-count": 10 }, { "format": "CD", "track-count": 12 }
        ] },
    ] })));
    let editions = client.editions(GROUP).await.unwrap();
    let found: Vec<&str> = editions.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(found, ["old", "new", "undated", "boot"]);
    assert_eq!(editions[0].format.as_deref(), Some("CD"));
    assert_eq!(editions[0].track_count, Some(22));
    assert!(editions[0].official);
    assert_eq!(editions[0].country, None);
    assert_eq!(editions[1].track_count, None);
    assert_eq!(editions[2].date, None);
    let seen = &fake.seen()[0];
    assert_eq!(seen.path, "/ws/2/release");
    assert_eq!(seen.query["release-group"], GROUP);
    assert_eq!(seen.query["inc"], "media");
    assert_eq!(seen.query["limit"], "100");
}

#[tokio::test]
async fn reads_every_disc_with_codes_lengths_and_artists() {
    let (fake, _clock, client) = setup().await;
    let anne = json!([{ "name": "Anne" }]);
    fake.then(Reply::json(json!({ "media": [
        { "position": 1, "tracks": [{ "number": "A1", "title": "One", "length": 1000, "recording": { "isrcs": ["X"], "artist-credit": anne } }] },
        { "position": 2, "tracks": [{ "number": "1", "title": "Two", "length": null, "artist-credit": anne, "recording": {} }] },
    ] })));
    let track = |disc, number: &str, title: &str, length_ms, isrcs: &[&str]| ReleaseTrack {
        disc,
        number: number.to_string(),
        title: title.to_string(),
        artist: "Anne".to_string(),
        length_ms,
        isrcs: isrcs.iter().map(|v| v.to_string()).collect(),
    };
    assert_eq!(
        client.release_tracks("e1").await.unwrap(),
        [
            track(1, "A1", "One", Some(1000), &["X"]),
            track(2, "1", "Two", None, &[]),
        ]
    );
    let seen = &fake.seen()[0];
    assert_eq!(seen.path, "/ws/2/release/e1");
    assert_eq!(seen.query["inc"], "recordings+artist-credits+isrcs");
}

#[tokio::test]
async fn an_id_that_could_change_the_path_is_never_requested() {
    let (fake, _clock, client) = setup().await;
    for id in ["..", "a/b", "a?b", ""] {
        assert_eq!(client.release_tracks(id).await, Err(ClientError::NotFound));
        assert_eq!(client.editions(id).await, Err(ClientError::NotFound));
        assert_eq!(client.release_group_by_id(id).await, Ok(None));
        assert_eq!(client.release_group_of_release(id).await, Ok(None));
    }
    assert!(fake.seen().is_empty());
}

#[tokio::test]
async fn artist_search_lists_albums_first() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::json(
        json!({ "release-group-count": 5, "release-groups": [
        group("single", json!({ "primary-type": "Single", "first-release-date": "1970" })),
        group("live", json!({ "secondary-types": ["Live"], "first-release-date": "1971" })),
        group("late", json!({ "first-release-date": "1980" })),
        group("ep", json!({ "primary-type": "EP", "first-release-date": "1972" })),
        group("early", json!({ "first-release-date": "1973" })),
    ] }),
    ));
    let results = client.artist_release_groups(ARTIST).await.unwrap();
    assert_eq!(ids(&results), ["early", "late", "live", "ep", "single"]);
    let seen = fake.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/ws/2/release-group");
    assert_eq!(seen[0].query["artist"], ARTIST);
    assert_eq!(seen[0].query["inc"], "artist-credits");
    assert_eq!(seen[0].query["limit"], "100");
    assert_eq!(seen[0].query["offset"], "0");
}

#[tokio::test]
async fn artist_search_by_name_finds_the_artist_first() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::json(
        json!({ "artists": [{ "id": ARTIST, "name": "Queen" }] }),
    ));
    fake.then(Reply::json(
        json!({ "release-group-count": 1, "release-groups": [group("rg-1", json!({}))] }),
    ));
    let results = client.artist_release_groups(" Queen ").await.unwrap();
    assert_eq!(ids(&results), ["rg-1"]);
    let seen = fake.seen();
    assert_eq!(seen[0].path, "/ws/2/artist");
    assert_eq!(seen[0].query["query"], "artist:\"Queen\"");
    assert_eq!(seen[1].query["artist"], ARTIST);
}

#[tokio::test]
async fn artist_search_without_an_artist_is_empty() {
    let (fake, _clock, client) = setup().await;
    assert!(client.artist_release_groups("  ").await.unwrap().is_empty());
    assert!(fake.seen().is_empty());
    fake.then(Reply::json(json!({ "artists": [] })));
    assert!(
        client
            .artist_release_groups("Nobody")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(fake.seen().len(), 1);
}

#[tokio::test]
async fn artist_search_reads_every_page() {
    let (fake, _clock, client) = setup().await;
    for count in [100, 20] {
        let page: Vec<Value> = (0..count)
            .map(|i| group(&format!("rg-{count}-{i}"), json!({})))
            .collect();
        fake.then(Reply::json(
            json!({ "release-group-count": 120, "release-groups": page }),
        ));
    }
    assert_eq!(
        client.artist_release_groups(ARTIST).await.unwrap().len(),
        120
    );
    assert_eq!(fake.seen()[1].query["offset"], "100");
}

#[tokio::test]
async fn reads_a_release_group_by_id() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::json(group(
        GROUP,
        json!({ "artist-credit": credit("Queen", "artist-1") }),
    )));
    let found = client.release_group_by_id(GROUP).await.unwrap().unwrap();
    assert_eq!(found.musicbrainz_id, GROUP);
    assert_eq!(found.artist, "Queen");
    let seen = &fake.seen()[0];
    assert_eq!(seen.path, format!("/ws/2/release-group/{GROUP}"));
    assert_eq!(seen.query["inc"], "artist-credits");
}

#[tokio::test]
async fn an_unknown_id_finds_nothing() {
    let (fake, _clock, client) = setup().await;
    fake.always(Reply::status(404, "{}"));
    assert_eq!(client.release_group_by_id(GROUP).await, Ok(None));
    assert_eq!(client.release_group_of_release(RELEASE).await, Ok(None));
    assert_eq!(find_release_group(&client, GROUP).await, Ok(None));
}

#[tokio::test]
async fn mbid_of_a_release_becomes_its_release_group() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::status(404, "{}"));
    fake.then(Reply::json(json!({
        "id": RELEASE,
        "artist-credit": credit("Queen", "artist-1"),
        "release-group": group(GROUP, json!({})),
    })));
    let found = find_release_group(&client, &format!(" {} ", RELEASE.to_uppercase()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.musicbrainz_id, GROUP);
    assert_eq!(found.artist, "Queen");
    let seen = fake.seen();
    assert_eq!(seen[0].path, format!("/ws/2/release-group/{RELEASE}"));
    assert_eq!(seen[1].path, format!("/ws/2/release/{RELEASE}"));
    assert_eq!(seen[1].query["inc"], "release-groups+artist-credits");
}

#[tokio::test]
async fn musicbrainz_link_is_accepted() {
    let (fake, _clock, client) = setup().await;
    fake.then(Reply::json(group(GROUP, json!({}))));
    fake.then(Reply::json(
        json!({ "release-group": group(GROUP, json!({})) }),
    ));
    for link in [
        format!("https://musicbrainz.org/release-group/{GROUP}"),
        format!("https://musicbrainz.org/release/{RELEASE}/disc/1?x=y"),
    ] {
        let found = find_release_group(&client, &link).await.unwrap().unwrap();
        assert_eq!(found.musicbrainz_id, GROUP);
    }
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].path, format!("/ws/2/release-group/{GROUP}"));
    assert_eq!(seen[1].path, format!("/ws/2/release/{RELEASE}"));
}

#[tokio::test]
async fn other_text_is_refused_as_an_id() {
    let (fake, _clock, client) = setup().await;
    for text in [
        "".to_string(),
        "queen".to_string(),
        format!("https://example.org/release/{RELEASE}"),
        format!("https://musicbrainz.org/artist/{ARTIST}"),
        "https://musicbrainz.org/release/nope".to_string(),
    ] {
        let found = find_release_group(&client, &text).await;
        assert!(matches!(found, Err(ClientError::NotApplied(_))), "{text}");
    }
    assert!(fake.seen().is_empty());
}
