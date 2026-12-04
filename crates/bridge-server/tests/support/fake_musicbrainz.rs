use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bridge_server::BoxFuture;
use bridge_server::rate_limit::Clock;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HeaderMap,
}

#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    pub retry_after: Option<String>,
}

impl Reply {
    pub fn json(body: Value) -> Self {
        Self::status(200, body.to_string())
    }

    pub fn status(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            retry_after: None,
        }
    }

    pub fn busy(status: u16, retry_after: Option<&str>) -> Self {
        Self {
            retry_after: retry_after.map(String::from),
            ..Self::status(status, "")
        }
    }
}

#[derive(Default)]
struct Inner {
    seen: Vec<Seen>,
    queue: VecDeque<Reply>,
    otherwise: Option<Reply>,
}

#[derive(Clone, Default)]
pub struct FakeMusicBrainz {
    inner: Arc<Mutex<Inner>>,
}

async fn handle(State(fake): State<FakeMusicBrainz>, uri: Uri, headers: HeaderMap) -> Response {
    let reply = {
        let mut inner = fake.inner.lock().unwrap();
        inner.seen.push(Seen {
            path: uri.path().to_string(),
            query: url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect(),
            headers,
        });
        inner
            .queue
            .pop_front()
            .or_else(|| inner.otherwise.clone())
            .unwrap_or_else(|| Reply::json(json!({ "count": 0, "recordings": [] })))
    };
    let status = StatusCode::from_u16(reply.status).unwrap();
    match reply.retry_after {
        Some(value) => (status, [(header::RETRY_AFTER, value)], reply.body).into_response(),
        None => (status, reply.body).into_response(),
    }
}

impl FakeMusicBrainz {
    pub async fn start() -> (Self, Url) {
        let fake = Self::default();
        let app = Router::new().fallback(handle).with_state(fake.clone());
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let url = Url::parse(&format!("http://{}/ws/2", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, url)
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.inner.lock().unwrap().seen.clone()
    }

    pub fn then(&self, reply: Reply) {
        self.inner.lock().unwrap().queue.push_back(reply);
    }

    pub fn always(&self, reply: Reply) {
        self.inner.lock().unwrap().otherwise = Some(reply);
    }
}

#[derive(Default)]
pub struct FakeClock {
    now: Mutex<Duration>,
    waits: Mutex<Vec<Duration>>,
}

impl FakeClock {
    pub fn waits(&self) -> Vec<Duration> {
        self.waits.lock().unwrap().clone()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
        self.waits.lock().unwrap().push(duration);
        *self.now.lock().unwrap() += duration;
        Box::pin(std::future::ready(()))
    }
}
