mod album_card;
pub mod api;
mod confirm;
pub mod home;
pub mod logic;
pub mod playlists;
mod progress;
mod review;
mod search_bar;
mod sync;

pub use confirm::BridgeConfirm;
pub use progress::BridgeProgress;
pub use review::BridgeReview;
pub use sync::BridgeSync;

use bridge_core::model::ImportRequest;
use dioxus::prelude::*;
use dioxus::router::Navigator;

use crate::BRIDGE_CSS;
use crate::components::{BackIcon, Progress, ProgressIndicator, VerticalScroller};
use crate::views::Route;
use logic::Working;

const NOT_OPENED: &str = "Spotify could not be opened. Reload the page and try again.";

#[component]
pub fn BridgeLayout() -> Element {
    let me = use_resource(api::me);
    let who = match me() {
        Some(Ok(me)) => format!("Signed in as {}", me.username),
        Some(Err(error)) => error.message,
        None => String::new(),
    };

    rsx! {
        document::Link { rel: "stylesheet", href: BRIDGE_CSS }
        div { class: "bridge",
            header { class: "bridge-header",
                Link { to: Route::Home {}, class: "bridge-button bridge-back",
                    span { aria_hidden: "true",
                        BackIcon { size: 16 }
                    }
                    "Cadence player"
                }
                Link { to: Route::BridgeHome {}, class: "bridge-title", "Playlist Bridge" }
                span { class: "bridge-muted bridge-who", "{who}" }
            }
            VerticalScroller {
                main { class: "bridge-main", Outlet::<Route> {} }
            }
        }
    }
}

#[component]
pub(crate) fn BackToImports() -> Element {
    rsx! {
        Link { to: Route::BridgeHome {}, class: "bridge-muted bridge-back",
            span { aria_hidden: "true",
                BackIcon { size: 16 }
            }
            "Back to your imports"
        }
    }
}

#[component]
pub(crate) fn Waiting() -> Element {
    rsx! {
        div { class: "progress-container", aria_hidden: "true",
            Progress { class: "progress", value: None::<f64>,
                ProgressIndicator { class: "progress-indicator" }
            }
        }
    }
}

#[component]
pub(crate) fn ConnectSpotify(
    mut working: Signal<Working>,
    mut error: Signal<Option<String>>,
) -> Element {
    let navigator = use_navigator();

    rsx! {
        button {
            class: "bridge-button",
            disabled: working() != Working::Idle,
            onclick: move |_| async move {
                working.set(Working::Connecting);
                error.set(None);
                match api::spotify_login().await {
                    Ok(login) => {
                        let target = NavigationTarget::<Route>::External(login.url);
                        if navigator.push(target).is_some() {
                            error.set(Some(NOT_OPENED.to_string()));
                        }
                    }
                    Err(failure) => error.set(Some(failure.message)),
                }
                working.set(Working::Idle);
            },
            if working() == Working::Connecting {
                "Opening Spotify..."
            } else {
                "Connect Spotify"
            }
        }
    }
}

pub(crate) async fn import_and_review(
    request: ImportRequest,
    mut working: Signal<Working>,
    mut error: Signal<Option<String>>,
    navigator: Navigator,
) -> bool {
    working.set(Working::Importing(request.playlist_id.clone()));
    error.set(None);
    let answer = api::create_import(&request).await;
    working.set(Working::Idle);
    match answer {
        Ok(import) => {
            navigator.push(Route::BridgeReview { id: import.id });
            true
        }
        Err(failure) => {
            error.set(Some(failure.message));
            false
        }
    }
}
