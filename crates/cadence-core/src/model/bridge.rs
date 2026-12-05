use serde::{Deserialize, Serialize};

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub configured: bool,
    pub demo: bool,
    pub has_session: bool,
    pub has_lidarr: bool,
    pub has_navidrome: bool,
    pub has_spotify: bool,
    pub spotify_connected: bool,
    pub connected: bool,
    pub can_leave_demo: bool,
    pub playlist_name: Option<String>,
    pub username: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct SpotifyAuthUrl {
    pub url: String,
    pub state: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyPlaylist {
    pub id: String,
    pub name: String,
    pub track_count: u32,
    pub image_url: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyTrack {
    pub id: String,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub album_id: String,
    pub isrc: Option<String>,
    pub duration_ms: u32,
    pub track_number: u32,
    pub disc_number: u32,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NavidromeSong {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub music_brainz_id: Option<String>,
    pub isrc: Option<String>,
    #[serde(default)]
    pub isrcs: Vec<String>,
    pub duration: u32,
    pub track: u32,
    pub disc_number: u32,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Exact,
    High,
    Low,
    None,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum MatchMethod {
    Isrc,
    TitleArtist,
    TitleAlbum,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackMatch {
    pub position: u32,
    pub spotify_track: SpotifyTrack,
    pub navidrome_match: Option<NavidromeSong>,
    pub confidence: Confidence,
    pub match_method: Option<MatchMethod>,
    pub closest: Option<NavidromeSong>,
    #[serde(default)]
    pub doubtful: bool,
    pub user_accepted: Option<bool>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCandidate {
    pub musicbrainz_id: String,
    pub name: String,
    pub artist: String,
    pub artist_mb_id: Option<String>,
    pub year: Option<i32>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub secondary_types: Vec<String>,
    pub track_count: Option<u32>,
    pub matched_track_ids: Vec<String>,
    #[serde(default)]
    pub probable_track_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Auto,
    Song,
    Album,
    Artist,
    Mbid,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct LidarrPage {
    pub url: String,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    pub mode: SearchMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mbid: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct LastSearch {
    pub mode: SearchMode,
    pub found: u32,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumGroup {
    pub spotify_album_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub tracks: Vec<TrackMatch>,
    pub candidates: Vec<AlbumCandidate>,
    pub selected_candidate_id: Option<String>,
    #[serde(default)]
    pub skipped: bool,
    pub last_search: Option<LastSearch>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub tracks: Vec<TrackMatch>,
    pub album_groups: Vec<AlbumGroup>,
    pub skipped_count: Option<u32>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MatchDecision {
    pub matches: Vec<TrackMatch>,
    pub album_groups: Vec<AlbumGroup>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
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

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SongState {
    Found,
    Probable,
    NotFound,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongMatch {
    pub track_id: String,
    pub state: SongState,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListedTrack {
    pub disc: u32,
    pub number: String,
    pub title: String,
    pub artist: String,
    pub length_ms: Option<u32>,
    pub matches: Vec<SongMatch>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ListedSong {
    pub track_id: String,
    pub name: String,
    pub state: SongState,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackList {
    pub musicbrainz_id: String,
    pub edition_id: Option<String>,
    pub editions: Vec<Edition>,
    pub tracks: Vec<ListedTrack>,
    pub songs: Vec<ListedSong>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrRootFolder {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub accessible: bool,
    pub free_space: Option<i64>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct NamedId {
    pub id: i64,
    pub name: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrOptions {
    pub root_folders: Vec<LidarrRootFolder>,
    pub quality_profiles: Vec<NamedId>,
    pub metadata_profiles: Vec<NamedId>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrOptionSelection {
    pub root_folder_id: i64,
    pub quality_profile_id: i64,
    pub metadata_profile_id: i64,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AlbumRequestStatus {
    Pending,
    AddingArtist,
    WaitingForLidarr,
    Searching,
    SearchUnknown,
    Downloading,
    Importing,
    NeedsAttention,
    Completed,
    NotFound,
    Failed,
    NeedsApproval,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AlbumRequestStep {
    Queued,
    AddingArtist,
    WaitingForArtist,
    Monitoring,
    ReadyToSearch,
    Searching,
    Done,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AddArtist {
    pub root_folder_path: String,
    pub quality_profile_id: i64,
    pub metadata_profile_id: i64,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRequest {
    pub musicbrainz_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub artist_mb_id: String,
    pub status: AlbumRequestStatus,
    pub step: AlbumRequestStep,
    pub add_artist: Option<AddArtist>,
    pub approved_artist_id: Option<i64>,
    #[serde(default)]
    pub approved_existing: bool,
    #[serde(default)]
    pub artist_added: bool,
    #[serde(default)]
    pub monitor_started: bool,
    pub lidarr_artist_id: Option<i64>,
    pub lidarr_album_id: Option<i64>,
    pub search_command_id: Option<i64>,
    pub search_completed_at: Option<String>,
    #[serde(default)]
    pub seen_in_queue: bool,
    pub track_file_count: Option<u32>,
    pub total_track_count: Option<u32>,
    pub message: Option<String>,
    pub read_error: Option<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LidarrCheckState {
    Downloaded,
    Downloading,
    Problem,
    Partial,
    NotDownloaded,
    Unknown,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrCheck {
    pub group_id: String,
    pub musicbrainz_id: String,
    pub state: LidarrCheckState,
    pub files: Option<u32>,
    pub total: Option<u32>,
    pub message: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeOverview {
    pub playlist_id: String,
    pub playlist_name: String,
    pub active: bool,
    pub busy: bool,
    pub track_count: u32,
    pub matched_count: u32,
    pub open_album_count: u32,
    pub request_count: u32,
    pub completed_count: u32,
    pub attention_count: u32,
    pub synced: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub playlist_id: Option<String>,
    pub busy_playlist: Option<String>,
    #[serde(default)]
    pub awaiting_navidrome: bool,
    pub playlist_name: String,
    pub lidarr_options: Option<LidarrOptionSelection>,
    pub skipped_count: Option<u32>,
    pub matches: Vec<TrackMatch>,
    pub album_groups: Vec<AlbumGroup>,
    pub requested_albums: Vec<AlbumRequest>,
    pub confirmed_at: Option<String>,
    pub requesting: bool,
    pub syncing: bool,
    pub request_error: Option<String>,
    pub navidrome_playlist_id: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Approvals {
    pub unmonitored_artists: Vec<i64>,
    pub existing_albums: Vec<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    AlreadyComplete,
    AlreadyDownloading,
    SearchExisting,
    AddArtistAndSearch,
    Blocked,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSource {
    Artist,
    Selected,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct PlannedProfile {
    pub id: i64,
    pub name: String,
    pub source: ProfileSource,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedAlbum {
    pub musicbrainz_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub artist_mb_id: Option<String>,
    pub group_ids: Vec<String>,
    pub action: PlanAction,
    pub reason: Option<String>,
    pub already_requested: bool,
    pub lidarr_artist_id: Option<i64>,
    pub lidarr_album_id: Option<i64>,
    pub artist_unmonitored: bool,
    pub album_monitored_incomplete: bool,
    pub metadata_profile: Option<PlannedProfile>,
    pub track_file_count: Option<u32>,
    pub total_track_count: Option<u32>,
    pub queue_status: Option<AlbumRequestStatus>,
    pub queue_message: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct PlannedFolder {
    pub id: i64,
    pub path: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedArtist {
    pub artist_mb_id: String,
    pub artist_name: String,
    pub root_folder: PlannedFolder,
    pub quality_profile: NamedId,
    pub metadata_profile: NamedId,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnmonitoredArtist {
    pub lidarr_artist_id: i64,
    pub artist_name: String,
    pub musicbrainz_ids: Vec<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExistingAlbum {
    pub musicbrainz_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub lidarr_album_id: i64,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmSummary {
    pub plan_id: String,
    pub albums: Vec<PlannedAlbum>,
    pub artists_to_add: Vec<PlannedArtist>,
    pub unmonitored_artists: Vec<UnmonitoredArtist>,
    pub existing_albums: Vec<ExistingAlbum>,
    pub warnings: Vec<String>,
    pub matched_count: u32,
    pub undecided_count: u32,
    pub rejected_count: u32,
    pub skipped_group_count: u32,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct PreviewSong {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub count: u32,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    Create,
    Update,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SyncApproval {
    Recreate,
    Shrink,
    RemoveManual,
    CreateAnyway,
}

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncApprovals {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recreate: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shrink: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remove_manual: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub create_anyway: bool,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
    pub preview_id: String,
    pub mode: SyncMode,
    pub playlist_id: Option<String>,
    pub playlist_name: String,
    pub to_add: Vec<PreviewSong>,
    pub to_remove: Vec<PreviewSong>,
    pub to_keep: Vec<PreviewSong>,
    pub add_count: u32,
    pub remove_count: u32,
    pub keep_count: u32,
    pub shrink_count: u32,
    pub order_changed: bool,
    pub manual_removals: Vec<PreviewSong>,
    pub missing_tracks: Vec<SpotifyTrack>,
    pub undecided_tracks: Vec<SpotifyTrack>,
    pub required_approvals: Vec<SyncApproval>,
    pub blocked: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Synced,
    Unchanged,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub status: SyncStatus,
    pub playlist_id: String,
    pub playlist_name: String,
    pub total_tracks: u32,
    pub matched_tracks: u32,
    pub missing_tracks: Vec<SpotifyTrack>,
    pub dropped_songs: Vec<PreviewSong>,
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json, to_value};

    use super::*;

    fn track() -> serde_json::Value {
        json!({"id": "t1", "name": "Song", "artists": ["Artist"], "album": "Album", "albumId": "a1",
            "durationMs": 1000, "trackNumber": 1, "discNumber": 1})
    }

    fn song() -> serde_json::Value {
        json!({"id": "n1", "title": "Song", "artist": "Artist", "album": "Album", "albumId": "na1",
            "musicBrainzId": "mb", "duration": 1, "track": 1, "discNumber": 1})
    }

    #[test]
    fn decodes_status_without_a_playlist() {
        let status: AppStatus = from_value(json!({"configured": true, "demo": false,
            "hasSession": false, "hasLidarr": true, "hasNavidrome": true, "hasSpotify": true,
            "spotifyConnected": false, "connected": true, "canLeaveDemo": false,
            "username": "alice"}))
        .unwrap();
        assert_eq!(status.username, "alice");
        assert_eq!(status.playlist_name, None);
        assert!(!status.spotify_connected);
    }

    #[test]
    fn decodes_a_session() {
        let session: Option<SessionView> = from_value(json!({
            "playlistId": "p1", "awaitingNavidrome": false, "playlistName": "Mix",
            "lidarrOptions": {"rootFolderId": 1, "qualityProfileId": 2, "metadataProfileId": 3},
            "matches": [
                {"position": 0, "spotifyTrack": track(), "navidromeMatch": song(),
                    "confidence": "exact", "matchMethod": "title-artist"},
                {"position": 1, "spotifyTrack": track(), "confidence": "none",
                    "closest": song(), "doubtful": true, "userAccepted": false}
            ],
            "albumGroups": [{"spotifyAlbumId": "a1", "albumName": "Album", "artistName": "Artist",
                "tracks": [], "candidates": [{"musicbrainzId": "r1", "name": "Album",
                    "artist": "Artist", "type": "Album", "matchedTrackIds": ["t1"]}],
                "lastSearch": {"mode": "song", "found": 1}}],
            "requestedAlbums": [{"musicbrainzId": "r1", "albumName": "Album",
                "artistName": "Artist", "artistMbId": "ar", "status": "waiting_for_lidarr",
                "step": "ready_to_search"}],
            "requesting": true, "syncing": false
        }))
        .unwrap();
        let session = session.unwrap();
        assert_eq!(
            session.matches[0].match_method,
            Some(MatchMethod::TitleArtist)
        );
        assert_eq!(session.matches[1].user_accepted, Some(false));
        assert!(session.matches[1].doubtful);
        assert_eq!(
            session.album_groups[0].candidates[0].kind.as_deref(),
            Some("Album")
        );
        assert!(!session.album_groups[0].skipped);
        assert_eq!(
            session.requested_albums[0].status,
            AlbumRequestStatus::WaitingForLidarr
        );
        assert_eq!(
            from_value::<Option<SessionView>>(json!(null)).unwrap(),
            None
        );
    }

    #[test]
    fn decodes_playlists_and_overviews() {
        let playlists: Vec<SpotifyPlaylist> =
            from_value(json!([{"id": "p1", "name": "Mix", "trackCount": 3}])).unwrap();
        assert_eq!(playlists[0].track_count, 3);
        let bridges: Vec<BridgeOverview> = from_value(json!([{"playlistId": "p1",
            "playlistName": "Mix", "active": true, "busy": false, "trackCount": 3,
            "matchedCount": 2, "openAlbumCount": 1, "requestCount": 0, "completedCount": 0,
            "attentionCount": 0, "synced": false}]))
        .unwrap();
        assert_eq!(bridges[0].open_album_count, 1);
    }

    #[test]
    fn decodes_a_track_list() {
        let list: TrackList = from_value(json!({"musicbrainzId": "r1",
            "editions": [{"id": "e1", "title": "Album", "official": true}],
            "tracks": [{"disc": 1, "number": "A1", "title": "Song", "artist": "Artist",
                "matches": [{"trackId": "t1", "state": "probable"}]}],
            "songs": [{"trackId": "t1", "name": "Song", "state": "not_found"}]}))
        .unwrap();
        assert_eq!(list.tracks[0].matches[0].state, SongState::Probable);
        assert_eq!(list.songs[0].state, SongState::NotFound);
    }

    #[test]
    fn decodes_lidarr_answers() {
        let options: LidarrOptions = from_value(json!({
            "rootFolders": [{"id": 1, "name": "Music", "path": "/music", "accessible": true,
                "freeSpace": 5000000000_i64}],
            "qualityProfiles": [{"id": 2, "name": "Any"}],
            "metadataProfiles": [{"id": 3, "name": "Standard", "primaryAlbumTypes": []}]}))
        .unwrap();
        assert_eq!(options.root_folders[0].free_space, Some(5_000_000_000));
        let checks: Vec<LidarrCheck> = from_value(json!([{"groupId": "a1",
            "musicbrainzId": "r1", "state": "not_downloaded"}]))
        .unwrap();
        assert_eq!(checks[0].state, LidarrCheckState::NotDownloaded);
    }

    #[test]
    fn decodes_a_confirm_summary() {
        let summary: ConfirmSummary = from_value(json!({"planId": "plan",
            "albums": [{"musicbrainzId": "r1", "albumName": "Album", "artistName": "Artist",
                "groupIds": ["a1"], "action": "add_artist_and_search", "alreadyRequested": false,
                "artistUnmonitored": false, "albumMonitoredIncomplete": false,
                "metadataProfile": {"id": 3, "name": "Standard", "source": "selected"}}],
            "artistsToAdd": [{"artistMbId": "ar", "artistName": "Artist",
                "rootFolder": {"id": 1, "path": "/music"},
                "qualityProfile": {"id": 2, "name": "Any"},
                "metadataProfile": {"id": 3, "name": "Standard"}}],
            "unmonitoredArtists": [{"lidarrArtistId": 7, "artistName": "Artist",
                "musicbrainzIds": ["r1"]}],
            "existingAlbums": [{"musicbrainzId": "r1", "albumName": "Album",
                "artistName": "Artist", "lidarrAlbumId": 9}],
            "warnings": [], "matchedCount": 1, "undecidedCount": 0, "rejectedCount": 0,
            "skippedGroupCount": 0}))
        .unwrap();
        assert_eq!(summary.albums[0].action, PlanAction::AddArtistAndSearch);
        assert_eq!(summary.unmonitored_artists[0].lidarr_artist_id, 7);
    }

    #[test]
    fn decodes_sync_answers() {
        let preview: SyncPreview = from_value(json!({"previewId": "v", "mode": "create",
            "playlistName": "Mix", "toAdd": [{"id": "n1", "title": "Song", "artist": "Artist",
                "count": 1}], "toRemove": [], "toKeep": [], "addCount": 1, "removeCount": 0,
            "keepCount": 0, "shrinkCount": 0, "orderChanged": false, "manualRemovals": [],
            "missingTracks": [track()], "undecidedTracks": [],
            "requiredApprovals": ["removeManual", "createAnyway"], "warnings": []}))
        .unwrap();
        assert_eq!(
            preview.required_approvals,
            [SyncApproval::RemoveManual, SyncApproval::CreateAnyway]
        );
        let result: SyncResult = from_value(json!({"status": "unchanged", "playlistId": "n",
            "playlistName": "Mix", "totalTracks": 1, "matchedTracks": 1, "missingTracks": [],
            "droppedSongs": [], "warnings": []}))
        .unwrap();
        assert_eq!(result.status, SyncStatus::Unchanged);
    }

    #[test]
    fn writes_and_reads_the_searches_by_artist_and_id() {
        let search = |mode, mbid: Option<&str>| {
            to_value(SearchRequest {
                mode,
                mbid: mbid.map(str::to_string),
                ..Default::default()
            })
            .unwrap()
        };
        assert_eq!(search(SearchMode::Artist, None), json!({"mode": "artist"}));
        assert_eq!(
            search(SearchMode::Mbid, Some("abc")),
            json!({"mode": "mbid", "mbid": "abc"})
        );
        let last: LastSearch = from_value(json!({"mode": "mbid", "found": 1})).unwrap();
        assert_eq!(last.mode, SearchMode::Mbid);
        let page: LidarrPage =
            from_value(json!({"url": "https://lidarr.example/album/r1"})).unwrap();
        assert_eq!(page.url, "https://lidarr.example/album/r1");
    }

    #[test]
    fn omits_unset_request_fields() {
        assert_eq!(
            to_value(SearchRequest::default()).unwrap(),
            json!({"mode": "auto"})
        );
        let approvals = SyncApprovals {
            remove_manual: true,
            ..Default::default()
        };
        assert_eq!(to_value(approvals).unwrap(), json!({"removeManual": true}));
        assert_eq!(
            to_value(Approvals::default()).unwrap(),
            json!({"unmonitoredArtists": [], "existingAlbums": []})
        );
    }
}
