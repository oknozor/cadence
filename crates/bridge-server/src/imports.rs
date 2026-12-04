use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use bridge_core::decisions::keep_decisions;
use bridge_core::groups::build_album_groups;
use bridge_core::matching::{is_sure, pick_match, searches_for};
use bridge_core::model::{Import, SourcePlaylist, SourceTrack, TrackMatch};

use crate::app::AppState;
use crate::error::{ApiError, ClientError};
use crate::identity::User;
use crate::navidrome::Library;
use crate::spotify::{PlaylistTracks, SourceError};
use crate::store::is_safe_id;

pub const SPOTIFY: &str = "spotify";

const REQUESTS_BUSY: &str = "Albums are being requested. Try again when that has finished.";
const SYNC_BUSY: &str = "A playlist is being synced. Try again when that has finished.";
const NOT_IMPORTED: &str = "This playlist is not imported. Choose it from your playlists.";
const NOT_LISTED: &str =
    "This playlist is not in your Spotify list. Reload the list and choose again.";
const BAD_PLAYLIST: &str = "That playlist cannot be imported. Choose one from your Spotify list.";
const CHANGED: &str = "This playlist changed during the import. Import it again.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Run {
    Requests,
    Sync,
}

type Running = Arc<Mutex<HashMap<(String, String), Run>>>;

fn lock(running: &Running) -> MutexGuard<'_, HashMap<(String, String), Run>> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub struct Activity {
    running: Running,
}

pub struct RunGuard {
    running: Running,
    key: (String, String),
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        lock(&self.running).remove(&self.key);
    }
}

impl Activity {
    pub fn start(&self, uid: &str, import_id: &str, run: Run) -> Option<RunGuard> {
        let key = (uid.to_string(), import_id.to_string());
        match lock(&self.running).entry(key.clone()) {
            Entry::Occupied(_) => None,
            Entry::Vacant(free) => {
                free.insert(run);
                Some(RunGuard {
                    running: self.running.clone(),
                    key,
                })
            }
        }
    }

    pub fn running(&self, uid: &str, import_id: &str) -> Option<Run> {
        lock(&self.running)
            .get(&(uid.to_string(), import_id.to_string()))
            .copied()
    }

    pub fn refuse_while_running(&self, uid: &str, import_id: &str) -> Result<(), ApiError> {
        let message = match self.running(uid, import_id) {
            None => return Ok(()),
            Some(Run::Requests) => REQUESTS_BUSY,
            Some(Run::Sync) => SYNC_BUSY,
        };
        Err(ApiError::new(StatusCode::CONFLICT, message))
    }
}

fn date(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let of_era = shifted % 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

pub fn iso_time(time: SystemTime) -> String {
    let elapsed = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = elapsed.as_secs();
    let (year, month, day) = date(seconds / 86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        elapsed.subsec_millis()
    )
}

pub async fn match_all(
    library: &dyn Library,
    user: &str,
    tracks: &[SourceTrack],
) -> Result<Vec<TrackMatch>, ClientError> {
    let mut matches = Vec::with_capacity(tracks.len());
    for (position, track) in tracks.iter().enumerate() {
        let mut found = Vec::new();
        let mut best = pick_match(position, track, &found);
        for query in searches_for(track) {
            found.extend(library.search(user, &query).await?);
            best = pick_match(position, track, &found);
            if is_sure(&best) {
                break;
            }
        }
        matches.push(best);
    }
    Ok(matches)
}

fn token(state: &AppState, user: &User) -> Result<String, ApiError> {
    state
        .vault
        .token(&user.uid)
        .ok_or_else(|| SourceError::Expired.into())
}

fn drop_expired<T>(
    state: &AppState,
    user: &User,
    token: &str,
    answer: Result<T, SourceError>,
) -> Result<T, ApiError> {
    if matches!(answer, Err(SourceError::Expired)) {
        state.vault.forget(&user.uid, token);
    }
    Ok(answer?)
}

pub async fn list_playlists(
    state: &AppState,
    user: &User,
) -> Result<Vec<SourcePlaylist>, ApiError> {
    let token = token(state, user)?;
    let answer = state.source.playlists(&token).await;
    drop_expired(state, user, &token, answer)
}

async fn read_source(
    state: &AppState,
    user: &User,
    playlist_id: &str,
) -> Result<(String, PlaylistTracks), ApiError> {
    let token = token(state, user)?;
    let answer = state.source.playlists(&token).await;
    let name = drop_expired(state, user, &token, answer)?
        .into_iter()
        .find(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, NOT_LISTED))?
        .name;
    let answer = state.source.tracks(&token, playlist_id).await;
    let tracks = drop_expired(state, user, &token, answer)?;
    Ok((name, tracks))
}

pub fn load(state: &AppState, user: &User, import_id: &str) -> Result<Import, ApiError> {
    state
        .store
        .load_import(&user.uid, import_id)?
        .map(|stored| stored.value)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, NOT_IMPORTED))
}

pub async fn import_playlist(
    state: &AppState,
    user: &User,
    source: &str,
    playlist_id: &str,
) -> Result<Import, ApiError> {
    let id = format!("{SPOTIFY}-{playlist_id}");
    if source != SPOTIFY || !is_safe_id(playlist_id) || !is_safe_id(&id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, BAD_PLAYLIST));
    }
    state.activity.refuse_while_running(&user.uid, &id)?;
    let before = state
        .store
        .load_import(&user.uid, &id)?
        .map(|stored| stored.value.snapshot_at);
    let (name, read) = read_source(state, user, playlist_id).await?;
    let PlaylistTracks {
        tracks,
        skipped_count,
    } = read;
    let mut matches = match_all(state.library.as_ref(), &user.username, &tracks).await?;

    let _user = state.store.user_lock(&user.uid).await;
    state.activity.refuse_while_running(&user.uid, &id)?;
    let existing = state
        .store
        .load_import(&user.uid, &id)?
        .map(|stored| stored.value);
    if existing.as_ref().map(|import| &import.snapshot_at) != before.as_ref() {
        return Err(ApiError::new(StatusCode::CONFLICT, CHANGED));
    }
    let revision = existing.as_ref().map(|import| import.revision);
    let (old_matches, old_groups, requests, link, awaiting_group_ids) = existing
        .map(|old| {
            (
                old.matches,
                old.groups,
                old.requests,
                old.link,
                old.awaiting_group_ids,
            )
        })
        .unwrap_or_default();
    keep_decisions(&mut matches, &old_matches);
    let groups = build_album_groups(&matches, old_groups);
    let mut import = Import {
        id,
        source: SPOTIFY.to_string(),
        source_playlist_id: playlist_id.to_string(),
        name,
        snapshot_at: iso_time(SystemTime::now()),
        tracks,
        matches,
        groups,
        requests,
        link,
        skipped_count,
        awaiting_group_ids,
        revision: 0,
    };
    import.revision = state
        .store
        .save_import(&user.uid, &import.id, &import, revision)?;
    Ok(import)
}

pub async fn remove_import(state: &AppState, user: &User, import_id: &str) -> Result<(), ApiError> {
    let _user = state.store.user_lock(&user.uid).await;
    state.activity.refuse_while_running(&user.uid, import_id)?;
    load(state, user, import_id)?;
    state.store.remove_import(&user.uid, import_id)?;
    Ok(())
}
