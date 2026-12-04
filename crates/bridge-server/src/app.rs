use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::routing::{any, get};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;
use url::Url;

use crate::error::ApiError;
use crate::error::ClientError;
use crate::identity::User;
use crate::imports::Activity;
use crate::lidarr::{Downloads, LidarrClient};
use crate::musicbrainz::{Catalog, MUSICBRAINZ_INTERVAL, MUSICBRAINZ_URL, MusicBrainzClient};
use crate::navidrome::{Library, NavidromeClient};
use crate::rate_limit::{Clock, RateLimiter, system_clock};
use crate::routes;
use crate::settings::{Settings, SpotifyMode};
use crate::spotify::{
    ACCOUNTS_URL, API_URL, LidarrRelayLogin, OwnAppLogin, PlaylistSource, SourceError,
    SpotifyLogin, SpotifyReader, TokenVault,
};
use crate::store::Store;

#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub store: Arc<Store>,
    pub library: Arc<dyn Library>,
    pub catalog: Arc<dyn Catalog>,
    pub downloads: Arc<dyn Downloads>,
    pub source: Arc<dyn PlaylistSource>,
    pub login: Arc<dyn SpotifyLogin>,
    pub vault: Arc<TokenVault>,
    pub activity: Arc<Activity>,
    pub clock: Arc<dyn Clock>,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Library(#[from] ClientError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("An address built into the server is not valid.")]
    Address(#[from] url::ParseError),
}

fn spotify_login(settings: &Settings) -> Result<Arc<dyn SpotifyLogin>, StartError> {
    Ok(match &settings.spotify {
        SpotifyMode::Lidarr => Arc::new(LidarrRelayLogin),
        SpotifyMode::Own {
            client_id,
            client_secret,
        } => Arc::new(OwnAppLogin::new(
            &settings.public_url,
            client_id,
            client_secret.clone(),
            &Url::parse(ACCOUNTS_URL)?,
        )?),
    })
}

impl AppState {
    pub fn new(settings: Settings) -> Result<Self, StartError> {
        let store = Store::new(settings.data_dir.clone());
        let library =
            NavidromeClient::new(&settings.navidrome_url, &settings.navidrome_user_header)?;
        let catalog = MusicBrainzClient::new(
            &Url::parse(MUSICBRAINZ_URL)?,
            &settings.musicbrainz_contact,
            Arc::new(RateLimiter::new(MUSICBRAINZ_INTERVAL)),
        )?;
        let downloads = LidarrClient::new(&settings.lidarr_url, settings.lidarr_api_key.expose())?;
        let source = SpotifyReader::new(&Url::parse(API_URL)?, system_clock())?;
        let login = spotify_login(&settings)?;
        Ok(Self {
            settings: Arc::new(settings),
            store: Arc::new(store),
            library: Arc::new(library),
            catalog: Arc::new(catalog),
            downloads: Arc::new(downloads),
            source: Arc::new(source),
            login,
            vault: Arc::new(TokenVault::new()),
            activity: Arc::default(),
            clock: system_clock(),
        })
    }
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn me(user: User) -> Json<User> {
    Json(user)
}

async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "Not found")
}

pub fn build_app(state: AppState) -> Router {
    let web = &state.settings.web_dir;
    let files = ServeDir::new(web).fallback(ServeFile::new(web.join("index.html")));
    let trace = TraceLayer::new_for_http()
        .make_span_with(|request: &Request| {
            tracing::info_span!(
                "request",
                method = %request.method(),
                path = request.uri().path()
            )
        })
        .on_response(DefaultOnResponse::new().level(Level::INFO));
    Router::new()
        .route("/api/bridge/health", get(health))
        .route("/api/bridge/me", get(me))
        .merge(routes::router())
        .route("/api", any(not_found))
        .route("/api/", any(not_found))
        .route("/api/{*rest}", any(not_found))
        .fallback_service(files)
        .layer(trace)
        .with_state(state)
}

pub async fn serve(listener: TcpListener, app: Router) -> io::Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}
