// SPDX-License-Identifier: GPL-3.0-or-later

//! Rich track metadata, technical details, lyrics, multi-slot artwork, playback stats,
//! and optional editing capabilities for music sources.
//!
//! A source that supports richer metadata overrides [`crate::MusicSource::track_detail`],
//! [`crate::MusicSource::artwork`], and (when the backend allows edits)
//! [`crate::MusicSource::update_track`]. Sources that do not override them keep working:
//! [`crate::MusicSource::track_detail`] falls back to [`crate::Question::Track`].
//!
//! Every type here serializes losslessly to and from compact escaped tab-separated lines
//! (`write` / `read`) with no external dependencies, so plugins over [`crate::wire`] and
//! program sources carry multiline lyrics and arbitrary tag values without corruption.

use std::collections::BTreeMap;

use crate::Track;

/// The role of a piece of artwork associated with a track or album.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtworkRole {
    /// Primary front album cover.
    #[default]
    FrontCover,
    /// Back cover art.
    BackCover,
    /// Disc, vinyl label, or physical media art.
    Disc,
    /// Booklet or leaflet page.
    Leaflet,
    /// Artist or band photo.
    Artist,
    /// Wide background / fanart image.
    Backdrop,
    /// Wide banner image.
    Banner,
    /// Artist or publisher logo.
    Logo,
    /// Illustration or alternate cover art.
    Illustration,
    /// Any other picture type.
    Other,
}

impl ArtworkRole {
    /// Canonical lowercase wire word for this role.
    pub const fn word(self) -> &'static str {
        match self {
            ArtworkRole::FrontCover => "front",
            ArtworkRole::BackCover => "back",
            ArtworkRole::Disc => "disc",
            ArtworkRole::Leaflet => "leaflet",
            ArtworkRole::Artist => "artist",
            ArtworkRole::Backdrop => "backdrop",
            ArtworkRole::Banner => "banner",
            ArtworkRole::Logo => "logo",
            ArtworkRole::Illustration => "illustration",
            ArtworkRole::Other => "other",
        }
    }

    /// Parses a wire word into an [`ArtworkRole`].
    pub fn of(word: &str) -> ArtworkRole {
        match word.trim().to_ascii_lowercase().as_str() {
            "front" | "primary" | "cover" => ArtworkRole::FrontCover,
            "back" => ArtworkRole::BackCover,
            "disc" | "media" => ArtworkRole::Disc,
            "leaflet" | "booklet" => ArtworkRole::Leaflet,
            "artist" | "band" => ArtworkRole::Artist,
            "backdrop" | "fanart" | "background" => ArtworkRole::Backdrop,
            "banner" => ArtworkRole::Banner,
            "logo" => ArtworkRole::Logo,
            "illustration" => ArtworkRole::Illustration,
            _ => ArtworkRole::Other,
        }
    }
}

/// Reference to one artwork slot a source provides for a track.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArtworkRef {
    /// Opaque slot id passed back to [`crate::MusicSource::artwork`].
    pub id: String,
    /// Semantic role (front cover, back cover, disc, backdrop, etc.).
    pub role: ArtworkRole,
    /// MIME type such as `"image/jpeg"` or `"image/png"`; empty if unknown before fetch.
    pub mime: String,
    /// Width in pixels; 0 when unknown.
    pub width: u32,
    /// Height in pixels; 0 when unknown.
    pub height: u32,
    /// Encoded size in bytes; 0 when unknown.
    pub size_bytes: u64,
    /// Optional human-readable description.
    pub description: String,
}

/// Raw image bytes returned by [`crate::MusicSource::artwork`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkData {
    /// MIME type such as `"image/jpeg"` or `"image/png"`; empty when unspecified.
    pub mime: String,
    /// Encoded image file bytes.
    pub bytes: Vec<u8>,
}

/// One timestamped line of synchronized lyrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedLine {
    /// Start timestamp in milliseconds.
    pub time_ms: u32,
    /// Line text (may be empty for instrumental breaks).
    pub text: String,
}

