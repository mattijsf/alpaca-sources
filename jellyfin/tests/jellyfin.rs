// SPDX-License-Identifier: GPL-3.0-or-later

//! Recorded-response tests and conformance checks for [`Jellyfin`].

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alpaca_source_jellyfin::{HttpError, Jellyfin, Transport};
use alpaca_sources::{Account, Kind, MusicSource, Question, Sound};
use serde_json::{json, Value as Json};

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "alpaca-jellyfin-test-{tag}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

struct FakeTransport {
    calls: Mutex<Vec<(String, String, String)>>,
    force_401: Mutex<bool>,
    covers: HashMap<String, Vec<u8>>,
}

impl FakeTransport {
    fn new() -> Self {
        let mut covers = HashMap::new();
        covers.insert("alb-1".into(), vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]);
        covers.insert("t-2".into(), vec![0xFF, 0xD8, 0xFF, 0xE0, 5, 6]);
        FakeTransport {
            calls: Mutex::new(Vec::new()),
            force_401: Mutex::new(false),
            covers,
        }
    }

    fn calls(&self) -> Vec<(String, String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

fn sample_track_1() -> Json {
    json!({
        "Id": "t-1",
        "Type": "Audio",
        "Name": "Morning Light",
        "Artists": ["Boards of Example"],
        "Album": "Sunlit Tape",
        "AlbumArtist": "Boards of Example",
        "AlbumId": "alb-1",
        "AlbumPrimaryImageTag": "tag-alb-1",
        "ProductionYear": 2023,
        "IndexNumber": 1,
        "ParentIndexNumber": 1,
        "RunTimeTicks": 1_850_000_000_i64,
        "Genres": ["Ambient"],
        "Path": "/music/Boards of Example/Sunlit Tape/01 Morning Light.flac",
        "MediaSources": [{ "Container": "flac" }]
    })
}

fn sample_track_2() -> Json {
    json!({
        "Id": "t-2",
        "Type": "Audio",
        "Name": "Night Train",
        "Artists": ["Boards of Example", "Guest"],
        "Album": "Sunlit Tape",
        "AlbumArtist": "Boards of Example",
        "AlbumId": "alb-1",
        "ImageTags": { "Primary": "tag-t-2" },
        "ProductionYear": 2023,
        "IndexNumber": 2,
        "ParentIndexNumber": 1,
        "RunTimeTicks": 2_400_000_000_i64,
        "Genres": ["Electronic"],
        "Path": "/music/Boards of Example/Sunlit Tape/02 Night Train.mp3",
        "MediaSources": [{ "Container": "mp3" }]
    })
}

fn sample_track_1_detail() -> Json {
    json!({
        "Id": "t-1",
        "Type": "Audio",
        "Name": "Morning Light",
        "CanDelete": true,
        "Artists": ["Boards of Example"],
        "Album": "Sunlit Tape",
        "AlbumArtist": "Boards of Example",
        "AlbumId": "alb-1",
        "AlbumPrimaryImageTag": "tag-alb-1",
        "ImageTags": { "Primary": "tag-t-1", "Disc": "tag-disc-1" },
        "ProductionYear": 2023,
        "IndexNumber": 1,
        "ParentIndexNumber": 1,
        "RunTimeTicks": 1_850_000_000_i64,
        "Genres": ["Ambient"],
        "Overview": "Recorded live on tape",
        "Path": "/music/Boards of Example/Sunlit Tape/01 Morning Light.flac",
        "UserData": { "PlayCount": 12, "IsFavorite": true },
        "MediaSources": [{
            "Container": "flac",
            "Size": 20_000_000_u64,
            "Bitrate": 960_000,
            "MediaStreams": [{
                "Type": "Audio",
                "Codec": "flac",
                "SampleRate": 48_000,
                "BitDepth": 24,
                "Channels": 2,
                "BitRate": 960_000
            }]
        }]
    })
}

impl Transport for FakeTransport {
    fn get_json(&self, url: &str, auth: &str) -> Result<Json, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("GET".into(), url.to_string(), auth.to_string()));
        if *self.force_401.lock().unwrap() {
            return Err(HttpError::Unauthorized);
        }
        assert!(
            auth.contains("Token=\"tok-123\""),
            "GET must carry Token in Authorization header, got: {auth}"
        );
        assert!(
            !url.contains("tok-123"),
            "token must never appear in URL: {url}"
        );

        if url.contains("/Artists/AlbumArtists") || url.contains("/Artists?") {
            return Ok(json!({
                "TotalRecordCount": 1,
                "Items": [{ "Id": "art-1", "Name": "Boards of Example", "AlbumCount": 1 }]
            }));
        }
        if url.contains("/MusicGenres") {
            return Ok(json!({
                "TotalRecordCount": 1,
                "Items": [{ "Id": "gen-1", "Name": "Ambient", "SongCount": 1 }]
            }));
        }
        if url.contains("/Playlists/pl-1/Items") {
            // Includes a Video entry that must be dropped.
            return Ok(json!({
                "TotalRecordCount": 2,
                "Items": [
                    sample_track_1(),
                    { "Id": "vid-9", "Type": "Video", "Name": "Not Audio" }
                ]
            }));
        }
        if url.contains("IncludeItemTypes=Playlist") {
            return Ok(json!({
                "TotalRecordCount": 1,
                "Items": [{ "Id": "pl-1", "Name": "Favourites", "ChildCount": 2 }]
            }));
        }
        if url.contains("IncludeItemTypes=MusicAlbum") {
            if url.contains("AlbumArtistIds=art-fallback") {
                return Ok(json!({ "TotalRecordCount": 0, "Items": [] }));
            }
            return Ok(json!({
                "TotalRecordCount": 1,
                "Items": [{
                    "Id": "alb-1",
                    "Name": "Sunlit Tape",
                    "AlbumArtist": "Boards of Example",
                    "ChildCount": 2
                }]
            }));
        }
        if url.contains("/Audio/t-1/Lyrics") {
            return Ok(json!({
                "Lyrics": [
                    { "Start": 10_000_000_i64, "Text": "Sunlit intro" },
                    { "Start": 45_000_000_i64, "Text": "Warm echo" }
                ]
            }));
        }
        if url.contains("/Users/user-1/Items/t-1") {
            return Ok(sample_track_1_detail());
        }
        if url.contains("Ids=t-1") {
            return Ok(json!({ "TotalRecordCount": 1, "Items": [sample_track_1()] }));
        }
        if url.contains("Ids=t-2") {
            return Ok(json!({ "TotalRecordCount": 1, "Items": [sample_track_2()] }));
        }
        if url.contains("SortBy=DateCreated") && url.contains("Limit=1") {
            return Ok(json!({ "TotalRecordCount": 2, "Items": [sample_track_2()] }));
        }
        if url.contains("GenreIds=gen-1") {
            return Ok(json!({ "TotalRecordCount": 1, "Items": [sample_track_1()] }));
        }
        if url.contains("searchTerm=Night") {
            return Ok(json!({ "TotalRecordCount": 1, "Items": [sample_track_2()] }));
        }
        if url.contains("IncludeItemTypes=Audio") {
            return Ok(json!({
                "TotalRecordCount": 2,
                "Items": [sample_track_1(), sample_track_2()]
            }));
        }
        Err(HttpError::Http(404))
    }

    fn post_json(&self, url: &str, auth: &str, body: Option<&Json>) -> Result<Json, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("POST".into(), url.to_string(), auth.to_string()));
        if url.ends_with("/Users/AuthenticateByName") {
            let payload = body.expect("login POST must have JSON body");
            let user = payload.get("Username").and_then(Json::as_str).unwrap_or("");
            let pw = payload.get("Pw").and_then(Json::as_str).unwrap_or("");
            if user == "alice" && pw == "correct-horse" {
                return Ok(json!({
                    "AccessToken": "tok-123",
                    "User": { "Id": "user-1", "Name": "Alice" }
                }));
            }
            return Err(HttpError::Unauthorized);
        }
        if url.ends_with("/Sessions/Logout") {
            return Ok(Json::Null);
        }
        if url.ends_with("/Items/t-1") || url.contains("/FavoriteItems/t-1") {
            return Ok(Json::Null);
        }
        Err(HttpError::Http(404))
    }

    fn delete(&self, url: &str, auth: &str) -> Result<(), HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("DELETE".into(), url.to_string(), auth.to_string()));
        if url.contains("/FavoriteItems/t-1") {
            return Ok(());
        }
        Err(HttpError::Http(404))
    }

    fn get_bytes(&self, url: &str, auth: &str) -> Result<Vec<u8>, HttpError> {
        self.calls
            .lock()
            .unwrap()
            .push(("BYTES".into(), url.to_string(), auth.to_string()));
        for (id, bytes) in &self.covers {
            if url.contains(&format!("/Items/{id}/Images/")) {
                return Ok(bytes.clone());
            }
        }
        if url.contains("/Items/t-1/Images/") {
            return Ok(b"\x89PNG\r\n\x1a\n".to_vec());
        }
        Err(HttpError::Http(404))
    }
}

