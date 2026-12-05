use bridge_core::model::{ImportRequest, ImportSummary};
use chrono::Local;
use dioxus::prelude::*;

use crate::bridge::logic::{
    Working, can_import, can_remove, import_counts_text, import_status_text, login_text,
    next_route, remove_warning, source_label,
};
use crate::bridge::{ConnectSpotify, Waiting, api, import_and_review};
use crate::components::ItemInfo;
use crate::views::Route;

#[component]
pub fn BridgeHome() -> Element {
    let mut imports = use_resource(api::imports);
    let mut status = use_resource(api::spotify_status);
    let working = use_signal(|| Working::Idle);
    let error = use_signal(|| None::<String>);
    let connected = matches!(status(), Some(Ok(status)) if status.connected);

    rsx! {
        if let Some(message) = error() {
            p { class: "bridge-error", role: "alert", "{message}" }
        }
        section { class: "bridge-section",
            h2 { "Your imports" }
            match imports() {
                None => rsx! {
                    p { class: "bridge-muted", "Loading your imports..." }
                },
                Some(Err(failure)) => rsx! {
                    p { class: "bridge-error", role: "alert", "{failure.message}" }
                    button { class: "bridge-button", onclick: move |_| imports.restart(), "Try again" }
                },
                Some(Ok(list)) => rsx! {
                    if list.is_empty() {
                        p { class: "bridge-muted", "Nothing imported yet. Connect a source, then choose a playlist." }
                    }
                    for summary in list {
                        ImportRow {
                            key: "{summary.id}",
                            summary,
                            connected,
                            working,
                            error,
                            on_changed: move |_| {
                                imports.restart();
                                status.restart();
                            },
                        }
                    }
                },
            }
            if matches!(working(), Working::Importing(_)) {
                p { class: "bridge-muted", role: "status",
                    "Reading and matching the playlist. This can take a few minutes. Stay on this page."
                }
                Waiting {}
            }
        }
        section { class: "bridge-section",
            h2 { "Sources" }
            div { class: "bridge-panel",
                strong { "Spotify" }
                match status() {
                    None => rsx! {
                        p { class: "bridge-muted", "Checking Spotify..." }
                    },
                    Some(Err(failure)) => rsx! {
                        p { class: "bridge-error", role: "alert", "{failure.message}" }
                        button { class: "bridge-button", onclick: move |_| status.restart(), "Try again" }
                    },
                    Some(Ok(current)) => rsx! {
                        p { class: "bridge-muted", {login_text(&current, &Local)} }
                        div { class: "bridge-actions",
                            if current.connected {
                                Link { to: Route::BridgePlaylists {}, class: "bridge-button", "Choose a playlist" }
                            } else {
                                ConnectSpotify { working, error }
                            }
                        }
                    },
                }
            }
            p { class: "bridge-muted", "More sources, such as Deezer, will come later." }
        }
        section { class: "bridge-section bridge-muted",
            p { "Library: hoohoot Navidrome" }
            p { "Downloads: hoohoot Lidarr" }
        }
    }
}

#[component]
fn ImportRow(
    summary: ImportSummary,
    connected: bool,
    mut working: Signal<Working>,
    mut error: Signal<Option<String>>,
    on_changed: EventHandler<()>,
) -> Element {
    let navigator = use_navigator();
    let mut confirming = use_signal(|| false);
    let current = working();
    let importing = current == Working::Importing(summary.source_playlist_id.clone());
    let removing = current == Working::Removing(summary.id.clone());
    let target = next_route(&summary);
    let request = ImportRequest {
        source: summary.source.clone(),
        playlist_id: summary.source_playlist_id.clone(),
    };
    let id = summary.id.clone();

    rsx! {
        article { class: "bridge-panel",
            ItemInfo {
                primary: summary.name.clone(),
                secondary: format!("{}: {}", source_label(&summary.source), import_counts_text(&summary)),
            }
            p { {import_status_text(&summary)} }
            if confirming() {
                p { class: "bridge-warning", {remove_warning(&summary.name)} }
                div { class: "bridge-actions",
                    button {
                        class: "bridge-button bridge-danger",
                        disabled: !can_remove(&current),
                        onclick: move |_| {
                            let id = id.clone();
                            async move {
                                working.set(Working::Removing(id.clone()));
                                error.set(None);
                                let answer = api::remove_import(&id).await;
                                working.set(Working::Idle);
                                confirming.set(false);
                                if let Err(failure) = answer {
                                    error.set(Some(failure.message));
                                }
                                on_changed.call(());
                            }
                        },
                        if removing {
                            "Removing..."
                        } else {
                            "Yes, remove"
                        }
                    }
                    button {
                        class: "bridge-button",
                        disabled: !can_remove(&current),
                        onclick: move |_| confirming.set(false),
                        "Keep it"
                    }
                }
            } else {
                div { class: "bridge-actions",
                    button {
                        class: "bridge-button",
                        disabled: current != Working::Idle,
                        aria_label: "Open {summary.name}",
                        onclick: move |_| {
                            navigator.push(target.clone());
                        },
                        "Open"
                    }
                    button {
                        class: "bridge-button",
                        disabled: !can_import(connected, &current),
                        title: if !connected { "Connect Spotify first." },
                        aria_label: "Import again {summary.name}",
                        onclick: move |_| {
                            let request = request.clone();
                            async move {
                                if !import_and_review(request, working, error, navigator).await {
                                    on_changed.call(());
                                }
                            }
                        },
                        if importing {
                            "Importing..."
                        } else {
                            "Import again"
                        }
                    }
                    button {
                        class: "bridge-button",
                        disabled: !can_remove(&current),
                        aria_label: "Remove {summary.name}",
                        onclick: move |_| confirming.set(true),
                        "Remove"
                    }
                }
            }
        }
    }
}
