mod support;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::IntoResponse;
use bridge_core::candidates::AlbumCandidate;
use bridge_core::groups::build_album_groups;
use bridge_core::links::new_link;
use bridge_core::matching::pick_match;
use bridge_core::model::{AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Import, LibrarySong};
use bridge_server::error::ApiError;
use bridge_server::settings::{Settings, SettingsError, SpotifyMode, with_env_file};
use bridge_server::store::{Store, StoreError};
use serde_json::{Value, json};
use support::{LIDARR_KEY, SPOTIFY_SECRET, import, start, start_with, vars};

fn base_vars() -> HashMap<String, String> {
    vars(Path::new("/tmp/data"), Path::new("/tmp/web"))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn request(status: AlbumRequestStatus) -> AlbumRequest {
    AlbumRequest {
        musicbrainz_id: "mb-1".to_string(),
        album_name: "Album".to_string(),
        artist_name: "Artist".to_string(),
        artist_mb_id: "artist-1".to_string(),
        status,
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

#[test]
fn settings_lists_every_missing_variable() {
    let error = Settings::from_env(&HashMap::new()).unwrap_err();
    let SettingsError { missing, .. } = &error;
    let expected = [
        "BRIDGE_DATA_DIR",
        "BRIDGE_PUBLIC_URL",
        "BRIDGE_TRUSTED_PROXIES",
        "LIDARR_URL",
        "LIDARR_API_KEY",
        "LIDARR_PUBLIC_URL",
        "LIDARR_ROOT_FOLDER",
        "LIDARR_QUALITY_PROFILE",
        "LIDARR_METADATA_PROFILE",
        "NAVIDROME_URL",
        "MUSICBRAINZ_CONTACT",
    ];
    assert_eq!(missing, &expected);
    for name in expected {
        assert!(error.to_string().contains(name), "{name}");
    }

    let mut values = base_vars();
    values.remove("SPOTIFY_CLIENT_ID");
    values.insert("SPOTIFY_CLIENT_SECRET".into(), "   ".into());
    let error = Settings::from_env(&values).unwrap_err();
    assert_eq!(
        error.missing,
        ["SPOTIFY_CLIENT_ID", "SPOTIFY_CLIENT_SECRET"]
    );
}

#[test]
fn settings_have_defaults() {
    let mut values = base_vars();
    for name in [
        "BRIDGE_WEB_DIR",
        "SPOTIFY_LOGIN",
        "SPOTIFY_CLIENT_ID",
        "SPOTIFY_CLIENT_SECRET",
    ] {
        values.remove(name);
    }
    let settings = Settings::from_env(&values).unwrap();
    assert_eq!(settings.listen.to_string(), "0.0.0.0:8080");
    assert_eq!(settings.web_dir, Path::new("web"));
    assert_eq!(settings.navidrome_user_header, "x-authentik-username");
    assert!(matches!(settings.spotify, SpotifyMode::Lidarr));
    assert_eq!(settings.dev_user, None);
    assert_eq!(settings.lidarr_quality_profile, "Lossless");
}

#[test]
fn settings_name_invalid_values_without_showing_them() {
    let mut values = base_vars();
    values.insert("BRIDGE_PUBLIC_URL".into(), "ftp://secret-host".into());
    values.insert(
        "BRIDGE_TRUSTED_PROXIES".into(),
        "10.0.0.0/8, nonsense".into(),
    );
    values.insert("BRIDGE_LISTEN".into(), "nowhere".into());
    values.insert("SPOTIFY_LOGIN".into(), "other".into());
    values.insert("NAVIDROME_USER_HEADER".into(), "bad header".into());
    values.remove("LIDARR_URL");
    let error = Settings::from_env(&values).unwrap_err();
    assert_eq!(error.missing, ["LIDARR_URL"]);
    assert_eq!(
        error.invalid,
        [
            "BRIDGE_LISTEN",
            "BRIDGE_PUBLIC_URL",
            "BRIDGE_TRUSTED_PROXIES",
            "SPOTIFY_LOGIN",
            "NAVIDROME_USER_HEADER",
        ]
    );
    assert!(!error.to_string().contains("secret-host"));
}

#[test]
fn settings_debug_hides_secrets() {
    let settings = Settings::from_env(&base_vars()).unwrap();
    let shown = format!("{settings:?}");
    assert!(!shown.contains(LIDARR_KEY));
    assert!(!shown.contains(SPOTIFY_SECRET));
    assert_eq!(settings.lidarr_api_key.expose(), LIDARR_KEY);
}

#[test]
fn env_file_does_not_override_real_environment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".env");
    fs::write(
        &path,
        "# comment\n\nLIDARR_ROOT_FOLDER=/from-file\nexport MUSICBRAINZ_CONTACT=\"file@cadence.test\"\nNAVIDROME_USER_HEADER='x-user'\nSPOTIFY_CLIENT_ID=\n",
    )
    .unwrap();
    let real = HashMap::from([("LIDARR_ROOT_FOLDER".to_string(), "/real".to_string())]);

    let merged = with_env_file(&path, real.clone()).unwrap();

    assert_eq!(merged["LIDARR_ROOT_FOLDER"], "/real");
    assert_eq!(merged["MUSICBRAINZ_CONTACT"], "file@cadence.test");
    assert_eq!(merged["NAVIDROME_USER_HEADER"], "x-user");
    assert_eq!(merged["SPOTIFY_CLIENT_ID"], "");
    assert_eq!(
        with_env_file(&dir.path().join("none"), real.clone()).unwrap(),
        real
    );
    assert!(with_env_file(dir.path(), real).is_err());
}

#[test]
fn dev_user_refused_on_public_address() {
    let mut values = base_vars();
    values.insert("BRIDGE_DEV_USER".into(), "dev".into());
    for listen in [None, Some("0.0.0.0:8080"), Some("192.168.1.10:8080")] {
        match listen {
            Some(listen) => values.insert("BRIDGE_LISTEN".into(), listen.into()),
            None => values.remove("BRIDGE_LISTEN"),
        };
        let error = Settings::from_env(&values).unwrap_err();
        assert_eq!(error.invalid, ["BRIDGE_DEV_USER"], "{listen:?}");
    }
    for listen in ["127.0.0.1:8080", "[::1]:8080"] {
        values.insert("BRIDGE_LISTEN".into(), listen.into());
        let settings = Settings::from_env(&values).unwrap();
        assert_eq!(settings.dev_user.as_deref(), Some("dev"), "{listen}");
    }
    values.insert("BRIDGE_DEV_USER".into(), "../other".into());
    let error = Settings::from_env(&values).unwrap_err();
    assert_eq!(error.invalid, ["BRIDGE_DEV_USER"]);
}

#[test]
fn trusted_proxies_are_needed_unless_a_dev_user_is_accepted() {
    let mut values = base_vars();
    values.insert("BRIDGE_TRUSTED_PROXIES".into(), " , ".into());
    let error = Settings::from_env(&values).unwrap_err();
    assert_eq!(error.invalid, ["BRIDGE_TRUSTED_PROXIES"]);

    values.remove("BRIDGE_TRUSTED_PROXIES");
    values.insert("BRIDGE_DEV_USER".into(), "dev".into());
    let error = Settings::from_env(&values).unwrap_err();
    assert_eq!(error.missing, ["BRIDGE_TRUSTED_PROXIES"]);
    assert_eq!(error.invalid, ["BRIDGE_DEV_USER"]);

    values.insert("BRIDGE_LISTEN".into(), "127.0.0.1:8080".into());
    assert!(
        Settings::from_env(&values)
            .unwrap()
            .trusted_proxies
            .is_empty()
    );
}

#[tokio::test]
async fn identity_header_from_untrusted_peer_is_401() {
    let server = start_with(|vars| {
        vars.insert("BRIDGE_TRUSTED_PROXIES".into(), "10.0.0.0/8".into());
    })
    .await;

    let response = reqwest::Client::new()
        .get(format!("{}/api/bridge/me", server.url))
        .header("x-authentik-uid", "uid-1")
        .header("x-authentik-username", "alice")
        .header("x-forwarded-for", "10.0.0.1")
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 401);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error": "Not signed in"})
    );
    assert!(names(server.data.path()).is_empty());
}

