// SPDX-License-Identifier: GPL-3.0-or-later

//! Recorded-response tests and conformance checks for [`Plex`].

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alpaca_source_plex::{HttpError, Plex, Transport};
use alpaca_sources::{Account, Kind, MusicSource, Question, Sound, Step, Value};
use serde_json::{json, Value as Json};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "alpaca-plex-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

type Call = (String, String, Vec<(String, String)>);

struct FakeTransport {
    calls: Mutex<Vec<Call>>,
    pin_polls: AtomicU32,
    pin_approve_after: u32,
    pin_expired: AtomicBool,
    force_401: AtomicBool,
    covers: HashMap<String, Vec<u8>>,
}

impl FakeTransport {
    fn new() -> Self {
        let mut covers = HashMap::new();
        covers.insert(
            "/library/metadata/10/thumb/1".into(),
            vec![0x89, b'P', b'N', b'G', 1, 2, 3],
        );
        covers.insert(
            "/library/metadata/22/thumb/2".into(),
            vec![0xFF, 0xD8, 0xFF, 0xE0, 4, 5],
        );
        FakeTransport {
            calls: Mutex::new(Vec::new()),
            pin_polls: AtomicU32::new(0),
            pin_approve_after: 1,
            pin_expired: AtomicBool::new(false),
            force_401: AtomicBool::new(false),
            covers,
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn get_plex_tv(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Option<Result<Json, HttpError>> {
        if url.starts_with("https://plex.tv/api/v2/pins/") {
            if self.pin_expired.load(Ordering::Relaxed) {
                return Some(Err(HttpError::NotFound));
            }
            let n = self.pin_polls.fetch_add(1, Ordering::Relaxed);
            return if n >= self.pin_approve_after {
                Some(Ok(
                    json!({ "id": 77, "code": "ABCD", "authToken": "acct-tok" }),
                ))
            } else {
                Some(Ok(json!({ "id": 77, "code": "ABCD", "authToken": null })))
            };
        }
        if url == "https://plex.tv/api/v2/user" {
            assert_eq!(header(headers, "X-Plex-Token"), Some("acct-tok"));
            return Some(Ok(json!({ "username": "alice" })));
        }
        if url.starts_with("https://plex.tv/api/v2/resources") {
            assert_eq!(header(headers, "X-Plex-Token"), Some("acct-tok"));
            return Some(Ok(json!([
                {
                    "name": "Home Plex",
                    "clientIdentifier": "srv-home",
                    "accessToken": "srv-tok-1",
                    "owned": true,
                    "provides": "server",
                    "connections": [{
                        "uri": "http://192.168.1.50:32400",
                        "local": true,
                        "relay": false,
                        "address": "192.168.1.50",
                        "port": 32400
                    }]
                },
                {
                    "name": "Friend Plex",
                    "clientIdentifier": "srv-friend",
                    "accessToken": "srv-tok-2",
                    "owned": false,
                    "provides": "server",
                    "connections": [{
                        "uri": "http://10.0.0.5:32400",
                        "local": false,
                        "relay": false,
                        "address": "10.0.0.5",
                        "port": 32400
                    }]
                }
            ])));
        }
        None
    }
}

fn track_flac() -> Json {
    json!({
        "ratingKey": "21",
        "type": "track",
        "title": "Morning Light",
        "originalTitle": "Boards of Example",
        "grandparentTitle": "Boards of Example",
        "parentTitle": "Sunlit Tape",
        "duration": 185_000,
        "index": 1,
        "parentIndex": 1,
        "parentYear": 2024,
        "parentThumb": "/library/metadata/10/thumb/1",
        "Media": [{
            "container": "flac",
            "audioCodec": "flac",
            "Part": [{
                "key": "/library/parts/101/1700/file.flac",
                "file": "/music/Boards of Example/Sunlit Tape/01 Morning Light.flac"
            }]
        }]
    })
}

fn track_wma() -> Json {
    json!({
        "ratingKey": "22",
        "type": "track",
        "title": "Night Train",
        "grandparentTitle": "Boards of Example",
        "parentTitle": "Sunlit Tape",
        "duration": 240_000,
        "index": 2,
        "parentIndex": 1,
        "year": 2024,
        "thumb": "/library/metadata/22/thumb/2",
        "Media": [{
            "container": "asf",
            "audioCodec": "wmav2",
            "Part": [{
                "key": "/library/parts/102/1700/file.wma",
                "file": "/music/Boards of Example/Sunlit Tape/02 Night Train.wma"
            }]
        }]
    })
}

fn get_section(url: &str) -> Option<Json> {
    if url.contains("/library/sections/2/genre") {
        return Some(json!({
            "MediaContainer": {
                "Directory": [
                    { "key": "g1", "title": "Ambient" },
                    { "key": "g2", "title": "Electronic" }
                ]
            }
        }));
    }
    if url.contains("/library/sections/2/search") {
        if url.contains("type=10") {
            return Some(json!({
                "MediaContainer": { "totalSize": 1, "Metadata": [track_wma()] }
            }));
        }
        if url.contains("type=9") {
            return Some(json!({
                "MediaContainer": {
                    "totalSize": 1,
                    "Metadata": [{
                        "ratingKey": "10",
                        "title": "Sunlit Tape",
                        "parentTitle": "Boards of Example",
                        "thumb": "/library/metadata/10/thumb/1"
                    }]
                }
            }));
        }
        return Some(json!({
            "MediaContainer": {
                "totalSize": 1,
                "Metadata": [{ "ratingKey": "5", "title": "Boards of Example" }]
            }
        }));
    }
    if url.contains("/library/sections/2/all") {
        if url.contains("type=8") {
            return Some(json!({
                "MediaContainer": {
                    "totalSize": 1,
                    "Metadata": [{ "ratingKey": "5", "title": "Boards of Example" }]
                }
            }));
        }
        if url.contains("type=9") {
            return Some(json!({
                "MediaContainer": {
                    "totalSize": 1,
                    "Metadata": [{
                        "ratingKey": "10",
                        "title": "Sunlit Tape",
                        "parentTitle": "Boards of Example",
                        "thumb": "/library/metadata/10/thumb/1"
                    }]
                }
            }));
        }
        if url.contains("sort=addedAt%3Adesc") {
            return Some(json!({
                "MediaContainer": { "totalSize": 2, "Metadata": [track_wma()] }
            }));
        }
        if url.contains("album.genre=g1") {
            return Some(json!({
                "MediaContainer": { "totalSize": 1, "Metadata": [track_flac()] }
            }));
        }
        return Some(json!({
            "MediaContainer": {
                "totalSize": 2,
                "Metadata": [track_flac(), track_wma()]
            }
        }));
    }
    None
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

impl Transport for FakeTransport {
    fn get_json(&self, url: &str, headers: &[(String, String)]) -> Result<Json, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("GET".into(), url.to_string(), headers.to_vec()));

        if let Some(reply) = self.get_plex_tv(url, headers) {
            return reply;
        }

        if self.force_401.load(Ordering::Relaxed) {
            return Err(HttpError::Unauthorized);
        }

        assert!(
            !url.contains("srv-tok"),
            "token must never appear in URL: {url}"
        );

        if url.ends_with("/identity") {
            let id = if url.contains("10.0.0.5") {
                "srv-friend"
            } else {
                "srv-home"
            };
            return Ok(json!({ "MediaContainer": { "machineIdentifier": id } }));
        }
        if url.ends_with("/library/sections") {
            return Ok(json!({
                "MediaContainer": {
                    "Directory": [
                        { "key": "1", "type": "movie", "title": "Movies" },
                        { "key": "2", "type": "artist", "title": "Music" },
                        { "key": "5", "type": "artist", "title": "Vinyl Rips" }
                    ]
                }
            }));
        }
        if let Some(reply) = get_section(url) {
            return Ok(reply);
        }
        if url.contains("/library/metadata/5/children") {
            return Ok(json!({
                "MediaContainer": {
                    "totalSize": 1,
                    "Metadata": [{
                        "ratingKey": "10",
                        "title": "Sunlit Tape",
                        "parentTitle": "Boards of Example"
                    }]
                }
            }));
        }
        if url.contains("/library/metadata/10/children") {
            return Ok(json!({
                "MediaContainer": {
                    "totalSize": 2,
                    "Metadata": [track_flac(), track_wma()]
                }
            }));
        }
        if url.ends_with("/library/metadata/21") {
            return Ok(json!({ "MediaContainer": { "Metadata": [track_flac()] } }));
        }
        if url.ends_with("/library/metadata/22") {
            return Ok(json!({ "MediaContainer": { "Metadata": [track_wma()] } }));
        }
        if url.contains("/playlists?playlistType=audio") {
            return Ok(json!({
                "MediaContainer": {
                    "totalSize": 1,
                    "Metadata": [{ "ratingKey": "90", "title": "Favourites", "leafCount": 2 }]
                }
            }));
        }
        if url.contains("/playlists/90/items") {
            // Includes a non-track video entry that must be filtered out.
            return Ok(json!({
                "MediaContainer": {
                    "totalSize": 2,
                    "Metadata": [
                        track_flac(),
                        { "ratingKey": "999", "type": "movie", "title": "Not Music" }
                    ]
                }
            }));
        }
        Err(HttpError::NotFound)
    }

    fn post_json(&self, url: &str, headers: &[(String, String)]) -> Result<Json, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("POST".into(), url.to_string(), headers.to_vec()));
        if url.starts_with("https://plex.tv/api/v2/pins") {
            return Ok(json!({ "id": 77, "code": "ABCD" }));
        }
        Err(HttpError::NotFound)
    }

    fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<(), HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("DELETE".into(), url.to_string(), headers.to_vec()));
        Ok(())
    }

    fn put(&self, url: &str, headers: &[(String, String)]) -> Result<(), HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("PUT".into(), url.to_string(), headers.to_vec()));
        Ok(())
    }

    fn get_bytes(&self, url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("BYTES".into(), url.to_string(), headers.to_vec()));
        assert!(
            header(headers, "X-Plex-Token").is_some(),
            "cover fetch must carry X-Plex-Token header"
        );
        for (path, bytes) in &self.covers {
            if url.ends_with(path) {
                return Ok(bytes.clone());
            }
        }
        Err(HttpError::NotFound)
    }
}

fn sign_in(source: &Plex) -> Vec<Step> {
    let stop = AtomicBool::new(false);
    let mut steps = Vec::new();
    source
        .sign_in(&stop, &mut |step| steps.push(step))
        .expect("Plex sign-in must succeed");
    steps
}

#[test]
fn passes_conformance_signed_out_and_signed_in() {
    let dir = scratch_dir("conformance");
    let source = Plex::with_transport(&dir, Arc::new(FakeTransport::new()))
        .with_poll_interval(Duration::from_millis(1));
    let limits = alpaca_sources_conformance::Limits::default();
    let out_failures = alpaca_sources_conformance::check(&source, &limits);
    assert!(out_failures.is_empty(), "signed out: {out_failures:#?}");

    sign_in(&source);
    let in_failures = alpaca_sources_conformance::check(&source, &limits);
    assert!(in_failures.is_empty(), "signed in: {in_failures:#?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pin_sign_in_discovers_servers_persists_and_sign_out_revokes() {
    let dir = scratch_dir("auth");
    let transport = Arc::new(FakeTransport::new());
    let source =
        Plex::with_transport(&dir, transport.clone()).with_poll_interval(Duration::from_millis(1));

    let steps = sign_in(&source);
    assert!(steps
        .iter()
        .any(|s| matches!(s, Step::Open(u) if u == "https://plex.tv/link")));
    assert!(steps
        .iter()
        .any(|s| matches!(s, Step::Say(msg) if msg.contains("ABCD"))));
    assert_eq!(source.account(), Account::In("alice · Home Plex".into()));

    // Settings expose server picker (2 servers), library picker (2 music sections), and quality.
    let settings = source.settings().unwrap();
    assert!(matches!(
        settings.iter().find(|s| s.id == "server").map(|s| &s.value),
        Some(Value::Choice { value, options }) if value == "srv-home" && options.len() == 2
    ));
    assert!(matches!(
        settings.iter().find(|s| s.id == "library").map(|s| &s.value),
        Some(Value::Choice { value, options }) if value == "2" && options.len() == 2
    ));

    // Switch library and server cleanly.
    source.set("library", "5").unwrap();
    source.set("server", "srv-friend").unwrap();
    assert_eq!(source.account(), Account::In("alice · Friend Plex".into()));

    // Reloading from disk stays signed in.
    let reloaded = Plex::with_transport(&dir, transport.clone());
    assert_eq!(
        reloaded.account(),
        Account::In("alice · Friend Plex".into())
    );

    // Sign out calls DELETE /api/v2/users/signout and removes account.txt.
    reloaded.sign_out().unwrap();
    assert_eq!(reloaded.account(), Account::Out);
    assert!(!dir.join("account.txt").exists());
    assert!(transport
        .calls()
        .iter()
        .any(|(m, u, _)| m == "DELETE" && u == "https://plex.tv/api/v2/users/signout"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn answers_library_questions_and_builds_direct_and_transcoded_streams() {
    let dir = scratch_dir("library");
    let source = Plex::with_transport(&dir, Arc::new(FakeTransport::new()))
        .with_poll_interval(Duration::from_millis(1));
    sign_in(&source);

    let artists = source.ask(&Question::Artists, 0).unwrap();
    assert_eq!(artists.groups.len(), 1);
    assert_eq!(artists.groups[0].kind, Kind::Artist);

    let playlist_tracks = source.ask(&Question::Tracks("p:90".into()), 0).unwrap();
    assert_eq!(playlist_tracks.tracks.len(), 1);
    assert_eq!(playlist_tracks.tracks[0].title, "Morning Light");

    let genres = source.ask(&Question::Genres, 0).unwrap();
    assert_eq!(genres.groups.len(), 2);
    let genre_tracks = source
        .ask(&Question::Tracks(genres.groups[0].id.clone()), 0)
        .unwrap();
    assert_eq!(genre_tracks.tracks.len(), 1);

    let folders = source.ask(&Question::Folders, 0).unwrap();
    assert_eq!(folders.groups.len(), 1);
    assert_eq!(folders.groups[0].name, "Boards of Example / Sunlit Tape");
    let folder_tracks = source
        .ask(&Question::Tracks(folders.groups[0].id.clone()), 0)
        .unwrap();
    assert_eq!(folder_tracks.tracks.len(), 2);

    let search = source.ask(&Question::Search("Night".into()), 0).unwrap();
    assert_eq!(search.tracks.len(), 1);
    assert_eq!(search.tracks[0].title, "Night Train");

    let stamp = source.ask(&Question::Stamp, 0).unwrap();
    assert_eq!(stamp.stamp, "2:22");

    // Cover art uses parentThumb for t:21 and own thumb for t:22.
    assert_eq!(
        source.picture("t:21").unwrap(),
        vec![0x89, b'P', b'N', b'G', 1, 2, 3]
    );
    assert_eq!(
        source.picture("t:22").unwrap(),
        vec![0xFF, 0xD8, 0xFF, 0xE0, 4, 5]
    );

    // Auto quality: FLAC plays directly via part key, WMA transcodes to MP3.
    let Sound::Stream(flac) = source.sound("t:21", 0).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert_eq!(
        flac.url,
        "http://192.168.1.50:32400/library/parts/101/1700/file.flac"
    );
    assert!(!flac.sought);
    assert_eq!(flac.extension, "flac");
    assert_eq!(header(&flac.headers, "X-Plex-Token"), Some("srv-tok-1"));

    let Sound::Stream(wma) = source.sound("t:22", 12_500).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert!(wma.url.contains("/music/:/transcode/universal/start.mp3?"));
    assert!(wma.url.contains("offset=12"));
    assert!(wma.sought);
    assert_eq!(wma.extension, "mp3");

    // Forced 192 kbps transcodes even FLAC with maxAudioBitrate=192 and unique session.
    source.set("quality", "192").unwrap();
    let Sound::Stream(t1) = source.sound("t:21", 5_000).unwrap() else {
        panic!("expected Sound::Stream");
    };
    let Sound::Stream(t2) = source.sound("t:21", 5_000).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert!(t1.url.contains("maxAudioBitrate=192"));
    assert!(t1.url.contains("offset=5"));
    assert!(t1.sought);
    assert_ne!(t1.url, t2.url, "each transcode needs a unique session id");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn track_detail_artwork_and_put_updates() {
    let dir = scratch_dir("detail");
    let transport = Arc::new(FakeTransport::new());
    let source =
        Plex::with_transport(&dir, transport.clone()).with_poll_interval(Duration::from_millis(1));
    sign_in(&source);

    let detail = source.track_detail("t:21").unwrap();
    assert_eq!(detail.track.title, "Morning Light");
    assert_eq!(detail.technical.container, "flac");
    assert!(!detail.artworks.is_empty());
    assert!(!detail.capabilities.editable_fields.is_empty());
    assert!(detail.capabilities.can_rate);

    let art = source.artwork("t:21", &detail.artworks[0].id).unwrap();
    assert_eq!(&art.bytes[..4], b"\x89PNG");

    let mut fields = std::collections::BTreeMap::new();
    fields.insert("title".into(), Some("Morning Light (Live)".into()));
    let edit = alpaca_sources::TrackEdit {
        fields,
        rating: Some(80),
        ..alpaca_sources::TrackEdit::default()
    };
    let _updated = source.update_track("t:21", &edit).unwrap();
    let calls = transport.calls();
    assert!(calls.iter().any(|(m, u, _)| m == "PUT"
        && u.contains("/library/sections/")
        && u.contains("title.value=")));
    assert!(calls
        .iter()
        .any(|(m, u, _)| m == "PUT" && u.contains("/:/rate?") && u.contains("rating=8.0")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unauthorized_response_signs_out_and_expired_pin_fails_cleanly() {
    let dir = scratch_dir("401");
    let transport = Arc::new(FakeTransport::new());
    let source =
        Plex::with_transport(&dir, transport.clone()).with_poll_interval(Duration::from_millis(1));
    sign_in(&source);

    transport.force_401.store(true, Ordering::Relaxed);
    assert!(source.ask(&Question::Artists, 0).is_err());
    assert_eq!(source.account(), Account::Out);
    assert!(!dir.join("account.txt").exists());

    transport.pin_expired.store(true, Ordering::Relaxed);
    let stop = AtomicBool::new(false);
    let err = source.sign_in(&stop, &mut |_| {}).unwrap_err();
    assert!(err.contains("expired"));

    let _ = fs::remove_dir_all(&dir);
}
