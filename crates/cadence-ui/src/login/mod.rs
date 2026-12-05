//! Login component for Subsonic authentication

use crate::views::Route;
use dioxus::prelude::*;

#[component]
pub fn Login(on_login: EventHandler<(String, String, String)>) -> Element {
    let mut server_url = use_signal(|| "https://music-api.hoohoot.org".to_string());
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);

    rsx! {
        div { class: "view",
            div { class: "login-container",
                h2 { "Connect to Subsonic Server" }

                form {
                    class: "login-form",
                    onsubmit: move |e| {
                        e.prevent_default();
                        on_login
                            .call((
                                server_url.read().clone(),
                                username.read().clone(),
                                password.read().clone(),
                            ));
                    },

                    div { class: "form-group",
                        label { "Server URL:" }
                        input {
                            r#type: "text",
                            placeholder: "https://music-api.hoohoot.org",
                            value: "{server_url}",
                            oninput: move |e| server_url.set(e.value().clone()),
                        }
                    }

                    div { class: "form-group",
                        label { "Username:" }
                        input {
                            r#type: "text",
                            placeholder: "username",
                            value: "{username}",
                            oninput: move |e| username.set(e.value().clone()),
                        }
                    }

                    div { class: "form-group",
                        label { "Password:" }
                        input {
                            r#type: "password",
                            placeholder: "password",
                            value: "{password}",
                            oninput: move |e| password.set(e.value().clone()),
                        }
                    }

                    button { class: "submit-button", r#type: "submit", "Connect" }
                }

                if cfg!(target_arch = "wasm32") {
                    Link { to: Route::BridgeHome {}, class: "login-bridge-link", "Playlist Bridge" }
                }
            }
        }
    }
}
