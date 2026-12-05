use std::time::Duration;

use cadence_core::model::bridge::{AlbumRequest, AlbumRequestStatus, SessionView};
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use super::flow::{
    can_resume, can_retry, file_count_text, needs_polling, refused, request_status_label,
    request_step_label, retry_warning,
};
use super::{BridgePage, Client, Failure, NOT_IMPORTED, Steps, connected, use_client};
use crate::views::Route;

const POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Resume,
    Retry(String),
}

#[derive(Clone, Copy, PartialEq)]
struct Progress {
    client: Client,
    id: Signal<String>,
    session: Signal<Option<SessionView>>,
    loaded: Signal<bool>,
    busy: Signal<bool>,
    error: Signal<Option<BridgeError>>,
    poll_error: Signal<Option<BridgeError>>,
}

impl Progress {
    fn target(self) -> Result<(BridgeClient, String), BridgeError> {
        Ok((connected(self.client)?, self.id.peek().clone()))
    }

    fn unfinished(self) -> bool {
        self.session
            .peek()
            .as_ref()
            .is_some_and(|session| needs_polling(&session.requested_albums, session.requesting))
    }

    fn keep(mut self, requests: Vec<AlbumRequest>) {
        if let Some(session) = self.session.write().as_mut() {
            session.requested_albums = requests;
        }
    }

    async fn read(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let session = client.session(&id).await?;
        let imported = session.is_some();
        self.session.set(session);
        self.loaded.set(true);
        if imported {
            self.keep(client.request_status(&id).await?);
        }
        Ok(())
    }

    async fn poll(mut self) {
        loop {
            let again = match self.read().await {
                Ok(()) => {
                    self.poll_error.set(None);
                    self.unfinished()
                }
                Err(error) => {
                    let again = !refused(&error) && self.unfinished();
                    self.poll_error.set(Some(error));
                    again
                }
            };
            if !again {
                return;
            }
            dioxus_sdk::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn perform(self, action: Action) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let requests = match action {
            Action::Resume => client.resume(&id).await?,
            Action::Retry(release) => client.retry_search(&id, &release).await?,
        };
        self.keep(requests);
        Ok(())
    }
}

#[component]
pub fn BridgeProgress(id: String) -> Element {
    let page = Progress {
        client: use_client(),
        id: use_signal(|| id.clone()),
        session: use_signal(|| None),
        loaded: use_signal(|| false),
        busy: use_signal(|| false),
        error: use_signal(|| None),
        poll_error: use_signal(|| None),
    };
    let mut polling = use_future(move || page.poll());
    let act = use_callback(move |action: Action| {
        let mut page = page;
        if *page.busy.peek() {
            return;
        }
        page.busy.set(true);
        page.error.set(None);
        spawn(async move {
            match page.perform(action).await {
                Ok(()) => polling.restart(),
                Err(error) => page.error.set(Some(error)),
            }
            page.busy.set(false);
        });
    });
    let busy = (page.busy)();
    let session = page.session.read().clone();
    let idle = session
        .as_ref()
        .is_some_and(|s| !needs_polling(&s.requested_albums, s.requesting));
    let stalled = page.poll_error.read().is_some();

    rsx! {
        BridgePage { title: "Progress",
            Steps { id: id.clone() }
            if let Some(error) = (page.error)() {
                Failure { error }
            }
            if let Some(error) = (page.poll_error)() {
                Failure { error }
            }
            if idle || stalled {
                button { class: "bridge-button", onclick: move |_| polling.restart(), "Reload" }
            }
            match session {
                None => rsx! {
                    if (page.loaded)() {
                        p { class: "bridge-muted", {NOT_IMPORTED} }
                    } else if !stalled {
                        p { class: "bridge-muted", role: "status", "Loading the requests..." }
                    }
                },
                Some(session) => rsx! {
                    h3 { "{session.playlist_name}" }
                    if let Some(error) = &session.request_error {
                        p { class: "bridge-error", role: "alert", "The last run stopped: {error}" }
                    }
                    if session.requesting {
                        p { class: "bridge-muted", role: "status", "Requests are being sent to Lidarr..." }
                    }
                    if session.requested_albums.is_empty() {
                        p { class: "bridge-muted", "No album requests yet. Confirm the albums first." }
                    }
                    if can_resume(&session.requested_albums, session.requesting) {
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            onclick: move |_| act.call(Action::Resume),
                            "Resume"
                        }
                    }
                    for request in session.requested_albums {
                        Requested {
                            key: "{request.musicbrainz_id}",
                            id: id.clone(),
                            request,
                            busy,
                            act,
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn Requested(id: String, request: AlbumRequest, busy: bool, act: Callback<Action>) -> Element {
    let mut asking = use_signal(|| false);
    let warning = retry_warning(&request);
    let ask = warning.is_some();
    let release = request.musicbrainz_id.clone();
    let retry = use_callback(move |()| {
        asking.set(false);
        act.call(Action::Retry(release.clone()));
    });

    rsx! {
        article { class: "bridge-panel",
            strong { "{request.album_name} by {request.artist_name}" }
            p { {request_status_label(request.status)} }
            p { class: "bridge-muted", "Step: {request_step_label(request.step)}" }
            if let Some(files) = file_count_text(request.track_file_count, request.total_track_count) {
                p { class: "bridge-muted", "{files}" }
            }
            if let Some(message) = &request.message {
                p { class: "bridge-muted", "{message}" }
            }
            if let Some(error) = &request.read_error {
                p { class: "bridge-warning", "Could not read: {error}" }
            }
            if request.status == AlbumRequestStatus::NeedsApproval {
                Link { to: Route::BridgeConfirm { id }, class: "bridge-button", "Confirm again to approve" }
            }
            if let Some(warning) = warning.filter(|_| asking()) {
                p { class: "bridge-warning", "{warning}" }
                div { class: "bridge-actions",
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| retry.call(()),
                        "Yes, retry"
                    }
                    button { class: "bridge-button", onclick: move |_| asking.set(false), "Cancel" }
                }
            } else if can_retry(&request) {
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| {
                        if ask {
                            asking.set(true);
                        } else {
                            retry.call(());
                        }
                    },
                    "Retry search"
                }
            }
        }
    }
}
