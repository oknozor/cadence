use std::future::Future;
use std::pin::Pin;

pub mod app;
pub mod error;
pub mod identity;
pub mod lidarr;
pub mod musicbrainz;
pub mod navidrome;
pub mod rate_limit;
pub mod settings;
pub mod store;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
