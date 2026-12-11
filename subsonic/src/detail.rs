// SPDX-License-Identifier: GPL-3.0-or-later

//! Rich track detail, lyrics, artwork slots, and rating/star updates for Subsonic & `OpenSubsonic`.

use std::collections::BTreeMap;

use alpaca_sources::{
    sniff_image_mime, ArtworkData, ArtworkRef, ArtworkRole, EditCapabilities, LyricsInfo,
    SyncedLine, TechnicalInfo, TrackDetail, TrackEdit, TrackStats,
};
use serde_json::Value;

use crate::parse::{self, TRACK_PREFIX};
use crate::server::Server;
use crate::Subsonic;

impl Subsonic {
    pub(crate) fn fetch_track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        let server = self.server()?;
        let raw = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw.is_empty() {
            return Err("Missing track id".into());
        }
        let body = self.call(&server, "getSong", &[("id", raw)])?;
        let song_json = body
            .get("song")
            .ok_or_else(|| format!("Subsonic has no track {track}"))?;
        let (parsed_track, extra) =
            parse::song(song_json).ok_or_else(|| format!("Subsonic has no track {track}"))?;
        self.remember_songs(&[(parsed_track.clone(), extra.clone())]);

        let mut tags = BTreeMap::new();
        insert_non_empty(&mut tags, "comment", &parse::text(song_json, "comment"));
        let bpm = parse::number(song_json, "bpm");
        if bpm > 0 {
            tags.insert("bpm".into(), bpm.to_string());
        }
        insert_non_empty(
            &mut tags,
            "musicbrainz_trackid",
            &parse::text(song_json, "musicBrainzId"),
        );
        if let Some(isrc_arr) = song_json.get("isrc").and_then(Value::as_array) {
            let joined: Vec<&str> = isrc_arr.iter().filter_map(Value::as_str).collect();
            if !joined.is_empty() {
                tags.insert("isrc".into(), joined.join(", "));
            }
        }
        insert_non_empty(&mut tags, "composer", &composer_of(song_json));
        insert_non_empty(&mut tags, "mood", &first_str_array(song_json, "moods"));
        insert_non_empty(
            &mut tags,
            "label",
            &first_str_array(song_json, "recordLabels"),
        );
        insert_non_empty(
            &mut tags,
            "content_type",
            &parse::text(song_json, "contentType"),
        );

        let rg = song_json.get("replayGain");
        let technical = TechnicalInfo {
            codec: extra.suffix.to_ascii_lowercase(),
            container: extra.suffix.to_ascii_lowercase(),
            bitrate_kbps: parse::number(song_json, "bitRate").max(0) as u32,
            sample_rate: parse::number(song_json, "samplingRate").max(0) as u32,
            bit_depth: parse::number(song_json, "bitDepth").max(0) as u32,
            channels: parse::number(song_json, "channelCount").max(0) as u32,
            length_ms: parsed_track.length_ms,
            file_size: song_json.get("size").and_then(Value::as_u64).unwrap_or(0),
            encoder: String::new(),
            server_path: extra.path,
            replay_gain_track: format_db(
                rg.and_then(|r| r.get("trackGain")).and_then(Value::as_f64),
            ),
            replay_gain_album: format_db(
                rg.and_then(|r| r.get("albumGain")).and_then(Value::as_f64),
            ),
            replay_gain_track_peak: format_peak(
                rg.and_then(|r| r.get("trackPeak")).and_then(Value::as_f64),
            ),
            replay_gain_album_peak: format_peak(
                rg.and_then(|r| r.get("albumPeak")).and_then(Value::as_f64),
            ),
        };

        let lyrics = self.fetch_lyrics(&server, raw, &parsed_track.artist, &parsed_track.title);

        let mut artworks = Vec::new();
        if !extra.cover_art.is_empty() {
            artworks.push(ArtworkRef {
                id: format!("cover:{}", extra.cover_art),
                role: ArtworkRole::FrontCover,
                description: "Cover art".into(),
                ..ArtworkRef::default()
            });
        }

        let user_rating = parse::number(song_json, "userRating").clamp(0, 5) as u8;
        let stats = TrackStats {
            play_count: song_json
                .get("playCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            rating: user_rating.saturating_mul(20),
            favorite: Some(song_json.get("starred").is_some()),
        };

        let capabilities = EditCapabilities {
            editable_fields: Vec::new(),
            can_edit_lyrics: false,
            can_edit_artwork: false,
            can_rate: true,
            can_favorite: true,
        };

        Ok(TrackDetail {
            track: parsed_track,
            tags,
            technical,
            lyrics,
            artworks,
            stats,
            capabilities,
        })
    }

