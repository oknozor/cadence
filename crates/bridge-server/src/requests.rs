use std::collections::HashSet;
use std::slice;
use std::time::{Duration, SystemTime};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bridge_core::lidarr_state::{QueueItem, is_complete, queue_outcome};
use bridge_core::model::{
    AlbumRequest, AlbumRequestStatus, AlbumRequestStep, Approvals, ConfirmRequest, ConfirmSummary,
    Import, LidarrOptionIds, PlanAction, PlannedAlbum, RequestsReply,
};
use serde_json::json;

use crate::BoxFuture;
use crate::app::AppState;
use crate::error::{ApiError, ClientError};
use crate::identity::User;
use crate::imports::{Run, RunGuard, iso_time, load, parse_time};
use crate::lidarr::{Downloads, LidarrAlbum, LidarrArtist, LidarrNewArtist};
use crate::rate_limit::Clock;
use crate::summary::{build_summary, has_files, queue_status};

pub const WAIT_INTERVAL: Duration = Duration::from_secs(5);
pub const WAIT_LIMIT: Duration = Duration::from_secs(10 * 60);
pub const NOT_FOUND_DELAY: Duration = Duration::from_secs(2 * 60);

const FAILED_COMMANDS: [&str; 4] = ["failed", "aborted", "cancelled", "orphaned"];

const SEARCH_UNKNOWN: &str = "It is unknown whether Lidarr received the search. It is not sent again automatically. Check Lidarr, then retry the search.";
const NEEDS_APPROVAL: &str = "Lidarr changed. Confirm again and approve this album.";
const APPROVAL_REQUIRED: &str =
    "Approval is required before this album is requested. Confirm again and approve it.";
const VANISHED: &str = "The download left the Lidarr queue without all files. Check Lidarr.";
const NOT_LISTED: &str =
    "Lidarr does not list this album for the artist. Choose another release or skip it.";
const STILL_PREPARING: &str = "Lidarr is still preparing the artist. Resume later.";
const ADD_UNKNOWN: &str = "The result of adding this artist is unknown. Resume to check again.";
const ALBUM_GONE: &str = "The album disappeared from Lidarr. Resume to check again.";
const NOT_MONITORED: &str = "Lidarr did not monitor the album. Check Lidarr, then retry.";

const PLAN_CHANGED: &str = "The plan changed. Review the new summary and confirm again.";
const BLOCKED: &str = "Some albums are blocked. Resolve or skip them.";
const NOT_REQUESTED: &str = "This album was not requested. Reload the page.";
const NOT_RETRYABLE: &str =
    "A search cannot be repeated while the album is in this state. Reload the page.";

pub trait Journal: Send + Sync {
    fn record<'a>(&'a self, changed: &'a [AlbumRequest]) -> BoxFuture<'a, Result<(), String>>;
}

#[derive(Debug)]
pub enum ConfirmError {
    Api(ApiError),
    Conflict {
        message: String,
        summary: Box<ConfirmSummary>,
    },
}

impl<E: Into<ApiError>> From<E> for ConfirmError {
    fn from(error: E) -> Self {
        Self::Api(error.into())
    }
}

impl IntoResponse for ConfirmError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(error) => error.into_response(),
            Self::Conflict { message, summary } => (
                StatusCode::CONFLICT,
                Json(json!({ "error": message, "summary": summary })),
            )
                .into_response(),
        }
    }
}

