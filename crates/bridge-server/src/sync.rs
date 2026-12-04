use std::collections::{HashMap, HashSet};
use std::mem;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use bridge_core::decisions::{keep_decisions, match_counts};
use bridge_core::groups::build_album_groups;
use bridge_core::links::{PendingWrite, PlaylistLink, find_link, new_link, same_user};
use bridge_core::model::{Import, LibrarySong, SyncRequest, SyncResult, SyncStatus};
use bridge_core::sync_rules::{
    CurrentPlaylist, SyncMode, SyncPreview, approvals_missing, build_preview,
};
use serde_json::json;

use crate::app::AppState;
use crate::error::{ApiError, ClientError};
use crate::identity::User;
use crate::imports::{Run, load, match_all};

const PREVIEW_CHANGED: &str = "The preview changed. Review the new preview and sync again.";
const NOTHING_WRITTEN: &str = "Nothing was written to Navidrome.";
const STOPPED: &str = "The sync stopped unexpectedly. Check Navidrome, then preview again.";

#[derive(Debug)]
pub enum SyncError {
    Api(ApiError),
    Conflict {
        message: String,
        preview: Box<SyncPreview>,
    },
}

impl<E: Into<ApiError>> From<E> for SyncError {
    fn from(error: E) -> Self {
        Self::Api(error.into())
    }
}

impl IntoResponse for SyncError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(error) => error.into_response(),
            Self::Conflict { message, preview } => (
                StatusCode::CONFLICT,
                Json(json!({ "error": message, "preview": preview })),
            )
                .into_response(),
        }
    }
}

struct Plan {
    preview: SyncPreview,
    songs: Vec<LibrarySong>,
    current: Option<CurrentPlaylist>,
    known_playlist_ids: Vec<String>,
}

fn own_link<'a>(import: &'a Import, user: &User) -> Option<&'a PlaylistLink> {
    find_link(
        import.link.as_slice(),
        &user.username,
        &import.source_playlist_id,
    )
}

fn synced_link(import: &Import, user: &User, id: &str, song_ids: &[String]) -> PlaylistLink {
    let link = own_link(import, user)
        .cloned()
        .unwrap_or_else(|| new_link(&user.username, &import.source_playlist_id));
    PlaylistLink {
        navidrome_playlist_id: id.to_string(),
        last_synced_song_ids: song_ids.to_vec(),
        pending: None,
        ..link
    }
}

fn wanted_songs(import: &Import) -> Vec<LibrarySong> {
    let mut matches: Vec<_> = import.matches.iter().filter(|m| match_counts(m)).collect();
    matches.sort_by_key(|m| m.position);
    matches.iter().filter_map(|m| m.library.clone()).collect()
}

fn ids_of(songs: &[LibrarySong]) -> Vec<String> {
    songs.iter().map(|song| song.id.clone()).collect()
}

async fn rematch(state: &AppState, user: &User, import: &mut Import) -> Result<(), ApiError> {
    let mut fresh = match_all(state.library.as_ref(), &user.username, &import.tracks).await?;
    keep_decisions(&mut fresh, &import.matches);
    import.groups = build_album_groups(&fresh, mem::take(&mut import.groups));
    import.matches = fresh;
    Ok(())
}

fn linked_elsewhere(
    state: &AppState,
    user: &User,
    import_id: &str,
) -> Result<HashSet<String>, ApiError> {
    let mut linked = HashSet::new();
    for summary in state.store.list_imports(&user.uid)? {
        if summary.id == import_id {
            continue;
        }
        let link = state
            .store
            .load_import(&user.uid, &summary.id)?
            .and_then(|stored| stored.value.link);
        if let Some(link) = link
            && same_user(&link.navidrome_user, &user.username)
        {
            linked.insert(link.navidrome_playlist_id);
        }
    }
    Ok(linked)
}

