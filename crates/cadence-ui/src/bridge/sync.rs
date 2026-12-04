use bridge_core::model::{Import, SyncResult, TrackMatch};
use bridge_core::sync_rules::{SyncApprovals, SyncPreview};
use dioxus::prelude::*;

use crate::bridge::api::{self, ApiError};
use crate::bridge::logic::{
    SYNC_RESCAN_NOTICE, can_start_sync, conflict_preview, is_ticked, preview_counts_line,
    required_approvals, set_approval, shrink_count, song_lines, sync_approval_label,
    sync_failure_text, sync_mode_label, sync_request, sync_result_title, track_lines,
};
use crate::views::Route;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Work {
    Idle,
    Loading,
    Previewing,
    Syncing,
}

#[derive(Clone, Copy, PartialEq)]
struct Syncing {
    id: Signal<String>,
    import: Signal<Option<Import>>,
    preview: Signal<Option<SyncPreview>>,
    result: Signal<Option<SyncResult>>,
    ticked: Signal<SyncApprovals>,
    work: Signal<Work>,
    error: Signal<Option<String>>,
}

impl Syncing {
    fn id(self) -> String {
        self.id.peek().clone()
    }

    fn show(mut self, preview: Option<SyncPreview>) {
        self.preview.set(preview);
        self.ticked.set(SyncApprovals::default());
    }

    async fn reload(mut self) -> Result<(), ApiError> {
        self.import.set(Some(api::read_import(&self.id()).await?));
        Ok(())
    }

    async fn preview(mut self) -> Result<(), ApiError> {
        self.result.set(None);
        self.show(None);
        let preview = api::sync_preview(&self.id()).await?;
        self.reload().await?;
        self.show(Some(preview));
        Ok(())
    }

    async fn sync(mut self) -> Result<(), ApiError> {
        let Some(preview) = self.preview.peek().clone() else {
            return Ok(());
        };
        let request = sync_request(&preview, &self.ticked.peek());
        match api::sync(&self.id(), &request).await {
            Ok(result) => {
                self.result.set(Some(result));
                self.show(None);
                self.reload().await
            }
            Err(failure) => {
                let fresh = conflict_preview(&failure);
                let message = sync_failure_text(&failure.message, fresh.is_some());
                self.show(fresh);
                if let Err(unread) = self.reload().await {
                    tracing::warn!(message = %unread.message, "the import could not be read again");
                }
                Err(ApiError { message, ..failure })
            }
        }
    }

    async fn run(mut self, work: Work) {
        let result = match work {
            Work::Idle => Ok(()),
            Work::Loading => self.reload().await,
            Work::Previewing => self.preview().await,
            Work::Syncing => self.sync().await,
        };
        if let Err(failure) = result {
            self.error.set(Some(failure.message));
        }
        self.work.set(Work::Idle);
    }
}

#[component]
pub fn BridgeSync(id: String) -> Element {
    rsx! {
        for current in [id] {
            SyncPage { key: "{current}", id: current.clone() }
        }
    }
}

#[component]
fn SyncPage(id: String) -> Element {
    let id = use_signal(|| id);
    let mut page = Syncing {
        id,
        import: use_signal(|| None),
        preview: use_signal(|| None),
        result: use_signal(|| None),
        ticked: use_signal(SyncApprovals::default),
        work: use_signal(|| Work::Loading),
        error: use_signal(|| None),
    };
    let act = use_callback(move |work: Work| {
        if *page.work.peek() != Work::Idle {
            return;
        }
        page.work.set(work);
        page.error.set(None);
        spawn(page.run(work));
    });
    use_future(move || page.run(Work::Loading));

    let work = (page.work)();
    let busy = work != Work::Idle;
    let import = page.import.read().clone();
    let preview = page.preview.read().clone();
    let result = page.result.read().clone();

    rsx! {
        section { class: "bridge-section",
            Link { to: Route::BridgeHome {}, class: "bridge-muted", "Back to your imports" }
            h2 { "Sync to Navidrome" }
            if let Some(message) = (page.error)() {
                p { class: "bridge-error", role: "alert", "{message}" }
            }
            match import {
                None => rsx! {
                    if busy {
                        p { class: "bridge-muted", "Loading the playlist..." }
                    } else {
                        button { class: "bridge-button", onclick: move |_| act.call(Work::Loading), "Try again" }
                    }
                },
                Some(import) => rsx! {
                    h3 { "{import.name}" }
                    div { class: "bridge-actions",
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            onclick: move |_| act.call(Work::Previewing),
                            if work == Work::Previewing {
                                "Previewing..."
                            } else {
                                "Preview"
                            }
                        }
                        Link { to: Route::BridgeReview { id: page.id() }, class: "bridge-button", "Back to Review" }
                    }
                    if let Some(preview) = preview {
                        Preview { preview, matches: import.matches.clone(), page, act }
                    }
                    if let Some(result) = result {
                        Outcome { result, matches: import.matches }
                    }
                },
            }
        }
    }
}

