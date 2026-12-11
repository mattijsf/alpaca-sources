// SPDX-License-Identifier: GPL-3.0-or-later

//! Recorded-response tests and conformance suite for `alpaca-source-subsonic`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use alpaca_source_subsonic::{parse_envelope, Subsonic, Transport};
use alpaca_sources::{Account, Kind, MusicSource, Question, Sound, Value};
use alpaca_sources_conformance::{assert_conforms, Limits};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("alpaca-sources-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct FakeServer {
    reject_auth: bool,
    calls: Mutex<Vec<String>>,
}

impl FakeServer {
    fn new() -> Arc<FakeServer> {
        Arc::new(FakeServer {
            reject_auth: false,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn endpoint_and_params(url: &str) -> (String, HashMap<String, String>) {
        let after = url.split_once("/rest/").map_or("", |(_, rest)| rest);
        let (endpoint, query) = after.split_once('?').unwrap_or((after, ""));
        let mut params = HashMap::new();
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                params.insert(k.to_string(), v.replace("%20", " ").replace("%2F", "/"));
            }
        }
        (endpoint.to_string(), params)
    }
}

impl Transport for FakeServer {
    fn get_json(&self, url: &str) -> Result<serde_json::Value, String> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(url.to_string());
        }
        if self.reject_auth {
            return parse_envelope(
                r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"Wrong username or password"}}}"#,
            );
        }
        let (endpoint, params) = FakeServer::endpoint_and_params(url);
        let body = match endpoint.as_str() {
            "ping" => r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#,
            "getScanStatus" => {
                r#"{"subsonic-response":{"status":"ok","scanStatus":{"scanning":false,"count":2,"lastScan":"2026-12-03T12:00:00Z"}}}"#
            }
            "getArtists" => {
                r#"{"subsonic-response":{"status":"ok","artists":{"index":[{"name":"A","artist":[{"id":"ar1","name":"Alpha","albumCount":1}]}]}}}"#
            }
            "getArtist" => {
                r#"{"subsonic-response":{"status":"ok","artist":{"id":"ar1","name":"Alpha","album":[{"id":"al1","name":"First Light","artist":"Alpha","year":2024,"songCount":2,"coverArt":"ca-al1"}]}}}"#
            }
            "getAlbumList2" => {
                if params.get("offset").map(String::as_str) == Some("0") {
                    r#"{"subsonic-response":{"status":"ok","albumList2":{"album":[{"id":"al1","name":"First Light","artist":"Alpha","year":2024,"songCount":2,"coverArt":"ca-al1"}]}}}"#
                } else {
                    r#"{"subsonic-response":{"status":"ok","albumList2":{}}}"#
                }
            }
            "getAlbum" => {
                r#"{"subsonic-response":{"status":"ok","album":{"id":"al1","name":"First Light","artist":"Alpha","coverArt":"ca-al1","song":[
                    {"id":"s1","title":"Dawn","artist":"Alpha","displayArtist":"Alpha feat. Beta","album":"First Light","albumArtist":"Alpha","duration":180,"track":1,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/01 Dawn.flac","suffix":"flac","coverArt":"ca-s1"},
                    {"id":"s2","title":"Dusk","artist":"Alpha","album":"First Light","albumArtist":"Alpha","duration":200,"track":2,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/02 Dusk.mp3","suffix":"mp3","coverArt":"ca-s2"}
                ]}}}"#
            }
            "getPlaylists" => {
                r#"{"subsonic-response":{"status":"ok","playlists":{"playlist":[{"id":"pl1","name":"Evening","songCount":1,"owner":"alice"}]}}}"#
            }
            "getPlaylist" => {
                r#"{"subsonic-response":{"status":"ok","playlist":{"id":"pl1","name":"Evening","entry":[
                    {"id":"s2","title":"Dusk","artist":"Alpha","album":"First Light","duration":200,"track":2,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/02 Dusk.mp3","suffix":"mp3","coverArt":"ca-s2"}
                ]}}}"#
            }
            "getGenres" => {
                r#"{"subsonic-response":{"status":"ok","genres":{"genre":[{"value":"Ambient","songCount":2},{"value":"   ","songCount":0}]}}}"#
            }
            "getSongsByGenre" => {
                r#"{"subsonic-response":{"status":"ok","songsByGenre":{"song":[
                    {"id":"s1","title":"Dawn","artist":"Alpha","album":"First Light","duration":180,"track":1,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/01 Dawn.flac","suffix":"flac","coverArt":"ca-s1"}
                ]}}}"#
            }
            "getSong" => {
                if params.get("id").map(String::as_str) == Some("s2") {
                    r#"{"subsonic-response":{"status":"ok","song":{"id":"s2","title":"Dusk","artist":"Alpha","album":"First Light","duration":200,"track":2,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/02 Dusk.mp3","suffix":"mp3","coverArt":"ca-s2"}}}"#
                } else {
                    r#"{"subsonic-response":{"status":"ok","song":{"id":"s1","title":"Dawn","artist":"Alpha","album":"First Light","albumArtist":"Alpha","duration":180,"track":1,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/01 Dawn.flac","suffix":"flac","coverArt":"ca-s1","size":24500000,"bitRate":1088,"samplingRate":44100,"bitDepth":16,"channelCount":2,"bpm":112,"playCount":7,"userRating":4,"replayGain":{"trackGain":-6.2,"albumGain":-5.8,"trackPeak":0.95}}}}"#
                }
            }
            "getLyricsBySongId" => {
                r#"{"subsonic-response":{"status":"ok","lyricsList":{"structuredLyrics":[{"displayArtist":"Alpha","displayTitle":"Dawn","lang":"eng","synced":true,"line":[{"start":1200,"value":"First line"},{"start":5400,"value":"Second line"}]}]}}}"#
            }
            "setRating" | "star" | "unstar" => r#"{"subsonic-response":{"status":"ok"}}"#,
            "search3" => {
                if params.get("songOffset").map(String::as_str) == Some("0") {
                    r#"{"subsonic-response":{"status":"ok","searchResult3":{
                        "artist":[{"id":"ar1","name":"Alpha","albumCount":1}],
                        "album":[{"id":"al1","name":"First Light","artist":"Alpha","coverArt":"ca-al1"}],
                        "song":[
                            {"id":"s1","title":"Dawn","artist":"Alpha","displayArtist":"Alpha feat. Beta","album":"First Light","albumArtist":"Alpha","duration":180,"track":1,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/01 Dawn.flac","suffix":"flac","coverArt":"ca-s1"},
                            {"id":"s2","title":"Dusk","artist":"Alpha","album":"First Light","albumArtist":"Alpha","duration":200,"track":2,"discNumber":1,"year":2024,"genre":"Ambient","path":"Alpha/First Light/02 Dusk.mp3","suffix":"mp3","coverArt":"ca-s2"}
                        ]
                    }}}"#
                } else {
                    r#"{"subsonic-response":{"status":"ok","searchResult3":{}}}"#
                }
            }
            _ => {
                r#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"not found"}}}"#
            }
        };
        parse_envelope(body)
    }

    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(url.to_string());
        }
        Ok(vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
    }
}