fn create_request(
    planned: &PlannedAlbum,
    artist_mbid: &str,
    summary: &ConfirmSummary,
    approvals: &Approvals,
) -> AlbumRequest {
    let approved_artist_id = planned
        .lidarr_artist_id
        .filter(|id| approvals.unmonitored_artists.contains(id));
    let approved_existing = approvals.existing_albums.contains(&planned.musicbrainz_id);
    let add_artist = summary
        .artists_to_add
        .iter()
        .find(|a| a.artist_mb_id == artist_mbid)
        .filter(|_| planned.action == PlanAction::AddArtistAndSearch)
        .map(|artist| LidarrOptionIds {
            root_folder_path: artist.root_folder.path.clone(),
            quality_profile_id: artist.quality_profile.id,
            metadata_profile_id: artist.metadata_profile.id,
        });
    let mut request = AlbumRequest {
        musicbrainz_id: planned.musicbrainz_id.clone(),
        album_name: planned.album_name.clone(),
        artist_name: planned.artist_name.clone(),
        artist_mb_id: artist_mbid.to_string(),
        status: AlbumRequestStatus::Pending,
        step: AlbumRequestStep::Queued,
        add_artist,
        approved_artist_id,
        approved_existing,
        artist_added: false,
        monitor_started: false,
        lidarr_artist_id: planned.lidarr_artist_id,
        lidarr_album_id: planned.lidarr_album_id,
        search_command_id: None,
        search_completed_at: None,
        seen_in_queue: false,
        track_file_count: planned.track_file_count,
        total_track_count: planned.total_track_count,
        message: None,
        read_error: None,
    };
    match planned.action {
        PlanAction::AlreadyDownloaded => {
            request.status = AlbumRequestStatus::Completed;
            request.step = AlbumRequestStep::Done;
        }
        PlanAction::AlreadyOnItsWay => {
            request.status = planned
                .queue_status
                .unwrap_or(AlbumRequestStatus::Downloading);
            request.message = planned.queue_message.clone();
            request.seen_in_queue = true;
            request.step = AlbumRequestStep::Done;
        }
        _ => {
            let unapproved = (planned.artist_unmonitored && approved_artist_id.is_none())
                || (planned.album_monitored_incomplete && !approved_existing);
            if unapproved {
                request.status = AlbumRequestStatus::NeedsApproval;
                request.step = AlbumRequestStep::Done;
                request.message = Some(APPROVAL_REQUIRED.to_string());
            }
        }
    }
    request
}

fn is_resumable(request: &AlbumRequest) -> bool {
    !matches!(
        request.step,
        AlbumRequestStep::Done | AlbumRequestStep::Searching
    )
}

pub fn recover_interrupted(requests: &mut [AlbumRequest]) -> bool {
    let mut changed = false;
    for request in requests
        .iter_mut()
        .filter(|r| r.step == AlbumRequestStep::Searching && r.search_command_id.is_none())
    {
        request.step = AlbumRequestStep::Done;
        request.status = AlbumRequestStatus::SearchUnknown;
        request.message = Some(SEARCH_UNKNOWN.to_string());
        changed = true;
    }
    changed
}

#[derive(Debug, thiserror::Error)]
enum Halt {
    #[error("Progress could not be saved: {0}")]
    Save(String),
    #[error(transparent)]
    Lidarr(#[from] ClientError),
}

impl Halt {
    fn is_fatal(&self) -> bool {
        matches!(
            self,
            Self::Save(_) | Self::Lidarr(ClientError::Unauthorized)
        )
    }
}

fn is_refusal(error: &ClientError) -> bool {
    matches!(error, ClientError::NotApplied(_) | ClientError::NotFound)
}

fn count_files(request: &mut AlbumRequest, album: &LidarrAlbum) {
    let stats = album.statistics.as_ref();
    request.track_file_count = stats.map(|s| s.track_file_count);
    request.total_track_count = stats.map(|s| s.total_track_count);
}

fn wait_for_lidarr(request: &mut AlbumRequest) {
    request.status = AlbumRequestStatus::WaitingForLidarr;
    request.step = AlbumRequestStep::WaitingForArtist;
}

struct Runner<'a> {
    downloads: &'a dyn Downloads,
    clock: &'a dyn Clock,
    journal: &'a dyn Journal,
    requests: Vec<AlbumRequest>,
    unknown_adds: HashSet<String>,
}

