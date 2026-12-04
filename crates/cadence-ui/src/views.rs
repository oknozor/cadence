use crate::bridge::home::BridgeHome;
use crate::bridge::playlists::BridgePlaylists;
use crate::bridge::{BridgeConfirm, BridgeLayout, BridgeProgress, BridgeReview, BridgeSync};
use crate::login::Login;
use crate::navigation::navbar::Navbar;
use album::AlbumView;
use artist::ArtistView;
use dioxus::prelude::*;
use home::Home;
use library::LibraryView;
use now_playing::NowPlayingView;
use search::SearchView;
use settings::SettingsView;
#[cfg(target_os = "android")]
use shazam::ShazamView;

mod album;
mod artist;
mod home;
mod library;
mod now_playing;
mod search;
mod settings;
#[cfg(target_os = "android")]
mod shazam;

#[derive(Debug, Clone, Routable, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Route {
    #[layout(PlayerGate)]
    #[layout(WebNavbar)]
    #[route("/")]
    Home { },

    #[route("/now-playing")]
    NowPlayingView { },

    #[route("/search")]
    SearchView { },

    #[route("/library")]
    LibraryView { },

    #[route("/album/:id")]
    AlbumView { id: String },

    #[route("/artist/:id")]
    ArtistView { id: String },

    #[route("/settings")]
    SettingsView { },

    #[cfg(target_os = "android")]
    #[route("/shazam")]
    ShazamView { },

    #[end_layout]
    #[end_layout]
    #[layout(BridgeLayout)]
    #[route("/bridge")]
    BridgeHome { },

    #[route("/bridge/playlists")]
    BridgePlaylists { },

    #[route("/bridge/import/:id")]
    BridgeReview { id: String },

    #[route("/bridge/import/:id/confirm")]
    BridgeConfirm { id: String },

    #[route("/bridge/import/:id/progress")]
    BridgeProgress { id: String },

    #[route("/bridge/import/:id/sync")]
    BridgeSync { id: String },
}

#[derive(Clone, Copy)]
pub struct PlayerSession {
    pub logged_in: Signal<bool>,
    pub on_login: EventHandler<(String, String, String)>,
}

#[component]
fn PlayerGate() -> Element {
    let session = use_context::<PlayerSession>();

    rsx! {
        if (session.logged_in)() {
            Outlet::<Route> {}
        } else {
            Login { on_login: session.on_login }
        }
    }
}

#[component]
pub fn WebNavbar() -> Element {
    rsx! {
        div { class: "view", Outlet::<Route> {} }
        Navbar {}
    }
}
