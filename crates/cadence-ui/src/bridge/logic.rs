use std::future::Future;

use bridge_core::candidates::AlbumCandidate;
use bridge_core::groups::{AlbumGroup, SearchMode};
use bridge_core::model::{
    Confidence, ConfirmSummary, Decision, ImportSummary, LibrarySong, LidarrCheck,
    LidarrCheckState, PlanAction, PlannedAlbum, ProfileSource, SearchRequest, SourceTrack,
    SpotifyStatus, TrackMatch,
};
use bridge_core::tracklist::{Edition, ListedTrack, SongState};
use chrono::{DateTime, TimeZone};

use crate::views::Route;

const SPOTIFY: &str = "spotify";
const VARIOUS_ARTISTS: &str = "Various Artists";
const MAX_FAILURES_IN_A_ROW: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub enum Working {
    Idle,
    Connecting,
    Importing(String),
    Removing(String),
}

fn counted(count: usize, one: &str, many: &str) -> String {
    let word = if count == 1 { one } else { many };
    format!("{count} {word}")
}

pub fn songs_text(count: usize) -> String {
    counted(count, "song", "songs")
}

pub fn source_label(source: &str) -> &str {
    if source == SPOTIFY { "Spotify" } else { source }
}

pub fn import_counts_text(summary: &ImportSummary) -> String {
    let synced = if summary.synced {
        ", synced before"
    } else {
        ""
    };
    format!(
        "{}, {} in Navidrome{synced}",
        songs_text(summary.track_count),
        summary.matched_count
    )
}

pub fn import_status_text(summary: &ImportSummary) -> String {
    if summary.request_count == 0 {
        return if summary.open_album_count > 0 {
            format!(
                "{} to choose",
                counted(summary.open_album_count, "album", "albums")
            )
        } else {
            "Nothing requested yet".to_string()
        };
    }
    let running = summary
        .request_count
        .saturating_sub(summary.completed_count + summary.attention_count);
    let mut parts = vec![format!(
        "{} of {} albums downloaded",
        summary.completed_count, summary.request_count
    )];
    if running > 0 {
        parts.push(format!("{running} in progress"));
    }
    if summary.attention_count > 0 {
        parts.push(format!("{} need attention", summary.attention_count));
    }
    parts.join(", ")
}

pub fn next_route(summary: &ImportSummary) -> Route {
    let id = summary.id.clone();
    if summary.request_count > 0 {
        Route::BridgeProgress { id }
    } else {
        Route::BridgeReview { id }
    }
}

pub fn find_import<'a>(
    imports: &'a [ImportSummary],
    playlist_id: &str,
) -> Option<&'a ImportSummary> {
    imports
        .iter()
        .find(|summary| summary.source == SPOTIFY && summary.source_playlist_id == playlist_id)
}

pub fn import_label(existing: Option<&ImportSummary>) -> &'static str {
    if existing.is_some() {
        "Import again"
    } else {
        "Import"
    }
}

pub fn can_remove(working: &Working) -> bool {
    *working == Working::Idle
}

pub fn can_import(connected: bool, working: &Working) -> bool {
    connected && *working == Working::Idle
}

pub fn remove_warning(name: &str) -> String {
    format!(
        "Remove \"{name}\" from this app? Its choices and request history are lost. Lidarr downloads and the Navidrome playlist stay."
    )
}

pub fn login_text<Z: TimeZone>(status: &SpotifyStatus, zone: &Z) -> String
where
    Z::Offset: std::fmt::Display,
{
    if !status.connected {
        return "Not connected. Connect Spotify to choose a playlist.".to_string();
    }
    status
        .expires_at
        .as_deref()
        .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
        .map_or_else(
            || "Connected".to_string(),
            |time| {
                format!(
                    "Connected until {}",
                    time.with_timezone(zone).format("%H:%M")
                )
            },
        )
}

pub fn decision_label(decision: Option<Decision>) -> &'static str {
    match decision {
        Some(Decision::Accepted) => "Accepted",
        Some(Decision::Rejected) => "Rejected",
        None => "Undecided",
    }
}

pub fn confidence_label(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Exact => "Exact match",
        Confidence::High => "Good match",
        Confidence::Low => "Doubtful match",
        Confidence::None => "No match",
    }
}