impl Runner<'_> {
    async fn commit(&self, index: usize) -> Result<(), Halt> {
        self.journal
            .record(slice::from_ref(&self.requests[index]))
            .await
            .map_err(Halt::Save)
    }

    async fn update(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut AlbumRequest),
    ) -> Result<(), Halt> {
        change(&mut self.requests[index]);
        self.commit(index).await
    }

    async fn note(&mut self, index: usize, message: impl Into<String>) -> Result<(), Halt> {
        let message = message.into();
        self.update(index, |r| r.message = Some(message)).await
    }

    async fn finish(
        &mut self,
        index: usize,
        status: AlbumRequestStatus,
        message: Option<String>,
    ) -> Result<(), Halt> {
        self.update(index, |r| {
            r.status = status;
            r.message = message;
            r.step = AlbumRequestStep::Done;
        })
        .await
    }

    async fn commit_before_write(
        &mut self,
        index: usize,
        step: AlbumRequestStep,
        status: AlbumRequestStatus,
        change: impl FnOnce(&mut AlbumRequest),
    ) -> Result<AlbumRequest, Halt> {
        let previous = self.requests[index].clone();
        let request = &mut self.requests[index];
        request.step = step;
        request.status = status;
        request.message = None;
        change(request);
        if let Err(error) = self.commit(index).await {
            self.requests[index] = previous;
            return Err(error);
        }
        Ok(previous)
    }

    fn added_here(&self, artist_mbid: &str) -> bool {
        self.requests
            .iter()
            .any(|r| r.artist_mb_id == artist_mbid && r.artist_added)
    }

    async fn record_artist(&mut self, index: usize, artist_id: i64) -> Result<(), Halt> {
        self.update(index, |r| {
            r.artist_added = true;
            r.lidarr_artist_id = Some(artist_id);
            r.message = None;
            wait_for_lidarr(r);
        })
        .await
    }

    async fn add_artist(
        &mut self,
        index: usize,
        options: LidarrOptionIds,
    ) -> Result<Option<LidarrArtist>, Halt> {
        let previous = self
            .commit_before_write(
                index,
                AlbumRequestStep::AddingArtist,
                AlbumRequestStatus::AddingArtist,
                |_| {},
            )
            .await?;
        let mbid = previous.artist_mb_id.clone();
        let new = LidarrNewArtist {
            foreign_artist_id: mbid.clone(),
            artist_name: previous.artist_name.clone(),
            root_folder_path: options.root_folder_path,
            quality_profile_id: options.quality_profile_id,
            metadata_profile_id: options.metadata_profile_id,
        };
        let artist = match self.downloads.add_artist(&new).await {
            Ok(artist) => artist,
            Err(ClientError::Unauthorized) => {
                self.requests[index] = previous;
                return Err(ClientError::Unauthorized.into());
            }
            Err(error) if is_refusal(&error) => {
                self.finish(index, AlbumRequestStatus::Failed, Some(error.to_string()))
                    .await?;
                return Ok(None);
            }
            Err(error) => {
                self.unknown_adds.insert(mbid.clone());
                match self.downloads.get_artist_by_mb_id(&mbid).await? {
                    Some(artist) => artist,
                    None => {
                        self.note(index, format!("{error} Resume to check again."))
                            .await?;
                        return Ok(None);
                    }
                }
            }
        };
        self.unknown_adds.remove(&mbid);
        self.record_artist(index, artist.id).await?;
        Ok(Some(artist))
    }

    async fn find_album(&self, artist_id: i64, mbid: &str) -> Result<Option<LidarrAlbum>, Halt> {
        let albums = self.downloads.get_albums_by_artist(artist_id).await?;
        Ok(albums.into_iter().find(|a| a.foreign_album_id == mbid))
    }

    async fn ready_artist(&self, artist_id: i64, mbid: &str) -> Result<(LidarrArtist, bool), Halt> {
        let artist = self.downloads.get_artist(artist_id).await?;
        let listed =
            artist.add_options.is_none() && self.find_album(artist_id, mbid).await?.is_some();
        Ok((artist, listed))
    }

    async fn wait_for_album(
        &mut self,
        index: usize,
        artist_id: i64,
    ) -> Result<Option<LidarrArtist>, Halt> {
        let mbid = self.requests[index].musicbrainz_id.clone();
        let is_new = self.added_here(&self.requests[index].artist_mb_id);
        let deadline = self.clock.now().saturating_add(WAIT_LIMIT);
        let attempts = WAIT_LIMIT.as_secs() / WAIT_INTERVAL.as_secs();
        let mut attempt = 0;
        loop {
            let problem = match self.ready_artist(artist_id, &mbid).await {
                Ok((artist, true)) => return Ok(Some(artist)),
                Ok((artist, false)) if artist.add_options.is_none() && !is_new => {
                    self.finish(
                        index,
                        AlbumRequestStatus::Failed,
                        Some(NOT_LISTED.to_string()),
                    )
                    .await?;
                    return Ok(None);
                }
                Ok(_) => None,
                Err(error) if error.is_fatal() => return Err(error),
                Err(error) => Some(error.to_string()),
            };
            if attempt >= attempts || self.clock.now() >= deadline {
                let message = problem.unwrap_or_else(|| STILL_PREPARING.to_string());
                self.update(index, |r| {
                    wait_for_lidarr(r);
                    r.message = Some(message);
                })
                .await?;
                return Ok(None);
            }
            if attempt == 0 {
                self.update(index, |r| {
                    r.status = AlbumRequestStatus::WaitingForLidarr;
                    if r.step == AlbumRequestStep::Queued {
                        r.step = AlbumRequestStep::WaitingForArtist;
                    }
                    r.message = None;
                })
                .await?;
            }
            attempt += 1;
            self.clock.sleep(WAIT_INTERVAL).await;
        }
    }

    async fn monitor_album(&mut self, index: usize, album_id: i64) -> Result<bool, Halt> {
        let previous = self
            .commit_before_write(
                index,
                AlbumRequestStep::Monitoring,
                AlbumRequestStatus::Pending,
                |r| r.monitor_started = true,
            )
            .await?;
        let failure = match self.downloads.set_album_monitored(&[album_id], true).await {
            Ok(()) => None,
            Err(ClientError::Unauthorized) => {
                self.requests[index] = previous;
                return Err(ClientError::Unauthorized.into());
            }
            Err(error) if is_refusal(&error) => {
                self.requests[index].monitor_started = previous.monitor_started;
                self.finish(index, AlbumRequestStatus::Failed, Some(error.to_string()))
                    .await?;
                return Ok(false);
            }
            Err(error) => Some(error),
        };
        if self.downloads.get_album(album_id).await?.monitored {
            self.update(index, |r| r.step = AlbumRequestStep::ReadyToSearch)
                .await?;
            return Ok(true);
        }
        match failure {
            Some(error) => {
                self.note(index, format!("{error} Resume to try again."))
                    .await?
            }
            None => {
                let message = Some(NOT_MONITORED.to_string());
                self.finish(index, AlbumRequestStatus::Failed, message)
                    .await?
            }
        }
        Ok(false)
    }

    async fn search_album(&mut self, index: usize, album_id: i64) -> Result<(), Halt> {
        let previous = self
            .commit_before_write(
                index,
                AlbumRequestStep::Searching,
                AlbumRequestStatus::Searching,
                |_| {},
            )
            .await?;
        match self.downloads.search_albums(&[album_id]).await {
            Ok(command) => {
                self.requests[index].search_command_id = Some(command.id);
                self.finish(index, AlbumRequestStatus::Searching, None)
                    .await
            }
            Err(ClientError::Unauthorized) => {
                self.requests[index] = previous;
                Err(ClientError::Unauthorized.into())
            }
            Err(error) if is_refusal(&error) => {
                self.finish(index, AlbumRequestStatus::Failed, Some(error.to_string()))
                    .await
            }
            Err(error) => {
                let message = Some(format!("{error} {SEARCH_UNKNOWN}"));
                self.finish(index, AlbumRequestStatus::SearchUnknown, message)
                    .await
            }
        }
    }

    async fn resolve_artist(&mut self, index: usize) -> Result<Option<LidarrArtist>, Halt> {
        let request = self.requests[index].clone();
        let found = self
            .downloads
            .get_artist_by_mb_id(&request.artist_mb_id)
            .await?;
        if let Some(artist) = found {
            if request.step == AlbumRequestStep::AddingArtist {
                self.record_artist(index, artist.id).await?;
            }
            return Ok(Some(artist));
        }
        let Some(options) = request.add_artist else {
            let message = Some(NEEDS_APPROVAL.to_string());
            self.finish(index, AlbumRequestStatus::NeedsApproval, message)
                .await?;
            return Ok(None);
        };
        if self.unknown_adds.contains(&request.artist_mb_id) {
            self.note(index, ADD_UNKNOWN).await?;
            return Ok(None);
        }
        self.add_artist(index, options).await
    }

    async fn process(&mut self, index: usize) -> Result<(), Halt> {
        let Some(artist) = self.resolve_artist(index).await? else {
            return Ok(());
        };
        self.requests[index].lidarr_artist_id = Some(artist.id);
        let Some(ready) = self.wait_for_album(index, artist.id).await? else {
            return Ok(());
        };
        let queue = self.downloads.get_queue().await?;
        let mbid = self.requests[index].musicbrainz_id.clone();
        let Some(album) = self.find_album(ready.id, &mbid).await? else {
            return self.note(index, ALBUM_GONE).await;
        };
        let request = &mut self.requests[index];
        request.lidarr_album_id = Some(album.id);
        count_files(request, &album);
        if is_complete(album.statistics.as_ref()) {
            return self
                .finish(index, AlbumRequestStatus::Completed, None)
                .await;
        }
        if let Some(outcome) = queue_outcome(&queue, album.id) {
            let (status, message) = queue_status(outcome);
            self.requests[index].seen_in_queue = true;
            return self.finish(index, status, message).await;
        }

        let request = &self.requests[index];
        let own_artist = request.add_artist.is_some() && self.added_here(&request.artist_mb_id);
        let artist_refused =
            !ready.monitored && !own_artist && request.approved_artist_id != Some(ready.id);
        let album_refused = album.monitored
            && !has_files(&album)
            && !request.monitor_started
            && !request.approved_existing;
        if artist_refused || album_refused {
            let message = Some(NEEDS_APPROVAL.to_string());
            return self
                .finish(index, AlbumRequestStatus::NeedsApproval, message)
                .await;
        }

        if !album.monitored && !self.monitor_album(index, album.id).await? {
            return Ok(());
        }
        self.search_album(index, album.id).await
    }

    async fn attempt(&mut self, index: usize) -> Result<(), Halt> {
        self.requests[index].message = None;
        match self.process(index).await {
            Err(error) if !error.is_fatal() => self.note(index, error.to_string()).await,
            result => result,
        }
    }

    async fn stop(&mut self, targets: &[usize], error: Halt) -> String {
        let reason = format!("Stopped: {error}");
        let mut unfinished = Vec::new();
        for &index in targets {
            let request = &mut self.requests[index];
            if is_resumable(request) {
                request.message = Some(reason.clone());
                unfinished.push(request.clone());
            }
        }
        if matches!(error, Halt::Save(_)) || unfinished.is_empty() {
            return reason;
        }
        match self.journal.record(&unfinished).await {
            Ok(()) => reason,
            Err(cause) => format!("{reason} {}", Halt::Save(cause)),
        }
    }
}

