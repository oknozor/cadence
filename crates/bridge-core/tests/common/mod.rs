use bridge_core::matching::{is_sure, pick_match, searches_for};
use bridge_core::model::{LibraryQuery, LibrarySong, SourceTrack, TrackMatch};

pub fn track() -> SourceTrack {
    SourceTrack {
        id: "sp-1".into(),
        name: "Song".into(),
        artists: vec!["Artist".into()],
        album: "Album".into(),
        album_id: "sa-1".into(),
        duration_ms: 200000,
        isrc: None,
    }
}

pub fn song() -> LibrarySong {
    LibrarySong {
        id: "ns-1".into(),
        title: "Song".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        album_id: "na-1".into(),
        duration_s: 200,
        isrcs: Vec::new(),
        musicbrainz_id: None,
        track: Some(1),
        disc: Some(1),
    }
}

pub fn match_with(
    position: usize,
    track: &SourceTrack,
    mut search: impl FnMut(&LibraryQuery) -> Vec<LibrarySong>,
) -> TrackMatch {
    let mut found = Vec::new();
    let mut best = pick_match(position, track, &found);
    for query in searches_for(track) {
        found.extend(search(&query));
        best = pick_match(position, track, &found);
        if is_sure(&best) {
            break;
        }
    }
    best
}