pub fn format_duration(ms: u64) -> String {
    let seconds = (ms + 500) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn track_title(track: &SourceTrack) -> String {
    format!("{} - {}", track.name, track.artists.join(", "))
}

pub fn library_title(found: &TrackMatch) -> String {
    found.library.as_ref().map_or_else(
        || "No song in Navidrome".to_string(),
        |song| format!("{} - {}", song.title, song.artist),
    )
}

pub fn library_detail(song: &LibrarySong) -> String {
    format!(
        "{} - {} ({}, {})",
        song.title,
        song.artist,
        format_duration(u64::from(song.duration_s) * 1000),
        song.album
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GroupState {
    Skipped,
    Chosen,
    Open,
}

pub fn group_label(group: &AlbumGroup) -> String {
    format!("{} by {}", group.album_name, group.artist_name)
}

pub fn group_state(group: &AlbumGroup) -> GroupState {
    if group.skipped {
        GroupState::Skipped
    } else if group.selected.is_some() {
        GroupState::Chosen
    } else {
        GroupState::Open
    }
}

pub fn can_continue_review(groups: &[AlbumGroup]) -> bool {
    groups
        .iter()
        .all(|group| group_state(group) != GroupState::Open)
}

pub fn offer_sync_directly(groups: &[AlbumGroup]) -> bool {
    groups
        .iter()
        .all(|group| group_state(group) == GroupState::Skipped)
}

pub fn open_groups(groups: &[AlbumGroup]) -> Vec<&AlbumGroup> {
    groups
        .iter()
        .filter(|group| group_state(group) == GroupState::Open)
        .collect()
}

pub fn unresolved_text(count: usize) -> String {
    if count == 1 {
        "1 album is not resolved. Choose a release or skip it.".to_string()
    } else {
        format!("{count} albums are not resolved. Choose a release or skip them.")
    }
}

pub fn skip_unresolved_label(count: usize) -> String {
    if count == 1 {
        "Skip 1 unresolved album and continue".to_string()
    } else {
        format!("Skip all {count} unresolved albums and continue")
    }
}

pub fn is_folded(group: &AlbumGroup, asked: Option<bool>) -> bool {
    asked.unwrap_or(group_state(group) != GroupState::Open)
}

fn selected_candidate(group: &AlbumGroup) -> Option<&AlbumCandidate> {
    group
        .candidates
        .iter()
        .find(|c| Some(&c.musicbrainz_id) == group.selected.as_ref())
}

pub fn card_state_text(group: &AlbumGroup) -> String {
    match group_state(group) {
        GroupState::Skipped => "Skipped".to_string(),
        GroupState::Chosen => selected_candidate(group).map_or_else(
            || "Release chosen".to_string(),
            |c| match c.year {
                Some(year) => format!("Chosen: {} ({year})", c.name),
                None => format!("Chosen: {}", c.name),
            },
        ),
        GroupState::Open if group.candidates.is_empty() => "No release chosen".to_string(),
        GroupState::Open => format!(
            "{} found",
            counted(group.candidates.len(), "release", "releases")
        ),
    }
}

#[derive(Debug, PartialEq)]
pub struct Coverage<'a> {
    pub found: Vec<&'a SourceTrack>,
    pub probable: Vec<&'a SourceTrack>,
    pub not_found: Vec<&'a SourceTrack>,
}

pub fn coverage_of<'a>(group: &'a AlbumGroup, candidate: &AlbumCandidate) -> Coverage<'a> {
    let mut coverage = Coverage {
        found: Vec::new(),
        probable: Vec::new(),
        not_found: Vec::new(),
    };
    for found in &group.tracks {
        let track = &found.track;
        if candidate.matched_track_ids.contains(&track.id) {
            coverage.found.push(track);
        } else if candidate.probable_track_ids.contains(&track.id) {
            coverage.probable.push(track);
        } else {
            coverage.not_found.push(track);
        }
    }
    coverage
}

pub fn song_names(tracks: &[&SourceTrack]) -> String {
    tracks
        .iter()
        .map(|track| track.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn candidate_coverage(group: &AlbumGroup, candidate: &AlbumCandidate) -> String {
    let coverage = coverage_of(group, candidate);
    let sure = format!("{} of {} songs", coverage.found.len(), group.tracks.len());
    if coverage.probable.is_empty() {
        sure
    } else {
        format!("{sure}, {} probable", coverage.probable.len())
    }
}

pub fn candidate_text(group: &AlbumGroup, candidate: &AlbumCandidate) -> String {
    let year = candidate
        .year
        .map_or_else(|| "Year unknown".to_string(), |year| year.to_string());
    let mut kind = vec![
        candidate
            .primary_type
            .clone()
            .unwrap_or_else(|| "Unknown type".to_string()),
    ];
    kind.extend(candidate.secondary_types.iter().cloned());
    format!(
        "{} - {}, {year}, {}, {}",
        candidate.name,
        candidate.artist,
        kind.join(" + "),
        candidate_coverage(group, candidate)
    )
}

pub fn is_requestable(candidate: &AlbumCandidate) -> bool {
    candidate.artist != VARIOUS_ARTISTS
}

pub fn is_shared_credit(candidate: &AlbumCandidate) -> bool {
    is_requestable(candidate) && candidate.artist_mb_id.is_none()
}

pub fn visible_candidates(group: &AlbumGroup, expanded: bool) -> Vec<&AlbumCandidate> {
    match selected_candidate(group) {
        Some(chosen) if !expanded => vec![chosen],
        _ => group.candidates.iter().collect(),
    }
}

pub fn can_collapse(group: &AlbumGroup) -> bool {
    group.candidates.len() > 1 && selected_candidate(group).is_some()
}

pub fn other_releases_label(group: &AlbumGroup, expanded: bool) -> String {
    if expanded {
        return "Hide other releases".to_string();
    }
    format!(
        "Show {}",
        counted(
            group.candidates.len().saturating_sub(1),
            "other release",
            "other releases"
        )
    )
}

pub fn check_for<'a>(group: &AlbumGroup, checks: &'a [LidarrCheck]) -> Option<&'a LidarrCheck> {
    checks.iter().find(|check| {
        check.group_id == group.id && Some(&check.musicbrainz_id) == group.selected.as_ref()
    })
}

