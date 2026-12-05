use cadence_core::model::bridge::{
    PreviewSong, SpotifyTrack, SyncApprovals, SyncMode, SyncPreview, SyncResult, SyncStatus,
};
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use super::flow::{after_refused_sync, approval_flag, approval_label, can_sync};
use super::logic::track_title;
use super::{BridgePage, Client, Failure, Lines, NOT_IMPORTED, Steps, connected, use_client};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Load,
    Preview,
    Sync,
}

#[derive(Clone, Copy, PartialEq)]
struct SyncPage {
    client: Client,
    id: Signal<String>,
    imported: Signal<Option<bool>>,
    preview: Signal<Option<SyncPreview>>,
    result: Signal<Option<SyncResult>>,
    ticks: Signal<SyncApprovals>,
    busy: Signal<bool>,
    error: Signal<Option<BridgeError>>,
}

impl SyncPage {
    fn target(self) -> Result<(BridgeClient, String), BridgeError> {
        Ok((connected(self.client)?, self.id.peek().clone()))
    }

    fn show(mut self, preview: Option<SyncPreview>) {
        self.preview.set(preview);
        self.ticks.set(SyncApprovals::default());
    }

    async fn perform(mut self, action: Action) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        match action {
            Action::Load => {
                let session = client.session(&id).await?;
                self.imported.set(Some(session.is_some()));
                Ok(())
            }
            Action::Preview => {
                self.result.set(None);
                self.show(None);
                self.show(Some(client.sync_preview(&id).await?));
                Ok(())
            }
            Action::Sync => {
                let Some(preview) = self.preview.peek().as_ref().map(|p| p.preview_id.clone())
                else {
                    return Ok(());
                };
                let ticks = *self.ticks.peek();
                match client.sync(&id, &preview, &ticks).await {
                    Ok(result) => {
                        self.result.set(Some(result));
                        self.show(None);
                        Ok(())
                    }
                    Err(error) => {
                        let (fresh, error) = after_refused_sync(error);
                        self.show(fresh);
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
pub fn BridgeSync(id: String) -> Element {
    let page = SyncPage {
        client: use_client(),
        id: use_signal(|| id.clone()),
        imported: use_signal(|| None),
        preview: use_signal(|| None),
        result: use_signal(|| None),
        ticks: use_signal(SyncApprovals::default),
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
    use_future(move || page.run(Action::Load));
    let busy = (page.busy)();
    let imported = (page.imported)();

    rsx! {
        BridgePage { title: "Sync to Navidrome",
            Steps { id }
            if let Some(error) = (page.error)() {
                Failure { error }
            }
            if busy {
                p { class: "bridge-muted", role: "status", "Working..." }
            }
            match imported {
                Some(true) => rsx! {
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| act.call(Action::Preview),
                        "Preview"
                    }
                },
                Some(false) => rsx! {
                    p { class: "bridge-muted", {NOT_IMPORTED} }
                },
                None => rsx! {
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| act.call(Action::Load),
                        "Reload"
                    }
                },
            }
            if let Some(preview) = (page.preview)() {
                Preview { preview, page, act }
            }
            if let Some(result) = (page.result)() {
                Outcome { result }
            }
        }
    }
}

fn songs(list: &[PreviewSong]) -> Vec<String> {
    list.iter()
        .map(|song| match song.count {
            0 | 1 => format!("{} - {}", song.title, song.artist),
            count => format!("{} - {} (x{count})", song.title, song.artist),
        })
        .collect()
}

fn tracks(list: &[SpotifyTrack]) -> Vec<String> {
    list.iter().map(track_title).collect()
}

#[component]
fn Preview(preview: SyncPreview, page: SyncPage, act: Callback<Action>) -> Element {
    let busy = (page.busy)();
    let mut ticks = page.ticks;
    let current = ticks();
    let mode = match preview.mode {
        SyncMode::Create => "A new playlist will be created in Navidrome.",
        SyncMode::Update => "The existing playlist in Navidrome will be updated.",
    };
    let order = if preview.order_changed {
        ", and the order changes"
    } else {
        ""
    };
    let sendable = !busy && can_sync(&preview, current);

    rsx! {
        section { class: "bridge-section",
            h3 { "Preview: {preview.playlist_name}" }
            p { "{mode}" }
            p { class: "bridge-muted",
                "{preview.add_count} to add, {preview.remove_count} to remove, {preview.keep_count} kept{order}."
            }
            if preview.shrink_count > 0 {
                p { class: "bridge-warning", "The playlist would shrink. Songs lost: {preview.shrink_count}." }
            }
            if let Some(blocked) = &preview.blocked {
                p { class: "bridge-error", role: "alert", "{blocked}" }
            }
            Lines { title: "Songs to add", lines: songs(&preview.to_add) }
            Lines { title: "Songs to remove", lines: songs(&preview.to_remove) }
            Lines { title: "Added outside this app, would be removed", lines: songs(&preview.manual_removals) }
            Lines { title: "Missing songs, left out", lines: tracks(&preview.missing_tracks) }
            Lines { title: "Undecided songs, left out", lines: tracks(&preview.undecided_tracks) }
            Lines { title: "Warnings", lines: preview.warnings.clone() }
            for approval in preview.required_approvals.clone() {
                label { class: "bridge-choice",
                    input {
                        r#type: "checkbox",
                        checked: *approval_flag(&mut ticks(), approval),
                        disabled: busy,
                        onchange: move |event| *approval_flag(&mut ticks.write(), approval) = event.checked(),
                    }
                    span { {approval_label(approval)} }
                }
            }
            button {
                class: "bridge-button",
                disabled: !sendable,
                onclick: move |_| act.call(Action::Sync),
                "Sync"
            }
        }
    }
}

#[component]
fn Outcome(result: SyncResult) -> Element {
    let title = match result.status {
        SyncStatus::Synced => "Playlist synced",
        SyncStatus::Unchanged => "Playlist already up to date",
    };

    rsx! {
        section { class: "bridge-section",
            h3 { class: "bridge-success", "{title}" }
            p { "{result.matched_tracks} of {result.total_tracks} songs are in \"{result.playlist_name}\"." }
            Lines { title: "Navidrome did not store", lines: songs(&result.dropped_songs) }
            Lines { title: "Missing songs, left out", lines: tracks(&result.missing_tracks) }
            Lines { title: "Warnings", lines: result.warnings.clone() }
            p { class: "bridge-muted", "A sync may be needed again after Navidrome has scanned new files." }
        }
    }
}
