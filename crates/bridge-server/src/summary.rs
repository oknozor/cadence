use std::collections::HashMap;
use std::collections::hash_map::Entry;

use bridge_core::candidates::AlbumCandidate;
use bridge_core::decisions::{is_rejected, match_counts};
use bridge_core::lidarr_state::{QueueItem, QueueOutcome, is_complete, queue_outcome};
use bridge_core::model::{
    AlbumRequestStatus, ConfirmSummary, ExistingAlbum, Import, LidarrOptionIds, NamedId,
    PlanAction, PlannedAlbum, PlannedArtist, PlannedFolder, PlannedProfile, ProfileSource,
    UnmonitoredArtist,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::ClientError;
use crate::lidarr::{
    Downloads, LidarrAlbum, LidarrArtist, LidarrMetadataProfile, LidarrProfileType,
    LidarrRootFolder,
};
use crate::review::{Owner, find_owner};
use crate::settings::Settings;

const STUDIO: &str = "Studio";
const OTHER_TYPE: &str = "Other";

const OPTIONS_MISSING: &str =
    "Lidarr did not return the configured settings. Ask the administrator to check them.";
const PROFILE_MISSING: &str = "The metadata profile of this artist was not found in Lidarr. Ask the administrator to check it.";
const NOT_LISTED: &str =
    "Lidarr does not list this album for the existing artist. Choose another release or skip it.";

struct Choice<'a> {
    musicbrainz_id: &'a str,
    album_name: &'a str,
    artist_name: &'a str,
    candidate: Option<&'a AlbumCandidate>,
    group_ids: Vec<String>,
}

fn collect_choices(import: &Import) -> Vec<Choice<'_>> {
    let mut choices: Vec<Choice<'_>> = Vec::new();
    for group in import.groups.iter().filter(|group| !group.skipped) {
        let candidate = group
            .candidates
            .iter()
            .find(|c| Some(&c.musicbrainz_id) == group.selected.as_ref());
        let Some(candidate) = candidate else {
            choices.push(Choice {
                musicbrainz_id: "",
                album_name: &group.album_name,
                artist_name: &group.artist_name,
                candidate: None,
                group_ids: vec![group.id.clone()],
            });
            continue;
        };
        let existing = choices
            .iter_mut()
            .find(|c| c.candidate.is_some() && c.musicbrainz_id == candidate.musicbrainz_id);
        let Some(existing) = existing else {
            choices.push(Choice {
                musicbrainz_id: &candidate.musicbrainz_id,
                album_name: &candidate.name,
                artist_name: &candidate.artist,
                candidate: Some(candidate),
                group_ids: vec![group.id.clone()],
            });
            continue;
        };
        existing.group_ids.push(group.id.clone());
        let unowned = existing.candidate.is_some_and(|c| c.artist_mb_id.is_none());
        if unowned && candidate.artist_mb_id.is_some() {
            existing.candidate = Some(candidate);
            existing.artist_name = &candidate.artist;
        }
    }
    choices
}

fn allows(types: &[LidarrProfileType], name: &str) -> bool {
    types
        .iter()
        .any(|t| t.allowed && t.album_type.name.eq_ignore_ascii_case(name))
}

fn disallowed_type(candidate: &AlbumCandidate, profile: &LidarrMetadataProfile) -> Option<String> {
    let refused = |what: String| {
        Some(format!(
            "Metadata profile \"{}\" does not allow {what}. Choose another release or skip it.",
            profile.name
        ))
    };
    let primary = candidate.primary_type.as_deref().unwrap_or(OTHER_TYPE);
    if !allows(&profile.primary_album_types, primary) {
        return refused(format!("the type {primary}"));
    }
    if candidate.secondary_types.is_empty() {
        let studio_refused = profile
            .secondary_album_types
            .iter()
            .any(|t| t.album_type.name.eq_ignore_ascii_case(STUDIO) && !t.allowed);
        return if studio_refused {
            refused("studio releases".to_string())
        } else {
            None
        };
    }
    let secondary = candidate
        .secondary_types
        .iter()
        .find(|name| !allows(&profile.secondary_album_types, name))?;
    refused(format!("the secondary type {secondary}"))
}

