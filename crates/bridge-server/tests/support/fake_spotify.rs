use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

#[derive(Clone, Debug)]
pub struct SpotifySeen {
    pub path: String,
    pub query: String,
    pub authorization: String,
    pub body: String,
}

#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
    pub retry_after: Option<String>,
}

impl Reply {
    pub fn new(status: u16, body: Value) -> Self {
        Self {
            status,
            body,
            retry_after: None,
        }
    }

    pub fn limited(retry_after: &str) -> Self {
        Self {
            status: 429,
            body: json!({}),
            retry_after: Some(retry_after.to_string()),
        }
    }
}

#[derive(Default)]
struct Inner {
    base: String,
    seen: Vec<SpotifySeen>,
    queued: VecDeque<Reply>,
    playlists: Vec<Value>,
    tracks: HashMap<String, Vec<Vec<Value>>>,
    failing_page: Option<(usize, u16)>,
}

#[derive(Clone, Default)]
pub struct FakeSpotify {
    inner: Arc<Mutex<Inner>>,
}

pub fn track(id: &str, name: &str, artist: &str, album: &str, duration_ms: u32) -> Value {
    json!({
        "is_local": false,
        "item": {
            "id": id,
            "type": "track",
            "name": name,
            "artists": [{ "name": artist }],
            "album": { "name": album, "id": format!("album-{album}") },
            "duration_ms": duration_ms,
        }
    })
}

fn offset(query: &str) -> usize {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name == "offset")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0)
}

fn answer(inner: &Inner, path: &str, query: &str) -> Reply {
    if path == "/v1/me/playlists" {
        return Reply::new(200, json!({ "items": inner.playlists, "next": null }));
    }
    if path == "/api/token" {
        return Reply::new(
            200,
            json!({ "access_token": "own-access-token", "expires_in": 3600, "refresh_token": "own-refresh-token" }),
        );
    }
    let id = path
        .strip_prefix("/v1/playlists/")
        .and_then(|rest| rest.strip_suffix("/items"));
    let Some((id, pages)) = id.and_then(|id| Some((id, inner.tracks.get(id)?))) else {
        return Reply::new(404, json!({}));
    };
    let page = offset(query);
    if let Some((failing, status)) = inner.failing_page
        && failing == page
    {
        return Reply::new(status, json!({}));
    }
    let next = (page + 1 < pages.len())
        .then(|| format!("{}v1/playlists/{id}/items?offset={}", inner.base, page + 1));
    Reply::new(200, json!({ "items": pages.get(page), "next": next }))
}

async fn handle(
    State(fake): State<FakeSpotify>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let query = uri.query().unwrap_or_default().to_string();
    let reply = {
        let mut inner = fake.inner.lock().unwrap();
        inner.seen.push(SpotifySeen {
            path: uri.path().to_string(),
            query: query.clone(),
            authorization: headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string(),
            body: String::from_utf8_lossy(&body).into_owned(),
        });
        match inner.queued.pop_front() {
            Some(reply) => reply,
            None => answer(&inner, uri.path(), &query),
        }
    };
    let status = StatusCode::from_u16(reply.status).unwrap();
    let mut response = (status, reply.body.to_string()).into_response();
    if let Some(wait) = reply.retry_after {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, wait.parse().unwrap());
    }
    response
}

impl FakeSpotify {
    pub async fn start() -> (Self, Url) {
        let fake = Self::default();
        let app = Router::new().fallback(handle).with_state(fake.clone());
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        fake.inner.lock().unwrap().base = url.to_string();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, url)
    }

    pub fn seen(&self) -> Vec<SpotifySeen> {
        self.inner.lock().unwrap().seen.clone()
    }

    pub fn queue(&self, reply: Reply) {
        self.inner.lock().unwrap().queued.push_back(reply);
    }

    pub fn playlist(&self, id: &str, name: &str, pages: Vec<Vec<Value>>) {
        let mut inner = self.inner.lock().unwrap();
        let total: usize = pages.iter().map(Vec::len).sum();
        inner.playlists.retain(|p| p["id"] != id);
        inner
            .playlists
            .push(json!({ "id": id, "name": name, "items": { "total": total } }));
        inner.tracks.insert(id.to_string(), pages);
    }

    pub fn fail_page(&self, page: usize, status: u16) {
        self.inner.lock().unwrap().failing_page = Some((page, status));
    }
}