#[component]
fn Preview(
    preview: SyncPreview,
    matches: Vec<TrackMatch>,
    page: Syncing,
    act: Callback<Work>,
) -> Element {
    let work = (page.work)();
    let busy = work != Work::Idle;
    let ticked = page.ticked.read().clone();
    let can_sync = can_start_sync(Some(&preview), &ticked, busy);
    let required = required_approvals(&preview);
    let shrink = shrink_count(&preview);
    let mut ticks = page.ticked;

    rsx! {
        div { class: "bridge-panel",
            strong { "Preview: {preview.name}" }
            p { {sync_mode_label(preview.mode)} }
            p { class: "bridge-muted", {preview_counts_line(&preview)} }
            if shrink > 0 {
                p { class: "bridge-warning", "The playlist would shrink by {shrink} song(s)." }
            }
            if let Some(blocked) = preview.blocked.clone() {
                p { class: "bridge-error", role: "alert", "{blocked}" }
            }
            Songs { title: "Songs to add", ids: preview.add.clone(), matches: matches.clone() }
            Songs { title: "Songs to remove", ids: preview.remove.clone(), matches: matches.clone() }
            if !preview.keep.is_empty() {
                p { class: "bridge-muted", "{preview.keep.len()} song(s) stay in the playlist." }
            }
            Songs { title: "Added outside this app, would be removed", ids: preview.manual.clone(), matches: matches.clone() }
            Tracks { title: "Missing songs, left out", positions: preview.missing.clone(), matches: matches.clone() }
            Tracks { title: "Undecided songs, left out", positions: preview.undecided.clone(), matches }
            Warnings { warnings: preview.warnings.clone() }
            if !required.is_empty() {
                strong { "Approvals required before Sync" }
                for approval in required.iter().copied() {
                    label { key: "{approval:?}", class: "bridge-choice",
                        input {
                            r#type: "checkbox",
                            checked: is_ticked(&ticked, approval),
                            disabled: busy,
                            onchange: move |event| set_approval(&mut ticks.write(), approval, event.checked()),
                        }
                        span { {sync_approval_label(approval)} }
                    }
                }
                if !can_sync && !busy && preview.blocked.is_none() {
                    p { class: "bridge-muted", "Tick every approval above to enable Sync." }
                }
            }
            button {
                class: "bridge-button",
                disabled: !can_sync,
                onclick: move |_| act.call(Work::Syncing),
                if work == Work::Syncing {
                    "Syncing..."
                } else {
                    "Sync"
                }
            }
        }
    }
}

#[component]
fn Outcome(result: SyncResult, matches: Vec<TrackMatch>) -> Element {
    rsx! {
        div { class: "bridge-panel",
            p { class: "bridge-success", role: "status", {sync_result_title(result.status)} }
            p { "{result.matched_tracks} of {result.total_tracks} songs are in \"{result.name}\"." }
            Songs { title: "Navidrome did not store", ids: result.dropped.clone(), matches: matches.clone() }
            Tracks { title: "Missing songs, left out", positions: result.missing.clone(), matches }
            Warnings { warnings: result.warnings.clone() }
            p { class: "bridge-muted", {SYNC_RESCAN_NOTICE} }
        }
    }
}

#[component]
fn Songs(title: String, ids: Vec<String>, matches: Vec<TrackMatch>) -> Element {
    if ids.is_empty() {
        return rsx! {};
    }

    rsx! {
        strong { "{title}" }
        ul { class: "bridge-list",
            for line in song_lines(&ids, &matches) {
                li { key: "{line.id}", "{line.text}" }
            }
        }
    }
}

#[component]
fn Tracks(title: String, positions: Vec<usize>, matches: Vec<TrackMatch>) -> Element {
    if positions.is_empty() {
        return rsx! {};
    }

    rsx! {
        strong { "{title}" }
        ul { class: "bridge-list",
            for (position, text) in track_lines(&positions, &matches) {
                li { key: "{position}", "{text}" }
            }
        }
    }
}

#[component]
fn Warnings(warnings: Vec<String>) -> Element {
    if warnings.is_empty() {
        return rsx! {};
    }

    rsx! {
        strong { "Warnings" }
        ul { class: "bridge-warning",
            for (index, warning) in warnings.into_iter().enumerate() {
                li { key: "{index}", "{warning}" }
            }
        }
    }
}
