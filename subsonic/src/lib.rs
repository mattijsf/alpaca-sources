// SPDX-License-Identifier: GPL-3.0-or-later

//! Subsonic and `OpenSubsonic` music source for Alpaca.
//!
//! Connects to any Subsonic-compatible server (Navidrome, Gonic, Airsonic, Subsonic, LMS)
//! using token authentication (`md5(password + salt)`), answers the Media Library's
//! questions, fetches cover art, and hands the player stream addresses so playback and
//! seeking go over HTTP directly.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod detail;
mod http;
mod md5;
mod parse;
mod server;
mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use alpaca_sources::{
    Account, Answer, Field, Group, Kind, MusicSource, Question, Setting, Sound, StreamAddress,
    Track, Value,
};

use http::UreqTransport;
pub use http::{parse_envelope, Transport};
use parse::{
    ALBUM_PREFIX, ARTIST_PREFIX, FOLDER_PREFIX, GENRE_PREFIX, PLAYLIST_PREFIX, TRACK_PREFIX,
};
use server::{normalize_base, Server};
use store::Stored;

/// Stable source id used in playlist addresses (`source:subsonic/...`) and data storage.
pub const ID: &str = "subsonic";
/// Display name shown in Preferences and the Media Library.
pub const NAME: &str = "Subsonic";

/// Page size for server-paged and client-paged catalog queries.
const PAGE_SIZE: usize = 500;
/// Page size for interactive search.
const SEARCH_SONGS: usize = 100;
const SEARCH_GROUPS: usize = 50;
/// Maximum albums fetched when listing an artist's tracks directly.
const MAX_ARTIST_ALBUMS: usize = 25;

/// Allowed quality choices: `(id, label)`.
const QUALITIES: [(&str, &str); 5] = [
    ("auto", "Server decides"),
    ("original", "Original"),
    ("320", "320 kbps"),
    ("192", "192 kbps"),
    ("128", "128 kbps"),
];

/// Cached folder walk: folder groups sorted case-insensitively, and each folder's tracks.
#[derive(Default)]
struct FolderWalk {
    groups: Vec<Group>,
    tracks: HashMap<String, Vec<Track>>,
}

/// Metadata cached in memory from recent API calls (coverArt ids and file suffixes).
#[derive(Default)]
struct Cache {
    covers: HashMap<String, String>,
    suffixes: HashMap<String, String>,
    folders: Option<FolderWalk>,
}

/// A Subsonic / `OpenSubsonic` [`MusicSource`].
pub struct Subsonic {
    data_dir: PathBuf,
    stored: RwLock<Stored>,
    cache: Mutex<Cache>,
    transport: Arc<dyn Transport>,
}

impl Subsonic {
    /// Opens a Subsonic source whose credentials and settings live in `data_dir`.
    pub fn new(data_dir: &Path) -> Subsonic {
        Subsonic::with_transport(data_dir, Arc::new(UreqTransport::new()))
    }

    /// Opens a Subsonic source with a custom HTTP [`Transport`], for testing without network.
    pub fn with_transport(data_dir: &Path, transport: Arc<dyn Transport>) -> Subsonic {
        let stored = Stored::load(data_dir);
        Subsonic {
            data_dir: data_dir.to_path_buf(),
            stored: RwLock::new(stored),
            cache: Mutex::new(Cache::default()),
            transport,
        }
    }

    fn server(&self) -> Result<Server, String> {
        let guard = self
            .stored
            .read()
            .map_err(|_| "Subsonic state unavailable".to_string())?;
        guard
            .server
            .clone()
            .ok_or_else(|| "Not signed in to Subsonic".to_string())
    }

    fn quality(&self) -> String {
        self.stored
            .read()
            .map(|s| s.quality.clone())
            .unwrap_or_else(|_| "auto".into())
    }

    fn call(
        &self,
        server: &Server,
        endpoint: &str,
        params: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        let url = server
            .url(endpoint, params)
            .ok_or_else(|| "Invalid Subsonic server address".to_string())?;
        self.transport.get_json(&url)
    }

    fn remember_songs(&self, items: &[(Track, parse::SongExtra)]) {
        if let Ok(mut cache) = self.cache.lock() {
            for (track, extra) in items {
                if !extra.cover_art.is_empty() {
                    cache
                        .covers
                        .insert(track.id.clone(), extra.cover_art.clone());
                }
                if !extra.suffix.is_empty() {
                    cache
                        .suffixes
                        .insert(track.id.clone(), extra.suffix.clone());
                }
            }
        }
    }

