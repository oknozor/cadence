use std::collections::HashSet;

use bridge_core::candidates::AlbumCandidate;
use bridge_core::groups::AlbumGroup;
use bridge_core::model::LidarrCheckState;
use bridge_core::tracklist::{SongState, TrackList};
use dioxus::prelude::*;

use crate::bridge::Waiting;
use crate::bridge::logic::{
    GroupState, SearchForm, can_collapse, candidate_text, card_state_text, check_for, check_label,
    coverage_of, edition_label, format_duration, group_label, group_state, is_folded,
    is_requestable, is_shared_credit, library_detail, other_releases_label, search_outcome,
    song_names, song_state_label, songs_text, track_state, visible_candidates,
};
use crate::bridge::review::{Action, Review};
use crate::bridge::search_bar::SearchBar;

#[component]
pub(crate) fn AlbumCard(
    group: AlbumGroup,
    revision: u64,
    page: Review,
    act: Callback<Action>,
) -> Element {
    let song_choice = use_signal(String::new);
    let edit = use_signal(|| None::<SearchForm>);
    let open_lists = use_signal(HashSet::<String>::new);
    let mut folds = page.folds;
    let busy = page.busy();
    let state = group_state(&group);
    let folded = is_folded(&group, folds.read().get(&group.id).copied());
    let unresolved = (page.show_unresolved)() && state == GroupState::Open;
    let check = check_for(&group, &page.checks.read()).cloned();
    let skipped = state == GroupState::Skipped;
    let fold_id = group.id.clone();
    let skip_id = group.id.clone();
    let label = group_label(&group);

    rsx! {
        article {
            id: "group-{group.id}",
            tabindex: "-1",
            class: if unresolved { "bridge-panel bridge-card bridge-unresolved" } else { "bridge-panel bridge-card" },
            header { class: "bridge-card-header",
                button {
                    class: "bridge-card-toggle",
                    aria_expanded: !folded,
                    onclick: move |_| {
                        folds.write().insert(fold_id.clone(), !folded);
                    },
                    span { aria_hidden: "true",
                        if folded {
                            "▸"
                        } else {
                            "▾"
                        }
                    }
                    span { class: "bridge-card-title",
                        strong { "{label}" }
                        span { class: "bridge-muted",
                            "{songs_text(group.tracks.len())} · {card_state_text(&group)}"
                        }
                    }
                }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    aria_label: if skipped { "Undo skip of {label}" } else { "Skip {label}" },
                    onclick: move |_| act.call(Action::Skip(skip_id.clone(), !skipped)),
                    if skipped {
                        "Undo skip"
                    } else {
                        "Skip"
                    }
                }
            }
            if let Some(check) = check {
                p { class: if check.state == LidarrCheckState::Downloaded { "bridge-success" } else { "bridge-warning" },
                    "Lidarr: {check_label(&check)}"
                }
            }
            if unresolved {
                p { class: "bridge-warning", "Not resolved: choose a release or skip it." }
            }
            if !folded {
                ul { class: "bridge-list",
                    for found in group.tracks.iter() {
                        li { key: "{found.position}",
                            "{found.track.name} "
                            span { class: "bridge-muted",
                                "- {found.track.artists.join(\", \")} ({format_duration(u64::from(found.track.duration_ms))})"
                            }
                            if let Some(closest) = &found.closest {
                                p { class: "bridge-muted",
                                    "Closest in Navidrome, not the same enough: {library_detail(closest)}"
                                }
                            }
                        }
                    }
                }
                if let Some(outcome) = search_outcome(&group) {
                    p { class: "bridge-warning", "{outcome}" }
                }
                if !skipped {
                    SearchBar {
                        group: group.clone(),
                        revision,
                        page,
                        act,
                        song_choice,
                        edit,
                    }
                    if !group.candidates.is_empty() {
                        Releases { group: group.clone(), page, act, open_lists }
                    }
                }
            }
        }
    }
}