/// Lyrics associated with a track (plain text, synchronized lines, or both).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LyricsInfo {
    /// Plain text lyrics (when only synchronized lines exist, this may be empty or joined).
    pub text: String,
    /// Synchronized lines sorted by timestamp; empty when only plain lyrics exist.
    pub synced: Vec<SyncedLine>,
    /// Optional ISO-639 language code (e.g. `"eng"`).
    pub language: String,
    /// Where the lyrics came from (e.g. `"Embedded"`, `"OpenSubsonic"`, `"Jellyfin"`).
    pub origin: String,
}

impl LyricsInfo {
    /// Returns true if neither plain nor synchronized lyrics contain any text.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.synced.is_empty()
    }
}

/// Technical audio, container, and loudness properties for a track.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TechnicalInfo {
    /// Audio codec name (e.g. `"flac"`, `"mp3"`, `"aac"`, `"opus"`).
    pub codec: String,
    /// Container format (e.g. `"flac"`, `"mp4"`, `"ogg"`, `"mpeg"`).
    pub container: String,
    /// Bitrate in kbps; 0 when unknown.
    pub bitrate_kbps: u32,
    /// Sample rate in Hz; 0 when unknown.
    pub sample_rate: u32,
    /// Bits per sample (e.g. 16, 24); 0 when lossy or unknown.
    pub bit_depth: u32,
    /// Channel count; 0 when unknown.
    pub channels: u32,
    /// Duration in milliseconds; 0 when unknown.
    pub length_ms: i32,
    /// File size in bytes; 0 when unknown.
    pub file_size: u64,
    /// Encoder or writing tool string, if known.
    pub encoder: String,
    /// Path on the source server, if the server exposes it.
    pub server_path: String,
    /// Track `ReplayGain` string (e.g. `"-6.42 dB"`), if known.
    pub replay_gain_track: String,
    /// Album `ReplayGain` string (e.g. `"-7.10 dB"`), if known.
    pub replay_gain_album: String,
    /// Track `ReplayGain` peak (e.g. `"0.98123"`), if known.
    pub replay_gain_track_peak: String,
    /// Album `ReplayGain` peak, if known.
    pub replay_gain_album_peak: String,
}

/// Playback statistics and user ratings reported by the source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackStats {
    /// Total play count on the source; 0 when unknown or never played.
    pub play_count: u64,
    /// Listener rating on a 0..=100 scale (0 = unrated; 5-star servers map 1..=5 to 20..=100).
    pub rating: u8,
    /// Whether the track is starred / favorited on the source, when supported.
    pub favorite: Option<bool>,
}

/// Declares which edits a source allows for a given track.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditCapabilities {
    /// Canonical lowercase field names accepted in [`TrackEdit::fields`] (e.g. `"title"`,
    /// `"artist"`, `"album"`, `"albumartist"`, `"genre"`, `"year"`, `"track"`, `"disc"`,
    /// `"comment"`, `"composer"`). Empty when tags are read-only.
    pub editable_fields: Vec<String>,
    /// Whether the source accepts lyrics updates.
    pub can_edit_lyrics: bool,
    /// Whether the source accepts artwork updates.
    pub can_edit_artwork: bool,
    /// Whether the source accepts rating updates.
    pub can_rate: bool,
    /// Whether the source accepts favorite / star toggles.
    pub can_favorite: bool,
}

impl EditCapabilities {
    /// Returns true if any edit operation is supported on this track.
    pub fn can_edit_anything(&self) -> bool {
        !self.editable_fields.is_empty()
            || self.can_edit_lyrics
            || self.can_edit_artwork
            || self.can_rate
            || self.can_favorite
    }
}

/// Rich metadata snapshot for a single track from a music source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackDetail {
    /// Core track record (id, title, artist, album, length, track/disc numbers, year, genre,
    /// album artist).
    pub track: Track,
    /// Extended/custom tags by lowercase name (`composer`, `comment`, `bpm`, `isrc`,
    /// `label`, `mood`, `musicbrainz_trackid`, `copyright`, etc.).
    pub tags: BTreeMap<String, String>,
    /// Technical audio and container properties.
    pub technical: TechnicalInfo,
    /// Embedded or server-supplied lyrics, if available.
    pub lyrics: Option<LyricsInfo>,
    /// Available artwork slots for this track (front cover, back cover, backdrop, etc.).
    pub artworks: Vec<ArtworkRef>,
    /// Source playback statistics and rating/favorite state.
    pub stats: TrackStats,
    /// Which edits this source allows for this track.
    pub capabilities: EditCapabilities,
}

