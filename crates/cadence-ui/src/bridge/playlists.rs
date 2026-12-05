use bridge_core::model::{ImportRequest, ImportSummary, SourcePlaylist};
use dioxus::prelude::*;

use crate::bridge::logic::{
    Working, can_import, find_import, import_label, next_route, songs_text,
};
use crate::bridge::{BackToImports, ConnectSpotify, Waiting, api, import_and_review};
use crate::components::{ItemInfo, ItemRow, Thumbnail};

const SPOTIFY: &str = "spotify";
const UNAUTHORIZED: u16 = 401;

#[component]
pub fn BridgePlaylists() -> Element {
    let mut playlists = use_resource(api::spotify_playlists);
    let mut imports = use_resource(api::imports);
    let working = use_signal(|| Working::Idle);
    let error = use_signal(|| None::<String>);
    let known = match imports() {
        Some(Ok(list)) => list,
        _ => Vec::new(),
    };

    rsx! {
        section { class: "bridge-section",
            BackToImports {}
            h2 { "Choose a playlist" }
            if let Some(message) = error() {
                p { class: "bridge-error", role: "alert", "{message}" }
            }
            if matches!(working(), Working::Importing(_)) {
                p { class: "bridge-muted", role: "status",
                    "Reading and matching the playlist. This can take a few minutes. Stay on this page."
                }
                Waiting {}
            }
            if let Some(Err(failure)) = imports() {
                p { class: "bridge-error", role: "alert", "{failure.message}" }
                button { class: "bridge-button", onclick: move |_| imports.restart(), "Try again" }
            }
            match playlists() {
                None => rsx! {
                    p { class: "bridge-muted", "Loading your Spotify playlists..." }
                },
                Some(Err(failure)) => rsx! {
                    p { class: "bridge-error", role: "alert", "{failure.message}" }
                    div { class: "bridge-actions",
                        if failure.status == UNAUTHORIZED {
                            ConnectSpotify { working, error }
                        }
                        button { class: "bridge-button", onclick: move |_| playlists.restart(), "Try again" }
                    }
                },
                Some(Ok(list)) => rsx! {
                    if list.is_empty() {
                        p { class: "bridge-muted", "No playlists found. Create one in Spotify, then reload this page." }
                    }
                    for playlist in list {
                        PlaylistRow {
                            key: "{playlist.id}",
                            existing: find_import(&known, &playlist.id).cloned(),
                            playlist,
                            working,
                            error,
                            on_failed: move |_| {
                                playlists.restart();
                                imports.restart();
                            },
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn PlaylistRow(
    playlist: SourcePlaylist,
    existing: Option<ImportSummary>,
    working: Signal<Working>,
    error: Signal<Option<String>>,
    on_failed: EventHandler<()>,
) -> Element {
    let navigator = use_navigator();
    let current = working();
    let importing = current == Working::Importing(playlist.id.clone());
    let label = import_label(existing.as_ref());
    let target = existing.as_ref().map(next_route);
    let request = ImportRequest {
        source: SPOTIFY.to_string(),
        playlist_id: playlist.id.clone(),
    };

    rsx! {
        article { class: "bridge-panel bridge-playlist",
            ItemRow {
                thumbnail: rsx! {
                    if let Some(image) = &playlist.image_url {
                        Thumbnail { size: 48, name: "", src: "{image}" }
                    }
                },
                content: rsx! {
                    ItemInfo {
                        primary: playlist.name.clone(),
                        secondary: songs_text(playlist.track_count as usize),
                    }
                },
                action: rsx! {
                    div { class: "bridge-actions",
                        if let Some(target) = target {
                            button {
                                class: "bridge-button",
                                disabled: current != Working::Idle,
                                aria_label: "Open {playlist.name}",
                                onclick: move |_| {
                                    navigator.push(target.clone());
                                },
                                "Open"
                            }
                        }
                        button {
                            class: "bridge-button",
                            disabled: !can_import(true, &current),
                            aria_label: "{label} {playlist.name}",
                            onclick: move |_| {
                                let request = request.clone();
                                async move {
                                    if !import_and_review(request, working, error, navigator).await {
                                        on_failed.call(());
                                    }
                                }
                            },
                            if importing {
                                "Importing..."
                            } else {
                                "{label}"
                            }
                        }
                    }
                },
                callback: move |_| {},
            }
        }
    }
}