fn sign_in(source: &Jellyfin) {
    source
        .sign_in_with(&[
            ("server".into(), "https://media.example.com".into()),
            ("user".into(), "alice".into()),
            ("password".into(), "correct-horse".into()),
        ])
        .expect("sign-in must succeed");
}

#[test]
fn passes_conformance_signed_out_and_signed_in() {
    let dir = scratch_dir("conformance");
    let source = Jellyfin::with_transport(&dir, Arc::new(FakeTransport::new()));
    let limits = alpaca_sources_conformance::Limits::default();
    let out_failures = alpaca_sources_conformance::check(&source, &limits);
    assert!(out_failures.is_empty(), "signed out: {out_failures:#?}");

    sign_in(&source);
    let in_failures = alpaca_sources_conformance::check(&source, &limits);
    assert!(in_failures.is_empty(), "signed in: {in_failures:#?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sign_in_stores_token_never_password_and_sign_out_revokes() {
    let dir = scratch_dir("auth");
    let transport = Arc::new(FakeTransport::new());
    let source = Jellyfin::with_transport(&dir, transport.clone());

    let bad = source.sign_in_with(&[
        ("server".into(), "https://media.example.com".into()),
        ("user".into(), "alice".into()),
        ("password".into(), "wrong".into()),
    ]);
    assert!(bad.is_err());
    assert_eq!(source.account(), Account::Out);

    sign_in(&source);
    assert_eq!(
        source.account(),
        Account::In("Alice@media.example.com".into())
    );

    // Password must never appear anywhere on disk.
    let saved = fs::read_to_string(dir.join("account.txt")).unwrap();
    assert!(!saved.contains("correct-horse"));
    assert!(saved.contains("tok-123"));

    // Reloading from disk stays signed in.
    let reloaded = Jellyfin::with_transport(&dir, transport.clone());
    assert_eq!(
        reloaded.account(),
        Account::In("Alice@media.example.com".into())
    );

    // Sign out revokes on the server and removes account.txt.
    reloaded.sign_out().unwrap();
    assert_eq!(reloaded.account(), Account::Out);
    assert!(!dir.join("account.txt").exists());
    assert!(transport
        .calls()
        .iter()
        .any(|(m, u, _)| m == "POST" && u.ends_with("/Sessions/Logout")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn answers_library_questions_and_filters_playlist_video() {
    let dir = scratch_dir("library");
    let source = Jellyfin::with_transport(&dir, Arc::new(FakeTransport::new()));
    sign_in(&source);

    let artists = source.ask(&Question::Artists, 0).unwrap();
    assert_eq!(artists.groups.len(), 1);
    assert_eq!(artists.groups[0].kind, Kind::Artist);

    let albums = source
        .ask(&Question::Albums("r:art-fallback".into()), 0)
        .unwrap();
    assert_eq!(albums.groups.len(), 1);
    assert_eq!(albums.groups[0].name, "Sunlit Tape");

    let playlist_tracks = source.ask(&Question::Tracks("p:pl-1".into()), 0).unwrap();
    assert_eq!(playlist_tracks.tracks.len(), 1);
    assert_eq!(playlist_tracks.tracks[0].title, "Morning Light");

    let genres = source.ask(&Question::Genres, 0).unwrap();
    assert_eq!(genres.groups.len(), 1);
    assert_eq!(genres.groups[0].name, "Ambient");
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
    assert_eq!(stamp.stamp, "2:t-2");

    // Cover art falls back to album for t-1, uses own image for t-2.
    assert_eq!(
        source.picture("t:t-1").unwrap(),
        vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]
    );
    assert_eq!(
        source.picture("t:t-2").unwrap(),
        vec![0xFF, 0xD8, 0xFF, 0xE0, 5, 6]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn builds_stream_addresses_for_auto_original_and_transcoded() {
    let dir = scratch_dir("stream");
    let source = Jellyfin::with_transport(&dir, Arc::new(FakeTransport::new()));
    sign_in(&source);
    let _ = source.ask(&Question::Tracks(String::new()), 0).unwrap();

    // Default: auto -> universal with Container list and Authorization header.
    let Sound::Stream(auto) = source.sound("t:t-1", 0).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert!(auto.url.contains("/Audio/t-1/universal?"));
    assert!(auto.url.contains("Container="));
    assert!(!auto.url.contains("tok-123"));
    assert!(!auto.sought);
    assert_eq!(auto.extension, "flac");
    assert_eq!(auto.headers.len(), 1);
    assert_eq!(auto.headers[0].0, "Authorization");
    assert!(auto.headers[0].1.contains("Token=\"tok-123\""));

    // Original -> Audio/<id>/stream?static=true.
    source.set("quality", "original").unwrap();
    let Sound::Stream(orig) = source.sound("t:t-1", 5_000).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert!(orig.url.ends_with("/Audio/t-1/stream?static=true"));
    assert!(!orig.sought);

    // 192 kbps -> universal transcode to mp3 with StartTimeTicks when from_ms > 0.
    source.set("quality", "192").unwrap();
    let Sound::Stream(trans) = source.sound("t:t-1", 12_345).unwrap() else {
        panic!("expected Sound::Stream");
    };
    assert!(trans.url.contains("MaxStreamingBitrate=192000"));
    assert!(trans.url.contains("AudioCodec=mp3"));
    assert!(trans.url.contains("StartTimeTicks=123450000"));
    assert!(trans.sought);
    assert_eq!(trans.extension, "mp3");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unauthorized_response_signs_out_locally() {
    let dir = scratch_dir("401");
    let transport = Arc::new(FakeTransport::new());
    let source = Jellyfin::with_transport(&dir, transport.clone());
    sign_in(&source);
    assert!(matches!(source.account(), Account::In(_)));

    *transport.force_401.lock().unwrap() = true;
    assert!(source.ask(&Question::Artists, 0).is_err());
    assert_eq!(source.account(), Account::Out);
    assert!(!dir.join("account.txt").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn track_detail_artwork_and_metadata_update() {
    let dir = scratch_dir("detail");
    let transport = Arc::new(FakeTransport::new());
    let source = Jellyfin::with_transport(&dir, transport.clone());
    sign_in(&source);

    let detail = source.track_detail("t:t-1").unwrap();
    assert_eq!(detail.track.title, "Morning Light");
    assert_eq!(detail.technical.sample_rate, 48_000);
    assert_eq!(detail.technical.bit_depth, 24);
    assert_eq!(detail.stats.play_count, 12);
    assert_eq!(detail.stats.favorite, Some(true));
    assert!(detail.artworks.len() >= 2);
    assert!(!detail.capabilities.editable_fields.is_empty());
    assert!(detail.capabilities.can_favorite);

    let lyrics = detail.lyrics.expect("synced lyrics from Jellyfin");
    assert_eq!(lyrics.synced.len(), 2);
    assert_eq!(lyrics.synced[0].time_ms, 1000);
    assert_eq!(lyrics.synced[0].text, "Sunlit intro");

    let art = source.artwork("t:t-1", &detail.artworks[0].id).unwrap();
    assert_eq!(art.mime, "image/png");

    let mut fields = std::collections::BTreeMap::new();
    fields.insert("title".into(), Some("Morning Light (Remaster)".into()));
    let edit = alpaca_sources::TrackEdit {
        fields,
        favorite: Some(false),
        ..alpaca_sources::TrackEdit::default()
    };
    let _updated = source.update_track("t:t-1", &edit).unwrap();
    let calls = transport.calls();
    assert!(calls
        .iter()
        .any(|(m, u, _)| m == "POST" && u.ends_with("/Items/t-1")));
    assert!(calls
        .iter()
        .any(|(m, u, _)| m == "DELETE" && u.contains("/FavoriteItems/t-1")));

    let _ = fs::remove_dir_all(&dir);
}

/// Runs the conformance suite against a real Jellyfin server when
/// `JELLYFIN_URL`, `JELLYFIN_USER`, and `JELLYFIN_PASSWORD` are set.
#[test]
#[ignore = "requires a live Jellyfin server in JELLYFIN_URL/USER/PASSWORD"]
fn live_jellyfin_conformance() {
    let url = std::env::var("JELLYFIN_URL").expect("set JELLYFIN_URL");
    let user = std::env::var("JELLYFIN_USER").expect("set JELLYFIN_USER");
    let password = std::env::var("JELLYFIN_PASSWORD").unwrap_or_default();
    let dir = scratch_dir("live");
    let source = Jellyfin::new(&dir);
    source
        .sign_in_with(&[
            ("server".into(), url),
            ("user".into(), user),
            ("password".into(), password),
        ])
        .expect("live Jellyfin sign-in");
    let failures =
        alpaca_sources_conformance::check(&source, &alpaca_sources_conformance::Limits::default());
    assert!(
        failures.is_empty(),
        "live Jellyfin conformance failed:\n{failures:#?}"
    );
    let tracks = source
        .ask(&Question::Tracks(String::new()), 0)
        .unwrap()
        .tracks;
    assert!(!tracks.is_empty(), "expected at least one track");
    let Sound::Stream(stream) = source.sound(&tracks[0].id, 0).expect("stream address") else {
        panic!("expected Sound::Stream");
    };
    assert!(!stream.url.is_empty());
    assert!(!stream.headers.is_empty());
    source.sign_out().expect("sign out");
    let _ = fs::remove_dir_all(&dir);
}
