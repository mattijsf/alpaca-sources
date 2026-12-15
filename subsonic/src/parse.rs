// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading Subsonic JSON objects into the contract's [`Track`] and [`Group`] types.

use alpaca_sources::{Group, Kind, Track};
use serde_json::Value;

/// Prefix for track ids handed to the player.
pub(crate) const TRACK_PREFIX: &str = "t:";
/// Prefix for album group ids.
pub(crate) const ALBUM_PREFIX: &str = "a:";
/// Prefix for artist group ids.
pub(crate) const ARTIST_PREFIX: &str = "r:";
/// Prefix for playlist group ids.
pub(crate) const PLAYLIST_PREFIX: &str = "p:";
/// Prefix for folder group ids.
pub(crate) const FOLDER_PREFIX: &str = "f:";
/// Prefix for genre group ids.
pub(crate) const GENRE_PREFIX: &str = "g:";

/// Extra per-song fields kept by Subsonic itself (path for folder grouping, coverArt id,
/// file extension for stream probing).
#[derive(Debug, Clone, Default)]
pub(crate) struct SongExtra {
    pub(crate) path: String,
    pub(crate) cover_art: String,
    pub(crate) suffix: String,
}

/// Reads one Subsonic song JSON object into a [`Track`] and [`SongExtra`].
pub(crate) fn song(v: &Value) -> Option<(Track, SongExtra)> {
    let raw_id = text(v, "id");
    if raw_id.is_empty() {
        return None;
    }
    let artist = non_empty(text(v, "displayArtist"), text(v, "artist"));
    let album_artist = non_empty(text(v, "displayAlbumArtist"), text(v, "albumArtist"));
    let duration_s = number(v, "duration").max(0);
    let user_rating = number(v, "userRating").clamp(0, 5) as u8;
    let track = Track {
        id: format!("{TRACK_PREFIX}{raw_id}"),
        title: text(v, "title"),
        artist,
        album: text(v, "album"),
        length_ms: duration_s.saturating_mul(1000),
        number: number(v, "track"),
        disc: number(v, "discNumber"),
        year: number(v, "year"),
        genre: text(v, "genre"),
        album_artist,
        rating: user_rating.saturating_mul(20),
    };
    let suffix = non_empty(text(v, "suffix"), suffix_from_mime(&text(v, "contentType")));
    let extra = SongExtra {
        path: text(v, "path"),
        cover_art: text(v, "coverArt"),
        suffix,
    };
    Some((track, extra))
}

/// Reads every song in a JSON array, dropping entries without an id.
pub(crate) fn songs(array: Option<&Value>) -> Vec<(Track, SongExtra)> {
    items(array).iter().filter_map(song).collect()
}

/// Reads one Subsonic album JSON object into a [`Group`] and its optional `coverArt` id.
pub(crate) fn album(v: &Value) -> Option<(Group, String)> {
    let raw_id = text(v, "id");
    if raw_id.is_empty() {
        return None;
    }
    let name = non_empty(text(v, "name"), text(v, "title"));
    let detail = non_empty(text(v, "displayArtist"), text(v, "artist"));
    let group = Group {
        id: format!("{ALBUM_PREFIX}{raw_id}"),
        name,
        detail,
        kind: Kind::Album,
    };
    Some((group, text(v, "coverArt")))
}

/// Reads one Subsonic artist JSON object into a [`Group`].
pub(crate) fn artist(v: &Value) -> Option<Group> {
    let raw_id = text(v, "id");
    if raw_id.is_empty() {
        return None;
    }
    let count = number(v, "albumCount");
    let detail = if count > 0 {
        format!("{count} albums")
    } else {
        String::new()
    };
    Some(Group {
        id: format!("{ARTIST_PREFIX}{raw_id}"),
        name: text(v, "name"),
        detail,
        kind: Kind::Artist,
    })
}

/// Reads one Subsonic playlist JSON object into a [`Group`].
pub(crate) fn playlist(v: &Value) -> Option<Group> {
    let raw_id = text(v, "id");
    if raw_id.is_empty() {
        return None;
    }
    let count = number(v, "songCount");
    let owner = text(v, "owner");
    let detail = match (count > 0, owner.is_empty()) {
        (true, false) => format!("{count} tracks · {owner}"),
        (true, true) => format!("{count} tracks"),
        (false, false) => owner,
        (false, true) => String::new(),
    };
    Some(Group {
        id: format!("{PLAYLIST_PREFIX}{raw_id}"),
        name: text(v, "name"),
        detail,
        kind: Kind::Playlist,
    })
}

/// Reads one Subsonic genre JSON object into a [`Group`].
pub(crate) fn genre(v: &Value) -> Option<Group> {
    let name = text(v, "value");
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let count = number(v, "songCount");
    let detail = if count > 0 {
        count.to_string()
    } else {
        String::new()
    };
    Some(Group {
        id: format!("{GENRE_PREFIX}{trimmed}"),
        name: trimmed.to_string(),
        detail,
        kind: Kind::Genre,
    })
}

/// Slice of items from a JSON array value, or empty slice when absent or not an array.
pub(crate) fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// String field `key` on `v`, or empty string when missing.
pub(crate) fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Integer field `key` on `v`, or 0 when missing.
pub(crate) fn number(v: &Value, key: &str) -> i32 {
    v.get(key)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(0)
}

/// Parent directory of a Subsonic relative file `path`, normalized with `/` separators.
pub(crate) fn folder_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    match trimmed.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

fn non_empty(first: String, fallback: String) -> String {
    if first.is_empty() {
        fallback
    } else {
        first
    }
}

fn suffix_from_mime(mime: &str) -> String {
    match mime.to_ascii_lowercase().as_str() {
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        _ => "",
    }
    .to_string()
}
