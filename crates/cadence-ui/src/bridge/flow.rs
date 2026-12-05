use cadence_core::{
    model::bridge::{
        AlbumGroup, AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Approvals, ConfirmSummary,
        LidarrOptionSelection, PlanAction, PlannedAlbum, ProfileSource, SyncApproval,
        SyncApprovals, SyncPreview,
    },
    services::bridge_client::BridgeError,
};

use super::logic::{GroupState, group_state};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OptionChoice {
    pub root_folder: Option<i64>,
    pub quality: Option<i64>,
    pub metadata: Option<i64>,
}

impl OptionChoice {
    pub fn saved(saved: Option<LidarrOptionSelection>) -> Self {
        Self {
            root_folder: saved.map(|options| options.root_folder_id),
            quality: saved.map(|options| options.quality_profile_id),
            metadata: saved.map(|options| options.metadata_profile_id),
        }
    }

    pub fn selection(self) -> Option<LidarrOptionSelection> {
        Some(LidarrOptionSelection {
            root_folder_id: self.root_folder?,
            quality_profile_id: self.quality?,
            metadata_profile_id: self.metadata?,
        })
    }
}

pub fn refused(error: &BridgeError) -> bool {
    matches!(error.status, Some(400 | 401 | 403 | 409))
}

pub fn open_groups(groups: &[AlbumGroup]) -> Vec<String> {
    groups
        .iter()
        .filter(|group| group_state(group) == GroupState::Open)
        .map(|group| group.spotify_album_id.clone())
        .collect()
}

pub fn offers_sync(groups: &[AlbumGroup]) -> bool {
    groups
        .iter()
        .all(|group| group_state(group) == GroupState::Skipped)
}

pub fn blocked_albums(summary: &ConfirmSummary) -> Vec<&PlannedAlbum> {
    summary
        .albums
        .iter()
        .filter(|album| !album.already_requested && album.action == PlanAction::Blocked)
        .collect()
}

