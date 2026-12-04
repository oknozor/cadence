use bridge_core::lidarr_state::{
    LidarrAlbumStats, QueueItem, QueueOutcome, is_complete, queue_outcome,
};

fn item(state: Option<&str>, status: Option<&str>) -> QueueItem {
    QueueItem {
        album_id: 11,
        status: "downloading".into(),
        tracked_download_status: status.map(String::from),
        tracked_download_state: state.map(String::from),
        error_message: Some("bad".into()),
        status_messages: vec!["file".into(), "why".into()],
    }
}

fn stats(track_file_count: u32, total_track_count: u32) -> LidarrAlbumStats {
    LidarrAlbumStats {
        track_file_count,
        total_track_count,
    }
}

#[test]
fn maps_a_queue_item_to_its_outcome() {
    let attention = QueueOutcome::NeedsAttention("bad; file; why".into());
    let cases = [
        (Some("downloading"), Some("ok"), QueueOutcome::Downloading),
        (Some("importing"), None, QueueOutcome::Importing),
        (Some("importPending"), None, QueueOutcome::Importing),
        (Some("importBlocked"), None, attention.clone()),
        (Some("importFailed"), None, attention.clone()),
        (Some("downloadFailed"), None, attention.clone()),
        (None, Some("warning"), attention.clone()),
        (None, Some("error"), attention),
    ];
    for (state, status, expected) in cases {
        assert_eq!(
            queue_outcome(&[item(state, status)], 11),
            Some(expected),
            "{state:?} {status:?}"
        );
    }
}

#[test]
fn has_no_outcome_for_an_album_that_is_not_queued() {
    assert_eq!(queue_outcome(&[item(None, None)], 12), None);
    assert_eq!(queue_outcome(&[], 11), None);
}

#[test]
fn a_problem_wins_over_other_items_of_the_album() {
    let queue = [item(Some("importing"), None), item(None, Some("error"))];
    assert_eq!(
        queue_outcome(&queue, 11),
        Some(QueueOutcome::NeedsAttention("bad; file; why".into()))
    );
}

#[test]
fn says_each_problem_message_once() {
    let repeated = QueueItem {
        status: "warning".into(),
        status_messages: vec!["bad".into(), String::new(), "why".into()],
        ..item(None, None)
    };
    assert_eq!(
        queue_outcome(&[repeated], 11),
        Some(QueueOutcome::NeedsAttention("bad; why".into()))
    );
}

#[test]
fn names_the_state_when_a_problem_has_no_message() {
    let silent = |state: Option<&str>, status: &str| QueueItem {
        status: status.into(),
        error_message: None,
        status_messages: Vec::new(),
        ..item(state, None)
    };
    assert_eq!(
        queue_outcome(&[silent(Some("importFailed"), "completed")], 11),
        Some(QueueOutcome::NeedsAttention(
            "Lidarr reports a problem: importFailed".into()
        ))
    );
    assert_eq!(
        queue_outcome(&[silent(None, "error")], 11),
        Some(QueueOutcome::NeedsAttention(
            "Lidarr reports a problem: error".into()
        ))
    );
}

#[test]
fn an_album_is_complete_only_with_every_file() {
    assert!(is_complete(Some(&stats(10, 10))));
    assert!(is_complete(Some(&stats(11, 10))));
    assert!(!is_complete(Some(&stats(3, 10))));
    assert!(!is_complete(Some(&stats(0, 0))));
}

#[test]
fn treats_missing_statistics_as_not_complete() {
    assert!(!is_complete(None));
}
