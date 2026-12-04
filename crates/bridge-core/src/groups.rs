use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::candidates::AlbumCandidate;
use crate::decisions::is_rejected;
use crate::model::{Confidence, SourceTrack, TrackMatch};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SearchMode {
    Auto,
    Song,
    Album,
    Artist,
    #[serde(rename = "mbid")]
    MusicBrainzId,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastSearch {
    pub mode: SearchMode,
    pub found: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumGroup {
    pub id: String,
    pub album_name: String,
    pub artist_name: String,
    pub tracks: Vec<TrackMatch>,
    pub candidates: Vec<AlbumCandidate>,
    pub selected: Option<String>,
    pub skipped: bool,
    pub last_search: Option<LastSearch>,
}

fn first_artist(track: &SourceTrack) -> &str {
    track.artists.first().map_or("", String::as_str)
}

fn album_key(track: &SourceTrack) -> String {
    if !track.album_id.is_empty() {
        return track.album_id.clone();
    }
    let named = Value::from(vec![first_artist(track), track.album.as_str()]);
    format!("name:{named}")
}

fn new_group(id: String, tracks: Vec<TrackMatch>) -> Option<AlbumGroup> {
    let first = &tracks.first()?.track;
    Some(AlbumGroup {
        id,
        album_name: first.album.clone(),
        artist_name: first_artist(first).to_string(),
        tracks,
        candidates: Vec::new(),
        selected: None,
        skipped: false,
        last_search: None,
    })
}

pub fn build_album_groups(matches: &[TrackMatch], previous: Vec<AlbumGroup>) -> Vec<AlbumGroup> {
    let mut grouped: Vec<(String, Vec<TrackMatch>)> = Vec::new();
    for m in matches
        .iter()
        .filter(|m| m.confidence == Confidence::None || is_rejected(m))
    {
        let key = album_key(&m.track);
        match grouped.iter_mut().find(|(id, _)| *id == key) {
            Some((_, tracks)) => tracks.push(m.clone()),
            None => grouped.push((key, vec![m.clone()])),
        }
    }

    let mut groups = Vec::new();
    for mut group in previous {
        if let Some(index) = grouped.iter().position(|(id, _)| *id == group.id) {
            group.tracks = grouped.remove(index).1;
            groups.push(group);
        }
    }
    groups.extend(
        grouped
            .into_iter()
            .filter_map(|(id, tracks)| new_group(id, tracks)),
    );
    groups
}