fn signed_in(dir: &Path, server: Arc<FakeServer>) -> Subsonic {
    let source = Subsonic::with_transport(dir, server);
    source
        .sign_in_with(&[
            ("server".into(), "http://localhost:4533".into()),
            ("user".into(), "alice".into()),
            ("password".into(), "secret".into()),
        ])
        .unwrap();
    source
}

#[test]
fn signed_out_and_signed_in_pass_conformance_suite() {
    let dir = scratch("conformance");
    let fake = FakeServer::new();
    let out = Subsonic::with_transport(&dir, fake.clone());
    assert_eq!(out.account(), Account::Out);
    assert_conforms(&out, &Limits::default());

    let source = signed_in(&dir, fake);
    assert_eq!(source.account(), Account::In("alice@localhost:4533".into()));
    assert_conforms(&source, &Limits::default());
}

#[test]
fn sign_in_checks_ping_persists_and_sign_out_clears() {
    let dir = scratch("signin");
    let bad = Arc::new(FakeServer {
        reject_auth: true,
        calls: Mutex::new(Vec::new()),
    });
    let source = Subsonic::with_transport(&dir, bad);
    assert_eq!(source.sign_in_fields().len(), 3);
    assert!(source.sign_in_fields()[2].secret);
    let err = source
        .sign_in_with(&[
            ("server".into(), "music.example".into()),
            ("user".into(), "alice".into()),
            ("password".into(), "wrong".into()),
        ])
        .unwrap_err();
    assert!(err.contains("Wrong username or password"), "{err}");
    assert_eq!(source.account(), Account::Out);

    let ok = FakeServer::new();
    let source = signed_in(&dir, ok.clone());
    assert_eq!(source.account(), Account::In("alice@localhost:4533".into()));
    // reopening from disk keeps the signed-in account
    let reopened = Subsonic::with_transport(&dir, ok);
    assert_eq!(
        reopened.account(),
        Account::In("alice@localhost:4533".into())
    );
    reopened.sign_out().unwrap();
    assert_eq!(reopened.account(), Account::Out);
    // last server and user remain prefilled, password never is
    let fields = reopened.sign_in_fields();
    assert_eq!(fields[0].value, "http://localhost:4533");
    assert_eq!(fields[1].value, "alice");
    assert!(fields[2].value.is_empty());
}

