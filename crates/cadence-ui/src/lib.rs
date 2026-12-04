pub mod bridge;
pub mod components;
pub mod login;
pub mod navigation;
pub mod views;

use dioxus::prelude::*;
pub const UI_CSS: Asset = asset!("/assets/ui.scss");
pub const BRIDGE_CSS: Asset = asset!("/assets/bridge.scss");