fn folder_prefix(path: &str) -> String {
    format!("{}/", path.trim_end_matches('/'))
}

fn artist_folder<'a>(
    artist: &LidarrArtist,
    folders: &'a [LidarrRootFolder],
) -> Option<&'a LidarrRootFolder> {
    let location = folder_prefix(
        artist
            .root_folder_path
            .as_deref()
            .filter(|path| !path.is_empty())
            .unwrap_or(&artist.path),
    );
    folders
        .iter()
        .filter(|folder| location.starts_with(&folder_prefix(&folder.path)))
        .max_by_key(|folder| folder.path.len())
}

fn unreachable_folder(path: &str) -> String {
    format!("Lidarr cannot reach the root folder \"{path}\". Ask the administrator to check it.")
}

#[derive(Clone)]
struct NewArtistOptions {
    folder: PlannedFolder,
    quality: NamedId,
    metadata: LidarrMetadataProfile,
}

struct Snapshot<'a> {
    downloads: &'a dyn Downloads,
    settings: &'a Settings,
    root_folders: Vec<LidarrRootFolder>,
    metadata_profiles: Vec<LidarrMetadataProfile>,
    queue: Vec<QueueItem>,
    options: Option<Result<NewArtistOptions, String>>,
    artists: HashMap<String, Option<LidarrArtist>>,
    albums: HashMap<i64, Vec<LidarrAlbum>>,
}

impl<'a> Snapshot<'a> {
    async fn read(
        downloads: &'a dyn Downloads,
        settings: &'a Settings,
    ) -> Result<Self, ClientError> {
        Ok(Self {
            downloads,
            settings,
            root_folders: downloads.get_root_folders().await?,
            metadata_profiles: downloads.get_metadata_profiles().await?,
            queue: downloads.get_queue().await?,
            options: None,
            artists: HashMap::new(),
            albums: HashMap::new(),
        })
    }

    fn named_options(&self, ids: &LidarrOptionIds) -> Option<NewArtistOptions> {
        let folder = self
            .root_folders
            .iter()
            .find(|f| f.path == ids.root_folder_path)?;
        let metadata = self
            .metadata_profiles
            .iter()
            .find(|p| p.id == ids.metadata_profile_id)?;
        Some(NewArtistOptions {
            folder: PlannedFolder {
                id: folder.id,
                path: folder.path.clone(),
            },
            quality: NamedId {
                id: ids.quality_profile_id,
                name: self.settings.lidarr_quality_profile.clone(),
            },
            metadata: metadata.clone(),
        })
    }

    async fn new_artist_options(
        &mut self,
    ) -> Result<Result<NewArtistOptions, String>, ClientError> {
        if let Some(known) = &self.options {
            return Ok(known.clone());
        }
        let resolved = self
            .downloads
            .resolve_options(
                &self.settings.lidarr_root_folder,
                &self.settings.lidarr_quality_profile,
                &self.settings.lidarr_metadata_profile,
            )
            .await;
        let options = match resolved {
            Ok(ids) => self
                .named_options(&ids)
                .ok_or_else(|| OPTIONS_MISSING.to_string()),
            Err(ClientError::NotApplied(message)) => Err(message),
            Err(error) => return Err(error),
        };
        self.options = Some(options.clone());
        Ok(options)
    }

    async fn artist(&mut self, mbid: &str) -> Result<Option<LidarrArtist>, ClientError> {
        Ok(match self.artists.entry(mbid.to_string()) {
            Entry::Occupied(found) => found.get().clone(),
            Entry::Vacant(free) => free
                .insert(self.downloads.get_artist_by_mb_id(mbid).await?)
                .clone(),
        })
    }