    fn remember_albums(&self, items: &[(Group, String)]) {
        if let Ok(mut cache) = self.cache.lock() {
            for (group, cover) in items {
                if !cover.is_empty() {
                    cache.covers.insert(group.id.clone(), cover.clone());
                }
            }
        }
    }

    fn ask_every_track(&self, server: &Server, page: u32) -> Result<Answer, String> {
        let offset = (page as usize * PAGE_SIZE).to_string();
        let size = PAGE_SIZE.to_string();
        let body = self.call(
            server,
            "search3",
            &[
                ("query", ""),
                ("songCount", &size),
                ("songOffset", &offset),
                ("artistCount", "0"),
                ("albumCount", "0"),
            ],
        )?;
        let parsed = parse::songs(body.get("searchResult3").and_then(|v| v.get("song")));
        self.remember_songs(&parsed);
        let more = parsed.len() >= PAGE_SIZE;
        let tracks = parsed.into_iter().map(|(t, _)| t).collect();
        Ok(Answer {
            tracks,
            more,
            ..Answer::default()
        })
    }

    fn ask_group_tracks(&self, server: &Server, id: &str, page: u32) -> Result<Answer, String> {
        if let Some(raw) = id.strip_prefix(ALBUM_PREFIX) {
            let body = self.call(server, "getAlbum", &[("id", raw)])?;
            let parsed = parse::songs(body.get("album").and_then(|v| v.get("song")));
            self.remember_songs(&parsed);
            let tracks: Vec<Track> = parsed.into_iter().map(|(t, _)| t).collect();
            return Ok(slice_tracks(&tracks, page));
        }
        if let Some(raw) = id.strip_prefix(PLAYLIST_PREFIX) {
            let body = self.call(server, "getPlaylist", &[("id", raw)])?;
            let parsed = parse::songs(body.get("playlist").and_then(|v| v.get("entry")));
            self.remember_songs(&parsed);
            let tracks: Vec<Track> = parsed.into_iter().map(|(t, _)| t).collect();
            return Ok(slice_tracks(&tracks, page));
        }
        if let Some(raw) = id.strip_prefix(ARTIST_PREFIX) {
            return self.ask_artist_tracks(server, raw, page);
        }
        if let Some(folder) = id.strip_prefix(FOLDER_PREFIX) {
            return self.ask_folder_tracks(server, folder, page);
        }
        if let Some(genre) = id.strip_prefix(GENRE_PREFIX) {
            let offset = (page as usize * PAGE_SIZE).to_string();
            let size = PAGE_SIZE.to_string();
            let body = self.call(
                server,
                "getSongsByGenre",
                &[("genre", genre), ("count", &size), ("offset", &offset)],
            )?;
            let parsed = parse::songs(body.get("songsByGenre").and_then(|v| v.get("song")));
            self.remember_songs(&parsed);
            let more = parsed.len() >= PAGE_SIZE;
            let tracks = parsed.into_iter().map(|(t, _)| t).collect();
            return Ok(Answer {
                tracks,
                more,
                ..Answer::default()
            });
        }
        Ok(Answer::default())
    }

    fn ask_artist_tracks(
        &self,
        server: &Server,
        raw_id: &str,
        page: u32,
    ) -> Result<Answer, String> {
        let body = self.call(server, "getArtist", &[("id", raw_id)])?;
        let albums = parse::items(body.get("artist").and_then(|v| v.get("album")));
        let mut all = Vec::new();
        for album in albums.iter().take(MAX_ARTIST_ALBUMS) {
            let album_id = parse::text(album, "id");
            if album_id.is_empty() {
                continue;
            }
            let album_body = self.call(server, "getAlbum", &[("id", &album_id)])?;
            let parsed = parse::songs(album_body.get("album").and_then(|v| v.get("song")));
            self.remember_songs(&parsed);
            all.extend(parsed.into_iter().map(|(t, _)| t));
        }
        Ok(slice_tracks(&all, page))
    }

