use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::decisions::match_counts;
use crate::links::{PendingWrite, PlaylistLink, same_user};
use crate::model::TrackMatch;

const SUFFIX: &str = "Playlist Bridge";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurrentPlaylist {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub readonly: bool,
    pub song_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    Create,
    Update,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncApprovals {
    pub shrink: bool,
    pub recreate: bool,
    pub remove_manual: bool,
    pub create_anyway: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
    pub preview_id: String,
    pub mode: SyncMode,
    pub name: String,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub keep: Vec<String>,
    pub order_changes: bool,
    pub missing: Vec<usize>,
    pub undecided: Vec<usize>,
    pub manual: Vec<String>,
    pub warnings: Vec<String>,
    pub blocked: Option<String>,
    pub required: SyncApprovals,
}

fn count_ids(ids: &[String]) -> HashMap<&str, usize> {
    let mut counts = HashMap::new();
    for id in ids {
        *counts.entry(id.as_str()).or_insert(0) += 1;
    }
    counts
}

fn count_of(counts: &HashMap<&str, usize>, id: &str) -> usize {
    counts.get(id).copied().unwrap_or(0)
}

fn take(ids: &[String], amount: impl Fn(&str) -> usize) -> Vec<String> {
    let mut taken: HashMap<&str, usize> = HashMap::new();
    ids.iter()
        .filter(|id| {
            let used = taken.entry(id.as_str()).or_insert(0);
            let wanted = *used < amount(id);
            if wanted {
                *used += 1;
            }
            wanted
        })
        .cloned()
        .collect()
}

struct Difference {
    add: Vec<String>,
    remove: Vec<String>,
    keep: Vec<String>,
    manual: Vec<String>,
    order_changes: bool,
}

fn compare(current: &[String], wanted: &[String], synced: &[String]) -> Difference {
    let have = count_ids(current);
    let want = count_ids(wanted);
    let ours = count_ids(synced);
    let had = |id: &str| count_of(&have, id);
    let needed = |id: &str| count_of(&want, id);
    let keep = take(wanted, |id| had(id).min(needed(id)));
    let kept = count_ids(&keep);
    let order_changes = take(current, |id| count_of(&kept, id)) != keep;
    Difference {
        add: take(wanted, |id| needed(id).saturating_sub(had(id))),
        remove: take(current, |id| had(id).saturating_sub(needed(id))),
        manual: take(current, |id| {
            had(id).saturating_sub(needed(id).max(count_of(&ours, id)))
        }),
        keep,
        order_changes,
    }
}

pub fn unique_name(name: &str, taken: &[String]) -> String {
    let mut candidate = name.to_string();
    let mut number = 1;
    while taken.contains(&candidate) {
        candidate = if number == 1 {
            format!("{name} ({SUFFIX})")
        } else {
            format!("{name} ({SUFFIX} {number})")
        };
        number += 1;
    }
    candidate
}

pub fn preview_id(target: Option<&str>, current: &[String], wanted: &[String]) -> String {
    let content = json!([target, current, wanted]).to_string();
    hex::encode(Sha256::digest(content.as_bytes()))
}

pub fn approvals_missing(required: &SyncApprovals, given: &SyncApprovals) -> bool {
    (required.shrink && !given.shrink)
        || (required.recreate && !given.recreate)
        || (required.remove_manual && !given.remove_manual)
        || (required.create_anyway && !given.create_anyway)
}

pub fn build_preview(
    user: &str,
    name: &str,
    matches: &[TrackMatch],
    link: Option<&PlaylistLink>,
    current: Option<&CurrentPlaylist>,
    other_names: &[String],
) -> SyncPreview {
    let link = link.filter(|link| same_user(&link.navidrome_user, user));
    let current =
        current.filter(|current| link.is_some_and(|link| link.navidrome_playlist_id == current.id));

    let mut ordered: Vec<&TrackMatch> = matches.iter().collect();
    ordered.sort_by_key(|m| m.position);
    let mut songs = Vec::new();
    let mut missing = Vec::new();
    let mut undecided = Vec::new();
    for m in ordered {
        match &m.library {
            Some(song) if match_counts(m) => songs.push(song.id.clone()),
            _ if m.doubtful && m.decision.is_none() => undecided.push(m.position),
            _ => missing.push(m.position),
        }
    }

    let mode = if current.is_some() {
        SyncMode::Update
    } else {
        SyncMode::Create
    };
    let playlist_name = match current {
        Some(current) => current.name.clone(),
        None => unique_name(name, other_names),
    };
    let current_ids: &[String] = current.map_or(&[], |c| &c.song_ids);
    let synced: &[String] = match (current, link) {
        (Some(_), Some(link)) => &link.last_synced_song_ids,
        _ => &[],
    };
    let difference = compare(current_ids, &songs, synced);
    let shrink = current_ids.len().saturating_sub(songs.len());
    let gone = current.is_none() && link.is_some_and(|l| !l.navidrome_playlist_id.is_empty());
    let pending_name = link.and_then(|l| match &l.pending {
        Some(PendingWrite::Create { name, .. }) => Some(name.as_str()),
        _ => None,
    });
    let unconfirmed = current.is_none()
        && (pending_name.is_some() || link.is_some_and(|l| l.navidrome_playlist_id.is_empty()));

    let required = SyncApprovals {
        shrink: shrink > 0,
        recreate: gone,
        remove_manual: !difference.manual.is_empty(),
        create_anyway: unconfirmed,
    };

    let mut warnings = Vec::new();
    if gone {
        warnings.push(
            "The playlist created earlier no longer exists in Navidrome. Approve to create a new one."
                .to_string(),
        );
    }
    if unconfirmed {
        let earlier = pending_name.unwrap_or(name);
        warnings.push(format!(
            "An earlier creation of \"{earlier}\" is not confirmed. Check Navidrome first: creating again may leave two playlists."
        ));
    }
    if required.shrink {
        warnings.push(format!(
            "The playlist would shrink by {shrink} song(s). Approve to continue."
        ));
    }
    if required.remove_manual {
        warnings.push(format!(
            "{} song(s) added outside this app would be removed. Approve to continue.",
            difference.manual.len()
        ));
    }
    if !undecided.is_empty() {
        warnings.push(format!(
            "{} doubtful match(es) are undecided and left out. Accept or reject them in Review.",
            undecided.len()
        ));
    }
    if !missing.is_empty() {
        warnings.push(format!(
            "{} track(s) are missing and left out. Request their albums in Review.",
            missing.len()
        ));
    }

    let blocked = match current {
        Some(current) if !same_user(&current.owner, user) => {
            Some("The playlist belongs to another Navidrome user. Ask its owner to sync it.")
        }
        Some(current) if current.readonly => {
            Some("The playlist is read-only. Make it editable in Navidrome, then preview again.")
        }
        _ if songs.is_empty() => Some(
            "No songs matched. Refusing to sync an empty playlist. Add or accept songs in Review.",
        ),
        _ => None,
    };

    let target = json!([
        user.to_lowercase(),
        mode,
        link.map(|l| &l.source_playlist_id),
        link.map(|l| &l.navidrome_playlist_id),
        playlist_name,
    ])
    .to_string();

    SyncPreview {
        preview_id: preview_id(Some(&target), current_ids, &songs),
        mode,
        name: playlist_name,
        add: difference.add,
        remove: difference.remove,
        keep: difference.keep,
        order_changes: difference.order_changes,
        missing,
        undecided,
        manual: difference.manual,
        warnings,
        blocked: blocked.map(String::from),
        required,
    }
}
