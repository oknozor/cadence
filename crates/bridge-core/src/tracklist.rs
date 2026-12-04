use serde::{Deserialize, Serialize};

use crate::groups::AlbumGroup;
use crate::model::SourceTrack;
use crate::normalize::{artist_overlap, normalize, normalize_isrc, version_key};

const LENGTH_TOLERANCE_MS: u32 = 5000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Edition {
    pub id: String,
    pub title: String,
    pub date: Option<String>,
    pub country: Option<String>,
    pub format: Option<String>,
    pub track_count: Option<u32>,
    pub official: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrack {
    pub disc: u32,
    pub number: String,
    pub title: String,
    pub artist: String,
    pub length_ms: Option<u32>,
    pub isrcs: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SongState {
    Found,
    Probable,
    NotFound,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongMatch {
    pub track_id: String,
    pub state: SongState,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListedTrack {
    pub disc: u32,
    pub number: String,
    pub title: String,
    pub artist: String,
    pub length_ms: Option<u32>,
    pub matches: Vec<SongMatch>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongStatus {
    pub track_id: String,
    pub name: String,
    pub state: SongState,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackList {
    pub musicbrainz_id: String,
    pub edition_id: Option<String>,
    pub editions: Vec<Edition>,
    pub tracks: Vec<ListedTrack>,
    pub songs: Vec<SongStatus>,
}

pub fn song_state(song: &SourceTrack, track: &ReleaseTrack) -> SongState {
    let isrc = song.isrc.as_deref().map(normalize_isrc).unwrap_or_default();
    if !isrc.is_empty() && track.isrcs.iter().any(|v| normalize_isrc(v) == isrc) {
        return SongState::Found;
    }
    let title = normalize(&song.name);
    if title.is_empty() || title != normalize(&track.title) {
        return SongState::NotFound;
    }
    let artist = artist_overlap(&song.artists, &track.artist);
    let length = track
        .length_ms
        .is_some_and(|ms| ms.abs_diff(song.duration_ms) <= LENGTH_TOLERANCE_MS);
    if artist && length && version_key(&song.name) == version_key(&track.title) {
        return SongState::Found;
    }
    if artist || length {
        SongState::Probable
    } else {
        SongState::NotFound
    }
}

fn best(song: &SourceTrack, tracks: &[ReleaseTrack]) -> SongState {
    let mut result = SongState::NotFound;
    for track in tracks {
        match song_state(song, track) {
            SongState::Found => return SongState::Found,
            SongState::Probable => result = SongState::Probable,
            SongState::NotFound => {}
        }
    }
    result
}

fn listed(group: &AlbumGroup, track: ReleaseTrack) -> ListedTrack {
    let matches = group
        .tracks
        .iter()
        .map(|t| SongMatch {
            track_id: t.track.id.clone(),
            state: song_state(&t.track, &track),
        })
        .filter(|m| m.state != SongState::NotFound)
        .collect();
    ListedTrack {
        disc: track.disc,
        number: track.number,
        title: track.title,
        artist: track.artist,
        length_ms: track.length_ms,
        matches,
    }
}

pub fn build_track_list(
    group: &AlbumGroup,
    musicbrainz_id: &str,
    editions: Vec<Edition>,
    edition_id: Option<String>,
    tracks: Vec<ReleaseTrack>,
) -> TrackList {
    let songs = group
        .tracks
        .iter()
        .map(|t| SongStatus {
            track_id: t.track.id.clone(),
            name: t.track.name.clone(),
            state: best(&t.track, &tracks),
        })
        .collect();
    TrackList {
        musicbrainz_id: musicbrainz_id.to_string(),
        edition_id,
        editions,
        tracks: tracks.into_iter().map(|t| listed(group, t)).collect(),
        songs,
    }
}
