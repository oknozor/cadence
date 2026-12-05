use cadence_core::model::bridge::{
    Approvals, ConfirmSummary, LidarrOptionSelection, LidarrOptions, NamedId, PlanAction,
    PlannedAlbum, SessionView,
};
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use super::flow::{
    OptionChoice, blocked_albums, can_confirm, file_count_text, groups_to_skip, nothing_to_request,
    plan_action_label, profile_may_help, search_count, toggle,
};
use super::{BridgePage, Client, Failure, Lines, NOT_IMPORTED, Steps, connected, use_client};
use crate::views::Route;

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Reload,
    Save,
    Skip(Vec<String>),
    Send,
}

#[derive(Clone, Copy, PartialEq)]
struct Confirm {
    client: Client,
    id: Signal<String>,
    session: Signal<Option<SessionView>>,
    loaded: Signal<bool>,
    options: Signal<Option<LidarrOptions>>,
    choice: Signal<OptionChoice>,
    summary: Signal<Option<ConfirmSummary>>,
    summary_options: Signal<Option<LidarrOptionSelection>>,
    ticks: Signal<Approvals>,
    busy: Signal<bool>,
    error: Signal<Option<BridgeError>>,
}

impl Confirm {
    fn target(self) -> Result<(BridgeClient, String), BridgeError> {
        Ok((connected(self.client)?, self.id.peek().clone()))
    }

    fn show(mut self, summary: Option<ConfirmSummary>) {
        self.summary.set(summary);
        self.ticks.set(Approvals::default());
    }

    async fn read_summary(self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let answer = client.confirm_summary(&id).await;
        self.show(answer.as_ref().ok().cloned());
        answer.map(|_| ())
    }

    async fn reload(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let session = client.session(&id).await?;
        let saved = session.as_ref().and_then(|session| session.lidarr_options);
        let imported = session.is_some();
        self.session.set(session);
        self.loaded.set(true);
        self.choice.set(OptionChoice::saved(saved));
        self.summary_options.set(saved);
        self.show(None);
        if !imported {
            return Ok(());
        }
        let summary = match saved {
            Some(_) => self.read_summary().await,
            None => Ok(()),
        };
        if self.options.peek().is_none() {
            self.options.set(Some(client.lidarr_options().await?));
        }
        summary
    }

    async fn perform(mut self, action: Action) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        match action {
            Action::Reload => self.reload().await,
            Action::Save => {
                let Some(chosen) = self.choice.peek().selection() else {
                    return Ok(());
                };
                client.save_lidarr_options(&id, &chosen).await?;
                self.summary_options.set(Some(chosen));
                self.read_summary().await
            }
            Action::Skip(groups) => {
                let mut skipped = Ok(());
                for group in groups {
                    if let Err(error) = client.skip_album(&id, &group, true).await {
                        skipped = Err(error);
                        break;
                    }
                }
                let summary = self.read_summary().await;
                skipped.and(summary)
            }
            Action::Send => {
                let Some(plan) = self.summary.peek().as_ref().map(|s| s.plan_id.clone()) else {
                    return Ok(());
                };
                let ticks = self.ticks.peek().clone();
                let navigator = navigator();
                match client.confirm(&id, &plan, &ticks).await {
                    Ok(_) => {
                        navigator.push(Route::BridgeProgress { id });
                        Ok(())
                    }
                    Err(error) => {
                        if let Some(fresh) = error.conflict("summary") {
                            self.show(Some(fresh));
                        }
                        Err(error)
                    }
                }
            }
        }
    }

    async fn run(mut self, action: Action) {
        if let Err(error) = self.perform(action).await {
            self.error.set(Some(error));
        }
        self.busy.set(false);
    }
}

