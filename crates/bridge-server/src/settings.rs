use std::collections::HashMap;
use std::fmt;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::http::HeaderName;
use ipnet::IpNet;
use url::Url;

use crate::store::is_safe_id;

const DEFAULT_LISTEN: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 8080);
const DEFAULT_WEB_DIR: &str = "web";
const DEFAULT_USER_HEADER: &str = "x-authentik-username";

#[derive(Clone, PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<hidden>")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpotifyMode {
    Lidarr,
    Own {
        client_id: String,
        client_secret: Secret,
    },
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub public_url: Url,
    pub trusted_proxies: Vec<IpNet>,
    pub spotify: SpotifyMode,
    pub lidarr_url: Url,
    pub lidarr_api_key: Secret,
    pub lidarr_public_url: Url,
    pub lidarr_root_folder: String,
    pub lidarr_quality_profile: String,
    pub lidarr_metadata_profile: String,
    pub navidrome_url: Url,
    pub navidrome_user_header: String,
    pub musicbrainz_contact: String,
    pub listen: SocketAddr,
    pub web_dir: PathBuf,
    pub dev_user: Option<String>,
}

#[derive(Debug, Default, PartialEq, thiserror::Error)]
pub struct SettingsError {
    pub missing: Vec<String>,
    pub invalid: Vec<String>,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if !self.missing.is_empty() {
            parts.push(format!("Set these variables: {}.", self.missing.join(", ")));
        }
        if !self.invalid.is_empty() {
            parts.push(format!("Fix these variables: {}.", self.invalid.join(", ")));
        }
        f.write_str(&parts.join(" "))
    }
}

struct Reader<'a> {
    vars: &'a HashMap<String, String>,
    error: SettingsError,
}

impl<'a> Reader<'a> {
    fn optional(&self, name: &str) -> Option<&'a str> {
        self.vars
            .get(name)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    }

    fn required(&mut self, name: &str) -> Option<&'a str> {
        let value = self.optional(name);
        if value.is_none() {
            self.error.missing.push(name.to_string());
        }
        value
    }

    fn text(&mut self, name: &str) -> Option<String> {
        self.required(name).map(str::to_string)
    }

    fn check<T>(&mut self, name: &str, value: Option<T>) -> Option<T> {
        if value.is_none() {
            self.error.invalid.push(name.to_string());
        }
        value
    }

    fn url(&mut self, name: &str) -> Option<Url> {
        let value = self.required(name)?;
        let url = Url::parse(value)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
        self.check(name, url)
    }

    fn listen(&mut self) -> Option<SocketAddr> {
        match self.optional("BRIDGE_LISTEN") {
            Some(value) => self.check("BRIDGE_LISTEN", value.parse().ok()),
            None => Some(DEFAULT_LISTEN),
        }
    }

    fn trusted_proxies(&mut self, required: bool) -> Option<Vec<IpNet>> {
        let name = "BRIDGE_TRUSTED_PROXIES";
        let value = if required {
            self.required(name)?
        } else {
            self.optional(name).unwrap_or_default()
        };
        let networks = value
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().ok())
            .collect::<Option<Vec<IpNet>>>()
            .filter(|networks| !required || !networks.is_empty());
        self.check(name, networks)
    }

    fn spotify(&mut self) -> Option<SpotifyMode> {
        match self.optional("SPOTIFY_LOGIN").unwrap_or("lidarr") {
            "lidarr" => Some(SpotifyMode::Lidarr),
            "own" => {
                let client_id = self.text("SPOTIFY_CLIENT_ID");
                let client_secret = self.text("SPOTIFY_CLIENT_SECRET");
                Some(SpotifyMode::Own {
                    client_id: client_id?,
                    client_secret: Secret(client_secret?),
                })
            }
            _ => self.check("SPOTIFY_LOGIN", None),
        }
    }

    fn user_header(&mut self) -> Option<String> {
        let value = self
            .optional("NAVIDROME_USER_HEADER")
            .unwrap_or(DEFAULT_USER_HEADER);
        let header = HeaderName::from_bytes(value.as_bytes())
            .ok()
            .map(|_| value.to_string());
        self.check("NAVIDROME_USER_HEADER", header)
    }

    fn dev_user(&mut self, listen: Option<SocketAddr>) -> Option<String> {
        let value = self.optional("BRIDGE_DEV_USER")?;
        let allowed = listen.is_some_and(|address| address.ip().is_loopback()) && is_safe_id(value);
        self.check("BRIDGE_DEV_USER", allowed.then(|| value.to_string()))
    }
}

impl Settings {
    pub fn from_env(vars: &HashMap<String, String>) -> Result<Settings, SettingsError> {
        let mut read = Reader {
            vars,
            error: SettingsError::default(),
        };
        let listen = read.listen();
        let data_dir = read.text("BRIDGE_DATA_DIR");
        let public_url = read.url("BRIDGE_PUBLIC_URL");
        let dev_user = read.dev_user(listen);
        let trusted_proxies = read.trusted_proxies(dev_user.is_none());
        let spotify = read.spotify();
        let lidarr_url = read.url("LIDARR_URL");
        let lidarr_api_key = read.text("LIDARR_API_KEY");
        let lidarr_public_url = read.url("LIDARR_PUBLIC_URL");
        let lidarr_root_folder = read.text("LIDARR_ROOT_FOLDER");
        let lidarr_quality_profile = read.text("LIDARR_QUALITY_PROFILE");
        let lidarr_metadata_profile = read.text("LIDARR_METADATA_PROFILE");
        let navidrome_url = read.url("NAVIDROME_URL");
        let navidrome_user_header = read.user_header();
        let musicbrainz_contact = read.text("MUSICBRAINZ_CONTACT");
        let web_dir = read.optional("BRIDGE_WEB_DIR").unwrap_or(DEFAULT_WEB_DIR);

        let error = read.error;
        if error != SettingsError::default() {
            return Err(error);
        }
        let build = || {
            Some(Settings {
                data_dir: PathBuf::from(data_dir?),
                public_url: public_url?,
                trusted_proxies: trusted_proxies?,
                spotify: spotify?,
                lidarr_url: lidarr_url?,
                lidarr_api_key: Secret(lidarr_api_key?),
                lidarr_public_url: lidarr_public_url?,
                lidarr_root_folder: lidarr_root_folder?,
                lidarr_quality_profile: lidarr_quality_profile?,
                lidarr_metadata_profile: lidarr_metadata_profile?,
                navidrome_url: navidrome_url?,
                navidrome_user_header: navidrome_user_header?,
                musicbrainz_contact: musicbrainz_contact?,
                listen: listen?,
                web_dir: PathBuf::from(web_dir),
                dev_user,
            })
        };
        build().ok_or(error)
    }
}

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
}

fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let line = line.strip_prefix("export ").unwrap_or(line);
    let (name, value) = line.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name.to_string(), unquote(value.trim()).to_string()))
}

pub fn with_env_file(
    path: &Path,
    real: HashMap<String, String>,
) -> io::Result<HashMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(real),
        Err(error) => return Err(error),
    };
    let mut vars: HashMap<String, String> = text.lines().filter_map(parse_line).collect();
    vars.extend(real);
    Ok(vars)
}
