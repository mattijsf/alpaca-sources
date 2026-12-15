// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading Plex JSON objects (`MediaContainer` and plex.tv resources) into the contract's
//! [`Track`] and [`Group`] types.

use alpaca_sources::{Group, Kind, Track};
use serde_json::Value;

use crate::server::{Connection, DiscoveredServer, MusicSection};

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

/// Extra per-track metadata kept by the Plex source (server file path for folder grouping,
/// thumb path for cover art, and part key / container / codec for direct play vs transcode).
#[derive(Debug, Clone, Default)]
pub(crate) struct TrackExtra {
    pub(crate) file: String,
    pub(crate) thumb: String,
    pub(crate) part_key: String,
    pub(crate) container: String,
    pub(crate) audio_codec: String,
}

/// Extracts the `MediaContainer` object from a PMS JSON response.
pub(crate) fn container(root: &Value) -> Option<&Value> {
    root.get("MediaContainer").filter(|v| v.is_object())
}

/// Reads one Plex `Metadata` track object into a [`Track`] and [`TrackExtra`].
/// Drops items whose `type` is present and not `"track"` (e.g. video entries in playlists).
pub(crate) fn track(v: &Value) -> Option<(Track, TrackExtra)> {
    let raw_id = text(v, "ratingKey");
    if raw_id.is_empty() {
        return None;
    }
    let item_type = text(v, "type");
    if !item_type.is_empty() && item_type != "track" {
        return None;
    }
    let album_artist = text(v, "grandparentTitle");
    let artist = non_empty(text(v, "originalTitle"), album_artist.clone());
    let length_ms = v
        .get("duration")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, i64::from(i32::MAX)) as i32;
    let year = {
        let own = number(v, "year");
        if own > 0 {
            own
        } else {
            number(v, "parentYear")
        }
    };
    let rating = v
        .get("userRating")
        .and_then(Value::as_f64)
        .map_or(0, |r| (r * 10.0).round().clamp(0.0, 100.0) as u8);
    let row = Track {
        id: format!("{TRACK_PREFIX}{raw_id}"),
        title: text(v, "title"),
        artist,
        album: text(v, "parentTitle"),
        length_ms,
        number: number(v, "index"),
        disc: number(v, "parentIndex"),
        year,
        genre: String::new(),
        album_artist,
        rating,
    };
    let media = items(v.get("Media")).first();
    let part = media.and_then(|m| items(m.get("Part")).first());
    let extra = TrackExtra {
        file: part.map_or_else(String::new, |p| text(p, "file")),
        thumb: first_thumb(v),
        part_key: part.map_or_else(String::new, |p| text(p, "key")),
        container: media.map_or_else(String::new, |m| text(m, "container").to_ascii_lowercase()),
        audio_codec: media.map_or_else(String::new, |m| text(m, "audioCodec").to_ascii_lowercase()),
    };
    Some((row, extra))
}

/// Reads every track in a `Metadata` array, dropping non-track or id-less entries.
pub(crate) fn tracks(array: Option<&Value>) -> Vec<(Track, TrackExtra)> {
    items(array).iter().filter_map(track).collect()
}

/// Reads one Plex album `Metadata` item into a [`Group`] and its optional thumb path.
pub(crate) fn album(v: &Value) -> Option<(Group, String)> {
    let raw_id = text(v, "ratingKey");
    if raw_id.is_empty() {
        return None;
    }
    let group = Group {
        id: format!("{ALBUM_PREFIX}{raw_id}"),
        name: text(v, "title"),
        detail: text(v, "parentTitle"),
        kind: Kind::Album,
    };
    Some((group, first_thumb(v)))
}

/// Reads one Plex artist `Metadata` item into a [`Group`] and its optional thumb path.
pub(crate) fn artist(v: &Value) -> Option<(Group, String)> {
    let raw_id = text(v, "ratingKey");
    if raw_id.is_empty() {
        return None;
    }
    let group = Group {
        id: format!("{ARTIST_PREFIX}{raw_id}"),
        name: text(v, "title"),
        detail: String::new(),
        kind: Kind::Artist,
    };
    Some((group, first_thumb(v)))
}

/// Reads one Plex playlist `Metadata` item into a [`Group`] and its optional thumb path.
pub(crate) fn playlist(v: &Value) -> Option<(Group, String)> {
    let raw_id = text(v, "ratingKey");
    if raw_id.is_empty() {
        return None;
    }
    let count = number(v, "leafCount");
    let detail = if count > 0 {
        format!("{count} tracks")
    } else {
        String::new()
    };
    let group = Group {
        id: format!("{PLAYLIST_PREFIX}{raw_id}"),
        name: text(v, "title"),
        detail,
        kind: Kind::Playlist,
    };
    Some((group, first_thumb(v)))
}

/// Reads one Plex genre `Directory` item into a [`Group`].
pub(crate) fn genre(v: &Value) -> Option<Group> {
    let key = text(v, "key");
    let title = text(v, "title");
    if key.is_empty() || title.trim().is_empty() {
        return None;
    }
    Some(Group {
        id: format!("{GENRE_PREFIX}{key}"),
        name: title.trim().to_string(),
        detail: String::new(),
        kind: Kind::Genre,
    })
}