async fn adopt_created(
    state: &AppState,
    user: &User,
    import: &mut Import,
) -> Result<bool, ApiError> {
    let Some(PendingWrite::Create {
        name,
        song_ids,
        known_playlist_ids,
    }) = own_link(import, user).and_then(|link| link.pending.clone())
    else {
        return Ok(false);
    };
    let mut excluded = linked_elsewhere(state, user, &import.id)?;
    excluded.extend(known_playlist_ids);
    let ours = |found: &str, owner: &str| found == name && same_user(owner, &user.username);
    let mut found = Vec::new();
    for (id, listed, owner, _) in state.library.list_playlists(&user.username).await? {
        if excluded.contains(&id) || !ours(&listed, &owner) {
            continue;
        }
        if let Some(content) = state.library.get_playlist(&user.username, &id).await?
            && ours(&content.name, &content.owner)
            && content.song_ids == song_ids
        {
            found.push(content.id);
        }
    }
    let [id] = found.as_slice() else {
        return Ok(false);
    };
    import.link = Some(synced_link(import, user, id, &song_ids));
    Ok(true)
}

async fn build_plan(state: &AppState, user: &User, import: &mut Import) -> Result<Plan, ApiError> {
    adopt_created(state, user, import).await?;
    let linked_id = own_link(import, user)
        .map(|link| link.navidrome_playlist_id.clone())
        .filter(|id| !id.is_empty());
    let current = match linked_id {
        Some(id) => state.library.get_playlist(&user.username, &id).await?,
        None => None,
    };
    let listed = match current {
        Some(_) => Vec::new(),
        None => state.library.list_playlists(&user.username).await?,
    };
    let (known_playlist_ids, names): (Vec<String>, Vec<String>) = listed
        .into_iter()
        .map(|(id, name, _, _)| (id, name))
        .unzip();

    let confirmed = match (
        &current,
        own_link(import, user).and_then(|l| l.pending.as_ref()),
    ) {
        (
            Some(current),
            Some(PendingWrite::Update {
                playlist_id,
                song_ids,
            }),
        ) if *playlist_id == current.id && *song_ids == current.song_ids => {
            Some(synced_link(import, user, playlist_id, song_ids))
        }
        _ => None,
    };
    if confirmed.is_some() {
        import.link = confirmed;
    }

    let preview = build_preview(
        &user.username,
        &import.name,
        &import.matches,
        own_link(import, user),
        current.as_ref(),
        &names,
    );
    Ok(Plan {
        preview,
        songs: wanted_songs(import),
        current,
        known_playlist_ids,
    })
}

async fn persist(
    state: &AppState,
    user: &User,
    import: &mut Import,
    consequence: &str,
) -> Result<(), ApiError> {
    let _user = state.store.user_lock(&user.uid).await;
    let saved = state
        .store
        .save_import(&user.uid, &import.id, import, Some(import.revision));
    match saved {
        Ok(revision) => {
            import.revision = revision;
            Ok(())
        }
        Err(error) => {
            let error = ApiError::from(error);
            let message = format!(
                "Progress could not be saved: {} {consequence}",
                error.message
            );
            Err(ApiError::new(error.status, message))
        }
    }
}

fn dropped_songs<'a>(wanted: &'a [LibrarySong], stored: &[String]) -> Vec<&'a LibrarySong> {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for id in stored {
        *left.entry(id.as_str()).or_insert(0) += 1;
    }
    wanted
        .iter()
        .filter(|song| match left.get_mut(song.id.as_str()) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        })
        .collect()
}

struct Writer<'a> {
    state: &'a AppState,
    user: &'a User,
    import: Import,
    plan: Plan,
}

