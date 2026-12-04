use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PendingWrite {
    Create {
        name: String,
        song_ids: Vec<String>,
        known_playlist_ids: Vec<String>,
    },
    Update {
        playlist_id: String,
        song_ids: Vec<String>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistLink {
    pub navidrome_user: String,
    pub source_playlist_id: String,
    pub navidrome_playlist_id: String,
    pub last_synced_song_ids: Vec<String>,
    #[serde(default)]
    pub pending: Option<PendingWrite>,
}

pub fn same_user(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn find_link<'a>(
    links: &'a [PlaylistLink],
    user: &str,
    source_playlist_id: &str,
) -> Option<&'a PlaylistLink> {
    links.iter().find(|link| {
        same_user(&link.navidrome_user, user) && link.source_playlist_id == source_playlist_id
    })
}

pub fn new_link(user: &str, source_playlist_id: &str) -> PlaylistLink {
    PlaylistLink {
        navidrome_user: user.to_string(),
        source_playlist_id: source_playlist_id.to_string(),
        navidrome_playlist_id: String::new(),
        last_synced_song_ids: Vec::new(),
        pending: None,
    }
}
