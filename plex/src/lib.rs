// SPDX-License-Identifier: GPL-3.0-or-later

//! Plex music source for Alpaca.
//!
//! Signs in via plex.tv PIN linking (`https://plex.tv/link`), discovers the listener's
//! servers and music libraries, answers the Media Library's questions with server-side
//! paging, fetches cover art, and hands the player HTTP stream addresses (direct file play
//! or MP3 transcoding with `offset` seeking) carrying `X-Plex-Token` in headers rather
//! than in URLs.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod detail;
mod http;
mod parse;
mod server;
mod store;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use alpaca_sources::{
    Account, Answer, Group, Kind, MusicSource, Question, Setting, Sound, Step, StreamAddress,
    Track, Value,
};

use http::UreqTransport;
pub use http::{HttpError, Transport};
use parse::{
    ALBUM_PREFIX, ARTIST_PREFIX, FOLDER_PREFIX, GENRE_PREFIX, PLAYLIST_PREFIX, TRACK_PREFIX,
};
use server::{
    build_url, new_session_id, plex_headers, ActiveServer, DiscoveredServer, MusicSection,
    LINK_URL, PLEX_TV,
};
use store::Stored;

/// Stable source id used in playlist addresses (`source:plex/...`) and data storage.
pub const ID: &str = "plex";
/// Display name shown in Preferences and the Media Library.
pub const NAME: &str = "Plex";

/// Page size for server-paged queries and folder walks.
const PAGE_SIZE: usize = 500;
/// Page size for interactive search.
const SEARCH_LIMIT: usize = 100;
const SEARCH_GROUP_LIMIT: usize = 50;

/// Default sort order for every track on a Plex Media Server.
const ALBUM_ORDER: &str =
    "artist.titleSort,album.titleSort,album.year,track.absoluteIndex,track.index,track.titleSort,track.id";

/// Allowed quality choices: `(id, label)`.
const QUALITIES: [(&str, &str); 5] = [
    ("auto", "Server decides"),
    ("original", "Original"),
    ("320", "320 kbps"),
    ("192", "192 kbps"),
    ("128", "128 kbps"),
];

/// Cached folder walk: folder groups sorted case-insensitively, and each folder's tracks.
#[derive(Clone, Default)]
struct FolderWalk {
    groups: Vec<Group>,
    tracks: HashMap<String, Vec<Track>>,
}

/// Cached per-track streaming info.
#[derive(Clone, Default)]
struct MediaHint {
    part_key: String,
    container: String,
    audio_codec: String,
}

/// Metadata cached in memory from recent API calls.
#[derive(Default)]
struct Cache {
    thumbs: HashMap<String, String>,
    media: HashMap<String, MediaHint>,
    folders: Option<FolderWalk>,
    servers: Vec<DiscoveredServer>,
    sections: Vec<MusicSection>,
}

/// A Plex [`MusicSource`].
pub struct Plex {
    data_dir: PathBuf,
    stored: RwLock<Stored>,
    cache: Mutex<Cache>,
    transport: Arc<dyn Transport>,
    poll_interval: Duration,
}

impl Plex {
    /// Opens a Plex source whose tokens and settings live in `data_dir`.
    pub fn new(data_dir: &Path) -> Plex {
        Plex::with_transport(data_dir, Arc::new(UreqTransport::new()))
    }

    /// Opens a Plex source with a custom HTTP [`Transport`], for testing without network.
    pub fn with_transport(data_dir: &Path, transport: Arc<dyn Transport>) -> Plex {
        let stored = Stored::load(data_dir);
        Plex {
            data_dir: data_dir.to_path_buf(),
            stored: RwLock::new(stored),
            cache: Mutex::new(Cache::default()),
            transport,
            poll_interval: Duration::from_secs(2),
        }
    }

