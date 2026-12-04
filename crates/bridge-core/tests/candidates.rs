#[allow(dead_code)]
mod common;

use bridge_core::candidates::{AlbumCandidate, apply_search, merge_candidates};
use bridge_core::groups::{AlbumGroup, LastSearch, SearchMode, build_album_groups};
use bridge_core::matching::pick_match;
use bridge_core::model::SourceTrack;
use bridge_core::tracklist::{Edition, ReleaseTrack, SongMatch, SongState, build_track_list};
use common::track;

fn source(id: &str, name: &str, isrc: Option<&str>) -> SourceTrack {
    SourceTrack {
        id: id.into(),
        name: name.into(),
        album_id: "alb-1".into(),
        isrc: isrc.map(String::from),
        ..track()
    }
}

fn t1() -> SourceTrack {
    source("t1", "Alpha", Some("USAAA0000001"))
}

fn t2() -> SourceTrack {
    source("t2", "Beta", None)
}

fn t3() -> SourceTrack {
    source("t3", "Gamma", Some("USAAA0000003"))
}

fn group(tracks: &[SourceTrack]) -> AlbumGroup {
    let matches: Vec<_> = tracks
        .iter()
        .enumerate()
        .map(|(position, t)| pick_match(position, t, &[]))
        .collect();
    build_album_groups(&matches, Vec::new()).remove(0)
}

fn candidate(id: &str) -> AlbumCandidate {
    AlbumCandidate {
        musicbrainz_id: id.into(),
        name: "Other".into(),
        artist: "Artist".into(),
        artist_mb_id: None,
        primary_type: Some("Album".into()),
        secondary_types: Vec::new(),
        year: None,
        matched_track_ids: Vec::new(),
        probable_track_ids: Vec::new(),
    }
}

fn named(id: &str, name: &str) -> AlbumCandidate {
    AlbumCandidate {
        name: name.into(),
        ..candidate(id)
    }
}

fn typed(id: &str, primary: Option<&str>) -> AlbumCandidate {
    AlbumCandidate {
        primary_type: primary.map(String::from),
        ..candidate(id)
    }
}

fn dated(id: &str, primary: &str, year: i32) -> AlbumCandidate {
    AlbumCandidate {
        year: Some(year),
        ..typed(id, Some(primary))
    }
}

fn secondary(id: &str, kind: &str) -> AlbumCandidate {
    AlbumCandidate {
        secondary_types: vec![kind.into()],
        ..candidate(id)
    }
}

fn proven(track_id: &str, found: Vec<AlbumCandidate>) -> Vec<AlbumCandidate> {
    found
        .into_iter()
        .map(|c| AlbumCandidate {
            matched_track_ids: vec![track_id.into()],
            ..c
        })
        .collect()
}

fn likely(track_id: &str, found: Vec<AlbumCandidate>) -> Vec<AlbumCandidate> {
    found
        .into_iter()
        .map(|c| AlbumCandidate {
            probable_track_ids: vec![track_id.into()],
            ..c
        })
        .collect()
}

fn collected(batches: Vec<Vec<AlbumCandidate>>) -> Vec<AlbumCandidate> {
    let mut found = Vec::new();
    for batch in batches {
        merge_candidates(&mut found, batch);
    }
    found
}

fn on_both_codes(group: &mut AlbumGroup, found: Vec<AlbumCandidate>) {
    let batches = vec![proven("t1", found.clone()), proven("t3", found)];
    apply_search(group, SearchMode::Auto, collected(batches));
}

fn by_album(group: &mut AlbumGroup, found: Vec<AlbumCandidate>) {
    apply_search(group, SearchMode::Album, found);
}

fn ids(group: &AlbumGroup) -> Vec<&str> {
    group
        .candidates
        .iter()
        .map(|c| c.musicbrainz_id.as_str())
        .collect()
}

fn two_releases() -> Vec<AlbumCandidate> {
    vec![named("X", "Other"), named("Y", "Another")]
}

#[test]
fn merges_candidates_by_release_group_id_joins_tracks_and_fills_missing_fields() {
    let first = AlbumCandidate {
        artist: String::new(),
        ..candidate("rg-1")
    };
    let second = AlbumCandidate {
        year: Some(2001),
        artist_mb_id: Some("artist-1".into()),
        ..candidate("rg-1")
    };
    let mut group = group(&[t1(), t2()]);
    let batches = vec![proven("t1", vec![first]), likely("t2", vec![second])];
    apply_search(&mut group, SearchMode::Auto, collected(batches));

    assert_eq!(
        group.candidates,
        [AlbumCandidate {
            artist_mb_id: Some("artist-1".into()),
            year: Some(2001),
            matched_track_ids: vec!["t1".into()],
            probable_track_ids: vec!["t2".into()],
            ..candidate("rg-1")
        }]
    );
}

