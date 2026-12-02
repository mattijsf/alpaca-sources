// SPDX-License-Identifier: GPL-3.0-or-later

//! The checks pass a source that keeps the contract, and name what a source that breaks it
//! got wrong.

use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicU32, Ordering};

use alpaca_sources::{Account, Answer, Group, Kind, MusicSource, Question, Track};
use alpaca_sources_conformance::{assert_conforms, check, Check, Limits};

/// What a test source gets wrong, if anything.
#[derive(Default, Clone, Copy)]
struct Wrong {
    endless: bool,
    other_track: bool,
    restless_stamp: bool,
    half_frames: bool,
    sound_from_start: bool,
    signed_out_lists: bool,
    unknown_with_tracks: bool,
}

/// A small source of two tracks of two seconds, an album and an artist, kept in memory.
struct Shop {
    wrong: Wrong,
    signed_in: bool,
    asked: AtomicU32,
}

impl Shop {
    fn new(wrong: Wrong) -> Shop {
        Shop {
            wrong,
            signed_in: true,
            asked: AtomicU32::new(0),
        }
    }

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: format!("Tone {id}"),
            length_ms: 2000,
            ..Track::default()
        }
    }
}

impl MusicSource for Shop {
    fn id(&self) -> &'static str {
        "shop"
    }

    fn name(&self) -> &'static str {
        "Shop"
    }

    fn account(&self) -> Account {
        if self.signed_in {
            Account::In("A Listener".into())
        } else {
            Account::Out
        }
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        let count = self.asked.fetch_add(1, Ordering::Relaxed);
        if !self.signed_in && !self.wrong.signed_out_lists {
            return Ok(Answer::default());
        }
        let group = |id: &str, kind| Group {
            id: id.into(),
            name: id.into(),
            kind,
            ..Group::default()
        };
        Ok(match question {
            Question::Tracks(id) if id.is_empty() => Answer {
                tracks: vec![Shop::track(if page == 0 { "a" } else { "b" })],
                more: page == 0 || self.wrong.endless,
                ..Answer::default()
            },
            Question::Tracks(_) => Answer {
                tracks: vec![Shop::track("a"), Shop::track("b")],
                ..Answer::default()
            },
            Question::Albums(_) => Answer {
                groups: vec![group("album", Kind::Album)],
                ..Answer::default()
            },
            Question::Artists => Answer {
                groups: vec![group("artist", Kind::Artist)],
                ..Answer::default()
            },
            Question::Track(id) => Answer {
                tracks: vec![Shop::track(if self.wrong.other_track { "z" } else { id })],
                ..Answer::default()
            },
            Question::Stamp => Answer {
                stamp: if self.wrong.restless_stamp {
                    count.to_string()
                } else {
                    "same".into()
                },
                ..Answer::default()
            },
            Question::Genres if self.wrong.unknown_with_tracks => Answer {
                tracks: vec![Shop::track("a")],
                ..Answer::unknown()
            },
            Question::Folders | Question::Genres => Answer::unknown(),
            _ => Answer::default(),
        })
    }

    fn audio(&self, _track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let from = if self.wrong.sound_from_start {
            0
        } else {
            from_ms
        };
        let frames = (2000 - from).max(0) as usize * 441 / 10;
        let mut bytes = vec![0u8; frames * 4];
        if self.wrong.half_frames {
            bytes.push(0);
        }
        Ok(Box::new(Cursor::new(bytes)))
    }
}

fn failed(wrong: Wrong) -> Vec<Check> {
    let limits = Limits {
        pages: 20,
        ..Limits::default()
    };
    let mut checks: Vec<Check> = check(&Shop::new(wrong), &limits)
        .into_iter()
        .map(|failure| failure.check)
        .collect();
    checks.dedup();
    checks
}

#[test]
fn a_source_that_keeps_the_contract_passes() {
    assert_conforms(&Shop::new(Wrong::default()), &Limits::default());
}

#[test]
fn each_broken_rule_is_named() {
    let endless = Wrong {
        endless: true,
        ..Wrong::default()
    };
    assert_eq!(failed(endless), [Check::PagesEnd]);
    let other = Wrong {
        other_track: true,
        ..Wrong::default()
    };
    assert_eq!(failed(other), [Check::IdsAskedBack]);
    let restless = Wrong {
        restless_stamp: true,
        ..Wrong::default()
    };
    assert_eq!(failed(restless), [Check::StampStable]);
    let half = Wrong {
        half_frames: true,
        ..Wrong::default()
    };
    assert_eq!(failed(half), [Check::Sound]);
    let from_start = Wrong {
        sound_from_start: true,
        ..Wrong::default()
    };
    assert_eq!(failed(from_start), [Check::Sound]);
    let unknown = Wrong {
        unknown_with_tracks: true,
        ..Wrong::default()
    };
    assert_eq!(failed(unknown), [Check::Unknown]);
}

#[test]
fn a_signed_out_source_must_list_nothing() {
    let mut quiet = Shop::new(Wrong::default());
    quiet.signed_in = false;
    assert_conforms(&quiet, &Limits::default());
    let mut talking = Shop::new(Wrong {
        signed_out_lists: true,
        ..Wrong::default()
    });
    talking.signed_in = false;
    let checks: Vec<Check> = check(&talking, &Limits::default())
        .into_iter()
        .map(|failure| failure.check)
        .collect();
    assert!(!checks.is_empty() && checks.iter().all(|c| *c == Check::SignedOut));
}

/// The example source in `contract/examples/tones`, signed in, passes as a program.
#[cfg(unix)]
#[test]
fn the_example_program_conforms() {
    use alpaca_sources::ProgramSource;
    use std::path::Path;

    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("python3 is not installed: the example is not checked");
        return;
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../contract/examples/tones");
    let kept = std::env::temp_dir()
        .join("alpaca-sources-tests")
        .join("conformance-tones");
    let _ = std::fs::remove_dir_all(&kept);
    std::fs::create_dir_all(&kept).unwrap();
    let source = ProgramSource::open(&example)
        .expect("the example is a source")
        .keeping(&kept);
    // signed out, it lists nothing
    assert_eq!(source.account(), Account::Out);
    assert_conforms(&source, &Limits::default());
    std::fs::write(kept.join("account.txt"), "A Listener\n").unwrap();
    assert_eq!(source.account(), Account::In("A Listener".into()));
    assert_conforms(&source, &Limits::default());
}
