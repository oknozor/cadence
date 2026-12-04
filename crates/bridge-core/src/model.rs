use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::decisions::match_counts;
use crate::groups::{AlbumGroup, SearchMode};
use crate::links::PlaylistLink;
use crate::sync_rules::SyncApprovals;
use crate::tracklist::TrackList;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceTrack {
    pub id: String,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub album_id: String,
    pub duration_ms: u32,
    pub isrc: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourcePlaylist {
    pub id: String,
    pub name: String,
    pub track_count: u32,
    pub image_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyLoginUrl {
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyStatus {
    pub connected: bool,
    pub expires_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub source: String,
    pub playlist_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySong {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub duration_s: u32,
    pub isrcs: Vec<String>,
    pub musicbrainz_id: Option<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    Exact,
    High,
    Low,
    None,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MatchMethod {
    Isrc,
    TitleArtist,
    TitleAlbum,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Accepted,
    Rejected,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackMatch {
    pub position: usize,
    pub track: SourceTrack,
    pub library: Option<LibrarySong>,
    pub closest: Option<LibrarySong>,
    pub confidence: Confidence,
    pub method: Option<MatchMethod>,
    pub doubtful: bool,
    pub decision: Option<Decision>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryQuery {
    pub text: String,
    pub limit: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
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

impl AlbumRequestStatus {
    pub fn needs_the_user(self) -> bool {
        matches!(
            self,
            Self::NeedsAttention
                | Self::NotFound
                | Self::Failed
                | Self::SearchUnknown
                | Self::NeedsApproval
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum AlbumRequestStep {
    Queued,
    AddingArtist,
    WaitingForArtist,
    Monitoring,
    ReadyToSearch,
    Searching,
    Done,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrOptionIds {
    pub root_folder_path: String,
    pub quality_profile_id: i64,
    pub metadata_profile_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRequest {
    pub musicbrainz_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub artist_mb_id: String,
    pub status: AlbumRequestStatus,
    pub step: AlbumRequestStep,
    pub add_artist: Option<LidarrOptionIds>,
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    pub id: String,
    pub source: String,
    pub source_playlist_id: String,
    pub name: String,
    pub snapshot_at: String,
    pub tracks: Vec<SourceTrack>,
    pub matches: Vec<TrackMatch>,
    pub groups: Vec<AlbumGroup>,
    pub requests: Vec<AlbumRequest>,
    pub link: Option<PlaylistLink>,
    #[serde(default)]
    pub skipped_count: u32,
    #[serde(default)]
    pub awaiting_group_ids: Vec<String>,
    pub revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub id: String,
    pub source: String,
    pub source_playlist_id: String,
    pub name: String,
    pub snapshot_at: String,
    pub revision: u64,
    pub track_count: usize,
    pub matched_count: usize,
    pub open_album_count: usize,
    pub request_count: usize,
    pub completed_count: usize,
    pub attention_count: usize,
    pub synced: bool,
}

impl Import {
    pub fn is_awaiting_library(&self) -> bool {
        let completed = |id: &String| {
            self.requests
                .iter()
                .any(|r| r.status == AlbumRequestStatus::Completed && &r.musicbrainz_id == id)
        };
        self.groups.iter().any(|group| {
            self.awaiting_group_ids.contains(&group.id)
                || group.selected.as_ref().is_some_and(completed)
        })
    }

    pub fn summary(&self) -> ImportSummary {
        let requests = |wanted: fn(AlbumRequestStatus) -> bool| {
            self.requests.iter().filter(|r| wanted(r.status)).count()
        };
        ImportSummary {
            id: self.id.clone(),
            source: self.source.clone(),
            source_playlist_id: self.source_playlist_id.clone(),
            name: self.name.clone(),
            snapshot_at: self.snapshot_at.clone(),
            revision: self.revision,
            track_count: self.tracks.len(),
            matched_count: self.matches.iter().filter(|m| match_counts(m)).count(),
            open_album_count: self
                .groups
                .iter()
                .filter(|g| !g.skipped && g.selected.is_none())
                .count(),
            request_count: self.requests.len(),
            completed_count: requests(|status| status == AlbumRequestStatus::Completed),
            attention_count: requests(AlbumRequestStatus::needs_the_user),
            synced: self
                .link
                .as_ref()
                .is_some_and(|link| !link.last_synced_song_ids.is_empty()),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRequest {
    pub position: usize,
    #[serde(deserialize_with = "Option::deserialize")]
    pub decision: Option<Decision>,
    pub expected_revision: u64,
}

fn auto_search() -> SearchMode {
    SearchMode::Auto
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    #[serde(default = "auto_search")]
    pub mode: SearchMode,
    pub track_id: Option<String>,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub mbid: Option<String>,
    pub expected_revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SelectRequest {
    #[serde(deserialize_with = "Option::deserialize")]
    pub musicbrainz_id: Option<String>,
    pub expected_revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkipRequest {
    pub skipped: bool,
    pub expected_revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RevisionRequest {
    pub expected_revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RematchResult {
    pub added: usize,
    pub import: Import,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackListReply {
    #[serde(flatten)]
    pub list: TrackList,
    pub revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum LidarrCheckState {
    Downloaded,
    Downloading,
    Partial,
    NotDownloaded,
    Problem,
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrCheck {
    pub group_id: String,
    pub musicbrainz_id: String,
    pub state: LidarrCheckState,
    pub files: Option<u32>,
    pub total: Option<u32>,
    pub message: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrPage {
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PlanAction {
    AlreadyDownloaded,
    AlreadyOnItsWay,
    SearchExisting,
    AddArtistAndSearch,
    Blocked,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NamedId {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ProfileSource {
    Artist,
    Selected,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedProfile {
    pub id: i64,
    pub name: String,
    pub source: ProfileSource,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFolder {
    pub id: i64,
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannedArtist {
    pub artist_mb_id: String,
    pub artist_name: String,
    pub root_folder: PlannedFolder,
    pub quality_profile: NamedId,
    pub metadata_profile: NamedId,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnmonitoredArtist {
    pub lidarr_artist_id: i64,
    pub artist_name: String,
    pub musicbrainz_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExistingAlbum {
    pub musicbrainz_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub lidarr_album_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmSummary {
    pub plan_id: String,
    pub albums: Vec<PlannedAlbum>,
    pub artists_to_add: Vec<PlannedArtist>,
    pub unmonitored_artists: Vec<UnmonitoredArtist>,
    pub existing_albums: Vec<ExistingAlbum>,
    pub warnings: Vec<String>,
    pub matched_count: usize,
    pub undecided_count: usize,
    pub rejected_count: usize,
    pub skipped_group_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Approvals {
    pub unmonitored_artists: Vec<i64>,
    pub existing_albums: Vec<String>,
}

fn approvals_object<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<T, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(D::Error::custom("approvals must be an object"));
    }
    T::deserialize(value).map_err(D::Error::custom)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequest {
    pub plan_id: String,
    #[serde(default, deserialize_with = "approvals_object")]
    pub approvals: Approvals,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RetrySearchRequest {
    pub musicbrainz_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestsReply {
    pub requests: Vec<AlbumRequest>,
    pub running: bool,
    pub run_error: Option<String>,
    pub revision: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncRequest {
    pub preview_id: String,
    #[serde(default, deserialize_with = "approvals_object")]
    pub approvals: SyncApprovals,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SyncStatus {
    Synced,
    Unchanged,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub status: SyncStatus,
    pub playlist_id: String,
    pub name: String,
    pub total_tracks: usize,
    pub matched_tracks: usize,
    pub dropped: Vec<String>,
    pub missing: Vec<usize>,
    pub warnings: Vec<String>,
}