#[tokio::test]
async fn me_returns_username_from_trusted_proxy() {
    let server = start().await;

    let response = reqwest::Client::new()
        .get(format!("{}/api/bridge/me", server.url))
        .header("x-authentik-uid", "uid-1")
        .header("x-authentik-username", "alice")
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"uid": "uid-1", "username": "alice"})
    );
}

#[tokio::test]
async fn incomplete_or_unusable_identity_is_401() {
    let server = start().await;
    let client = reqwest::Client::new();
    let cases: [&[(&str, &str)]; 6] = [
        &[],
        &[("x-authentik-username", "alice")],
        &[("x-authentik-uid", "uid-1")],
        &[
            ("x-authentik-uid", "../uid"),
            ("x-authentik-username", "alice"),
        ],
        &[("x-authentik-uid", "uid-1"), ("x-authentik-username", "")],
        &[
            ("x-authentik-uid", "uid-1"),
            ("x-authentik-username", "alice"),
            ("x-authentik-username", "bob"),
        ],
    ];
    for headers in cases {
        let mut request = client.get(format!("{}/api/bridge/me", server.url));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 401, "{headers:?}");
    }
}

#[tokio::test]
async fn dev_user_is_signed_in_on_loopback() {
    let server = start_with(|vars| {
        vars.insert("BRIDGE_LISTEN".into(), "127.0.0.1:8080".into());
        vars.insert("BRIDGE_DEV_USER".into(), "dev".into());
        vars.remove("BRIDGE_TRUSTED_PROXIES");
    })
    .await;

    let response = reqwest::get(format!("{}/api/bridge/me", server.url))
        .await
        .unwrap();

    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"uid": "dev", "username": "dev"})
    );
}