    fn ask_albums(&self, server: &Server, artist_id: &str, page: u32) -> Result<Answer, String> {
        if artist_id.is_empty() {
            let offset = (page as usize * PAGE_SIZE).to_string();
            let size = PAGE_SIZE.to_string();
            let body = self.call(
                server,
                "getAlbumList2",
                &[
                    ("type", "alphabeticalByName"),
                    ("size", &size),
                    ("offset", &offset),
                ],
            )?;
            let parsed: Vec<(Group, String)> =
                parse::items(body.get("albumList2").and_then(|v| v.get("album")))
                    .iter()
                    .filter_map(parse::album)
                    .collect();
            self.remember_albums(&parsed);
            let more = parsed.len() >= PAGE_SIZE;
            let groups = parsed.into_iter().map(|(g, _)| g).collect();
            return Ok(Answer {
                groups,
                more,
                ..Answer::default()
            });
        }
        let raw = artist_id.strip_prefix(ARTIST_PREFIX).unwrap_or(artist_id);
        let body = self.call(server, "getArtist", &[("id", raw)])?;
        let parsed: Vec<(Group, String)> =
            parse::items(body.get("artist").and_then(|v| v.get("album")))
                .iter()
                .filter_map(parse::album)
                .collect();
        self.remember_albums(&parsed);
        let groups: Vec<Group> = parsed.into_iter().map(|(g, _)| g).collect();
        Ok(slice_groups(&groups, page))
    }

    fn ask_artists(&self, server: &Server, page: u32) -> Result<Answer, String> {
        let body = self.call(server, "getArtists", &[])?;
        let indexes = parse::items(body.get("artists").and_then(|v| v.get("index")));
        let mut all = Vec::new();
        for index in indexes {
            for item in parse::items(index.get("artist")) {
                if let Some(group) = parse::artist(item) {
                    all.push(group);
                }
            }
        }
        Ok(slice_groups(&all, page))
    }

    fn ask_playlists(&self, server: &Server, page: u32) -> Result<Answer, String> {
        let body = self.call(server, "getPlaylists", &[])?;
        let all: Vec<Group> = parse::items(body.get("playlists").and_then(|v| v.get("playlist")))
            .iter()
            .filter_map(parse::playlist)
            .collect();
        Ok(slice_groups(&all, page))
    }

    fn ask_genres(&self, server: &Server, page: u32) -> Result<Answer, String> {
        let body = self.call(server, "getGenres", &[])?;
        let mut all: Vec<Group> = parse::items(body.get("genres").and_then(|v| v.get("genre")))
            .iter()
            .filter_map(parse::genre)
            .collect();
        all.sort_by_key(|a| a.name.to_lowercase());
        Ok(slice_groups(&all, page))
    }

    fn ask_folders(&self, server: &Server, page: u32) -> Result<Answer, String> {
        if page == 0 || self.cache.lock().is_ok_and(|c| c.folders.is_none()) {
            let walk = self.walk_folders(server)?;
            if let Ok(mut cache) = self.cache.lock() {
                cache.folders = Some(walk);
            }
        }
        let groups = self
            .cache
            .lock()
            .ok()
            .and_then(|c| c.folders.as_ref().map(|w| w.groups.clone()))
            .unwrap_or_default();
        Ok(slice_groups(&groups, page))
    }

    fn ask_folder_tracks(
        &self,
        server: &Server,
        folder: &str,
        page: u32,
    ) -> Result<Answer, String> {
        if self.cache.lock().is_ok_and(|c| c.folders.is_none()) {
            let walk = self.walk_folders(server)?;
            if let Ok(mut cache) = self.cache.lock() {
                cache.folders = Some(walk);
            }
        }
        let tracks = self
            .cache
            .lock()
            .ok()
            .and_then(|c| {
                c.folders
                    .as_ref()
                    .and_then(|w| w.tracks.get(folder).cloned())
            })
            .unwrap_or_default();
        Ok(slice_tracks(&tracks, page))
    }

    fn walk_folders(&self, server: &Server) -> Result<FolderWalk, String> {
        let mut seen = HashSet::new();
        let mut walked: Vec<(Track, String)> = Vec::new();
        let mut offset = 0usize;
        let size = PAGE_SIZE.to_string();
        loop {
            let off_str = offset.to_string();
            let body = self.call(
                server,
                "search3",
                &[
                    ("query", ""),
                    ("songCount", &size),
                    ("songOffset", &off_str),
                    ("artistCount", "0"),
                    ("albumCount", "0"),
                ],
            )?;
            let page = parse::songs(body.get("searchResult3").and_then(|v| v.get("song")));
            self.remember_songs(&page);
            let before = seen.len();
            let count = page.len();
            for (track, extra) in page {
                if seen.insert(track.id.clone()) {
                    walked.push((track, extra.path));
                }
            }
            offset += count;
            if count < PAGE_SIZE || seen.len() == before {
                break;
            }
        }
        walked.sort_by(|(a, pa), (b, pb)| (a.disc, a.number, pa).cmp(&(b.disc, b.number, pb)));
        let mut by_folder: BTreeMap<String, Vec<Track>> = BTreeMap::new();
        for (track, path) in walked {
            let folder = parse::folder_of(&path);
            if !folder.is_empty() {
                by_folder.entry(folder).or_default().push(track);
            }
        }
        let mut groups: Vec<Group> = by_folder
            .iter()
            .map(|(folder, list)| Group {
                id: format!("{FOLDER_PREFIX}{folder}"),
                name: folder.clone(),
                detail: list.len().to_string(),
                kind: Kind::Folder,
            })
            .collect();
        groups.sort_by_key(|a| a.name.to_lowercase());
        Ok(FolderWalk {
            groups,
            tracks: by_folder.into_iter().collect(),
        })
    }

