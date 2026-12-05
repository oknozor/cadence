mod album_card;
mod confirm;
mod flow;
mod home;
mod logic;
mod progress;
mod review;
mod search_bar;
mod sync;
mod track_list;

pub use confirm::BridgeConfirm;
pub use home::BridgeHome;
pub use progress::BridgeProgress;
pub use review::BridgeReview;
pub use sync::BridgeSync;

use cadence_core::hooks::use_bridge_settings;
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use crate::components::{BackButton, VerticalScroller};
use crate::views::Route;

const NOT_IMPORTED: &str = "This playlist is not imported. Import it from your playlists.";

type Client = Signal<Result<BridgeClient, BridgeError>>;

fn use_client() -> Client {
    let settings = use_bridge_settings();
    use_signal(move || BridgeClient::new(&settings.peek()))
}

fn connected(client: Client) -> Result<BridgeClient, BridgeError> {
    client.peek().clone()
}

#[component]
fn BridgePage(title: String, children: Element) -> Element {
    rsx! {
        BackButton {}
        div { class: "bridge-view",
            div { class: "bridge-header",
                h2 { "{title}" }
            }
            VerticalScroller {
                div { class: "bridge-content", {children} }
            }
        }
    }
}

#[component]
fn Failure(error: BridgeError, children: Element) -> Element {
    rsx! {
        div { class: "bridge-error", role: "alert",
            p { "{error.message}" }
            div { class: "bridge-actions",
                if logic::points_to_settings(&error) {
                    Link { to: Route::SettingsView {}, class: "bridge-button", "Open Settings" }
                }
                {children}
            }
        }
    }
}

#[component]
fn Steps(id: String) -> Element {
    let review = Route::BridgeReview { id: id.clone() };
    let confirm = Route::BridgeConfirm { id: id.clone() };
    let progress = Route::BridgeProgress { id: id.clone() };
    let sync = Route::BridgeSync { id };

    rsx! {
        nav { class: "bridge-actions",
            Link { to: Route::BridgeHome {}, class: "bridge-button", "Playlists" }
            Link { to: review, class: "bridge-button", "Review" }
            Link { to: confirm, class: "bridge-button", "Confirm" }
            Link { to: progress, class: "bridge-button", "Progress" }
            Link { to: sync, class: "bridge-button", "Sync" }
        }
    }
}

#[component]
fn Lines(title: String, lines: Vec<String>) -> Element {
    if lines.is_empty() {
        return rsx! {};
    }

    rsx! {
        div { class: "bridge-section",
            h4 { "{title}" }
            ul { class: "bridge-list",
                for (index, line) in lines.into_iter().enumerate() {
                    li { key: "{index}", "{line}" }
                }
            }
        }
    }
}