#[tokio::test]
async fn health_needs_no_identity_and_unknown_api_paths_are_json_404() {
    let server = start().await;

    let health = reqwest::get(format!("{}/api/bridge/health", server.url))
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
    assert_eq!(
        health.json::<Value>().await.unwrap(),
        json!({"status": "ok"})
    );

    for path in [
        "/api/bridge/nothing",
        "/api/bridge",
        "/api/bridge/",
        "/api/other",
    ] {
        let response = reqwest::get(format!("{}{path}", server.url)).await.unwrap();
        assert_eq!(response.status(), 404, "{path}");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error": "Not found"}),
            "{path}"
        );
    }
}

#[tokio::test]
async fn static_fallback_serves_index_for_bridge_routes() {
    let server = start().await;

    for path in [
        "/",
        "/bridge",
        "/bridge/playlists",
        "/bridge/import/abc/sync",
    ] {
        let response = reqwest::get(format!("{}{path}", server.url)).await.unwrap();
        assert_eq!(response.status(), 200, "{path}");
        assert_eq!(
            response.text().await.unwrap(),
            "<main>cadence</main>",
            "{path}"
        );
    }
    let script = reqwest::get(format!("{}/app.js", server.url))
        .await
        .unwrap();
    assert_eq!(script.text().await.unwrap(), "console.log(1)");
    assert!(server.web.path().join("app.js").exists());
}

