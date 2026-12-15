// SPDX-License-Identifier: GPL-3.0-or-later

//! A plugin made for the tests: three tones of two seconds on an album by one artist, in a
//! playlist and a genre, with a picture, a stamp, a setting and a pretend account. Some
//! searches do what a test needs of a plugin that misbehaves:
//!
//! - `exit`: says why on its standard error and stops.
//! - `slow`: answers after two seconds.
//! - `pid`: answers a group named by the program's process id.
//! - `huge`: answers more than a frame may hold.
//! - `panic`: panics while answering.
//!
//! `--api <version>` makes it say another version of the contract.

use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alpaca_sources::{
    Account, Answer, Group, Kind, MusicSource, Question, Setting, Step, Track, Value, SAMPLE_RATE,
};

const SECONDS: i32 = 2;
const TONES: [(&str, &str, f32); 3] = [
    ("low", "Low Tone", 220.0),
    ("mid", "Middle Tone", 440.0),
    ("high", "High Tone", 880.0),
];

struct Tones {
    signed_in: Mutex<bool>,
    soft: AtomicBool,
}

fn track(index: usize) -> Track {
    let (id, title, _) = TONES[index];
    Track {
        id: id.into(),
        title: title.into(),
        artist: "The Tester".into(),
        album: "Test Tones".into(),
        length_ms: SECONDS * 1000,
        number: index as i32 + 1,
        disc: 1,
        year: 2026,
        genre: "Tests".into(),
        album_artist: String::new(),
        rating: 0,
    }
}

fn group(id: &str, name: &str, kind: Kind) -> Group {
    Group {
        id: id.into(),
        name: name.into(),
        detail: String::new(),
        kind,
    }
}

fn tracks() -> Vec<Track> {
    (0..TONES.len()).map(track).collect()
}

/// The sound of a tone from `from_ms`: 16-bit, two channels, the low byte first.
fn sound(hz: f32, from_ms: i32, loud: f32) -> Vec<u8> {
    let rate = SAMPLE_RATE as i64;
    let first = i64::from(from_ms.max(0)) * rate / 1000;
    let mut bytes = Vec::new();
    for i in first..i64::from(SECONDS) * rate {
        let wave = (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin();
        let v = (wave * loud) as i16;
        bytes.extend(v.to_le_bytes());
        bytes.extend(v.to_le_bytes());
    }
    bytes
}

impl MusicSource for Tones {
    fn id(&self) -> &'static str {
        "test-plugin"
    }

    fn name(&self) -> &'static str {
        "Test Plugin"
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        if !*self.signed_in.lock().unwrap() || page > 0 {
            return Ok(Answer::default());
        }
        let answer = |tracks: Vec<Track>, groups: Vec<Group>| Answer {
            tracks,
            groups,
            ..Answer::default()
        };
        Ok(match question {
            Question::Tracks(_) => answer(tracks(), Vec::new()),
            Question::Albums(_) => {
                answer(Vec::new(), vec![group("album", "Test Tones", Kind::Album)])
            }
            Question::Artists => answer(
                Vec::new(),
                vec![group("tester", "The Tester", Kind::Artist)],
            ),
            Question::Playlists => {
                answer(Vec::new(), vec![group("list", "All Tones", Kind::Playlist)])
            }
            Question::Genres => answer(Vec::new(), vec![group("tests", "Tests", Kind::Genre)]),
            Question::Folders => Answer::unknown(),
            Question::Track(id) => {
                let found = tracks().into_iter().filter(|t| &t.id == id).collect();
                answer(found, Vec::new())
            }
            Question::Stamp => Answer {
                stamp: "one".into(),
                ..Answer::default()
            },
            Question::Search(words) => match words.as_str() {
                "exit" => {
                    eprintln!("asked to stop");
                    std::process::exit(3);
                }
                "slow" => {
                    std::thread::sleep(Duration::from_secs(2));
                    answer(Vec::new(), Vec::new())
                }
                "huge" => {
                    // larger than a frame may be
                    let title = "x".repeat(alpaca_sources::wire::LARGEST + 1);
                    let huge = Track {
                        id: "huge".into(),
                        title,
                        ..Track::default()
                    };
                    answer(vec![huge], Vec::new())
                }
                "panic" => panic!("asked to panic"),
                "pid" => {
                    let pid = std::process::id().to_string();
                    answer(Vec::new(), vec![group(&pid, &pid, Kind::Album)])
                }
                words => {
                    let found = tracks()
                        .into_iter()
                        .filter(|t| t.title.to_lowercase().contains(words));
                    answer(found.collect(), Vec::new())
                }
            },
        })
    }

    fn audio(&self, track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let (_, _, hz) = TONES
            .iter()
            .find(|(id, _, _)| *id == track)
            .ok_or_else(|| format!("no track {track}"))?;
        let loud = if self.soft.load(Ordering::Relaxed) {
            2000.0
        } else {
            6000.0
        };
        Ok(Box::new(Cursor::new(sound(*hz, from_ms, loud))))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        match track {
            "low" | "album" => Ok(b"\x89PNG a picture".to_vec()),
            _ => Err(format!("no picture of {track}")),
        }
    }

    fn account(&self) -> Account {
        if *self.signed_in.lock().unwrap() {
            Account::In("A Listener".into())
        } else {
            Account::Out
        }
    }

    fn sign_in(&self, stop: &AtomicBool, told: &mut dyn FnMut(Step)) -> Result<(), String> {
        told(Step::Open("https://shop.example/in".into()));
        told(Step::Say("Type 1234 there".into()));
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            if stop.load(Ordering::Relaxed) {
                return Err("the sign-in was stopped".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        *self.signed_in.lock().unwrap() = true;
        Ok(())
    }

    fn sign_out(&self) -> Result<(), String> {
        *self.signed_in.lock().unwrap() = false;
        Ok(())
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        Ok(vec![Setting {
            id: "soft".into(),
            label: "Play softly".into(),
            value: Value::Toggle(self.soft.load(Ordering::Relaxed)),
        }])
    }

    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        match (id, value) {
            ("soft", "1" | "0") => {
                self.soft.store(value == "1", Ordering::Relaxed);
                Ok(())
            }
            _ => Err(format!("no setting {id} of {value}")),
        }
    }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--api") {
        // a plugin of another version says so and answers nothing else
        let version = args.get(at + 1).cloned().unwrap_or_default();
        return serve_version(&version);
    }
    let tones = Tones {
        signed_in: Mutex::new(true),
        soft: AtomicBool::new(false),
    };
    alpaca_sources::plugin::serve(Arc::new(tones))
}

/// Answers `describe` with `version`, and every other request as failed.
fn serve_version(version: &str) -> std::io::Result<()> {
    use alpaca_sources::wire::{self, Reply};
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout());
    while let Some((number, verb, _)) = wire::read(&mut input)? {
        let reply = if verb == 1 {
            Reply::Done(format!("api\t{version}\nname\tOld Plugin\n").into_bytes())
        } else {
            Reply::Failed("not asked".into())
        };
        wire::write(&mut output, number, reply.verb(), &reply.payload())?;
    }
    Ok(())
}