pub async fn run_requests(
    downloads: &dyn Downloads,
    clock: &dyn Clock,
    journal: &dyn Journal,
    requests: Vec<AlbumRequest>,
    ids: &[String],
) -> Option<String> {
    let targets: Vec<usize> = requests
        .iter()
        .enumerate()
        .filter(|(_, r)| ids.contains(&r.musicbrainz_id) && is_resumable(r))
        .map(|(index, _)| index)
        .collect();
    let mut runner = Runner {
        downloads,
        clock,
        journal,
        requests,
        unknown_adds: HashSet::new(),
    };
    for &index in &targets {
        if let Err(error) = runner.attempt(index).await {
            return Some(runner.stop(&targets, error).await);
        }
    }
    None
}

struct StoreJournal {
    state: AppState,
    user: User,
    import_id: String,
}

impl StoreJournal {
    async fn write(&self, changed: &[AlbumRequest]) -> Result<(), ApiError> {
        let _user = self.state.store.user_lock(&self.user.uid).await;
        let mut import = load(&self.state, &self.user, &self.import_id)?;
        for request in changed {
            let saved = import
                .requests
                .iter_mut()
                .find(|r| r.musicbrainz_id == request.musicbrainz_id)
                .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, NOT_REQUESTED))?;
            *saved = request.clone();
        }
        save(&self.state, &self.user, &mut import)
    }
}