#[test]
fn store_round_trip_and_permissions_0600() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    assert!(store.list_imports("uid-1").unwrap().is_empty());
    assert!(
        store
            .load_import("uid-1", "spotify-pl-1")
            .unwrap()
            .is_none()
    );

    let revision = store
        .save_import("uid-1", "spotify-pl-1", &import("spotify-pl-1"), None)
        .unwrap();

    assert_eq!(revision, 1);
    let stored = store.load_import("uid-1", "spotify-pl-1").unwrap().unwrap();
    let mut expected = import("spotify-pl-1");
    expected.revision = 1;
    assert_eq!(stored.revision, 1);
    assert_eq!(stored.value, expected);
    let users = dir.path().join("users");
    let imports = users.join("uid-1").join("imports");
    for folder in [&users, &users.join("uid-1"), &imports] {
        assert_eq!(mode(folder), 0o700, "{}", folder.display());
    }
    assert_eq!(mode(&imports.join("spotify-pl-1.json")), 0o600);
    assert_eq!(names(&imports), ["spotify-pl-1.json"]);
    assert!(
        store
            .load_import("uid-2", "spotify-pl-1")
            .unwrap()
            .is_none()
    );

    store.remove_import("uid-1", "spotify-pl-1").unwrap();
    store.remove_import("uid-1", "spotify-pl-1").unwrap();
    assert!(
        store
            .load_import("uid-1", "spotify-pl-1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn store_lists_import_summaries() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let mut full: Import = import("spotify-pl-1");
    let track = full.tracks[0].clone();
    let song = LibrarySong {
        id: "ns-1".into(),
        title: "Song".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        album_id: "na-1".into(),
        duration_s: 200,
        isrcs: Vec::new(),
        musicbrainz_id: None,
        track: Some(1),
        disc: Some(1),
    };
    let mut missing = track.clone();
    missing.id = "sp-2".into();
    missing.name = "Other".into();
    missing.album_id = "sa-2".into();
    let mut skipped = missing.clone();
    skipped.album_id = "sa-3".into();
    let mut chosen = missing.clone();
    chosen.album_id = "sa-4".into();
    full.matches = vec![
        pick_match(0, &track, &[song]),
        pick_match(1, &missing, &[]),
        pick_match(2, &skipped, &[]),
        pick_match(3, &chosen, &[]),
    ];
    full.tracks = full.matches.iter().map(|m| m.track.clone()).collect();
    full.groups = build_album_groups(&full.matches, Vec::new());
    full.groups[1].skipped = true;
    full.groups[2].candidates = vec![AlbumCandidate {
        musicbrainz_id: "mb-1".into(),
        name: "Album".into(),
        artist: "Artist".into(),
        artist_mb_id: None,
        primary_type: None,
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }];
    full.groups[2].selected = Some("mb-1".into());
    full.requests = [
        AlbumRequestStatus::Completed,
        AlbumRequestStatus::NeedsAttention,
        AlbumRequestStatus::NotFound,
        AlbumRequestStatus::Failed,
        AlbumRequestStatus::SearchUnknown,
        AlbumRequestStatus::NeedsApproval,
        AlbumRequestStatus::Downloading,
    ]
    .map(request)
    .to_vec();
    let mut link = new_link("alice", "pl-1");
    link.navidrome_playlist_id = "np-1".into();
    link.last_synced_song_ids = vec!["ns-1".into()];
    full.link = Some(link);
    store
        .save_import("uid-1", "spotify-pl-1", &full, None)
        .unwrap();
    let mut plain = import("spotify-pl-2");
    plain.name = "Another".into();
    store
        .save_import("uid-1", "spotify-pl-2", &plain, None)
        .unwrap();

    let list = store.list_imports("uid-1").unwrap();

    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "Another");
    assert!(!list[0].synced);
    let summary = &list[1];
    assert_eq!(summary.id, "spotify-pl-1");
    assert_eq!(summary.source, "spotify");
    assert_eq!(summary.source_playlist_id, "pl-1");
    assert_eq!(summary.snapshot_at, "2026-12-04T10:00:00Z");
    assert_eq!(summary.revision, 1);
    assert_eq!(summary.track_count, 4);
    assert_eq!(summary.matched_count, 1);
    assert_eq!(summary.open_album_count, 1);
    assert_eq!(summary.request_count, 7);
    assert_eq!(summary.completed_count, 1);
    assert_eq!(summary.attention_count, 5);
    assert!(summary.synced);
    assert_eq!(
        store
            .load_import("uid-1", "spotify-pl-1")
            .unwrap()
            .unwrap()
            .value
            .requests,
        full.requests
    );
}

