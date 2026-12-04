use serde::{Deserialize, Serialize};

const FAILED_STATES: [&str; 3] = ["importBlocked", "importFailed", "downloadFailed"];

const PROBLEM_STATUSES: [&str; 2] = ["warning", "error"];

const IMPORT_STATES: [&str; 2] = ["importing", "importPending"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LidarrAlbumStats {
    pub track_file_count: u32,
    pub total_track_count: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub album_id: i64,
    pub status: String,
    pub tracked_download_status: Option<String>,
    pub tracked_download_state: Option<String>,
    pub error_message: Option<String>,
    pub status_messages: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum QueueOutcome {
    Downloading,
    Importing,
    NeedsAttention(String),
}

pub fn is_complete(stats: Option<&LidarrAlbumStats>) -> bool {
    stats.is_some_and(|s| s.total_track_count > 0 && s.track_file_count >= s.total_track_count)
}

fn is_one_of(value: Option<&str>, list: &[&str]) -> bool {
    value.is_some_and(|v| list.contains(&v))
}

fn is_problem(item: &QueueItem) -> bool {
    is_one_of(item.tracked_download_status.as_deref(), &PROBLEM_STATUSES)
        || PROBLEM_STATUSES.contains(&item.status.as_str())
        || is_one_of(item.tracked_download_state.as_deref(), &FAILED_STATES)
}

fn queue_message(item: &QueueItem) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in item.error_message.iter().chain(&item.status_messages) {
        if !part.is_empty() && !parts.contains(&part.as_str()) {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        let state = item.tracked_download_state.as_ref().unwrap_or(&item.status);
        return format!("Lidarr reports a problem: {state}");
    }
    parts.join("; ")
}

pub fn queue_outcome(queue: &[QueueItem], album_id: i64) -> Option<QueueOutcome> {
    let items: Vec<_> = queue
        .iter()
        .filter(|item| item.album_id == album_id)
        .collect();
    if items.is_empty() {
        return None;
    }
    if let Some(problem) = items.iter().find(|item| is_problem(item)) {
        return Some(QueueOutcome::NeedsAttention(queue_message(problem)));
    }
    let importing = items
        .iter()
        .any(|item| is_one_of(item.tracked_download_state.as_deref(), &IMPORT_STATES));
    Some(if importing {
        QueueOutcome::Importing
    } else {
        QueueOutcome::Downloading
    })
}