    /// Sets the PIN polling interval (used by tests so they finish in milliseconds).
    #[must_use]
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    fn session(&self) -> Result<(ActiveServer, String), String> {
        let guard = self
            .stored
            .read()
            .map_err(|_| "Plex state unavailable".to_string())?;
        let server = guard
            .server
            .clone()
            .ok_or_else(|| "Not signed in to Plex".to_string())?;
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

    fn get_container(
        &self,
        server: &ActiveServer,
        device_id: &str,
        path: &str,
        params: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        let url = server.url(path, params);
        let mut headers = server.headers(device_id);
        for (k, v) in extra_headers {
            headers.push(((*k).to_string(), (*v).to_string()));
        }
        match self.transport.get_json(&url, &headers) {
            Ok(root) => parse::container(&root)
                .cloned()
                .ok_or_else(|| "The answer was not a Plex container".to_string()),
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
            cache.thumbs.clear();
            cache.media.clear();
            cache.folders = None;
        }
    }

    fn remember_tracks(&self, pairs: &[(Track, parse::TrackExtra)]) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        for (track, extra) in pairs {
            if !extra.thumb.is_empty() {
                cache.thumbs.insert(track.id.clone(), extra.thumb.clone());
            }
            if !extra.part_key.is_empty() || !extra.container.is_empty() {
                cache.media.insert(
                    track.id.clone(),
                    MediaHint {
                        part_key: extra.part_key.clone(),
                        container: extra.container.clone(),
                        audio_codec: extra.audio_codec.clone(),
                    },
                );
            }
        }
    }

