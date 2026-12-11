// SPDX-License-Identifier: GPL-3.0-or-later

//! Jellyfin music source for Alpaca.
//!
//! Connects to a Jellyfin server using `Users/AuthenticateByName` and the `MediaBrowser`
//! `Authorization` header (never putting credentials in URLs or writing the password to
//! disk), answers the Media Library's questions, fetches cover art, and hands the player
//! stream addresses so playback and seeking go over HTTP directly.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod detail;
mod http;
mod parse;
mod server;
mod store;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use alpaca_sources::{
    Account, Answer, Field, Group, Kind, MusicSource, Question, Setting, Sound, StreamAddress,
    Track, Value,
};
use serde_json::json;

use http::UreqTransport;
pub use http::{HttpError, Transport};
use parse::{
    ALBUM_PREFIX, ARTIST_PREFIX, FOLDER_PREFIX, GENRE_PREFIX, PLAYLIST_PREFIX, TICKS_PER_MS,
    TRACK_PREFIX,
};
use server::{authorization_header, build_url, display_host, normalize_base, Server};
use store::Stored;

/// Stable source id used in playlist addresses (`source:jellyfin/...`) and data storage.
pub const ID: &str = "jellyfin";
/// Display name shown in Preferences and the Media Library.
pub const NAME: &str = "Jellyfin";

/// Page size for server-paged queries and folder walks.
const PAGE_SIZE: usize = 500;
/// Page size for interactive search.
const SEARCH_LIMIT: usize = 100;
const SEARCH_GROUP_LIMIT: usize = 50;

/// Containers Symphonia decodes directly in Alpaca without server-side transcoding.
const DIRECT_CONTAINERS: &str =
    "mp3,aac,m4a|aac,m4a|alac,m4b|aac,mp4|aac,ogg|vorbis,oga|vorbis,flac,wav,aiff";
/// Above any audio file's bitrate so `"auto"` lets the server direct-stream supported files.
const AUTO_MAX_BITRATE: &str = "140000000";

/// Allowed quality choices: `(id, label)`.
const QUALITIES: [(&str, &str); 5] = [
    ("auto", "Server decides"),
    ("original", "Original"),
    ("320", "320 kbps"),
    ("192", "192 kbps"),
    ("128", "128 kbps"),
];

/// Common query parameters that keep browse responses lean.
const LEAN: [(&str, &str); 3] = [
    ("EnableUserData", "false"),
    ("EnableImageTypes", "Primary"),
    ("ImageTypeLimit", "1"),
];

/// Cached folder walk: folder groups sorted case-insensitively, and each folder's tracks.
#[derive(Clone, Default)]
struct FolderWalk {
    groups: Vec<Group>,
    tracks: HashMap<String, Vec<Track>>,
}

/// Metadata cached in memory from recent API calls (cover item ids and container suffixes).
#[derive(Default)]
struct Cache {
    covers: HashMap<String, String>,
    suffixes: HashMap<String, String>,
    folders: Option<FolderWalk>,
}

/// A Jellyfin [`MusicSource`].
pub struct Jellyfin {
    data_dir: PathBuf,
    stored: RwLock<Stored>,
    cache: Mutex<Cache>,
    transport: Arc<dyn Transport>,
}

impl Jellyfin {
    /// Opens a Jellyfin source whose token and settings live in `data_dir`.
    pub fn new(data_dir: &Path) -> Jellyfin {
        Jellyfin::with_transport(data_dir, Arc::new(UreqTransport::new()))
    }

    /// Opens a Jellyfin source with a custom HTTP [`Transport`], for testing without network.
    pub fn with_transport(data_dir: &Path, transport: Arc<dyn Transport>) -> Jellyfin {
        let stored = Stored::load(data_dir);
        Jellyfin {
            data_dir: data_dir.to_path_buf(),
            stored: RwLock::new(stored),
            cache: Mutex::new(Cache::default()),
            transport,
        }
    }

    fn session(&self) -> Result<(Server, String), String> {
        let guard = self
            .stored
            .read()
            .map_err(|_| "Jellyfin state unavailable".to_string())?;
        let server = guard
            .server
            .clone()
            .ok_or_else(|| "Not signed in to Jellyfin".to_string())?;
        Ok((server, guard.device_id.clone()))
    }

