use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem;

use axum::http::StatusCode;
use bridge_core::candidates::{
    AlbumCandidate, VARIOUS_ARTISTS_MBID, apply_search, merge_candidates,
};
use bridge_core::decisions::{keep_decisions, match_counts};
use bridge_core::groups::{AlbumGroup, SearchMode, build_album_groups};
use bridge_core::lidarr_state::{QueueItem, QueueOutcome, is_complete, queue_outcome};
use bridge_core::model::{
    DecisionRequest, Import, LidarrCheck, LidarrCheckState, LidarrPage, RematchResult,
    SearchRequest, SelectRequest, SkipRequest, SourceTrack, TrackListReply,
};
use bridge_core::tracklist::{SongState, TrackList, build_track_list};
use tokio::sync::OwnedMutexGuard;

use crate::app::AppState;
use crate::error::{ApiError, ClientError};
use crate::identity::User;
use crate::imports::{load, match_all};
use crate::lidarr::{Downloads, LidarrAlbum, lidarr_page};
use crate::musicbrainz::{Catalog, find_release_group, is_reference};
use crate::store::StoreError;

const MAX_SEARCH_TEXT: usize = 300;
const VARIOUS_ARTISTS_NAME: &str = "Various Artists";

const UNKNOWN_GROUP: &str = "That album is no longer in this playlist. Reload the page.";
const UNKNOWN_MATCH: &str = "That song is not in this playlist. Reload the page.";
const NOT_DOUBTFUL: &str = "Only a doubtful match can be accepted or rejected. Reload the page.";
const SONG_NOT_IN_GROUP: &str = "That song is not in this album. Reload the page.";
const BAD_SEARCH: &str = "The search is not valid. Fill in the song or album name.";
const BAD_REFERENCE: &str =
    "That is not a MusicBrainz release ID or link. Paste one from musicbrainz.org.";
const NOT_LISTED: &str = "That release is not in the list. Search again and choose from the list.";
const UNKNOWN_EDITION: &str = "That version of the release is not known. Open the song list again.";
const NOTHING_CHOSEN: &str = "Choose a release first, then open it in Lidarr.";

const VARIOUS_ARTISTS: &str = "This is a \"Various Artists\" compilation, which the app cannot request. Choose another release or skip it.";
const UNKNOWN_TO_LIDARR: &str =
    "Lidarr does not know this release. Choose another release or skip it.";
const NOT_LOOKED_UP: &str = "Lidarr could not look up this release. Refresh to try again.";

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Known { mbid: String, name: String },
    Blocked(&'static str),
}

fn refused(message: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, message)
}

async fn open(
    state: &AppState,
    user: &User,
    import_id: &str,
    expected: u64,
) -> Result<(OwnedMutexGuard<()>, Import), ApiError> {
    let guard = state.store.user_lock(&user.uid).await;
    let import = load(state, user, import_id)?;
    if import.revision != expected {
        return Err(StoreError::Stale.into());
    }
    Ok((guard, import))
}

async fn open_idle(
    state: &AppState,
    user: &User,
    import_id: &str,
    expected: u64,
) -> Result<(OwnedMutexGuard<()>, Import), ApiError> {
    state.activity.refuse_while_running(&user.uid, import_id)?;
    let opened = open(state, user, import_id, expected).await?;
    state.activity.refuse_while_running(&user.uid, import_id)?;
    Ok(opened)
}

fn save(state: &AppState, user: &User, mut import: Import) -> Result<Import, ApiError> {
    import.revision =
        state
            .store
            .save_import(&user.uid, &import.id, &import, Some(import.revision))?;
    Ok(import)
}

fn group_index(import: &Import, group_id: &str) -> Result<usize, ApiError> {
    import
        .groups
        .iter()
        .position(|group| group.id == group_id)
        .ok_or_else(|| refused(UNKNOWN_GROUP))
}

fn group<'a>(import: &'a Import, group_id: &str) -> Result<&'a AlbumGroup, ApiError> {
    group_index(import, group_id).map(|index| &import.groups[index])
}

