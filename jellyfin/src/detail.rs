// SPDX-License-Identifier: GPL-3.0-or-later

//! Rich track detail, synced lyrics, multi-image artwork slots, and metadata editing for Jellyfin.

use std::collections::BTreeMap;

use alpaca_sources::{
    sniff_image_mime, ArtworkData, ArtworkRef, ArtworkRole, EditCapabilities, LyricsInfo,
    SyncedLine, TechnicalInfo, TrackDetail, TrackEdit, TrackStats,
};
use serde_json::{json, Value};

use crate::http::HttpError;
use crate::parse::{self, TICKS_PER_MS, TRACK_PREFIX};
use crate::server::Server;
use crate::Jellyfin;

const EDITABLE_FIELDS: &[&str] = &[
    "title", "album", "year", "track", "disc", "genre", "comment",
];

impl Jellyfin {
    pub(crate) fn fetch_track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        let (server, device_id) = self.session()?;
        let raw_id = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw_id.is_empty() {
            return Err("Missing track id".into());
        }
        let item = self.get_json(
            &server,
            &device_id,
            &format!("Users/{}/Items/{raw_id}", server.user_id),
            &[],
        )?;
        let (parsed_track, extra) =
            parse::track(&item).ok_or_else(|| format!("Jellyfin has no track {track}"))?;
        self.remember_tracks(&[(parsed_track.clone(), extra.clone())]);

