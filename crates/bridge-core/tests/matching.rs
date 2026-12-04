mod common;

use bridge_core::decisions::match_counts;
use bridge_core::matching::duration_close;
use bridge_core::model::{
    Confidence, Decision, LibraryQuery, LibrarySong, MatchMethod, SourceTrack, TrackMatch,
};
use bridge_core::normalize::{artist_overlap, normalize, normalize_isrc, version_key};
use common::{match_with, song, track};

fn match_one(track: &SourceTrack, songs: &[LibrarySong]) -> TrackMatch {
    match_with(0, track, |_| songs.to_vec())
}

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn overlap(artists: &[&str], other: &str) -> bool {
    artist_overlap(&names(artists), other)
}

fn named(name: &str) -> SourceTrack {
    SourceTrack {
        name: name.into(),
        ..track()
    }
}

fn titled(title: &str) -> LibrarySong {
    LibrarySong {
        title: title.into(),
        ..song()
    }
}

fn with_id(id: &str) -> LibrarySong {
    LibrarySong {
        id: id.into(),
        ..song()
    }
}

fn on_album(id: &str, album: &str) -> LibrarySong {
    LibrarySong {
        id: id.into(),
        album: album.into(),
        ..song()
    }
}

fn assert_found(m: &TrackMatch, confidence: Confidence, doubtful: bool) {
    assert_eq!((m.confidence, m.doubtful), (confidence, doubtful), "{m:?}");
}

fn found_id(m: &TrackMatch) -> Option<&str> {
    m.library.as_ref().map(|s| s.id.as_str())
}

#[test]
fn normalize_lowercases() {
    assert_eq!(normalize("Hello World"), "hello world");
}

#[test]
fn normalize_lowercases_and_trims() {
    assert_eq!(normalize("  Hello World  "), "hello world");
}

#[test]
fn normalize_strips_parenthetical_tags() {
    assert_eq!(normalize("Song (2021 Remastered)"), "song");
    assert_eq!(normalize("Song (Remastered 2011)"), "song");
}

#[test]
fn normalize_strips_bracket_tags() {
    assert_eq!(normalize("Song [Deluxe Edition]"), "song");
}

#[test]
fn normalize_removes_punctuation_but_keeps_apostrophes() {
    assert_eq!(normalize("Don't Stop!"), "don't stop");
    assert_eq!(normalize("Rock 'n' Roll"), "rock 'n' roll");
    assert_eq!(normalize("Song: Part 2!"), "song part 2");
}

#[test]
fn normalize_strips_remaster_suffixes() {
    assert_eq!(normalize("Song - Remastered 2020"), "song");
    assert_eq!(normalize("Song - Remastered"), "song");
}

#[test]
fn normalize_collapses_whitespace() {
    assert_eq!(normalize("  hello   world  "), "hello world");
}

#[test]
fn normalize_keeps_numbers_in_brackets() {
    for (title, expected) in [
        ("Song (Part 1)", "song part 1"),
        ("Song [Pt. 2]", "song pt 2"),
        ("Song (Vol. 3)", "song vol 3"),
        ("Song (No. 2)", "song no 2"),
        ("Song (Chapter 4)", "song chapter 4"),
        ("Song (Part II)", "song part ii"),
    ] {
        assert_eq!(normalize(title), expected, "{title}");
    }
}

#[test]
fn normalize_separates_numbered_parts() {
    assert_ne!(normalize("Song (Part 1)"), normalize("Song (Part 2)"));
}

#[test]
fn normalize_still_removes_other_brackets() {
    assert_eq!(normalize("Song (Remastered 2011)"), "song");
    assert_eq!(normalize("Song [Deluxe Edition]"), "song");
    assert_eq!(normalize("Song (Live)"), "song");
    assert_eq!(normalize("Song (Part Civil)"), "song");
}

