mod common;

use bridge_core::links::{PlaylistLink, find_link, new_link, same_user};
use bridge_core::model::{LibrarySong, SourceTrack, TrackMatch};
use bridge_core::sync_rules::{
    CurrentPlaylist, SyncApprovals, SyncMode, SyncPreview, approvals_missing, build_preview,
    preview_id, unique_name,
};
use common::{match_with, song, track};

const TITLES: [&str; 3] = ["Alpha", "Beta", "Gamma"];
const ALL: [&str; 3] = ["n-Alpha", "n-Beta", "n-Gamma"];

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn found(title: &str, duration_s: u32) -> LibrarySong {
    LibrarySong {
        id: format!("n-{title}"),
        title: title.into(),
        duration_s,
        ..song()
    }
}

fn library(titles: &[&str]) -> Vec<LibrarySong> {
    titles.iter().map(|title| found(title, 200)).collect()
}

fn matched(titles: &[&str], library: &[LibrarySong]) -> Vec<TrackMatch> {
    titles
        .iter()
        .enumerate()
        .map(|(position, name)| {
            let source = SourceTrack {
                id: format!("sp-{position}"),
                name: name.to_string(),
                ..track()
            };
            match_with(position, &source, |query| {
                library
                    .iter()
                    .filter(|s| query.text.contains(&s.title))
                    .cloned()
                    .collect()
            })
        })
        .collect()
}

fn all_matched() -> Vec<TrackMatch> {
    matched(&TITLES, &library(&TITLES))
}

fn linked(playlist_id: &str, synced: &[&str]) -> PlaylistLink {
    PlaylistLink {
        navidrome_user: "listener".into(),
        source_playlist_id: "sp-list".into(),
        navidrome_playlist_id: playlist_id.into(),
        last_synced_song_ids: ids(synced),
        pending: None,
    }
}

fn playlist(song_ids: &[&str]) -> CurrentPlaylist {
    CurrentPlaylist {
        id: "pl-1".into(),
        name: "List".into(),
        owner: "listener".into(),
        readonly: false,
        song_ids: ids(song_ids),
    }
}

fn preview(
    matches: &[TrackMatch],
    link: Option<&PlaylistLink>,
    current: Option<&CurrentPlaylist>,
) -> SyncPreview {
    build_preview("listener", "List", matches, link, current, &[])
}

fn existing(current: &[&str], synced: &[&str]) -> SyncPreview {
    preview(
        &all_matched(),
        Some(&linked("pl-1", synced)),
        Some(&playlist(current)),
    )
}

fn everything() -> SyncApprovals {
    SyncApprovals {
        shrink: true,
        recreate: true,
        remove_manual: true,
        create_anyway: true,
    }
}

#[test]
fn describes_a_new_playlist() {
    let preview = preview(&all_matched(), None, None);
    assert_eq!(preview.mode, SyncMode::Create);
    assert_eq!(preview.name, "List");
    assert_eq!(preview.add, ids(&ALL));
    assert!(preview.remove.is_empty());
    assert!(preview.keep.is_empty());
    assert!(!preview.order_changes);
    assert_eq!(preview.required, SyncApprovals::default());
    assert_eq!(preview.blocked, None);
    assert_eq!(preview.preview_id.len(), 64);
    assert!(
        preview
            .preview_id
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    );
}

#[test]
fn counts_duplicates_and_reports_an_order_change() {
    let matches = matched(&["Alpha", "Beta", "Beta", "Alpha"], &library(&TITLES));
    let current = ["n-Beta", "n-Alpha", "n-Alpha", "n-Alpha"];
    let preview = preview(
        &matches,
        Some(&linked("pl-1", &current)),
        Some(&playlist(&current)),
    );
    assert_eq!(preview.mode, SyncMode::Update);
    assert_eq!(preview.add, ids(&["n-Beta"]));
    assert_eq!(preview.remove, ids(&["n-Alpha"]));
    assert_eq!(preview.keep, ids(&["n-Alpha", "n-Beta", "n-Alpha"]));
    assert!(preview.order_changes);
}

#[test]
fn reports_no_order_change_for_a_pure_addition() {
    let current = ["n-Alpha", "n-Gamma"];
    assert!(!existing(&current, &current).order_changes);
}

#[test]
fn keeps_source_order_and_duplicates() {
    let mut matches = matched(&["Gamma", "Alpha", "Gamma", "Beta"], &library(&TITLES));
    matches.reverse();
    assert_eq!(
        preview(&matches, None, None).add,
        ids(&["n-Gamma", "n-Alpha", "n-Gamma", "n-Beta"])
    );
}

#[test]
fn lists_missing_and_undecided_songs() {
    let matches = matched(&TITLES, &[found("Alpha", 200), found("Beta", 400)]);
    let preview = preview(&matches, None, None);
    assert_eq!(preview.undecided, [1]);
    assert_eq!(preview.missing, [2]);
    assert_eq!(preview.add, ids(&["n-Alpha"]));
    assert_eq!(preview.warnings.len(), 2);
}