pub fn check_label(check: &LidarrCheck) -> String {
    let count = match (check.files, check.total) {
        (Some(files), Some(total)) => format!(" ({files} of {total} files)"),
        _ => String::new(),
    };
    let label = match check.state {
        LidarrCheckState::Downloaded => format!("Downloaded, waiting for Navidrome{count}"),
        LidarrCheckState::Downloading => format!("Downloading{count}"),
        LidarrCheckState::Problem => format!("The download has a problem{count}"),
        LidarrCheckState::Partial => format!("Partly downloaded{count}"),
        LidarrCheckState::NotDownloaded => "Not downloaded".to_string(),
        LidarrCheckState::Unknown => "Could not be checked".to_string(),
    };
    match check.message.as_deref().filter(|m| !m.is_empty()) {
        Some(message) => format!("{label}: {message}"),
        None => label,
    }
}

pub fn checked_text(count: usize) -> String {
    if count == 0 {
        "No missing album has a chosen release to check.".to_string()
    } else {
        format!("{} checked in Lidarr.", counted(count, "album", "albums"))
    }
}

pub fn rematch_text(added: usize) -> String {
    match added {
        0 => "No new songs in Navidrome.".to_string(),
        1 => "1 new song found in Navidrome.".to_string(),
        _ => format!("{added} new songs found in Navidrome."),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchForm {
    pub track_id: String,
    pub artist: String,
    pub title: String,
    pub album: String,
}

pub fn search_form(group: &AlbumGroup, track_id: Option<&str>) -> SearchForm {
    let song = group
        .tracks
        .iter()
        .map(|found| &found.track)
        .find(|track| Some(track.id.as_str()) == track_id)
        .or_else(|| group.tracks.first().map(|found| &found.track));
    SearchForm {
        track_id: song.map(|track| track.id.clone()).unwrap_or_default(),
        artist: song
            .and_then(|track| track.artists.first())
            .unwrap_or(&group.artist_name)
            .clone(),
        title: song.map(|track| track.name.clone()).unwrap_or_default(),
        album: group.album_name.clone(),
    }
}

pub fn can_search_form(mode: SearchMode, form: &SearchForm) -> bool {
    let text = if mode == SearchMode::Song {
        &form.title
    } else {
        &form.album
    };
    !text.trim().is_empty()
}

pub fn plain_search(mode: SearchMode, expected_revision: u64) -> SearchRequest {
    SearchRequest {
        mode,
        track_id: None,
        artist: None,
        title: None,
        album: None,
        mbid: None,
        expected_revision,
    }
}

pub fn edited_search(mode: SearchMode, form: &SearchForm, expected_revision: u64) -> SearchRequest {
    let mut request = plain_search(mode, expected_revision);
    request.artist = Some(form.artist.trim().to_string());
    if mode == SearchMode::Song {
        request.track_id = Some(form.track_id.clone());
        request.title = Some(form.title.trim().to_string());
    } else {
        request.album = Some(form.album.trim().to_string());
    }
    request
}

fn found_nothing(group: &AlbumGroup) -> bool {
    group
        .last_search
        .as_ref()
        .is_some_and(|last| last.found == 0)
}

pub fn search_outcome(group: &AlbumGroup) -> Option<&'static str> {
    if !found_nothing(group) {
        None
    } else if group.candidates.is_empty() {
        Some("No release found. Try another search, or edit it.")
    } else {
        Some("The last search found nothing new. The earlier results are still listed.")
    }
}

pub fn search_targets(groups: &[AlbumGroup]) -> Vec<String> {
    open_groups(groups)
        .into_iter()
        .filter(|group| group.candidates.is_empty() && !found_nothing(group))
        .map(|group| group.id.clone())
        .collect()
}

pub fn search_all_label(count: usize) -> String {
    format!("Search all ({})", counted(count, "album", "albums"))
}

pub fn song_state_label(state: SongState) -> &'static str {
    match state {
        SongState::Found => "Found",
        SongState::Probable => "Probably found",
        SongState::NotFound => "Not found",
    }
}

pub fn track_state(track: &ListedTrack) -> SongState {
    if track.matches.iter().any(|m| m.state == SongState::Found) {
        SongState::Found
    } else if track.matches.is_empty() {
        SongState::NotFound
    } else {
        SongState::Probable
    }
}

pub fn edition_label(edition: &Edition) -> String {
    let date = edition.date.as_deref().unwrap_or("date unknown");
    let mut parts = vec![edition.title.clone(), date.to_string()];
    parts.extend(edition.country.clone());
    parts.extend(edition.format.clone());
    parts.extend(edition.track_count.map(|count| format!("{count} songs")));
    if !edition.official {
        parts.push("not official".to_string());
    }
    parts.join(", ")
}