#[test]
fn normalize_keeps_accents_and_non_latin_scripts() {
    assert_eq!(normalize("Beyonc\u{e9}"), "beyonc\u{e9}");
    assert_eq!(normalize("Beyonce\u{301}"), "beyonc\u{e9}");
    assert_eq!(normalize("夜に駆ける"), "夜に駆ける");
    assert_eq!(normalize("Кино!"), "кино");
    assert_eq!(normalize("हिन्दी"), "हिन्दी");
    assert!(overlap(&["Кино"], "Кино"));
    let hindi = SourceTrack {
        name: "हिन्दी".into(),
        artists: names(&["米津玄師"]),
        ..track()
    };
    let found = LibrarySong {
        title: "हिन्दी".into(),
        artist: "米津玄師".into(),
        ..song()
    };
    assert_eq!(match_one(&hindi, &[found]).confidence, Confidence::High);
}

#[test]
fn normalize_folds_compatibility_characters() {
    assert_eq!(normalize("Ｓｏｎｇ　２"), "song 2");
    assert_eq!(normalize("ﬁre"), "fire");
    assert_eq!(
        normalize("E\u{301}te\u{301} Franc\u{327}ais"),
        "été français"
    );
}

#[test]
fn normalize_typographic_apostrophe_and_accents() {
    assert_eq!(normalize("Don’t Be Afraid"), normalize("Don't be afraid"));
    assert_ne!(normalize("Émilie"), normalize("emilie"));
    let m = match_one(&named("Time Warp"), &[titled("The Time Warp")]);
    assert_eq!(m.confidence, Confidence::High);
}

#[test]
fn version_key_ignores_remasters_and_featured_artists() {
    assert_eq!(version_key("Song - Live / Remastered 2011"), "live");
    assert_eq!(version_key("Song (feat. Demo)"), "");
    assert_eq!(version_key("Song - B Remixed Version"), "b remix");
}

#[test]
fn normalize_isrc_ignores_case_and_hyphens() {
    assert_eq!(normalize_isrc(" gb-um7-10-29604 "), "GBUM71029604");
}

#[test]
fn duration_close_within_default_tolerance() {
    assert!(duration_close(240000, 241, 3000));
    assert!(duration_close(240000, 237, 3000));
    assert!(duration_close(354000, 354, 3000));
    assert!(duration_close(354000, 356, 3000));
    assert!(duration_close(354000, 351, 3000));
}

#[test]
fn duration_close_outside_default_tolerance() {
    assert!(!duration_close(240000, 250, 3000));
    assert!(!duration_close(354000, 360, 3000));
    assert!(!duration_close(354000, 340, 3000));
}

#[test]
fn duration_close_respects_custom_tolerance() {
    assert!(duration_close(240000, 245, 5000));
    assert!(!duration_close(240000, 246, 5000));
}

#[test]
fn artist_overlap_matches_exact_artist() {
    assert!(overlap(&["Queen"], "Queen"));
    assert!(overlap(&["Led Zeppelin"], "Led Zeppelin"));
}

#[test]
fn artist_overlap_matches_one_of_several() {
    assert!(overlap(
        &["Freddie Mercury", "David Bowie"],
        "Freddie Mercury"
    ));
}

#[test]
fn artist_overlap_matches_library_credit_containing_artist() {
    assert!(overlap(&["Alice"], "Alice & Bob"));
    assert!(overlap(&["Queen"], "Queen & David Bowie"));
}

#[test]
fn artist_overlap_rejects_unrelated_artists() {
    assert!(!overlap(&["Queen"], "Pink Floyd"));
    assert!(!overlap(&["Beatles"], "Queen"));
}

#[test]
fn artist_overlap_matches_whole_names_only() {
    assert!(!overlap(&["Air"], "Airbourne"));
    assert!(!overlap(&["Air"], "Air Supply"));
    assert!(overlap(&["Queen"], "Queen & David Bowie"));
    assert!(overlap(&["Queen"], "David Bowie feat. Queen"));
    assert!(overlap(&["Simon & Garfunkel"], "Simon and Garfunkel"));
    assert!(overlap(&["AC/DC"], "AC/DC"));
}