impl Journal for StoreJournal {
    fn record<'a>(&'a self, changed: &'a [AlbumRequest]) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.write(changed).await.map_err(|error| error.message) })
    }
}

fn save(state: &AppState, user: &User, import: &mut Import) -> Result<(), ApiError> {
    import.revision =
        state
            .store
            .save_import(&user.uid, &import.id, import, Some(import.revision))?;
    Ok(())
}

async fn run_in_background(journal: StoreJournal, ids: Vec<String>, guard: RunGuard) {
    let _guard = guard;
    let state = &journal.state;
    let _lidarr = state.store.lidarr_lock().await;
    let loaded = {
        let _user = state.store.user_lock(&journal.user.uid).await;
        load(state, &journal.user, &journal.import_id)
    };
    let error = match loaded {
        Ok(import) => {
            run_requests(
                state.downloads.as_ref(),
                state.clock.as_ref(),
                &journal,
                import.requests,
                &ids,
            )
            .await
        }
        Err(error) => Some(format!("Stopped: {}", error.message)),
    };
    if let Some(error) = &error {
        tracing::warn!(%error, "request run stopped");
    }
    state
        .activity
        .set_run_error(&journal.user.uid, &journal.import_id, error);
}

fn reply(state: &AppState, user: &User, import: Import) -> RequestsReply {
    RequestsReply {
        running: state.activity.running(&user.uid, &import.id) == Some(Run::Requests),
        run_error: state.activity.run_error(&user.uid, &import.id),
        revision: import.revision,
        requests: import.requests,
    }
}