pub fn skipped_notice(count: u32) -> String {
    match count {
        0 => String::new(),
        1 => "1 entry that cannot be copied".to_string(),
        _ => format!("{count} entries that cannot be copied"),
    }
}

#[derive(Debug, PartialEq)]
pub struct SequenceFailure<E> {
    pub id: String,
    pub error: E,
}

#[derive(Debug, PartialEq)]
pub struct SequenceResult<E> {
    pub completed: Vec<String>,
    pub failures: Vec<SequenceFailure<E>>,
    pub stopped: bool,
}

pub async fn run_in_sequence<E, F: Future<Output = Result<(), E>>>(
    ids: &[String],
    mut action: impl FnMut(String, usize) -> F,
    should_stop: impl Fn() -> bool,
    is_fatal: impl Fn(&E) -> bool,
) -> SequenceResult<E> {
    let mut result = SequenceResult {
        completed: Vec::new(),
        failures: Vec::new(),
        stopped: false,
    };
    let mut in_a_row = 0;
    for (index, id) in ids.iter().enumerate() {
        if should_stop() {
            result.stopped = true;
            break;
        }
        match action(id.clone(), index).await {
            Ok(()) => {
                result.completed.push(id.clone());
                in_a_row = 0;
            }
            Err(error) => {
                in_a_row += 1;
                let give_up = is_fatal(&error) || in_a_row >= MAX_FAILURES_IN_A_ROW;
                result.failures.push(SequenceFailure {
                    id: id.clone(),
                    error,
                });
                if give_up {
                    result.stopped = index + 1 < ids.len();
                    break;
                }
            }
        }
    }
    result
}

pub fn blocked_albums(summary: &ConfirmSummary) -> Vec<&PlannedAlbum> {
    summary
        .albums
        .iter()
        .filter(|album| !album.already_requested && album.action == PlanAction::Blocked)
        .collect()
}

pub fn groups_to_skip(albums: &[&PlannedAlbum]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for id in albums.iter().flat_map(|album| &album.group_ids) {
        if !groups.contains(id) {
            groups.push(id.clone());
        }
    }
    groups
}