#[test]
fn isrc_matches_any_of_several_as_certain() {
    let t = SourceTrack {
        isrc: Some("gb-um7-10-29604".into()),
        ..named("One")
    };
    let found = LibrarySong {
        id: "a".into(),
        title: "Other".into(),
        artist: "Nobody".into(),
        isrcs: names(&["XX0000000000", "GBUM71029604"]),
        ..song()
    };
    let m = match_one(&t, &[found]);
    assert_found(&m, Confidence::Exact, false);
    assert_eq!(m.method, Some(MatchMethod::Isrc));
    assert_eq!(found_id(&m), Some("a"));
}

#[test]
fn musicbrainz_id_alone_is_never_a_match_method() {
    let t = SourceTrack {
        duration_ms: 400000,
        ..track()
    };
    let found = LibrarySong {
        musicbrainz_id: Some("mb-1".into()),
        ..song()
    };
    let m = match_one(&t, &[found]);
    assert_found(&m, Confidence::Low, true);
    assert_eq!(m.method, Some(MatchMethod::TitleArtist));
}

#[test]
fn title_and_artist_within_three_seconds_is_high() {
    let found = LibrarySong {
        duration_s: 203,
        ..song()
    };
    assert_found(&match_one(&track(), &[found]), Confidence::High, false);
}

#[test]
fn same_artist_with_another_length_is_doubtful() {
    let found = LibrarySong {
        duration_s: 204,
        album: "Elsewhere".into(),
        ..song()
    };
    assert_found(&match_one(&track(), &[found]), Confidence::Low, true);
}

#[test]
fn close_length_with_another_artist_is_doubtful() {
    let found = LibrarySong {
        artist: "Somebody Else".into(),
        ..song()
    };
    assert_found(&match_one(&track(), &[found]), Confidence::Low, true);
}

#[test]
fn same_title_only_is_no_match() {
    let found = LibrarySong {
        artist: "Somebody Else".into(),
        duration_s: 500,
        ..song()
    };
    let m = match_one(&track(), &[found]);
    assert_eq!(m.confidence, Confidence::None);
    assert_eq!(m.library, None);
}

#[test]
fn different_versions_are_doubtful() {
    for (source, library) in [
        ("Song - Live", "Song"),
        ("Song", "Song (Acoustic Version)"),
        ("Song - Skrillex Remix", "Song"),
        ("Song [Instrumental]", "Song"),
        ("Song", "Song (Karaoke)"),
        ("Song - Demo", "Song"),
        ("Song - Live", "Song (Acoustic)"),
        ("Song - A Remix", "Song - B Remix"),
    ] {
        let m = match_one(&named(source), &[titled(library)]);
        assert_found(&m, Confidence::Low, true);
    }
}

#[test]
fn same_versions_are_not_doubtful() {
    for (source, library) in [
        ("Song - 2011 Remaster", "Song"),
        ("Song", "Song (Remastered 2009)"),
        ("Song - Live", "Song (Live Version)"),
        ("Song - Live / Remastered 2011", "Song (Live)"),
    ] {
        let m = match_one(&named(source), &[titled(library)]);
        assert_found(&m, Confidence::High, false);
    }
}

#[test]
fn prefers_the_same_version() {
    let live = LibrarySong {
        id: "a".into(),
        ..titled("Song (Live)")
    };
    let m = match_one(&track(), &[live, with_id("b")]);
    assert_eq!(found_id(&m), Some("b"));
}

#[test]
fn chooses_the_same_album_first() {
    let t = SourceTrack {
        album: "Wanted".into(),
        ..track()
    };
    let m = match_one(
        &t,
        &[
            on_album("a", "Other"),
            on_album("c", "Wanted"),
            on_album("b", "Wanted"),
        ],
    );
    assert_eq!(found_id(&m), Some("b"));
}

#[test]
fn chooses_the_lowest_id_on_different_albums() {
    let t = SourceTrack {
        album: "Wanted".into(),
        ..track()
    };
    let m = match_one(&t, &[on_album("z", "One"), on_album("m", "Two")]);
    assert_eq!(found_id(&m), Some("m"));
    assert_found(&m, Confidence::High, false);
}