fn launch(
    state: &AppState,
    user: &User,
    mut import: Import,
    ids: Vec<String>,
    guard: RunGuard,
) -> Result<RequestsReply, ApiError> {
    save(state, user, &mut import)?;
    state.activity.set_run_error(&user.uid, &import.id, None);
    let journal = StoreJournal {
        state: state.clone(),
        user: user.clone(),
        import_id: import.id.clone(),
    };
    let accepted = reply(state, user, import);
    tokio::spawn(run_in_background(journal, ids, guard));
    Ok(accepted)
}

fn load_recovered(state: &AppState, user: &User, import_id: &str) -> Result<Import, ApiError> {
    let mut import = load(state, user, import_id)?;
    recover_interrupted(&mut import.requests);
    Ok(import)
}

pub async fn confirm_summary(
    state: &AppState,
    user: &User,
    import_id: &str,
) -> Result<ConfirmSummary, ApiError> {
    let mut import = load(state, user, import_id)?;
    if state.activity.running(&user.uid, import_id).is_none() {
        recover_interrupted(&mut import.requests);
    }
    Ok(build_summary(&import, state.downloads.as_ref(), &state.settings).await?)
}

pub async fn confirm(
    state: &AppState,
    user: &User,
    import_id: &str,
    request: ConfirmRequest,
) -> Result<RequestsReply, ConfirmError> {
    let _user = state.store.user_lock(&user.uid).await;
    let guard = state.activity.begin(&user.uid, import_id, Run::Requests)?;
    let mut import = load_recovered(state, user, import_id)?;
    let summary = build_summary(&import, state.downloads.as_ref(), &state.settings).await?;
    let conflict = |message: String, summary: ConfirmSummary| ConfirmError::Conflict {
        message,
        summary: Box::new(summary),
    };
    if summary.plan_id != request.plan_id {
        return Err(conflict(PLAN_CHANGED.to_string(), summary));
    }
    let open = || summary.albums.iter().filter(|a| !a.already_requested);
    let reasons: Vec<String> = open()
        .filter(|a| a.action == PlanAction::Blocked)
        .map(|a| {
            let reason = a.reason.as_deref().unwrap_or_default();
            format!("{}: {reason}", a.album_name)
        })
        .collect();
    if !reasons.is_empty() {
        let message = format!("{BLOCKED} {}", reasons.join("; "));
        return Err(conflict(message, summary));
    }
    let created: Vec<AlbumRequest> = open()
        .filter_map(|a| {
            let artist = a.artist_mb_id.as_deref()?;
            Some(create_request(a, artist, &summary, &request.approvals))
        })
        .collect();
    let ids: Vec<String> = created.iter().map(|r| r.musicbrainz_id.clone()).collect();
    import.requests.retain(|r| !ids.contains(&r.musicbrainz_id));
    import.requests.extend(created);
    Ok(launch(state, user, import, ids, guard)?)
}

