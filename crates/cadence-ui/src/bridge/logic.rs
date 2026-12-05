use cadence_core::{
    model::bridge::{
        AlbumCandidate, AlbumGroup, BridgeOverview, Confidence, Edition, LidarrCheck,
        LidarrCheckState, ListedTrack, NavidromeSong, SearchMode, SearchRequest, SongState,
        SpotifyTrack, TrackList, TrackMatch,
    },
    services::bridge_client::BridgeError,
};

use super::flow::refused;

const VARIOUS_ARTISTS: &str = "Various Artists";
const MAX_FAILURES_IN_A_ROW: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GroupState {
    Skipped,
    Chosen,
    Open,
}

#[derive(Debug, PartialEq)]
pub struct Coverage<'a> {
    pub found: Vec<&'a SpotifyTrack>,
    pub probable: Vec<&'a SpotifyTrack>,
    pub not_found: Vec<&'a SpotifyTrack>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchForm {
    pub track_id: String,
    pub artist: String,
    pub title: String,
    pub album: String,
}

fn counted(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn songs_text(count: usize) -> String {
    counted(count as u32, "song", "songs")
}

pub fn points_to_settings(error: &BridgeError) -> bool {
    error.message.contains("Settings")
}

pub fn stops_search(error: &BridgeError, failures_in_a_row: usize) -> bool {
    refused(error) || failures_in_a_row >= MAX_FAILURES_IN_A_ROW
}

pub fn remove_warning(name: &str) -> String {
    format!(
        "Remove \"{name}\" from this app? Its choices and request history are lost. Lidarr downloads and the Navidrome playlist stay."
    )
}

pub fn import_label(existing: bool) -> &'static str {
    if existing { "Import again" } else { "Import" }
}

pub fn matched_text(bridge: &BridgeOverview) -> String {
    let synced = if bridge.synced { ", synced before" } else { "" };
    format!(
        "{} of {} songs in Navidrome{synced}",
        bridge.matched_count, bridge.track_count
    )
}

pub fn bridge_state(bridge: &BridgeOverview) -> String {
    if bridge.busy {
        return "Working now".to_string();
    }
    if bridge.request_count == 0 {
        return if bridge.open_album_count > 0 {
            format!("{} albums to choose", bridge.open_album_count)
        } else {
            "Nothing requested yet".to_string()
        };
    }
    let running = bridge
        .request_count
        .saturating_sub(bridge.completed_count + bridge.attention_count);
    let mut parts = vec![format!(
        "{} of {} albums downloaded",
        bridge.completed_count, bridge.request_count
    )];
    if running > 0 {
        parts.push(format!("{running} in progress"));
    }
    if bridge.attention_count > 0 {
        parts.push(format!("{} need attention", bridge.attention_count));
    }
    parts.join(", ")
}

pub fn skipped_notice(count: u32) -> Option<String> {
    (count > 0).then(|| {
        counted(
            count,
            "entry that cannot be copied",
            "entries that cannot be copied",
        )
    })
}