#[test]
fn changes_its_id_when_the_current_songs_change() {
    let first = existing(&ALL, &ALL);
    assert_eq!(existing(&ALL, &ALL).preview_id, first.preview_id);
    assert_ne!(existing(&["n-Alpha"], &ALL).preview_id, first.preview_id);
}

#[test]
fn changes_its_id_when_anything_that_is_written_changes() {
    let matches = all_matched();
    let link = linked("pl-1", &ALL);
    let current = playlist(&ALL);
    let base = preview(&matches, Some(&link), Some(&current)).preview_id;

    let fewer = preview(&matches[..2], Some(&link), Some(&current)).preview_id;
    let renamed = CurrentPlaylist {
        name: "Renamed".into(),
        ..current.clone()
    };
    let renamed = preview(&matches, Some(&link), Some(&renamed)).preview_id;
    let moved = CurrentPlaylist {
        id: "pl-2".into(),
        ..current.clone()
    };
    let moved = preview(&matches, Some(&linked("pl-2", &ALL)), Some(&moved)).preview_id;
    let source = PlaylistLink {
        source_playlist_id: "other-list".into(),
        ..link.clone()
    };
    let source = preview(&matches, Some(&source), Some(&current)).preview_id;
    let gone = preview(&matches, Some(&link), None).preview_id;
    for other in [fewer, renamed, moved, source, gone] {
        assert_ne!(other, base);
    }

    let new = build_preview("listener", "List", &matches, None, None, &[]).preview_id;
    let user = build_preview("someone", "List", &matches, None, None, &[]).preview_id;
    let name = build_preview("listener", "Other", &matches, None, None, &[]).preview_id;
    let cased = build_preview("Listener", "List", &matches, None, None, &[]).preview_id;
    assert_ne!(user, new);
    assert_ne!(name, new);
    assert_eq!(cased, new);
}

#[test]
fn hashes_the_target_and_both_song_lists() {
    let base = preview_id(Some("pl-1"), &ids(&["a"]), &ids(&["b"]));
    assert_eq!(base.len(), 64);
    assert_eq!(preview_id(Some("pl-1"), &ids(&["a"]), &ids(&["b"])), base);
    for other in [
        preview_id(None, &ids(&["a"]), &ids(&["b"])),
        preview_id(Some("pl-2"), &ids(&["a"]), &ids(&["b"])),
        preview_id(Some("pl-1"), &ids(&["c"]), &ids(&["b"])),
        preview_id(Some("pl-1"), &ids(&["a"]), &ids(&["c"])),
        preview_id(Some("pl-1"), &ids(&["a", "b"]), &[]),
    ] {
        assert_ne!(other, base);
    }
}

#[test]
fn blocks_a_playlist_of_another_owner_or_read_only() {
    let other = CurrentPlaylist {
        owner: "someone".into(),
        ..playlist(&["n-Alpha"])
    };
    let readonly = CurrentPlaylist {
        readonly: true,
        ..playlist(&["n-Alpha"])
    };
    for (current, reason) in [(other, "another Navidrome user"), (readonly, "read-only")] {
        let preview = preview(
            &all_matched(),
            Some(&linked("pl-1", &["n-Alpha"])),
            Some(&current),
        );
        assert!(preview.blocked.is_some_and(|b| b.contains(reason)));
    }
}

#[test]
fn compares_the_owner_without_case() {
    let current = CurrentPlaylist {
        owner: "Listener".into(),
        ..playlist(&["n-Alpha"])
    };
    let preview = preview(
        &all_matched(),
        Some(&linked("pl-1", &["n-Alpha"])),
        Some(&current),
    );
    assert_eq!(preview.blocked, None);
}

#[test]
fn always_refuses_an_empty_playlist() {
    let matches = matched(&TITLES, &[]);
    let created = preview(&matches, None, None);
    let updated = preview(&matches, Some(&linked("pl-1", &ALL)), Some(&playlist(&ALL)));
    for preview in [created, updated] {
        assert!(
            preview
                .blocked
                .is_some_and(|b| b.contains("Refusing to sync an empty playlist"))
        );
    }
}

#[test]
fn needs_recreate_for_a_playlist_that_no_longer_exists() {
    let preview = preview(&all_matched(), Some(&linked("gone", &ALL)), None);
    assert_eq!(preview.mode, SyncMode::Create);
    assert_eq!(
        preview.required,
        SyncApprovals {
            recreate: true,
            ..SyncApprovals::default()
        }
    );
    assert!(approvals_missing(
        &preview.required,
        &SyncApprovals::default()
    ));
    assert!(!approvals_missing(&preview.required, &everything()));
}

#[test]
fn needs_shrink_and_says_how_many_songs_would_go() {
    let current = ["n-Alpha", "n-Beta", "n-Gamma", "n-Alpha", "n-Beta"];
    let preview = existing(&current, &current);
    assert_eq!(
        preview.required,
        SyncApprovals {
            shrink: true,
            ..SyncApprovals::default()
        }
    );
    assert!(
        preview
            .warnings
            .iter()
            .any(|w| w.contains("shrink by 2 song(s)"))
    );
    assert!(approvals_missing(
        &preview.required,
        &SyncApprovals {
            remove_manual: true,
            ..SyncApprovals::default()
        }
    ));
}

