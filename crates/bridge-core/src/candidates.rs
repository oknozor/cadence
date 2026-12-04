use std::cmp::Ordering;
use std::slice;

use serde::{Deserialize, Serialize};

use crate::groups::{AlbumGroup, LastSearch, SearchMode};
use crate::normalize::{artist_overlap, normalize};

pub const VARIOUS_ARTISTS_MBID: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

const VARIOUS_ARTISTS_NAME: &str = "Various Artists";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCandidate {
    pub musicbrainz_id: String,
    pub name: String,
    pub artist: String,
    pub artist_mb_id: Option<String>,
    pub primary_type: Option<String>,
    pub secondary_types: Vec<String>,
    pub year: Option<i32>,
    pub matched_track_ids: Vec<String>,
    pub probable_track_ids: Vec<String>,
}

fn add_unique(into: &mut Vec<String>, values: Vec<String>) {
    for value in values {
        if !into.contains(&value) {
            into.push(value);
        }
    }
}

fn add_track_ids(candidate: &mut AlbumCandidate, found: Vec<String>, probable: Vec<String>) {
    add_unique(&mut candidate.matched_track_ids, found);
    add_unique(&mut candidate.probable_track_ids, probable);
    let matched = &candidate.matched_track_ids;
    candidate
        .probable_track_ids
        .retain(|id| !matched.contains(id));
}

fn fill_missing(into: &mut AlbumCandidate, from: AlbumCandidate) {
    if into.name.is_empty() {
        into.name = from.name;
    }
    if into.artist.is_empty() {
        into.artist = from.artist;
    }
    if into.secondary_types.is_empty() {
        into.secondary_types = from.secondary_types;
    }
    into.artist_mb_id = into.artist_mb_id.take().or(from.artist_mb_id);
    into.primary_type = into.primary_type.take().or(from.primary_type);
    into.year = into.year.or(from.year);
    add_track_ids(into, from.matched_track_ids, from.probable_track_ids);
}

pub fn merge_candidates(into: &mut Vec<AlbumCandidate>, found: Vec<AlbumCandidate>) {
    for mut result in found {
        let existing = into
            .iter_mut()
            .find(|c| c.musicbrainz_id == result.musicbrainz_id);
        match existing {
            Some(existing) => fill_missing(existing, result),
            None => {
                let matched = std::mem::take(&mut result.matched_track_ids);
                let probable = std::mem::take(&mut result.probable_track_ids);
                add_track_ids(&mut result, matched, probable);
                into.push(result);
            }
        }
    }
}

fn is_full_album(candidate: &AlbumCandidate) -> bool {
    candidate.primary_type.as_deref() == Some("Album") && candidate.secondary_types.is_empty()
}

fn type_rank(candidate: &AlbumCandidate) -> u8 {
    if is_full_album(candidate) {
        return 0;
    }
    match candidate.primary_type.as_deref() {
        Some("EP") => 1,
        Some("Single") => 2,
        _ => 3,
    }
}

fn same_title(candidate: &AlbumCandidate, album_name: &str) -> bool {
    let title = normalize(album_name);
    !title.is_empty() && normalize(&candidate.name) == title
}

fn covered_count(candidate: &AlbumCandidate) -> usize {
    candidate.matched_track_ids.len() + candidate.probable_track_ids.len()
}

fn compare_candidates(a: &AlbumCandidate, b: &AlbumCandidate, album_name: &str) -> Ordering {
    covered_count(b)
        .cmp(&covered_count(a))
        .then_with(|| b.matched_track_ids.len().cmp(&a.matched_track_ids.len()))
        .then_with(|| same_title(b, album_name).cmp(&same_title(a, album_name)))
        .then_with(|| type_rank(a).cmp(&type_rank(b)))
        .then_with(|| (a.year.is_none(), a.year).cmp(&(b.year.is_none(), b.year)))
        .then_with(|| a.musicbrainz_id.cmp(&b.musicbrainz_id))
}

pub fn sort_candidates(c: &mut [AlbumCandidate], album_name: &str) {
    c.sort_by(|a, b| compare_candidates(a, b, album_name));
}

pub fn preselect(group: &AlbumGroup) -> Option<String> {
    if let [only] = group.candidates.as_slice() {
        return (only.artist != VARIOUS_ARTISTS_NAME).then(|| only.musicbrainz_id.clone());
    }
    let full_albums: Vec<_> = group
        .candidates
        .iter()
        .filter(|c| {
            is_full_album(c)
                && artist_overlap(slice::from_ref(&group.artist_name), &c.artist)
                && group
                    .tracks
                    .iter()
                    .all(|t| c.matched_track_ids.contains(&t.track.id))
        })
        .collect();
    if let [only] = full_albums.as_slice() {
        return Some(only.musicbrainz_id.clone());
    }
    let same_name: Vec<_> = full_albums
        .into_iter()
        .filter(|c| same_title(c, &group.album_name))
        .collect();
    match same_name.as_slice() {
        [only] => Some(only.musicbrainz_id.clone()),
        _ => None,
    }
}

pub fn apply_search(group: &mut AlbumGroup, mode: SearchMode, found: Vec<AlbumCandidate>) {
    let mut merged = Vec::new();
    merge_candidates(&mut merged, found);
    group.last_search = Some(LastSearch {
        mode,
        found: merged.len(),
    });
    if merged.is_empty() {
        return;
    }
    let chosen = group
        .candidates
        .iter()
        .find(|c| Some(&c.musicbrainz_id) == group.selected.as_ref())
        .cloned();
    let keeps_choice = chosen.is_some();
    merge_candidates(&mut merged, chosen.into_iter().collect());
    sort_candidates(&mut merged, &group.album_name);
    group.candidates = merged;
    if !keeps_choice {
        group.selected = preselect(group);
    }
}