#[component]
pub fn BridgeConfirm(id: String) -> Element {
    let page = Confirm {
        client: use_client(),
        id: use_signal(|| id.clone()),
        session: use_signal(|| None),
        loaded: use_signal(|| false),
        options: use_signal(|| None),
        choice: use_signal(OptionChoice::default),
        summary: use_signal(|| None),
        summary_options: use_signal(|| None),
        ticks: use_signal(Approvals::default),
        busy: use_signal(|| true),
        error: use_signal(|| None),
    };
    let act = use_callback(move |action: Action| {
        let mut page = page;
        if *page.busy.peek() {
            return;
        }
        page.busy.set(true);
        page.error.set(None);
        spawn(page.run(action));
    });
    use_future(move || page.run(Action::Reload));
    let busy = (page.busy)();
    let imported = page.session.read().is_some();

    rsx! {
        BridgePage { title: "Confirm requests",
            Steps { id }
            if let Some(error) = (page.error)() {
                Failure { error }
            }
            if busy {
                p { class: "bridge-muted", role: "status", "Working..." }
            }
            button {
                class: "bridge-button",
                disabled: busy,
                onclick: move |_| act.call(Action::Reload),
                "Reload"
            }
            if imported {
                Options { page, act }
                if let Some(summary) = (page.summary)() {
                    Summary { summary, page, act }
                }
            } else if (page.loaded)() {
                p { class: "bridge-muted", {NOT_IMPORTED} }
            }
        }
    }
}

#[component]
fn Options(page: Confirm, act: Callback<Action>) -> Element {
    let mut choice = page.choice;
    let chosen = choice();
    let busy = (page.busy)();
    let Some(options) = (page.options)() else {
        return rsx! {};
    };
    let folders: Vec<(i64, String, bool)> = options
        .root_folders
        .into_iter()
        .map(|folder| match folder.accessible {
            true => (folder.id, folder.path, true),
            false => (
                folder.id,
                format!("{} (not accessible)", folder.path),
                false,
            ),
        })
        .collect();
    let named = |list: Vec<NamedId>| -> Vec<(i64, String, bool)> {
        list.into_iter().map(|p| (p.id, p.name, true)).collect()
    };

    rsx! {
        section { class: "bridge-section",
            h3 { "1. Lidarr options" }
            Select {
                label: "Root folder",
                entries: folders,
                value: chosen.root_folder,
                disabled: busy,
                onpick: move |id| choice.write().root_folder = id,
            }
            Select {
                label: "Quality profile",
                entries: named(options.quality_profiles),
                value: chosen.quality,
                disabled: busy,
                onpick: move |id| choice.write().quality = id,
            }
            Select {
                label: "Metadata profile",
                entries: named(options.metadata_profiles),
                value: chosen.metadata,
                disabled: busy,
                onpick: move |id| choice.write().metadata = id,
            }
            button {
                class: "bridge-button",
                disabled: busy || chosen.selection().is_none(),
                onclick: move |_| act.call(Action::Save),
                "Save options and load summary"
            }
        }
    }
}

#[component]
fn Select(
    label: String,
    entries: Vec<(i64, String, bool)>,
    value: Option<i64>,
    disabled: bool,
    onpick: EventHandler<Option<i64>>,
) -> Element {
    rsx! {
        label { class: "bridge-field",
            "{label}"
            select {
                disabled,
                onchange: move |event| onpick.call(event.value().parse().ok()),
                option { value: "", selected: value.is_none(), disabled: true, "Choose" }
                for (id, name, usable) in entries {
                    option {
                        key: "{id}",
                        value: "{id}",
                        selected: value == Some(id),
                        disabled: !usable,
                        "{name}"
                    }
                }
            }
        }
    }
}

