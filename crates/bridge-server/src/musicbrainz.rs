use std::sync::Arc;
use std::time::Duration;

use bridge_core::candidates::{AlbumCandidate, VARIOUS_ARTISTS_MBID};
use bridge_core::tracklist::{Edition, ReleaseTrack};
use reqwest::header::{ACCEPT, RETRY_AFTER};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::BoxFuture;
use crate::error::ClientError;
use crate::rate_limit::RateLimiter;
use crate::store::is_safe_id;

pub const MUSICBRAINZ_URL: &str = "https://musicbrainz.org/ws/2";
pub const MUSICBRAINZ_INTERVAL: Duration = Duration::from_millis(1100);

const TIMEOUT: Duration = Duration::from_secs(30);
const PAGE_SIZE: usize = 100;
const RELEASE_GROUP_LIMIT: usize = 25;
const MAX_PAGES: usize = 5;
const MAX_RETRIES: u32 = 3;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);
const DEFAULT_RETRY_WAIT: Duration = Duration::from_secs(2);
const VARIOUS_ARTISTS_NAME: &str = "Various Artists";
const LUCENE_SPECIAL: &str = "+-!(){}[]^\"~*?:\\/&|";
const LINK_HOSTS: [&str; 3] = [
    "musicbrainz.org",
    "www.musicbrainz.org",
    "beta.musicbrainz.org",
];

type Candidates<'a> = BoxFuture<'a, Result<Vec<AlbumCandidate>, ClientError>>;
type Candidate<'a> = BoxFuture<'a, Result<Option<AlbumCandidate>, ClientError>>;

pub trait Catalog: Send + Sync {
    fn search_by_isrc<'a>(&'a self, isrc: &'a str) -> Candidates<'a>;
    fn search_recordings<'a>(&'a self, artist: &'a str, title: &'a str) -> Candidates<'a>;
    fn search_release_groups<'a>(&'a self, artist: &'a str, album: &'a str) -> Candidates<'a>;
    fn artist_release_groups<'a>(&'a self, artist: &'a str) -> Candidates<'a>;
    fn release_group_by_id<'a>(&'a self, mbid: &'a str) -> Candidate<'a>;
    fn release_group_of_release<'a>(&'a self, mbid: &'a str) -> Candidate<'a>;
    fn editions<'a>(&'a self, rg: &'a str) -> BoxFuture<'a, Result<Vec<Edition>, ClientError>>;
    fn release_tracks<'a>(
        &'a self,
        release: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ReleaseTrack>, ClientError>>;
}