#[test]
fn stream_addresses_follow_quality_setting_and_time_offset() {
    let dir = scratch("stream");
    let source = signed_in(&dir, FakeServer::new());
    // populate suffix cache
    let tracks = source.ask(&Question::Tracks(String::new()), 0).unwrap();
    assert_eq!(tracks.tracks.len(), 2);
    assert_eq!(tracks.tracks[0].artist, "Alpha feat. Beta");

    // auto: no format or maxBitRate, not pre-sought
    let Sound::Stream(auto) = source.sound("t:s1", 30_000).unwrap() else {
        panic!("expected stream address");
    };
    assert!(auto.url.contains("/rest/stream?"));
    assert!(auto.url.contains("&id=s1"));
    assert!(!auto.url.contains("maxBitRate="));
    assert!(!auto.url.contains("timeOffset="));
    assert_eq!(auto.extension, "flac");
    assert!(!auto.sought);

    // original: format=raw
    source.set("quality", "original").unwrap();
    let Sound::Stream(orig) = source.sound("t:s1", 30_000).unwrap() else {
        panic!("expected stream address");
    };
    assert!(orig.url.contains("format=raw"));
    assert!(!orig.sought);

    // transcoded: format=mp3&maxBitRate=192 and timeOffset when seeking
    source.set("quality", "192").unwrap();
    let Sound::Stream(trans) = source.sound("t:s1", 45_600).unwrap() else {
        panic!("expected stream address");
    };
    assert!(trans.url.contains("format=mp3"));
    assert!(trans.url.contains("maxBitRate=192"));
    assert!(trans.url.contains("timeOffset=46"));
    assert_eq!(trans.extension, "mp3");
    assert!(trans.sought);

    // settings list shows Server + Quality
    let settings = source.settings().unwrap();
    assert_eq!(settings[0].id, "server");
    assert_eq!(settings[0].value, Value::Text("localhost:4533".into()));
    assert_eq!(settings[1].id, "quality");
    assert_eq!(settings[1].value.spelled(), "192");
}

#[test]
fn folders_search_and_pictures_use_prefixed_ids() {
    let dir = scratch("browse");
    let fake = FakeServer::new();
    let source = signed_in(&dir, fake.clone());

    let folders = source.ask(&Question::Folders, 0).unwrap();
    assert_eq!(folders.groups.len(), 1);
    assert_eq!(folders.groups[0].id, "f:Alpha/First Light");
    assert_eq!(folders.groups[0].kind, Kind::Folder);
    assert_eq!(folders.groups[0].detail, "2");
    let in_folder = source
        .ask(&Question::Tracks(folders.groups[0].id.clone()), 0)
        .unwrap();
    assert_eq!(in_folder.tracks.len(), 2);

    let search = source.ask(&Question::Search("Dawn".into()), 0).unwrap();
    assert_eq!(search.tracks.len(), 2);
    assert!(search.groups.iter().any(|g| g.kind == Kind::Album));
    assert!(search.groups.iter().any(|g| g.kind == Kind::Artist));

    let bytes = source.picture("a:al1").unwrap();
    assert_eq!(&bytes[..4], b"\x89PNG");
    let calls = fake.calls.lock().unwrap();
    assert!(calls
        .iter()
        .any(|u| u.contains("getCoverArt") && u.contains("id=ca-al1")));
}

