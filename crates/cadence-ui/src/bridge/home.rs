use cadence_core::model::bridge::{BridgeOverview, SpotifyPlaylist};
use cadence_core::services::bridge_client::BridgeError;
use dioxus::prelude::*;

use super::logic::{bridge_state, import_label, matched_text, remove_warning, songs_text};
use super::{BridgePage, Client, Failure, connected, use_client};
use crate::components::{ItemInfo, Thumbnail};
use crate::views::Route;

#[derive(Clone, Debug, PartialEq)]
enum Working {
    Idle,
    Importing(String),
    Removing(String),
    Refreshing,
}

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Import(String, String),
    Remove(String),
    Refresh,
}

#[derive(Clone, Copy, PartialEq)]
struct Home {
    client: Client,
    working: Signal<Working>,
    error: Signal<Option<BridgeError>>,
    status: Resource<Result<bool, BridgeError>>,
    bridges: Resource<Result<Vec<BridgeOverview>, BridgeError>>,
}

impl Home {
    fn idle(self) -> bool {
        *self.working.read() == Working::Idle
    }

    fn spotify_connected(self) -> bool {
        matches!(&*self.status.read(), Some(Ok(true)))
    }

    fn finish(mut self, failure: Option<BridgeError>) {
        self.error.set(failure);
        self.working.set(Working::Idle);
        self.status.restart();
        self.bridges.restart();
    }

    fn run(mut self, command: Command) {
        if *self.working.peek() != Working::Idle {
            return;
        }
        self.working.set(match &command {
            Command::Import(id, _) => Working::Importing(id.clone()),
            Command::Remove(id) => Working::Removing(id.clone()),
            Command::Refresh => Working::Refreshing,
        });
        self.error.set(None);
        let navigator = navigator();
        spawn(async move {
            match self.perform(&command).await {
                Err(error) => self.finish(Some(error)),
                Ok(()) => {
                    if let Command::Import(id, _) = command {
                        navigator.push(Route::BridgeReview { id });
                    } else {
                        self.finish(None);
                    }
                }
            }
        });
    }

    async fn perform(self, command: &Command) -> Result<(), BridgeError> {
        let client = connected(self.client)?;
        match command {
            Command::Import(id, name) => {
                client.import_playlist(id, name).await?;
            }
            Command::Remove(id) => {
                client.remove_bridge(id).await?;
            }
            Command::Refresh => {
                client.refresh_bridges().await?;
            }
        }
        Ok(())
    }
}

#[component]
pub fn BridgeHome() -> Element {
    let client = use_client();
    let status = use_resource(move || async move {
        let status = connected(client)?.status().await?;
        Ok(status.spotify_connected)
    });
    let bridges = use_resource(move || async move { connected(client)?.bridges().await });
    let home = Home {
        client,
        working: use_signal(|| Working::Idle),
        error: use_signal(|| None),
        status,
        bridges,
    };
    let act = use_callback(move |command| home.run(command));
    let mut refreshed = use_signal(|| false);
    use_effect(move || {
        let requested = matches!(
            &*bridges.read(),
            Some(Ok(list)) if list.iter().any(|bridge| bridge.request_count > 0)
        );
        if requested && !*refreshed.peek() {
            refreshed.set(true);
            act.call(Command::Refresh);
        }
    });
    let importing = matches!(*home.working.read(), Working::Importing(_));

    rsx! {
        BridgePage { title: "Playlist Bridge",
            if let Some(error) = (home.error)() {
                Failure { error }
            }
            if importing {
                p { class: "bridge-muted", role: "status",
                    "Reading and matching the playlist. This can take a few minutes. Stay on this page."
                }
            }
            SavedPlaylists { home, act }
            SpotifyState { home }
            if home.spotify_connected() {
                SpotifyPlaylists { home, act }
            }
        }
    }
}

