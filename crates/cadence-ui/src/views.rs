use crate::bridge::{BridgeConfirm, BridgeHome, BridgeProgress, BridgeReview, BridgeSync};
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

    #[route("/bridge")]
    BridgeHome { },

    #[route("/bridge/review/:id")]
    BridgeReview { id: String },

    #[route("/bridge/confirm/:id")]
    BridgeConfirm { id: String },

    #[route("/bridge/progress/:id")]
    BridgeProgress { id: String },

    #[route("/bridge/sync/:id")]
    BridgeSync { id: String },

    #[cfg(target_os = "android")]
    #[route("/shazam")]
    ShazamView { },
}

#[component]
pub fn WebNavbar() -> Element {
    rsx! {
        div { class: "view", Outlet::<Route> {} }
        Navbar {}
    }
}