#[test]
fn a_proven_track_is_not_also_probable() {
    let batches = vec![
        likely("t1", vec![candidate("rg-1")]),
        proven("t1", vec![candidate("rg-1")]),
        proven("t1", vec![candidate("rg-1")]),
    ];
    let found = collected(batches);
    assert_eq!(found[0].matched_track_ids, ["t1"]);
    assert!(found[0].probable_track_ids.is_empty());
}

#[test]
fn sorts_by_matched_tracks_then_equal_title_then_type_then_year_then_id() {
    let results = vec![
        dated("A", "Single", 2000),
        dated("B", "EP", 2010),
        AlbumCandidate {
            name: "Album".into(),
            ..dated("C", "Single", 2005)
        },
        dated("I", "Album", 1985),
        dated("D", "Album", 1990),
        dated("mb-a", "Album", 2000),
        dated("mb-z", "Album", 2000),
        dated("E", "EP", 1980),
        dated("F", "Single", 1975),
        AlbumCandidate {
            year: Some(1970),
            ..secondary("G", "Live")
        },
        AlbumCandidate {
            year: Some(1960),
            ..typed("H", None)
        },
    ];
    let mut group = group(&[t1(), t2()]);
    let batches = vec![
        proven("t1", results),
        likely("t2", vec![dated("B", "EP", 2010)]),
    ];
    apply_search(&mut group, SearchMode::Auto, collected(batches));

    assert_eq!(
        ids(&group),
        ["B", "C", "I", "D", "mb-a", "mb-z", "E", "F", "A", "H", "G"]
    );
}

#[test]
fn preselects_the_only_full_album_whose_artist_matches_the_group() {
    let mut group = group(&[t1(), t3()]);
    on_both_codes(&mut group, vec![candidate("full"), typed("ep", Some("EP"))]);
    assert_eq!(group.selected.as_deref(), Some("full"));
}

#[test]
fn preselects_nothing_when_several_full_albums_match_and_none_has_the_title() {
    let mut group = group(&[t1(), t2()]);
    by_album(&mut group, two_releases());
    assert_eq!(group.selected, None);
}

#[test]
fn preselects_the_only_full_album_with_the_album_title_when_others_also_match() {
    let mut group = group(&[t1(), t3()]);
    on_both_codes(
        &mut group,
        vec![named("other", "Other"), named("title", "album")],
    );
    assert_eq!(group.selected.as_deref(), Some("title"));
}

#[test]
fn preselects_nothing_when_two_full_albums_have_the_album_title() {
    let mut group = group(&[t1(), t2()]);
    by_album(&mut group, vec![named("a", "Album"), named("b", "Album")]);
    assert_eq!(group.selected, None);
}

#[test]
fn never_preselects_anything_but_a_full_album_of_the_artist_when_there_is_a_choice() {
    let cases = [
        typed("ep", Some("EP")),
        typed("single", Some("Single")),
        secondary("comp", "Compilation"),
        secondary("live", "Live"),
        secondary("remix", "Remix"),
        typed("unknown", None),
        AlbumCandidate {
            artist: "Someone Else".into(),
            ..candidate("other-artist")
        },
    ];
    for case in cases {
        let id = case.musicbrainz_id.clone();
        let mut group = group(&[t1(), t3()]);
        on_both_codes(&mut group, vec![case, typed("second", Some("EP"))]);
        assert_eq!(group.selected, None, "{id}");
    }
}

#[test]
fn keeps_a_choice_the_user_made_when_a_new_search_still_lists_it() {
    let mut group = group(&[t1(), t2()]);
    by_album(&mut group, two_releases());
    group.selected = Some("Y".into());
    by_album(&mut group, two_releases());
    assert_eq!(group.selected.as_deref(), Some("Y"));
}

#[test]
fn chosen_release_kept_when_new_search_misses_it() {
    let mut group = group(&[t1(), t2()]);
    by_album(&mut group, two_releases());
    group.selected = Some("Y".into());
    by_album(&mut group, vec![named("Z", "Other")]);

    assert_eq!(group.selected.as_deref(), Some("Y"));
    let mut listed = ids(&group);
    listed.sort();
    assert_eq!(listed, ["Y", "Z"]);
    assert_eq!(
        group.last_search,
        Some(LastSearch {
            mode: SearchMode::Album,
            found: 1
        })
    );
}

#[test]
fn only_release_found_is_selected() {
    let cases = [
        candidate("only"),
        typed("only", Some("EP")),
        AlbumCandidate {
            artist: "Nujabes / fat jon".into(),
            ..candidate("only")
        },
    ];
    for case in cases {
        let mut group = group(&[t1()]);
        by_album(&mut group, vec![case]);
        assert_eq!(group.selected.as_deref(), Some("only"));
    }
}

