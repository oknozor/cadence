use cadence_core::model::bridge::{AlbumCandidate, AlbumGroup, LidarrCheckState};
use dioxus::prelude::*;

use super::logic::{
    GroupState, can_collapse, candidate_text, check_for, check_label, coverage_of, format_duration,
    group_label, group_state, group_state_text, is_requestable, is_shared_credit,
    other_releases_label, search_outcome, song_detail, song_names, songs_text, visible_candidates,
};
use super::review::{Action, Review};
use super::search_bar::SearchBar;
use super::track_list::TrackListPanel;

#[component]
pub(super) fn AlbumCard(group: AlbumGroup, page: Review, act: Callback<Action>) -> Element {
    let busy = page.busy();
    let skipped = group_state(&group) == GroupState::Skipped;
    let check = check_for(&group, &page.checks.read()).cloned();
    let label = group_label(&group);
    let skip = Action::Skip(group.spotify_album_id.clone(), !skipped);

    rsx! {
        article { class: "bridge-panel",
            strong { "{label}" }
            span { class: "bridge-muted",
                "{songs_text(group.tracks.len())} · {group_state_text(&group)}"
            }
            if let Some(check) = check {
                p { class: if check.state == LidarrCheckState::Downloaded { "bridge-success" } else { "bridge-warning" },
                    "Lidarr: {check_label(&check)}"
                }
            }
            ul { class: "bridge-list",
                for found in group.tracks.iter() {
                    li { key: "{found.position}",
                        "{found.spotify_track.name} "
                        span { class: "bridge-muted",
                            "- {found.spotify_track.artists.join(\", \")} ({format_duration(u64::from(found.spotify_track.duration_ms))})"
                        }
                        if let Some(closest) = &found.closest {
                            p { class: "bridge-muted",
                                "Closest in Navidrome, not the same enough: {song_detail(closest)}"
                            }
                        }
                    }
                }
            }
            if let Some(outcome) = search_outcome(&group) {
                p { class: "bridge-warning", "{outcome}" }
            }
            if !skipped {
                SearchBar { group: group.clone(), page, act }
                if !group.candidates.is_empty() {
                    Releases { group: group.clone(), page, act }
                }
            }
            button {
                class: "bridge-button",
                disabled: busy,
                aria_label: if skipped { "Undo skip of {label}" } else { "Skip {label}" },
                onclick: move |_| act.call(skip.clone()),
                if skipped {
                    "Undo skip"
                } else {
                    "Skip"
                }
            }
        }
    }
}

#[component]
fn Releases(group: AlbumGroup, page: Review, act: Callback<Action>) -> Element {
    let mut expanded = page.expanded;
    let open = expanded.read().contains(&group.spotify_album_id);
    let collapsible = can_collapse(&group);
    let toggle = group.spotify_album_id.clone();

    rsx! {
        fieldset { class: "bridge-releases",
            legend { class: "bridge-muted",
                if collapsible && !open {
                    "Chosen release"
                } else {
                    "Releases found"
                }
            }
            for candidate in visible_candidates(&group, open) {
                Release {
                    key: "{candidate.musicbrainz_id}",
                    group: group.clone(),
                    candidate: candidate.clone(),
                    page,
                    act,
                }
            }
            if collapsible {
                button {
                    class: "bridge-button",
                    aria_expanded: open,
                    onclick: move |_| {
                        let mut all = expanded.write();
                        if !all.remove(&toggle) {
                            all.insert(toggle.clone());
                        }
                    },
                    {other_releases_label(&group, open)}
                }
            }
        }
    }
}

#[component]
fn Release(
    group: AlbumGroup,
    candidate: AlbumCandidate,
    page: Review,
    act: Callback<Action>,
) -> Element {
    let mut shown = use_signal(|| false);
    let busy = page.busy();
    let release = candidate.musicbrainz_id.clone();
    let checked = group.selected_candidate_id.as_ref() == Some(&release);
    let coverage = coverage_of(&group, &candidate);
    let choose = Action::Choose(group.spotify_album_id.clone(), Some(release.clone()));

    rsx! {
        div { class: "bridge-release",
            label { class: "bridge-choice",
                input {
                    r#type: "radio",
                    name: "release-{group.spotify_album_id}",
                    value: "{release}",
                    checked,
                    disabled: busy,
                    onclick: move |event| {
                        event.prevent_default();
                        if !checked {
                            act.call(choose.clone());
                        }
                    },
                }
                span {
                    {candidate_text(&group, &candidate)}
                    if !is_requestable(&candidate) {
                        span { class: "bridge-note bridge-warning",
                            "Various Artists compilation: the app cannot request it."
                        }
                    }
                    if is_shared_credit(&candidate) {
                        span { class: "bridge-note bridge-muted",
                            "Several artists: Confirm asks Lidarr which artist it files this under."
                        }
                    }
                    if !coverage.probable.is_empty() {
                        span { class: "bridge-note", "Probably found: {song_names(&coverage.probable)}" }
                    }
                    if !coverage.not_found.is_empty() {
                        if !coverage.found.is_empty() {
                            span { class: "bridge-note bridge-success", "Found: {song_names(&coverage.found)}" }
                        }
                        span { class: "bridge-note bridge-warning",
                            "Not confirmed yet (use Show songs to check): {song_names(&coverage.not_found)}"
                        }
                    }
                }
            }
            button {
                class: "bridge-button",
                aria_expanded: shown(),
                aria_label: if shown() { "Hide songs of {candidate.name}" } else { "Show songs of {candidate.name}" },
                onclick: move |_| shown.toggle(),
                if shown() {
                    "Hide songs"
                } else {
                    "Show songs"
                }
            }
            if shown() {
                TrackListPanel { group_id: group.spotify_album_id.clone(), musicbrainz_id: release.clone(), page }
            }
        }
    }
}
