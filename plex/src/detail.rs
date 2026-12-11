// SPDX-License-Identifier: GPL-3.0-or-later

//! Rich track detail, lyrics stream loading, multi-slot artwork, and metadata editing for Plex.

use std::collections::BTreeMap;

use alpaca_sources::{
    sniff_image_mime, ArtworkData, ArtworkRef, ArtworkRole, EditCapabilities, LyricsInfo,
    SyncedLine, TechnicalInfo, TrackDetail, TrackEdit, TrackStats,
};
use serde_json::Value;

use crate::http::HttpError;
use crate::parse::{self, TRACK_PREFIX};
use crate::server::ActiveServer;
use crate::Plex;

const EDITABLE_FIELDS: &[&str] = &["title", "artist", "track", "disc", "comment"];

impl Plex {
    pub(crate) fn fetch_track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        let (server, device_id) = self.session()?;
        let raw_id = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw_id.is_empty() {
            return Err("Missing track id".into());
        }
        let mc = self.get_container(
            &server,
            &device_id,
            &format!("library/metadata/{raw_id}"),
            &[],
            &[],
        )?;
        let item = parse::items(mc.get("Metadata"))
            .first()
            .cloned()
            .ok_or_else(|| format!("Plex has no track {track}"))?;
        let (parsed_track, extra) =
            parse::track(&item).ok_or_else(|| format!("Plex has no track {track}"))?;
        self.remember_tracks(&[(parsed_track.clone(), extra.clone())]);

        let mut tags = BTreeMap::new();
        insert_non_empty(&mut tags, "comment", &parse::text(&item, "summary"));
        insert_non_empty(&mut tags, "mood", &tag_list(&item, "Mood"));
        insert_non_empty(&mut tags, "style", &tag_list(&item, "Style"));
        let genres = tag_list(&item, "Genre");
        let mut parsed_track = parsed_track;
        if parsed_track.genre.is_empty() && !genres.is_empty() {
            parsed_track.genre = genres;
        }
        insert_non_empty(&mut tags, "guid", &parse::text(&item, "guid"));

        let (technical, lyric_key) =
            extract_technical_and_lyrics(&item, &parsed_track, &extra.file);
        let lyrics = lyric_key.and_then(|key| self.fetch_lyrics_stream(&server, &device_id, &key));
        let artworks = extract_artworks(&item);

        // Plex userRating is 0.0..=10.0
        let raw_rating = item
            .get("userRating")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let rating = (raw_rating * 10.0).round().clamp(0.0, 100.0) as u8;
        let stats = TrackStats {
            play_count: item.get("viewCount").and_then(Value::as_u64).unwrap_or(0),
            rating,
            favorite: None,
        };

