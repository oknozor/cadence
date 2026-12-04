mod common;

use bridge_core::candidates::AlbumCandidate;
use bridge_core::decisions::keep_decisions;
use bridge_core::groups::{AlbumGroup, build_album_groups};
use bridge_core::model::{Decision, LibrarySong, SourceTrack, TrackMatch};
use common::{match_with, song, track};

fn tracks() -> Vec<SourceTrack> {
    [
        ("doubt-1", "Alpha", "shared", "Album"),
        ("missing", "Beta", "shared", "Album"),
        ("doubt-2", "Gamma", "own", "Own"),
        ("sure", "Delta", "sure", "Album"),
    ]
    .into_iter()
    .map(|(id, name, album_id, album)| SourceTrack {
        id: id.into(),
        name: name.into(),
        album_id: album_id.into(),
        album: album.into(),
        ..track()
    })
    .collect()
}

fn found(id: &str, title: &str, duration_s: u32) -> LibrarySong {
    LibrarySong {
        id: id.into(),
        title: title.into(),
        duration_s,
        ..song()
    }
}

fn songs(alpha: &str) -> Vec<LibrarySong> {
    vec![
        found(alpha, "Alpha", 300),
        found("n-gamma", "Gamma", 300),
        found("n-delta", "Delta", 200),
    ]
}

fn matched(tracks: &[SourceTrack], songs: &[LibrarySong]) -> Vec<TrackMatch> {
    tracks
        .iter()
        .enumerate()
        .map(|(position, t)| match_with(position, t, |_| songs.to_vec()))
        .collect()
}

fn layout(groups: &[AlbumGroup]) -> Vec<(&str, Vec<usize>)> {
    groups
        .iter()
        .map(|g| (g.id.as_str(), g.tracks.iter().map(|t| t.position).collect()))
        .collect()
}

fn release() -> AlbumCandidate {
    AlbumCandidate {
        musicbrainz_id: "mb-1".into(),
        name: "A".into(),
        artist: "B".into(),
        artist_mb_id: None,
        primary_type: None,
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }
}

fn choose_and_skip(group: &mut AlbumGroup) {
    group.candidates = vec![release()];
    group.selected = Some("mb-1".into());
    group.skipped = true;
}

#[test]
fn groups_unmatched_tracks_by_album() {
    let matches = matched(&tracks(), &[]);
    let groups = build_album_groups(&matches, Vec::new());
    assert_eq!(
        layout(&groups),
        [("shared", vec![0, 1]), ("own", vec![2]), ("sure", vec![3])]
    );
    for group in &groups {
        assert!(!group.album_name.is_empty());
        assert!(!group.artist_name.is_empty());
        assert!(!group.tracks.is_empty());
        assert!(group.candidates.is_empty());
        assert_eq!(group.selected, None);
        assert!(!group.skipped);
        assert_eq!(group.last_search, None);
    }
}

#[test]
fn leaves_undecided_matches_out_of_groups() {
    let matches = matched(&tracks(), &songs("n-alpha"));
    let groups = build_album_groups(&matches, Vec::new());
    assert_eq!(layout(&groups), [("shared", vec![1])]);
}

#[test]
fn adds_a_rejected_match_to_groups_and_removes_it_when_accepted_again() {
    let mut matches = matched(&tracks(), &songs("n-alpha"));
    let mut groups = build_album_groups(&matches, Vec::new());
    choose_and_skip(&mut groups[0]);

    matches[0].decision = Some(Decision::Rejected);
    matches[2].decision = Some(Decision::Rejected);
    let groups = build_album_groups(&matches, groups);
    assert_eq!(layout(&groups), [("shared", vec![0, 1]), ("own", vec![2])]);

    matches[0].decision = Some(Decision::Accepted);
    matches[2].decision = Some(Decision::Accepted);
    let groups = build_album_groups(&matches, groups);
    assert_eq!(layout(&groups), [("shared", vec![1])]);
    assert_eq!(groups[0].selected.as_deref(), Some("mb-1"));
    assert!(groups[0].skipped);
    assert_eq!(groups[0].candidates, [release()]);
}

#[test]
fn works_on_groups_reloaded_from_saved_progress() {
    let mut matches = matched(&tracks(), &songs("n-alpha"));
    matches[0].decision = Some(Decision::Rejected);
    let mut groups = build_album_groups(&matches, Vec::new());
    choose_and_skip(&mut groups[0]);
    let saved = serde_json::to_string(&groups).unwrap();
    let reloaded: Vec<AlbumGroup> = serde_json::from_str(&saved).unwrap();
    assert_eq!(reloaded, groups);

    matches[0].decision = Some(Decision::Accepted);
    let groups = build_album_groups(&matches, reloaded);
    assert_eq!(layout(&groups), [("shared", vec![1])]);
    assert_eq!(groups[0].selected.as_deref(), Some("mb-1"));
}

#[test]
fn groups_follow_the_decisions_kept_after_a_rematch() {
    let mut old = matched(&tracks(), &songs("n-alpha"));
    old[0].decision = Some(Decision::Accepted);
    old[2].decision = Some(Decision::Rejected);
    let previous = build_album_groups(&old, Vec::new());
    let mut new = matched(&tracks(), &songs("n-alpha-new"));
    keep_decisions(&mut new, &old);
    let groups = build_album_groups(&new, previous);
    assert_eq!(layout(&groups), [("shared", vec![1]), ("own", vec![2])]);
}

#[test]
fn uses_a_stable_key_for_a_group_without_a_spotify_album_id() {
    let unnamed = [SourceTrack {
        id: "n1".into(),
        name: "Alpha".into(),
        album_id: String::new(),
        ..track()
    }];
    let matches = matched(&unnamed, &[]);
    let first = build_album_groups(&matches, Vec::new());
    assert_eq!(first[0].id, r#"name:["Artist","Album"]"#);
    let again = build_album_groups(&matches, first);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, r#"name:["Artist","Album"]"#);
}
