use cadence_core::model::bridge::{AlbumGroup, SearchMode};
use dioxus::prelude::*;

use super::logic::{
    SearchForm, can_search_form, can_search_reference, edited_search, lidarr_link, plain_search,
    reference_search, search_form,
};
use super::review::{Action, Review, Work};

#[component]
pub(super) fn SearchBar(group: AlbumGroup, page: Review, act: Callback<Action>) -> Element {
    let mut song_choice = use_signal(String::new);
    let mut edit = use_signal(|| None::<SearchForm>);
    let mut reference = use_signal(String::new);
    let busy = page.busy();
    let id = group.spotify_album_id.clone();
    let searching = *page.work.read() == Work::Searching(id.clone());
    let editing = edit.read().is_some();
    let chosen = group.selected_candidate_id.is_some();
    let link = lidarr_link(&group, page.links.read().get(&id)).map(str::to_string);
    let by_song = {
        let id = id.clone();
        move |_| {
            let request = plain_search(SearchMode::Song, &song_choice.peek());
            act.call(Action::Search(id.clone(), request));
        }
    };
    let by_album = Action::Search(id.clone(), plain_search(SearchMode::Album, ""));
    let by_artist = Action::Search(id.clone(), plain_search(SearchMode::Artist, ""));
    let open_lidarr = Action::OpenLidarr(id.clone());
    let by_reference = {
        let id = id.clone();
        move |_| {
            let request = reference_search(&reference.peek());
            act.call(Action::Search(id.clone(), request));
        }
    };
    let clear = Action::Choose(id, None);
    let toggle_edit = {
        let group = group.clone();
        move |_| {
            let next = if edit.peek().is_some() {
                None
            } else {
                Some(search_form(&group, &song_choice.peek()))
            };
            edit.set(next);
        }
    };

    rsx! {
        div { class: "bridge-section",
            if group.tracks.len() > 1 {
                label { class: "bridge-field",
                    "Song to search"
                    select {
                        disabled: busy,
                        onchange: move |event| song_choice.set(event.value()),
                        option { value: "", selected: song_choice().is_empty(), "All songs" }
                        for found in group.tracks.iter() {
                            option {
                                key: "{found.position}",
                                value: "{found.spotify_track.id}",
                                selected: song_choice() == found.spotify_track.id,
                                "{found.spotify_track.name}"
                            }
                        }
                    }
                }
            }
            div { class: "bridge-actions",
                button { class: "bridge-button", disabled: busy, onclick: by_song, "Search by song" }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(by_album.clone()),
                    "Search by album"
                }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(by_artist.clone()),
                    "Search by artist"
                }
                button {
                    class: "bridge-button",
                    disabled: busy || !chosen,
                    title: if !chosen { "Choose a release first." },
                    onclick: move |_| act.call(open_lidarr.clone()),
                    "Open in Lidarr"
                }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    aria_expanded: editing,
                    onclick: toggle_edit,
                    "Edit search"
                }
                if chosen {
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| act.call(clear.clone()),
                        "Clear choice"
                    }
                }
            }
            if let Some(url) = link {
                a {
                    class: "bridge-button",
                    href: "{url}",
                    target: "_blank",
                    rel: "noopener noreferrer",
                    "Open the Lidarr page"
                }
            }
            SearchField {
                label: "MusicBrainz release ID or link",
                value: reference(),
                on_input: move |value| reference.set(value),
            }
            button {
                class: "bridge-button",
                disabled: busy || !can_search_reference(&reference.read()),
                onclick: by_reference,
                "Search by MusicBrainz ID"
            }
            if let Some(form) = edit() {
                EditSearch { group: group.clone(), form, busy, act, edit }
            }
            if searching {
                p { class: "bridge-muted", role: "status", "Searching..." }
            }
        }
    }
}

#[component]
fn EditSearch(
    group: AlbumGroup,
    form: SearchForm,
    busy: bool,
    act: Callback<Action>,
    mut edit: Signal<Option<SearchForm>>,
) -> Element {
    let id = group.spotify_album_id.clone();
    let by_song = Action::Search(id.clone(), edited_search(SearchMode::Song, &form));
    let by_album = Action::Search(id, edited_search(SearchMode::Album, &form));
    let refill = {
        let group = group.clone();
        move |event: FormEvent| {
            let mut next = search_form(&group, &event.value());
            if let Some(current) = edit.peek().as_ref() {
                next.album = current.album.clone();
            }
            edit.set(Some(next));
        }
    };

    rsx! {
        div { class: "bridge-panel",
            if group.tracks.len() > 1 {
                label { class: "bridge-field",
                    "Song from your playlist"
                    select { disabled: busy, onchange: refill,
                        for found in group.tracks.iter() {
                            option {
                                key: "{found.position}",
                                value: "{found.spotify_track.id}",
                                selected: form.track_id == found.spotify_track.id,
                                "{found.spotify_track.name}"
                            }
                        }
                    }
                }
            }
            SearchField {
                label: "Artist (may be empty)",
                value: form.artist.clone(),
                on_input: move |value| {
                    if let Some(form) = edit.write().as_mut() {
                        form.artist = value;
                    }
                },
            }
            SearchField {
                label: "Song",
                value: form.title.clone(),
                on_input: move |value| {
                    if let Some(form) = edit.write().as_mut() {
                        form.title = value;
                    }
                },
            }
            SearchField {
                label: "Album",
                value: form.album.clone(),
                on_input: move |value| {
                    if let Some(form) = edit.write().as_mut() {
                        form.album = value;
                    }
                },
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy || !can_search_form(SearchMode::Song, &form),
                    onclick: move |_| act.call(by_song.clone()),
                    "Search this song"
                }
                button {
                    class: "bridge-button",
                    disabled: busy || !can_search_form(SearchMode::Album, &form),
                    onclick: move |_| act.call(by_album.clone()),
                    "Search this album"
                }
            }
        }
    }
}

#[component]
fn SearchField(label: String, value: String, on_input: EventHandler<String>) -> Element {
    rsx! {
        label { class: "bridge-field",
            "{label}"
            input {
                value: "{value}",
                maxlength: "300",
                oninput: move |event| on_input.call(event.value()),
            }
        }
    }
}