impl TrackDetail {
    /// Builds a minimal read-only [`TrackDetail`] from a basic [`Track`].
    pub fn from_track(track: Track) -> TrackDetail {
        let length_ms = track.length_ms;
        TrackDetail {
            track,
            technical: TechnicalInfo {
                length_ms,
                ..TechnicalInfo::default()
            },
            ..TrackDetail::default()
        }
    }

    /// Serializes this detail into escaped tab-separated lines for wire / program transport.
    pub fn write(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.track.line());
        for (k, v) in &self.tags {
            push_escaped(&mut out, &["tag", k, v]);
        }
        let t = &self.technical;
        push_escaped(
            &mut out,
            &[
                "tech",
                &t.codec,
                &t.container,
                &t.bitrate_kbps.to_string(),
                &t.sample_rate.to_string(),
                &t.bit_depth.to_string(),
                &t.channels.to_string(),
                &t.length_ms.to_string(),
                &t.file_size.to_string(),
                &t.encoder,
                &t.server_path,
                &t.replay_gain_track,
                &t.replay_gain_album,
                &t.replay_gain_track_peak,
                &t.replay_gain_album_peak,
            ],
        );
        if let Some(lyrics) = &self.lyrics {
            push_escaped(
                &mut out,
                &["lyrics", &lyrics.language, &lyrics.origin, &lyrics.text],
            );
            for line in &lyrics.synced {
                push_escaped(&mut out, &["lrc", &line.time_ms.to_string(), &line.text]);
            }
        }
        for art in &self.artworks {
            push_escaped(
                &mut out,
                &[
                    "art",
                    &art.id,
                    art.role.word(),
                    &art.mime,
                    &art.width.to_string(),
                    &art.height.to_string(),
                    &art.size_bytes.to_string(),
                    &art.description,
                ],
            );
        }
        let fav = match self.stats.favorite {
            Some(true) => "1",
            Some(false) => "0",
            None => "",
        };
        push_escaped(
            &mut out,
            &[
                "stats",
                &self.stats.play_count.to_string(),
                &self.stats.rating.to_string(),
                fav,
            ],
        );
        let c = &self.capabilities;
        push_escaped(
            &mut out,
            &[
                "caps",
                &c.editable_fields.join(","),
                bool_word(c.can_edit_lyrics),
                bool_word(c.can_edit_artwork),
                bool_word(c.can_rate),
                bool_word(c.can_favorite),
            ],
        );
        out
    }

    /// Parses a [`TrackDetail`] serialized with [`TrackDetail::write`].
    pub fn read(text: &str) -> TrackDetail {
        let mut detail = TrackDetail::default();
        for raw in text.lines() {
            let parts: Vec<&str> = raw.trim_end_matches('\r').split('\t').collect();
            let field = |i: usize| parts.get(i).map(|s| unescape(s)).unwrap_or_default();
            let parse_u32 = |i: usize| parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            let parse_u64 = |i: usize| parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            let parse_i32 = |i: usize| parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            match parts.first().copied() {
                Some("track") if parts.len() >= 3 => {
                    let answer = crate::Answer::read(raw);
                    if let Some(track) = answer.tracks.into_iter().next() {
                        detail.track = track;
                    }
                }
                Some("tag") if parts.len() >= 3 => {
                    let k = field(1);
                    if !k.is_empty() {
                        detail.tags.insert(k, field(2));
                    }
                }
                Some("tech") => {
                    detail.technical = TechnicalInfo {
                        codec: field(1),
                        container: field(2),
                        bitrate_kbps: parse_u32(3),
                        sample_rate: parse_u32(4),
                        bit_depth: parse_u32(5),
                        channels: parse_u32(6),
                        length_ms: parse_i32(7),
                        file_size: parse_u64(8),
                        encoder: field(9),
                        server_path: field(10),
                        replay_gain_track: field(11),
                        replay_gain_album: field(12),
                        replay_gain_track_peak: field(13),
                        replay_gain_album_peak: field(14),
                    };
                }
                Some("lyrics") => {
                    let entry = detail.lyrics.get_or_insert_with(LyricsInfo::default);
                    entry.language = field(1);
                    entry.origin = field(2);
                    entry.text = field(3);
                }
                Some("lrc") if parts.len() >= 3 => {
                    let entry = detail.lyrics.get_or_insert_with(LyricsInfo::default);
                    entry.synced.push(SyncedLine {
                        time_ms: parse_u32(1),
                        text: field(2),
                    });
                }
                Some("art") if parts.len() >= 3 => {
                    detail.artworks.push(ArtworkRef {
                        id: field(1),
                        role: ArtworkRole::of(&field(2)),
                        mime: field(3),
                        width: parse_u32(4),
                        height: parse_u32(5),
                        size_bytes: parse_u64(6),
                        description: field(7),
                    });
                }
                Some("stats") => {
                    let rating = parse_u32(2).min(100) as u8;
                    let favorite = match parts.get(3).copied() {
                        Some("1") => Some(true),
                        Some("0") => Some(false),
                        _ => None,
                    };
                    detail.stats = TrackStats {
                        play_count: parse_u64(1),
                        rating,
                        favorite,
                    };
                }
                Some("caps") => {
                    let editable_fields = field(1)
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    detail.capabilities = EditCapabilities {
                        editable_fields,
                        can_edit_lyrics: parts.get(2).copied() == Some("1"),
                        can_edit_artwork: parts.get(3).copied() == Some("1"),
                        can_rate: parts.get(4).copied() == Some("1"),
                        can_favorite: parts.get(5).copied() == Some("1"),
                    };
                }
                _ => {}
            }
        }
        detail
    }
}