    async fn album(
        &mut self,
        artist_id: i64,
        mbid: &str,
    ) -> Result<Option<LidarrAlbum>, ClientError> {
        let albums = match self.albums.entry(artist_id) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(free) => {
                free.insert(self.downloads.get_albums_by_artist(artist_id).await?)
            }
        };
        Ok(albums.iter().find(|a| a.foreign_album_id == mbid).cloned())
    }
}

struct Evaluated {
    planned: PlannedAlbum,
    state: Value,
    new_artist: Option<NewArtistOptions>,
}

fn evaluated(planned: PlannedAlbum, state: Value) -> Evaluated {
    Evaluated {
        planned,
        state,
        new_artist: None,
    }
}

fn blocked(mut planned: PlannedAlbum, reason: impl Into<String>, state: Value) -> Evaluated {
    planned.action = PlanAction::Blocked;
    planned.reason = Some(reason.into());
    evaluated(planned, state)
}

fn acting(mut planned: PlannedAlbum, action: PlanAction, state: Value) -> Evaluated {
    planned.action = action;
    evaluated(planned, state)
}

async fn evaluate_new_artist(
    mut planned: PlannedAlbum,
    candidate: &AlbumCandidate,
    snapshot: &mut Snapshot<'_>,
) -> Result<Evaluated, ClientError> {
    let options = match snapshot.new_artist_options().await? {
        Ok(options) => options,
        Err(reason) => {
            let state = json!(reason);
            return Ok(blocked(planned, reason, state));
        }
    };
    let state = json!([
        options.folder.id,
        options.folder.path,
        options.quality.id,
        options.metadata,
    ]);
    planned.metadata_profile = Some(PlannedProfile {
        id: options.metadata.id,
        name: options.metadata.name.clone(),
        source: ProfileSource::Selected,
    });
    if let Some(reason) = disallowed_type(candidate, &options.metadata) {
        return Ok(blocked(planned, reason, state));
    }
    let mut result = acting(planned, PlanAction::AddArtistAndSearch, state);
    result.new_artist = Some(options);
    Ok(result)
}

pub fn queue_status(outcome: QueueOutcome) -> (AlbumRequestStatus, Option<String>) {
    match outcome {
        QueueOutcome::Downloading => (AlbumRequestStatus::Downloading, None),
        QueueOutcome::Importing => (AlbumRequestStatus::Importing, None),
        QueueOutcome::NeedsAttention(message) => {
            (AlbumRequestStatus::NeedsAttention, Some(message))
        }
    }
}

pub fn has_files(album: &LidarrAlbum) -> bool {
    album
        .statistics
        .as_ref()
        .is_some_and(|stats| stats.track_file_count > 0)
}