fn listed(group: &AlbumGroup, mbid: &str) -> bool {
    group.candidates.iter().any(|c| c.musicbrainz_id == mbid)
}

pub async fn decide(
    state: &AppState,
    user: &User,
    import_id: &str,
    request: DecisionRequest,
) -> Result<Import, ApiError> {
    let (_user, mut import) = open_idle(state, user, import_id, request.expected_revision).await?;
    let found = import
        .matches
        .iter_mut()
        .find(|m| m.position == request.position)
        .ok_or_else(|| refused(UNKNOWN_MATCH))?;
    if !found.doubtful {
        return Err(refused(NOT_DOUBTFUL));
    }
    found.decision = request.decision;
    import.groups = build_album_groups(&import.matches, mem::take(&mut import.groups));
    save(state, user, import)
}

fn search_text(value: Option<String>, may_be_empty: bool) -> Result<Option<String>, ApiError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if value.chars().count() > MAX_SEARCH_TEXT || (!may_be_empty && trimmed.is_empty()) {
        return Err(refused(BAD_SEARCH));
    }
    Ok(Some(trimmed.to_string()))
}

fn cleaned(request: SearchRequest) -> Result<SearchRequest, ApiError> {
    let search = SearchRequest {
        track_id: search_text(request.track_id, false)?,
        artist: search_text(request.artist, true)?,
        title: search_text(request.title, false)?,
        album: search_text(request.album, false)?,
        mbid: search_text(request.mbid, false)?,
        ..request
    };
    if search.mode == SearchMode::MusicBrainzId && !search.mbid.as_deref().is_some_and(is_reference)
    {
        return Err(refused(BAD_REFERENCE));
    }
    Ok(search)
}

fn tagged(mut results: Vec<AlbumCandidate>, track_id: &str, probable: bool) -> Vec<AlbumCandidate> {
    for result in &mut results {
        let ids = if probable {
            &mut result.probable_track_ids
        } else {
            &mut result.matched_track_ids
        };
        ids.push(track_id.to_string());
    }
    results
}

async fn search_songs(
    catalog: &dyn Catalog,
    group: &AlbumGroup,
    search: &SearchRequest,
) -> Result<Vec<AlbumCandidate>, ApiError> {
    let tracks: Vec<&SourceTrack> = group
        .tracks
        .iter()
        .map(|m| &m.track)
        .filter(|track| search.track_id.as_ref().is_none_or(|id| &track.id == id))
        .collect();
    if tracks.is_empty() {
        return Err(refused(SONG_NOT_IN_GROUP));
    }
    let edited = search.title.is_some() || search.artist.is_some();
    let mut found = Vec::new();
    for track in tracks {
        let isrc = track
            .isrc
            .as_deref()
            .filter(|isrc| !isrc.is_empty() && !edited);
        let by_isrc = match isrc {
            Some(isrc) => catalog.search_by_isrc(isrc).await?,
            None => Vec::new(),
        };
        let proven = !by_isrc.is_empty();
        merge_candidates(&mut found, tagged(by_isrc, &track.id, false));
        if proven && search.mode == SearchMode::Auto {
            continue;
        }
        let artist = search.artist.as_deref().unwrap_or_else(|| {
            track
                .artists
                .first()
                .filter(|name| !name.is_empty())
                .unwrap_or(&group.artist_name)
        });
        let title = search.title.as_deref().unwrap_or(&track.name);
        let by_name = catalog.search_recordings(artist, title).await?;
        merge_candidates(&mut found, tagged(by_name, &track.id, true));
    }
    Ok(found)
}