#[test]
fn track_detail_artwork_and_rating_favorite_updates() {
    let dir = scratch("detail");
    let fake = FakeServer::new();
    let source = signed_in(&dir, fake.clone());

    let detail = source.track_detail("t:s1").unwrap();
    assert_eq!(detail.track.title, "Dawn");
    assert_eq!(detail.tags.get("bpm").map(String::as_str), Some("112"));
    assert_eq!(detail.technical.sample_rate, 44_100);
    assert_eq!(detail.technical.bit_depth, 16);
    assert_eq!(detail.technical.bitrate_kbps, 1088);
    assert_eq!(detail.technical.replay_gain_track, "-6.20 dB");
    assert_eq!(detail.stats.play_count, 7);
    assert_eq!(detail.stats.rating, 80);
    assert!(detail.capabilities.can_rate);
    assert!(detail.capabilities.can_favorite);

    let lyrics = detail.lyrics.expect("synced lyrics from getLyricsBySongId");
    assert_eq!(lyrics.synced.len(), 2);
    assert_eq!(lyrics.synced[0].time_ms, 1200);
    assert_eq!(lyrics.synced[0].text, "First line");

    assert!(!detail.artworks.is_empty());
    let art = source.artwork("t:s1", &detail.artworks[0].id).unwrap();
    assert_eq!(art.mime, "image/png");
    assert_eq!(&art.bytes[..4], b"\x89PNG");

    let edit = alpaca_sources::TrackEdit {
        rating: Some(100),
        favorite: Some(true),
        ..alpaca_sources::TrackEdit::default()
    };
    let _updated = source.update_track("t:s1", &edit).unwrap();
    let calls = fake.calls.lock().unwrap();
    assert!(calls
        .iter()
        .any(|u| u.contains("setRating") && u.contains("rating=5")));
    assert!(calls
        .iter()
        .any(|u| u.contains("/rest/star?") && u.contains("id=s1")));
}

#[test]
#[ignore = "requires a live Subsonic server via SUBSONIC_LIVE_URL, SUBSONIC_LIVE_USER, SUBSONIC_LIVE_PASS"]
fn live_server_conforms_and_serves_covers_and_streams() {
    let url = std::env::var("SUBSONIC_LIVE_URL").expect("SUBSONIC_LIVE_URL");
    let user = std::env::var("SUBSONIC_LIVE_USER").expect("SUBSONIC_LIVE_USER");
    let pass = std::env::var("SUBSONIC_LIVE_PASS").expect("SUBSONIC_LIVE_PASS");
    let dir = scratch("live");
    let source = Subsonic::new(&dir);
    source
        .sign_in_with(&[
            ("server".into(), url),
            ("user".into(), user),
            ("password".into(), pass),
        ])
        .unwrap();
    assert_conforms(&source, &Limits::default());
    let tracks = source.ask(&Question::Tracks(String::new()), 0).unwrap();
    assert_eq!(tracks.tracks.len(), 3);
    let cover = source.picture(&tracks.tracks[0].id).unwrap();
    assert!(!cover.is_empty());
    let playlists = source.ask(&Question::Playlists, 0).unwrap();
    assert_eq!(playlists.groups.len(), 1);
    let folders = source.ask(&Question::Folders, 0).unwrap();
    assert_eq!(folders.groups.len(), 1);
    let genres = source.ask(&Question::Genres, 0).unwrap();
    assert!(!genres.groups.is_empty());
}