#[test]
fn only_various_artists_release_stays_open() {
    let mut group = group(&[t1()]);
    let various = AlbumCandidate {
        artist: "Various Artists".into(),
        ..candidate("va")
    };
    apply_search(&mut group, SearchMode::Auto, proven("t1", vec![various]));
    assert_eq!(group.selected, None);
}

#[test]
fn never_preselects_among_several_releases_without_proof_that_every_song_is_on_it() {
    let releases = vec![candidate("full"), candidate("other")];
    let mut searched_by_album = group(&[t1()]);
    by_album(&mut searched_by_album, releases.clone());
    assert_eq!(searched_by_album.selected, None);

    let mut searched_by_title = group(&[t1()]);
    apply_search(
        &mut searched_by_title,
        SearchMode::Auto,
        likely("t1", releases),
    );
    assert_eq!(searched_by_title.selected, None);
}

#[test]
fn keeps_the_list_when_a_search_finds_nothing_and_says_so() {
    let mut group = group(&[t1()]);
    apply_search(
        &mut group,
        SearchMode::Auto,
        proven("t1", vec![candidate("rg-1")]),
    );
    by_album(&mut group, Vec::new());

    assert_eq!(ids(&group), ["rg-1"]);
    assert_eq!(group.selected.as_deref(), Some("rg-1"));
    assert_eq!(
        group.last_search,
        Some(LastSearch {
            mode: SearchMode::Album,
            found: 0
        })
    );
}

#[test]
fn counts_a_release_listed_twice_once() {
    let mut group = group(&[t1()]);
    by_album(&mut group, vec![candidate("rg-1"), candidate("rg-1")]);
    assert_eq!(ids(&group), ["rg-1"]);
    assert_eq!(group.last_search.map(|s| s.found), Some(1));
}

#[test]
fn loads_the_songs_of_a_release_and_records_what_it_proves() {
    let mut group = group(&[t1(), t2(), t3()]);
    by_album(&mut group, vec![candidate("rg-1")]);
    let editions = vec![Edition {
        id: "e1".into(),
        title: "Album".into(),
        date: None,
        country: None,
        format: None,
        track_count: None,
        official: true,
    }];
    let release_tracks = vec![
        ReleaseTrack {
            disc: 1,
            number: "1".into(),
            title: "Other name".into(),
            artist: "X".into(),
            length_ms: None,
            isrcs: vec!["USAAA0000001".into()],
        },
        ReleaseTrack {
            disc: 1,
            number: "2".into(),
            title: "Beta".into(),
            artist: "Artist".into(),
            length_ms: None,
            isrcs: Vec::new(),
        },
    ];

    let list = build_track_list(
        &group,
        "rg-1",
        editions.clone(),
        Some("e1".into()),
        release_tracks,
    );

    assert_eq!(list.musicbrainz_id, "rg-1");
    assert_eq!(list.edition_id.as_deref(), Some("e1"));
    assert_eq!(list.editions, editions);
    let states: Vec<_> = list.songs.iter().map(|s| s.state).collect();
    assert_eq!(
        states,
        [SongState::Found, SongState::Probable, SongState::NotFound]
    );
    assert_eq!(
        list.tracks[0].matches,
        [SongMatch {
            track_id: "t1".into(),
            state: SongState::Found
        }]
    );

    let with_state = |state: SongState| {
        list.songs
            .iter()
            .filter(|s| s.state == state)
            .map(|s| s.track_id.clone())
            .collect::<Vec<_>>()
    };
    let proof = AlbumCandidate {
        matched_track_ids: with_state(SongState::Found),
        probable_track_ids: with_state(SongState::Probable),
        ..group.candidates[0].clone()
    };
    merge_candidates(&mut group.candidates, vec![proof]);
    assert_eq!(group.candidates.len(), 1);
    assert_eq!(group.candidates[0].matched_track_ids, ["t1"]);
    assert_eq!(group.candidates[0].probable_track_ids, ["t2"]);
}

#[test]
fn searches_again_after_a_restart_from_saved_progress() {
    let mut group = group(&[t1(), t2()]);
    by_album(&mut group, vec![named("X", "Other")]);
    group.selected = Some("X".into());
    let saved = serde_json::to_string(&group).unwrap();
    let mut restarted: AlbumGroup = serde_json::from_str(&saved).unwrap();

    by_album(&mut restarted, vec![named("X", "Other")]);

    assert_eq!(ids(&restarted), ["X"]);
    assert_eq!(restarted.selected.as_deref(), Some("X"));
}

#[test]
fn search_modes_use_the_api_names() {
    let modes = [
        SearchMode::Auto,
        SearchMode::Song,
        SearchMode::Album,
        SearchMode::Artist,
        SearchMode::MusicBrainzId,
    ];
    assert_eq!(
        serde_json::to_string(&modes).unwrap(),
        r#"["auto","song","album","artist","mbid"]"#
    );
}
