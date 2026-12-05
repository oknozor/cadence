use bridge_core::model::{
    AlbumRequest, LidarrCheck, RequestsReply, RetrySearchRequest, RevisionRequest,
};
use dioxus::prelude::*;

use crate::bridge::api::{self, ApiError};
use crate::bridge::logic::{
    POLL_INTERVAL_MS, PollStep, Poller, can_refresh_by_hand, can_resume, can_retry_search,
    check_label, checked_text, file_count_label, keep_polling_after_error, needs_approval_link,
    needs_polling, rematch_text, request_check, request_status_label, request_step_label,
    retry_warning,
};
use crate::bridge::{BackToImports, Waiting};
use crate::views::Route;

const SLEEP: &str = "const ms = await dioxus.recv();
await new Promise((resolve) => setTimeout(resolve, ms));
return true;";

async fn pause(ms: u32) -> bool {
    let timer = document::eval(SLEEP);
    timer.send(ms).is_ok() && matches!(timer.join::<bool>().await, Ok(true))
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Resume,
    Retry(String),
    CheckNavidrome,
    CheckLidarr,
}

#[derive(Clone, Copy, PartialEq)]
struct Progress {
    id: Signal<String>,
    reply: Signal<Option<RequestsReply>>,
    poller: Signal<Poller>,
    busy: Signal<bool>,
    error: Signal<Option<String>>,
    poll_error: Signal<Option<String>>,
    check_text: Signal<Option<String>>,
    checks: Signal<Vec<LidarrCheck>>,
}

impl Progress {
    fn id(self) -> String {
        self.id.peek().clone()
    }

    fn revision(self) -> u64 {
        self.reply.peek().as_ref().map_or(0, |reply| reply.revision)
    }

    fn keep_revision(mut self, revision: u64) {
        if let Some(reply) = self.reply.write().as_mut() {
            reply.revision = revision;
        }
    }

    async fn poll(mut self) -> bool {
        match api::requests(&self.id()).await {
            Ok(reply) => {
                let again = needs_polling(&reply.requests, reply.running);
                self.reply.set(Some(reply));
                self.poll_error.set(None);
                again
            }
            Err(failure) => {
                self.poll_error.set(Some(failure.message));
                self.reply
                    .peek()
                    .as_ref()
                    .is_some_and(|reply| keep_polling_after_error(&reply.requests, reply.running))
            }
        }
    }

    async fn cycle(mut self) {
        loop {
            let again = self.poll().await;
            let step = self.poller.write().finished(again);
            match step {
                PollStep::Run => {}
                PollStep::Wait => {
                    if !pause(POLL_INTERVAL_MS).await {
                        self.poller.write().stop();
                    }
                    if !self.poller.write().timer_fired() {
                        return;
                    }
                }
                PollStep::Stop => return,
            }
        }
    }

    fn start(mut self) {
        if self.poller.write().start() {
            spawn(self.cycle());
        }
    }

    async fn check_navidrome(mut self) -> Result<(), ApiError> {
        self.check_text
            .set(Some("Checking Navidrome for new songs...".to_string()));
        let request = RevisionRequest {
            expected_revision: self.revision(),
        };
        let result = api::rematch(&self.id(), &request).await?;
        self.check_text.set(Some(rematch_text(result.added)));
        self.keep_revision(result.import.revision);
        Ok(())
    }

    async fn check_lidarr(mut self) -> Result<(), ApiError> {
        self.check_text.set(Some(
            "Checking Lidarr. It only reads, it requests nothing.".to_string(),
        ));
        let request = RevisionRequest {
            expected_revision: self.revision(),
        };
        let checks = api::check_lidarr(&self.id(), &request).await?;
        self.check_text.set(Some(checked_text(checks.len())));
        self.checks.set(checks);
        self.keep_revision(api::read_import(&self.id()).await?.revision);
        Ok(())
    }

    async fn perform(mut self, action: Action) -> Result<(), ApiError> {
        match action {
            Action::Resume => {
                self.reply.set(Some(api::resume(&self.id()).await?));
                Ok(())
            }
            Action::Retry(musicbrainz_id) => {
                let request = RetrySearchRequest { musicbrainz_id };
                self.reply
                    .set(Some(api::retry_search(&self.id(), &request).await?));
                Ok(())
            }
            Action::CheckNavidrome => self.check_navidrome().await,
            Action::CheckLidarr => self.check_lidarr().await,
        }
    }

    async fn run(mut self, action: Action) {
        if let Err(failure) = self.perform(action).await {
            self.check_text.set(None);
            self.error.set(Some(failure.message));
        }
        self.busy.set(false);
        self.start();
    }
}

#[component]
pub fn BridgeProgress(id: String) -> Element {
    rsx! {
        for current in [id] {
            ProgressPage { key: "{current}", id: current.clone() }
        }
    }
}