#[test]
fn store_refuses_stale_revision() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    assert!(matches!(
        store.save_import("uid-1", "a", &import("a"), Some(1)),
        Err(StoreError::Stale)
    ));
    assert_eq!(
        store.save_import("uid-1", "a", &import("a"), None).unwrap(),
        1
    );
    let mut first = import("a");
    first.name = "First tab".into();
    assert_eq!(store.save_import("uid-1", "a", &first, Some(1)).unwrap(), 2);

    let mut second = import("a");
    second.name = "Second tab".into();
    for expected in [Some(1), Some(3), None] {
        assert!(matches!(
            store.save_import("uid-1", "a", &second, expected),
            Err(StoreError::Stale)
        ));
    }

    let stored = store.load_import("uid-1", "a").unwrap().unwrap();
    assert_eq!(stored.value.name, "First tab");
    assert_eq!(stored.revision, 2);
}

#[test]
fn failed_save_keeps_previous_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    store.save_import("uid-1", "a", &import("a"), None).unwrap();
    let imports = dir.path().join("users/uid-1/imports");
    let before = fs::read(imports.join("a.json")).unwrap();
    fs::set_permissions(&imports, fs::Permissions::from_mode(0o500)).unwrap();
    let mut changed = import("a");
    changed.name = "Changed".into();

    let result = store.save_import("uid-1", "a", &changed, Some(1));

    fs::set_permissions(&imports, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(result, Err(StoreError::Io(_))));
    assert_eq!(fs::read(imports.join("a.json")).unwrap(), before);
    assert_eq!(names(&imports), ["a.json"]);
}

#[test]
fn leftover_temporary_file_does_not_block_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let imports = dir.path().join("users/uid-1/imports");
    fs::create_dir_all(&imports).unwrap();
    fs::write(imports.join("a.json.tmp"), "half").unwrap();
    fs::set_permissions(
        imports.join("a.json.tmp"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();

    store.save_import("uid-1", "a", &import("a"), None).unwrap();

    assert_eq!(names(&imports), ["a.json"]);
    assert_eq!(mode(&imports.join("a.json")), 0o600);
}

#[test]
fn corrupt_file_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    store
        .save_import("uid-1", "good", &import("good"), None)
        .unwrap();
    let imports = dir.path().join("users/uid-1/imports");
    let aside = |stem: &str| -> Vec<String> {
        names(&imports)
            .into_iter()
            .filter(|name| name.starts_with(&format!("{stem}.json.corrupt-")))
            .collect()
    };

    fs::write(imports.join("a.json"), "{not json").unwrap();
    assert!(matches!(
        store.load_import("uid-1", "a"),
        Err(StoreError::Corrupt)
    ));
    assert!(!imports.join("a.json").exists());
    let kept = aside("a");
    assert_eq!(kept.len(), 1);
    assert_eq!(
        fs::read_to_string(imports.join(&kept[0])).unwrap(),
        "{not json"
    );
    assert!(store.load_import("uid-1", "a").unwrap().is_none());

    fs::write(imports.join("b.json"), "[]").unwrap();
    assert!(matches!(
        store.save_import("uid-1", "b", &import("b"), None),
        Err(StoreError::Corrupt)
    ));
    assert!(!imports.join("b.json").exists());
    assert_eq!(aside("b").len(), 1);

    fs::copy(imports.join("good.json"), imports.join("c.json")).unwrap();
    fs::write(imports.join("a.json"), [0xff, 0xfe]).unwrap();
    let list = store.list_imports("uid-1").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "good");
    assert_eq!(aside("a").len(), 2);
    assert_eq!(aside("c").len(), 1);
}