    fn ask_search(&self, server: &Server, words: &str, page: u32) -> Result<Answer, String> {
        let query = words.trim();
        if query.is_empty() {
            return Ok(Answer::default());
        }
        let song_off = (page as usize * SEARCH_SONGS).to_string();
        let group_off = (page as usize * SEARCH_GROUPS).to_string();
        let song_n = SEARCH_SONGS.to_string();
        let group_n = SEARCH_GROUPS.to_string();
        let body = self.call(
            server,
            "search3",
            &[
                ("query", query),
                ("songCount", &song_n),
                ("songOffset", &song_off),
                ("albumCount", &group_n),
                ("albumOffset", &group_off),
                ("artistCount", &group_n),
                ("artistOffset", &group_off),
            ],
        )?;
        let result = body.get("searchResult3");
        let parsed_songs = parse::songs(result.and_then(|v| v.get("song")));
        self.remember_songs(&parsed_songs);
        let parsed_albums: Vec<(Group, String)> = parse::items(result.and_then(|v| v.get("album")))
            .iter()
            .filter_map(parse::album)
            .collect();
        self.remember_albums(&parsed_albums);
        let artists: Vec<Group> = parse::items(result.and_then(|v| v.get("artist")))
            .iter()
            .filter_map(parse::artist)
            .collect();
        let more = parsed_songs.len() >= SEARCH_SONGS
            || parsed_albums.len() >= SEARCH_GROUPS
            || artists.len() >= SEARCH_GROUPS;
        let tracks = parsed_songs.into_iter().map(|(t, _)| t).collect();
        let mut groups: Vec<Group> = parsed_albums.into_iter().map(|(g, _)| g).collect();
        groups.extend(artists);
        Ok(Answer {
            tracks,
            groups,
            more,
            ..Answer::default()
        })
    }

    fn ask_track(&self, server: &Server, id: &str) -> Result<Answer, String> {
        let raw = id.strip_prefix(TRACK_PREFIX).unwrap_or(id);
        let body = self.call(server, "getSong", &[("id", raw)])?;
        let mut tracks = Vec::new();
        if let Some((track, extra)) = body.get("song").and_then(parse::song) {
            self.remember_songs(&[(track.clone(), extra)]);
            tracks.push(track);
        }
        Ok(Answer {
            tracks,
            ..Answer::default()
        })
    }

    fn ask_stamp(&self, server: &Server) -> Answer {
        let Ok(body) = self.call(server, "getScanStatus", &[]) else {
            return Answer::default();
        };
        let Some(status) = body.get("scanStatus") else {
            return Answer::default();
        };
        if status
            .get("scanning")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            return Answer::default();
        }
        let count = parse::number(status, "count");
        let last_scan = parse::text(status, "lastScan");
        let stamp = match (count > 0, !last_scan.is_empty()) {
            (true, true) => format!("{count}:{last_scan}"),
            (true, false) => count.to_string(),
            (false, true) => last_scan,
            (false, false) => String::new(),
        };
        Answer {
            stamp,
            ..Answer::default()
        }
    }

    fn cover_id(&self, server: &Server, id: &str) -> String {
        if let Ok(cache) = self.cache.lock() {
            if let Some(cover) = cache.covers.get(id) {
                return cover.clone();
            }
        }
        if let Some(raw) = id.strip_prefix(TRACK_PREFIX) {
            if let Ok(body) = self.call(server, "getSong", &[("id", raw)]) {
                if let Some((track, extra)) = body.get("song").and_then(parse::song) {
                    let cover = extra.cover_art.clone();
                    self.remember_songs(&[(track, extra)]);
                    if !cover.is_empty() {
                        return cover;
                    }
                }
            }
            return raw.to_string();
        }
        if let Some(raw) = id.strip_prefix(ALBUM_PREFIX) {
            if let Ok(body) = self.call(server, "getAlbum", &[("id", raw)]) {
                if let Some((group, cover)) = body.get("album").and_then(parse::album) {
                    self.remember_albums(&[(group, cover.clone())]);
                    if !cover.is_empty() {
                        return cover;
                    }
                }
            }
            return raw.to_string();
        }
        id.to_string()
    }
}