async fn find_candidates(
    catalog: &dyn Catalog,
    group: &AlbumGroup,
    search: &SearchRequest,
) -> Result<Vec<AlbumCandidate>, ApiError> {
    let artist = search.artist.as_deref().unwrap_or(&group.artist_name);
    let album = search.album.as_deref().unwrap_or(&group.album_name);
    Ok(match search.mode {
        SearchMode::Song => search_songs(catalog, group, search).await?,
        SearchMode::Album => catalog.search_release_groups(artist, album).await?,
        SearchMode::Artist => catalog.artist_release_groups(artist).await?,
        SearchMode::MusicBrainzId => {
            let reference = search.mbid.as_deref().unwrap_or_default();
            find_release_group(catalog, reference)
                .await?
                .into_iter()
                .collect()
        }
        SearchMode::Auto => {
            let found = search_songs(catalog, group, search).await?;
            if found.is_empty() {
                catalog.search_release_groups(artist, album).await?
            } else {
                found
            }
        }
    })
}

pub async fn search(
    state: &AppState,
    user: &User,
    import_id: &str,
    group_id: &str,
    request: SearchRequest,
) -> Result<Import, ApiError> {
    let search = cleaned(request)?;
    let (_user, mut import) = open_idle(state, user, import_id, search.expected_revision).await?;
    let index = group_index(&import, group_id)?;
    let found = find_candidates(state.catalog.as_ref(), &import.groups[index], &search).await?;
    apply_search(&mut import.groups[index], search.mode, found);
    save(state, user, import)
}

pub async fn select(
    state: &AppState,
    user: &User,
    import_id: &str,
    group_id: &str,
    request: SelectRequest,
) -> Result<Import, ApiError> {
    let (_user, mut import) = open_idle(state, user, import_id, request.expected_revision).await?;
    let index = group_index(&import, group_id)?;
    let group = &mut import.groups[index];
    if let Some(mbid) = &request.musicbrainz_id
        && !listed(group, mbid)
    {
        return Err(refused(NOT_LISTED));
    }
    group.selected = request.musicbrainz_id;
    save(state, user, import)
}

pub async fn skip(
    state: &AppState,
    user: &User,
    import_id: &str,
    group_id: &str,
    request: SkipRequest,
) -> Result<Import, ApiError> {
    let (_user, mut import) = open_idle(state, user, import_id, request.expected_revision).await?;
    let index = group_index(&import, group_id)?;
    import.groups[index].skipped = request.skipped;
    save(state, user, import)
}

fn songs_in(list: &TrackList, state: SongState) -> Vec<String> {
    list.songs
        .iter()
        .filter(|song| song.state == state)
        .map(|song| song.track_id.clone())
        .collect()
}

fn record_proof(group: &mut AlbumGroup, list: &TrackList) -> bool {
    let Some(known) = group
        .candidates
        .iter()
        .find(|c| c.musicbrainz_id == list.musicbrainz_id)
        .cloned()
    else {
        return false;
    };
    let proof = AlbumCandidate {
        matched_track_ids: songs_in(list, SongState::Found),
        probable_track_ids: songs_in(list, SongState::Probable),
        ..known.clone()
    };
    merge_candidates(&mut group.candidates, vec![proof]);
    !group.candidates.contains(&known)
}

pub async fn track_list(
    state: &AppState,
    user: &User,
    import_id: &str,
    group_id: &str,
    mbid: &str,
    edition_id: Option<&str>,
) -> Result<TrackListReply, ApiError> {
    state.activity.refuse_while_running(&user.uid, import_id)?;
    let _user = state.store.user_lock(&user.uid).await;
    state.activity.refuse_while_running(&user.uid, import_id)?;
    let mut import = load(state, user, import_id)?;
    let index = group_index(&import, group_id)?;
    if !listed(&import.groups[index], mbid) {
        return Err(refused(NOT_LISTED));
    }
    let editions = state.catalog.editions(mbid).await?;
    if edition_id.is_some_and(|wanted| !editions.iter().any(|e| e.id == wanted)) {
        return Err(refused(UNKNOWN_EDITION));
    }
    let chosen = edition_id
        .map(String::from)
        .or_else(|| editions.first().map(|e| e.id.clone()));
    let tracks = match &chosen {
        Some(release) => state.catalog.release_tracks(release).await?,
        None => Vec::new(),
    };
    let list = build_track_list(&import.groups[index], mbid, editions, chosen, tracks);
    if record_proof(&mut import.groups[index], &list) {
        import = save(state, user, import)?;
    }
    Ok(TrackListReply {
        list,
        revision: import.revision,
    })
}

