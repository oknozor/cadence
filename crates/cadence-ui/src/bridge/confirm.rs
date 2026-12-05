use bridge_core::model::{
    ConfirmRequest, ConfirmSummary, Import, PlanAction, PlannedAlbum, SkipRequest,
};
use dioxus::prelude::*;
use dioxus::router::Navigator;

use crate::bridge::api::{self, ApiError};
use crate::bridge::logic::{
    ApprovalTicks, CONFIRM_NOTICE, album_approval_text, artist_approval_text, blocked_albums,
    blocked_text, build_approvals, can_confirm, confirm_label, conflict_summary, file_count_label,
    groups_to_skip, nothing_to_request, plan_action_label, profile_may_help, search_count,
    skip_blocked_label, summary_counts_text,
};
use crate::bridge::{BackToImports, Waiting};
use crate::views::Route;

const STILL_WORKING: &str = "Requests for this playlist are still being sent to Lidarr. Confirm when they have finished, then click Refresh summary.";
const PROFILE_HINT: &str = "The metadata profile set on the server blocks some of them. Ask the administrator to check it before skipping.";

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Refresh,
    Skip(Vec<String>),
    Confirm,
}

#[derive(Clone, Copy, PartialEq)]
struct Confirmation {
    id: Signal<String>,
    import: Signal<Option<Import>>,
    summary: Signal<Option<ConfirmSummary>>,
    ticks: Signal<ApprovalTicks>,
    running: Signal<bool>,
    busy: Signal<bool>,
    error: Signal<Option<String>>,
}

impl Confirmation {
    fn id(self) -> String {
        self.id.peek().clone()
    }

    fn show(mut self, summary: Option<ConfirmSummary>) {
        self.summary.set(summary);
        self.ticks.set(ApprovalTicks::default());
    }

    async fn load(mut self) -> Result<(), ApiError> {
        let id = self.id();
        self.running.set(api::requests(&id).await?.running);
        self.import.set(Some(api::read_import(&id).await?));
        self.show(Some(api::confirm_summary(&id).await?));
        Ok(())
    }

    async fn refresh(self) -> Result<(), ApiError> {
        let result = self.load().await;
        if result.is_err() {
            self.show(None);
        }
        result
    }

    async fn skip_groups(mut self, groups: &[String]) -> Result<(), ApiError> {
        for group in groups {
            let revision = self
                .import
                .peek()
                .as_ref()
                .map_or(0, |import| import.revision);
            let request = SkipRequest {
                skipped: true,
                expected_revision: revision,
            };
            let import = api::skip_group(&self.id(), group, &request).await?;
            self.import.set(Some(import));
        }
        Ok(())
    }

    async fn skip(self, groups: Vec<String>) -> Result<(), ApiError> {
        let skipped = self.skip_groups(&groups).await;
        let refreshed = self.refresh().await;
        skipped.and(refreshed)
    }

    async fn confirm(self, navigator: Navigator) -> Result<(), ApiError> {
        let Some(summary) = self.summary.peek().clone() else {
            return Ok(());
        };
        let request = ConfirmRequest {
            approvals: build_approvals(&summary, &self.ticks.peek()),
            plan_id: summary.plan_id,
        };
        match api::confirm(&self.id(), &request).await {
            Ok(_) => {
                navigator.push(Route::BridgeProgress { id: self.id() });
                Ok(())
            }
            Err(failure) => {
                if let Some(fresh) = conflict_summary(&failure) {
                    self.show(Some(fresh));
                }
                Err(failure)
            }
        }
    }

    async fn run(mut self, action: Action, navigator: Navigator) {
        let result = match action {
            Action::Refresh => self.refresh().await,
            Action::Skip(groups) => self.skip(groups).await,
            Action::Confirm => self.confirm(navigator).await,
        };
        if let Err(failure) = result {
            self.error.set(Some(failure.message));
        }
        self.busy.set(false);
    }
}

#[component]
pub fn BridgeConfirm(id: String) -> Element {
    rsx! {
        for current in [id] {
            ConfirmPage { key: "{current}", id: current.clone() }
        }
    }
}

#[component]
fn ConfirmPage(id: String) -> Element {
    let navigator = use_navigator();
    let id = use_signal(|| id);
    let mut page = Confirmation {
        id,
        import: use_signal(|| None),
        summary: use_signal(|| None),
        ticks: use_signal(ApprovalTicks::default),
        running: use_signal(|| false),
        busy: use_signal(|| true),
        error: use_signal(|| None),
    };
    let act = use_callback(move |action: Action| {
        if *page.busy.peek() {
            return;
        }
        page.busy.set(true);
        page.error.set(None);
        spawn(page.run(action, navigator));
    });
    use_future(move || page.run(Action::Refresh, navigator));

    let busy = (page.busy)();
    let running = (page.running)();
    let name = page
        .import
        .read()
        .as_ref()
        .map(|import| import.name.clone());
    let summary = page.summary.read().clone();

    rsx! {
        section { class: "bridge-section",
            BackToImports {}
            h2 { "Confirm requests" }
            if let Some(name) = name {
                h3 { "{name}" }
            }
            if let Some(message) = (page.error)() {
                p { class: "bridge-error", role: "alert", "{message}" }
            }
            if busy {
                p { class: "bridge-muted", role: "status", "Working. Asking Lidarr..." }
                Waiting {}
            }
            if running {
                p { class: "bridge-warning", {STILL_WORKING} }
                Link { to: Route::BridgeProgress { id: page.id() }, class: "bridge-muted", "Go to Progress" }
            }
            if let Some(summary) = summary {
                Summary { summary, page, act }
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::Refresh),
                    "Refresh summary"
                }
                Link { to: Route::BridgeReview { id: page.id() }, class: "bridge-button", "Back to Review" }
            }
        }
    }
}