#[component]
fn Releases(
    group: AlbumGroup,
    page: Review,
    act: Callback<Action>,
    open_lists: Signal<HashSet<String>>,
) -> Element {
    let mut expanded = page.expanded;
    let open = expanded.read().contains(&group.id);
    let collapsible = can_collapse(&group);
    let toggle_id = group.id.clone();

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
                    open_lists,
                }
            }
            if collapsible {
                button {
                    class: "bridge-button",
                    aria_expanded: open,
                    onclick: move |_| {
                        let mut all = expanded.write();
                        if !all.remove(&toggle_id) {
                            all.insert(toggle_id.clone());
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
    mut open_lists: Signal<HashSet<String>>,
) -> Element {
    let busy = page.busy();
    let release = candidate.musicbrainz_id.clone();
    let checked = group.selected.as_ref() == Some(&release);
    let shown = open_lists.read().contains(&release);
    let coverage = coverage_of(&group, &candidate);
    let choose = Action::Choose(group.id.clone(), Some(release.clone()));
    let load = Action::Songs {
        group: group.id.clone(),
        release: release.clone(),
        edition: None,
    };
    let toggle = release.clone();

    rsx! {
        div { class: "bridge-release",
            label { class: "bridge-choice",
                input {
                    r#type: "radio",
                    name: "release-{group.id}",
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
                        span { class: "bridge-note",
                            "Probably found: {song_names(&coverage.probable)}"
                        }
                    }
                    if !coverage.not_found.is_empty() {
                        if !coverage.found.is_empty() {
                            span { class: "bridge-note bridge-success",
                                "Found: {song_names(&coverage.found)}"
                            }
                        }
                        span { class: "bridge-note bridge-warning",
                            "Not confirmed yet (use Show songs to check): {song_names(&coverage.not_found)}"
                        }
                    }
                }
            }
            button {
                class: "bridge-button",
                disabled: busy && !shown,
                aria_expanded: shown,
                aria_label: if shown { "Hide songs of {candidate.name}" } else { "Show songs of {candidate.name}" },
                onclick: move |_| {
                    if shown {
                        open_lists.write().remove(&toggle);
                    } else {
                        open_lists.write().insert(toggle.clone());
                        act.call(load.clone());
                    }
                },
                if shown {
                    "Hide songs"
                } else {
                    "Show songs"
                }
            }
            if shown {
                Songs { group: group.id.clone(), release: release.clone(), page, act }
            }
        }
    }
}

#[component]
fn Songs(group: String, release: String, page: Review, act: Callback<Action>) -> Element {
    let busy = page.busy();
    let current = page
        .lists
        .read()
        .get(&(group.clone(), release.clone()))
        .cloned()
        .unwrap_or_default();
    let retry = Action::Songs {
        group: group.clone(),
        release: release.clone(),
        edition: None,
    };

    rsx! {
        div { class: "bridge-songs",
            if current.loading {
                p { class: "bridge-muted", role: "status", "Loading songs. Waiting for MusicBrainz." }
                Waiting {}
            }
            if let Some(message) = current.error {
                p { class: "bridge-error", role: "alert", "{message}" }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(retry.clone()),
                    "Try again"
                }
            }
            if let Some(list) = current.list {
                SongTable { list, group, release, busy, act }
            }
        }
    }
}

fn state_class(state: SongState) -> &'static str {
    match state {
        SongState::Found => "bridge-success",
        SongState::Probable => "bridge-warning",
        SongState::NotFound => "bridge-muted",
    }
}

#[component]
fn SongTable(
    list: TrackList,
    group: String,
    release: String,
    busy: bool,
    act: Callback<Action>,
) -> Element {
    rsx! {
        if list.tracks.is_empty() {
            p { class: "bridge-warning", "MusicBrainz has no song list for this release." }
        }
        if list.editions.len() > 1 {
            label { class: "bridge-field",
                "Version"
                select {
                    disabled: busy,
                    onchange: move |event| {
                        act.call(Action::Songs {
                            group: group.clone(),
                            release: release.clone(),
                            edition: Some(event.value()),
                        });
                    },
                    for edition in list.editions.iter() {
                        option {
                            key: "{edition.id}",
                            value: "{edition.id}",
                            selected: list.edition_id.as_ref() == Some(&edition.id),
                            {edition_label(edition)}
                        }
                    }
                }
                span { class: "bridge-muted", "Lidarr may download a different version." }
            }
        }
        ul { class: "bridge-list",
            for (index, song) in list.songs.iter().enumerate() {
                li { key: "{index}", class: state_class(song.state),
                    "{song_state_label(song.state)}: {song.name}"
                }
            }
        }
        if !list.tracks.is_empty() {
            div { class: "bridge-table",
                table {
                    thead {
                        tr {
                            th { scope: "col", "#" }
                            th { scope: "col", "Song" }
                            th { scope: "col", "Length" }
                            th { scope: "col", "Your playlist" }
                        }
                    }
                    tbody {
                        for (index, track) in list.tracks.iter().enumerate() {
                            tr {
                                key: "{index}",
                                class: if !track.matches.is_empty() { "bridge-highlighted" },
                                td { "{track.disc}-{track.number}" }
                                td {
                                    "{track.title} "
                                    span { class: "bridge-muted", "- {track.artist}" }
                                }
                                td {
                                    {track.length_ms.map(|ms| format_duration(u64::from(ms))).unwrap_or_default()}
                                }
                                td {
                                    if !track.matches.is_empty() {
                                        {song_state_label(track_state(track))}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
