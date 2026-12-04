use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bridge_core::lidarr_state::LidarrAlbumStats;
use bridge_server::lidarr::{
    LidarrAddOptions, LidarrAlbum, LidarrAlbumType, LidarrArtist, LidarrCommand,
    LidarrMetadataProfile, LidarrNewArtist, LidarrProfileType, LidarrQualityProfile,
    LidarrRootFolder,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub uri: String,
    pub headers: HeaderMap,
    pub body: Option<Value>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

#[derive(Clone)]
pub struct Scripted {
    pub status: u16,
    pub body: String,
    pub content_type: Option<&'static str>,
    pub location: Option<String>,
    pub delay: Duration,
}

impl Scripted {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            content_type: None,
            location: None,
            delay: Duration::ZERO,
        }
    }

    pub fn json(status: u16, body: Value) -> Self {
        Self::new(status, body.to_string()).typed("application/json")
    }

    pub fn typed(mut self, content_type: &'static str) -> Self {
        self.content_type = Some(content_type);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FailureKind {
    NotApplied,
    Unknown,
    Authentication,
}

#[derive(Clone, Copy)]
pub struct Failure {
    pub kind: FailureKind,
    pub applied: bool,
    pub times: u32,
    pub skip: u32,
}

impl Failure {
    pub fn once(kind: FailureKind) -> Self {
        Self {
            kind,
            applied: false,
            times: 1,
            skip: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub method: &'static str,
    pub body: Value,
}

pub struct LidarrData {
    pub root_folders: Vec<LidarrRootFolder>,
    pub quality_profiles: Vec<LidarrQualityProfile>,
    pub metadata_profiles: Vec<LidarrMetadataProfile>,
    pub artists: Vec<LidarrArtist>,
    pub albums: Vec<LidarrAlbum>,
    pub queue: Vec<Value>,
    pub commands: Vec<LidarrCommand>,
    pub discography: HashMap<String, Vec<String>>,
    pub lookups: HashMap<String, LidarrAlbum>,
    pub pending_reads: u32,
    pub completes_on_queue_read: Option<(u32, i64)>,
    pub writes: Vec<Write>,
    pub calls: Vec<&'static str>,
    failures: HashMap<&'static str, Failure>,
    reads: HashMap<i64, u32>,
    next_id: i64,
    seen: Vec<Seen>,
    scripted: VecDeque<Scripted>,
    always: Option<Scripted>,
}

impl Default for LidarrData {
    fn default() -> Self {
        let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
        Self {
            root_folders: vec![LidarrRootFolder {
                id: 1,
                name: "Music".to_string(),
                path: "/music/".to_string(),
                accessible: true,
            }],
            quality_profiles: vec![LidarrQualityProfile {
                id: 2,
                name: "Lossless".to_string(),
            }],
            metadata_profiles: vec![
                metadata_profile(1, "Own", &["Album", "EP"], &[]),
                metadata_profile(3, "Chosen", &["Album"], &[]),
            ],
            artists: Vec::new(),
            albums: Vec::new(),
            queue: Vec::new(),
            commands: Vec::new(),
            discography: HashMap::from([
                ("ar-1".to_string(), list(&["rg-1", "rg-2"])),
                ("ar-2".to_string(), list(&["rg-3"])),
            ]),
            lookups: HashMap::new(),
            pending_reads: 1,
            completes_on_queue_read: None,
            writes: Vec::new(),
            calls: Vec::new(),
            failures: HashMap::new(),
            reads: HashMap::new(),
            next_id: 100,
            seen: Vec::new(),
            scripted: VecDeque::new(),
            always: None,
        }
    }
}

pub fn metadata_profile(
    id: i64,
    name: &str,
    primary: &[&str],
    secondary: &[&str],
) -> LidarrMetadataProfile {
    let types = |all: [&str; 3], allowed: &dyn Fn(&str) -> bool| {
        (0..)
            .zip(all)
            .map(|(index, name)| LidarrProfileType {
                album_type: LidarrAlbumType {
                    id: index,
                    name: name.to_string(),
                },
                allowed: allowed(name),
            })
            .collect()
    };
    LidarrMetadataProfile {
        id,
        name: name.to_string(),
        primary_album_types: types(["Album", "EP", "Single"], &|t| primary.contains(&t)),
        secondary_album_types: types(["Studio", "Live", "Compilation"], &|t| {
            t == "Studio" || secondary.contains(&t)
        }),
    }
}

pub fn lidarr_artist(id: i64, mbid: &str) -> LidarrArtist {
    LidarrArtist {
        id,
        artist_name: format!("Name {mbid}"),
        foreign_artist_id: mbid.to_string(),
        monitored: true,
        monitor_new_items: "none".to_string(),
        quality_profile_id: 1,
        metadata_profile_id: 1,
        path: format!("/music/{mbid}"),
        root_folder_path: Some("/music/".to_string()),
        add_options: None,
    }
}

pub fn lidarr_album(
    id: i64,
    artist_id: i64,
    mbid: &str,
    files: u32,
    monitored: bool,
) -> LidarrAlbum {
    LidarrAlbum {
        id,
        artist_id,
        title: mbid.to_string(),
        foreign_album_id: mbid.to_string(),
        monitored,
        profile_id: 1,
        statistics: Some(LidarrAlbumStats {
            track_file_count: files,
            total_track_count: 10,
        }),
        artist: None,
    }
}

pub fn queue_item(album_id: i64) -> Value {
    json!({ "id": album_id, "albumId": album_id, "title": "item", "status": "downloading", "size": 1, "sizeleft": 1 })
}

fn value<T: Serialize>(data: &T) -> Value {
    serde_json::to_value(data).unwrap()
}

impl LidarrData {
    fn finish_adding(&mut self, artist_id: i64) {
        let Some(artist) = self.artists.iter_mut().find(|a| a.id == artist_id) else {
            return;
        };
        artist.add_options = None;
        let releases = self
            .discography
            .get(&artist.foreign_artist_id)
            .cloned()
            .unwrap_or_default();
        for mbid in releases {
            self.next_id += 1;
            let album = lidarr_album(self.next_id, artist_id, &mbid, 0, false);
            self.albums.push(album);
        }
        for album in self.albums.iter_mut().filter(|a| a.artist_id == artist_id) {
            album.monitored = false;
        }
    }

    fn finish_download(&mut self) {
        let Some((reads, album_id)) = self.completes_on_queue_read else {
            return;
        };
        if reads > 1 {
            self.completes_on_queue_read = Some((reads - 1, album_id));
            return;
        }
        self.completes_on_queue_read = None;
        for album in self.albums.iter_mut().filter(|a| a.id == album_id) {
            if let Some(statistics) = &mut album.statistics {
                statistics.track_file_count = statistics.total_track_count;
            }
        }
    }

    fn read_artist(&mut self, id: i64) -> Option<Value> {
        let artist = self.artists.iter().find(|a| a.id == id)?;
        let seen = value(artist);
        if artist.add_options.is_some() {
            let count = self.reads.entry(id).or_default();
            *count += 1;
            if *count >= self.pending_reads {
                self.finish_adding(id);
            }
        }
        Some(seen)
    }

    fn add_artist(&mut self, body: &Value) -> Option<Value> {
        let request: LidarrNewArtist = serde_json::from_value(body.clone()).ok()?;
        self.next_id += 1;
        let mut artist = lidarr_artist(self.next_id, &request.foreign_artist_id);
        artist.artist_name = request.artist_name;
        artist.monitored = false;
        artist.add_options = Some(LidarrAddOptions {
            monitor: "none".to_string(),
            search_for_missing_albums: false,
        });
        let answer = value(&artist);
        self.artists.push(artist);
        Some(answer)
    }

    fn act(&mut self, operation: &str, argument: &str, body: &Value) -> Option<Value> {
        match operation {
            "getRootFolders" => Some(value(&self.root_folders)),
            "getQualityProfiles" => Some(value(&self.quality_profiles)),
            "getMetadataProfiles" => Some(value(&self.metadata_profiles)),
            "getArtist" => self.read_artist(argument.parse().ok()?),
            "getArtistByMbId" => Some(value(
                &self
                    .artists
                    .iter()
                    .filter(|a| a.foreign_artist_id == argument)
                    .collect::<Vec<_>>(),
            )),
            "addArtist" => self.add_artist(body),
            "lookupAlbum" => Some(value(
                &self
                    .lookups
                    .get(argument.strip_prefix("lidarr:")?)
                    .into_iter()
                    .collect::<Vec<_>>(),
            )),
            "getAlbumsByArtist" => {
                let id: i64 = argument.parse().ok()?;
                Some(value(
                    &self
                        .albums
                        .iter()
                        .filter(|a| a.artist_id == id)
                        .collect::<Vec<_>>(),
                ))
            }
            "setAlbumMonitored" => {
                let ids: Vec<i64> = serde_json::from_value(body["albumIds"].clone()).ok()?;
                let monitored = body["monitored"].as_bool()?;
                for album in self.albums.iter_mut().filter(|a| ids.contains(&a.id)) {
                    album.monitored = monitored;
                }
                Some(json!([]))
            }
            "searchAlbums" => {
                self.next_id += 1;
                let command = LidarrCommand {
                    id: self.next_id,
                    name: "AlbumSearch".to_string(),
                    status: "started".to_string(),
                    queued: String::new(),
                    started: None,
                    ended: None,
                };
                let answer = value(&command);
                self.commands.push(command);
                Some(answer)
            }
            "getQueue" => {
                self.finish_download();
                Some(json!({ "records": self.queue, "totalRecords": self.queue.len() }))
            }
            "getCommand" => {
                let id: i64 = argument.parse().ok()?;
                self.commands.iter().find(|c| c.id == id).map(value)
            }
            "getAlbum" => {
                let id: i64 = argument.parse().ok()?;
                self.albums.iter().find(|a| a.id == id).map(value)
            }
            _ => None,
        }
    }
}

fn route(method: &Method, uri: &Uri) -> Option<(&'static str, String)> {
    let query: HashMap<String, String> =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let param = |name: &str| query.get(name).cloned();
    let path = uri.path().strip_prefix("/api/v1/")?;
    let parts: Vec<&str> = path.split('/').collect();
    let found = match (method.as_str(), parts.as_slice()) {
        ("GET", ["rootfolder"]) => ("getRootFolders", String::new()),
        ("GET", ["qualityprofile"]) => ("getQualityProfiles", String::new()),
        ("GET", ["metadataprofile"]) => ("getMetadataProfiles", String::new()),
        ("GET", ["artist"]) => ("getArtistByMbId", param("mbId")?),
        ("POST", ["artist"]) => ("addArtist", String::new()),
        ("GET", ["album", "lookup"]) => ("lookupAlbum", param("term")?),
        ("GET", ["album"]) => ("getAlbumsByArtist", param("artistId")?),
        ("PUT", ["album", "monitor"]) => ("setAlbumMonitored", String::new()),
        ("POST", ["command"]) => ("searchAlbums", String::new()),
        ("GET", ["queue"]) => ("getQueue", String::new()),
        ("GET", ["artist", id]) => ("getArtist", id.to_string()),
        ("GET", ["album", id]) => ("getAlbum", id.to_string()),
        ("GET", ["command", id]) => ("getCommand", id.to_string()),
        _ => return None,
    };
    Some(found)
}

fn answer(data: &mut LidarrData, method: &Method, uri: &Uri, body: Option<&Value>) -> Scripted {
    let Some((operation, argument)) = route(method, uri) else {
        return Scripted::json(404, json!({ "message": "NotFound" }));
    };
    let body = body.cloned().unwrap_or_default();
    data.calls.push(operation);
    if matches!(
        operation,
        "addArtist" | "setAlbumMonitored" | "searchAlbums"
    ) {
        let mut written = body.clone();
        if operation == "searchAlbums" {
            written = json!({ "albumIds": body["albumIds"] });
        }
        data.writes.push(Write {
            method: operation,
            body: written,
        });
    }
    if let Some(failure) = data.failures.get_mut(operation) {
        if failure.skip > 0 {
            failure.skip -= 1;
        } else if failure.times > 0 {
            failure.times -= 1;
            let failure = *failure;
            if failure.applied {
                data.act(operation, &argument, &body);
            }
            let status = match failure.kind {
                FailureKind::NotApplied => 400,
                FailureKind::Unknown => 500,
                FailureKind::Authentication => 401,
            };
            return Scripted::json(status, json!({ "message": "fake failure" }));
        }
    }
    match data.act(operation, &argument, &body) {
        Some(found) => Scripted::json(200, found),
        None => Scripted::json(404, json!({ "message": "NotFound" })),
    }
}

async fn handle(
    State(fake): State<FakeLidarr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body: Option<Value> = serde_json::from_slice(&body).ok();
    let reply = {
        let mut data = fake.inner.lock().unwrap();
        data.seen.push(Seen {
            method: method.to_string(),
            uri: uri.to_string(),
            headers,
            body: body.clone(),
        });
        match data.scripted.pop_front().or_else(|| data.always.clone()) {
            Some(scripted) => scripted,
            None => answer(&mut data, &method, &uri, body.as_ref()),
        }
    };
    tokio::time::sleep(reply.delay).await;
    let mut response = (
        StatusCode::from_u16(reply.status).unwrap(),
        reply.body.into_bytes(),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.remove(header::CONTENT_TYPE);
    if let Some(content_type) = reply.content_type {
        headers.insert(header::CONTENT_TYPE, content_type.parse().unwrap());
    }
    if let Some(location) = reply.location {
        headers.insert(header::LOCATION, location.parse().unwrap());
    }
    response
}

#[derive(Clone, Default)]
pub struct FakeLidarr {
    inner: Arc<Mutex<LidarrData>>,
}

impl FakeLidarr {
    pub async fn start() -> (Self, Url) {
        let fake = Self::default();
        let app = Router::new().fallback(handle).with_state(fake.clone());
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, url)
    }

    pub fn with<T>(&self, change: impl FnOnce(&mut LidarrData) -> T) -> T {
        change(&mut self.inner.lock().unwrap())
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.with(|data| data.seen.clone())
    }

    pub fn script(&self, replies: impl IntoIterator<Item = Scripted>) {
        self.with(|data| data.scripted.extend(replies));
    }

    pub fn always(&self, reply: Scripted) {
        self.with(|data| data.always = Some(reply));
    }

    pub fn fail(&self, operation: &'static str, failure: Failure) {
        self.with(|data| data.failures.insert(operation, failure));
    }

    pub fn recover(&self) {
        self.with(|data| data.failures.clear());
    }

    pub fn written(&self, method: &str) -> Vec<Value> {
        self.with(|data| {
            data.writes
                .iter()
                .filter(|write| write.method == method)
                .map(|write| write.body.clone())
                .collect()
        })
    }
}