impl MusicSource for Subsonic {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        NAME
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        let server = self.server()?;
        match question {
            Question::Tracks(of) if of.is_empty() => self.ask_every_track(&server, page),
            Question::Tracks(of) => self.ask_group_tracks(&server, of, page),
            Question::Albums(of) => self.ask_albums(&server, of, page),
            Question::Artists => self.ask_artists(&server, page),
            Question::Playlists => self.ask_playlists(&server, page),
            Question::Folders => self.ask_folders(&server, page),
            Question::Genres => self.ask_genres(&server, page),
            Question::Search(words) => self.ask_search(&server, words, page),
            Question::Track(id) => self.ask_track(&server, id),
            Question::Stamp => Ok(self.ask_stamp(&server)),
        }
    }

    fn sound(&self, track: &str, from_ms: i32) -> Result<Sound, String> {
        let server = self.server()?;
        let raw = track.strip_prefix(TRACK_PREFIX).unwrap_or(track);
        if raw.is_empty() {
            return Err("Missing track id".into());
        }
        let quality = self.quality();
        let mut params: Vec<(&str, String)> = vec![("id", raw.to_string())];
        let mut sought = false;
        let mut extension = self
            .cache
            .lock()
            .ok()
            .and_then(|c| c.suffixes.get(track).cloned())
            .unwrap_or_default();
        match quality.as_str() {
            "original" => params.push(("format", "raw".into())),
            "320" | "192" | "128" => {
                params.push(("format", "mp3".into()));
                params.push(("maxBitRate", quality));
                extension = "mp3".into();
                if from_ms > 0 {
                    let secs = (i64::from(from_ms) + 500) / 1000;
                    if secs > 0 {
                        params.push(("timeOffset", secs.to_string()));
                        sought = true;
                    }
                }
            }
            _ => {}
        }
        let refs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let url = server
            .url("stream", &refs)
            .ok_or_else(|| "Invalid Subsonic server address".to_string())?;
        Ok(Sound::Stream(StreamAddress {
            url,
            headers: Vec::new(),
            extension,
            sought,
        }))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let server = self.server()?;
        let cover = self.cover_id(&server, track);
        let url = server
            .url("getCoverArt", &[("id", &cover), ("size", "600")])
            .ok_or_else(|| "Invalid Subsonic server address".to_string())?;
        self.transport.get_bytes(&url)
    }

    fn account(&self) -> Account {
        let Ok(stored) = self.stored.read() else {
            return Account::Out;
        };
        match &stored.server {
            Some(server) => Account::In(format!("{}@{}", server.user, server.host())),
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
                placeholder: "https://music.example.com".into(),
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
        let address = field("server").trim();
        let user = field("user").trim();
        let password = field("password");
        let Some(base) = normalize_base(address) else {
            return Err("Enter a valid server address".into());
        };
        if user.is_empty() {
            return Err("Enter a username".into());
        }
        if password.is_empty() {
            return Err("Enter a password".into());
        }
        let server = Server {
            address: base.clone(),
            user: user.to_string(),
            password: password.to_string(),
        };
        self.call(&server, "ping", &[])?;
        let mut stored = self
            .stored
            .write()
            .map_err(|_| "Subsonic state unavailable".to_string())?;
        stored.server = Some(server);
        stored.last_address = base;
        stored.last_user = user.to_string();
        stored.save_account(&self.data_dir)?;
        stored.save_settings(&self.data_dir)?;
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Cache::default();
        }
        Ok(())
    }

    fn sign_out(&self) -> Result<(), String> {
        let mut stored = self
            .stored
            .write()
            .map_err(|_| "Subsonic state unavailable".to_string())?;
        stored.server = None;
        stored.save_account(&self.data_dir)?;
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Cache::default();
        }
        Ok(())
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        let stored = self
            .stored
            .read()
            .map_err(|_| "Subsonic state unavailable".to_string())?;
        let mut list = Vec::new();
        if let Some(server) = &stored.server {
            list.push(Setting {
                id: "server".into(),
                label: "Server".into(),
                value: Value::Text(server.host()),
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
            .map_err(|_| "Subsonic state unavailable".to_string())?;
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
