#![allow(dead_code)]

pub mod fake_lidarr;
pub mod fake_musicbrainz;
pub mod fake_navidrome;
pub mod fake_spotify;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;

use bridge_core::model::{Import, SourceTrack};
use bridge_server::app::{AppState, build_app, serve};
use bridge_server::settings::Settings;
use tempfile::TempDir;
use tokio::net::TcpListener;

pub const LIDARR_KEY: &str = "lidarr-secret-key-1";
pub const SPOTIFY_SECRET: &str = "spotify-secret-value-1";

pub fn vars(data_dir: &Path, web_dir: &Path) -> HashMap<String, String> {
    [
        ("BRIDGE_DATA_DIR", data_dir.display().to_string()),
        ("BRIDGE_WEB_DIR", web_dir.display().to_string()),
        ("BRIDGE_PUBLIC_URL", "https://cadence.test".to_string()),
        ("BRIDGE_TRUSTED_PROXIES", "127.0.0.1/32".to_string()),
        ("SPOTIFY_LOGIN", "own".to_string()),
        ("SPOTIFY_CLIENT_ID", "client-1".to_string()),
        ("SPOTIFY_CLIENT_SECRET", SPOTIFY_SECRET.to_string()),
        ("LIDARR_URL", "http://lidarr.test:8686".to_string()),
        ("LIDARR_API_KEY", LIDARR_KEY.to_string()),
        ("LIDARR_PUBLIC_URL", "https://lidarr.test".to_string()),
        ("LIDARR_ROOT_FOLDER", "/music".to_string()),
        ("LIDARR_QUALITY_PROFILE", "Lossless".to_string()),
        ("LIDARR_METADATA_PROFILE", "Standard".to_string()),
        ("NAVIDROME_URL", "http://navidrome.test:4533".to_string()),
        ("MUSICBRAINZ_CONTACT", "admin@cadence.test".to_string()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value))
    .collect()
}

pub struct TestServer {
    pub url: String,
    pub data: TempDir,
    pub web: TempDir,
}

pub async fn start() -> TestServer {
    start_with(|_| {}).await
}

pub async fn start_with(change: impl FnOnce(&mut HashMap<String, String>)) -> TestServer {
    start_app(change, |_| {}).await.0
}

pub async fn start_app(
    change: impl FnOnce(&mut HashMap<String, String>),
    adjust: impl FnOnce(&mut AppState),
) -> (TestServer, AppState) {
    let data = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<main>cadence</main>").unwrap();
    std::fs::write(web.path().join("app.js"), "console.log(1)").unwrap();
    let mut values = vars(data.path(), web.path());
    change(&mut values);
    let settings = Settings::from_env(&values).unwrap();
    let mut state = AppState::new(settings).unwrap();
    adjust(&mut state);
    let app = build_app(state.clone());
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { serve(listener, app).await.unwrap() });
    (TestServer { url, data, web }, state)
}

pub fn import(id: &str) -> Import {
    Import {
        id: id.to_string(),
        source: "spotify".to_string(),
        source_playlist_id: "pl-1".to_string(),
        name: "Road Trip".to_string(),
        snapshot_at: "2026-12-04T10:00:00Z".to_string(),
        tracks: vec![SourceTrack {
            id: "sp-1".to_string(),
            name: "Song".to_string(),
            artists: vec!["Artist".to_string()],
            album: "Album".to_string(),
            album_id: "sa-1".to_string(),
            duration_ms: 200000,
            isrc: None,
        }],
        matches: Vec::new(),
        groups: Vec::new(),
        requests: Vec::new(),
        link: None,
        skipped_count: 0,
        awaiting_group_ids: Vec::new(),
        revision: 0,
    }
}