#[test]
fn needs_remove_manual_for_songs_added_by_hand_including_extra_copies() {
    let preview = existing(&["n-Alpha", "n-hand", "n-Alpha"], &["n-Alpha"]);
    assert_eq!(preview.manual, ids(&["n-Alpha", "n-hand"]));
    assert_eq!(
        preview.required,
        SyncApprovals {
            remove_manual: true,
            ..SyncApprovals::default()
        }
    );
    assert!(
        preview
            .warnings
            .iter()
            .any(|w| w.starts_with("2 song(s) added outside this app"))
    );
    assert!(approvals_missing(
        &preview.required,
        &SyncApprovals::default()
    ));
}

#[test]
fn does_not_call_a_removed_synced_song_or_a_wanted_hand_added_song_manual() {
    assert!(existing(&["n-old", "n-Beta"], &["n-old"]).manual.is_empty());
}

#[test]
fn compares_with_the_songs_of_the_last_sync() {
    let current = ["n-Alpha", "n-Beta", "n-Gamma", "n-hand"];
    assert_eq!(existing(&current, &ALL).manual, ids(&["n-hand"]));
}

#[test]
fn checks_each_approval_on_its_own() {
    let none = SyncApprovals::default();
    assert!(!approvals_missing(&none, &none));
    for required in [
        SyncApprovals {
            shrink: true,
            ..none.clone()
        },
        SyncApprovals {
            recreate: true,
            ..none.clone()
        },
        SyncApprovals {
            remove_manual: true,
            ..none.clone()
        },
        SyncApprovals {
            create_anyway: true,
            ..none.clone()
        },
    ] {
        assert!(approvals_missing(&required, &none));
        assert!(!approvals_missing(&required, &required));
    }
}

#[test]
fn never_takes_over_a_playlist_with_the_same_name() {
    let matches = all_matched();
    let one = build_preview("listener", "List", &matches, None, None, &ids(&["List"]));
    assert_eq!(one.mode, SyncMode::Create);
    assert_eq!(one.name, "List (Playlist Bridge)");
    let taken = ids(&["List", "List (Playlist Bridge)"]);
    let two = build_preview("listener", "List", &matches, None, None, &taken);
    assert_eq!(two.name, "List (Playlist Bridge 2)");
}

#[test]
fn finds_the_first_free_name() {
    assert_eq!(unique_name("List", &[]), "List");
    assert_eq!(unique_name("List", &ids(&["Other"])), "List");
    let taken = ids(&["List", "List (Playlist Bridge)", "List (Playlist Bridge 2)"]);
    assert_eq!(unique_name("List", &taken), "List (Playlist Bridge 3)");
}

#[test]
fn ignores_a_playlist_that_the_link_does_not_name() {
    let matches = all_matched();
    let current = playlist(&ALL);
    let other_user = PlaylistLink {
        navidrome_user: "someone".into(),
        ..linked("pl-1", &ALL)
    };
    let other_id = linked("pl-9", &ALL);
    for link in [None, Some(&other_user)] {
        let preview = preview(&matches, link, Some(&current));
        assert_eq!(preview.mode, SyncMode::Create);
        assert_eq!(preview.required, SyncApprovals::default());
    }
    assert_eq!(
        preview(&matches, Some(&other_id), Some(&current)).mode,
        SyncMode::Create
    );
}

#[test]
fn needs_create_anyway_while_a_creation_is_unconfirmed() {
    let link = new_link("listener", "sp-list");
    let preview = preview(&all_matched(), Some(&link), None);
    assert_eq!(preview.mode, SyncMode::Create);
    assert_eq!(
        preview.required,
        SyncApprovals {
            create_anyway: true,
            ..SyncApprovals::default()
        }
    );
    assert!(preview.warnings.iter().any(|w| w.contains("not confirmed")));
}

#[test]
fn finds_a_link_only_for_the_same_user_and_source_playlist() {
    let links = [
        PlaylistLink {
            navidrome_user: "someone".into(),
            ..linked("pl-1", &ALL)
        },
        PlaylistLink {
            source_playlist_id: "other-list".into(),
            ..linked("pl-2", &ALL)
        },
        linked("pl-3", &ALL),
    ];
    let id = |user: &str, source: &str| {
        find_link(&links, user, source).map(|l| l.navidrome_playlist_id.as_str())
    };
    assert_eq!(id("Listener", "sp-list"), Some("pl-3"));
    assert_eq!(id("listener", "other-list"), Some("pl-2"));
    assert_eq!(id("listener", "unknown"), None);
    assert_eq!(id("nobody", "sp-list"), None);
    assert!(same_user("Émilie", "émilie"));
    assert!(!same_user("listener", "someone"));
}
