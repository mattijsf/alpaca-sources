// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading Jellyfin JSON objects into the contract's [`Track`] and [`Group`] types.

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

/// Jellyfin ticks per millisecond (1 tick = 100 nanoseconds).
pub(crate) const TICKS_PER_MS: i64 = 10_000;

/// Extra per-track metadata kept by the Jellyfin source (server path for folder grouping,
/// item id that holds the primary image, and container/extension hint for decoding).
#[derive(Debug, Clone, Default)]
pub(crate) struct TrackExtra {
    pub(crate) path: String,
    pub(crate) cover_item: String,
    pub(crate) suffix: String,
}

/// Reads one Jellyfin item JSON object into a [`Track`] and [`TrackExtra`].
/// Drops items whose `Type` is present and not `"Audio"` (e.g. video entries in playlists).
pub(crate) fn track(v: &Value) -> Option<(Track, TrackExtra)> {
    let raw_id = text(v, "Id");
    if raw_id.is_empty() {
        return None;
    }
    let item_type = text(v, "Type");
    if !item_type.is_empty() && item_type != "Audio" {
        return None;
    }
    let artist = artist_names(v);
    let album_artist = text(v, "AlbumArtist");
    let ticks = v.get("RunTimeTicks").and_then(Value::as_i64).unwrap_or(0);
    let length_ms = (ticks.max(0) / TICKS_PER_MS).min(i64::from(i32::MAX)) as i32;
    let genre = first_string(v.get("Genres"));
    let row = Track {
        id: format!("{TRACK_PREFIX}{raw_id}"),
        title: text(v, "Name"),
        artist,
        album: text(v, "Album"),
        length_ms,
        number: number(v, "IndexNumber"),
        disc: number(v, "ParentIndexNumber"),
        year: number(v, "ProductionYear"),
        genre,
        album_artist,
        rating: 0,
    };
    let cover_item = cover_owner(v, &raw_id);
    let path = non_empty(text(v, "Path"), source_text(v, "Path"));
    let suffix = track_suffix(v, &path);
    let extra = TrackExtra {
        path,
        cover_item,
        suffix,
    };
    Some((row, extra))
}

/// Reads every audio item in a JSON array, dropping non-audio or id-less entries.
pub(crate) fn tracks(array: Option<&Value>) -> Vec<(Track, TrackExtra)> {
    items(array).iter().filter_map(track).collect()
}

/// Reads one Jellyfin `MusicAlbum` item into a [`Group`].
pub(crate) fn album(v: &Value) -> Option<Group> {
    let raw_id = text(v, "Id");
    if raw_id.is_empty() {
        return None;
    }
    let detail = non_empty(text(v, "AlbumArtist"), artist_names(v));
    Some(Group {
        id: format!("{ALBUM_PREFIX}{raw_id}"),
        name: text(v, "Name"),
        detail,
        kind: Kind::Album,
    })
}

/// Reads one Jellyfin artist item into a [`Group`].
pub(crate) fn artist(v: &Value) -> Option<Group> {
    let raw_id = text(v, "Id");
    if raw_id.is_empty() {
        return None;
    }
    let count = number(v, "AlbumCount");
    let detail = if count > 0 {
        format!("{count} albums")
    } else {
        String::new()
    };
    Some(Group {
        id: format!("{ARTIST_PREFIX}{raw_id}"),
        name: text(v, "Name"),
        detail,
        kind: Kind::Artist,
    })
}

/// Reads one Jellyfin `Playlist` item into a [`Group`].
pub(crate) fn playlist(v: &Value) -> Option<Group> {
    let raw_id = text(v, "Id");
    if raw_id.is_empty() {
        return None;
    }
    let count = number(v, "ChildCount");
    let detail = if count > 0 {
        format!("{count} tracks")
    } else {
        String::new()
    };
    Some(Group {
        id: format!("{PLAYLIST_PREFIX}{raw_id}"),
        name: text(v, "Name"),
        detail,
        kind: Kind::Playlist,
    })
}

/// Reads one Jellyfin `MusicGenre` item into a [`Group`].
pub(crate) fn genre(v: &Value) -> Option<Group> {
    let raw_id = text(v, "Id");
    let name = text(v, "Name");
    if raw_id.is_empty() || name.trim().is_empty() {
        return None;
    }
    let count = number(v, "SongCount");
    let detail = if count > 0 {
        count.to_string()
    } else {
        String::new()
    };
    Some(Group {
        id: format!("{GENRE_PREFIX}{raw_id}"),
        name: name.trim().to_string(),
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

/// Total record count on a Jellyfin paged response, if present.
pub(crate) fn total_count(v: &Value) -> Option<usize> {
    v.get("TotalRecordCount")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

fn artist_names(v: &Value) -> String {
    let names: Vec<&str> = items(v.get("Artists"))
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    if !names.is_empty() {
        return names.join(", ");
    }
    text(v, "AlbumArtist")
}

fn first_string(value: Option<&Value>) -> String {
    items(value)
        .iter()
        .filter_map(Value::as_str)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

fn cover_owner(v: &Value, raw_id: &str) -> String {
    let own = v
        .get("ImageTags")
        .and_then(|tags| tags.get("Primary"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !own.is_empty() {
        return raw_id.to_string();
    }
    let album_id = text(v, "AlbumId");
    let album_tag = text(v, "AlbumPrimaryImageTag");
    if !album_id.is_empty() && !album_tag.is_empty() {
        return album_id;
    }
    String::new()
}

fn source_text(v: &Value, key: &str) -> String {
    items(v.get("MediaSources"))
        .first()
        .map_or_else(String::new, |s| text(s, key))
}

fn track_suffix(v: &Value, path: &str) -> String {
    let container = non_empty(source_text(v, "Container"), text(v, "Container"));
    let first = container.split(',').next().unwrap_or("").trim();
    if !first.is_empty() {
        return first.to_ascii_lowercase();
    }
    let file = path.rsplit(['/', '\\']).next().unwrap_or("");
    file.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn non_empty(primary: String, fallback: String) -> String {
    if primary.is_empty() {
        fallback
    } else {
        primary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_audio_item_and_drops_video() {
        let audio = json!({
            "Id": "track-1",
            "Type": "Audio",
            "Name": "Track One",
            "Artists": ["Artist A", "Artist B"],
            "Album": "Album X",
            "AlbumArtist": "Artist A",
            "AlbumId": "alb-1",
            "AlbumPrimaryImageTag": "tag-alb",
            "ProductionYear": 2024,
            "IndexNumber": 3,
            "ParentIndexNumber": 1,
            "RunTimeTicks": 1_850_000_000_i64,
            "Genres": ["Electronic"],
            "Path": "/music/Artist A/Album X/03 Track One.flac",
            "MediaSources": [{ "Container": "flac" }]
        });
        let (row, extra) = track(&audio).unwrap();
        assert_eq!(row.id, "t:track-1");
        assert_eq!(row.title, "Track One");
        assert_eq!(row.artist, "Artist A, Artist B");
        assert_eq!(row.album, "Album X");
        assert_eq!(row.album_artist, "Artist A");
        assert_eq!(row.length_ms, 185_000);
        assert_eq!(row.number, 3);
        assert_eq!(row.disc, 1);
        assert_eq!(row.year, 2024);
        assert_eq!(row.genre, "Electronic");
        assert_eq!(extra.cover_item, "alb-1");
        assert_eq!(extra.suffix, "flac");

        let video = json!({ "Id": "vid-1", "Type": "Video", "Name": "Clip" });
        assert!(track(&video).is_none());
    }
}