pub fn groups_to_skip(albums: &[&PlannedAlbum]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in albums.iter().flat_map(|album| &album.group_ids) {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

pub fn profile_may_help(summary: &ConfirmSummary) -> bool {
    blocked_albums(summary).iter().any(|album| {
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

pub fn nothing_to_request(summary: &ConfirmSummary) -> bool {
    summary.albums.iter().all(|album| album.already_requested)
}

fn will_search(album: &PlannedAlbum, ticks: &Approvals) -> bool {
    let artist_approved = !album.artist_unmonitored
        || album
            .lidarr_artist_id
            .is_some_and(|id| ticks.unmonitored_artists.contains(&id));
    let album_approved =
        !album.album_monitored_incomplete || ticks.existing_albums.contains(&album.musicbrainz_id);
    !album.already_requested
        && matches!(
            album.action,
            PlanAction::SearchExisting | PlanAction::AddArtistAndSearch
        )
        && artist_approved
        && album_approved
}

pub fn search_count(summary: &ConfirmSummary, ticks: &Approvals) -> usize {
    summary
        .albums
        .iter()
        .filter(|album| will_search(album, ticks))
        .count()
}

pub fn can_confirm(
    summary: &ConfirmSummary,
    choice: OptionChoice,
    summary_options: Option<LidarrOptionSelection>,
) -> bool {
    blocked_albums(summary).is_empty()
        && !nothing_to_request(summary)
        && choice.selection() == summary_options
}

pub fn toggle<T: PartialEq>(ticks: &mut Vec<T>, value: T, on: bool) {
    ticks.retain(|tick| *tick != value);
    if on {
        ticks.push(value);
    }
}

pub fn plan_action_label(action: PlanAction) -> &'static str {
    match action {
        PlanAction::AlreadyComplete => "Already complete in Lidarr. Nothing is searched.",
        PlanAction::AlreadyDownloading => {
            "Already downloading in Lidarr. Nothing is searched again."
        }
        PlanAction::SearchExisting => "Lidarr searches for this album.",
        PlanAction::AddArtistAndSearch => {
            "The artist is added to Lidarr, then Lidarr searches for this album."
        }
        PlanAction::Blocked => "Blocked. Resolve the reason or skip this album.",
    }
}

pub fn file_count_text(files: Option<u32>, total: Option<u32>) -> Option<String> {
    Some(format!("{} of {} files exist", files?, total?))
}

pub fn needs_polling(requests: &[AlbumRequest], requesting: bool) -> bool {
    use AlbumRequestStatus::*;
    requesting
        || requests.iter().any(|request| {
            request.step != AlbumRequestStep::Done
                || !matches!(
                    request.status,
                    Completed | NotFound | Failed | SearchUnknown | NeedsApproval | NeedsAttention
                )
        })
}

pub fn can_resume(requests: &[AlbumRequest], requesting: bool) -> bool {
    !requesting
        && requests.iter().any(|request| {
            !matches!(
                request.step,
                AlbumRequestStep::Done | AlbumRequestStep::Searching
            )
        })
}

pub fn can_retry(request: &AlbumRequest) -> bool {
    use AlbumRequestStatus::*;
    request.step == AlbumRequestStep::Done
        && matches!(request.status, NotFound | Failed | SearchUnknown)
}

pub fn retry_warning(request: &AlbumRequest) -> Option<String> {
    (request.status == AlbumRequestStatus::SearchUnknown).then(|| {
        format!(
            "It is unknown whether Lidarr already started a search for \"{}\". Retrying can start a second search. Retry anyway?",
            request.album_name
        )
    })
}

pub fn request_status_label(status: AlbumRequestStatus) -> &'static str {
    use AlbumRequestStatus::*;
    match status {
        Pending => "Waiting to start",
        AddingArtist => "Adding the artist to Lidarr",
        WaitingForLidarr => "Waiting for Lidarr",
        Searching => "Lidarr is searching",
        SearchUnknown => "Unknown whether the search started",
        Downloading => "Downloading",
        Importing => "Importing the files",
        NeedsAttention => "Needs attention in Lidarr",
        Completed => "Complete",
        NotFound => "Not found by the search",
        Failed => "Failed",
        NeedsApproval => "Needs your approval",
    }
}

pub fn request_step_label(step: AlbumRequestStep) -> &'static str {
    use AlbumRequestStep::*;
    match step {
        Queued => "Queued",
        AddingArtist => "Adding the artist",
        WaitingForArtist => "Waiting for the artist",
        Monitoring => "Turning on monitoring",
        ReadyToSearch => "Ready to search",
        Searching => "Searching",
        Done => "Done",
    }
}

pub fn approval_flag(ticks: &mut SyncApprovals, approval: SyncApproval) -> &mut bool {
    match approval {
        SyncApproval::Recreate => &mut ticks.recreate,
        SyncApproval::Shrink => &mut ticks.shrink,
        SyncApproval::RemoveManual => &mut ticks.remove_manual,
        SyncApproval::CreateAnyway => &mut ticks.create_anyway,
    }
}

pub fn can_sync(preview: &SyncPreview, mut ticks: SyncApprovals) -> bool {
    preview.blocked.is_none()
        && preview
            .required_approvals
            .iter()
            .all(|approval| *approval_flag(&mut ticks, *approval))
}

pub fn approval_label(approval: SyncApproval) -> &'static str {
    match approval {
        SyncApproval::Recreate => {
            "Create a new playlist, because the playlist made earlier no longer exists in Navidrome"
        }
        SyncApproval::Shrink => "Allow the playlist to become shorter",
        SyncApproval::RemoveManual => "Allow songs that were added outside this app to be removed",
        SyncApproval::CreateAnyway => {
            "Create the playlist even though an earlier creation is not confirmed"
        }
    }
}

pub fn after_refused_sync(error: BridgeError) -> (Option<SyncPreview>, BridgeError) {
    let fresh: Option<SyncPreview> = error.conflict("preview");
    let advice = if fresh.is_some() {
        "The preview was updated. Review it and sync again."
    } else {
        "Preview again before you sync."
    };
    let message = format!("{} {advice}", error.message);
    (fresh, BridgeError { message, ..error })
}

#[cfg(test)]
mod tests {
    use cadence_core::model::bridge::SyncMode;

    use super::*;

    fn album(action: PlanAction) -> PlannedAlbum {
        PlannedAlbum {
            musicbrainz_id: "r1".to_string(),
            album_name: "Album".to_string(),
            artist_name: "Artist".to_string(),
            artist_mb_id: None,
            group_ids: vec!["g1".to_string()],
            action,
            reason: None,
            already_requested: false,
            lidarr_artist_id: Some(7),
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

    fn request(status: AlbumRequestStatus, step: AlbumRequestStep) -> AlbumRequest {
        AlbumRequest {
            musicbrainz_id: "r1".to_string(),
            album_name: "Album".to_string(),
            artist_name: "Artist".to_string(),
            artist_mb_id: "a1".to_string(),
            status,
            step,
            add_artist: None,
            approved_artist_id: None,
            approved_existing: false,
            artist_added: false,
            monitor_started: false,
            lidarr_artist_id: None,
            lidarr_album_id: None,
            search_command_id: None,
            search_completed_at: None,
            seen_in_queue: false,
            track_file_count: None,
            total_track_count: None,
            message: None,
            read_error: None,
        }
    }

    fn summary(albums: Vec<PlannedAlbum>) -> ConfirmSummary {
        ConfirmSummary {
            plan_id: "plan".to_string(),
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

    fn preview() -> SyncPreview {
        SyncPreview {
            preview_id: "v".to_string(),
            mode: SyncMode::Update,
            playlist_id: None,
            playlist_name: "Mix".to_string(),
            to_add: Vec::new(),
            to_remove: Vec::new(),
            to_keep: Vec::new(),
            add_count: 0,
            remove_count: 0,
            keep_count: 0,
            shrink_count: 0,
            order_changed: false,
            manual_removals: Vec::new(),
            missing_tracks: Vec::new(),
            undecided_tracks: Vec::new(),
            required_approvals: vec![SyncApproval::Shrink],
            blocked: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn continues_past_review_by_the_state_of_the_albums() {
        let group = |id: &str, skipped, selected: Option<&str>| AlbumGroup {
            spotify_album_id: id.to_string(),
            album_name: "Album".to_string(),
            artist_name: "Artist".to_string(),
            tracks: Vec::new(),
            candidates: Vec::new(),
            selected_candidate_id: selected.map(str::to_string),
            skipped,
            last_search: None,
        };
        let groups = [
            group("a", false, None),
            group("b", false, Some("r1")),
            group("c", true, None),
        ];
        assert_eq!(open_groups(&groups), ["a"]);
        assert!(!offers_sync(&groups));
        assert!(offers_sync(&groups[2..]));
        assert!(offers_sync(&[]));
    }

    #[test]
    fn searches_only_what_is_approved() {
        let mut waiting = album(PlanAction::SearchExisting);
        waiting.artist_unmonitored = true;
        waiting.album_monitored_incomplete = true;
        let plan = summary(vec![waiting, album(PlanAction::AlreadyComplete)]);
        let mut ticks = Approvals::default();
        toggle(&mut ticks.unmonitored_artists, 7, true);
        assert_eq!(search_count(&plan, &ticks), 0);
        toggle(&mut ticks.existing_albums, "r1".to_string(), true);
        assert_eq!(search_count(&plan, &ticks), 1);
        toggle(&mut ticks.unmonitored_artists, 7, false);
        assert_eq!(search_count(&plan, &ticks), 0);
    }

    #[test]
    fn confirms_only_a_current_unblocked_plan() {
        let choice = OptionChoice {
            root_folder: Some(1),
            quality: Some(2),
            metadata: Some(3),
        };
        let saved = choice.selection();
        assert_eq!(OptionChoice::saved(saved), choice);
        let plan = summary(vec![album(PlanAction::SearchExisting)]);
        assert!(can_confirm(&plan, choice, saved));
        let changed = OptionChoice {
            metadata: Some(4),
            ..choice
        };
        assert!(!can_confirm(&plan, changed, saved));
        let blocked = summary(vec![album(PlanAction::Blocked), album(PlanAction::Blocked)]);
        assert!(!can_confirm(&blocked, choice, saved));
        assert_eq!(groups_to_skip(&blocked_albums(&blocked)), ["g1"]);
        assert!(!can_confirm(&summary(Vec::new()), choice, saved));
    }

    #[test]
    fn polls_resumes_and_retries_by_step_and_status() {
        use AlbumRequestStatus::*;
        let done = [request(NotFound, AlbumRequestStep::Done)];
        assert!(!needs_polling(&done, false));
        assert!(needs_polling(&done, true));
        assert!(!can_resume(&done, false));
        assert!(can_retry(&done[0]));
        assert_eq!(retry_warning(&done[0]), None);
        let queued = [request(Pending, AlbumRequestStep::Queued)];
        assert!(needs_polling(&queued, false));
        assert!(can_resume(&queued, false));
        assert!(!can_resume(&queued, true));
        assert!(!can_retry(&queued[0]));
        let unknown = request(SearchUnknown, AlbumRequestStep::Done);
        assert!(retry_warning(&unknown).is_some());
    }

    #[test]
    fn syncs_only_with_every_approval_and_no_block() {
        let mut ticks = SyncApprovals::default();
        let mut shown = preview();
        assert!(!can_sync(&shown, ticks));
        *approval_flag(&mut ticks, SyncApproval::Shrink) = true;
        assert!(can_sync(&shown, ticks));
        shown.blocked = Some("Nothing to sync".to_string());
        assert!(!can_sync(&shown, ticks));
    }

    #[test]
    fn asks_for_a_new_preview_when_none_comes_back() {
        let (fresh, error) = after_refused_sync(BridgeError {
            status: Some(409),
            message: "Busy with another playlist.".to_string(),
            body: None,
        });
        assert_eq!(fresh, None);
        assert!(refused(&error));
        assert_eq!(
            error.message,
            "Busy with another playlist. Preview again before you sync."
        );
    }
}