pub async fn page_in_lidarr(
    state: &AppState,
    user: &User,
    import_id: &str,
    group_id: &str,
    mbid: Option<&str>,
) -> Result<LidarrPage, ApiError> {
    let import = load(state, user, import_id)?;
    let group = group(&import, group_id)?;
    let mbid = match mbid {
        Some(mbid) if !listed(group, mbid) => return Err(refused(NOT_LISTED)),
        Some(mbid) => mbid,
        None => group
            .selected
            .as_deref()
            .ok_or_else(|| refused(NOTHING_CHOSEN))?,
    };
    let known = state
        .downloads
        .lookup_album(mbid)
        .await?
        .is_some_and(|album| album.id > 0);
    Ok(LidarrPage {
        url: lidarr_page(state.settings.lidarr_public_url.as_str(), known, mbid),
    })
}

pub async fn rematch(
    state: &AppState,
    user: &User,
    import_id: &str,
    expected: u64,
) -> Result<RematchResult, ApiError> {
    let (_user, mut import) = open_idle(state, user, import_id, expected).await?;
    let (positions, tracks): (Vec<usize>, Vec<SourceTrack>) = import
        .matches
        .iter()
        .filter(|m| !match_counts(m))
        .map(|m| (m.position, m.track.clone()))
        .unzip();
    let mut fresh = match_all(state.library.as_ref(), &user.username, &tracks).await?;
    for (found, position) in fresh.iter_mut().zip(positions) {
        found.position = position;
    }
    keep_decisions(&mut fresh, &import.matches);
    let added = fresh.iter().filter(|m| match_counts(m)).count();
    for found in fresh {
        if let Some(old) = import
            .matches
            .iter_mut()
            .find(|m| m.position == found.position)
        {
            *old = found;
        }
    }
    import.groups = build_album_groups(&import.matches, mem::take(&mut import.groups));
    Ok(RematchResult {
        added,
        import: save(state, user, import)?,
    })
}

pub async fn find_owner(
    candidate: &AlbumCandidate,
    downloads: &dyn Downloads,
) -> Result<Owner, ClientError> {
    if let Some(mbid) = candidate.artist_mb_id.as_ref().filter(|id| !id.is_empty())
        && !candidate.artist.is_empty()
    {
        return Ok(Owner::Known {
            mbid: mbid.clone(),
            name: candidate.artist.clone(),
        });
    }
    if candidate.artist == VARIOUS_ARTISTS_NAME {
        return Ok(Owner::Blocked(VARIOUS_ARTISTS));
    }
    let album = match downloads.lookup_album(&candidate.musicbrainz_id).await {
        Ok(album) => album,
        Err(ClientError::Unauthorized) => return Err(ClientError::Unauthorized),
        Err(_) => return Ok(Owner::Blocked(NOT_LOOKED_UP)),
    };
    let artist = album
        .and_then(|album| album.artist)
        .filter(|a| !a.foreign_artist_id.is_empty() && !a.artist_name.is_empty());
    Ok(match artist {
        None => Owner::Blocked(UNKNOWN_TO_LIDARR),
        Some(a) if a.foreign_artist_id == VARIOUS_ARTISTS_MBID => Owner::Blocked(VARIOUS_ARTISTS),
        Some(a) => Owner::Known {
            mbid: a.foreign_artist_id,
            name: a.artist_name,
        },
    })
}

type Discographies = HashMap<String, Result<Vec<LidarrAlbum>, ClientError>>;

async fn artist_albums(
    downloads: &dyn Downloads,
    mbid: &str,
) -> Result<Vec<LidarrAlbum>, ClientError> {
    match downloads.get_artist_by_mb_id(mbid).await? {
        Some(artist) => downloads.get_albums_by_artist(artist.id).await,
        None => Ok(Vec::new()),
    }
}

fn checked(group: &AlbumGroup, mbid: &str, state: LidarrCheckState) -> LidarrCheck {
    LidarrCheck {
        group_id: group.id.clone(),
        musicbrainz_id: mbid.to_string(),
        state,
        files: None,
        total: None,
        message: None,
    }
}