pub fn profile_may_help(summary: &ConfirmSummary) -> bool {
    blocked_albums(summary).into_iter().any(|album| {
        album
            .metadata_profile
            .as_ref()
            .is_some_and(|profile| profile.source == ProfileSource::Selected)
            && album
                .reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("Metadata profile"))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future::ready;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use bridge_core::decisions::match_counts;
    use bridge_core::groups::LastSearch;
    use bridge_core::model::PlannedProfile;
    use chrono::FixedOffset;
    use serde_json::json;

    use super::*;
    use crate::bridge::api::{endpoint, error_from};
    use crate::views::Route;

    fn summary() -> ImportSummary {
        ImportSummary {
            id: "spotify-pl-1".to_string(),
            source: "spotify".to_string(),
            source_playlist_id: "pl-1".to_string(),
            name: "List".to_string(),
            snapshot_at: "2026-12-04T10:00:00.000Z".to_string(),
            revision: 1,
            track_count: 5,
            matched_count: 2,
            open_album_count: 0,
            request_count: 0,
            completed_count: 0,
            attention_count: 0,
            synced: false,
        }
    }

    fn status(connected: bool, expires_at: Option<&str>) -> SpotifyStatus {
        SpotifyStatus {
            connected,
            expires_at: expires_at.map(String::from),
        }
    }

    #[test]
    fn says_what_each_playlist_is_doing() {
        let mut open = summary();
        open.open_album_count = 3;
        assert_eq!(import_status_text(&open), "3 albums to choose");
        let mut requested = summary();
        requested.request_count = 6;
        requested.completed_count = 2;
        requested.attention_count = 1;
        assert_eq!(
            import_status_text(&requested),
            "2 of 6 albums downloaded, 3 in progress, 1 need attention"
        );
    }

    #[test]
    fn says_when_nothing_is_open_or_running() {
        assert_eq!(import_status_text(&summary()), "Nothing requested yet");
        let mut one = summary();
        one.open_album_count = 1;
        assert_eq!(import_status_text(&one), "1 album to choose");
        let mut done = summary();
        done.request_count = 2;
        done.completed_count = 2;
        assert_eq!(import_status_text(&done), "2 of 2 albums downloaded");
    }

    #[test]
    fn counts_the_songs_of_an_import() {
        assert_eq!(import_counts_text(&summary()), "5 songs, 2 in Navidrome");
        let mut synced = summary();
        synced.track_count = 1;
        synced.matched_count = 1;
        synced.synced = true;
        assert_eq!(
            import_counts_text(&synced),
            "1 song, 1 in Navidrome, synced before"
        );
    }

    #[test]
    fn opens_the_screen_that_fits() {
        assert_eq!(
            next_route(&summary()),
            Route::BridgeReview {
                id: "spotify-pl-1".to_string()
            }
        );
        let mut requested = summary();
        requested.request_count = 1;
        assert_eq!(
            next_route(&requested),
            Route::BridgeProgress {
                id: "spotify-pl-1".to_string()
            }
        );
        assert_eq!(import_label(None), "Import");
        assert_eq!(import_label(Some(&summary())), "Import again");
    }

    #[test]
    fn finds_the_import_of_a_spotify_playlist() {
        let imports = [summary()];
        assert_eq!(find_import(&imports, "pl-1"), Some(&imports[0]));
        assert_eq!(find_import(&imports, "pl-2"), None);
        let mut other = summary();
        other.source = "deezer".to_string();
        assert_eq!(find_import(&[other], "pl-1"), None);
    }

    #[test]
    fn names_the_source() {
        assert_eq!(source_label("spotify"), "Spotify");
        assert_eq!(source_label("deezer"), "deezer");
    }

    #[test]
    fn acts_only_when_nothing_else_is_running() {
        let importing = Working::Importing("pl-1".to_string());
        assert!(can_remove(&Working::Idle));
        assert!(!can_remove(&importing));
        assert!(!can_remove(&Working::Removing("spotify-pl-1".to_string())));
        assert!(!can_remove(&Working::Connecting));
        assert!(can_import(true, &Working::Idle));
        assert!(!can_import(false, &Working::Idle));
        assert!(!can_import(true, &importing));
    }

    #[test]
    fn warns_before_removing() {
        assert_eq!(
            remove_warning("List"),
            "Remove \"List\" from this app? Its choices and request history are lost. Lidarr downloads and the Navidrome playlist stay."
        );
    }

    #[test]
    fn says_when_the_spotify_login_ends() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let until = status(true, Some("2026-12-04T13:32:10.000Z"));
        assert_eq!(login_text(&until, &zone), "Connected until 14:32");
        assert_eq!(login_text(&status(true, None), &zone), "Connected");
        assert_eq!(login_text(&status(true, Some("soon")), &zone), "Connected");
        assert_eq!(
            login_text(&status(false, None), &zone),
            "Not connected. Connect Spotify to choose a playlist."
        );
    }

    #[test]
    fn keeps_the_status_and_the_body_of_an_api_error() {
        let body = json!({ "error": "The plan changed.", "summary": { "planId": "new-plan" } });
        let error = error_from(409, &body.to_string());
        assert_eq!(error.status, 409);
        assert_eq!(error.message, "The plan changed.");
        assert_eq!(error.body, Some(body));
    }

    #[test]
    fn uses_a_plain_message_when_the_error_body_is_not_json() {
        let error = error_from(502, "<html>oops</html>");
        assert_eq!(error.status, 502);
        assert_eq!(error.body, None);
        assert_eq!(
            error.message,
            "The server answered with an error (502). Reload the page and try again."
        );
    }

    #[test]
    fn builds_addresses_on_the_same_origin() {
        let plain = endpoint("https://cadence.example", &["imports"], &[]).unwrap();
        assert_eq!(plain.as_str(), "https://cadence.example/api/bridge/imports");
        let escaped = endpoint(
            "http://127.0.0.1:8080",
            &[
                "imports",
                "spotify-a",
                "groups",
                "name:[\"AC/DC\",\"Who?\"]",
            ],
            &[("musicbrainzId", "a&b")],
        )
        .unwrap();
        assert_eq!(
            escaped.as_str(),
            "http://127.0.0.1:8080/api/bridge/imports/spotify-a/groups/name:[%22AC%2FDC%22,%22Who%3F%22]?musicbrainzId=a%26b"
        );
        assert_eq!(endpoint("not an address", &[], &[]), None);
    }

    fn source_track(id: &str) -> SourceTrack {
        SourceTrack {
            id: id.to_string(),
            name: "Song".to_string(),
            artists: vec!["Artist".to_string()],
            album: "Album".to_string(),
            album_id: "album-1".to_string(),
            duration_ms: 200_000,
            isrc: None,
        }
    }

    fn library_song() -> LibrarySong {
        LibrarySong {
            id: "s-1".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_id: "na-1".to_string(),
            duration_s: 200,
            isrcs: Vec::new(),
            musicbrainz_id: None,
            track: Some(1),
            disc: Some(1),
        }
    }

    fn track_match(position: usize, id: &str) -> TrackMatch {
        TrackMatch {
            position,
            track: source_track(id),
            library: None,
            closest: None,
            confidence: Confidence::None,
            method: None,
            doubtful: false,
            decision: None,
        }
    }

    fn candidate(id: &str) -> AlbumCandidate {
        AlbumCandidate {
            musicbrainz_id: id.to_string(),
            name: "Release".to_string(),
            artist: "Artist".to_string(),
            artist_mb_id: Some("artist-mb-1".to_string()),
            primary_type: Some("Album".to_string()),
            secondary_types: Vec::new(),
            year: Some(1971),
            matched_track_ids: vec!["st-1".to_string()],
            probable_track_ids: Vec::new(),
        }
    }

    fn group(id: &str) -> AlbumGroup {
        AlbumGroup {
            id: id.to_string(),
            album_name: "Album".to_string(),
            artist_name: "Artist".to_string(),
            tracks: vec![track_match(0, "st-1"), track_match(1, "st-2")],
            candidates: Vec::new(),
            selected: None,
            skipped: false,
            last_search: None,
        }
    }

    fn chosen(id: &str, release: &str) -> AlbumGroup {
        AlbumGroup {
            selected: Some(release.to_string()),
            ..group(id)
        }
    }

    fn skipped(id: &str) -> AlbumGroup {
        AlbumGroup {
            skipped: true,
            ..group(id)
        }
    }

    fn with_candidates(id: &str, releases: &[&str]) -> AlbumGroup {
        AlbumGroup {
            candidates: releases.iter().map(|id| candidate(id)).collect(),
            ..group(id)
        }
    }

    fn searched_in_vain(id: &str) -> AlbumGroup {
        AlbumGroup {
            last_search: Some(LastSearch {
                mode: SearchMode::Auto,
                found: 0,
            }),
            ..group(id)
        }
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn ids(tracks: &[&SourceTrack]) -> Vec<String> {
        tracks.iter().map(|track| track.id.clone()).collect()
    }

    fn run<T>(future: impl Future<Output = T>) -> T {
        let mut context = Context::from_waker(Waker::noop());
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return value;
            }
        }
    }

    #[test]
    fn reports_the_decision_of_a_doubtful_match() {
        assert_eq!(decision_label(None), "Undecided");
        assert_eq!(decision_label(Some(Decision::Accepted)), "Accepted");
        assert_eq!(decision_label(Some(Decision::Rejected)), "Rejected");
    }

    #[test]
    fn treats_a_doubtful_match_as_matched_only_once_accepted() {
        let mut found = track_match(0, "st-1");
        found.confidence = Confidence::Exact;
        assert!(!match_counts(&found));
        found.confidence = Confidence::High;
        found.library = Some(library_song());
        assert!(match_counts(&found));
        found.confidence = Confidence::Low;
        found.doubtful = true;
        assert!(!match_counts(&found));
        found.decision = Some(Decision::Accepted);
        assert!(match_counts(&found));
        found.decision = Some(Decision::Rejected);
        assert!(!match_counts(&found));
    }

    #[test]
    fn derives_the_state_of_a_group() {
        assert_eq!(group_state(&group("a")), GroupState::Open);
        assert_eq!(group_state(&chosen("a", "mb-1")), GroupState::Chosen);
        assert_eq!(group_state(&skipped("a")), GroupState::Skipped);
    }

    #[test]
    fn allows_continuing_only_when_every_group_is_chosen_or_skipped() {
        assert!(can_continue_review(&[]));
        assert!(can_continue_review(&[chosen("a", "mb-1"), skipped("b")]));
        assert!(!can_continue_review(&[chosen("a", "mb-1"), group("b")]));
    }

    #[test]
    fn offers_sync_directly_when_no_album_choice_is_needed() {
        assert!(offer_sync_directly(&[]));
        assert!(offer_sync_directly(&[skipped("a")]));
        assert!(!offer_sync_directly(&[group("a")]));
    }

    #[test]
    fn searches_only_groups_that_are_not_skipped_in_order() {
        let groups = [group("a"), skipped("b"), group("c")];
        assert_eq!(search_targets(&groups), strings(&["a", "c"]));
    }

    #[test]
    fn shows_how_many_of_the_group_songs_a_release_covers() {
        assert_eq!(
            candidate_coverage(&group("a"), &candidate("mb-1")),
            "1 of 2 songs"
        );
    }

    #[test]
    fn runs_each_action_in_order_and_completes_when_none_fails() {
        let mut seen = Vec::new();
        let result = run(run_in_sequence(
            &strings(&["a", "b"]),
            |id, _| {
                seen.push(id);
                ready(Ok::<(), String>(()))
            },
            || false,
            |_| false,
        ));
        assert_eq!(seen, strings(&["a", "b"]));
        assert_eq!(result.completed, strings(&["a", "b"]));
        assert!(result.failures.is_empty());
        assert!(!result.stopped);
    }

    #[test]
    fn continues_after_one_failure_and_reports_it() {
        let result = run(run_in_sequence(
            &strings(&["a", "b", "c"]),
            |id, _| {
                ready(if id == "b" {
                    Err("boom".to_string())
                } else {
                    Ok(())
                })
            },
            || false,
            |_| false,
        ));
        assert_eq!(result.completed, strings(&["a", "c"]));
        assert_eq!(
            result.failures,
            vec![SequenceFailure {
                id: "b".to_string(),
                error: "boom".to_string()
            }]
        );
        assert!(!result.stopped);
    }

    #[test]
    fn stops_after_two_failures_in_a_row() {
        let mut seen = Vec::new();
        let result = run(run_in_sequence(
            &strings(&["a", "b", "c"]),
            |id, _| {
                seen.push(id.clone());
                ready(Err::<(), String>(id))
            },
            || false,
            |_| false,
        ));
        assert_eq!(seen, strings(&["a", "b"]));
        assert!(result.stopped);
    }

    #[test]
    fn stops_at_a_fatal_error() {
        let result = run(run_in_sequence(
            &strings(&["a", "b"]),
            |_, _| ready(Err::<(), String>("busy".to_string())),
            || false,
            |_| true,
        ));
        assert_eq!(result.failures.len(), 1);
        assert!(result.stopped);
    }

    #[test]
    fn stops_between_albums_when_asked() {
        let stop = Cell::new(false);
        let result = run(run_in_sequence(
            &strings(&["a", "b"]),
            |_, _| {
                stop.set(true);
                ready(Ok::<(), String>(()))
            },
            || stop.get(),
            |_| false,
        ));
        assert_eq!(result.completed, strings(&["a"]));
        assert!(result.failures.is_empty());
        assert!(result.stopped);
    }

    #[test]
    fn searches_only_open_groups_without_candidates_that_were_not_searched_in_vain() {
        let groups = [
            group("a"),
            with_candidates("b", &["mb-1"]),
            chosen("c", "mb-1"),
            searched_in_vain("d"),
        ];
        assert_eq!(search_targets(&groups), strings(&["a"]));
        let open: Vec<&str> = open_groups(&groups).iter().map(|g| g.id.as_str()).collect();
        assert_eq!(open, ["a", "b", "d"]);
    }

    #[test]
    fn says_which_songs_a_release_has() {
        let mut release = candidate("mb-1");
        release.matched_track_ids = strings(&["st-2"]);
        let album = group("a");
        let coverage = coverage_of(&album, &release);
        assert_eq!(ids(&coverage.found), strings(&["st-2"]));
        assert_eq!(ids(&coverage.not_found), strings(&["st-1"]));
    }

    #[test]
    fn tells_sure_from_probable_songs_and_sends_edited_texts() {
        let mut release = candidate("mb-1");
        release.probable_track_ids = strings(&["st-1", "st-2"]);
        let album = group("a");
        let coverage = coverage_of(&album, &release);
        assert_eq!(ids(&coverage.probable), strings(&["st-2"]));
        assert!(coverage.not_found.is_empty());
        let form = SearchForm {
            artist: " ".to_string(),
            title: " New ".to_string(),
            ..search_form(&album, Some("st-2"))
        };
        let song = edited_search(SearchMode::Song, &form, 4);
        assert_eq!(
            song,
            SearchRequest {
                mode: SearchMode::Song,
                track_id: Some("st-2".to_string()),
                artist: Some(String::new()),
                title: Some("New".to_string()),
                album: None,
                mbid: None,
                expected_revision: 4,
            }
        );
        let by_album = edited_search(SearchMode::Album, &form, 4);
        assert_eq!(by_album.mode, SearchMode::Album);
        assert_eq!(by_album.artist, Some(String::new()));
        assert_eq!(by_album.album, Some("Album".to_string()));
        assert_eq!(by_album.track_id, None);
        assert_eq!(by_album.title, None);
    }

    #[test]
    fn searches_an_edited_text_only_when_it_is_filled_in() {
        let mut form = search_form(&group("a"), None);
        assert_eq!(form.track_id, "st-1");
        form.title = " ".to_string();
        assert!(!can_search_form(SearchMode::Song, &form));
        assert!(can_search_form(SearchMode::Album, &form));
    }

    #[test]
    fn shows_only_the_chosen_release_until_the_list_is_opened() {
        let open = with_candidates("g", &["a", "b"]);
        let picked = AlbumGroup {
            selected: Some("b".to_string()),
            ..open.clone()
        };
        assert_eq!(visible_candidates(&open, false).len(), 2);
        assert!(!can_collapse(&open));
        let shown: Vec<&str> = visible_candidates(&picked, false)
            .iter()
            .map(|c| c.musicbrainz_id.as_str())
            .collect();
        assert_eq!(shown, ["b"]);
        assert_eq!(visible_candidates(&picked, true).len(), 2);
        assert_eq!(other_releases_label(&picked, false), "Show 1 other release");
        let gone = AlbumGroup {
            selected: Some("gone".to_string()),
            ..open
        };
        assert_eq!(visible_candidates(&gone, false).len(), 2);
    }

    #[test]
    fn refuses_only_various_artists_and_marks_shared_credits() {
        let mut various = candidate("mb-1");
        various.artist = "Various Artists".to_string();
        various.artist_mb_id = None;
        assert!(!is_requestable(&various));
        let mut shared = various.clone();
        shared.artist = "A / B".to_string();
        assert!(is_shared_credit(&shared));
        assert!(!is_shared_credit(&candidate("mb-1")));
    }

    #[test]
    fn shows_nothing_for_zero_skipped_entries() {
        assert_eq!(skipped_notice(0), "");
    }

    #[test]
    fn uses_the_singular_for_one_skipped_entry_and_the_plural_for_more() {
        assert_eq!(skipped_notice(1), "1 entry that cannot be copied");
        assert_eq!(skipped_notice(3), "3 entries that cannot be copied");
    }

    #[test]
    fn formats_milliseconds_as_minutes_and_seconds() {
        assert_eq!(format_duration(354_000), "5:54");
        assert_eq!(format_duration(61_000), "1:01");
    }

    #[test]
    fn shows_the_lidarr_check_of_the_chosen_release_in_plain_words() {
        let check = LidarrCheck {
            group_id: "album-1".to_string(),
            musicbrainz_id: "mb-1".to_string(),
            state: LidarrCheckState::Downloaded,
            files: Some(10),
            total: Some(10),
            message: None,
        };
        let checks = [check.clone()];
        assert_eq!(check_for(&chosen("album-1", "mb-1"), &checks), Some(&check));
        assert_eq!(check_for(&chosen("album-1", "mb-2"), &checks), None);
        assert_eq!(
            check_label(&check),
            "Downloaded, waiting for Navidrome (10 of 10 files)"
        );
        let unknown = LidarrCheck {
            state: LidarrCheckState::Unknown,
            files: None,
            message: Some("no answer".to_string()),
            ..check
        };
        assert_eq!(check_label(&unknown), "Could not be checked: no answer");
        assert_eq!(
            [0, 1, 2].map(rematch_text),
            [
                "No new songs in Navidrome.",
                "1 new song found in Navidrome.",
                "2 new songs found in Navidrome."
            ]
        );
    }

    #[test]
    fn folds_a_card_once_chosen_or_skipped_unless_asked_otherwise() {
        assert!(!is_folded(&group("a"), None));
        assert!(is_folded(&chosen("a", "mb-1"), None));
        assert!(is_folded(&skipped("a"), None));
        assert!(!is_folded(&chosen("a", "mb-1"), Some(false)));
        assert!(is_folded(&group("a"), Some(true)));
    }

    #[test]
    fn says_the_state_of_a_card_in_its_header() {
        assert_eq!(card_state_text(&group("a")), "No release chosen");
        assert_eq!(
            card_state_text(&with_candidates("a", &["mb-1"])),
            "1 release found"
        );
        assert_eq!(
            card_state_text(&with_candidates("a", &["mb-1", "mb-2"])),
            "2 releases found"
        );
        let mut picked = with_candidates("a", &["mb-1"]);
        picked.selected = Some("mb-1".to_string());
        assert_eq!(card_state_text(&picked), "Chosen: Release (1971)");
        assert_eq!(card_state_text(&chosen("a", "gone")), "Release chosen");
        assert_eq!(card_state_text(&skipped("a")), "Skipped");
    }

    fn planned(action: PlanAction, groups: &[&str], requested: bool) -> PlannedAlbum {
        PlannedAlbum {
            musicbrainz_id: "mb-1".to_string(),
            album_name: "Album".to_string(),
            artist_name: "Artist".to_string(),
            artist_mb_id: Some("artist-mb-1".to_string()),
            group_ids: strings(groups),
            action,
            reason: None,
            already_requested: requested,
            lidarr_artist_id: None,
            lidarr_album_id: None,
            artist_unmonitored: false,
            album_monitored_incomplete: false,
            metadata_profile: None,
            track_file_count: None,
            total_track_count: None,
            queue_status: None,
            queue_message: None,
        }
    }

    fn plan(albums: Vec<PlannedAlbum>) -> ConfirmSummary {
        ConfirmSummary {
            plan_id: "plan-1".to_string(),
            albums,
            artists_to_add: Vec::new(),
            unmonitored_artists: Vec::new(),
            existing_albums: Vec::new(),
            warnings: Vec::new(),
            matched_count: 0,
            undecided_count: 0,
            rejected_count: 0,
            skipped_group_count: 0,
        }
    }

    #[test]
    fn skips_each_group_of_the_blocked_albums_once_and_no_other() {
        let summary = plan(vec![
            planned(PlanAction::Blocked, &["a", "b"], false),
            planned(PlanAction::SearchExisting, &["c"], false),
            planned(PlanAction::Blocked, &["b"], false),
            planned(PlanAction::Blocked, &["d"], true),
        ]);
        assert_eq!(
            groups_to_skip(&blocked_albums(&summary)),
            strings(&["a", "b"])
        );
    }

    #[test]
    fn suggests_another_profile_only_when_the_selected_profile_blocks_an_album() {
        let blocked = |source| {
            let mut album = planned(PlanAction::Blocked, &["album-1"], false);
            album.reason = Some(
                "Metadata profile \"Standard\" does not allow the secondary type Compilation"
                    .to_string(),
            );
            album.metadata_profile = Some(PlannedProfile {
                id: 1,
                name: "Standard".to_string(),
                source,
            });
            plan(vec![album])
        };
        assert!(profile_may_help(&blocked(ProfileSource::Selected)));
        assert!(!profile_may_help(&blocked(ProfileSource::Artist)));
    }
}
