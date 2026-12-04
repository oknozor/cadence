use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub uri: String,
    pub headers: HeaderMap,
    pub form: Vec<(String, String)>,
}

impl Seen {
    pub fn values(&self, name: &str) -> Vec<&str> {
        self.form
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.values(name).first().copied()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

#[derive(Clone)]
pub struct Scripted {
    pub status: u16,
    pub body: String,
    pub location: Option<String>,
    pub delay: Duration,
}

impl Scripted {
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            location: None,
            delay: Duration::ZERO,
        }
    }
}

#[derive(Clone)]
struct Playlist {
    id: String,
    name: String,
    owner: String,
    song_ids: Vec<String>,
}

#[derive(Default)]
struct Inner {
    seen: Vec<Seen>,
    playlists: Vec<Playlist>,
    scripted: Option<Scripted>,
    next_id: u32,
}

#[derive(Clone, Default)]
pub struct FakeNavidrome {
    inner: Arc<Mutex<Inner>>,
}

pub fn ok(data: Value) -> String {
    let mut root = json!({ "status": "ok" });
    if let (Some(root), Some(data)) = (root.as_object_mut(), data.as_object()) {
        root.extend(data.clone());
    }
    json!({ "subsonic-response": root }).to_string()
}

pub fn failed(code: i64, message: &str) -> String {
    json!({ "subsonic-response": { "status": "failed", "error": { "code": code, "message": message } } })
        .to_string()
}

fn library() -> Vec<Value> {
    vec![
        json!({ "id": "nd-s1", "title": "Bohemian Rhapsody", "artist": "Queen", "album": "A Night at the Opera", "albumId": "nd-a1", "duration": 354, "track": 11, "discNumber": 1, "musicBrainzId": "mbid-1", "isrc": ["GBUM71029604"] }),
        json!({ "id": "nd-s2", "title": "Radio Ga Ga", "artist": "Queen", "album": "The Works", "albumId": "nd-a2", "duration": 345, "isrc": "GBUM71029605" }),
        json!({ "id": "nd-s3", "title": "Imagine", "artist": "John Lennon", "album": "Imagine", "albumId": "nd-a3", "duration": 183 }),
    ]
}

fn content(playlist: &Playlist) -> Value {
    let entry: Vec<Value> = playlist
        .song_ids
        .iter()
        .map(|id| json!({ "id": id, "title": id }))
        .collect();
    json!({ "id": playlist.id, "name": playlist.name, "owner": playlist.owner, "entry": entry })
}

fn answer(inner: &mut Inner, method: &str, user: &str, seen: &Seen) -> String {
    match method {
        "search3" => {
            let query = seen.value("query").unwrap_or_default().to_lowercase();
            let songs: Vec<Value> = library()
                .into_iter()
                .filter(|song| {
                    ["title", "artist", "album"].iter().any(|field| {
                        song[field]
                            .as_str()
                            .is_some_and(|text| text.to_lowercase().contains(&query))
                    })
                })
                .collect();
            ok(json!({ "searchResult3": { "song": songs } }))
        }
        "getPlaylists" => {
            let list: Vec<Value> = inner
                .playlists
                .iter()
                .map(|p| json!({ "id": p.id, "name": p.name, "owner": p.owner, "readonly": false }))
                .collect();
            ok(json!({ "playlists": { "playlist": list } }))
        }
        "getPlaylist" => {
            let id = seen.value("id").unwrap_or_default();
            match inner.playlists.iter().find(|p| p.id == id) {
                Some(playlist) => ok(json!({ "playlist": content(playlist) })),
                None => failed(70, "Playlist not found"),
            }
        }
        "createPlaylist" => {
            let songs: Vec<String> = seen
                .values("songId")
                .into_iter()
                .map(String::from)
                .collect();
            if let Some(id) = seen.value("playlistId") {
                match inner.playlists.iter_mut().find(|p| p.id == id) {
                    Some(playlist) => {
                        playlist.song_ids = songs;
                        ok(json!({ "playlist": content(playlist) }))
                    }
                    None => failed(70, "Playlist not found"),
                }
            } else {
                inner.next_id += 1;
                let playlist = Playlist {
                    id: format!("pl-{}", inner.next_id),
                    name: seen.value("name").unwrap_or_default().to_string(),
                    owner: user.to_string(),
                    song_ids: songs,
                };
                let body = ok(json!({ "playlist": content(&playlist) }));
                inner.playlists.push(playlist);
                body
            }
        }
        _ => failed(0, "Unknown method"),
    }
}

async fn handle(
    State(fake): State<FakeNavidrome>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let seen = Seen {
        method: method.to_string(),
        uri: uri.to_string(),
        headers,
        form: url::form_urlencoded::parse(&body).into_owned().collect(),
    };
    let (scripted, body) = {
        let mut inner = fake.inner.lock().unwrap();
        inner.seen.push(seen.clone());
        match inner.scripted.clone() {
            Some(scripted) => (Some(scripted), String::new()),
            None => {
                let name = uri.path().rsplit('/').next().unwrap_or_default();
                let user = seen.header("x-authentik-username").unwrap_or_default();
                (None, answer(&mut inner, name, user, &seen))
            }
        }
    };
    let Some(scripted) = scripted else {
        return body.into_response();
    };
    tokio::time::sleep(scripted.delay).await;
    let status = StatusCode::from_u16(scripted.status).unwrap();
    match scripted.location {
        Some(location) => (status, [(header::LOCATION, location)], scripted.body).into_response(),
        None => (status, scripted.body).into_response(),
    }
}

impl FakeNavidrome {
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

    pub fn seen(&self) -> Vec<Seen> {
        self.inner.lock().unwrap().seen.clone()
    }

    pub fn always(&self, scripted: Scripted) {
        self.inner.lock().unwrap().scripted = Some(scripted);
    }
}