pub fn format_duration(ms: u64) -> String {
    let seconds = (ms + 500) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn is_matched(found: &TrackMatch) -> bool {
    found.confidence != Confidence::None
        && found.navidrome_match.is_some()
        && (!found.doubtful || found.user_accepted == Some(true))
}

pub fn decision_label(accepted: Option<bool>) -> &'static str {
    match accepted {
        Some(true) => "Accepted",
        Some(false) => "Rejected",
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

pub fn track_title(track: &SpotifyTrack) -> String {
    format!("{} - {}", track.name, track.artists.join(", "))
}

pub fn song_title(song: Option<&NavidromeSong>) -> String {
    song.map_or_else(
        || "No song in Navidrome".to_string(),
        |song| format!("{} - {}", song.title, song.artist),
    )
}

pub fn song_detail(song: &NavidromeSong) -> String {
    format!(
        "{} - {} ({}, {})",
        song.title,
        song.artist,
        format_duration(u64::from(song.duration) * 1000),
        song.album
    )
}

pub fn group_label(group: &AlbumGroup) -> String {
    format!("{} by {}", group.album_name, group.artist_name)
}

pub fn group_state(group: &AlbumGroup) -> GroupState {
    if group.skipped {
        GroupState::Skipped
    } else if group.selected_candidate_id.is_some() {
        GroupState::Chosen
    } else {
        GroupState::Open
    }
}

pub fn group_state_text(group: &AlbumGroup) -> &'static str {
    match group_state(group) {
        GroupState::Skipped => "Skipped",
        GroupState::Chosen => "Release chosen",
        GroupState::Open => "Open",
    }
}

pub fn replace_group(groups: &mut [AlbumGroup], updated: AlbumGroup) {
    if let Some(group) = groups
        .iter_mut()
        .find(|group| group.spotify_album_id == updated.spotify_album_id)
    {
        *group = updated;
    }
}

pub fn coverage_of<'a>(group: &'a AlbumGroup, candidate: &AlbumCandidate) -> Coverage<'a> {
    let mut coverage = Coverage {
        found: Vec::new(),
        probable: Vec::new(),
        not_found: Vec::new(),
    };
    for track in group.tracks.iter().map(|found| &found.spotify_track) {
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

pub fn song_names(tracks: &[&SpotifyTrack]) -> String {
    tracks
        .iter()
        .map(|track| track.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn candidate_text(group: &AlbumGroup, candidate: &AlbumCandidate) -> String {
    let year = candidate
        .year
        .map_or_else(|| "Year unknown".to_string(), |year| year.to_string());
    let mut kinds = vec![candidate.kind.as_deref().unwrap_or("Unknown type")];
    kinds.extend(candidate.secondary_types.iter().map(String::as_str));
    let coverage = coverage_of(group, candidate);
    let mut songs = format!("{} of {} songs", coverage.found.len(), group.tracks.len());
    if !coverage.probable.is_empty() {
        songs.push_str(&format!(", {} probable", coverage.probable.len()));
    }
    format!(
        "{} - {}, {year}, {}, {songs}",
        candidate.name,
        candidate.artist,
        kinds.join(" + ")
    )
}

pub fn is_requestable(candidate: &AlbumCandidate) -> bool {
    candidate.artist != VARIOUS_ARTISTS
}

pub fn is_shared_credit(candidate: &AlbumCandidate) -> bool {
    is_requestable(candidate) && candidate.artist_mb_id.is_none()
}

fn is_selected(group: &AlbumGroup, candidate: &AlbumCandidate) -> bool {
    group.selected_candidate_id.as_ref() == Some(&candidate.musicbrainz_id)
}

pub fn visible_candidates(group: &AlbumGroup, expanded: bool) -> Vec<&AlbumCandidate> {
    let chosen: Vec<_> = group
        .candidates
        .iter()
        .filter(|candidate| is_selected(group, candidate))
        .collect();
    if expanded || chosen.is_empty() {
        group.candidates.iter().collect()
    } else {
        chosen
    }
}

pub fn can_collapse(group: &AlbumGroup) -> bool {
    group.candidates.len() > 1
        && group
            .candidates
            .iter()
            .any(|candidate| is_selected(group, candidate))
}

pub fn other_releases_label(group: &AlbumGroup, expanded: bool) -> String {
    if expanded {
        return "Hide other releases".to_string();
    }
    let others = group.candidates.len().saturating_sub(1) as u32;
    format!(
        "Show {}",
        counted(others, "other release", "other releases")
    )
}

pub fn check_for<'a>(group: &AlbumGroup, checks: &'a [LidarrCheck]) -> Option<&'a LidarrCheck> {
    checks.iter().find(|check| {
        check.group_id == group.spotify_album_id
            && group.selected_candidate_id.as_ref() == Some(&check.musicbrainz_id)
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
    match check.message.as_deref().filter(|text| !text.is_empty()) {
        Some(message) => format!("{label}: {message}"),
        None => label,
    }
}

pub fn checked_text(count: usize) -> String {
    if count == 0 {
        "No missing album has a chosen release to check.".to_string()
    } else {
        format!("{count} albums checked in Lidarr.")
    }
}

pub fn rematch_text(added: u32) -> String {
    match added {
        0 => "No new songs in Navidrome.".to_string(),
        1 => "1 new song found in Navidrome.".to_string(),
        _ => format!("{added} new songs found in Navidrome."),
    }
}

pub fn search_form(group: &AlbumGroup, track_id: &str) -> SearchForm {
    let song = group
        .tracks
        .iter()
        .map(|found| &found.spotify_track)
        .find(|track| track.id == track_id)
        .or_else(|| group.tracks.first().map(|found| &found.spotify_track));
    SearchForm {
        track_id: song.map(|song| song.id.clone()).unwrap_or_default(),
        artist: song
            .and_then(|song| song.artists.first())
            .unwrap_or(&group.artist_name)
            .clone(),
        title: song.map(|song| song.name.clone()).unwrap_or_default(),
        album: group.album_name.clone(),
    }
}

pub fn can_search_form(mode: SearchMode, form: &SearchForm) -> bool {
    let needed = if mode == SearchMode::Song {
        &form.title
    } else {
        &form.album
    };
    !needed.trim().is_empty()
}

pub fn can_search_reference(text: &str) -> bool {
    !text.trim().is_empty()
}

pub fn reference_search(text: &str) -> SearchRequest {
    SearchRequest {
        mode: SearchMode::Mbid,
        mbid: Some(text.trim().to_string()),
        ..SearchRequest::default()
    }
}

pub fn lidarr_link<'a>(group: &AlbumGroup, link: Option<&'a (String, String)>) -> Option<&'a str> {
    link.filter(|(release, _)| group.selected_candidate_id.as_ref() == Some(release))
        .map(|(_, url)| url.as_str())
}

pub fn plain_search(mode: SearchMode, track_id: &str) -> SearchRequest {
    SearchRequest {
        mode,
        track_id: (!track_id.is_empty()).then(|| track_id.to_string()),
        ..SearchRequest::default()
    }
}

pub fn edited_search(mode: SearchMode, form: &SearchForm) -> SearchRequest {
    let song = mode == SearchMode::Song;
    SearchRequest {
        mode,
        track_id: song.then(|| form.track_id.clone()),
        artist: Some(form.artist.trim().to_string()),
        title: song.then(|| form.title.trim().to_string()),
        album: (!song).then(|| form.album.trim().to_string()),
        mbid: None,
    }
}

fn found_nothing(group: &AlbumGroup) -> bool {
    group
        .last_search
        .as_ref()
        .is_some_and(|last| last.found == 0)
}

pub fn search_outcome(group: &AlbumGroup) -> Option<&'static str> {
    let text = if group.candidates.is_empty() {
        "No release found. Try another search, or edit it."
    } else {
        "The last search found nothing new. The earlier results are still listed."
    };
    found_nothing(group).then_some(text)
}

