use std::collections::{HashMap, HashSet};

use bridge_core::decisions::match_counts;
use bridge_core::groups::{AlbumGroup, SearchMode};
use bridge_core::model::{
    Decision, DecisionRequest, Import, LidarrCheck, RevisionRequest, SearchRequest, SelectRequest,
    SkipRequest, TrackMatch,
};
use bridge_core::tracklist::TrackList;
use dioxus::prelude::*;
use dioxus::router::Navigator;

use crate::bridge::album_card::AlbumCard;
use crate::bridge::api::{self, ApiError};
use crate::bridge::logic::{
    can_continue_review, checked_text, confidence_label, decision_label, format_duration,
    group_label, library_detail, library_title, offer_sync_directly, open_groups, plain_search,
    rematch_text, run_in_sequence, search_all_label, search_targets, skip_unresolved_label,
    skipped_notice, track_title, unresolved_text,
};
use crate::bridge::{BackToImports, Waiting};
use crate::views::Route;

const CONFLICT: u16 = 409;
const BAD_REQUEST: u16 = 400;

const OPEN_TAB: &str = "const tab = window.open('', '_blank');
const url = await dioxus.recv();
if (!tab) { return false; }
if (url) { tab.opener = null; tab.location.replace(url); } else { tab.close(); }
return true;";

const SHOW_CARD: &str = "const id = await dioxus.recv();
const card = document.getElementById(id);
if (card) { card.scrollIntoView({ block: 'center' }); card.focus({ preventScroll: true }); }";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Work {
    Idle,
    Saving,
    Searching(String),
    SearchingAll,
    CheckingNavidrome,
    CheckingLidarr,
    LoadingSongs,
    OpeningLidarr,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Reload,
    Decide(usize, Decision),
    Search(String, SearchRequest),
    SearchAll,
    Choose(String, Option<String>),
    Skip(String, bool),
    CheckNavidrome,
    CheckLidarr,
    Songs {
        group: String,
        release: String,
        edition: Option<String>,
    },
    OpenLidarr(String),
    Continue,
    SkipUnresolved,
}