        let mut tags = BTreeMap::new();
        insert_non_empty(&mut tags, "comment", &parse::text(&item, "Overview"));
        if let Some(arr) = item.get("Tags").and_then(Value::as_array) {
            let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if !joined.is_empty() {
                tags.insert("tags".into(), joined.join(", "));
            }
        }
        if let Some(people) = item.get("People").and_then(Value::as_array) {
            let composers: Vec<&str> = people
                .iter()
                .filter(|p| {
                    p.get("Type")
                        .and_then(Value::as_str)
                        .is_some_and(|t| t.eq_ignore_ascii_case("Composer"))
                })
                .filter_map(|p| p.get("Name").and_then(Value::as_str))
                .collect();
            if !composers.is_empty() {
                tags.insert("composer".into(), composers.join(", "));
            }
        }
        if let Some(providers) = item.get("ProviderIds").and_then(Value::as_object) {
            for (k, v) in providers {
                if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                    tags.insert(k.to_ascii_lowercase(), s.to_string());
                }
            }
        }

        let technical = extract_technical(&item, &parsed_track, &extra.path, &extra.suffix);
        let lyrics = self.fetch_lyrics(&server, &device_id, raw_id);
        let artworks = extract_artworks(&item, raw_id, &extra.cover_item);

        let user_data = item.get("UserData");
        let stats = TrackStats {
            play_count: user_data
                .and_then(|u| u.get("PlayCount"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            rating: 0,
            favorite: user_data
                .and_then(|u| u.get("IsFavorite"))
                .and_then(Value::as_bool),
        };

        let can_edit = item
            .get("CanDelete")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let capabilities = EditCapabilities {
            editable_fields: if can_edit {
                EDITABLE_FIELDS.iter().map(|s| (*s).to_string()).collect()
            } else {
                Vec::new()
            },
            can_edit_lyrics: false,
            can_edit_artwork: false,
            can_rate: false,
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
        let (server, device_id) = self.session()?;
        let (item_id, image_type) = match art_id.split_once(':') {
            Some((id, kind)) if !id.is_empty() && !kind.is_empty() => (id.to_string(), kind),
            _ => {
                let raw = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
                (raw.to_string(), "Primary")
            }
        };
        let url = server.url(&format!("Items/{item_id}/Images/{image_type}"), &[]);
        let auth = server.authorization(&device_id);
        match self.transport.get_bytes(&url, &auth) {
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
        let auth = server.authorization(&device_id);
        if let Some(fav) = edit.favorite {
            let fav_url = server.url(
                &format!("Users/{}/FavoriteItems/{raw_id}", server.user_id),
                &[],
            );
            let res = if fav {
                self.transport.post_json(&fav_url, &auth, None).map(|_| ())
            } else {
                self.transport.delete(&fav_url, &auth)
            };
            if let Err(e) = res {
                return Err(e.to_string());
            }
        }
        if !edit.fields.is_empty() {
            let mut item = self.get_json(
                &server,
                &device_id,
                &format!("Users/{}/Items/{raw_id}", server.user_id),
                &[],
            )?;
            if let Some(obj) = item.as_object_mut() {
                for (key, val) in &edit.fields {
                    let v = val.as_deref().unwrap_or("");
                    match key.as_str() {
                        "title" => {
                            obj.insert("Name".into(), json!(v));
                        }
                        "album" => {
                            obj.insert("Album".into(), json!(v));
                        }
                        "comment" => {
                            obj.insert("Overview".into(), json!(v));
                        }
                        "genre" => {
                            let list: Vec<&str> = v
                                .split([';', ','])
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect();
                            obj.insert("Genres".into(), json!(list));
                        }
                        "year" => {
                            if let Ok(y) = v.trim().parse::<i32>() {
                                obj.insert("ProductionYear".into(), json!(y));
                            } else {
                                obj.insert("ProductionYear".into(), Value::Null);
                            }
                        }
                        "track" => {
                            if let Ok(n) = v.trim().parse::<i32>() {
                                obj.insert("IndexNumber".into(), json!(n));
                            } else {
                                obj.insert("IndexNumber".into(), Value::Null);
                            }
                        }
                        "disc" => {
                            if let Ok(n) = v.trim().parse::<i32>() {
                                obj.insert("ParentIndexNumber".into(), json!(n));
                            } else {
                                obj.insert("ParentIndexNumber".into(), Value::Null);
                            }
                        }
                        _ => {}
                    }
                }
            }
            let post_url = server.url(&format!("Items/{raw_id}"), &[]);
            self.transport
                .post_json(&post_url, &auth, Some(&item))
                .map_err(|e| e.to_string())?;
        }
        self.fetch_track_detail(track)
    }

    fn fetch_lyrics(&self, server: &Server, device_id: &str, raw_id: &str) -> Option<LyricsInfo> {
        let resp = self
            .get_json(server, device_id, &format!("Audio/{raw_id}/Lyrics"), &[])
            .ok()?;
        let entries = resp.get("Lyrics").and_then(Value::as_array)?;
        let mut synced = Vec::new();
        let mut plain = Vec::new();
        for entry in entries {
            let text = parse::text(entry, "Text");
            plain.push(text.clone());
            if let Some(ticks) = entry.get("Start").and_then(Value::as_i64) {
                let ms = (ticks.max(0) / TICKS_PER_MS).min(i64::from(u32::MAX)) as u32;
                synced.push(SyncedLine { time_ms: ms, text });
            }
        }
        let info = LyricsInfo {
            text: plain.join("\n"),
            synced,
            language: String::new(),
            origin: "Jellyfin".into(),
        };
        (!info.is_empty()).then_some(info)
    }
}

fn extract_technical(
    item: &Value,
    track: &alpaca_sources::Track,
    path: &str,
    suffix: &str,
) -> TechnicalInfo {
    let source = item
        .get("MediaSources")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());
    let stream = source
        .and_then(|s| s.get("MediaStreams"))
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|st| st.get("Type").and_then(Value::as_str) == Some("Audio"))
        });
    let container = source
        .map(|s| parse::text(s, "Container"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| suffix.to_string())
        .to_ascii_lowercase();
    let codec = stream
        .map(|s| parse::text(s, "Codec"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| container.clone())
        .to_ascii_lowercase();
    let bit_rate_bps = stream
        .and_then(|s| s.get("BitRate"))
        .and_then(Value::as_u64)
        .or_else(|| {
            source
                .and_then(|s| s.get("Bitrate"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0);
    let sample_rate = stream
        .and_then(|s| s.get("SampleRate"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let bit_depth = stream
        .and_then(|s| s.get("BitDepth"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let channels = stream
        .and_then(|s| s.get("Channels"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let file_size = source
        .and_then(|s| s.get("Size"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let rg_track = item
        .get("NormalizationGain")
        .and_then(Value::as_f64)
        .map_or_else(String::new, |v| format!("{v:+.2} dB"));

    TechnicalInfo {
        codec,
        container,
        bitrate_kbps: (bit_rate_bps / 1000) as u32,
        sample_rate,
        bit_depth,
        channels,
        length_ms: track.length_ms,
        file_size,
        encoder: String::new(),
        server_path: path.to_string(),
        replay_gain_track: rg_track,
        ..TechnicalInfo::default()
    }
}

fn extract_artworks(item: &Value, raw_id: &str, cover_item: &str) -> Vec<ArtworkRef> {
    let mut list = Vec::new();
    let mut push_slot = |owner: &str, kind: &str, role: ArtworkRole, desc: &str| {
        let id = format!("{owner}:{kind}");
        if !list.iter().any(|a: &ArtworkRef| a.id == id) {
            list.push(ArtworkRef {
                id,
                role,
                description: desc.into(),
                ..ArtworkRef::default()
            });
        }
    };
    if !cover_item.is_empty() {
        push_slot(
            cover_item,
            "Primary",
            ArtworkRole::FrontCover,
            "Front cover",
        );
    }
    if let Some(tags) = item.get("ImageTags").and_then(Value::as_object) {
        if tags.contains_key("Primary") {
            push_slot(raw_id, "Primary", ArtworkRole::FrontCover, "Front cover");
        }
        if tags.contains_key("Disc") {
            push_slot(raw_id, "Disc", ArtworkRole::Disc, "Disc art");
        }
        if tags.contains_key("Logo") {
            push_slot(raw_id, "Logo", ArtworkRole::Logo, "Logo");
        }
        if tags.contains_key("Banner") {
            push_slot(raw_id, "Banner", ArtworkRole::Banner, "Banner");
        }
        if tags.contains_key("Art") {
            push_slot(raw_id, "Art", ArtworkRole::Illustration, "Clear art");
        }
    }
    if item
        .get("BackdropImageTags")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        push_slot(raw_id, "Backdrop", ArtworkRole::Backdrop, "Backdrop");
    } else if let Some(parent) = item.get("ParentBackdropItemId").and_then(Value::as_str) {
        if !parent.is_empty() {
            push_slot(parent, "Backdrop", ArtworkRole::Backdrop, "Artist backdrop");
        }
    }
    list
}

fn insert_non_empty(map: &mut BTreeMap<String, String>, key: &str, val: &str) {
    let trimmed = val.trim();
    if !trimmed.is_empty() {
        map.insert(key.to_string(), trimmed.to_string());
    }
}