async fn evaluate_existing_artist(
    mut planned: PlannedAlbum,
    candidate: &AlbumCandidate,
    artist: LidarrArtist,
    snapshot: &mut Snapshot<'_>,
) -> Result<Evaluated, ClientError> {
    let pending = artist.add_options.is_some();
    let album = snapshot.album(artist.id, &candidate.musicbrainz_id).await?;
    let profile = snapshot
        .metadata_profiles
        .iter()
        .find(|p| p.id == artist.metadata_profile_id);
    let queued = album
        .as_ref()
        .and_then(|a| queue_outcome(&snapshot.queue, a.id));
    let stats = album.as_ref().and_then(|a| a.statistics.as_ref());
    let folder = artist_folder(&artist, &snapshot.root_folders);
    let state = json!([
        artist.id,
        artist.monitored,
        artist.metadata_profile_id,
        artist.quality_profile_id,
        artist.path,
        pending,
        album.as_ref().map(|a| a.id),
        album.as_ref().map(|a| a.monitored),
        stats,
        queued.is_some(),
        folder.map(|f| f.accessible),
        profile,
    ]);
    planned.lidarr_artist_id = Some(artist.id);
    planned.lidarr_album_id = album.as_ref().map(|a| a.id);
    planned.metadata_profile = profile.map(|p| PlannedProfile {
        id: p.id,
        name: p.name.clone(),
        source: ProfileSource::Artist,
    });
    planned.track_file_count = stats.map(|s| s.track_file_count);
    planned.total_track_count = stats.map(|s| s.total_track_count);

    if is_complete(stats) {
        return Ok(acting(planned, PlanAction::AlreadyDownloaded, state));
    }
    if let Some(outcome) = queued {
        let (status, message) = queue_status(outcome);
        planned.queue_status = Some(status);
        planned.queue_message = message;
        return Ok(acting(planned, PlanAction::AlreadyOnItsWay, state));
    }
    if let Some(folder) = folder.filter(|f| !f.accessible) {
        return Ok(blocked(planned, unreachable_folder(&folder.path), state));
    }
    let Some(profile) = profile else {
        return Ok(blocked(planned, PROFILE_MISSING, state));
    };
    if let Some(reason) = disallowed_type(candidate, profile) {
        return Ok(blocked(planned, reason, state));
    }
    if album.is_none() && !pending {
        return Ok(blocked(planned, NOT_LISTED, state));
    }
    planned.artist_unmonitored = !artist.monitored;
    planned.album_monitored_incomplete =
        album.as_ref().is_some_and(|a| a.monitored && !has_files(a));
    Ok(acting(planned, PlanAction::SearchExisting, state))
}

async fn evaluate(
    choice: &Choice<'_>,
    requested: bool,
    snapshot: &mut Snapshot<'_>,
) -> Result<Evaluated, ClientError> {
    let mut planned = PlannedAlbum {
        musicbrainz_id: choice.musicbrainz_id.to_string(),
        album_name: choice.album_name.to_string(),
        artist_name: choice.artist_name.to_string(),
        artist_mb_id: choice.candidate.and_then(|c| c.artist_mb_id.clone()),
        group_ids: choice.group_ids.clone(),
        action: PlanAction::Blocked,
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
    };
    let Some(candidate) = choice.candidate else {
        let reason = format!(
            "Album choice is required for \"{}\". Select a release or skip it.",
            choice.album_name
        );
        return Ok(blocked(planned, reason, Value::Null));
    };
    let (mbid, name) = match find_owner(candidate, snapshot.downloads).await? {
        Owner::Known { mbid, name } => (mbid, name),
        Owner::Blocked(reason) => return Ok(blocked(planned, reason, Value::Null)),
    };
    planned.artist_mb_id = Some(mbid.clone());
    planned.artist_name = name;
    match snapshot.artist(&mbid).await? {
        Some(artist) => evaluate_existing_artist(planned, candidate, artist, snapshot).await,
        None => evaluate_new_artist(planned, candidate, snapshot).await,
    }
}

fn artists_to_add(open: &[&Evaluated]) -> Vec<PlannedArtist> {
    let mut artists: Vec<PlannedArtist> = Vec::new();
    for entry in open {
        let (Some(options), Some(mbid)) = (&entry.new_artist, &entry.planned.artist_mb_id) else {
            continue;
        };
        if artists.iter().any(|a| &a.artist_mb_id == mbid) {
            continue;
        }
        artists.push(PlannedArtist {
            artist_mb_id: mbid.clone(),
            artist_name: entry.planned.artist_name.clone(),
            root_folder: options.folder.clone(),
            quality_profile: options.quality.clone(),
            metadata_profile: NamedId {
                id: options.metadata.id,
                name: options.metadata.name.clone(),
            },
        });
    }
    artists
}