    fn remember_group_thumbs(&self, pairs: &[(Group, String)]) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        for (group, thumb) in pairs {
            if !thumb.is_empty() {
                cache.thumbs.insert(group.id.clone(), thumb.clone());
            }
        }
    }

    fn fetch_page(
        &self,
        server: &ActiveServer,
        device_id: &str,
        path: &str,
        params: &[(&str, &str)],
        page: u32,
    ) -> Result<(serde_json::Value, bool), String> {
        let start = (page as usize).saturating_mul(PAGE_SIZE);
        let start_str = start.to_string();
        let size_str = PAGE_SIZE.to_string();
        let mc = self.get_container(
            server,
            device_id,
            path,
            params,
            &[
                ("X-Plex-Container-Start", &start_str),
                ("X-Plex-Container-Size", &size_str),
            ],
        )?;
        let raw_len = parse::items(mc.get("Metadata")).len();
        let more = if raw_len == 0 {
            false
        } else {
            parse::total_size(&mc).map_or(raw_len >= PAGE_SIZE, |total| start + raw_len < total)
        };
        Ok((mc, more))
    }

    fn ask_artists(
        &self,
        server: &ActiveServer,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let path = format!("library/sections/{}/all", server.section_key);
        let (mc, more) = self.fetch_page(
            server,
            device_id,
            &path,
            &[("type", "8"), ("sort", "titleSort")],
            page,
        )?;
        let pairs: Vec<(Group, String)> = parse::items(mc.get("Metadata"))
            .iter()
            .filter_map(parse::artist)
            .collect();
        self.remember_group_thumbs(&pairs);
        Ok(Answer {
            groups: pairs.into_iter().map(|(g, _)| g).collect(),
            more,
            ..Answer::default()
        })
    }

    fn ask_albums(
        &self,
        server: &ActiveServer,
        device_id: &str,
        of: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let (mc, more) = if of.is_empty() {
            let path = format!("library/sections/{}/all", server.section_key);
            self.fetch_page(
                server,
                device_id,
                &path,
                &[("type", "9"), ("sort", "titleSort")],
                page,
            )?
        } else if let Some(raw_artist_id) = of.strip_prefix(ARTIST_PREFIX) {
            let path = format!("library/metadata/{raw_artist_id}/children");
            self.fetch_page(
                server,
                device_id,
                &path,
                &[("sort", "year,titleSort")],
                page,
            )?
        } else {
            return Ok(Answer::default());
        };
        let pairs: Vec<(Group, String)> = parse::items(mc.get("Metadata"))
            .iter()
            .filter_map(parse::album)
            .collect();
        self.remember_group_thumbs(&pairs);
        Ok(Answer {
            groups: pairs.into_iter().map(|(g, _)| g).collect(),
            more,
            ..Answer::default()
        })
    }

    fn ask_every_track(
        &self,
        server: &ActiveServer,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let path = format!("library/sections/{}/all", server.section_key);
        let (mc, more) = self.fetch_page(
            server,
            device_id,
            &path,
            &[("type", "10"), ("sort", ALBUM_ORDER)],
            page,
        )?;
        let pairs = parse::tracks(mc.get("Metadata"));
        self.remember_tracks(&pairs);
        Ok(Answer {
            tracks: pairs.into_iter().map(|(t, _)| t).collect(),
            more,
            ..Answer::default()
        })
    }

    fn ask_group_tracks(
        &self,
        server: &ActiveServer,
        device_id: &str,
        of: &str,
        page: u32,
    ) -> Result<Answer, String> {
        if let Some(raw) = of.strip_prefix(ALBUM_PREFIX) {
            let path = format!("library/metadata/{raw}/children");
            let (mc, more) = self.fetch_page(server, device_id, &path, &[], page)?;
            let pairs = parse::tracks(mc.get("Metadata"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(ARTIST_PREFIX) {
            let path = format!("library/sections/{}/all", server.section_key);
            let (mc, more) = self.fetch_page(
                server,
                device_id,
                &path,
                &[("type", "10"), ("artist.id", raw), ("sort", ALBUM_ORDER)],
                page,
            )?;
            let pairs = parse::tracks(mc.get("Metadata"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(PLAYLIST_PREFIX) {
            let path = format!("playlists/{raw}/items");
            let (mc, more) = self.fetch_page(server, device_id, &path, &[], page)?;
            let pairs = parse::tracks(mc.get("Metadata"));
            self.remember_tracks(&pairs);
            return Ok(Answer {
                tracks: pairs.into_iter().map(|(t, _)| t).collect(),
                more,
                ..Answer::default()
            });
        }
        if let Some(raw) = of.strip_prefix(GENRE_PREFIX) {
            let path = format!("library/sections/{}/all", server.section_key);
            let (mc, more) = self.fetch_page(
                server,
                device_id,
                &path,
                &[("type", "10"), ("album.genre", raw), ("sort", ALBUM_ORDER)],
                page,
            )?;
            let pairs = parse::tracks(mc.get("Metadata"));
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

    fn ask_playlists(
        &self,
        server: &ActiveServer,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let (mc, more) = self.fetch_page(
            server,
            device_id,
            "playlists",
            &[("playlistType", "audio")],
            page,
        )?;
        let pairs: Vec<(Group, String)> = parse::items(mc.get("Metadata"))
            .iter()
            .filter_map(parse::playlist)
            .collect();
        self.remember_group_thumbs(&pairs);
        Ok(Answer {
            groups: pairs.into_iter().map(|(g, _)| g).collect(),
            more,
            ..Answer::default()
        })
    }

    fn ask_genres(
        &self,
        server: &ActiveServer,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let path = format!("library/sections/{}/genre", server.section_key);
        let mc = self.get_container(server, device_id, &path, &[("type", "9")], &[])?;
        let mut groups: Vec<Group> = parse::items(mc.get("Directory"))
            .iter()
            .filter_map(parse::genre)
            .collect();
        groups.sort_by_cached_key(|g| g.name.to_ascii_lowercase());
        Ok(slice_groups(&groups, page))
    }

    fn ask_folders(
        &self,
        server: &ActiveServer,
        device_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let walk = self.walk_folders(server, device_id, page == 0)?;
        Ok(slice_groups(&walk.groups, page))
    }

    fn walk_folders(
        &self,
        server: &ActiveServer,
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
        let path = format!("library/sections/{}/all", server.section_key);
        let mut by_dir: BTreeMap<String, Vec<Track>> = BTreeMap::new();
        let mut page = 0u32;
        loop {
            let (mc, more) = self.fetch_page(
                server,
                device_id,
                &path,
                &[("type", "10"), ("sort", ALBUM_ORDER)],
                page,
            )?;
            let pairs = parse::tracks(mc.get("Metadata"));
            self.remember_tracks(&pairs);
            for (track, extra) in pairs {
                if let Some(dir) = parent_folder(&extra.file) {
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
        server: &ActiveServer,
        device_id: &str,
        words: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let trimmed = words.trim();
        if trimmed.is_empty() || page > 0 {
            return Ok(Answer::default());
        }
        let path = format!("library/sections/{}/search", server.section_key);
        let limit = SEARCH_LIMIT.to_string();
        let group_limit = SEARCH_GROUP_LIMIT.to_string();

        let tracks_mc = self.get_container(
            server,
            device_id,
            &path,
            &[("type", "10"), ("query", trimmed)],
            &[
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", &limit),
            ],
        )?;
        let track_pairs = parse::tracks(tracks_mc.get("Metadata"));
        self.remember_tracks(&track_pairs);
        let tracks: Vec<Track> = track_pairs.into_iter().map(|(t, _)| t).collect();

        let mut groups = Vec::new();
        if let Ok(albums_mc) = self.get_container(
            server,
            device_id,
            &path,
            &[("type", "9"), ("query", trimmed)],
            &[
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", &group_limit),
            ],
        ) {
            let album_pairs: Vec<(Group, String)> = parse::items(albums_mc.get("Metadata"))
                .iter()
                .filter_map(parse::album)
                .collect();
            self.remember_group_thumbs(&album_pairs);
            groups.extend(album_pairs.into_iter().map(|(g, _)| g));
        }

        if let Ok(artists_mc) = self.get_container(
            server,
            device_id,
            &path,
            &[("type", "8"), ("query", trimmed)],
            &[
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", &group_limit),
            ],
        ) {
            let artist_pairs: Vec<(Group, String)> = parse::items(artists_mc.get("Metadata"))
                .iter()
                .filter_map(parse::artist)
                .collect();
            self.remember_group_thumbs(&artist_pairs);
            groups.extend(artist_pairs.into_iter().map(|(g, _)| g));
        }

        Ok(Answer {
            tracks,
            groups,
            ..Answer::default()
        })
    }

    fn ask_track(
        &self,
        server: &ActiveServer,
        device_id: &str,
        id: &str,
    ) -> Result<Answer, String> {
        let raw_id = id.strip_prefix(TRACK_PREFIX).unwrap_or(id);
        if raw_id.is_empty() {
            return Ok(Answer::default());
        }
        let path = format!("library/metadata/{raw_id}");
        let mc = self.get_container(server, device_id, &path, &[], &[])?;
        let pairs = parse::tracks(mc.get("Metadata"));
        self.remember_tracks(&pairs);
        Ok(Answer {
            tracks: pairs.into_iter().map(|(t, _)| t).collect(),
            ..Answer::default()
        })
    }

    fn ask_stamp(&self, server: &ActiveServer, device_id: &str) -> Answer {
        let path = format!("library/sections/{}/all", server.section_key);
        let Ok(mc) = self.get_container(
            server,
            device_id,
            &path,
            &[("type", "10"), ("sort", "addedAt:desc")],
            &[
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", "1"),
            ],
        ) else {
            return Answer::default();
        };
        let total = parse::total_size(&mc).unwrap_or(0);
        let latest = parse::items(mc.get("Metadata"))
            .first()
            .map_or_else(String::new, |item| parse::text(item, "ratingKey"));
        Answer {
            stamp: format!("{total}:{latest}"),
            ..Answer::default()
        }
    }

    fn media_hint(&self, server: &ActiveServer, device_id: &str, id: &str) -> MediaHint {
        if let Ok(cache) = self.cache.lock() {
            if let Some(hint) = cache.media.get(id) {
                return hint.clone();
            }
        }
        if self.ask_track(server, device_id, id).is_ok() {
            if let Ok(cache) = self.cache.lock() {
                if let Some(hint) = cache.media.get(id) {
                    return hint.clone();
                }
            }
        }
        MediaHint::default()
    }

    fn thumb_path(&self, server: &ActiveServer, device_id: &str, id: &str) -> Option<String> {
        if let Ok(cache) = self.cache.lock() {
            if let Some(thumb) = cache.thumbs.get(id) {
                return Some(thumb.clone());
            }
        }
        let raw_id = id
            .strip_prefix(TRACK_PREFIX)
            .or_else(|| id.strip_prefix(ALBUM_PREFIX))
            .or_else(|| id.strip_prefix(ARTIST_PREFIX))
            .or_else(|| id.strip_prefix(PLAYLIST_PREFIX))?;
        let path = format!("library/metadata/{raw_id}");
        let mc = self
            .get_container(server, device_id, &path, &[], &[])
            .ok()?;
        let item = parse::items(mc.get("Metadata")).first()?;
        for key in ["thumb", "parentThumb", "grandparentThumb"] {
            let value = parse::text(item, key);
            if !value.is_empty() {
                if let Ok(mut cache) = self.cache.lock() {
                    cache.thumbs.insert(id.to_string(), value.clone());
                }
                return Some(value);
            }
        }
        None
    }

    fn probe_server(
        &self,
        candidate: &DiscoveredServer,
        device_id: &str,
    ) -> Option<(String, Vec<MusicSection>)> {
        // Order connections: local non-relay first, then remote non-relay, then relay.
        let mut ordered = candidate.connections.clone();
        ordered.sort_by_key(|c| (c.relay, !c.local));
        let headers = plex_headers(device_id, Some(&candidate.access_token));
        for conn in &ordered {
            for base in conn.probe_urls() {
                let id_url = build_url(&base, "identity", &[]);
                if let Ok(resp) = self.transport.get_json(&id_url, &headers) {
                    let machine = parse::container(&resp)
                        .map_or_else(String::new, |mc| parse::text(mc, "machineIdentifier"));
                    if !machine.is_empty() && machine != candidate.id {
                        continue;
                    }
                }
                let sec_url = build_url(&base, "library/sections", &[]);
                if let Ok(resp) = self.transport.get_json(&sec_url, &headers) {
                    let sections = parse::music_sections(&resp);
                    if !sections.is_empty() {
                        return Some((base, sections));
                    }
                }
            }
        }
        None
    }

    fn wait_for_pin(
        &self,
        pin_id: i64,
        device_id: &str,
        stop: &AtomicBool,
    ) -> Result<String, String> {
        let headers = plex_headers(device_id, None);
        let url = build_url(PLEX_TV, &format!("api/v2/pins/{pin_id}"), &[]);
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("Sign-in cancelled.".into());
            }
            match self.transport.get_json(&url, &headers) {
                Ok(resp) => {
                    let token = parse::text(&resp, "authToken");
                    if !token.is_empty() {
                        return Ok(token);
                    }
                }
                Err(HttpError::NotFound) => {
                    return Err("The Plex code expired — try signing in again.".into());
                }
                Err(_) => {}
            }
            sleep_interruptible(self.poll_interval, stop);
        }
    }
}

impl MusicSource for Plex {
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
        let hint = self.media_hint(&server, &device_id, track);
        let has_part = hint.part_key.starts_with("/library/parts/");
        let headers = server.headers(&device_id);

        let direct = match quality.as_str() {
            "original" => has_part,
            "320" | "192" | "128" => false,
            _ => has_part && parse::plays_directly(&hint.container, &hint.audio_codec),
        };
        if direct {
            return Ok(Sound::Stream(StreamAddress {
                url: server.url(&hint.part_key, &[]),
                headers,
                extension: hint.container,
                sought: false,
            }));
        }

        let meta_path = format!("/library/metadata/{raw_id}");
        let session = new_session_id();
        let offset_secs = (i64::from(from_ms.max(0)) / 1000).to_string();
        let mut params = vec![
            ("path", meta_path.as_str()),
            ("mediaIndex", "0"),
            ("partIndex", "0"),
            ("protocol", "http"),
            ("directPlay", "0"),
            ("directStream", "0"),
            ("audioCodec", "mp3"),
            ("session", session.as_str()),
        ];
        if matches!(quality.as_str(), "320" | "192" | "128") {
            params.push(("maxAudioBitrate", quality.as_str()));
        }
        let sought = from_ms >= 1000;
        if sought {
            params.push(("offset", offset_secs.as_str()));
        }
        Ok(Sound::Stream(StreamAddress {
            url: server.url("music/:/transcode/universal/start.mp3", &params),
            headers,
            extension: "mp3".into(),
            sought,
        }))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let (server, device_id) = self.session()?;
        let Some(thumb) = self.thumb_path(&server, &device_id, track) else {
            return Err("No cover image".into());
        };
        let url = server.url(&thumb, &[]);
        let headers = server.headers(&device_id);
        match self.transport.get_bytes(&url, &headers) {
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
            Some(server) => {
                let who = if server.account_name.is_empty() {
                    server.server_name.clone()
                } else if server.server_name.is_empty() {
                    server.account_name.clone()
                } else {
                    format!("{} · {}", server.account_name, server.server_name)
                };
                Account::In(who)
            }
            None => Account::Out,
        }
    }

    fn sign_in(&self, stop: &AtomicBool, tell: &mut dyn FnMut(Step)) -> Result<(), String> {
        let device_id = self.device_id();
        let pin_url = build_url(PLEX_TV, "api/v2/pins", &[("strong", "false")]);
        let pre_headers = plex_headers(&device_id, None);
        let pin_resp = self
            .transport
            .post_json(&pin_url, &pre_headers)
            .map_err(|e| format!("Could not start Plex sign-in: {e}"))?;
        let pin_id = pin_resp
            .get("id")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| "Plex did not return a sign-in code.".to_string())?;
        let code = parse::text(&pin_resp, "code");
        if code.is_empty() {
            return Err("Plex did not return a sign-in code.".into());
        }

        tell(Step::Open(LINK_URL.into()));
        tell(Step::Say(format!("Enter code {code} at plex.tv/link")));

        let account_token = self.wait_for_pin(pin_id, &device_id, stop)?;
        if stop.load(Ordering::Relaxed) {
            return Err("Sign-in cancelled.".into());
        }

        tell(Step::Say("Finding your Plex music libraries…".into()));
        let tv_headers = plex_headers(&device_id, Some(&account_token));
        let user_url = build_url(PLEX_TV, "api/v2/user", &[]);
        let account_name = self
            .transport
            .get_json(&user_url, &tv_headers)
            .ok()
            .map(|u| {
                let name = parse::text(&u, "username");
                if name.is_empty() {
                    parse::text(&u, "title")
                } else {
                    name
                }
            })
            .unwrap_or_default();

        let res_url = build_url(
            PLEX_TV,
            "api/v2/resources",
            &[
                ("includeHttps", "1"),
                ("includeRelay", "1"),
                ("includeIPv6", "1"),
            ],
        );
        let res_resp = self
            .transport
            .get_json(&res_url, &tv_headers)
            .map_err(|e| format!("Could not list Plex servers: {e}"))?;
        let mut candidates = parse::discovered_servers(&res_resp);
        candidates.sort_by_key(|s| !s.owned);

        let mut chosen = None;
        for candidate in &candidates {
            if stop.load(Ordering::Relaxed) {
                return Err("Sign-in cancelled.".into());
            }
            if let Some((address, sections)) = self.probe_server(candidate, &device_id) {
                chosen = Some((candidate.clone(), address, sections));
                break;
            }
        }
        let Some((server_info, address, sections)) = chosen else {
            return Err("No reachable Plex server with a music library was found.".into());
        };
        let first_section = sections[0].clone();
        let active = ActiveServer {
            account_token,
            account_name,
            server_id: server_info.id,
            server_name: server_info.name,
            address,
            token: server_info.access_token,
            section_key: first_section.key,
            section_title: first_section.title,
        };

        let mut guard = self
            .stored
            .write()
            .map_err(|_| "Plex state unavailable".to_string())?;
        guard.server = Some(active);
        guard.save_account(&self.data_dir)?;
        guard.save_settings(&self.data_dir)?;
        drop(guard);

        if let Ok(mut cache) = self.cache.lock() {
            cache.thumbs.clear();
            cache.media.clear();
            cache.folders = None;
            cache.servers = candidates;
            cache.sections = sections;
        }
        Ok(())
    }

    fn sign_out(&self) -> Result<(), String> {
        if let Ok((server, device_id)) = self.session() {
            if !server.account_token.is_empty() {
                let url = build_url(PLEX_TV, "api/v2/users/signout", &[]);
                let headers = plex_headers(&device_id, Some(&server.account_token));
                let _ = self.transport.delete(&url, &headers);
            }
        }
        let mut guard = self
            .stored
            .write()
            .map_err(|_| "Plex state unavailable".to_string())?;
        guard.server = None;
        guard.save_account(&self.data_dir)?;
        drop(guard);
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Cache::default();
        }
        Ok(())
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        let stored = self
            .stored
            .read()
            .map_err(|_| "Plex state unavailable".to_string())?;
        let mut list = Vec::new();
        if let Some(server) = &stored.server {
            let (servers, sections) = self
                .cache
                .lock()
                .map(|c| (c.servers.clone(), c.sections.clone()))
                .unwrap_or_default();
            if servers.len() > 1 {
                list.push(Setting {
                    id: "server".into(),
                    label: "Server".into(),
                    value: Value::Choice {
                        value: server.server_id.clone(),
                        options: servers.into_iter().map(|s| (s.id, s.name)).collect(),
                    },
                });
            } else if !server.server_name.is_empty() {
                list.push(Setting {
                    id: "server".into(),
                    label: "Server".into(),
                    value: Value::Text(server.server_name.clone()),
                });
            }
            if sections.len() > 1 {
                list.push(Setting {
                    id: "library".into(),
                    label: "Library".into(),
                    value: Value::Choice {
                        value: server.section_key.clone(),
                        options: sections.into_iter().map(|s| (s.key, s.title)).collect(),
                    },
                });
            } else if !server.section_title.is_empty() {
                list.push(Setting {
                    id: "library".into(),
                    label: "Library".into(),
                    value: Value::Text(server.section_title.clone()),
                });
            }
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
        match id {
            "quality" => {
                if !QUALITIES.iter().any(|(v, _)| *v == value) {
                    return Err(format!("Unknown quality: {value}"));
                }
                let mut stored = self
                    .stored
                    .write()
                    .map_err(|_| "Plex state unavailable".to_string())?;
                stored.quality = value.to_string();
                stored.save_settings(&self.data_dir)
            }
            "library" => {
                let section = self
                    .cache
                    .lock()
                    .ok()
                    .and_then(|c| c.sections.iter().find(|s| s.key == value).cloned())
                    .ok_or_else(|| format!("Unknown library: {value}"))?;
                let mut stored = self
                    .stored
                    .write()
                    .map_err(|_| "Plex state unavailable".to_string())?;
                let Some(server) = stored.server.as_mut() else {
                    return Err("Not signed in to Plex".into());
                };
                server.section_key = section.key;
                server.section_title = section.title;
                stored.save_account(&self.data_dir)?;
                drop(stored);
                self.clear_cache();
                Ok(())
            }
            "server" => {
                let candidate = self
                    .cache
                    .lock()
                    .ok()
                    .and_then(|c| c.servers.iter().find(|s| s.id == value).cloned())
                    .ok_or_else(|| format!("Unknown server: {value}"))?;
                let device_id = self.device_id();
                let Some((address, sections)) = self.probe_server(&candidate, &device_id) else {
                    return Err(format!(
                        "Could not reach {} or find a music library there.",
                        candidate.name
                    ));
                };
                let first = sections[0].clone();
                let mut stored = self
                    .stored
                    .write()
                    .map_err(|_| "Plex state unavailable".to_string())?;
                let Some(server) = stored.server.as_mut() else {
                    return Err("Not signed in to Plex".into());
                };
                server.server_id = candidate.id;
                server.server_name = candidate.name;
                server.address = address;
                server.token = candidate.access_token;
                server.section_key = first.key;
                server.section_title = first.title;
                stored.save_account(&self.data_dir)?;
                drop(stored);
                if let Ok(mut cache) = self.cache.lock() {
                    cache.thumbs.clear();
                    cache.media.clear();
                    cache.folders = None;
                    cache.sections = sections;
                }
                Ok(())
            }
            _ => Err(format!("Unknown setting: {id}")),
        }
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

fn sleep_interruptible(total: Duration, stop: &AtomicBool) {
    let slice = Duration::from_millis(50);
    let mut left = total;
    while !left.is_zero() && !stop.load(Ordering::Relaxed) {
        let nap = left.min(slice);
        std::thread::sleep(nap);
        left = left.saturating_sub(nap);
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
