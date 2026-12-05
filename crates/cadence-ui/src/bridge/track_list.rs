use cadence_core::model::bridge::{SongState, TrackList};
use dioxus::prelude::*;

use super::logic::{
    apply_track_list, edition_label, format_duration, song_state_label, track_state,
};
use super::review::Review;
use super::{Failure, connected};

fn state_class(state: SongState) -> &'static str {
    match state {
        SongState::Found => "bridge-success",
        SongState::Probable => "bridge-warning",
        SongState::NotFound => "bridge-muted",
    }
}

#[component]
pub(super) fn TrackListPanel(group_id: String, musicbrainz_id: String, page: Review) -> Element {
    let mut edition = use_signal(|| None::<String>);
    let mut loaded = use_resource(move || {
        let group = group_id.clone();
        let release = musicbrainz_id.clone();
        let edition = edition();
        async move {
            let client = connected(page.client)?;
            let playlist = page.id.peek().clone();
            let list = client
                .track_list(&playlist, &group, &release, edition.as_deref())
                .await?;
            let found = page.session.peek().as_ref().and_then(|session| {
                session
                    .album_groups
                    .iter()
                    .find(|found| found.spotify_album_id == group)
                    .cloned()
            });
            if let Some(mut found) = found {
                apply_track_list(&mut found, &list);
                page.replace(found);
            }
            Ok(list)
        }
    });
    let loading = loaded.pending();
    let current = loaded.read().clone();

    rsx! {
        div { class: "bridge-panel",
            if loading {
                p { class: "bridge-muted", role: "status", "Loading songs..." }
            }
            match current {
                None => rsx! {},
                Some(Err(error)) => rsx! {
                    Failure { error,
                        button { class: "bridge-button", onclick: move |_| loaded.restart(), "Try again" }
                    }
                },
                Some(Ok(list)) => rsx! {
                    Songs {
                        list,
                        disabled: loading || page.busy(),
                        on_edition: move |id| edition.set(Some(id)),
                    }
                },
            }
        }
    }
}

#[component]
fn Songs(list: TrackList, disabled: bool, on_edition: EventHandler<String>) -> Element {
    rsx! {
        if list.tracks.is_empty() {
            p { class: "bridge-warning", "MusicBrainz has no song list for this release." }
        }
        if list.editions.len() > 1 {
            label { class: "bridge-field",
                "Version"
                select { disabled, onchange: move |event| on_edition.call(event.value()),
                    for edition in list.editions.iter() {
                        option {
                            key: "{edition.id}",
                            value: "{edition.id}",
                            selected: list.edition_id.as_ref() == Some(&edition.id),
                            {edition_label(edition)}
                        }
                    }
                }
                span { class: "bridge-muted", "Lidarr may download a different version." }
            }
        }
        ul { class: "bridge-list",
            for (index, song) in list.songs.iter().enumerate() {
                li { key: "{index}", class: state_class(song.state),
                    "{song_state_label(song.state)}: {song.name}"
                }
            }
        }
        ul { class: "bridge-list",
            for (index, track) in list.tracks.iter().enumerate() {
                li { key: "{index}",
                    "{track.disc}-{track.number} {track.title} "
                    span { class: "bridge-muted",
                        "- {track.artist} "
                        {track.length_ms.map(|ms| format_duration(u64::from(ms))).unwrap_or_default()}
                    }
                    if !track.matches.is_empty() {
                        span { class: "bridge-note {state_class(track_state(track))}",
                            "Your playlist: {song_state_label(track_state(track))}"
                        }
                    }
                }
            }
        }
    }
}
