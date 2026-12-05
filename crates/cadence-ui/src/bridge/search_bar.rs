use bridge_core::groups::{AlbumGroup, SearchMode};
use dioxus::prelude::*;

use crate::bridge::Waiting;
use crate::bridge::logic::{
    SearchForm, can_search_form, chosen_song, edited_search, plain_search, search_form,
};
use crate::bridge::review::{Action, Review, Work};

#[component]
pub(crate) fn SearchBar(
    group: AlbumGroup,
    revision: u64,
    page: Review,
    act: Callback<Action>,
    mut song_choice: Signal<String>,
    mut edit: Signal<Option<SearchForm>>,
) -> Element {
    let mut reference = use_signal(String::new);
    let busy = page.busy();
    let work = (page.work)();
    let searching = work == Work::Searching(group.id.clone());
    let editing = edit.read().is_some();
    let link = (page.lidarr_link)()
        .filter(|(id, _)| id == &group.id)
        .map(|(_, url)| url);
    let chosen = group.selected.is_some();
    let by_song = {
        let group = group.clone();
        move |_| {
            let mut request = plain_search(SearchMode::Song, revision);
            request.track_id = chosen_song(&group, &song_choice());
            act.call(Action::Search(group.id.clone(), request));
        }
    };
    let by_album = Action::Search(group.id.clone(), plain_search(SearchMode::Album, revision));
    let by_artist = Action::Search(group.id.clone(), plain_search(SearchMode::Artist, revision));
    let by_reference = {
        let id = group.id.clone();
        move |_| {
            let mut request = plain_search(SearchMode::MusicBrainzId, revision);
            request.mbid = Some(reference().trim().to_string());
            act.call(Action::Search(id.clone(), request));
        }
    };
    let open_lidarr = Action::OpenLidarr(group.id.clone());
    let clear = Action::Choose(group.id.clone(), None);
    let toggle_edit = {
        let group = group.clone();
        move |_| {
            let next = if edit.peek().is_some() {
                None
            } else {
                Some(search_form(&group, Some(song_choice.peek().as_str())))
            };
            edit.set(next);
        }
    };

    rsx! {
        div { class: "bridge-search",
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
                                value: "{found.track.id}",
                                selected: song_choice() == found.track.id,
                                "{found.track.name}"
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
                    if work == Work::OpeningLidarr {
                        "Opening Lidarr..."
                    } else {
                        "Open in Lidarr"
                    }
                }
            }
            if let Some(url) = link {
                a { href: "{url}", target: "_blank", rel: "noopener noreferrer", "Open the Lidarr page" }
            }
            label { class: "bridge-field",
                "MusicBrainz release ID or link"
                input {
                    value: "{reference}",
                    maxlength: "300",
                    oninput: move |event| reference.set(event.value()),
                }
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy || reference.read().trim().is_empty(),
                    onclick: by_reference,
                    "Search by MusicBrainz ID"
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
            if let Some(form) = edit() {
                EditSearch { group: group.clone(), form, revision, busy, act, edit }
            }
            if searching {
                p { class: "bridge-muted", role: "status", "Searching. Waiting for MusicBrainz." }
                Waiting {}
            }
        }
    }
}

#[component]
fn EditSearch(
    group: AlbumGroup,
    form: SearchForm,
    revision: u64,
    busy: bool,
    act: Callback<Action>,
    mut edit: Signal<Option<SearchForm>>,
) -> Element {
    let by_song = Action::Search(
        group.id.clone(),
        edited_search(SearchMode::Song, &form, revision),
    );
    let by_album = Action::Search(
        group.id.clone(),
        edited_search(SearchMode::Album, &form, revision),
    );
    let refill = {
        let group = group.clone();
        move |event: FormEvent| {
            let album = edit.peek().as_ref().map(|form| form.album.clone());
            let mut next = search_form(&group, Some(&event.value()));
            if let Some(album) = album {
                next.album = album;
            }
            edit.set(Some(next));
        }
    };

    rsx! {
        div { class: "bridge-songs",
            if group.tracks.len() > 1 {
                label { class: "bridge-field",
                    "Song from your playlist"
                    select { disabled: busy, onchange: refill,
                        for found in group.tracks.iter() {
                            option {
                                key: "{found.position}",
                                value: "{found.track.id}",
                                selected: form.track_id == found.track.id,
                                "{found.track.name}"
                            }
                        }
                    }
                }
            }
            label { class: "bridge-field",
                "Artist (may be empty)"
                input {
                    value: "{form.artist}",
                    maxlength: "300",
                    oninput: move |event| {
                        if let Some(form) = edit.write().as_mut() {
                            form.artist = event.value();
                        }
                    },
                }
            }
            label { class: "bridge-field",
                "Song"
                input {
                    value: "{form.title}",
                    maxlength: "300",
                    oninput: move |event| {
                        if let Some(form) = edit.write().as_mut() {
                            form.title = event.value();
                        }
                    },
                }
            }
            label { class: "bridge-field",
                "Album"
                input {
                    value: "{form.album}",
                    maxlength: "300",
                    oninput: move |event| {
                        if let Some(form) = edit.write().as_mut() {
                            form.album = event.value();
                        }
                    },
                }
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
