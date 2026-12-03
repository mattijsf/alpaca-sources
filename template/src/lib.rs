// SPDX-License-Identifier: GPL-3.0-or-later

//! Starter template for a third-party Alpaca music source plugin.
//!
//! Copy this folder to start a new source:
//! 1. Rename [`ID`] and [`NAME`] and the package in `Cargo.toml`.
//! 2. Replace the sample catalog in [`TemplateSource`] with calls to your service.
//! 3. Return `Sound::Stream(StreamAddress { .. })` if your service serves HTTP audio files,
//!    or `Sound::Pcm(Box<dyn Read + Send>)` (as shown below) if your source decodes audio itself.
//! 4. Run `cargo test` — the conformance suite verifies your source keeps every contract rule.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use std::io::{Cursor, Read};
use std::sync::RwLock;

use alpaca_sources::{
    Account, Answer, Group, Kind, MusicSource, Question, Setting, Track, Value, SAMPLE_RATE,
};

/// Stable source id used in saved playlists (`source:<id>/...`) and data storage.
/// Change this once when creating your source, and never change it after release.
pub const ID: &str = "template";
/// Display name shown in Alpaca's Preferences and Media Library.
pub const NAME: &str = "Example Source";

const TRACK_SECONDS: i32 = 2;

/// Sample catalog entries: `(id, title, frequency_hz)`.
const SAMPLE_TRACKS: [(&str, &str, f32); 3] = [
    ("t:1", "First Signal", 261.63),
    ("t:2", "Second Signal", 329.63),
    ("t:3", "Third Signal", 392.00),
];

/// A minimal 1×1 PNG used as sample cover art.
const SAMPLE_COVER_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x28, 0x68, 0xC8, 0x00,
    0x00, 0x01, 0x43, 0x00, 0xB8, 0xAD, 0x5A, 0x8F, 0xF5, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// A starter [`MusicSource`] implementation.
///
/// Replace the in-memory fields with your service client, credential storage, and API calls.
pub struct TemplateSource {
    quality: RwLock<String>,
}

impl Default for TemplateSource {
    fn default() -> Self {
        TemplateSource::new()
    }
}

impl TemplateSource {
    /// Creates a new instance of the template source.
    pub fn new() -> Self {
        TemplateSource {
            quality: RwLock::new("auto".into()),
        }
    }

    fn all_tracks() -> Vec<Track> {
        SAMPLE_TRACKS
            .iter()
            .enumerate()
            .map(|(idx, (id, title, _))| Track {
                id: (*id).into(),
                title: (*title).into(),
                artist: "Example Artist".into(),
                album: "Example Album".into(),
                length_ms: TRACK_SECONDS * 1000,
                number: idx as i32 + 1,
                disc: 1,
                year: 2026,
                genre: "Electronic".into(),
                album_artist: "Example Artist".into(),
            })
            .collect()
    }
}

