use serde::{Deserialize, Serialize};

use crate::decisions::match_counts;
use crate::groups::AlbumGroup;
use crate::links::PlaylistLink;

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
