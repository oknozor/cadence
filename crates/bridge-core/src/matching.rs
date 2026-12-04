use std::cmp::Reverse;
use std::collections::HashMap;

use crate::model::{Confidence, LibraryQuery, LibrarySong, MatchMethod, SourceTrack, TrackMatch};
use crate::normalize::{
    artist_name, artist_overlap, clean, contains_run, fold, normalize, normalize_isrc,
    replace_brackets, search_title, version_key, without_article,
};

const ALBUM_NOISE: [&str; 15] = [
    "original",
    "motion",
    "soundtrack",
    "ost",
    "score",
    "bof",
    "music",
    "from",
    "deluxe",
    "edition",
    "version",
    "remaster",
    "remastered",
    "expanded",
    "anniversary",
];

const GENERIC_ALBUM: [&str; 13] = [
    "greatest",
    "hits",
    "best",
    "essential",
    "collection",
    "anthology",
    "ultimate",
    "gold",
    "live",
    "various",
    "top",
    "chansons",
    "compilation",
];

const CLOSE_LENGTH_MS: u32 = 3000;
const ROUGH_LENGTH_MS: u32 = 10000;

pub fn duration_close(a_ms: u32, b_s: u32, tolerance_ms: u32) -> bool {
    length_gap(a_ms, b_s) <= u64::from(tolerance_ms)
}

fn length_gap(a_ms: u32, b_s: u32) -> u64 {
    u64::from(a_ms).abs_diff(u64::from(b_s) * 1000)
}

fn title_tokens(title: &str) -> Vec<String> {
    without_article(
        normalize(title)
            .split_whitespace()
            .map(String::from)
            .collect(),
    )
}

fn album_tokens(album: &str) -> Vec<String> {
    let bare = replace_brackets(&fold(album), |_, _| " ".into())
        .replace(['-', '\u{2013}', '\u{2014}', ':', '/'], " ");
    without_article(
        clean(&bare)
            .split_whitespace()
            .filter(|w| !ALBUM_NOISE.contains(w))
            .map(String::from)
            .collect(),
    )
}

fn is_specific_album(tokens: &[String]) -> bool {
    tokens.len() >= 3 && !tokens.iter().any(|t| GENERIC_ALBUM.contains(&t.as_str()))
}

fn same_album(a: &str, b: &str) -> bool {
    let left = album_tokens(a);
    let right = album_tokens(b);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    left == right
        || (is_specific_album(&left)
            && is_specific_album(&right)
            && (contains_run(&left, &right) || contains_run(&right, &left)))
}

pub fn searches_for(track: &SourceTrack) -> Vec<LibraryQuery> {
    let album = album_tokens(&track.album);
    let first_artist = track.artists.first().map_or("", String::as_str);
    let artist_and_name = [first_artist, &track.name]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let specific_album = if is_specific_album(&album) {
        album.join(" ")
    } else {
        String::new()
    };
    [
        (artist_and_name, 20),
        (search_title(&track.name), 50),
        (specific_album, 100),
    ]
    .into_iter()
    .filter(|(text, _)| !text.is_empty())
    .map(|(text, limit)| LibraryQuery { text, limit })
    .collect()
}

fn closest_song<'a>(track: &SourceTrack, songs: &[&'a LibrarySong]) -> Option<&'a LibrarySong> {
    let title = title_tokens(&track.name);
    songs
        .iter()
        .copied()
        .filter(|song| {
            let other = title_tokens(&song.title);
            contains_run(&other, &title) || contains_run(&title, &other)
        })
        .min_by_key(|song| {
            (
                Reverse(same_album(&track.album, &song.album)),
                Reverse(artist_overlap(&track.artists, &song.artist)),
                length_gap(track.duration_ms, song.duration_s),
            )
        })
}

fn preferred_song<'a>(track: &SourceTrack, songs: &[&'a LibrarySong]) -> Option<&'a LibrarySong> {
    let album = normalize(&track.album);
    let on_album: Vec<_> = songs
        .iter()
        .copied()
        .filter(|s| !album.is_empty() && normalize(&s.album) == album)
        .collect();
    let pool = if on_album.is_empty() {
        songs
    } else {
        &on_album
    };
    pool.iter().copied().min_by(|a, b| a.id.cmp(&b.id))
}

struct Evaluated<'a> {
    song: &'a LibrarySong,
    score: u8,
    sure: bool,
    by_album: bool,
}