/// Reads the server resources from `GET https://plex.tv/api/v2/resources`.
pub(crate) fn discovered_servers(root: &Value) -> Vec<DiscoveredServer> {
    items(Some(root))
        .iter()
        .filter(|v| text(v, "provides").split(',').any(|p| p.trim() == "server"))
        .filter_map(|v| {
            let id = text(v, "clientIdentifier");
            if id.is_empty() {
                return None;
            }
            let connections = items(v.get("connections"))
                .iter()
                .filter_map(|c| {
                    let uri = text(c, "uri");
                    if uri.is_empty() {
                        return None;
                    }
                    Some(Connection {
                        uri,
                        local: c.get("local").and_then(Value::as_bool).unwrap_or(false),
                        relay: c.get("relay").and_then(Value::as_bool).unwrap_or(false),
                        address: text(c, "address"),
                        port: c
                            .get("port")
                            .and_then(Value::as_u64)
                            .and_then(|p| u16::try_from(p).ok())
                            .unwrap_or(0),
                    })
                })
                .collect();
            Some(DiscoveredServer {
                id,
                name: text(v, "name"),
                access_token: text(v, "accessToken"),
                owned: v.get("owned").and_then(Value::as_bool).unwrap_or(false),
                connections,
            })
        })
        .collect()
}

/// Reads music library sections (`type == "artist"`) from `GET /library/sections`.
pub(crate) fn music_sections(root: &Value) -> Vec<MusicSection> {
    let Some(mc) = container(root) else {
        return Vec::new();
    };
    items(mc.get("Directory"))
        .iter()
        .filter(|d| text(d, "type") == "artist")
        .filter_map(|d| {
            let key = text(d, "key");
            if key.is_empty() {
                return None;
            }
            Some(MusicSection {
                key,
                title: text(d, "title"),
            })
        })
        .collect()
}

/// Whether Symphonia in Alpaca decodes `(container, audio_codec)` directly without
/// server-side transcoding.
pub(crate) fn plays_directly(container: &str, audio_codec: &str) -> bool {
    let held = container.to_ascii_lowercase();
    let coded = audio_codec.to_ascii_lowercase();
    if held.is_empty() || coded.is_empty() {
        return false;
    }
    match held.as_str() {
        "mp3" => coded == "mp3",
        "flac" => coded == "flac",
        "aac" => coded == "aac",
        "mp4" | "m4a" | "m4b" => matches!(coded.as_str(), "aac" | "alac"),
        "ogg" | "oga" => coded == "vorbis",
        "wav" | "aiff" => coded.starts_with("pcm"),
        _ => false,
    }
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

/// Total record count (`totalSize`) on a Plex `MediaContainer`, if present.
pub(crate) fn total_size(mc: &Value) -> Option<usize> {
    mc.get("totalSize")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

fn first_thumb(v: &Value) -> String {
    for key in ["thumb", "parentThumb", "grandparentThumb"] {
        let value = text(v, key);
        if !value.is_empty() {
            return value;
        }
    }
    String::new()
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
    fn parses_track_and_drops_video() {
        let item = json!({
            "ratingKey": "42",
            "type": "track",
            "title": "Dayvan Cowboy",
            "originalTitle": "Boards of Canada",
            "grandparentTitle": "Various Artists",
            "parentTitle": "The Campfire Headphase",
            "duration": 300_000,
            "index": 4,
            "parentIndex": 1,
            "parentYear": 2005,
            "parentThumb": "/library/metadata/40/thumb/1700",
            "Media": [{
                "container": "flac",
                "audioCodec": "flac",
                "Part": [{
                    "key": "/library/parts/99/1700/file.flac",
                    "file": "/music/Boards of Canada/The Campfire Headphase/04 Dayvan Cowboy.flac"
                }]
            }]
        });
        let (row, extra) = track(&item).unwrap();
        assert_eq!(row.id, "t:42");
        assert_eq!(row.title, "Dayvan Cowboy");
        assert_eq!(row.artist, "Boards of Canada");
        assert_eq!(row.album_artist, "Various Artists");
        assert_eq!(row.album, "The Campfire Headphase");
        assert_eq!(row.length_ms, 300_000);
        assert_eq!(row.number, 4);
        assert_eq!(row.disc, 1);
        assert_eq!(row.year, 2005);
        assert_eq!(extra.thumb, "/library/metadata/40/thumb/1700");
        assert_eq!(extra.part_key, "/library/parts/99/1700/file.flac");
        assert!(plays_directly(&extra.container, &extra.audio_codec));

        let video = json!({ "ratingKey": "99", "type": "movie", "title": "Clip" });
        assert!(track(&video).is_none());
    }

    #[test]
    fn direct_play_matches_symphonia_decoders() {
        assert!(plays_directly("flac", "flac"));
        assert!(plays_directly("mp3", "mp3"));
        assert!(plays_directly("m4a", "alac"));
        assert!(plays_directly("wav", "pcm_s16le"));
        assert!(!plays_directly("ogg", "opus"));
        assert!(!plays_directly("wma", "wmav2"));
    }
}