#[component]
fn ProgressPage(id: String) -> Element {
    let id = use_signal(|| id);
    let mut page = Progress {
        id,
        reply: use_signal(|| None),
        poller: use_signal(Poller::default),
        busy: use_signal(|| false),
        error: use_signal(|| None),
        poll_error: use_signal(|| None),
        check_text: use_signal(|| None),
        checks: use_signal(Vec::new),
    };
    let act = use_callback(move |action: Action| {
        if *page.busy.peek() {
            return;
        }
        page.busy.set(true);
        page.error.set(None);
        spawn(page.run(action));
    });
    let refresh = use_callback(move |()| {
        page.error.set(None);
        page.start();
    });
    use_hook(move || page.start());
    use_drop(move || page.poller.write().stop());

    let busy = (page.busy)();
    let reply = page.reply.read().clone();

    rsx! {
        section { class: "bridge-section",
            BackToImports {}
            h2 { "Progress" }
            if let Some(message) = (page.error)() {
                p { class: "bridge-error", role: "alert", "{message}" }
            }
            if let Some(message) = (page.poll_error)() {
                p { class: "bridge-error", role: "alert", "{message}" }
            }
            match reply {
                None => rsx! {
                    if (page.poll_error)().is_none() {
                        p { class: "bridge-muted", "Loading the requests..." }
                    } else {
                        button { class: "bridge-button", onclick: move |_| refresh.call(()), "Try again" }
                    }
                },
                Some(reply) => rsx! {
                    if let Some(message) = reply.run_error.clone() {
                        p { class: "bridge-error", role: "alert", "The last run stopped: {message}" }
                    }
                    if reply.running {
                        p { class: "bridge-muted", role: "status", "Requests are being sent to Lidarr..." }
                        Waiting {}
                    }
                    if reply.requests.is_empty() {
                        p { class: "bridge-muted", "No album requests yet. Confirm the albums first." }
                        Link { to: Route::BridgeConfirm { id: page.id() }, class: "bridge-button", "Go to Confirm" }
                    } else {
                        div { class: "bridge-table",
                            table {
                                thead {
                                    tr {
                                        th { scope: "col", "Album" }
                                        th { scope: "col", "Artist" }
                                        th { scope: "col", "Status" }
                                        th { scope: "col", "Step" }
                                        th { scope: "col", "Files" }
                                        th { scope: "col", "Details" }
                                        th { scope: "col", "Action" }
                                    }
                                }
                                tbody {
                                    for request in reply.requests.iter().cloned() {
                                        RequestRow { key: "{request.musicbrainz_id}", request, page, act }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(text) = (page.check_text)() {
                        p { class: "bridge-muted", role: "status", "{text}" }
                    }
                    div { class: "bridge-actions",
                        if can_resume(&reply.requests, reply.running) {
                            button {
                                class: "bridge-button",
                                disabled: busy,
                                onclick: move |_| act.call(Action::Resume),
                                "Resume"
                            }
                        }
                        if can_refresh_by_hand(&reply.requests, reply.running) {
                            button {
                                class: "bridge-button",
                                disabled: busy,
                                onclick: move |_| refresh.call(()),
                                "Refresh"
                            }
                        }
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            onclick: move |_| act.call(Action::CheckNavidrome),
                            "Check Navidrome"
                        }
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            onclick: move |_| act.call(Action::CheckLidarr),
                            "Check Lidarr"
                        }
                        Link { to: Route::BridgeReview { id: page.id() }, class: "bridge-button", "Back to Review" }
                        Link { to: Route::BridgeSync { id: page.id() }, class: "bridge-button", "Go to Sync" }
                    }
                    p { class: "bridge-muted",
                        "Navidrome scans for new files every 30 minutes. Check Navidrome after a download finishes."
                    }
                },
            }
        }
    }
}

#[component]
fn RequestRow(request: AlbumRequest, page: Progress, act: Callback<Action>) -> Element {
    let busy = (page.busy)();
    let mut asking = use_signal(|| false);
    let files = file_count_label(request.track_file_count, request.total_track_count)
        .unwrap_or_else(|| "-".to_string());
    let checked = request_check(&request, &page.checks.read()).map(check_label);
    let warning = retry_warning(&request);
    let id = request.musicbrainz_id.clone();
    let confirmed_id = id.clone();
    let ask_first = warning.is_some();

    rsx! {
        tr {
            td { "{request.album_name}" }
            td { "{request.artist_name}" }
            td { {request_status_label(request.status)} }
            td { {request_step_label(request.step)} }
            td { "{files}" }
            td {
                if let Some(message) = request.message.clone() {
                    span { class: "bridge-note", "{message}" }
                }
                if let Some(message) = request.read_error.clone() {
                    span { class: "bridge-note bridge-warning", "Could not read: {message}" }
                }
                if let Some(text) = checked {
                    span { class: "bridge-note bridge-muted", "Lidarr check: {text}" }
                }
                if needs_approval_link(&request) {
                    Link { to: Route::BridgeConfirm { id: page.id() }, class: "bridge-note", "Confirm again to approve" }
                }
            }
            td {
                if can_retry_search(&request) {
                    if let Some(warning) = warning.filter(|_| asking()) {
                        p { class: "bridge-warning", role: "alert", "{warning}" }
                        div { class: "bridge-actions",
                            button {
                                class: "bridge-button",
                                disabled: busy,
                                onclick: move |_| {
                                    asking.set(false);
                                    act.call(Action::Retry(confirmed_id.clone()));
                                },
                                "Retry anyway"
                            }
                            button {
                                class: "bridge-button",
                                onclick: move |_| asking.set(false),
                                "Cancel"
                            }
                        }
                    } else {
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            aria_label: "Retry search for {request.album_name}",
                            onclick: move |_| {
                                if ask_first {
                                    asking.set(true);
                                } else {
                                    act.call(Action::Retry(id.clone()));
                                }
                            },
                            "Retry search"
                        }
                    }
                }
            }
        }
    }
}