fn evaluate<'a>(track: &SourceTrack, song: &'a LibrarySong) -> Option<Evaluated<'a>> {
    let source_title = title_tokens(&track.name);
    let song_title = title_tokens(&song.title);
    if source_title.is_empty() || song_title.is_empty() {
        return None;
    }
    let equal = source_title == song_title;
    let album = same_album(&track.album, &song.album);
    let near = !equal
        && source_title.len().min(song_title.len()) >= 2
        && (contains_run(&song_title, &source_title) || contains_run(&source_title, &song_title));
    if !equal && !(near && album) {
        return None;
    }
    let artist = artist_overlap(&track.artists, &song.artist);
    let known = track.duration_ms > 0 && song.duration_s > 0;
    let length = known && duration_close(track.duration_ms, song.duration_s, CLOSE_LENGTH_MS);
    let rough_length = known && duration_close(track.duration_ms, song.duration_s, ROUGH_LENGTH_MS);
    let named = !artist_name(&song.artist).is_empty()
        && track.artists.iter().any(|a| !artist_name(a).is_empty());
    let specific = artist || is_specific_album(&album_tokens(&track.album));
    if !artist && !(album && specific) && (!length || !named) {
        return None;
    }
    if near && !artist && !rough_length {
        return None;
    }
    let version = version_key(&track.name) == version_key(&song.title);
    let by_artist = equal && artist && version && length;
    let by_album = equal && album && version && rough_length && specific;
    let score = [
        (equal, 16),
        (artist, 8),
        (version, 4),
        (length, 2),
        (album, 1),
    ]
    .into_iter()
    .filter_map(|(holds, points)| holds.then_some(points))
    .sum();
    Some(Evaluated {
        song,
        score,
        sure: by_artist || by_album,
        by_album: by_album && !by_artist,
    })
}

fn unique_songs(found: &[LibrarySong]) -> Vec<&LibrarySong> {
    let mut seen = HashMap::new();
    let mut songs: Vec<&LibrarySong> = Vec::new();
    for song in found {
        match seen.get(song.id.as_str()) {
            Some(&index) => songs[index] = song,
            None => {
                seen.insert(song.id.as_str(), songs.len());
                songs.push(song);
            }
        }
    }
    songs
}

fn unmatched(position: usize, track: &SourceTrack) -> TrackMatch {
    TrackMatch {
        position,
        track: track.clone(),
        library: None,
        closest: None,
        confidence: Confidence::None,
        method: None,
        doubtful: false,
        decision: None,
    }
}

pub fn pick_match(position: usize, track: &SourceTrack, found: &[LibrarySong]) -> TrackMatch {
    let songs = unique_songs(found);
    let none = unmatched(position, track);

    let isrc = track
        .isrc
        .as_deref()
        .map(normalize_isrc)
        .unwrap_or_default();
    if !isrc.is_empty() {
        let by_isrc: Vec<_> = songs
            .iter()
            .copied()
            .filter(|s| s.isrcs.iter().any(|value| normalize_isrc(value) == isrc))
            .collect();
        if let Some(song) = preferred_song(track, &by_isrc) {
            return TrackMatch {
                library: Some(song.clone()),
                confidence: Confidence::Exact,
                method: Some(MatchMethod::Isrc),
                ..none
            };
        }
    }

    let evaluated: Vec<_> = songs.iter().filter_map(|s| evaluate(track, s)).collect();
    let any_sure = evaluated.iter().any(|e| e.sure);
    let pool: Vec<_> = evaluated.iter().filter(|e| e.sure == any_sure).collect();
    let best = pool.iter().map(|e| e.score).max();
    let top: Vec<_> = pool.iter().filter(|e| Some(e.score) == best).collect();
    let candidates: Vec<_> = top.iter().map(|e| e.song).collect();
    let Some(song) = preferred_song(track, &candidates) else {
        return TrackMatch {
            closest: closest_song(track, &songs).cloned(),
            ..none
        };
    };
    let by_album = top.iter().any(|e| e.song.id == song.id && e.by_album);
    TrackMatch {
        library: Some(song.clone()),
        confidence: if any_sure {
            Confidence::High
        } else {
            Confidence::Low
        },
        method: Some(if by_album {
            MatchMethod::TitleAlbum
        } else {
            MatchMethod::TitleArtist
        }),
        doubtful: !any_sure,
        ..none
    }
}

pub fn is_sure(m: &TrackMatch) -> bool {
    m.confidence != Confidence::None && !m.doubtful
}