#[derive(Deserialize)]
struct MbArtist {
    id: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct MbCredit {
    name: Option<String>,
    joinphrase: Option<String>,
    artist: Option<MbArtist>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbReleaseGroup {
    id: Option<String>,
    title: Option<String>,
    primary_type: Option<String>,
    secondary_types: Option<Vec<String>>,
    first_release_date: Option<String>,
    artist_credit: Option<Vec<MbCredit>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbRelease {
    status: Option<String>,
    release_group: Option<MbReleaseGroup>,
    artist_credit: Option<Vec<MbCredit>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbRecording {
    releases: Option<Vec<MbRelease>>,
    artist_credit: Option<Vec<MbCredit>>,
}

#[derive(Deserialize)]
struct MbRecordingSearch {
    count: Option<usize>,
    recordings: Option<Vec<MbRecording>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbReleaseGroups {
    release_group_count: Option<usize>,
    release_groups: Option<Vec<MbReleaseGroup>>,
}

#[derive(Deserialize)]
struct MbArtists {
    artists: Option<Vec<MbArtist>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbEditionMedium {
    format: Option<String>,
    track_count: Option<u32>,
}

#[derive(Deserialize)]
struct MbEdition {
    id: String,
    title: Option<String>,
    date: Option<String>,
    country: Option<String>,
    status: Option<String>,
    media: Option<Vec<MbEditionMedium>>,
}

#[derive(Deserialize)]
struct MbEditions {
    releases: Option<Vec<MbEdition>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbTrackRecording {
    title: Option<String>,
    length: Option<u32>,
    isrcs: Option<Vec<String>>,
    artist_credit: Option<Vec<MbCredit>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct MbTrack {
    number: Option<String>,
    title: Option<String>,
    length: Option<u32>,
    artist_credit: Option<Vec<MbCredit>>,
    recording: Option<MbTrackRecording>,
}

#[derive(Deserialize)]
struct MbMedium {
    position: Option<u32>,
    tracks: Option<Vec<MbTrack>>,
}

#[derive(Deserialize)]
struct MbReleaseContent {
    media: Option<Vec<MbMedium>>,
}

fn phrase(value: &str) -> String {
    let mut quoted = String::from("\"");
    for character in value.chars() {
        if LUCENE_SPECIAL.contains(character) {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

fn query(field: &str, value: &str, artist: &str) -> String {
    let main = format!("{field}:{}", phrase(value));
    if artist.trim().is_empty() {
        main
    } else {
        format!("{main} AND artist:{}", phrase(artist))
    }
}

fn valid_isrc(code: &str) -> bool {
    let bytes = code.as_bytes();
    bytes.len() == 12
        && bytes.iter().enumerate().all(|(index, b)| match index {
            0..2 => b.is_ascii_uppercase(),
            2..5 => b.is_ascii_uppercase() || b.is_ascii_digit(),
            _ => b.is_ascii_digit(),
        })
}

fn is_mbid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, b)| match index {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn filled(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

fn join_credit(credit: &[MbCredit]) -> String {
    credit
        .iter()
        .map(|part| {
            let name = part
                .name
                .as_deref()
                .or_else(|| part.artist.as_ref()?.name.as_deref())
                .unwrap_or_default();
            format!("{name}{}", part.joinphrase.as_deref().unwrap_or_default())
        })
        .collect()
}

fn single_artist_id(credit: &[MbCredit]) -> Option<String> {
    let [only] = credit else {
        return None;
    };
    if only.name.as_deref() == Some(VARIOUS_ARTISTS_NAME) {
        return None;
    }
    filled(only.artist.as_ref()?.id.clone()).filter(|id| id != VARIOUS_ARTISTS_MBID)
}

fn year(date: &str) -> Option<i32> {
    date.chars()
        .take(4)
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

fn to_candidate(
    group: MbReleaseGroup,
    release: Option<&[MbCredit]>,
    recording: Option<&[MbCredit]>,
) -> Option<AlbumCandidate> {
    let credit = [group.artist_credit.as_deref(), release, recording]
        .into_iter()
        .flatten()
        .find(|credit| !credit.is_empty())
        .unwrap_or_default();
    let artist = join_credit(credit);
    let artist_mb_id = single_artist_id(credit);
    Some(AlbumCandidate {
        musicbrainz_id: filled(group.id)?,
        name: group.title.unwrap_or_default(),
        artist,
        artist_mb_id,
        primary_type: filled(group.primary_type),
        secondary_types: group.secondary_types.unwrap_or_default(),
        year: group.first_release_date.as_deref().and_then(year),
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    })
}

fn from_recordings(recordings: Vec<MbRecording>) -> Vec<AlbumCandidate> {
    let mut candidates = Vec::new();
    for recording in recordings {
        for release in recording.releases.unwrap_or_default() {
            if release
                .status
                .as_deref()
                .is_some_and(|status| !status.is_empty() && status != "Official")
            {
                continue;
            }
            candidates.extend(release.release_group.and_then(|group| {
                to_candidate(
                    group,
                    release.artist_credit.as_deref(),
                    recording.artist_credit.as_deref(),
                )
            }));
        }
    }
    candidates
}

fn from_groups(groups: Vec<MbReleaseGroup>) -> impl Iterator<Item = AlbumCandidate> {
    groups
        .into_iter()
        .filter_map(|group| to_candidate(group, None, None))
}

fn album_rank(candidate: &AlbumCandidate) -> u8 {
    match candidate.primary_type.as_deref() {
        Some("Album") if candidate.secondary_types.is_empty() => 0,
        Some("Album") => 1,
        Some("EP") => 2,
        Some("Single") => 3,
        _ => 4,
    }
}

fn to_edition(release: MbEdition) -> Edition {
    let media = release.media.unwrap_or_default();
    let mut formats: Vec<&str> = Vec::new();
    for format in media.iter().filter_map(|m| m.format.as_deref()) {
        if !format.is_empty() && !formats.contains(&format) {
            formats.push(format);
        }
    }
    let track_count = (!media.is_empty()).then(|| {
        media
            .iter()
            .map(|m| m.track_count.unwrap_or_default())
            .fold(0, u32::saturating_add)
    });
    Edition {
        id: release.id,
        title: release.title.unwrap_or_default(),
        date: filled(release.date),
        country: filled(release.country),
        format: filled(Some(formats.join(" + "))),
        track_count,
        official: release.status.as_deref() == Some("Official"),
    }
}

fn to_track(disc: u32, track: MbTrack) -> ReleaseTrack {
    let recording = track.recording;
    let (title, length, isrcs, credit) = match recording {
        Some(r) => (r.title, r.length, r.isrcs, r.artist_credit),
        None => (None, None, None, None),
    };
    ReleaseTrack {
        disc,
        number: track.number.unwrap_or_default(),
        title: track.title.or(title).unwrap_or_default(),
        artist: join_credit(&track.artist_credit.or(credit).unwrap_or_default()),
        length_ms: track.length.or(length),
        isrcs: isrcs.unwrap_or_default(),
    }
}

fn no_answer() -> ClientError {
    ClientError::Unknown("MusicBrainz got no answer. Try again later.".to_string())
}

fn unreadable() -> ClientError {
    ClientError::Unknown("MusicBrainz gave an unreadable answer. Try again later.".to_string())
}

fn check_status(status: StatusCode) -> Result<(), ClientError> {
    if status.is_success() {
        return Ok(());
    }
    if status == StatusCode::NOT_FOUND {
        return Err(ClientError::NotFound);
    }
    let message = format!("MusicBrainz answered {}. Try again later.", status.as_u16());
    Err(if status.is_client_error() {
        ClientError::NotApplied(message)
    } else {
        ClientError::Unknown(message)
    })
}

fn retry_delay(response: &Response) -> Duration {
    response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        .map_or(DEFAULT_RETRY_WAIT, |value| {
            value
                .parse()
                .map_or(MAX_RETRY_WAIT, Duration::from_secs)
                .min(MAX_RETRY_WAIT)
        })
}

fn found<T>(answer: Result<T, ClientError>) -> Result<Option<T>, ClientError> {
    match answer {
        Err(ClientError::NotFound) => Ok(None),
        answer => answer.map(Some),
    }
}

pub struct MusicBrainzClient {
    http: Client,
    base: Url,
    limiter: Arc<RateLimiter>,
}

impl MusicBrainzClient {
    pub fn new(base: &Url, contact: &str, limiter: Arc<RateLimiter>) -> Result<Self, ClientError> {
        let agent = format!("cadence-bridge/{} ( {contact} )", env!("CARGO_PKG_VERSION"));
        let http = Client::builder()
            .user_agent(agent)
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| {
                ClientError::NotApplied(
                    "The MusicBrainz contact is not valid. Ask the administrator to fix it."
                        .to_string(),
                )
            })?;
        Ok(Self {
            http,
            base: base.clone(),
            limiter,
        })
    }

    fn url(&self, segments: &[&str]) -> Result<Url, ClientError> {
        if !segments.iter().all(|segment| is_safe_id(segment)) {
            return Err(ClientError::NotFound);
        }
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| no_answer())?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        params: &[(&str, &str)],
    ) -> Result<T, ClientError> {
        let url = self.url(segments)?;
        let mut retries = 0;
        loop {
            self.limiter.acquire().await;
            let response = self
                .http
                .get(url.clone())
                .query(params)
                .query(&[("fmt", "json")])
                .header(ACCEPT, "application/json")
                .send()
                .await
                .map_err(|_| no_answer())?;
            let status = response.status();
            let busy = matches!(
                status,
                StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS
            );
            if busy && retries < MAX_RETRIES {
                retries += 1;
                self.limiter.pause(retry_delay(&response)).await;
                continue;
            }
            check_status(status)?;
            return response.json().await.map_err(|_| unreadable());
        }
    }

    async fn by_isrc(&self, isrc: &str) -> Result<Vec<AlbumCandidate>, ClientError> {
        let code = isrc.replace('-', "").to_uppercase();
        if !valid_isrc(&code) {
            return Ok(Vec::new());
        }
        let search = format!("isrc:{code}");
        let limit = PAGE_SIZE.to_string();
        let mut candidates = Vec::new();
        for page in 0..MAX_PAGES {
            let offset = page * PAGE_SIZE;
            let data: MbRecordingSearch = self
                .get(
                    &["recording"],
                    &[
                        ("query", &search),
                        ("limit", &limit),
                        ("offset", &offset.to_string()),
                    ],
                )
                .await?;
            let recordings = data.recordings.unwrap_or_default();
            let count = recordings.len();
            candidates.extend(from_recordings(recordings));
            if count < PAGE_SIZE || offset + count >= data.count.unwrap_or_default() {
                break;
            }
        }
        Ok(candidates)
    }

    async fn by_recording(
        &self,
        artist: &str,
        title: &str,
    ) -> Result<Vec<AlbumCandidate>, ClientError> {
        let search = query("recording", title, artist);
        let limit = PAGE_SIZE.to_string();
        let data: MbRecordingSearch = self
            .get(
                &["recording"],
                &[("query", &search), ("limit", &limit), ("offset", "0")],
            )
            .await?;
        Ok(from_recordings(data.recordings.unwrap_or_default()))
    }

    async fn by_album(
        &self,
        artist: &str,
        album: &str,
    ) -> Result<Vec<AlbumCandidate>, ClientError> {
        let search = query("releasegroup", album, artist);
        let limit = RELEASE_GROUP_LIMIT.to_string();
        let data: MbReleaseGroups = self
            .get(&["release-group"], &[("query", &search), ("limit", &limit)])
            .await?;
        Ok(from_groups(data.release_groups.unwrap_or_default()).collect())
    }

    async fn artist_id(&self, artist: &str) -> Result<Option<String>, ClientError> {
        let artist = artist.trim();
        if artist.is_empty() || is_mbid(artist) {
            return Ok(filled(Some(artist.to_lowercase())));
        }
        let search = format!("artist:{}", phrase(artist));
        let data: MbArtists = self
            .get(&["artist"], &[("query", &search), ("limit", "1")])
            .await?;
        Ok(data
            .artists
            .unwrap_or_default()
            .into_iter()
            .find_map(|found| filled(found.id)))
    }

    async fn by_artist(&self, artist: &str) -> Result<Vec<AlbumCandidate>, ClientError> {
        let Some(id) = self.artist_id(artist).await? else {
            return Ok(Vec::new());
        };
        let limit = PAGE_SIZE.to_string();
        let mut candidates = Vec::new();
        for page in 0..MAX_PAGES {
            let offset = page * PAGE_SIZE;
            let data: MbReleaseGroups = self
                .get(
                    &["release-group"],
                    &[
                        ("artist", &id),
                        ("inc", "artist-credits"),
                        ("limit", &limit),
                        ("offset", &offset.to_string()),
                    ],
                )
                .await?;
            let groups = data.release_groups.unwrap_or_default();
            let count = groups.len();
            candidates.extend(from_groups(groups));
            if count < PAGE_SIZE || offset + count >= data.release_group_count.unwrap_or_default() {
                break;
            }
        }
        candidates.sort_by_cached_key(|c| {
            (
                album_rank(c),
                c.year.is_none(),
                c.year,
                c.musicbrainz_id.clone(),
            )
        });
        Ok(candidates)
    }

    async fn group_by_id(&self, mbid: &str) -> Result<Option<AlbumCandidate>, ClientError> {
        if !is_mbid(mbid) {
            return Ok(None);
        }
        let group: Option<MbReleaseGroup> = found(
            self.get(&["release-group", mbid], &[("inc", "artist-credits")])
                .await,
        )?;
        Ok(group.and_then(|group| to_candidate(group, None, None)))
    }

    async fn group_of_release(&self, mbid: &str) -> Result<Option<AlbumCandidate>, ClientError> {
        if !is_mbid(mbid) {
            return Ok(None);
        }
        let release: Option<MbRelease> = found(
            self.get(
                &["release", mbid],
                &[("inc", "release-groups+artist-credits")],
            )
            .await,
        )?;
        Ok(release.and_then(|release| {
            to_candidate(
                release.release_group?,
                release.artist_credit.as_deref(),
                None,
            )
        }))
    }

    async fn read_editions(&self, group: &str) -> Result<Vec<Edition>, ClientError> {
        if !is_safe_id(group) {
            return Err(ClientError::NotFound);
        }
        let limit = PAGE_SIZE.to_string();
        let data: MbEditions = self
            .get(
                &["release"],
                &[
                    ("release-group", group),
                    ("inc", "media"),
                    ("limit", &limit),
                ],
            )
            .await?;
        let mut editions: Vec<Edition> = data
            .releases
            .unwrap_or_default()
            .into_iter()
            .map(to_edition)
            .collect();
        editions.sort_by(|a, b| {
            let date = |e: &Edition| e.date.clone().unwrap_or_else(|| "9999".to_string());
            b.official
                .cmp(&a.official)
                .then_with(|| date(a).cmp(&date(b)))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(editions)
    }

    async fn read_tracks(&self, release: &str) -> Result<Vec<ReleaseTrack>, ClientError> {
        let data: MbReleaseContent = self
            .get(
                &["release", release],
                &[("inc", "recordings+artist-credits+isrcs")],
            )
            .await?;
        Ok((1..)
            .zip(data.media.unwrap_or_default())
            .flat_map(|(index, medium)| {
                let disc = medium.position.unwrap_or(index);
                medium
                    .tracks
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |track| to_track(disc, track))
            })
            .collect())
    }
}

impl Catalog for MusicBrainzClient {
    fn search_by_isrc<'a>(&'a self, isrc: &'a str) -> Candidates<'a> {
        Box::pin(self.by_isrc(isrc))
    }

    fn search_recordings<'a>(&'a self, artist: &'a str, title: &'a str) -> Candidates<'a> {
        Box::pin(self.by_recording(artist, title))
    }

    fn search_release_groups<'a>(&'a self, artist: &'a str, album: &'a str) -> Candidates<'a> {
        Box::pin(self.by_album(artist, album))
    }

    fn artist_release_groups<'a>(&'a self, artist: &'a str) -> Candidates<'a> {
        Box::pin(self.by_artist(artist))
    }

    fn release_group_by_id<'a>(&'a self, mbid: &'a str) -> Candidate<'a> {
        Box::pin(self.group_by_id(mbid))
    }

    fn release_group_of_release<'a>(&'a self, mbid: &'a str) -> Candidate<'a> {
        Box::pin(self.group_of_release(mbid))
    }

    fn editions<'a>(&'a self, rg: &'a str) -> BoxFuture<'a, Result<Vec<Edition>, ClientError>> {
        Box::pin(self.read_editions(rg))
    }

    fn release_tracks<'a>(
        &'a self,
        release: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ReleaseTrack>, ClientError>> {
        Box::pin(self.read_tracks(release))
    }
}

enum Reference {
    Group(String),
    Release(String),
    Either(String),
}

fn parse_reference(text: &str) -> Option<Reference> {
    let text = text.trim();
    if is_mbid(text) {
        return Some(Reference::Either(text.to_lowercase()));
    }
    let url = Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !LINK_HOSTS.contains(&url.host_str()?) {
        return None;
    }
    let mut segments = url.path_segments()?;
    let kind = segments.next()?;
    let id = segments.next().filter(|id| is_mbid(id))?.to_lowercase();
    match kind {
        "release-group" => Some(Reference::Group(id)),
        "release" => Some(Reference::Release(id)),
        _ => None,
    }
}

pub fn is_reference(text: &str) -> bool {
    parse_reference(text).is_some()
}

pub async fn find_release_group(
    catalog: &dyn Catalog,
    text: &str,
) -> Result<Option<AlbumCandidate>, ClientError> {
    match parse_reference(text) {
        Some(Reference::Group(id)) => catalog.release_group_by_id(&id).await,
        Some(Reference::Release(id)) => catalog.release_group_of_release(&id).await,
        Some(Reference::Either(id)) => match catalog.release_group_by_id(&id).await? {
            Some(group) => Ok(Some(group)),
            None => catalog.release_group_of_release(&id).await,
        },
        None => Err(ClientError::NotApplied(
            "That is not a MusicBrainz release ID or link. Paste one from musicbrainz.org."
                .to_string(),
        )),
    }
}