#[test]
fn bad_uid_or_import_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("data"));
    let long = "a".repeat(129);
    for bad in ["", "..", "a/b", "a.b", "é", "a b", long.as_str()] {
        assert!(
            matches!(store.list_imports(bad), Err(StoreError::BadId)),
            "{bad}"
        );
        for (uid, id) in [(bad, "ok"), ("ok", bad)] {
            assert!(matches!(store.load_import(uid, id), Err(StoreError::BadId)));
            assert!(matches!(
                store.save_import(uid, id, &import("ok"), None),
                Err(StoreError::BadId)
            ));
            assert!(matches!(
                store.remove_import(uid, id),
                Err(StoreError::BadId)
            ));
        }
    }
    assert!(matches!(
        store.save_import("ok", "other", &import("ok"), None),
        Err(StoreError::BadId)
    ));
    assert!(names(dir.path()).is_empty());
    let longest = "a".repeat(128);
    store
        .save_import(&longest, "A_b-9", &import("A_b-9"), None)
        .unwrap();
}

#[tokio::test]
async fn locks_are_per_user_and_one_for_lidarr() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().to_path_buf());
    let wait = Duration::from_millis(50);

    let alice = store.user_lock("alice").await;
    let lidarr = store.lidarr_lock().await;
    assert!(
        tokio::time::timeout(wait, store.user_lock("alice"))
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(wait, store.user_lock("bob"))
            .await
            .is_ok()
    );
    assert!(
        tokio::time::timeout(wait, store.lidarr_lock())
            .await
            .is_err()
    );
    drop(alice);
    drop(lidarr);
    assert!(
        tokio::time::timeout(wait, store.user_lock("alice"))
            .await
            .is_ok()
    );
    assert!(
        tokio::time::timeout(wait, store.lidarr_lock())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn store_errors_become_json_with_status() {
    let io = StoreError::Io(std::io::Error::other("/data/users/uid-1 is full"));
    for (error, status, message) in [
        (
            StoreError::Stale,
            409,
            "This playlist changed in another tab. Reload it.",
        ),
        (
            StoreError::BadId,
            400,
            "That ID is not valid. Open the playlist again from the list.",
        ),
        (
            StoreError::Corrupt,
            500,
            "This saved playlist was damaged and has been set aside. Import it again.",
        ),
        (
            io,
            500,
            "Your data could not be saved or read. Try again later.",
        ),
    ] {
        let response = ApiError::from(error).into_response();
        assert_eq!(response.status().as_u16(), status);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"error": message})
        );
    }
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
async fn secrets_never_in_responses_or_logs() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .unwrap();
    let server = start().await;
    let client = reqwest::Client::new();
    let mut bodies = String::new();

    for path in [
        "/api/bridge/health",
        "/api/bridge/me",
        "/api/bridge/spotify/callback?state=nonce-secret&access_token=token-secret",
        "/bridge?access_token=token-secret",
    ] {
        let response = client
            .get(format!("{}{path}", server.url))
            .header("x-authentik-uid", "uid-1")
            .header("x-authentik-username", "alice")
            .header("authorization", "Bearer header-secret")
            .send()
            .await
            .unwrap();
        bodies.push_str(&format!("{:?}", response.headers()));
        bodies.push_str(&response.text().await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("/api/bridge/spotify/callback"), "{logs}");
    assert!(logs.contains("GET"), "{logs}");
    for secret in [
        LIDARR_KEY,
        SPOTIFY_SECRET,
        "token-secret",
        "nonce-secret",
        "header-secret",
    ] {
        assert!(!logs.contains(secret), "{secret} in logs: {logs}");
        assert!(!bodies.contains(secret), "{secret} in responses");
    }
}