/// Partial metadata update sent to [`crate::MusicSource::update_track`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackEdit {
    /// Fields to update (`Some(value)`) or clear (`None`), keyed by canonical lowercase name.
    pub fields: BTreeMap<String, Option<String>>,
    /// Optional lyrics change: `Some(Some(text))` sets lyrics, `Some(None)` clears them.
    pub lyrics: Option<Option<String>>,
    /// Optional rating update on a 0..=100 scale (`Some(0)` clears rating).
    pub rating: Option<u8>,
    /// Optional favorite / star toggle.
    pub favorite: Option<bool>,
}

impl TrackEdit {
    /// Returns true if no changes are requested.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
            && self.lyrics.is_none()
            && self.rating.is_none()
            && self.favorite.is_none()
    }

    /// Serializes this edit into escaped tab-separated lines.
    pub fn write(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.fields {
            match v {
                Some(val) => push_escaped(&mut out, &["set", k, val]),
                None => push_escaped(&mut out, &["clear", k]),
            }
        }
        match &self.lyrics {
            Some(Some(text)) => push_escaped(&mut out, &["lyrics_set", text]),
            Some(None) => push_escaped(&mut out, &["lyrics_clear"]),
            None => {}
        }
        if let Some(rating) = self.rating {
            push_escaped(&mut out, &["rating", &rating.to_string()]);
        }
        if let Some(fav) = self.favorite {
            push_escaped(&mut out, &["favorite", bool_word(fav)]);
        }
        out
    }

    /// Parses a [`TrackEdit`] serialized with [`TrackEdit::write`].
    pub fn read(text: &str) -> TrackEdit {
        let mut edit = TrackEdit::default();
        for raw in text.lines() {
            let parts: Vec<&str> = raw.trim_end_matches('\r').split('\t').collect();
            let field = |i: usize| parts.get(i).map(|s| unescape(s)).unwrap_or_default();
            match parts.first().copied() {
                Some("set") if parts.len() >= 3 => {
                    let k = field(1);
                    if !k.is_empty() {
                        edit.fields.insert(k, Some(field(2)));
                    }
                }
                Some("clear") if parts.len() >= 2 => {
                    let k = field(1);
                    if !k.is_empty() {
                        edit.fields.insert(k, None);
                    }
                }
                Some("lyrics_set") if parts.len() >= 2 => {
                    edit.lyrics = Some(Some(field(1)));
                }
                Some("lyrics_clear") => {
                    edit.lyrics = Some(None);
                }
                Some("rating") if parts.len() >= 2 => {
                    if let Ok(n) = parts[1].parse::<u8>() {
                        edit.rating = Some(n.min(100));
                    }
                }
                Some("favorite") if parts.len() >= 2 => {
                    edit.favorite = Some(parts[1] == "1");
                }
                _ => {}
            }
        }
        edit
    }
}