impl MusicSource for TemplateSource {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        NAME
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        if page > 0 {
            return Ok(Answer::default());
        }
        match question {
            Question::Tracks(of) if of.is_empty() => Ok(Answer {
                tracks: Self::all_tracks(),
                ..Answer::default()
            }),
            Question::Tracks(of)
                if matches!(of.as_str(), "a:1" | "r:1" | "p:1" | "f:1" | "g:1") =>
            {
                Ok(Answer {
                    tracks: Self::all_tracks(),
                    ..Answer::default()
                })
            }
            Question::Tracks(_) => Ok(Answer::default()),
            Question::Albums(of) if of.is_empty() || of == "r:1" => Ok(Answer {
                groups: vec![Group {
                    id: "a:1".into(),
                    name: "Example Album".into(),
                    detail: "Example Artist".into(),
                    kind: Kind::Album,
                }],
                ..Answer::default()
            }),
            Question::Albums(_) => Ok(Answer::default()),
            Question::Artists => Ok(Answer {
                groups: vec![Group {
                    id: "r:1".into(),
                    name: "Example Artist".into(),
                    detail: "1 album".into(),
                    kind: Kind::Artist,
                }],
                ..Answer::default()
            }),
            Question::Playlists => Ok(Answer {
                groups: vec![Group {
                    id: "p:1".into(),
                    name: "Example Playlist".into(),
                    detail: "3 tracks".into(),
                    kind: Kind::Playlist,
                }],
                ..Answer::default()
            }),
            Question::Folders => Ok(Answer {
                groups: vec![Group {
                    id: "f:1".into(),
                    name: "Example Artist / Example Album".into(),
                    detail: "3 tracks".into(),
                    kind: Kind::Folder,
                }],
                ..Answer::default()
            }),
            Question::Genres => Ok(Answer {
                groups: vec![Group {
                    id: "g:1".into(),
                    name: "Electronic".into(),
                    detail: "3".into(),
                    kind: Kind::Genre,
                }],
                ..Answer::default()
            }),
            Question::Search(words) => {
                let needle = words.trim().to_ascii_lowercase();
                if needle.is_empty() {
                    return Ok(Answer::default());
                }
                let tracks = Self::all_tracks()
                    .into_iter()
                    .filter(|t| {
                        t.title.to_ascii_lowercase().contains(&needle)
                            || t.artist.to_ascii_lowercase().contains(&needle)
                            || t.album.to_ascii_lowercase().contains(&needle)
                    })
                    .collect();
                Ok(Answer {
                    tracks,
                    ..Answer::default()
                })
            }
            Question::Track(id) => Ok(Answer {
                tracks: Self::all_tracks()
                    .into_iter()
                    .filter(|t| t.id == *id)
                    .collect(),
                ..Answer::default()
            }),
            Question::Stamp => Ok(Answer {
                stamp: "v1:3".into(),
                ..Answer::default()
            }),
        }
    }

    fn audio(&self, track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let Some(&(_, _, freq)) = SAMPLE_TRACKS.iter().find(|(id, _, _)| *id == track) else {
            return Err(format!("Unknown track: {track}"));
        };
        let total_frames = (SAMPLE_RATE as usize) * (TRACK_SECONDS as usize);
        let start_frame = ((i64::from(from_ms.max(0)) * i64::from(SAMPLE_RATE)) / 1000) as usize;
        let frames = total_frames.saturating_sub(start_frame);
        let mut pcm = Vec::with_capacity(frames * 4);
        let step = 2.0 * std::f32::consts::PI * freq / (SAMPLE_RATE as f32);
        for i in 0..frames {
            let sample = ((start_frame + i) as f32 * step).sin() * 0.25;
            let s16 = (sample * f32::from(i16::MAX)) as i16;
            let bytes = s16.to_le_bytes();
            // Stereo interleaved 16-bit signed little-endian PCM at SAMPLE_RATE (44,100 Hz).
            pcm.extend_from_slice(&bytes);
            pcm.extend_from_slice(&bytes);
        }
        Ok(Box::new(Cursor::new(pcm)))
    }

    fn picture(&self, id: &str) -> Result<Vec<u8>, String> {
        if SAMPLE_TRACKS.iter().any(|(tid, _, _)| *tid == id) || id == "a:1" {
            Ok(SAMPLE_COVER_PNG.to_vec())
        } else {
            Err("No cover image".into())
        }
    }

    fn account(&self) -> Account {
        // Return Account::Out / Account::In(...) and implement sign_in_fields + sign_in_with
        // (for server/user/password forms) or sign_in (for browser / device-code flows).
        Account::None
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        let quality = self
            .quality
            .read()
            .map(|q| q.clone())
            .unwrap_or_else(|_| "auto".into());
        Ok(vec![Setting {
            id: "quality".into(),
            label: "Quality".into(),
            value: Value::Choice {
                value: quality,
                options: vec![
                    ("auto".into(), "Server decides".into()),
                    ("original".into(), "Original".into()),
                    ("192".into(), "192 kbps".into()),
                ],
            },
        }])
    }

    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        if id != "quality" {
            return Err(format!("Unknown setting: {id}"));
        }
        if !matches!(value, "auto" | "original" | "192") {
            return Err(format!("Unknown quality: {value}"));
        }
        let mut guard = self
            .quality
            .write()
            .map_err(|_| "State unavailable".to_string())?;
        *guard = value.to_string();
        Ok(())
    }
}