fn unmonitored_artists(open: &[&Evaluated]) -> Vec<UnmonitoredArtist> {
    let mut artists: Vec<UnmonitoredArtist> = Vec::new();
    for album in open.iter().map(|e| &e.planned) {
        let Some(id) = album.lidarr_artist_id.filter(|_| album.artist_unmonitored) else {
            continue;
        };
        let mbid = album.musicbrainz_id.clone();
        match artists.iter_mut().find(|a| a.lidarr_artist_id == id) {
            Some(artist) => artist.musicbrainz_ids.push(mbid),
            None => artists.push(UnmonitoredArtist {
                lidarr_artist_id: id,
                artist_name: album.artist_name.clone(),
                musicbrainz_ids: vec![mbid],
            }),
        }
    }
    artists
}

fn existing_albums(open: &[&Evaluated]) -> Vec<ExistingAlbum> {
    open.iter()
        .map(|e| &e.planned)
        .filter(|album| album.album_monitored_incomplete)
        .filter_map(|album| {
            Some(ExistingAlbum {
                musicbrainz_id: album.musicbrainz_id.clone(),
                album_name: album.album_name.clone(),
                artist_name: album.artist_name.clone(),
                lidarr_album_id: album.lidarr_album_id?,
            })
        })
        .collect()
}

fn warnings(open: &[&Evaluated], undecided: usize) -> Vec<String> {
    let mut warnings = Vec::new();
    if undecided > 0 {
        warnings.push(format!(
            "{undecided} doubtful match(es) are undecided. Accept or reject them to include them."
        ));
    }
    for album in open.iter().map(|e| &e.planned) {
        if let Some(profile) = &album.metadata_profile
            && profile.source == ProfileSource::Artist
        {
            warnings.push(format!(
                "\"{}\": {} is already in Lidarr, so its own metadata profile \"{}\" applies.",
                album.album_name, album.artist_name, profile.name
            ));
        }
    }
    warnings
}

fn plan_id(settings: &Settings, albums: &[Evaluated]) -> String {
    let mut entries: Vec<String> = albums
        .iter()
        .map(|Evaluated { planned, state, .. }| {
            if planned.already_requested {
                return json!([planned.musicbrainz_id, "requested"]).to_string();
            }
            json!([
                planned.musicbrainz_id,
                planned.group_ids,
                planned.album_name,
                planned.artist_name,
                planned.artist_mb_id,
                planned.action,
                planned.reason,
                state,
            ])
            .to_string()
        })
        .collect();
    entries.sort();
    let plan = json!([
        [
            settings.lidarr_root_folder,
            settings.lidarr_quality_profile,
            settings.lidarr_metadata_profile,
        ],
        entries,
    ]);
    hex::encode(Sha256::digest(plan.to_string()))
}

pub async fn build_summary(
    import: &Import,
    downloads: &dyn Downloads,
    settings: &Settings,
) -> Result<ConfirmSummary, ClientError> {
    let mut snapshot = Snapshot::read(downloads, settings).await?;
    let mut albums = Vec::new();
    for choice in collect_choices(import) {
        let requested = import.requests.iter().any(|r| {
            r.status != AlbumRequestStatus::NeedsApproval
                && r.musicbrainz_id == choice.musicbrainz_id
        });
        albums.push(evaluate(&choice, requested, &mut snapshot).await?);
    }
    let open: Vec<&Evaluated> = albums
        .iter()
        .filter(|e| !e.planned.already_requested)
        .collect();
    let undecided = import
        .matches
        .iter()
        .filter(|m| m.doubtful && m.decision.is_none())
        .count();
    Ok(ConfirmSummary {
        plan_id: plan_id(settings, &albums),
        artists_to_add: artists_to_add(&open),
        unmonitored_artists: unmonitored_artists(&open),
        existing_albums: existing_albums(&open),
        warnings: warnings(&open, undecided),
        matched_count: import.matches.iter().filter(|m| match_counts(m)).count(),
        undecided_count: undecided,
        rejected_count: import.matches.iter().filter(|m| is_rejected(m)).count(),
        skipped_group_count: import.groups.iter().filter(|g| g.skipped).count(),
        albums: albums.into_iter().map(|e| e.planned).collect(),
    })
}
