use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use serde::Serialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::settings::Settings;
use crate::store::is_safe_id;

const UID_HEADER: &str = "x-authentik-uid";
const USERNAME_HEADER: &str = "x-authentik-username";

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct User {
    pub uid: String,
    pub username: String,
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    std::str::from_utf8(value.as_bytes()).ok()
}

fn from_headers(headers: &HeaderMap) -> Option<User> {
    let uid = single(headers, UID_HEADER).filter(|uid| is_safe_id(uid))?;
    let username = single(headers, USERNAME_HEADER).filter(|name| !name.is_empty())?;
    Some(User {
        uid: uid.to_string(),
        username: username.to_string(),
    })
}

fn identify(settings: &Settings, peer: IpAddr, headers: &HeaderMap) -> Option<User> {
    let trusted = settings
        .trusted_proxies
        .iter()
        .any(|network| network.contains(&peer));
    let signed_in = if trusted { from_headers(headers) } else { None };
    signed_in.or_else(|| {
        let name = settings.dev_user.as_ref().filter(|_| peer.is_loopback())?;
        Some(User {
            uid: name.clone(),
            username: name.clone(),
        })
    })
}

impl FromRequestParts<AppState> for User {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .and_then(|ConnectInfo(address)| {
                identify(&state.settings, address.ip().to_canonical(), &parts.headers)
            })
            .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "Not signed in"))
    }
}