#[component]
fn Summary(summary: ConfirmSummary, page: Confirmation, act: Callback<Action>) -> Element {
    let busy = (page.busy)();
    let running = (page.running)();
    let ticks = page.ticks.read().clone();
    let count = search_count(&summary, &ticks);
    let can_send = can_confirm(Some(&summary), busy || running);
    let blocked: Vec<PlannedAlbum> = blocked_albums(&summary).into_iter().cloned().collect();
    let all_blocked = groups_to_skip(&blocked.iter().collect::<Vec<_>>());
    let mut tick = page.ticks;

    rsx! {
        p { class: "bridge-muted", {summary_counts_text(&summary)} }
        h3 { "Albums" }
        if summary.albums.is_empty() {
            p { class: "bridge-muted", "No albums in this plan." }
        } else {
            div { class: "bridge-table",
                table {
                    thead {
                        tr {
                            th { scope: "col", "Album" }
                            th { scope: "col", "Artist" }
                            th { scope: "col", "What happens" }
                        }
                    }
                    tbody {
                        for (index, album) in summary.albums.iter().cloned().enumerate() {
                            AlbumRow { key: "{index}-{album.musicbrainz_id}", album, disabled: busy || running, act }
                        }
                    }
                }
            }
        }
        if !summary.artists_to_add.is_empty() {
            h3 { "Artists to add" }
            ul { class: "bridge-list",
                for artist in summary.artists_to_add.iter() {
                    li { key: "{artist.artist_mb_id}",
                        "{artist.artist_name}: folder {artist.root_folder.path}, quality {artist.quality_profile.name}, metadata {artist.metadata_profile.name}"
                    }
                }
            }
        }
        if !summary.unmonitored_artists.is_empty() {
            h3 { "Artists that are not monitored" }
            for artist in summary.unmonitored_artists.iter().cloned() {
                label { key: "{artist.lidarr_artist_id}", class: "bridge-choice",
                    input {
                        r#type: "checkbox",
                        checked: ticks.artist_ids.contains(&artist.lidarr_artist_id),
                        disabled: busy,
                        onchange: move |event| {
                            let ids = &mut tick.write().artist_ids;
                            if event.checked() {
                                ids.insert(artist.lidarr_artist_id);
                            } else {
                                ids.remove(&artist.lidarr_artist_id);
                            }
                        },
                    }
                    span { {artist_approval_text(&artist.artist_name)} }
                }
            }
        }
        if !summary.existing_albums.is_empty() {
            h3 { "Albums already in Lidarr" }
            for album in summary.existing_albums.iter().cloned() {
                label { key: "{album.musicbrainz_id}", class: "bridge-choice",
                    input {
                        r#type: "checkbox",
                        checked: ticks.album_ids.contains(&album.musicbrainz_id),
                        disabled: busy,
                        onchange: move |event| {
                            let ids = &mut tick.write().album_ids;
                            if event.checked() {
                                ids.insert(album.musicbrainz_id.clone());
                            } else {
                                ids.remove(&album.musicbrainz_id);
                            }
                        },
                    }
                    span { {album_approval_text(&album.album_name, &album.artist_name)} }
                }
            }
        }
        if !summary.warnings.is_empty() {
            h3 { "Warnings" }
            ul { class: "bridge-warning",
                for (index, warning) in summary.warnings.iter().enumerate() {
                    li { key: "{index}", "{warning}" }
                }
            }
        }
        if !blocked.is_empty() {
            div { class: "bridge-panel",
                p { class: "bridge-error", {blocked_text(blocked.len())} }
                if profile_may_help(&summary) {
                    p { class: "bridge-warning", {PROFILE_HINT} }
                }
                button {
                    class: "bridge-button",
                    disabled: busy || running,
                    onclick: move |_| act.call(Action::Skip(all_blocked.clone())),
                    {skip_blocked_label(blocked.len())}
                }
                p { class: "bridge-muted", "Songs on skipped albums are left out. You can undo a skip on Review." }
            }
        }
        if nothing_to_request(&summary) {
            p { class: "bridge-muted", "No albums need requesting." }
            Link { to: Route::BridgeSync { id: page.id() }, class: "bridge-button", "Go to Sync" }
        }
        p { class: "bridge-muted", {CONFIRM_NOTICE} }
        div { class: "bridge-actions",
            button {
                class: "bridge-button",
                disabled: !can_send,
                onclick: move |_| act.call(Action::Confirm),
                {confirm_label(count)}
            }
        }
    }
}

#[component]
fn AlbumRow(album: PlannedAlbum, disabled: bool, act: Callback<Action>) -> Element {
    let groups = groups_to_skip(&[&album]);

    rsx! {
        tr {
            td { "{album.album_name}" }
            td { "{album.artist_name}" }
            td {
                if album.already_requested {
                    span { class: "bridge-muted", "Already requested earlier." }
                } else {
                    span { class: "bridge-note", {plan_action_label(album.action)} }
                    if let Some(reason) = album.reason.clone() {
                        span { class: "bridge-note bridge-warning", "{reason}" }
                    }
                    if album.action == PlanAction::Blocked {
                        button {
                            class: "bridge-button",
                            disabled,
                            aria_label: "Skip {album.album_name}",
                            onclick: move |_| act.call(Action::Skip(groups.clone())),
                            "Skip"
                        }
                    }
                    if let Some(message) = album.queue_message.clone() {
                        span { class: "bridge-note bridge-muted", "{message}" }
                    }
                }
                if let Some(files) = file_count_label(album.track_file_count, album.total_track_count) {
                    span { class: "bridge-note bridge-muted", "{files}" }
                }
            }
        }
    }
}
