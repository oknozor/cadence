use std::collections::{HashMap, HashSet};

use cadence_core::model::bridge::{
    AlbumGroup, LidarrCheck, SearchMode, SearchRequest, SessionView, TrackMatch,
};
use cadence_core::services::bridge_client::{BridgeClient, BridgeError};
use dioxus::prelude::*;

use super::album_card::AlbumCard;
use super::flow::{offers_sync, open_groups};
use super::logic::{
    checked_text, confidence_label, decision_label, format_duration, group_label, is_matched,
    plain_search, rematch_text, replace_group, search_all_label, search_targets, skipped_notice,
    song_detail, song_title, stops_search, track_title,
};
use super::{BridgePage, Client, Failure, NOT_IMPORTED, Steps, connected, use_client};
use crate::views::Route;

const OPEN_TAB: &str = "const tab = window.open('', '_blank');
if (tab) { tab.opener = null; }
const url = await dioxus.recv();
if (!tab) { return false; }
if (url) { tab.location.replace(url); } else { tab.close(); }
return true;";

const OPEN_BROWSER: &str = "const url = await dioxus.recv();
if (url) { window.location.assign(url); }
return false;";

const OPEN_PAGE: &str = if cfg!(target_arch = "wasm32") {
    OPEN_TAB
} else {
    OPEN_BROWSER
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Work {
    Idle,
    Loading,
    Saving,
    Searching(String),
    SearchingAll,
    CheckingNavidrome,
    CheckingLidarr,
    SkippingOpen,
    OpeningLidarr,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Reload,
    Decide(u32, bool),
    Search(String, SearchRequest),
    SearchAll,
    Choose(String, Option<String>),
    Skip(String, bool),
    CheckNavidrome,
    CheckLidarr,
    SkipOpen,
    OpenLidarr(String),
}

impl Action {
    fn work(&self) -> Work {
        match self {
            Self::Reload => Work::Loading,
            Self::Search(group, _) => Work::Searching(group.clone()),
            Self::SearchAll => Work::SearchingAll,
            Self::CheckNavidrome => Work::CheckingNavidrome,
            Self::CheckLidarr => Work::CheckingLidarr,
            Self::SkipOpen => Work::SkippingOpen,
            Self::OpenLidarr(_) => Work::OpeningLidarr,
            Self::Decide(..) | Self::Choose(..) | Self::Skip(..) => Work::Saving,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Review {
    pub client: Client,
    pub id: Signal<String>,
    pub session: Signal<Option<SessionView>>,
    loaded: Signal<bool>,
    pub work: Signal<Work>,
    stop: Signal<bool>,
    error: Signal<Option<BridgeError>>,
    check_text: Signal<Option<String>>,
    progress: Signal<Option<String>>,
    failures: Signal<Vec<String>>,
    pub checks: Signal<Vec<LidarrCheck>>,
    pub expanded: Signal<HashSet<String>>,
    pub links: Signal<HashMap<String, (String, String)>>,
}

impl Review {
    pub fn busy(self) -> bool {
        *self.work.read() != Work::Idle
    }

    fn target(self) -> Result<(BridgeClient, String), BridgeError> {
        Ok((connected(self.client)?, self.id.peek().clone()))
    }

    fn groups(self) -> Vec<AlbumGroup> {
        self.session
            .peek()
            .as_ref()
            .map_or_else(Vec::new, |session| session.album_groups.clone())
    }

    pub fn replace(mut self, group: AlbumGroup) {
        if let Some(session) = self.session.write().as_mut() {
            replace_group(&mut session.album_groups, group);
        }
    }

    async fn reload(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let session = client.session(&id).await?;
        self.session.set(session);
        self.loaded.set(true);
        Ok(())
    }

    async fn search(self, group: &str, request: &SearchRequest) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        self.replace(client.search_albums(&id, group, request).await?);
        Ok(())
    }

    async fn search_all(mut self) -> Result<(), BridgeError> {
        self.stop.set(false);
        self.failures.set(Vec::new());
        let groups = self.groups();
        let targets = search_targets(&groups);
        let total = targets.len();
        let mut searched = 0;
        let mut in_a_row = 0;
        let mut outcome = "Search finished";
        let mut refusal = Ok(());
        for (index, target) in targets.iter().enumerate() {
            if *self.stop.peek() {
                outcome = "Search stopped";
                break;
            }
            let name = groups
                .iter()
                .find(|group| &group.spotify_album_id == target)
                .map(group_label)
                .unwrap_or_default();
            self.progress
                .set(Some(format!("Searching {} of {total}: {name}", index + 1)));
            match self
                .search(target, &plain_search(SearchMode::Auto, ""))
                .await
            {
                Ok(()) => {
                    searched += 1;
                    in_a_row = 0;
                }
                Err(error) => {
                    in_a_row += 1;
                    self.failures
                        .write()
                        .push(format!("{name}: {}", error.message));
                    if stops_search(&error, in_a_row) {
                        outcome = "Search stopped";
                        refusal = Err(error);
                        break;
                    }
                }
            }
        }
        self.progress.set(Some(format!(
            "{outcome}: {searched} of {total} albums searched."
        )));
        refusal
    }

    async fn skip_open(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let navigator = navigator();
        let targets = open_groups(&self.groups());
        let total = targets.len();
        for (index, group) in targets.iter().enumerate() {
            self.progress
                .set(Some(format!("Skipping {} of {total}", index + 1)));
            match client.skip_album(&id, group, true).await {
                Ok(skipped) => self.replace(skipped),
                Err(error) => {
                    self.progress.set(None);
                    return Err(error);
                }
            }
        }
        self.progress.set(None);
        if offers_sync(&self.groups()) {
            navigator.push(Route::BridgeSync { id });
        } else {
            navigator.push(Route::BridgeConfirm { id });
        }
        Ok(())
    }

    async fn check_navidrome(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        self.check_text
            .set(Some("Checking Navidrome for new songs...".to_string()));
        match client.rematch(&id).await {
            Ok(added) => {
                self.reload().await?;
                self.check_text.set(Some(rematch_text(added)));
                Ok(())
            }
            Err(error) => {
                self.check_text.set(None);
                Err(error)
            }
        }
    }

    async fn check_lidarr(mut self) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        self.check_text.set(Some(
            "Checking Lidarr. It only reads, it requests nothing.".to_string(),
        ));
        match client.check_lidarr(&id).await {
            Ok(checks) => {
                self.check_text.set(Some(checked_text(checks.len())));
                self.checks.set(checks);
                Ok(())
            }
            Err(error) => {
                self.check_text.set(None);
                Err(error)
            }
        }
    }

    async fn open_lidarr(mut self, group: String) -> Result<(), BridgeError> {
        let (client, id) = self.target()?;
        let release = self
            .groups()
            .into_iter()
            .find(|found| found.spotify_album_id == group)
            .and_then(|found| found.selected_candidate_id);
        let Some(release) = release else {
            return Ok(());
        };
        self.links.write().remove(&group);
        let page = document::eval(OPEN_PAGE);
        match client.lidarr_page(&id, &group).await {
            Ok(found) => {
                let sent = page.send(&found.url).is_ok();
                if !sent || !matches!(page.join::<bool>().await, Ok(true)) {
                    self.links.write().insert(group, (release, found.url));
                }
                Ok(())
            }
            Err(error) => {
                if page.send("").is_err() {
                    tracing::warn!("the empty Lidarr tab could not be closed");
                }
                Err(error)
            }
        }
    }

    async fn perform(mut self, action: Action) -> Result<(), BridgeError> {
        match action {
            Action::Reload => self.reload().await,
            Action::Decide(position, accepted) => {
                let (client, id) = self.target()?;
                let decided = client.decide_match(&id, position, accepted).await?;
                if let Some(session) = self.session.write().as_mut() {
                    session.matches = decided.matches;
                    session.album_groups = decided.album_groups;
                }
                Ok(())
            }
            Action::Search(group, request) => {
                self.search(&group, &request).await?;
                self.expanded.write().insert(group);
                Ok(())
            }
            Action::SearchAll => self.search_all().await,
            Action::Choose(group, release) => {
                let (client, id) = self.target()?;
                self.replace(client.select_album(&id, &group, release.as_deref()).await?);
                self.expanded.write().remove(&group);
                Ok(())
            }
            Action::Skip(group, skipped) => {
                let (client, id) = self.target()?;
                self.replace(client.skip_album(&id, &group, skipped).await?);
                Ok(())
            }
            Action::CheckNavidrome => self.check_navidrome().await,
            Action::CheckLidarr => self.check_lidarr().await,
            Action::SkipOpen => self.skip_open().await,
            Action::OpenLidarr(group) => self.open_lidarr(group).await,
        }
    }

    async fn run(mut self, action: Action) {
        if let Err(error) = self.perform(action).await {
            self.error.set(Some(error));
        }
        self.work.set(Work::Idle);
    }

    async fn open(mut self) {
        self.work.set(Work::Loading);
        self.run(Action::Reload).await;
        let awaiting = self.session.peek().as_ref().is_some_and(|session| {
            session.awaiting_navidrome && !session.requesting && !session.syncing
        });
        if awaiting && *self.work.peek() == Work::Idle {
            self.work.set(Work::CheckingNavidrome);
            self.run(Action::CheckNavidrome).await;
        }
    }
}

#[component]
pub fn BridgeReview(id: String) -> Element {
    let route_id = id.clone();
    let page = Review {
        client: use_client(),
        id: use_signal(|| id),
        session: use_signal(|| None),
        loaded: use_signal(|| false),
        work: use_signal(|| Work::Idle),
        stop: use_signal(|| false),
        error: use_signal(|| None),
        check_text: use_signal(|| None),
        progress: use_signal(|| None),
        failures: use_signal(Vec::new),
        checks: use_signal(Vec::new),
        expanded: use_signal(HashSet::new),
        links: use_signal(HashMap::new),
    };
    let act = use_callback(move |action: Action| {
        let mut page = page;
        if *page.work.peek() != Work::Idle {
            return;
        }
        page.work.set(action.work());
        page.error.set(None);
        spawn(page.run(action));
    });
    use_future(move || page.open());

    let busy = page.busy();
    let session = page.session.read().clone();

    rsx! {
        BridgePage { title: "Review matches",
            Steps { id: route_id.clone() }
            if let Some(error) = (page.error)() {
                Failure { error,
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| act.call(Action::Reload),
                        "Reload"
                    }
                }
            }
            match session {
                None => rsx! {
                    if *page.work.read() == Work::Loading {
                        p { class: "bridge-muted", role: "status", "Loading the playlist..." }
                    } else if (page.loaded)() {
                        p { class: "bridge-muted", {NOT_IMPORTED} }
                    }
                },
                Some(session) => rsx! {
                    h3 { "{session.playlist_name}" }
                    if let Some(notice) = skipped_notice(session.skipped_count.unwrap_or(0)) {
                        p { class: "bridge-muted", "{notice}" }
                    }
                    MatchedSongs { matches: session.matches.clone() }
                    DoubtfulSongs { matches: session.matches, busy, act }
                    MissingAlbums { groups: session.album_groups.clone(), page, act }
                    Footer { id: route_id.clone(), groups: session.album_groups, busy, act }
                },
            }
        }
    }
}

#[component]
fn MatchedSongs(matches: Vec<TrackMatch>) -> Element {
    let matched: Vec<TrackMatch> = matches.into_iter().filter(is_matched).collect();

    rsx! {
        section { class: "bridge-section",
            details {
                summary { "Matched songs ({matched.len()})" }
                if matched.is_empty() {
                    p { class: "bridge-muted", "No matched songs yet." }
                }
                ul { class: "bridge-list",
                    for found in matched {
                        li { key: "{found.position}", class: "bridge-panel",
                            span { "{found.position + 1}. {track_title(&found.spotify_track)}" }
                            span { class: "bridge-muted",
                                "Navidrome: {song_title(found.navidrome_match.as_ref())}"
                            }
                            span { class: "bridge-muted", {confidence_label(found.confidence)} }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn DoubtfulSongs(matches: Vec<TrackMatch>, busy: bool, act: Callback<Action>) -> Element {
    let doubtful: Vec<TrackMatch> = matches.into_iter().filter(|m| m.doubtful).collect();
    if doubtful.is_empty() {
        return rsx! {};
    }

    rsx! {
        section { class: "bridge-section",
            h3 { "Doubtful songs: check both sides" }
            for found in doubtful {
                article { key: "{found.position}", class: "bridge-panel",
                    strong { "Track {found.position + 1}" }
                    p {
                        "Spotify: {track_title(&found.spotify_track)} ({format_duration(u64::from(found.spotify_track.duration_ms))}, {found.spotify_track.album})"
                    }
                    p {
                        "Navidrome: "
                        {found.navidrome_match.as_ref().map_or_else(|| "no song".to_string(), song_detail)}
                    }
                    p { class: "bridge-muted", "Decision: {decision_label(found.user_accepted)}" }
                    div { class: "bridge-actions",
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            aria_pressed: found.user_accepted == Some(true),
                            onclick: move |_| act.call(Action::Decide(found.position, true)),
                            "Accept"
                        }
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            aria_pressed: found.user_accepted == Some(false),
                            onclick: move |_| act.call(Action::Decide(found.position, false)),
                            "Reject"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn MissingAlbums(groups: Vec<AlbumGroup>, page: Review, act: Callback<Action>) -> Element {
    let mut stop = page.stop;
    let work = (page.work)();
    let busy = page.busy();
    let targets = search_targets(&groups).len();
    let failures = (page.failures)();

    rsx! {
        section { class: "bridge-section",
            h3 { "Missing albums ({groups.len()})" }
            if groups.is_empty() {
                p { class: "bridge-muted", "No missing albums." }
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::CheckNavidrome),
                    if work == Work::CheckingNavidrome {
                        "Checking Navidrome..."
                    } else {
                        "Check Navidrome"
                    }
                }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::CheckLidarr),
                    if work == Work::CheckingLidarr {
                        "Checking Lidarr..."
                    } else {
                        "Check Lidarr"
                    }
                }
                if work == Work::SearchingAll {
                    button {
                        class: "bridge-button",
                        disabled: stop(),
                        onclick: move |_| stop.set(true),
                        if stop() {
                            "Stopping..."
                        } else {
                            "Stop"
                        }
                    }
                } else if targets > 0 {
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| act.call(Action::SearchAll),
                        {search_all_label(targets)}
                    }
                }
            }
            if let Some(text) = (page.check_text)() {
                p { class: "bridge-muted", role: "status", "{text}" }
            }
            if let Some(text) = (page.progress)() {
                p { class: "bridge-muted", role: "status", "{text}" }
            }
            if !failures.is_empty() {
                ul { class: "bridge-error",
                    for (index, failure) in failures.into_iter().enumerate() {
                        li { key: "{index}", "{failure}" }
                    }
                }
            }
            for group in groups {
                AlbumCard { key: "{group.spotify_album_id}", group, page, act }
            }
        }
    }
}

#[component]
fn Footer(id: String, groups: Vec<AlbumGroup>, busy: bool, act: Callback<Action>) -> Element {
    let mut warned = use_signal(|| false);
    let open = open_groups(&groups).len();
    let sync = offers_sync(&groups);
    let confirm = Route::BridgeConfirm { id: id.clone() };

    rsx! {
        section { class: "bridge-panel",
            if sync {
                p { class: "bridge-success", "Nothing needs an album choice. You can go straight to Sync." }
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| {
                        if open == 0 {
                            navigator().push(confirm.clone());
                        } else {
                            warned.set(true);
                        }
                    },
                    "Continue to Confirm"
                }
                if sync {
                    Link { to: Route::BridgeSync { id }, class: "bridge-button", "Go to Sync" }
                }
            }
            if warned() && open > 0 {
                p { class: "bridge-warning", role: "alert",
                    "Choose a release or skip each open album. Open albums: {open}."
                }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::SkipOpen),
                    "Skip unresolved albums"
                }
            }
        }
    }
}