impl Action {
    fn work(&self) -> Work {
        match self {
            Self::Search(group, _) => Work::Searching(group.clone()),
            Self::SearchAll => Work::SearchingAll,
            Self::CheckNavidrome => Work::CheckingNavidrome,
            Self::CheckLidarr => Work::CheckingLidarr,
            Self::Songs { .. } => Work::LoadingSongs,
            Self::OpenLidarr(_) => Work::OpeningLidarr,
            _ => Work::Saving,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SongList {
    pub loading: bool,
    pub list: Option<TrackList>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Review {
    id: Signal<String>,
    import: Signal<Option<Import>>,
    pub work: Signal<Work>,
    stop: Signal<bool>,
    error: Signal<Option<String>>,
    check_text: Signal<Option<String>>,
    progress: Signal<Option<String>>,
    failures: Signal<Vec<String>>,
    pub checks: Signal<Vec<LidarrCheck>>,
    pub folds: Signal<HashMap<String, bool>>,
    pub expanded: Signal<HashSet<String>>,
    pub lists: Signal<HashMap<(String, String), SongList>>,
    pub lidarr_link: Signal<Option<(String, String)>>,
    pub show_unresolved: Signal<bool>,
}

impl Review {
    pub fn busy(self) -> bool {
        *self.work.read() != Work::Idle
    }

    fn id(self) -> String {
        self.id.peek().clone()
    }

    fn revision(self) -> u64 {
        self.import
            .peek()
            .as_ref()
            .map_or(0, |import| import.revision)
    }

    fn groups(self) -> Vec<AlbumGroup> {
        self.import
            .peek()
            .as_ref()
            .map_or_else(Vec::new, |import| import.groups.clone())
    }

    fn group_name(self, id: &str) -> String {
        self.groups()
            .iter()
            .find(|group| group.id == id)
            .map_or_else(|| "an album".to_string(), group_label)
    }

    fn replace(mut self, import: Import) {
        self.import.set(Some(import));
    }

    async fn reload(self) -> Result<(), ApiError> {
        self.replace(api::read_import(&self.id()).await?);
        Ok(())
    }

    async fn search(mut self, group: &str, request: &SearchRequest) -> Result<(), ApiError> {
        let chosen = |groups: Vec<AlbumGroup>| {
            groups
                .into_iter()
                .any(|g| g.id == group && g.selected.is_some())
        };
        let before = chosen(self.groups());
        self.replace(api::search_group(&self.id(), group, request).await?);
        if !before && chosen(self.groups()) {
            self.folds.write().remove(group);
        }
        Ok(())
    }

    async fn search_all(mut self) {
        self.stop.set(false);
        self.failures.set(Vec::new());
        let targets = search_targets(&self.groups());
        let total = targets.len();
        let result = run_in_sequence(
            &targets,
            |group, index| {
                let mut page = self;
                async move {
                    page.progress.set(Some(format!(
                        "Searching {} of {total}: {}. Waiting for MusicBrainz.",
                        index + 1,
                        page.group_name(&group)
                    )));
                    let request = plain_search(SearchMode::Auto, page.revision());
                    page.search(&group, &request).await
                }
            },
            || *self.stop.peek(),
            |failure: &ApiError| failure.status == CONFLICT || failure.status == BAD_REQUEST,
        )
        .await;
        let failures = result
            .failures
            .iter()
            .map(|failure| {
                format!(
                    "{}: {}",
                    self.group_name(&failure.id),
                    failure.error.message
                )
            })
            .collect();
        self.failures.set(failures);
        let outcome = if result.stopped {
            "Search stopped"
        } else {
            "Search finished"
        };
        self.progress.set(Some(format!(
            "{outcome}: {} of {total} albums searched.",
            result.completed.len()
        )));
    }

    async fn skip(mut self, group: &str, skipped: bool) -> Result<(), ApiError> {
        let request = SkipRequest {
            skipped,
            expected_revision: self.revision(),
        };
        self.replace(api::skip_group(&self.id(), group, &request).await?);
        self.folds.write().remove(group);
        Ok(())
    }

    async fn check_navidrome(mut self) -> Result<(), ApiError> {
        self.check_text
            .set(Some("Checking Navidrome for new songs...".to_string()));
        let request = RevisionRequest {
            expected_revision: self.revision(),
        };
        match api::rematch(&self.id(), &request).await {
            Ok(result) => {
                self.replace(result.import);
                self.check_text.set(Some(rematch_text(result.added)));
                Ok(())
            }
            Err(failure) => {
                self.check_text.set(None);
                Err(failure)
            }
        }
    }

    async fn check_lidarr(mut self) -> Result<(), ApiError> {
        self.check_text.set(Some(
            "Checking Lidarr. It only reads, it requests nothing.".to_string(),
        ));
        let request = RevisionRequest {
            expected_revision: self.revision(),
        };
        match api::check_lidarr(&self.id(), &request).await {
            Ok(checks) => {
                self.check_text.set(Some(checked_text(checks.len())));
                self.checks.set(checks);
                self.reload().await
            }
            Err(failure) => {
                self.check_text.set(None);
                Err(failure)
            }
        }
    }

    async fn songs(
        mut self,
        group: String,
        release: String,
        edition: Option<String>,
    ) -> Result<(), ApiError> {
        let key = (group, release);
        {
            let mut lists = self.lists.write();
            let entry = lists.entry(key.clone()).or_default();
            entry.loading = true;
            entry.error = None;
        }
        let answer = api::release_tracks(&self.id(), &key.0, &key.1, edition.as_deref()).await;
        match answer {
            Ok(reply) => {
                let changed = reply.revision != self.revision();
                self.lists.write().insert(
                    key,
                    SongList {
                        loading: false,
                        list: Some(reply.list),
                        error: None,
                    },
                );
                if changed {
                    self.reload().await?;
                }
            }
            Err(failure) => {
                let mut lists = self.lists.write();
                let entry = lists.entry(key).or_default();
                entry.loading = false;
                entry.error = Some(failure.message);
            }
        }
        Ok(())
    }

    async fn open_lidarr(mut self, group: String) -> Result<(), ApiError> {
        self.lidarr_link.set(None);
        let tab = document::eval(OPEN_TAB);
        match api::lidarr_page(&self.id(), &group, None).await {
            Ok(found) => {
                let sent = tab.send(&found.url).is_ok();
                if !sent || !matches!(tab.join::<bool>().await, Ok(true)) {
                    self.lidarr_link.set(Some((group, found.url)));
                }
                Ok(())
            }
            Err(failure) => {
                if tab.send("").is_err() {
                    tracing::warn!("the empty Lidarr tab could not be closed");
                }
                Err(failure)
            }
        }
    }

    fn continue_review(mut self, navigator: Navigator) {
        let groups = self.groups();
        if can_continue_review(&groups) {
            navigator.push(Route::BridgeConfirm { id: self.id() });
            return;
        }
        self.show_unresolved.set(true);
        if let Some(first) = open_groups(&groups).first() {
            self.folds.write().remove(&first.id);
            let card = document::eval(SHOW_CARD);
            if card.send(format!("group-{}", first.id)).is_err() {
                tracing::warn!("the first unresolved album could not be shown");
            }
        }
    }

    async fn skip_unresolved(mut self, navigator: Navigator) -> Result<(), ApiError> {
        let ids: Vec<String> = open_groups(&self.groups())
            .iter()
            .map(|group| group.id.clone())
            .collect();
        for (index, group) in ids.iter().enumerate() {
            self.progress
                .set(Some(format!("Skipping {} of {}", index + 1, ids.len())));
            if let Err(failure) = self.skip(group, true).await {
                self.progress.set(None);
                return Err(failure);
            }
        }
        self.progress.set(None);
        let id = self.id();
        if offer_sync_directly(&self.groups()) {
            navigator.push(Route::BridgeSync { id });
        } else {
            navigator.push(Route::BridgeConfirm { id });
        }
        Ok(())
    }

    async fn perform(mut self, action: Action, navigator: Navigator) -> Result<(), ApiError> {
        match action {
            Action::Reload => self.reload().await,
            Action::Decide(position, decision) => {
                let request = DecisionRequest {
                    position,
                    decision: Some(decision),
                    expected_revision: self.revision(),
                };
                self.replace(api::decide(&self.id(), &request).await?);
                Ok(())
            }
            Action::Search(group, request) => {
                self.search(&group, &request).await?;
                self.expanded.write().insert(group);
                Ok(())
            }
            Action::SearchAll => {
                self.search_all().await;
                Ok(())
            }
            Action::Choose(group, musicbrainz_id) => {
                let request = SelectRequest {
                    musicbrainz_id,
                    expected_revision: self.revision(),
                };
                self.replace(api::select_release(&self.id(), &group, &request).await?);
                self.expanded.write().remove(&group);
                self.folds.write().remove(&group);
                Ok(())
            }
            Action::Skip(group, skipped) => self.skip(&group, skipped).await,
            Action::CheckNavidrome => self.check_navidrome().await,
            Action::CheckLidarr => self.check_lidarr().await,
            Action::Songs {
                group,
                release,
                edition,
            } => self.songs(group, release, edition).await,
            Action::OpenLidarr(group) => self.open_lidarr(group).await,
            Action::Continue => {
                self.continue_review(navigator);
                Ok(())
            }
            Action::SkipUnresolved => self.skip_unresolved(navigator).await,
        }
    }

    async fn run(mut self, action: Action, navigator: Navigator) {
        if let Err(failure) = self.perform(action, navigator).await {
            self.error.set(Some(failure.message));
        }
        self.work.set(Work::Idle);
    }

    async fn open(mut self, navigator: Navigator) {
        if let Err(failure) = self.reload().await {
            self.error.set(Some(failure.message));
            return;
        }
        let awaiting = self
            .import
            .peek()
            .as_ref()
            .is_some_and(Import::is_awaiting_library);
        if awaiting && *self.work.peek() == Work::Idle {
            self.work.set(Work::CheckingNavidrome);
            self.run(Action::CheckNavidrome, navigator).await;
        }
    }
}

#[component]
pub fn BridgeReview(id: String) -> Element {
    rsx! {
        for current in [id] {
            ReviewPage { key: "{current}", id: current.clone() }
        }
    }
}

#[component]
fn ReviewPage(id: String) -> Element {
    let navigator = use_navigator();
    let id = use_signal(|| id);
    let mut page = Review {
        id,
        import: use_signal(|| None),
        work: use_signal(|| Work::Idle),
        stop: use_signal(|| false),
        error: use_signal(|| None),
        check_text: use_signal(|| None),
        progress: use_signal(|| None),
        failures: use_signal(Vec::new),
        checks: use_signal(Vec::new),
        folds: use_signal(HashMap::new),
        expanded: use_signal(HashSet::new),
        lists: use_signal(HashMap::new),
        lidarr_link: use_signal(|| None),
        show_unresolved: use_signal(|| false),
    };
    let act = use_callback(move |action: Action| {
        if *page.work.peek() != Work::Idle {
            return;
        }
        page.work.set(action.work());
        page.error.set(None);
        spawn(page.run(action, navigator));
    });
    use_future(move || page.open(navigator));

    let busy = page.busy();
    let current = page.import.read().clone();

    rsx! {
        section { class: "bridge-section",
            BackToImports {}
            h2 { "Review matches" }
            if let Some(message) = (page.error)() {
                p { class: "bridge-error", role: "alert", "{message}" }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::Reload),
                    "Reload"
                }
            }
            match current {
                None => rsx! {
                    if (page.error)().is_none() {
                        p { class: "bridge-muted", "Loading the playlist..." }
                    }
                },
                Some(import) => rsx! {
                    h3 { "{import.name}" }
                    if import.skipped_count > 0 {
                        p { class: "bridge-muted", {skipped_notice(import.skipped_count)} }
                    }
                    MatchedSongs { matches: import.matches.clone() }
                    DoubtfulSongs { matches: import.matches.clone(), busy, act }
                    MissingAlbums { groups: import.groups.clone(), revision: import.revision, page, act }
                    ReviewFooter { groups: import.groups, page, act }
                },
            }
        }
    }
}

#[component]
fn MatchedSongs(matches: Vec<TrackMatch>) -> Element {
    let matched: Vec<TrackMatch> = matches.into_iter().filter(match_counts).collect();

    rsx! {
        section { class: "bridge-section",
            h3 { "Matched songs ({matched.len()})" }
            if matched.is_empty() {
                p { class: "bridge-muted", "No matched songs yet." }
            } else {
                div { class: "bridge-table",
                    table {
                        thead {
                            tr {
                                th { scope: "col", "#" }
                                th { scope: "col", "Spotify" }
                                th { scope: "col", "Navidrome" }
                                th { scope: "col", "Match" }
                            }
                        }
                        tbody {
                            for found in matched {
                                tr { key: "{found.position}",
                                    td { "{found.position + 1}" }
                                    td { {track_title(&found.track)} }
                                    td { {library_title(&found)} }
                                    td { {confidence_label(found.confidence)} }
                                }
                            }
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
                        "Spotify: {track_title(&found.track)} ({format_duration(u64::from(found.track.duration_ms))}, {found.track.album})"
                    }
                    p {
                        "Navidrome: "
                        {found.library.as_ref().map_or_else(|| "no song".to_string(), library_detail)}
                    }
                    p { class: "bridge-muted", "Decision: {decision_label(found.decision)}" }
                    div { class: "bridge-actions",
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            aria_pressed: found.decision == Some(Decision::Accepted),
                            onclick: move |_| act.call(Action::Decide(found.position, Decision::Accepted)),
                            "Accept"
                        }
                        button {
                            class: "bridge-button",
                            disabled: busy,
                            aria_pressed: found.decision == Some(Decision::Rejected),
                            onclick: move |_| act.call(Action::Decide(found.position, Decision::Rejected)),
                            "Reject"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn MissingAlbums(
    groups: Vec<AlbumGroup>,
    revision: u64,
    page: Review,
    act: Callback<Action>,
) -> Element {
    let mut stop = page.stop;
    let work = (page.work)();
    let busy = page.busy();
    let searching = work == Work::SearchingAll;
    let targets = search_targets(&groups).len();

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
                if searching {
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
            if searching {
                Waiting {}
            }
            if !page.failures.read().is_empty() {
                ul { class: "bridge-error",
                    for (index, failure) in (page.failures)().into_iter().enumerate() {
                        li { key: "{index}", "{failure}" }
                    }
                }
            }
            for group in groups {
                AlbumCard { key: "{group.id}", group, revision, page, act }
            }
        }
    }
}

#[component]
fn ReviewFooter(groups: Vec<AlbumGroup>, page: Review, act: Callback<Action>) -> Element {
    let navigator = use_navigator();
    let busy = page.busy();
    let offer_sync = offer_sync_directly(&groups);
    let unresolved = open_groups(&groups).len();
    let id = page.id();

    rsx! {
        div { class: "bridge-panel",
            if offer_sync {
                p { "Nothing needs an album choice. You can go straight to Sync." }
            }
            div { class: "bridge-actions",
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::Continue),
                    "Continue to Confirm"
                }
                if offer_sync {
                    button {
                        class: "bridge-button",
                        disabled: busy,
                        onclick: move |_| {
                            navigator.push(Route::BridgeSync { id: id.clone() });
                        },
                        "Go to Sync"
                    }
                }
            }
            if (page.show_unresolved)() && unresolved > 0 {
                p { class: "bridge-warning", role: "alert", {unresolved_text(unresolved)} }
                button {
                    class: "bridge-button",
                    disabled: busy,
                    onclick: move |_| act.call(Action::SkipUnresolved),
                    {skip_unresolved_label(unresolved)}
                }
            }
        }
    }
}