impl Writer<'_> {
    async fn persist(&mut self, consequence: &str) -> Result<(), ApiError> {
        persist(self.state, self.user, &mut self.import, consequence).await
    }

    async fn settle(&mut self, id: &str, stored: &[String]) -> Result<(), ApiError> {
        self.import.link = Some(synced_link(&self.import, self.user, id, stored));
        self.persist(&format!("Navidrome playlist {id} holds the new songs."))
            .await
    }

    async fn begin_write(
        &mut self,
        pending: PendingWrite,
    ) -> Result<Option<PlaylistLink>, ApiError> {
        let previous = self.import.link.clone();
        let mut link = own_link(&self.import, self.user)
            .cloned()
            .unwrap_or_else(|| new_link(&self.user.username, &self.import.source_playlist_id));
        link.pending = Some(pending);
        self.import.link = Some(link);
        if let Err(error) = self.persist(NOTHING_WRITTEN).await {
            self.import.link = previous;
            return Err(error);
        }
        Ok(previous)
    }

    async fn refused(&mut self, error: ClientError, previous: Option<PlaylistLink>) -> ApiError {
        self.import.link = previous;
        let message = format!("{error} Nothing was changed in Navidrome.");
        match self.persist("").await {
            Ok(()) => ApiError::new(StatusCode::BAD_GATEWAY, message),
            Err(cause) => {
                ApiError::new(cause.status, format!("{message} {}", cause.message.trim()))
            }
        }
    }

    fn result(&self, id: &str, stored: &[String], status: SyncStatus) -> SyncResult {
        let dropped = dropped_songs(&self.plan.songs, stored);
        let mut warnings = Vec::new();
        if !dropped.is_empty() {
            let mut named = HashSet::new();
            let names: Vec<String> = dropped
                .iter()
                .filter(|song| named.insert(&song.id))
                .map(|song| format!("{} - {}", song.title, song.artist))
                .collect();
            warnings.push(format!(
                "Navidrome did not store {} song(s): {}. Check them in Navidrome, then preview again.",
                dropped.len(),
                names.join("; ")
            ));
        } else if ids_of(&self.plan.songs) != stored {
            warnings.push(
                "The songs stored by Navidrome differ from the songs that were sent. Check the playlist in Navidrome."
                    .to_string(),
            );
        }
        let preview = &self.plan.preview;
        SyncResult {
            status,
            playlist_id: id.to_string(),
            name: preview.name.clone(),
            total_tracks: self.import.tracks.len(),
            matched_tracks: stored.len(),
            dropped: dropped.iter().map(|song| song.id.clone()).collect(),
            missing: preview
                .missing
                .iter()
                .chain(&preview.undecided)
                .copied()
                .collect(),
            warnings,
        }
    }

    async fn verify(&mut self, id: &str, sent: &[String]) -> Result<SyncResult, ApiError> {
        let read = self
            .state
            .library
            .get_playlist(&self.user.username, id)
            .await
            .and_then(|found| found.ok_or(ClientError::NotFound));
        match read {
            Ok(content) => {
                self.settle(id, &content.song_ids).await?;
                Ok(self.result(id, &content.song_ids, SyncStatus::Synced))
            }
            Err(error) => {
                self.settle(id, sent).await?;
                Err(ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    format!(
                        "Navidrome playlist {id} was written, but the result is not confirmed: {error} Check Navidrome, then preview again."
                    ),
                ))
            }
        }
    }

    async fn create(&mut self) -> Result<SyncResult, ApiError> {
        let name = self.plan.preview.name.clone();
        let song_ids = ids_of(&self.plan.songs);
        let previous = self
            .begin_write(PendingWrite::Create {
                name: name.clone(),
                song_ids: song_ids.clone(),
                known_playlist_ids: self.plan.known_playlist_ids.clone(),
            })
            .await?;
        let answer = self
            .state
            .library
            .create_playlist(&self.user.username, &name, &song_ids)
            .await;
        match answer {
            Ok(created) => {
                self.import.link = Some(synced_link(
                    &self.import,
                    self.user,
                    &created.id,
                    &created.song_ids,
                ));
                self.persist(&format!("Navidrome created playlist {}.", created.id))
                    .await?;
                self.verify(&created.id, &created.song_ids).await
            }
            Err(error @ ClientError::Unknown(_)) => {
                let adopted = adopt_created(self.state, self.user, &mut self.import)
                    .await
                    .unwrap_or(false);
                let id = own_link(&self.import, self.user)
                    .filter(|_| adopted)
                    .map(|link| link.navidrome_playlist_id.clone());
                let Some(id) = id else {
                    return Err(ApiError::new(
                        StatusCode::BAD_GATEWAY,
                        format!(
                            "{error} It is not confirmed whether Navidrome created \"{name}\". It is not sent again automatically. Check Navidrome, then preview again."
                        ),
                    ));
                };
                self.persist(&format!("Navidrome created playlist {id}."))
                    .await?;
                Ok(self.result(&id, &song_ids, SyncStatus::Synced))
            }
            Err(error) => Err(self.refused(error, previous).await),
        }
    }

    async fn replace(&mut self, id: &str) -> Result<SyncResult, ApiError> {
        let song_ids = ids_of(&self.plan.songs);
        let previous = self
            .begin_write(PendingWrite::Update {
                playlist_id: id.to_string(),
                song_ids: song_ids.clone(),
            })
            .await?;
        let answer = self
            .state
            .library
            .replace_songs(&self.user.username, id, &song_ids)
            .await;
        match answer {
            Ok(()) => self.verify(id, &song_ids).await,
            Err(error @ ClientError::Unknown(_)) => {
                let stored = self
                    .state
                    .library
                    .get_playlist(&self.user.username, id)
                    .await;
                if !matches!(&stored, Ok(Some(content)) if content.song_ids == song_ids) {
                    return Err(ApiError::new(
                        StatusCode::BAD_GATEWAY,
                        format!(
                            "{error} The update of playlist {id} is not confirmed. It is not sent again automatically. Check Navidrome, then preview again."
                        ),
                    ));
                }
                self.settle(id, &song_ids).await?;
                Ok(self.result(id, &song_ids, SyncStatus::Synced))
            }
            Err(error) => Err(self.refused(error, previous).await),
        }
    }

    async fn write(&mut self) -> Result<SyncResult, ApiError> {
        let current = self
            .plan
            .current
            .as_ref()
            .filter(|_| self.plan.preview.mode == SyncMode::Update)
            .map(|current| (current.id.clone(), current.song_ids.clone()));
        let Some((id, song_ids)) = current else {
            return self.create().await;
        };
        if song_ids == ids_of(&self.plan.songs) {
            self.settle(&id, &song_ids).await?;
            return Ok(self.result(&id, &song_ids, SyncStatus::Unchanged));
        }
        self.replace(&id).await
    }
}