    pub(crate) fn fetch_artwork(&self, track: &str, art_id: &str) -> Result<ArtworkData, String> {
        let server = self.server()?;
        let cover = if let Some(explicit) = art_id.strip_prefix("cover:") {
            explicit.to_string()
        } else {
            self.cover_id(&server, track)
        };
        let url = server
            .url("getCoverArt", &[("id", &cover)])
            .ok_or_else(|| "Invalid Subsonic server address".to_string())?;
        let bytes = self.transport.get_bytes(&url)?;
        Ok(ArtworkData {
            mime: sniff_image_mime(&bytes).to_string(),
            bytes,
        })
    }

    pub(crate) fn apply_track_edit(
        &self,
        track: &str,
        edit: &TrackEdit,
    ) -> Result<TrackDetail, String> {
        let server = self.server()?;
        let raw = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw.is_empty() {
            return Err("Missing track id".into());
        }
        if !edit.fields.is_empty() || edit.lyrics.is_some() {
            return Err("Subsonic only supports rating and favorite updates".into());
        }
        if let Some(rating) = edit.rating {
            let stars = ((u16::from(rating.min(100)) + 10) / 20).min(5);
            let stars_str = stars.to_string();
            self.call(&server, "setRating", &[("id", raw), ("rating", &stars_str)])?;
        }
        if let Some(fav) = edit.favorite {
            let endpoint = if fav { "star" } else { "unstar" };
            self.call(&server, endpoint, &[("id", raw)])?;
        }
        self.fetch_track_detail(track)
    }

    fn fetch_lyrics(
        &self,
        server: &Server,
        raw_id: &str,
        artist: &str,
        title: &str,
    ) -> Option<LyricsInfo> {
        if let Some(info) = self.fetch_structured_lyrics(server, raw_id) {
            return Some(info);
        }
        if title.is_empty() {
            return None;
        }
        let mut params = vec![("title", title)];
        if !artist.is_empty() {
            params.push(("artist", artist));
        }
        let body = self.call(server, "getLyrics", &params).ok()?;
        let val = body
            .get("lyrics")
            .and_then(|l| l.get("value"))
            .and_then(Value::as_str)?;
        let trimmed = val.trim();
        (!trimmed.is_empty()).then(|| LyricsInfo {
            text: trimmed.to_string(),
            synced: Vec::new(),
            language: String::new(),
            origin: "Subsonic".into(),
        })
    }

    fn fetch_structured_lyrics(&self, server: &Server, raw_id: &str) -> Option<LyricsInfo> {
        let body = self
            .call(server, "getLyricsBySongId", &[("id", raw_id)])
            .ok()?;
        let first = body
            .get("lyricsList")
            .and_then(|l| l.get("structuredLyrics"))
            .and_then(Value::as_array)?
            .first()?;
        let language = parse::text(first, "lang");
        let is_synced = first
            .get("synced")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut synced = Vec::new();
        let mut plain_lines = Vec::new();
        for line in first
            .get("line")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = parse::text(line, "value");
            plain_lines.push(text.clone());
            if is_synced {
                if let Some(start) = line.get("start").and_then(Value::as_u64) {
                    synced.push(SyncedLine {
                        time_ms: start.min(u64::from(u32::MAX)) as u32,
                        text,
                    });
                }
            }
        }
        let info = LyricsInfo {
            text: plain_lines.join("\n"),
            synced,
            language,
            origin: "OpenSubsonic".into(),
        };
        (!info.is_empty()).then_some(info)
    }
}

fn insert_non_empty(map: &mut BTreeMap<String, String>, key: &str, val: &str) {
    let trimmed = val.trim();
    if !trimmed.is_empty() {
        map.insert(key.to_string(), trimmed.to_string());
    }
}

fn format_db(val: Option<f64>) -> String {
    val.map_or_else(String::new, |v| format!("{v:+.2} dB"))
}

fn format_peak(val: Option<f64>) -> String {
    val.map_or_else(String::new, |v| format!("{v:.5}"))
}

fn first_str_array(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.get("name").and_then(Value::as_str))
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

fn composer_of(v: &Value) -> String {
    v.get("contributors")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|c| {
                    c.get("role")
                        .and_then(Value::as_str)
                        .is_some_and(|r| r.eq_ignore_ascii_case("composer"))
                })
                .filter_map(|c| {
                    c.get("artist")
                        .and_then(|a| a.get("name"))
                        .and_then(Value::as_str)
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}
