use bridge_core::model::{ImportSummary, SpotifyStatus};
use chrono::{DateTime, TimeZone};

use crate::views::Route;

const SPOTIFY: &str = "spotify";

#[derive(Clone, Debug, PartialEq)]
pub enum Working {
    Idle,
    Connecting,
    Importing(String),
    Removing(String),
}

fn counted(count: usize, one: &str, many: &str) -> String {
    let word = if count == 1 { one } else { many };
    format!("{count} {word}")
}

pub fn songs_text(count: usize) -> String {
    counted(count, "song", "songs")
}

pub fn source_label(source: &str) -> &str {
    if source == SPOTIFY { "Spotify" } else { source }
}

pub fn import_counts_text(summary: &ImportSummary) -> String {
    let synced = if summary.synced {
        ", synced before"
    } else {
        ""
    };
    format!(
        "{}, {} in Navidrome{synced}",
        songs_text(summary.track_count),
        summary.matched_count
    )
}

pub fn import_status_text(summary: &ImportSummary) -> String {
    if summary.request_count == 0 {
        return if summary.open_album_count > 0 {
            format!(
                "{} to choose",
                counted(summary.open_album_count, "album", "albums")
            )
        } else {
            "Nothing requested yet".to_string()
        };
    }
    let running = summary
        .request_count
        .saturating_sub(summary.completed_count + summary.attention_count);
    let mut parts = vec![format!(
        "{} of {} albums downloaded",
        summary.completed_count, summary.request_count
    )];
    if running > 0 {
        parts.push(format!("{running} in progress"));
    }
    if summary.attention_count > 0 {
        parts.push(format!("{} need attention", summary.attention_count));
    }
    parts.join(", ")
}

pub fn next_route(summary: &ImportSummary) -> Route {
    let id = summary.id.clone();
    if summary.request_count > 0 {
        Route::BridgeProgress { id }
    } else {
        Route::BridgeReview { id }
    }
}

pub fn find_import<'a>(
    imports: &'a [ImportSummary],
    playlist_id: &str,
) -> Option<&'a ImportSummary> {
    imports
        .iter()
        .find(|summary| summary.source == SPOTIFY && summary.source_playlist_id == playlist_id)
}

pub fn import_label(existing: Option<&ImportSummary>) -> &'static str {
    if existing.is_some() {
        "Import again"
    } else {
        "Import"
    }
}

pub fn can_remove(working: &Working) -> bool {
    *working == Working::Idle
}

pub fn can_import(connected: bool, working: &Working) -> bool {
    connected && *working == Working::Idle
}

pub fn remove_warning(name: &str) -> String {
    format!(
        "Remove \"{name}\" from this app? Its choices and request history are lost. Lidarr downloads and the Navidrome playlist stay."
    )
}

pub fn login_text<Z: TimeZone>(status: &SpotifyStatus, zone: &Z) -> String
where
    Z::Offset: std::fmt::Display,
{
    if !status.connected {
        return "Not connected. Connect Spotify to choose a playlist.".to_string();
    }
    status
        .expires_at
        .as_deref()
        .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
        .map_or_else(
            || "Connected".to_string(),
            |time| {
                format!(
                    "Connected until {}",
                    time.with_timezone(zone).format("%H:%M")
                )
            },
        )
}

#[cfg(test)]
mod tests {
    use bridge_core::model::{ImportSummary, SpotifyStatus};
    use chrono::FixedOffset;
    use serde_json::json;

    use super::*;
    use crate::bridge::api::{endpoint, error_from};
    use crate::views::Route;

    fn summary() -> ImportSummary {
        ImportSummary {
            id: "spotify-pl-1".to_string(),
            source: "spotify".to_string(),
            source_playlist_id: "pl-1".to_string(),
            name: "List".to_string(),
            snapshot_at: "2026-12-04T10:00:00.000Z".to_string(),
            revision: 1,
            track_count: 5,
            matched_count: 2,
            open_album_count: 0,
            request_count: 0,
            completed_count: 0,
            attention_count: 0,
            synced: false,
        }
    }

    fn status(connected: bool, expires_at: Option<&str>) -> SpotifyStatus {
        SpotifyStatus {
            connected,
            expires_at: expires_at.map(String::from),
        }
    }

    #[test]
    fn says_what_each_playlist_is_doing() {
        let mut open = summary();
        open.open_album_count = 3;
        assert_eq!(import_status_text(&open), "3 albums to choose");
        let mut requested = summary();
        requested.request_count = 6;
        requested.completed_count = 2;
        requested.attention_count = 1;
        assert_eq!(
            import_status_text(&requested),
            "2 of 6 albums downloaded, 3 in progress, 1 need attention"
        );
    }