fn bool_word(v: bool) -> &'static str {
    if v {
        "1"
    } else {
        "0"
    }
}

fn push_escaped(out: &mut String, parts: &[&str]) {
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        escape_into(out, part);
    }
    out.push('\n');
}

fn escape_into(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_roundtrips_multiline_lyrics_and_tags() {
        let mut tags = BTreeMap::new();
        tags.insert("composer".into(), "A\tB".into());
        tags.insert("comment".into(), "Line 1\nLine 2\\end".into());
        let detail = TrackDetail {
            track: Track {
                id: "t:1".into(),
                title: "Echoes".into(),
                artist: "Pink Floyd".into(),
                album: "Meddle".into(),
                length_ms: 1_411_000,
                number: 6,
                disc: 1,
                year: 1971,
                genre: "Progressive Rock".into(),
                album_artist: "Pink Floyd".into(),
                rating: 100,
            },
            tags,
            technical: TechnicalInfo {
                codec: "flac".into(),
                container: "flac".into(),
                bitrate_kbps: 912,
                sample_rate: 44_100,
                bit_depth: 16,
                channels: 2,
                length_ms: 1_411_000,
                file_size: 160_000_000,
                encoder: "libFLAC 1.4.3".into(),
                server_path: "/music/Meddle/06 Echoes.flac".into(),
                replay_gain_track: "-6.2 dB".into(),
                replay_gain_album: "-5.9 dB".into(),
                replay_gain_track_peak: "0.97".into(),
                replay_gain_album_peak: "0.99".into(),
            },
            lyrics: Some(LyricsInfo {
                text: "Overhead the albatross\nHangs motionless upon the air".into(),
                synced: vec![
                    SyncedLine {
                        time_ms: 182_000,
                        text: "Overhead the albatross".into(),
                    },
                    SyncedLine {
                        time_ms: 188_500,
                        text: "Hangs motionless upon the air".into(),
                    },
                ],
                language: "eng".into(),
                origin: "OpenSubsonic".into(),
            }),
            artworks: vec![
                ArtworkRef {
                    id: "front".into(),
                    role: ArtworkRole::FrontCover,
                    mime: "image/jpeg".into(),
                    width: 1200,
                    height: 1200,
                    size_bytes: 245_000,
                    description: "Front cover".into(),
                },
                ArtworkRef {
                    id: "back".into(),
                    role: ArtworkRole::BackCover,
                    mime: "image/png".into(),
                    width: 1200,
                    height: 1200,
                    size_bytes: 310_000,
                    description: "Back sleeve".into(),
                },
            ],
            stats: TrackStats {
                play_count: 42,
                rating: 100,
                favorite: Some(true),
            },
            capabilities: EditCapabilities {
                editable_fields: vec!["title".into(), "artist".into()],
                can_edit_lyrics: false,
                can_edit_artwork: false,
                can_rate: true,
                can_favorite: true,
            },
        };
        let encoded = detail.write();
        let decoded = TrackDetail::read(&encoded);
        assert_eq!(decoded, detail);
    }

    #[test]
    fn edit_roundtrips_all_operations() {
        let mut fields = BTreeMap::new();
        fields.insert("title".into(), Some("New Title".into()));
        fields.insert("comment".into(), None);
        let edit = TrackEdit {
            fields,
            lyrics: Some(Some("First line\nSecond line".into())),
            rating: Some(80),
            favorite: Some(true),
        };
        let encoded = edit.write();
        let decoded = TrackEdit::read(&encoded);
        assert_eq!(decoded, edit);
    }
}