#[test]
fn never_matches_an_empty_title_or_artist() {
    let m = match_one(&named("???"), &[titled("!!!")]);
    assert_eq!(m.confidence, Confidence::None);
    let t = SourceTrack {
        artists: names(&["!!!"]),
        ..track()
    };
    let found = LibrarySong {
        artist: "???".into(),
        ..song()
    };
    assert_eq!(match_one(&t, &[found]).confidence, Confidence::None);
    let t = SourceTrack {
        artists: Vec::new(),
        ..track()
    };
    assert_eq!(match_one(&t, &[song()]).confidence, Confidence::None);
    assert!(!overlap(&["!!!"], "???"));
}

#[test]
fn searches_again_with_the_title_alone() {
    let mut queries = Vec::new();
    let m = match_with(0, &named("Song - 2011 Remaster"), |q: &LibraryQuery| {
        queries.push(q.text.clone());
        if queries.len() == 1 {
            Vec::new()
        } else {
            vec![song()]
        }
    });
    assert_eq!(queries, ["Artist Song - 2011 Remaster", "Song"]);
    assert_eq!(m.confidence, Confidence::High);
}

#[test]
fn does_not_search_again_after_a_match() {
    let mut calls = 0;
    match_with(0, &track(), |_| {
        calls += 1;
        vec![song()]
    });
    assert_eq!(calls, 1);
}

#[test]
fn counts_a_doubtful_match_only_when_accepted() {
    let found = LibrarySong {
        duration_s: 204,
        album: "Elsewhere".into(),
        ..song()
    };
    let mut m = match_one(&track(), &[found]);
    assert!(m.doubtful);
    assert!(!match_counts(&m));
    m.decision = Some(Decision::Rejected);
    assert!(!match_counts(&m));
    m.decision = Some(Decision::Accepted);
    assert!(match_counts(&m));
    m.decision = None;
    m.doubtful = false;
    m.confidence = Confidence::High;
    assert!(match_counts(&m));
}

fn time_warp() -> SourceTrack {
    SourceTrack {
        name: "Time Warp".into(),
        artists: names(&["Little Nell", "Patricia Quinn"]),
        album: "The Rocky Horror Picture Show - Original Soundtrack".into(),
        duration_ms: 199366,
        ..track()
    }
}

fn entry() -> LibrarySong {
    LibrarySong {
        title: "Time Warp".into(),
        artist: "Original Cast".into(),
        album: "The Rocky Horror Picture Show".into(),
        duration_s: 203,
        ..song()
    }
}

#[test]
fn soundtracks_match_without_asking() {
    for found in [
        entry(),
        LibrarySong {
            title: "The Time Warp".into(),
            ..entry()
        },
        LibrarySong {
            album: "Rocky Horror Picture Show (Original Motion Picture Soundtrack)".into(),
            ..entry()
        },
    ] {
        let m = match_one(&time_warp(), &[found]);
        assert_found(&m, Confidence::High, false);
        assert_eq!(m.method, Some(MatchMethod::TitleAlbum));
    }
}

#[test]
fn small_length_difference_is_accepted_for_same_artist_and_album() {
    let found = LibrarySong {
        duration_s: 204,
        ..song()
    };
    assert_found(&match_one(&track(), &[found]), Confidence::High, false);
}

#[test]
fn soundtracks_ask_about_differences() {
    for found in [
        LibrarySong {
            duration_s: 260,
            ..entry()
        },
        LibrarySong {
            title: "Let's Do the Time Warp Again".into(),
            ..entry()
        },
        LibrarySong {
            title: "Time Warp (Reprise)".into(),
            ..entry()
        },
        LibrarySong {
            title: "Time Warp (Live)".into(),
            ..entry()
        },
    ] {
        let m = match_one(&time_warp(), &[found]);
        assert_found(&m, Confidence::Low, true);
    }
}