#[component]
fn Summary(summary: ConfirmSummary, page: Confirm, act: Callback<Action>) -> Element {
    let busy = (page.busy)();
    let (requesting, working_on) = page
        .session
        .read()
        .as_ref()
        .map_or((false, None), |s| (s.requesting, s.busy_playlist.clone()));
    let locked = busy || requesting || working_on.is_some();
    let choice = (page.choice)();
    let saved = (page.summary_options)();
    let count = search_count(&summary, &page.ticks.read());
    let blocked = blocked_albums(&summary);
    let blocked_count = blocked.len();
    let to_skip = groups_to_skip(&blocked);
    let sendable = !locked && can_confirm(&summary, choice, saved);
    let added = summary.artists_to_add.iter().map(|artist| {
        format!(
            "{}: folder {}, quality {}, metadata {}",
            artist.artist_name,
            artist.root_folder.path,
            artist.quality_profile.name,
            artist.metadata_profile.name
        )
    });

    rsx! {
        section { class: "bridge-section",
            h3 { "2. Summary" }
            p { class: "bridge-muted",
                "{summary.matched_count} matched, {summary.undecided_count} undecided, {summary.rejected_count} rejected, {summary.skipped_group_count} skipped albums."
            }
            if summary.albums.is_empty() {
                p { class: "bridge-muted", "No albums in this plan." }
            }
            for (index, album) in summary.albums.iter().enumerate() {
                Planned { key: "{index}", album: album.clone(), locked, act }
            }
            Lines { title: "Artists to add", lines: added.collect::<Vec<_>>() }
            for artist in summary.unmonitored_artists.clone() {
                Tick {
                    key: "{artist.lidarr_artist_id}",
                    text: "{artist.artist_name} is not monitored in Lidarr, and stays unmonitored. Tick to search for the chosen album anyway. Without this tick, the chosen albums of this artist are not requested.",
                    checked: page.ticks.read().unmonitored_artists.contains(&artist.lidarr_artist_id),
                    disabled: busy,
                    ontick: move |on| {
                        let mut ticks = page.ticks;
                        toggle(&mut ticks.write().unmonitored_artists, artist.lidarr_artist_id, on);
                    },
                }
            }
            for album in summary.existing_albums.clone() {
                Tick {
                    key: "{album.musicbrainz_id}",
                    text: "Search for \"{album.album_name}\" by {album.artist_name}. Lidarr already wants this album and may already be looking for it. Without this tick, this album is not requested.",
                    checked: page.ticks.read().existing_albums.contains(&album.musicbrainz_id),
                    disabled: busy,
                    ontick: move |on| {
                        let mut ticks = page.ticks;
                        toggle(&mut ticks.write().existing_albums, album.musicbrainz_id.clone(), on);
                    },
                }
            }
            Lines { title: "Warnings", lines: summary.warnings.clone() }
            if blocked_count > 0 {
                p { class: "bridge-error", "You cannot confirm yet. Blocked albums: {blocked_count}." }
                if profile_may_help(&summary) {
                    p { class: "bridge-warning",
                        "Another metadata profile may unblock some of them. Try that before skipping."
                    }
                }
                button {
                    class: "bridge-button",
                    disabled: locked,
                    onclick: move |_| act.call(Action::Skip(to_skip.clone())),
                    "Skip all blocked albums"
                }
                p { class: "bridge-muted", "Songs on skipped albums are left out. You can undo a skip on Review." }
            }
            if nothing_to_request(&summary) {
                p { class: "bridge-muted", "No albums need requesting." }
                Link { to: Route::BridgeSync { id: (page.id)() }, class: "bridge-button", "Go to Sync" }
            }
            if let Some(name) = working_on {
                p { class: "bridge-warning",
                    "The app is still working on \"{name}\". Confirm when it has finished, then reload."
                }
            }
            if choice.selection() != saved {
                p { class: "bridge-warning",
                    "The options differ from the ones this summary uses. Save the options first."
                }
            }
            p { class: "bridge-muted", "Searching can start downloads in Lidarr." }
            button {
                class: "bridge-button",
                disabled: !sendable,
                onclick: move |_| act.call(Action::Send),
                "Confirm and search ({count})"
            }
        }
    }
}

#[component]
fn Planned(album: PlannedAlbum, locked: bool, act: Callback<Action>) -> Element {
    let groups = groups_to_skip(&[&album]);
    let files = file_count_text(album.track_file_count, album.total_track_count);

    rsx! {
        article { class: "bridge-panel",
            strong { "{album.album_name} by {album.artist_name}" }
            if album.already_requested {
                p { class: "bridge-muted", "Already requested earlier." }
            } else {
                p { {plan_action_label(album.action)} }
                if let Some(reason) = &album.reason {
                    p { class: "bridge-warning", "{reason}" }
                }
                if let Some(message) = &album.queue_message {
                    p { class: "bridge-muted", "{message}" }
                }
                if album.action == PlanAction::Blocked {
                    button {
                        class: "bridge-button",
                        disabled: locked,
                        aria_label: "Skip {album.album_name}",
                        onclick: move |_| act.call(Action::Skip(groups.clone())),
                        "Skip"
                    }
                }
            }
            if let Some(files) = files {
                p { class: "bridge-muted", "{files}" }
            }
        }
    }
}

#[component]
fn Tick(text: String, checked: bool, disabled: bool, ontick: EventHandler<bool>) -> Element {
    rsx! {
        label { class: "bridge-choice",
            input {
                r#type: "checkbox",
                checked,
                disabled,
                onchange: move |event| ontick.call(event.checked()),
            }
            span { "{text}" }
        }
    }
}