    fn device_id(&self) -> String {
        self.stored
            .read()
            .map(|s| s.device_id.clone())
            .unwrap_or_default()
    }

    fn quality(&self) -> String {
        self.stored
            .read()
            .map(|s| s.quality.clone())
            .unwrap_or_else(|_| "auto".into())
    }

    fn get_json(
        &self,
        server: &Server,
        device_id: &str,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        let url = server.url(path, params);
        let auth = server.authorization(device_id);
        match self.transport.get_json(&url, &auth) {
            Ok(v) => Ok(v),
            Err(HttpError::Unauthorized) => {
                self.drop_session();
                Err("Session expired — sign in again.".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn drop_session(&self) {
        if let Ok(mut guard) = self.stored.write() {
            guard.server = None;
            let _ = guard.save_account(&self.data_dir);
        }
        self.clear_cache();
    }

    fn clear_cache(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.covers.clear();
            cache.suffixes.clear();
            cache.folders = None;
        }
    }

    fn remember_tracks(&self, pairs: &[(Track, parse::TrackExtra)]) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        for (track, extra) in pairs {
            if !extra.cover_item.is_empty() {
                cache
                    .covers
                    .insert(track.id.clone(), extra.cover_item.clone());
            }
            if !extra.suffix.is_empty() {
                cache
                    .suffixes
                    .insert(track.id.clone(), extra.suffix.clone());
            }
        }
    }

    fn fetch_page(
        &self,
        server: &Server,
        device_id: &str,
        path: &str,
        page: u32,
        extra_params: &[(&str, &str)],
    ) -> Result<(serde_json::Value, bool), String> {
        let start = (page as usize).saturating_mul(PAGE_SIZE);
        let start_str = start.to_string();
        let limit_str = PAGE_SIZE.to_string();
        let mut params = Vec::with_capacity(extra_params.len() + LEAN.len() + 3);
        params.push(("userId", server.user_id.as_str()));
        params.push(("StartIndex", start_str.as_str()));
        params.push(("Limit", limit_str.as_str()));
        params.extend_from_slice(&LEAN);
        params.extend_from_slice(extra_params);
        let resp = self.get_json(server, device_id, path, &params)?;
        let raw_len = parse::items(resp.get("Items")).len();
        let more = if raw_len == 0 {
            false
        } else {
            parse::total_count(&resp).map_or(raw_len >= PAGE_SIZE, |total| start + raw_len < total)
        };
        Ok((resp, more))
    }

    fn ask_artists(&self, server: &Server, device_id: &str, page: u32) -> Result<Answer, String> {
        let (resp, more) = self.fetch_page(
            server,
            device_id,
            "Artists/AlbumArtists",
            page,
            &[("SortBy", "SortName"), ("SortOrder", "Ascending")],
        )?;
        let groups = parse::items(resp.get("Items"))
            .iter()
            .filter_map(parse::artist)
            .collect();
        Ok(Answer {
            groups,
            more,
            ..Answer::default()
        })
    }

    fn ask_albums(
        &self,
        server: &Server,
        device_id: &str,
        of: &str,
        page: u32,
    ) -> Result<Answer, String> {
        if of.is_empty() {
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("IncludeItemTypes", "MusicAlbum"),
                    ("Recursive", "true"),
                    ("SortBy", "SortName"),
                    ("SortOrder", "Ascending"),
                    ("Fields", "ChildCount"),
                ],
            )?;
            let groups = parse::items(resp.get("Items"))
                .iter()
                .filter_map(parse::album)
                .collect();
            return Ok(Answer {
                groups,
                more,
                ..Answer::default()
            });
        }
        let Some(raw_artist_id) = of.strip_prefix(ARTIST_PREFIX) else {
            return Ok(Answer::default());
        };
        let (resp, more) = self.fetch_page(
            server,
            device_id,
            "Items",
            page,
            &[
                ("IncludeItemTypes", "MusicAlbum"),
                ("Recursive", "true"),
                ("AlbumArtistIds", raw_artist_id),
                ("SortBy", "ProductionYear,SortName"),
                ("SortOrder", "Ascending"),
                ("Fields", "ChildCount"),
            ],
        )?;
        let (resp, more) = if parse::total_count(&resp) == Some(0) {
            self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("IncludeItemTypes", "MusicAlbum"),
                    ("Recursive", "true"),
                    ("ParentId", raw_artist_id),
                    ("SortBy", "ProductionYear,SortName"),
                    ("SortOrder", "Ascending"),
                    ("Fields", "ChildCount"),
                ],
            )?
        } else {
            (resp, more)
        };
        let groups = parse::items(resp.get("Items"))
            .iter()
            .filter_map(parse::album)
            .collect();
        Ok(Answer {
            groups,
            more,
            ..Answer::default()
        })
    }

    fn ask_every_track(
        &self,
        server: &Server,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let (resp, more) = self.fetch_page(
            server,
            device_id,
            "Items",
            page,
            &[
                ("IncludeItemTypes", "Audio"),
                ("Recursive", "true"),
                ("Fields", "MediaSources,Genres"),
                (
                    "SortBy",
                    "AlbumArtist,Album,ParentIndexNumber,IndexNumber,SortName",
                ),
                ("SortOrder", "Ascending"),
            ],
        )?;
        let pairs = parse::tracks(resp.get("Items"));
        self.remember_tracks(&pairs);
        Ok(Answer {
            tracks: pairs.into_iter().map(|(t, _)| t).collect(),
            more,
            ..Answer::default()
        })
    }

    fn ask_group_tracks(
        &self,
        server: &Server,
        device_id: &str,
        of: &str,
        page: u32,
    ) -> Result<Answer, String> {
        if let Some(raw) = of.strip_prefix(ALBUM_PREFIX) {
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("ParentId", raw),
                    ("IncludeItemTypes", "Audio"),
                    ("Recursive", "true"),
                    ("Fields", "MediaSources,Genres"),
                    ("SortBy", "ParentIndexNumber,IndexNumber,SortName"),
                    ("SortOrder", "Ascending"),
                ],
            )?;
            let pairs = parse::tracks(resp.get("Items"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(ARTIST_PREFIX) {
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("ArtistIds", raw),
                    ("IncludeItemTypes", "Audio"),
                    ("Recursive", "true"),
                    ("Fields", "MediaSources,Genres"),
                    ("SortBy", "Album,ParentIndexNumber,IndexNumber,SortName"),
                    ("SortOrder", "Ascending"),
                ],
            )?;
            let pairs = parse::tracks(resp.get("Items"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(PLAYLIST_PREFIX) {
            let path = format!("Playlists/{raw}/Items");
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                &path,
                page,
                &[("Fields", "MediaSources,Genres")],
            )?;
            let pairs = parse::tracks(resp.get("Items"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(GENRE_PREFIX) {
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("GenreIds", raw),
                    ("IncludeItemTypes", "Audio"),
                    ("Recursive", "true"),
                    ("Fields", "MediaSources,Genres"),
                    (
                        "SortBy",
                        "AlbumArtist,Album,ParentIndexNumber,IndexNumber,SortName",
                    ),
                    ("SortOrder", "Ascending"),
                ],
            )?;
            let pairs = parse::tracks(resp.get("Items"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if of.starts_with(FOLDER_PREFIX) {
            let walk = self.walk_folders(server, device_id, false)?;
            let list = walk.tracks.get(of).map_or(&[][..], Vec::as_slice);
            return Ok(slice_tracks(list, page));
        }
        Ok(Answer::default())
    }

    fn ask_playlists(&self, server: &Server, device_id: &str, page: u32) -> Result<Answer, String> {
        let (resp, more) = self.fetch_page(
            server,
            device_id,
            "Items",
            page,
            &[
                ("IncludeItemTypes", "Playlist"),
                ("Recursive", "true"),
                ("SortBy", "SortName"),
                ("SortOrder", "Ascending"),
                ("Fields", "ChildCount"),
            ],
        )?;
        let groups = parse::items(resp.get("Items"))
            .iter()
            .filter_map(parse::playlist)
            .collect();
        Ok(Answer {
            groups,
            more,
            ..Answer::default()
        })
    }

    fn ask_genres(&self, server: &Server, device_id: &str, page: u32) -> Result<Answer, String> {
        let (resp, more) = self.fetch_page(
            server,
            device_id,
            "MusicGenres",
            page,
            &[
                ("IncludeItemTypes", "Audio"),
                ("SortBy", "SortName"),
                ("SortOrder", "Ascending"),
                ("Fields", "ItemCounts"),
            ],
        )?;
        let groups = parse::items(resp.get("Items"))
            .iter()
            .filter_map(parse::genre)
            .collect();
        Ok(Answer {
            groups,
            more,
            ..Answer::default()
        })
    }

    fn ask_folders(&self, server: &Server, device_id: &str, page: u32) -> Result<Answer, String> {
        let walk = self.walk_folders(server, device_id, page == 0)?;
        Ok(slice_groups(&walk.groups, page))
    }

    fn walk_folders(
        &self,
        server: &Server,
        device_id: &str,
        refresh: bool,
    ) -> Result<FolderWalk, String> {
        if !refresh {
            if let Ok(cache) = self.cache.lock() {
                if let Some(walk) = &cache.folders {
                    return Ok(walk.clone());
                }
            }
        }
        let mut by_dir: BTreeMap<String, Vec<Track>> = BTreeMap::new();
        let mut page = 0u32;
        loop {
            let (resp, more) = self.fetch_page(
                server,
                device_id,
                "Items",
                page,
                &[
                    ("IncludeItemTypes", "Audio"),
                    ("Recursive", "true"),
                    ("Fields", "MediaSources,Path,Genres"),
                    (
                        "SortBy",
                        "AlbumArtist,Album,ParentIndexNumber,IndexNumber,SortName",
                    ),
                    ("SortOrder", "Ascending"),
                ],
            )?;
            let pairs = parse::tracks(resp.get("Items"));
            self.remember_tracks(&pairs);
            for (track, extra) in pairs {
                if let Some(dir) = parent_folder(&extra.path) {
                    by_dir.entry(dir).or_default().push(track);
                }
            }
            if !more {
                break;
            }
            page = page.saturating_add(1);
        }
        let mut groups = Vec::with_capacity(by_dir.len());
        let mut tracks = HashMap::with_capacity(by_dir.len());
        for (dir, list) in by_dir {
            let id = format!("{FOLDER_PREFIX}{dir}");
            let name = folder_label(&dir);
            let detail = format!("{} tracks", list.len());
            groups.push(Group {
                id: id.clone(),
                name,
                detail,
                kind: Kind::Folder,
            });
            tracks.insert(id, list);
        }
        groups.sort_by_cached_key(|g| g.name.to_ascii_lowercase());
        let walk = FolderWalk { groups, tracks };
        if let Ok(mut cache) = self.cache.lock() {
            cache.folders = Some(walk.clone());
        }
        Ok(walk)
    }

    fn ask_search(
        &self,
        server: &Server,
        device_id: &str,
        words: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let trimmed = words.trim();
        if trimmed.is_empty() || page > 0 {
            return Ok(Answer::default());
        }
        let limit = SEARCH_LIMIT.to_string();
        let group_limit = SEARCH_GROUP_LIMIT.to_string();

        let mut track_params = vec![
            ("userId", server.user_id.as_str()),
            ("searchTerm", trimmed),
            ("IncludeItemTypes", "Audio"),
            ("Recursive", "true"),
            ("Fields", "MediaSources,Genres"),
            ("Limit", &limit),
        ];
        track_params.extend_from_slice(&LEAN);
        let tracks_resp = self.get_json(server, device_id, "Items", &track_params)?;
        let pairs = parse::tracks(tracks_resp.get("Items"));
        self.remember_tracks(&pairs);
        let tracks: Vec<Track> = pairs.into_iter().map(|(t, _)| t).collect();

        let mut album_params = vec![
            ("userId", server.user_id.as_str()),
            ("searchTerm", trimmed),
            ("IncludeItemTypes", "MusicAlbum"),
            ("Recursive", "true"),
            ("Fields", "ChildCount"),
            ("Limit", &group_limit),
        ];
        album_params.extend_from_slice(&LEAN);
        let albums_resp = self.get_json(server, device_id, "Items", &album_params)?;
        let mut groups: Vec<Group> = parse::items(albums_resp.get("Items"))
            .iter()
            .filter_map(parse::album)
            .collect();

        let mut artist_params = vec![
            ("userId", server.user_id.as_str()),
            ("searchTerm", trimmed),
            ("Limit", &group_limit),
        ];
        artist_params.extend_from_slice(&LEAN);
        if let Ok(artists_resp) = self.get_json(server, device_id, "Artists", &artist_params) {
            groups.extend(
                parse::items(artists_resp.get("Items"))
                    .iter()
                    .filter_map(parse::artist),
            );
        }

        Ok(Answer {
            tracks,
            groups,
            ..Answer::default()
        })
    }

    fn ask_track(&self, server: &Server, device_id: &str, id: &str) -> Result<Answer, String> {
        let raw_id = id.strip_prefix(TRACK_PREFIX).unwrap_or(id);
        if raw_id.is_empty() {
            return Ok(Answer::default());
        }
        let mut params = vec![
            ("userId", server.user_id.as_str()),
            ("Ids", raw_id),
            ("Fields", "MediaSources,Genres"),
        ];
        params.extend_from_slice(&LEAN);
        let resp = self.get_json(server, device_id, "Items", &params)?;
        let pairs = parse::tracks(resp.get("Items"));
        self.remember_tracks(&pairs);
        Ok(Answer {
            tracks: pairs.into_iter().map(|(t, _)| t).collect(),
            ..Answer::default()
        })
    }

    fn ask_stamp(&self, server: &Server, device_id: &str) -> Answer {
        let mut params = vec![
            ("userId", server.user_id.as_str()),
            ("IncludeItemTypes", "Audio"),
            ("Recursive", "true"),
            ("Limit", "1"),
            ("SortBy", "DateCreated"),
            ("SortOrder", "Descending"),
        ];
        params.extend_from_slice(&LEAN);
        let Ok(resp) = self.get_json(server, device_id, "Items", &params) else {
            return Answer::default();
        };
        let total = parse::total_count(&resp).unwrap_or(0);
        let latest = parse::items(resp.get("Items"))
            .first()
            .map_or_else(String::new, |item| parse::text(item, "Id"));
        Answer {
            stamp: format!("{total}:{latest}"),
            ..Answer::default()
        }
    }

    fn track_suffix(&self, id: &str) -> String {
        self.cache
            .lock()
            .ok()
            .and_then(|c| c.suffixes.get(id).cloned())
            .unwrap_or_default()
    }

    fn cover_item_for(&self, server: &Server, device_id: &str, id: &str) -> Option<String> {
        if let Some(raw) = id.strip_prefix(TRACK_PREFIX) {
            if let Ok(cache) = self.cache.lock() {
                if let Some(owner) = cache.covers.get(id) {
                    return Some(owner.clone());
                }
            }
            // Fetch the track once so tracks that inherit their album's cover resolve cleanly.
            if self.ask_track(server, device_id, id).is_ok() {
                if let Ok(cache) = self.cache.lock() {
                    if let Some(owner) = cache.covers.get(id) {
                        return Some(owner.clone());
                    }
                }
            }
            return Some(raw.to_string());
        }
        id.strip_prefix(ALBUM_PREFIX)
            .or_else(|| id.strip_prefix(ARTIST_PREFIX))
            .or_else(|| id.strip_prefix(PLAYLIST_PREFIX))
            .map(ToString::to_string)
    }
}

impl MusicSource for Jellyfin {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        NAME
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        let (server, device_id) = self.session()?;
        match question {
            Question::Tracks(of) if of.is_empty() => {
                self.ask_every_track(&server, &device_id, page)
            }
            Question::Tracks(of) => self.ask_group_tracks(&server, &device_id, of, page),
            Question::Albums(of) => self.ask_albums(&server, &device_id, of, page),
            Question::Artists => self.ask_artists(&server, &device_id, page),
            Question::Playlists => self.ask_playlists(&server, &device_id, page),
            Question::Folders => self.ask_folders(&server, &device_id, page),
            Question::Genres => self.ask_genres(&server, &device_id, page),
            Question::Search(words) => self.ask_search(&server, &device_id, words, page),
            Question::Track(id) => self.ask_track(&server, &device_id, id),
            Question::Stamp => Ok(self.ask_stamp(&server, &device_id)),
        }
    }

    fn sound(&self, track: &str, from_ms: i32) -> Result<Sound, String> {
        let (server, device_id) = self.session()?;
        let raw_id = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw_id.is_empty() {
            return Err("Missing track id".into());
        }
        let quality = self.quality();
        let headers = vec![("Authorization".into(), server.authorization(&device_id))];
        let path = format!("Audio/{raw_id}/universal");
        match quality.as_str() {
            "original" => {
                let url = server.url(&format!("Audio/{raw_id}/stream"), &[("static", "true")]);
                Ok(Sound::Stream(StreamAddress {
                    url,
                    headers,
                    extension: self.track_suffix(track),
                    sought: false,
                }))
            }
            "320" | "192" | "128" => {
                let bps = format!("{quality}000");
                let start_ms = i64::from(from_ms.max(0));
                let ticks = start_ms.saturating_mul(TICKS_PER_MS).to_string();
                let mut params = vec![
                    ("UserId", server.user_id.as_str()),
                    ("DeviceId", device_id.as_str()),
                    ("MaxStreamingBitrate", bps.as_str()),
                    ("TranscodingContainer", "mp3"),
                    ("TranscodingProtocol", "http"),
                    ("AudioCodec", "mp3"),
                ];
                if start_ms > 0 {
                    params.push(("StartTimeTicks", ticks.as_str()));
                }
                Ok(Sound::Stream(StreamAddress {
                    url: server.url(&path, &params),
                    headers,
                    extension: "mp3".into(),
                    sought: start_ms > 0,
                }))
            }
            _ => {
                let params = [
                    ("UserId", server.user_id.as_str()),
                    ("DeviceId", device_id.as_str()),
                    ("MaxStreamingBitrate", AUTO_MAX_BITRATE),
                    ("Container", DIRECT_CONTAINERS),
                    ("TranscodingContainer", "mp3"),
                    ("TranscodingProtocol", "http"),
                    ("AudioCodec", "mp3"),
                ];
                Ok(Sound::Stream(StreamAddress {
                    url: server.url(&path, &params),
                    headers,
                    extension: self.track_suffix(track),
                    sought: false,
                }))
            }
        }
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let (server, device_id) = self.session()?;
        let Some(owner) = self.cover_item_for(&server, &device_id, track) else {
            return Err("No cover image".into());
        };
        let url = server.url(
            &format!("Items/{owner}/Images/Primary"),
            &[("maxWidth", "600")],
        );
        let auth = server.authorization(&device_id);
        match self.transport.get_bytes(&url, &auth) {
            Ok(bytes) => Ok(bytes),
            Err(HttpError::Unauthorized) => {
                self.drop_session();
                Err("Session expired — sign in again.".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn account(&self) -> Account {
        let Ok(guard) = self.stored.read() else {
            return Account::Out;
        };
        match &guard.server {
            Some(server) => Account::In(format!(
                "{}@{}",
                server.user_name,
                display_host(&server.address)
            )),
            None => Account::Out,
        }
    }

    fn sign_in_fields(&self) -> Vec<Field> {
        let (last_address, last_user) = self
            .stored
            .read()
            .map(|s| (s.last_address.clone(), s.last_user.clone()))
            .unwrap_or_default();
        vec![
            Field {
                id: "server".into(),
                label: "Server".into(),
                placeholder: "https://media.example.com".into(),
                secret: false,
                value: last_address,
            },
            Field {
                id: "user".into(),
                label: "Username".into(),
                placeholder: String::new(),
                secret: false,
                value: last_user,
            },
            Field {
                id: "password".into(),
                label: "Password".into(),
                placeholder: String::new(),
                secret: true,
                value: String::new(),
            },
        ]
    }

    fn sign_in_with(&self, values: &[(String, String)]) -> Result<(), String> {
        let field = |key: &str| {
            values
                .iter()
                .find(|(k, _)| k == key)
                .map_or("", |(_, v)| v.as_str())
        };
        let address = normalize_base(field("server"))?;
        let user = field("user").trim().to_string();
        if user.is_empty() {
            return Err("Enter your username.".into());
        }
        let password = field("password");
        let device_id = self.device_id();
        let url = build_url(&address, "Users/AuthenticateByName", &[]);
        let auth = authorization_header(&device_id, None);
        let body = json!({ "Username": user, "Pw": password });
        let resp = self
            .transport
            .post_json(&url, &auth, Some(&body))
            .map_err(|e| match e {
                HttpError::Unauthorized => "Wrong username or password.".to_string(),
                other => other.to_string(),
            })?;
        let token = parse::text(&resp, "AccessToken");
        let user_obj = resp.get("User");
        let user_id = user_obj.map_or_else(String::new, |u| parse::text(u, "Id"));
        let user_name = user_obj
            .map(|u| parse::text(u, "Name"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| user.clone());
        if token.is_empty() || user_id.is_empty() {
            return Err("The answer was not a Jellyfin login.".into());
        }

        let server = Server {
            address: address.clone(),
            user_id,
            user_name,
            token,
        };
        let mut guard = self
            .stored
            .write()
            .map_err(|_| "Jellyfin state unavailable".to_string())?;
        guard.last_address = address;
        guard.last_user = user;
        guard.server = Some(server);
        guard.save_account(&self.data_dir)?;
        guard.save_settings(&self.data_dir)?;
        drop(guard);
        self.clear_cache();
        Ok(())
    }

    fn sign_out(&self) -> Result<(), String> {
        if let Ok((server, device_id)) = self.session() {
            let url = server.url("Sessions/Logout", &[]);
            let auth = server.authorization(&device_id);
            let _ = self.transport.post_json(&url, &auth, None);
        }
        let mut guard = self
            .stored
            .write()
            .map_err(|_| "Jellyfin state unavailable".to_string())?;
        guard.server = None;
        guard.save_account(&self.data_dir)?;
        drop(guard);
        self.clear_cache();
        Ok(())
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        let stored = self
            .stored
            .read()
            .map_err(|_| "Jellyfin state unavailable".to_string())?;
        let mut list = Vec::new();
        if let Some(server) = &stored.server {
            list.push(Setting {
                id: "server".into(),
                label: "Server".into(),
                value: Value::Text(display_host(&server.address)),
            });
        }
        let options = QUALITIES
            .iter()
            .map(|(v, n)| ((*v).to_string(), (*n).to_string()))
            .collect();
        list.push(Setting {
            id: "quality".into(),
            label: "Quality".into(),
            value: Value::Choice {
                value: stored.quality.clone(),
                options,
            },
        });
        Ok(list)
    }

    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        if id != "quality" {
            return Err(format!("Unknown setting: {id}"));
        }
        if !QUALITIES.iter().any(|(v, _)| *v == value) {
            return Err(format!("Unknown quality: {value}"));
        }
        let mut stored = self
            .stored
            .write()
            .map_err(|_| "Jellyfin state unavailable".to_string())?;
        stored.quality = value.to_string();
        stored.save_settings(&self.data_dir)
    }

    fn track_detail(&self, track: &str) -> Result<alpaca_sources::TrackDetail, String> {
        self.fetch_track_detail(track)
    }

    fn artwork(&self, track: &str, art_id: &str) -> Result<alpaca_sources::ArtworkData, String> {
        self.fetch_artwork(track, art_id)
    }

    fn update_track(
        &self,
        track: &str,
        edit: &alpaca_sources::TrackEdit,
    ) -> Result<alpaca_sources::TrackDetail, String> {
        self.apply_track_edit(track, edit)
    }
}

fn slice_tracks(all: &[Track], page: u32) -> Answer {
    let from = (page as usize).saturating_mul(PAGE_SIZE).min(all.len());
    let to = from.saturating_add(PAGE_SIZE).min(all.len());
    Answer {
        tracks: all[from..to].to_vec(),
        more: to < all.len(),
        ..Answer::default()
    }
}

fn slice_groups(all: &[Group], page: u32) -> Answer {
    let from = (page as usize).saturating_mul(PAGE_SIZE).min(all.len());
    let to = from.saturating_add(PAGE_SIZE).min(all.len());
    Answer {
        groups: all[from..to].to_vec(),
        more: to < all.len(),
        ..Answer::default()
    }
}

fn parent_folder(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let (dir, _) = trimmed.rsplit_once('/')?;
    if dir.is_empty() {
        return None;
    }
    Some(dir.to_string())
}

fn folder_label(dir: &str) -> String {
    let trimmed = dir.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        [] => dir.to_string(),
        [only] => (*only).to_string(),
        [.., parent, leaf] => format!("{parent} / {leaf}"),
    }
}