fn refusal(plan: &SyncPreview, request: &SyncRequest) -> Option<String> {
    if plan.preview_id != request.preview_id {
        return Some(PREVIEW_CHANGED.to_string());
    }
    if let Some(blocked) = &plan.blocked {
        return Some(blocked.clone());
    }
    if !approvals_missing(&plan.required, &request.approvals) {
        return None;
    }
    let required = &plan.required;
    let given = &request.approvals;
    let missing: Vec<&str> = [
        ("recreate", required.recreate && !given.recreate),
        (
            "createAnyway",
            required.create_anyway && !given.create_anyway,
        ),
        ("shrink", required.shrink && !given.shrink),
        (
            "removeManual",
            required.remove_manual && !given.remove_manual,
        ),
    ]
    .into_iter()
    .filter_map(|(name, needed)| needed.then_some(name))
    .collect();
    Some(format!(
        "Approval is required: {}. Approve it in the preview, then sync again.",
        missing.join(", ")
    ))
}

pub async fn preview(
    state: &AppState,
    user: &User,
    import_id: &str,
) -> Result<SyncPreview, ApiError> {
    state.activity.refuse_while_running(&user.uid, import_id)?;
    let _user = state.store.user_lock(&user.uid).await;
    state.activity.refuse_while_running(&user.uid, import_id)?;
    let mut import = load(state, user, import_id)?;
    let before = import.clone();
    rematch(state, user, &mut import).await?;
    let plan = build_plan(state, user, &mut import).await?;
    if import != before {
        state
            .store
            .save_import(&user.uid, &import.id, &import, Some(import.revision))?;
    }
    Ok(plan.preview)
}

async fn run(
    state: &AppState,
    user: &User,
    import_id: &str,
    request: SyncRequest,
) -> Result<SyncResult, SyncError> {
    let (_running, mut import) = {
        let _user = state.store.user_lock(&user.uid).await;
        let running = state.activity.begin(&user.uid, import_id, Run::Sync)?;
        (running, load(state, user, import_id)?)
    };
    let before = import.clone();
    rematch(state, user, &mut import).await?;
    let plan = build_plan(state, user, &mut import).await?;
    if let Some(message) = refusal(&plan.preview, &request) {
        if import != before {
            persist(state, user, &mut import, NOTHING_WRITTEN).await?;
        }
        return Err(SyncError::Conflict {
            message,
            preview: Box::new(plan.preview),
        });
    }
    let mut writer = Writer {
        state,
        user,
        import,
        plan,
    };
    Ok(writer.write().await?)
}

pub async fn sync(
    state: AppState,
    user: User,
    import_id: String,
    request: SyncRequest,
) -> Result<SyncResult, SyncError> {
    tokio::spawn(async move { run(&state, &user, &import_id, request).await })
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, STOPPED))?
}