#[test]
fn another_artist_on_another_album_shows_the_closest_song() {
    let hits = "The Very Greatest Hits";
    for (t, found) in [
        (
            time_warp(),
            LibrarySong {
                album: "Halloween Party Songs".into(),
                ..entry()
            },
        ),
        (
            time_warp(),
            LibrarySong {
                album: "The Rocky Horror Show".into(),
                ..entry()
            },
        ),
        (
            SourceTrack {
                album: hits.into(),
                ..time_warp()
            },
            LibrarySong {
                album: hits.into(),
                ..entry()
            },
        ),
    ] {
        let m = match_one(&t, std::slice::from_ref(&found));
        assert_eq!(m.confidence, Confidence::None);
        assert_eq!(m.library, None);
        assert_eq!(m.closest, Some(found));
    }
}

#[test]
fn prefers_the_sure_song_to_a_reprise() {
    let reprise = LibrarySong {
        id: "r".into(),
        title: "Time Warp (Reprise)".into(),
        duration_s: 199,
        ..entry()
    };
    let sure = LibrarySong {
        id: "ok".into(),
        ..entry()
    };
    assert_eq!(
        found_id(&match_one(&time_warp(), &[reprise, sure])),
        Some("ok")
    );
}

#[test]
fn numbered_parts_do_not_match_each_other() {
    let found = LibrarySong {
        id: "p2".into(),
        ..titled("Song (Part 2)")
    };
    let m = match_one(&named("Song (Part 1)"), &[found]);
    assert_eq!(m.confidence, Confidence::None);
}

fn library() -> Vec<LibrarySong> {
    vec![
        LibrarySong {
            id: "ns-1".into(),
            title: "Bohemian Rhapsody".into(),
            artist: "Queen".into(),
            album: "A Night at the Opera".into(),
            duration_s: 354,
            isrcs: names(&["GBUM71029604"]),
            ..song()
        },
        LibrarySong {
            id: "ns-3".into(),
            title: "Hotel California".into(),
            artist: "Eagles".into(),
            album: "Hotel California".into(),
            duration_s: 391,
            ..song()
        },
    ]
}

fn match_in_library(track: &SourceTrack) -> TrackMatch {
    match_with(0, track, |query| {
        let text = query.text.to_lowercase();
        library()
            .into_iter()
            .filter(|s| {
                let known = format!("{} {}", s.title, s.artist).to_lowercase();
                text.split_whitespace().any(|word| known.contains(word))
            })
            .collect()
    })
}

fn source(name: &str, artist: &str, album: &str, duration_ms: u32) -> SourceTrack {
    SourceTrack {
        name: name.into(),
        artists: names(&[artist]),
        album: album.into(),
        duration_ms,
        ..track()
    }
}

#[test]
fn finds_an_exact_isrc_match() {
    let t = SourceTrack {
        isrc: Some("GBUM71029604".into()),
        ..source("Bohemian Rhapsody", "Queen", "A Night at the Opera", 354000)
    };
    let m = match_in_library(&t);
    assert_eq!(m.confidence, Confidence::Exact);
    assert_eq!(m.method, Some(MatchMethod::Isrc));
    assert_eq!(found_id(&m), Some("ns-1"));
}

#[test]
fn finds_a_high_title_and_artist_match_without_isrc() {
    let m = match_in_library(&source(
        "Hotel California",
        "Eagles",
        "Hotel California",
        391000,
    ));
    assert_found(&m, Confidence::High, false);
    assert_eq!(m.method, Some(MatchMethod::TitleArtist));
    assert_eq!(found_id(&m), Some("ns-3"));
}

#[test]
fn returns_none_for_unmatched_tracks() {
    let m = match_in_library(&source("Nonexistent Song", "Nobody", "Nothing", 200000));
    assert_eq!(m.confidence, Confidence::None);
    assert_eq!(m.library, None);
}

#[test]
fn marks_the_match_doubtful_when_duration_differs() {
    let m = match_in_library(&source(
        "Hotel California",
        "Eagles",
        "Hotel California",
        420000,
    ));
    assert_found(&m, Confidence::Low, true);
}