pub async fn resume(
    state: &AppState,
    user: &User,
    import_id: &str,
) -> Result<RequestsReply, ApiError> {
    let _user = state.store.user_lock(&user.uid).await;
    let guard = state.activity.begin(&user.uid, import_id, Run::Requests)?;
    let import = load_recovered(state, user, import_id)?;
    let ids = import
        .requests
        .iter()
        .filter(|r| is_resumable(r))
        .map(|r| r.musicbrainz_id.clone())
        .collect();
    launch(state, user, import, ids, guard)
}

pub async fn retry_search(
    state: &AppState,
    user: &User,
    import_id: &str,
    mbid: &str,
) -> Result<RequestsReply, ApiError> {
    let _user = state.store.user_lock(&user.uid).await;
    let guard = state.activity.begin(&user.uid, import_id, Run::Requests)?;
    let mut import = load_recovered(state, user, import_id)?;
    let request = import
        .requests
        .iter_mut()
        .find(|r| r.musicbrainz_id == mbid)
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, NOT_REQUESTED))?;
    let retryable = matches!(
        request.status,
        AlbumRequestStatus::NotFound
            | AlbumRequestStatus::Failed
            | AlbumRequestStatus::SearchUnknown
    );
    if request.step != AlbumRequestStep::Done || !retryable {
        return Err(ApiError::new(StatusCode::CONFLICT, NOT_RETRYABLE));
    }
    request.status = AlbumRequestStatus::Pending;
    request.step = AlbumRequestStep::Queued;
    request.search_command_id = None;
    request.search_completed_at = None;
    request.seen_in_queue = false;
    request.message = None;
    request.read_error = None;
    launch(state, user, import, vec![mbid.to_string()], guard)
}

fn is_polled(request: &AlbumRequest) -> bool {
    request.step == AlbumRequestStep::Done
        && request.lidarr_album_id.is_some()
        && !matches!(
            request.status,
            AlbumRequestStatus::Completed | AlbumRequestStatus::NeedsApproval
        )
}