#[component]
fn SavedPlaylists(home: Home, act: Callback<Command>) -> Element {
    let mut bridges = home.bridges;
    let current = bridges.read().clone();

    rsx! {
        section { class: "bridge-section",
            h3 { "Your playlists in this app" }
            match current {
                None => rsx! {
                    p { class: "bridge-muted", "Loading your playlists..." }
                },
                Some(Err(error)) => rsx! {
                    Failure { error,
                        button { class: "bridge-button", onclick: move |_| bridges.restart(), "Try again" }
                    }
                },
                Some(Ok(list)) => rsx! {
                    if list.is_empty() {
                        p { class: "bridge-muted", "Nothing imported yet." }
                    } else {
                        for bridge in list {
                            SavedPlaylist { key: "{bridge.playlist_id}", home, act, bridge }
                        }
                        p { class: "bridge-muted",
                            "Each playlist keeps its own choices and downloads. Importing one again keeps them too."
                        }
                        button {
                            class: "bridge-button",
                            disabled: !home.idle(),
                            onclick: move |_| act.call(Command::Refresh),
                            if *home.working.read() == Working::Refreshing {
                                "Refreshing..."
                            } else {
                                "Refresh"
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn SavedPlaylist(home: Home, act: Callback<Command>, bridge: BridgeOverview) -> Element {
    let mut confirming = use_signal(|| false);
    let working = (home.working)();
    let idle = working == Working::Idle;
    let id = bridge.playlist_id.clone();
    let name = bridge.playlist_name.clone();
    let open = opening(&bridge);
    let remove_id = id.clone();
    let import_id = id.clone();
    let import_name = name.clone();

    rsx! {
        article { class: "bridge-panel",
            strong { "{name}" }
            p { {matched_text(&bridge)} }
            p { class: "bridge-muted", {bridge_state(&bridge)} }
            if confirming() {
                p { class: "bridge-warning", {remove_warning(&name)} }
                div { class: "bridge-actions",
                    button {
                        class: "bridge-button",
                        disabled: !idle,
                        onclick: move |_| {
                            confirming.set(false);
                            act.call(Command::Remove(remove_id.clone()));
                        },
                        "Yes, remove"
                    }
                    button { class: "bridge-button", onclick: move |_| confirming.set(false), "Keep it" }
                }
            } else {
                div { class: "bridge-actions",
                    button {
                        class: "bridge-button",
                        disabled: !idle,
                        aria_label: "Open {name}",
                        onclick: move |_| {
                            navigator().push(open.clone());
                        },
                        "Open"
                    }
                    button {
                        class: "bridge-button",
                        disabled: !idle || bridge.busy || !home.spotify_connected(),
                        aria_label: "Import again {name}",
                        onclick: move |_| act.call(Command::Import(import_id.clone(), import_name.clone())),
                        if working == Working::Importing(id.clone()) {
                            "Importing..."
                        } else {
                            "Import again"
                        }
                    }
                    button {
                        class: "bridge-button",
                        disabled: !idle || bridge.busy,
                        aria_label: "Remove {name}",
                        onclick: move |_| confirming.set(true),
                        if working == Working::Removing(id.clone()) {
                            "Removing..."
                        } else {
                            "Remove"
                        }
                    }
                }
            }
        }
    }
}

fn opening(bridge: &BridgeOverview) -> Route {
    let id = bridge.playlist_id.clone();
    if bridge.request_count > 0 {
        Route::BridgeProgress { id }
    } else {
        Route::BridgeReview { id }
    }
}

#[component]
fn SpotifyState(home: Home) -> Element {
    let mut status = home.status;
    let current = status.read().clone();

    rsx! {
        section { class: "bridge-section",
            h3 { "Spotify" }
            match current {
                None => rsx! {
                    p { class: "bridge-muted", "Checking Spotify..." }
                },
                Some(Err(error)) => rsx! {
                    Failure { error,
                        button { class: "bridge-button", onclick: move |_| status.restart(), "Try again" }
                    }
                },
                Some(Ok(true)) => rsx! {
                    p { class: "bridge-muted", "Spotify is connected." }
                },
                Some(Ok(false)) => rsx! {
                    p { class: "bridge-muted", "Spotify is not connected. Connect it to choose a playlist." }
                    ConnectSpotify { home }
                },
            }
        }
    }
}

#[component]
fn ConnectSpotify(home: Home) -> Element {
    let mut address = use_signal(|| None::<String>);
    let mut asking = use_signal(|| false);
    let mut failure = use_signal(|| None::<BridgeError>);
    let mut status = home.status;

    let connect = move |_| {
        asking.set(true);
        failure.set(None);
        spawn(async move {
            let answer = match connected(home.client) {
                Ok(client) => client.spotify_auth_url().await,
                Err(error) => Err(error),
            };
            match answer {
                Ok(login) => address.set(Some(login.url)),
                Err(error) => failure.set(Some(error)),
            }
            asking.set(false);
        });
    };

    rsx! {
        if let Some(error) = failure() {
            Failure { error }
        }
        if let Some(url) = address() {
            p { class: "bridge-muted", "Log in to Spotify in your browser, then return here and check again." }
            div { class: "bridge-actions",
                a {
                    class: "bridge-button",
                    href: "{url}",
                    target: "_blank",
                    rel: "noopener noreferrer",
                    "Open Spotify in your browser"
                }
                button {
                    class: "bridge-button",
                    onclick: move |_| {
                        address.set(None);
                        status.restart();
                    },
                    "Check again"
                }
            }
        } else {
            button {
                class: "bridge-button",
                disabled: asking(),
                onclick: connect,
                if asking() {
                    "Preparing..."
                } else {
                    "Connect Spotify"
                }
            }
        }
    }
}

#[component]
fn SpotifyPlaylists(home: Home, act: Callback<Command>) -> Element {
    let mut playlists = use_resource(move || async move {
        let answer = connected(home.client)?.playlists().await;
        if answer.is_err() {
            let mut status = home.status;
            status.restart();
        }
        answer
    });
    let current = playlists.read().clone();
    let known: Vec<String> = match &*home.bridges.read() {
        Some(Ok(list)) => list.iter().map(|b| b.playlist_id.clone()).collect(),
        _ => Vec::new(),
    };

    rsx! {
        section { class: "bridge-section",
            h3 { "Spotify playlists" }
            match current {
                None => rsx! {
                    p { class: "bridge-muted", "Loading your Spotify playlists..." }
                },
                Some(Err(error)) => rsx! {
                    Failure { error,
                        button { class: "bridge-button", onclick: move |_| playlists.restart(), "Try again" }
                    }
                },
                Some(Ok(list)) => rsx! {
                    if list.is_empty() {
                        p { class: "bridge-muted", "No playlists found. Create one in Spotify, then try again." }
                        button { class: "bridge-button", onclick: move |_| playlists.restart(), "Try again" }
                    }
                    for playlist in list {
                        SpotifyRow {
                            key: "{playlist.id}",
                            home,
                            act,
                            existing: known.contains(&playlist.id),
                            playlist,
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn SpotifyRow(
    home: Home,
    act: Callback<Command>,
    playlist: SpotifyPlaylist,
    existing: bool,
) -> Element {
    let working = (home.working)();
    let importing = working == Working::Importing(playlist.id.clone());
    let label = import_label(existing);
    let id = playlist.id.clone();
    let name = playlist.name.clone();

    rsx! {
        article { class: "bridge-panel bridge-row",
            if let Some(image) = &playlist.image_url {
                Thumbnail { size: 48, name: "", src: "{image}" }
            }
            ItemInfo {
                primary: playlist.name.clone(),
                secondary: songs_text(playlist.track_count as usize),
            }
            button {
                class: "bridge-button",
                disabled: working != Working::Idle,
                aria_label: "{label} {playlist.name}",
                onclick: move |_| act.call(Command::Import(id.clone(), name.clone())),
                if importing {
                    "Importing..."
                } else {
                    "{label}"
                }
            }
        }
    }
}