fn album_check(
    group: &AlbumGroup,
    mbid: &str,
    album: &LidarrAlbum,
    queue: &[QueueItem],
) -> LidarrCheck {
    let stats = album.statistics.as_ref();
    let files = stats.map(|s| s.track_file_count);
    let (state, message) = if is_complete(stats) {
        (LidarrCheckState::Downloaded, None)
    } else {
        match queue_outcome(queue, album.id) {
            Some(QueueOutcome::NeedsAttention(message)) => {
                (LidarrCheckState::Problem, Some(message))
            }
            Some(QueueOutcome::Downloading | QueueOutcome::Importing) => {
                (LidarrCheckState::Downloading, None)
            }
            None if files.is_some_and(|count| count > 0) => (LidarrCheckState::Partial, None),
            None => (LidarrCheckState::NotDownloaded, None),
        }
    };
    LidarrCheck {
        files,
        total: stats.map(|s| s.total_track_count),
        message,
        ..checked(group, mbid, state)
    }
}

fn unknown(group: &AlbumGroup, mbid: &str, message: String) -> LidarrCheck {
    LidarrCheck {
        message: Some(message),
        ..checked(group, mbid, LidarrCheckState::Unknown)
    }
}

async fn check_group(
    downloads: &dyn Downloads,
    group: &AlbumGroup,
    candidate: &AlbumCandidate,
    queue: &[QueueItem],
    known: &mut Discographies,
) -> LidarrCheck {
    let mbid = candidate.musicbrainz_id.as_str();
    let artist = match find_owner(candidate, downloads).await {
        Ok(Owner::Known { mbid, .. }) => mbid,
        Ok(Owner::Blocked(reason)) => return unknown(group, mbid, reason.to_string()),
        Err(error) => return unknown(group, mbid, error.to_string()),
    };
    let albums = match known.entry(artist) {
        Entry::Occupied(found) => found.into_mut(),
        Entry::Vacant(free) => {
            let albums = artist_albums(downloads, free.key()).await;
            free.insert(albums)
        }
    };
    match albums {
        Err(error) => unknown(group, mbid, error.to_string()),
        Ok(albums) => match albums.iter().find(|a| a.foreign_album_id == mbid) {
            Some(album) => album_check(group, mbid, album, queue),
            None => checked(group, mbid, LidarrCheckState::NotDownloaded),
        },
    }
}

async fn check_groups(
    downloads: &dyn Downloads,
    groups: &[AlbumGroup],
) -> Result<Vec<LidarrCheck>, ClientError> {
    let queue = downloads.get_queue().await?;
    let mut known = Discographies::new();
    let mut checks = Vec::new();
    for group in groups {
        let chosen = group
            .candidates
            .iter()
            .find(|c| Some(&c.musicbrainz_id) == group.selected.as_ref());
        if let Some(candidate) = chosen {
            checks.push(check_group(downloads, group, candidate, &queue, &mut known).await);
        }
    }
    Ok(checks)
}

fn on_its_way(check: &LidarrCheck) -> bool {
    matches!(
        check.state,
        LidarrCheckState::Downloaded | LidarrCheckState::Downloading | LidarrCheckState::Partial
    )
}

pub async fn check_lidarr(
    state: &AppState,
    user: &User,
    import_id: &str,
    expected: u64,
) -> Result<Vec<LidarrCheck>, ApiError> {
    let (_user, mut import) = open(state, user, import_id, expected).await?;
    let checks = check_groups(state.downloads.as_ref(), &import.groups).await?;
    let awaiting: Vec<String> = checks
        .iter()
        .filter(|check| on_its_way(check))
        .map(|check| check.group_id.clone())
        .collect();
    let idle = state.activity.running(&user.uid, import_id).is_none();
    if idle && awaiting != import.awaiting_group_ids {
        import.awaiting_group_ids = awaiting;
        save(state, user, import)?;
    }
    Ok(checks)
}