    #[test]
    fn says_when_nothing_is_open_or_running() {
        assert_eq!(import_status_text(&summary()), "Nothing requested yet");
        let mut one = summary();
        one.open_album_count = 1;
        assert_eq!(import_status_text(&one), "1 album to choose");
        let mut done = summary();
        done.request_count = 2;
        done.completed_count = 2;
        assert_eq!(import_status_text(&done), "2 of 2 albums downloaded");
    }

    #[test]
    fn counts_the_songs_of_an_import() {
        assert_eq!(import_counts_text(&summary()), "5 songs, 2 in Navidrome");
        let mut synced = summary();
        synced.track_count = 1;
        synced.matched_count = 1;
        synced.synced = true;
        assert_eq!(
            import_counts_text(&synced),
            "1 song, 1 in Navidrome, synced before"
        );
    }

    #[test]
    fn opens_the_screen_that_fits() {
        assert_eq!(
            next_route(&summary()),
            Route::BridgeReview {
                id: "spotify-pl-1".to_string()
            }
        );
        let mut requested = summary();
        requested.request_count = 1;
        assert_eq!(
            next_route(&requested),
            Route::BridgeProgress {
                id: "spotify-pl-1".to_string()
            }
        );
        assert_eq!(import_label(None), "Import");
        assert_eq!(import_label(Some(&summary())), "Import again");
    }

    #[test]
    fn finds_the_import_of_a_spotify_playlist() {
        let imports = [summary()];
        assert_eq!(find_import(&imports, "pl-1"), Some(&imports[0]));
        assert_eq!(find_import(&imports, "pl-2"), None);
        let mut other = summary();
        other.source = "deezer".to_string();
        assert_eq!(find_import(&[other], "pl-1"), None);
    }

    #[test]
    fn names_the_source() {
        assert_eq!(source_label("spotify"), "Spotify");
        assert_eq!(source_label("deezer"), "deezer");
    }

    #[test]
    fn acts_only_when_nothing_else_is_running() {
        let importing = Working::Importing("pl-1".to_string());
        assert!(can_remove(&Working::Idle));
        assert!(!can_remove(&importing));
        assert!(!can_remove(&Working::Removing("spotify-pl-1".to_string())));
        assert!(!can_remove(&Working::Connecting));
        assert!(can_import(true, &Working::Idle));
        assert!(!can_import(false, &Working::Idle));
        assert!(!can_import(true, &importing));
    }

    #[test]
    fn warns_before_removing() {
        assert_eq!(
            remove_warning("List"),
            "Remove \"List\" from this app? Its choices and request history are lost. Lidarr downloads and the Navidrome playlist stay."
        );
    }

    #[test]
    fn says_when_the_spotify_login_ends() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let until = status(true, Some("2026-12-04T13:32:10.000Z"));
        assert_eq!(login_text(&until, &zone), "Connected until 14:32");
        assert_eq!(login_text(&status(true, None), &zone), "Connected");
        assert_eq!(login_text(&status(true, Some("soon")), &zone), "Connected");
        assert_eq!(
            login_text(&status(false, None), &zone),
            "Not connected. Connect Spotify to choose a playlist."
        );
    }

    #[test]
    fn keeps_the_status_and_the_body_of_an_api_error() {
        let body = json!({ "error": "The plan changed.", "summary": { "planId": "new-plan" } });
        let error = error_from(409, &body.to_string());
        assert_eq!(error.status, 409);
        assert_eq!(error.message, "The plan changed.");
        assert_eq!(error.body, Some(body));
    }

    #[test]
    fn uses_a_plain_message_when_the_error_body_is_not_json() {
        let error = error_from(502, "<html>oops</html>");
        assert_eq!(error.status, 502);
        assert_eq!(error.body, None);
        assert_eq!(
            error.message,
            "The server answered with an error (502). Reload the page and try again."
        );
    }

    #[test]
    fn builds_addresses_on_the_same_origin() {
        let plain = endpoint("https://cadence.example", &["imports"], &[]).unwrap();
        assert_eq!(plain.as_str(), "https://cadence.example/api/bridge/imports");
        let escaped = endpoint(
            "http://127.0.0.1:8080",
            &[
                "imports",
                "spotify-a",
                "groups",
                "name:[\"AC/DC\",\"Who?\"]",
            ],
            &[("musicbrainzId", "a&b")],
        )
        .unwrap();
        assert_eq!(
            escaped.as_str(),
            "http://127.0.0.1:8080/api/bridge/imports/spotify-a/groups/name:[%22AC%2FDC%22,%22Who%3F%22]?musicbrainzId=a%26b"
        );
        assert_eq!(endpoint("not an address", &[], &[]), None);
    }
}