async fn observe(
    downloads: &dyn Downloads,
    clock: &dyn Clock,
    request: &mut AlbumRequest,
    album_id: i64,
    queue: &[QueueItem],
) -> Result<(), ClientError> {
    let album = downloads.get_album(album_id).await?;
    if is_complete(album.statistics.as_ref()) {
        count_files(request, &album);
        request.status = AlbumRequestStatus::Completed;
        request.message = None;
        return Ok(());
    }
    if let Some(outcome) = queue_outcome(queue, album.id) {
        count_files(request, &album);
        (request.status, request.message) = queue_status(outcome);
        request.seen_in_queue = true;
        return Ok(());
    }
    if request.seen_in_queue {
        count_files(request, &album);
        request.status = AlbumRequestStatus::NeedsAttention;
        request.message = Some(VANISHED.to_string());
        return Ok(());
    }
    let settled = matches!(
        request.status,
        AlbumRequestStatus::SearchUnknown
            | AlbumRequestStatus::NotFound
            | AlbumRequestStatus::Failed
    );
    let Some(command_id) = request.search_command_id.filter(|_| !settled) else {
        count_files(request, &album);
        return Ok(());
    };
    let command = downloads.get_command(command_id).await?;
    count_files(request, &album);
    match command.status.as_str() {
        "queued" | "started" => request.status = AlbumRequestStatus::Searching,
        status if FAILED_COMMANDS.contains(&status) => {
            request.status = AlbumRequestStatus::Failed;
            request.message = Some(format!("The Lidarr search {status}. Retry the search."));
        }
        "completed" => {
            let completed: SystemTime = command
                .ended
                .as_deref()
                .and_then(parse_time)
                .or_else(|| request.search_completed_at.as_deref().and_then(parse_time))
                .unwrap_or_else(|| clock.time());
            let expired = clock
                .time()
                .duration_since(completed)
                .is_ok_and(|age| age >= NOT_FOUND_DELAY);
            request.search_completed_at = Some(iso_time(completed));
            request.status = if expired {
                AlbumRequestStatus::NotFound
            } else {
                AlbumRequestStatus::Searching
            };
        }
        _ => {}
    }
    Ok(())
}

async fn poll(state: &AppState, targets: &[AlbumRequest]) -> Vec<AlbumRequest> {
    let downloads = state.downloads.as_ref();
    let queue = downloads.get_queue().await;
    let mut polled = Vec::with_capacity(targets.len());
    for target in targets {
        let mut request = target.clone();
        let result = match (&queue, target.lidarr_album_id) {
            (Err(error), _) => Err(error.clone()),
            (Ok(queue), Some(album_id)) => {
                observe(
                    downloads,
                    state.clock.as_ref(),
                    &mut request,
                    album_id,
                    queue,
                )
                .await
            }
            (Ok(_), None) => Ok(()),
        };
        match result {
            Ok(()) => request.read_error = None,
            Err(error) => {
                request = target.clone();
                request.read_error = Some(error.to_string());
            }
        }
        polled.push(request);
    }
    polled
}

pub async fn statuses(
    state: &AppState,
    user: &User,
    import_id: &str,
) -> Result<RequestsReply, ApiError> {
    let targets: Vec<AlbumRequest> = {
        let _user = state.store.user_lock(&user.uid).await;
        let mut import = load(state, user, import_id)?;
        if state.activity.running(&user.uid, import_id).is_none()
            && recover_interrupted(&mut import.requests)
        {
            save(state, user, &mut import)?;
        }
        import.requests.into_iter().filter(is_polled).collect()
    };
    let polled = if targets.is_empty() {
        Vec::new()
    } else {
        poll(state, &targets).await
    };
    let _user = state.store.user_lock(&user.uid).await;
    let mut import = load(state, user, import_id)?;
    let mut changed = false;
    for (before, after) in targets.iter().zip(polled) {
        if *before == after {
            continue;
        }
        if let Some(saved) = import.requests.iter_mut().find(|r| *r == before) {
            *saved = after;
            changed = true;
        }
    }
    if changed && state.activity.running(&user.uid, import_id) != Some(Run::Sync) {
        save(state, user, &mut import)?;
    }
    Ok(reply(state, user, import))
}
