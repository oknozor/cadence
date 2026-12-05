mod album_card;
mod home;
mod logic;
mod review;
mod search_bar;
mod track_list;

pub use home::BridgeHome;
pub use review::BridgeReview;

use cadence_core::hooks::use_bridge_settings;
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use crate::components::{BackButton, VerticalScroller};
use crate::views::Route;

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
