mod common;

use bridge_core::decisions::{is_rejected, keep_decisions, match_counts};
use bridge_core::model::{Decision, LibrarySong, SourceTrack, TrackMatch};
use common::{match_with, song, track};

fn tracks() -> Vec<SourceTrack> {
    [
        ("doubt-1", "Alpha"),
        ("missing", "Beta"),
        ("doubt-2", "Gamma"),
        ("sure", "Delta"),
    ]
    .into_iter()
    .map(|(id, name)| SourceTrack {
        id: id.into(),
        name: name.into(),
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

fn matched(songs: &[LibrarySong]) -> Vec<TrackMatch> {
    tracks()
        .iter()
        .enumerate()
        .map(|(position, t)| match_with(position, t, |_| songs.to_vec()))
        .collect()
}

fn counted(matches: &[TrackMatch]) -> Vec<&str> {
    matches
        .iter()
        .filter(|m| match_counts(m))
        .filter_map(|m| m.library.as_ref().map(|s| s.id.as_str()))
        .collect()
}

#[test]
fn only_certain_and_accepted_matches_count() {
    let mut matches = matched(&songs("n-alpha"));
    assert_eq!(counted(&matches), ["n-delta"]);
    matches[0].decision = Some(Decision::Accepted);
    matches[2].decision = Some(Decision::Rejected);
    assert_eq!(counted(&matches), ["n-alpha", "n-delta"]);
}

#[test]
fn only_a_rejected_doubtful_match_is_rejected() {
    let mut matches = matched(&songs("n-alpha"));
    assert!(!is_rejected(&matches[0]));
    matches[0].decision = Some(Decision::Rejected);
    assert!(is_rejected(&matches[0]));
    matches[3].decision = Some(Decision::Rejected);
    assert!(!is_rejected(&matches[3]));
}

#[test]
fn keeps_a_decision_after_a_rematch_only_for_the_same_song() {
    let mut old = matched(&songs("n-alpha"));
    old[0].decision = Some(Decision::Accepted);
    old[2].decision = Some(Decision::Rejected);
    let mut new = matched(&songs("n-alpha-new"));
    keep_decisions(&mut new, &old);
    assert_eq!(new[0].decision, None);
    assert_eq!(new[2].decision, Some(Decision::Rejected));
}

#[test]
fn drops_a_decision_when_the_track_at_a_position_changed() {
    let mut old = matched(&songs("n-alpha"));
    old[0].decision = Some(Decision::Accepted);
    let mut new = matched(&songs("n-alpha"));
    new[0].track.id = "other".into();
    keep_decisions(&mut new, &old);
    assert_eq!(new[0].decision, None);
}