        let capabilities = EditCapabilities {
            editable_fields: EDITABLE_FIELDS.iter().map(|s| (*s).to_string()).collect(),
            can_edit_lyrics: false,
            can_edit_artwork: false,
            can_rate: true,
            can_favorite: false,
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
        let (server, device_id) = self.session()?;
        let path = if art_id.starts_with('/') {
            art_id.to_string()
        } else {
            self.thumb_path(&server, &device_id, track)
                .ok_or_else(|| format!("Plex has no artwork for {track}"))?
        };
        let url = server.url(path.trim_start_matches('/'), &[]);
        let headers = server.headers(&device_id);
        match self.transport.get_bytes(&url, &headers) {
            Ok(bytes) => Ok(ArtworkData {
                mime: sniff_image_mime(&bytes).to_string(),
                bytes,
            }),
            Err(HttpError::Unauthorized) => {
                self.drop_session();
                Err("Session expired — sign in again.".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    pub(crate) fn apply_track_edit(
        &self,
        track: &str,
        edit: &TrackEdit,
    ) -> Result<TrackDetail, String> {
        let (server, device_id) = self.session()?;
        let raw_id = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw_id.is_empty() {
            return Err("Missing track id".into());
        }
        let headers = server.headers(&device_id);
        if let Some(rating) = edit.rating {
            let plex_rating = if rating == 0 {
                "-1".to_string()
            } else {
                format!("{:.1}", f64::from(rating.min(100)) / 10.0)
            };
            let url = server.url(
                ":/rate",
                &[
                    ("key", raw_id),
                    ("identifier", "com.plexapp.plugins.library"),
                    ("rating", &plex_rating),
                ],
            );
            self.transport
                .put(&url, &headers)
                .map_err(|e| e.to_string())?;
        }
        if !edit.fields.is_empty() {
            let mut params: Vec<(&str, String)> = vec![
                ("type", "10".into()),
                ("id", raw_id.into()),
                ("includeExternalMedia", "1".into()),
            ];
            for (key, val) in &edit.fields {
                let v = val.as_deref().unwrap_or("").to_string();
                match key.as_str() {
                    "title" => {
                        params.push(("title.value", v));
                        params.push(("title.locked", "1".into()));
                    }
                    "artist" => {
                        params.push(("originalTitle.value", v));
                        params.push(("originalTitle.locked", "1".into()));
                    }
                    "track" => {
                        params.push(("index.value", v));
                        params.push(("index.locked", "1".into()));
                    }
                    "disc" => {
                        params.push(("parentIndex.value", v));
                        params.push(("parentIndex.locked", "1".into()));
                    }
                    "comment" => {
                        params.push(("summary.value", v));
                        params.push(("summary.locked", "1".into()));
                    }
                    _ => {}
                }
            }
            if params.len() > 3 {
                let refs: Vec<(&str, &str)> =
                    params.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let url = server.url(
                    &format!("library/sections/{}/all", server.section_key),
                    &refs,
                );
                self.transport
                    .put(&url, &headers)
                    .map_err(|e| e.to_string())?;
            }
        }
        self.fetch_track_detail(track)
    }

    fn fetch_lyrics_stream(
        &self,
        server: &ActiveServer,
        device_id: &str,
        stream_key: &str,
    ) -> Option<LyricsInfo> {
        let url = server.url(stream_key.trim_start_matches('/'), &[]);
        let headers = server.headers(device_id);
        let bytes = self.transport.get_bytes(&url, &headers).ok()?;
        let raw = String::from_utf8(bytes).ok()?;
        let synced = parse_lrc(&raw);
        let text = if synced.is_empty() {
            raw.trim().to_string()
        } else {
            synced
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let info = LyricsInfo {
            text,
            synced,
            language: String::new(),
            origin: "Plex".into(),
        };
        (!info.is_empty()).then_some(info)
    }
}

fn extract_technical_and_lyrics(
    item: &Value,
    track: &alpaca_sources::Track,
    file: &str,
) -> (TechnicalInfo, Option<String>) {
    let media = parse::items(item.get("Media")).first().cloned();
    let part = media
        .as_ref()
        .and_then(|m| parse::items(m.get("Part")).first().cloned());
    let streams = part
        .as_ref()
        .map(|p| parse::items(p.get("Stream")))
        .unwrap_or_default();
    let audio = streams
        .iter()
        .find(|s| s.get("streamType").and_then(Value::as_u64) == Some(2));
    let lyric_key = streams
        .iter()
        .find(|s| s.get("streamType").and_then(Value::as_u64) == Some(4))
        .map(|s| parse::text(s, "key"))
        .filter(|k| !k.is_empty());

    let container = media
        .as_ref()
        .map(|m| parse::text(m, "container"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let codec = audio
        .map(|s| parse::text(s, "codec"))
        .filter(|s| !s.is_empty())
        .or_else(|| media.as_ref().map(|m| parse::text(m, "audioCodec")))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let bitrate_kbps = audio
        .and_then(|s| s.get("bitrate"))
        .and_then(Value::as_u64)
        .or_else(|| {
            media
                .as_ref()
                .and_then(|m| m.get("bitrate"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0) as u32;
    let sample_rate = audio
        .and_then(|s| s.get("samplingRate"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let bit_depth = audio
        .and_then(|s| s.get("bitDepth"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let channels = audio
        .and_then(|s| s.get("channels"))
        .and_then(Value::as_u64)
        .or_else(|| {
            media
                .as_ref()
                .and_then(|m| m.get("audioChannels"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0) as u32;
    let file_size = part
        .as_ref()
        .and_then(|p| p.get("size"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let rg_track = audio
        .and_then(|s| s.get("gain"))
        .and_then(Value::as_str)
        .map_or_else(String::new, |g| format!("{g} dB"));
    let rg_album = audio
        .and_then(|s| s.get("albumGain"))
        .and_then(Value::as_str)
        .map_or_else(String::new, |g| format!("{g} dB"));
    let rg_peak = audio
        .and_then(|s| s.get("peak"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let rg_album_peak = audio
        .and_then(|s| s.get("albumPeak"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    (
        TechnicalInfo {
            codec,
            container,
            bitrate_kbps,
            sample_rate,
            bit_depth,
            channels,
            length_ms: track.length_ms,
            file_size,
            encoder: String::new(),
            server_path: file.to_string(),
            replay_gain_track: rg_track,
            replay_gain_album: rg_album,
            replay_gain_track_peak: rg_peak,
            replay_gain_album_peak: rg_album_peak,
        },
        lyric_key,
    )
}

fn extract_artworks(item: &Value) -> Vec<ArtworkRef> {
    let mut list = Vec::new();
    let mut push = |key: &str, role: ArtworkRole, desc: &str| {
        let path = parse::text(item, key);
        if !path.is_empty() && !list.iter().any(|a: &ArtworkRef| a.id == path) {
            list.push(ArtworkRef {
                id: path,
                role,
                description: desc.into(),
                ..ArtworkRef::default()
            });
        }
    };
    push("thumb", ArtworkRole::FrontCover, "Track cover");
    push("parentThumb", ArtworkRole::FrontCover, "Album cover");
    push("grandparentThumb", ArtworkRole::Artist, "Artist");
    push("art", ArtworkRole::Backdrop, "Backdrop");
    push("grandparentArt", ArtworkRole::Backdrop, "Artist backdrop");
    list
}

fn tag_list(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("tag").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

fn insert_non_empty(map: &mut BTreeMap<String, String>, key: &str, val: &str) {
    let trimmed = val.trim();
    if !trimmed.is_empty() {
        map.insert(key.to_string(), trimmed.to_string());
    }
}

fn parse_lrc(raw: &str) -> Vec<SyncedLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some((stamp, tail)) = after_open.split_once(']') else {
                break;
            };
            let Some(ms) = parse_lrc_stamp(stamp) else {
                break;
            };
            stamps.push(ms);
            rest = tail;
        }
        let text = rest.trim().to_string();
        for time_ms in stamps {
            out.push(SyncedLine {
                time_ms,
                text: text.clone(),
            });
        }
    }
    out.sort_by_key(|l| l.time_ms);
    out
}

fn parse_lrc_stamp(stamp: &str) -> Option<u32> {
    let (mins, sec_part) = stamp.split_once(':')?;
    let m: u32 = mins.trim().parse().ok()?;
    let (secs, frac) = sec_part.split_once('.').unwrap_or((sec_part, "0"));
    let s: u32 = secs.trim().parse().ok()?;
    let frac_ms: u32 = match frac.len() {
        0 => 0,
        1 => frac.parse::<u32>().ok()? * 100,
        2 => frac.parse::<u32>().ok()? * 10,
        _ => frac[..3].parse::<u32>().ok()?,
    };
    Some(m.saturating_mul(60_000) + s.saturating_mul(1000) + frac_ms)
}