pub fn search_targets(groups: &[AlbumGroup]) -> Vec<String> {
    groups
        .iter()
        .filter(|group| {
            group_state(group) == GroupState::Open
                && group.candidates.is_empty()
                && !found_nothing(group)
        })
        .map(|group| group.spotify_album_id.clone())
        .collect()
}

pub fn search_all_label(count: usize) -> String {
    format!("Search all ({})", counted(count as u32, "album", "albums"))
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
    let mut parts = vec![
        edition.title.clone(),
        edition
            .date
            .clone()
            .unwrap_or_else(|| "date unknown".to_string()),
    ];
    parts.extend(edition.country.clone());
    parts.extend(edition.format.clone());
    parts.extend(edition.track_count.map(|count| format!("{count} songs")));
    if !edition.official {
        parts.push("not official".to_string());
    }
    parts.join(", ")
}

pub fn apply_track_list(group: &mut AlbumGroup, list: &TrackList) {
    let ids = |state: SongState| {
        list.songs
            .iter()
            .filter(move |song| song.state == state)
            .map(|song| &song.track_id)
    };
    let Some(candidate) = group
        .candidates
        .iter_mut()
        .find(|candidate| candidate.musicbrainz_id == list.musicbrainz_id)
    else {
        return;
    };
    for id in ids(SongState::Found) {
        if !candidate.matched_track_ids.contains(id) {
            candidate.matched_track_ids.push(id.clone());
        }
    }
    for id in ids(SongState::Probable) {
        if !candidate.probable_track_ids.contains(id) {
            candidate.probable_track_ids.push(id.clone());
        }
    }
    let matched = &candidate.matched_track_ids;
    candidate
        .probable_track_ids
        .retain(|id| !matched.contains(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadence_core::model::bridge::{LastSearch, ListedSong, SongMatch};

    fn track(id: &str, name: &str) -> TrackMatch {
        TrackMatch {
            position: 0,
            spotify_track: SpotifyTrack {
                id: id.to_string(),
                name: name.to_string(),
                artists: vec!["Singer".to_string()],
                album: "Album".to_string(),
                album_id: "album-1".to_string(),
                isrc: None,
                duration_ms: 200_000,
                track_number: 1,
                disc_number: 1,
            },
            navidrome_match: None,
            confidence: Confidence::None,
            match_method: None,
            closest: None,
            doubtful: false,
            user_accepted: None,
        }
    }

    fn song() -> NavidromeSong {
        NavidromeSong {
            id: "s-1".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            album_id: "na-1".to_string(),
            music_brainz_id: None,
            isrc: None,
            isrcs: Vec::new(),
            duration: 200,
            track: 1,
            disc_number: 1,
        }
    }

    fn candidate(id: &str) -> AlbumCandidate {
        AlbumCandidate {
            musicbrainz_id: id.to_string(),
            name: "Release".to_string(),
            artist: "Singer".to_string(),
            artist_mb_id: Some("artist".to_string()),
            year: Some(2001),
            kind: Some("Album".to_string()),
            secondary_types: Vec::new(),
            track_count: None,
            matched_track_ids: vec!["st-1".to_string()],
            probable_track_ids: Vec::new(),
        }
    }

    fn group(id: &str) -> AlbumGroup {
        AlbumGroup {
            spotify_album_id: id.to_string(),
            album_name: "Album".to_string(),
            artist_name: "Band".to_string(),
            tracks: vec![track("st-1", "One"), track("st-2", "Two")],
            candidates: Vec::new(),
            selected_candidate_id: None,
            skipped: false,
            last_search: None,
        }
    }

    fn with_candidates(selected: Option<&str>) -> AlbumGroup {
        AlbumGroup {
            candidates: vec![candidate("a"), candidate("b")],
            selected_candidate_id: selected.map(str::to_string),
            ..group("g")
        }
    }

    fn failure(status: Option<u16>, message: &str) -> BridgeError {
        BridgeError {
            status,
            message: message.to_string(),
            body: None,
        }
    }

    #[test]
    fn counts_a_doubtful_match_only_once_accepted() {
        let mut found = track("st-1", "One");
        found.confidence = Confidence::High;
        assert!(!is_matched(&found));
        found.navidrome_match = Some(song());
        assert!(is_matched(&found));
        found.doubtful = true;
        assert!(!is_matched(&found));
        found.user_accepted = Some(false);
        assert!(!is_matched(&found));
        found.user_accepted = Some(true);
        assert!(is_matched(&found));
        assert_eq!(decision_label(None), "Undecided");
        assert_eq!(song_detail(&song()), "Song - Artist (3:20, Album)");
        assert_eq!(song_title(None), "No song in Navidrome");
    }

    #[test]
    fn derives_the_state_of_a_group() {
        assert_eq!(group_state_text(&group("g")), "Open");
        assert_eq!(group_state(&with_candidates(Some("a"))), GroupState::Chosen);
        let skipped = AlbumGroup {
            skipped: true,
            ..with_candidates(Some("a"))
        };
        assert_eq!(group_state(&skipped), GroupState::Skipped);
    }

    #[test]
    fn replaces_only_the_group_with_the_same_id() {
        let mut groups = vec![group("a"), group("b")];
        let updated = AlbumGroup {
            skipped: true,
            ..group("b")
        };
        replace_group(&mut groups, updated);
        assert!(!groups[0].skipped);
        assert!(groups[1].skipped);
    }

    #[test]
    fn tells_sure_probable_and_missing_songs_apart() {
        let mut release = candidate("a");
        let mut missing = group("g");
        assert_eq!(
            candidate_text(&missing, &release),
            "Release - Singer, 2001, Album, 1 of 2 songs"
        );
        release.probable_track_ids = vec!["st-1".to_string(), "st-2".to_string()];
        let coverage = coverage_of(&missing, &release);
        assert_eq!(song_names(&coverage.found), "One");
        assert_eq!(song_names(&coverage.probable), "Two");
        assert!(coverage.not_found.is_empty());
        release.year = None;
        release.kind = None;
        release.secondary_types = vec!["Live".to_string()];
        missing.tracks.truncate(1);
        assert_eq!(
            candidate_text(&missing, &release),
            "Release - Singer, Year unknown, Unknown type + Live, 1 of 1 songs"
        );
    }

    #[test]
    fn refuses_various_artists_and_marks_shared_credits() {
        let mut release = candidate("a");
        assert!(!is_shared_credit(&release));
        release.artist_mb_id = None;
        assert!(is_shared_credit(&release));
        release.artist = VARIOUS_ARTISTS.to_string();
        assert!(!is_requestable(&release));
        assert!(!is_shared_credit(&release));
    }

    #[test]
    fn shows_only_the_chosen_release_until_opened() {
        let open = with_candidates(None);
        let chosen = with_candidates(Some("b"));
        assert_eq!(visible_candidates(&open, false).len(), 2);
        assert!(!can_collapse(&open));
        assert_eq!(visible_candidates(&chosen, false)[0].musicbrainz_id, "b");
        assert_eq!(visible_candidates(&chosen, true).len(), 2);
        assert!(can_collapse(&chosen));
        assert_eq!(other_releases_label(&chosen, false), "Show 1 other release");
        assert_eq!(other_releases_label(&chosen, true), "Hide other releases");
        assert_eq!(
            visible_candidates(&with_candidates(Some("gone")), false).len(),
            2
        );
    }

    #[test]
    fn shows_a_lidarr_check_for_the_chosen_release_only() {
        let mut check = LidarrCheck {
            group_id: "g".to_string(),
            musicbrainz_id: "a".to_string(),
            state: LidarrCheckState::Downloaded,
            files: Some(10),
            total: Some(10),
            message: None,
        };
        let checks = [check.clone()];
        assert!(check_for(&with_candidates(Some("a")), &checks).is_some());
        assert!(check_for(&with_candidates(Some("b")), &checks).is_none());
        assert_eq!(
            check_label(&check),
            "Downloaded, waiting for Navidrome (10 of 10 files)"
        );
        check.state = LidarrCheckState::Unknown;
        check.files = None;
        check.message = Some("no answer".to_string());
        assert_eq!(check_label(&check), "Could not be checked: no answer");
        assert_eq!(rematch_text(0), "No new songs in Navidrome.");
        assert_eq!(rematch_text(2), "2 new songs found in Navidrome.");
    }

    #[test]
    fn builds_plain_and_edited_searches() {
        let missing = group("g");
        let mut form = search_form(&missing, "st-2");
        assert_eq!(form.title, "Two");
        assert_eq!(form.artist, "Singer");
        assert_eq!(search_form(&missing, "").track_id, "st-1");
        form.artist = " ".to_string();
        form.title = " New ".to_string();
        let by_song = edited_search(SearchMode::Song, &form);
        assert_eq!(by_song.track_id.as_deref(), Some("st-2"));
        assert_eq!(by_song.artist.as_deref(), Some(""));
        assert_eq!(by_song.title.as_deref(), Some("New"));
        assert_eq!(by_song.album, None);
        let by_album = edited_search(SearchMode::Album, &form);
        assert_eq!(by_album.track_id, None);
        assert_eq!(by_album.album.as_deref(), Some("Album"));
        form.title = "  ".to_string();
        assert!(!can_search_form(SearchMode::Song, &form));
        assert!(can_search_form(SearchMode::Album, &form));
        assert_eq!(plain_search(SearchMode::Song, "").track_id, None);
    }

    #[test]
    fn searches_by_a_trimmed_musicbrainz_reference() {
        let request = reference_search("  https://musicbrainz.org/release/x  ");
        assert_eq!(request.mode, SearchMode::Mbid);
        assert_eq!(
            request.mbid.as_deref(),
            Some("https://musicbrainz.org/release/x")
        );
        assert_eq!(request.artist, None);
        assert!(!can_search_reference("  "));
        assert!(can_search_reference("x"));
    }

    #[test]
    fn shows_a_lidarr_link_for_the_chosen_release_only() {
        let link = (
            "a".to_string(),
            "https://lidarr.example/album/a".to_string(),
        );
        assert_eq!(
            lidarr_link(&with_candidates(Some("a")), Some(&link)),
            Some("https://lidarr.example/album/a")
        );
        assert_eq!(lidarr_link(&with_candidates(Some("b")), Some(&link)), None);
        assert_eq!(lidarr_link(&with_candidates(None), Some(&link)), None);
        assert_eq!(lidarr_link(&with_candidates(Some("a")), None), None);
    }

    #[test]
    fn searches_all_only_open_groups_not_searched_yet() {
        let searched = AlbumGroup {
            last_search: Some(LastSearch {
                mode: SearchMode::Auto,
                found: 0,
            }),
            ..group("searched")
        };
        let skipped = AlbumGroup {
            skipped: true,
            ..group("skipped")
        };
        assert_eq!(
            search_outcome(&searched),
            Some("No release found. Try another search, or edit it.")
        );
        let groups = [group("a"), skipped, with_candidates(None), searched];
        assert_eq!(search_targets(&groups), vec!["a".to_string()]);
        assert_eq!(search_all_label(1), "Search all (1 album)");
    }

    #[test]
    fn stops_searching_on_a_refusal_or_two_failures_in_a_row() {
        assert!(stops_search(&failure(Some(409), "busy"), 1));
        assert!(stops_search(&failure(Some(401), "token"), 1));
        assert!(!stops_search(&failure(Some(500), "boom"), 1));
        assert!(stops_search(&failure(None, "unreachable"), 2));
    }

    #[test]
    fn points_to_settings_when_the_message_does() {
        assert!(points_to_settings(&failure(
            Some(401),
            "Create a new one and paste it in Settings."
        )));
        assert!(!points_to_settings(&failure(Some(409), "Busy.")));
    }

    #[test]
    fn describes_a_saved_playlist() {
        let mut bridge = BridgeOverview {
            playlist_id: "p".to_string(),
            playlist_name: "Mix".to_string(),
            active: false,
            busy: false,
            track_count: 10,
            matched_count: 4,
            open_album_count: 0,
            request_count: 0,
            completed_count: 0,
            attention_count: 0,
            synced: true,
        };
        assert_eq!(
            matched_text(&bridge),
            "4 of 10 songs in Navidrome, synced before"
        );
        assert_eq!(bridge_state(&bridge), "Nothing requested yet");
        bridge.open_album_count = 3;
        assert_eq!(bridge_state(&bridge), "3 albums to choose");
        bridge.request_count = 5;
        bridge.completed_count = 2;
        bridge.attention_count = 1;
        assert_eq!(
            bridge_state(&bridge),
            "2 of 5 albums downloaded, 2 in progress, 1 need attention"
        );
        bridge.busy = true;
        assert_eq!(bridge_state(&bridge), "Working now");
        assert_eq!(import_label(true), "Import again");
    }

    #[test]
    fn labels_versions_lengths_and_skipped_entries() {
        let edition = Edition {
            id: "e".to_string(),
            title: "Title".to_string(),
            date: None,
            country: Some("FR".to_string()),
            format: None,
            track_count: Some(12),
            official: false,
        };
        assert_eq!(
            edition_label(&edition),
            "Title, date unknown, FR, 12 songs, not official"
        );
        assert_eq!(format_duration(354_000), "5:54");
        assert_eq!(format_duration(61_000), "1:01");
        assert_eq!(skipped_notice(0), None);
        assert_eq!(
            skipped_notice(1).as_deref(),
            Some("1 entry that cannot be copied")
        );
    }

    #[test]
    fn adds_the_songs_of_a_track_list_to_its_release() {
        let mut missing = with_candidates(None);
        missing.candidates[0].matched_track_ids.clear();
        missing.candidates[0].probable_track_ids = vec!["st-1".to_string()];
        let song = |id: &str, state| ListedSong {
            track_id: id.to_string(),
            name: id.to_string(),
            state,
        };
        let list = TrackList {
            musicbrainz_id: "a".to_string(),
            edition_id: None,
            editions: Vec::new(),
            tracks: Vec::new(),
            songs: vec![
                song("st-1", SongState::Found),
                song("st-2", SongState::Probable),
            ],
        };
        apply_track_list(&mut missing, &list);
        assert_eq!(missing.candidates[0].matched_track_ids, vec!["st-1"]);
        assert_eq!(missing.candidates[0].probable_track_ids, vec!["st-2"]);
        let listed = ListedTrack {
            disc: 1,
            number: "1".to_string(),
            title: "One".to_string(),
            artist: "Singer".to_string(),
            length_ms: None,
            matches: vec![SongMatch {
                track_id: "st-1".to_string(),
                state: SongState::Probable,
            }],
        };
        assert_eq!(track_state(&listed), SongState::Probable);
    }
}
