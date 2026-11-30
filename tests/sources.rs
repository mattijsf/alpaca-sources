// SPDX-License-Identifier: GPL-3.0-or-later

//! Music sources: what a source's lines say, and a source that is a program.

#[cfg(unix)]
use std::io::Read;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use alpaca_sources::{address, parts, Answer, Group, Track};
// a program is a script here, which only a Unix runs
#[cfg(unix)]
use alpaca_sources::{MusicSource, ProgramSource, Question};

#[cfg(unix)]
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("alpaca-sources-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
/// `seconds` of a quiet tone as a source hands sound over: 16-bit, two channels, 44,100 a
/// second, the low byte first.
fn sound(seconds: f32) -> Vec<u8> {
    let frames = (seconds * 44_100.0) as usize;
    let mut bytes = Vec::with_capacity(frames * 4);
    for i in 0..frames {
        let v = ((i as f32 * 0.05).sin() * 8000.0) as i16;
        bytes.extend(v.to_le_bytes());
        bytes.extend(v.to_le_bytes());
    }
    bytes
}

#[test]
fn a_sources_lines_are_read_into_tracks_and_groups() {
    let answer = Answer::read(
        "track\tt1\tA Song\tAn Artist\tAn Album\t183000\r\n\
         track\tt2\tNo More Known\n\
         track\tt3\tAll Said\tA Guest\tAn Album\t60000\t7\t2\t1999\tJazz\tAn Artist\tand more\n\
         group\tg1\tAn Album\tAn Artist\n\
         something\telse\n\
         track\ttoo-short\n\
         stamp\t2026-11-30 a\n\
         more\n",
    );
    assert_eq!(
        answer.tracks,
        [
            Track {
                id: "t1".into(),
                title: "A Song".into(),
                artist: "An Artist".into(),
                album: "An Album".into(),
                length_ms: 183_000,
                ..Track::default()
            },
            Track {
                id: "t2".into(),
                title: "No More Known".into(),
                ..Track::default()
            },
            // every part there is, and one a later version may add, which is passed over
            Track {
                id: "t3".into(),
                title: "All Said".into(),
                artist: "A Guest".into(),
                album: "An Album".into(),
                length_ms: 60_000,
                number: 7,
                disc: 2,
                year: 1999,
                genre: "Jazz".into(),
                album_artist: "An Artist".into(),
            },
        ]
    );
    assert_eq!(
        answer.groups,
        [Group {
            id: "g1".into(),
            name: "An Album".into(),
            detail: "An Artist".into(),
        }]
    );
    assert!(answer.more);
    assert_eq!(answer.stamp, "2026-11-30 a");
    assert_eq!(alpaca_sources::Question::Stamp.words(), ("stamp", ""));
    // a track's place in the playlist names its source and itself
    let place = address("fake", "albums/1/track 2");
    assert_eq!(place, Path::new("source:fake/albums/1/track 2"));
    assert_eq!(
        parts(&place),
        Some(("fake".into(), "albums/1/track 2".into()))
    );
    assert_eq!(parts(Path::new("/music/a.mp3")), None);
    assert_eq!(parts(Path::new("https://radio.example/stream")), None);
}

/// A source as a program: a shell script that answers from files beside it.
#[cfg(unix)]
fn program(folder: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = folder.join("tones");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("source.txt"), "name\tTest Tones\nrun\tsource.sh\n").unwrap();
    std::fs::write(
        dir.join("tracks-0.txt"),
        "track\tlow\tLow Tone\tThe Tester\tTones\t500\nmore\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("tracks-1.txt"),
        "track\thigh\tHigh Tone\tThe Tester\tTones\t500\n",
    )
    .unwrap();
    std::fs::write(dir.join("stamp-0.txt"), "stamp\tseven\n").unwrap();
    std::fs::write(dir.join("sound.pcm"), sound(0.5)).unwrap();
    let script = "#!/bin/sh\n\
        case \"$1\" in\n\
        describe) printf 'api\\t1\\nname\\tTest Tones\\n' ;;\n\
        ask) cat \"$2-$4.txt\" 2>/dev/null || true ;;\n\
        audio) [ \"$2\" = low ] || [ \"$2\" = high ] || exit 1; cat sound.pcm ;;\n\
        picture) [ \"$2\" = low ] && printf 'a picture' ;;\n\
        esac\n";
    let file = dir.join("source.sh");
    std::fs::write(&file, script).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn a_program_is_a_source() {
    let folder = scratch("program");
    let dir = program(&folder);
    let source = ProgramSource::open(&dir).expect("a folder with source.txt is a source");
    assert_eq!((source.id(), source.name()), ("tones", "Test Tones"));
    let first = source.ask(&Question::Tracks(String::new()), 0).unwrap();
    assert_eq!(first.tracks.len(), 1);
    assert_eq!(first.tracks[0].title, "Low Tone");
    assert!(first.more);
    let second = source.ask(&Question::Tracks(String::new()), 1).unwrap();
    assert!(!second.more && second.tracks[0].id == "high");
    // nothing there is an empty page
    assert_eq!(source.ask(&Question::Albums, 0).unwrap(), Answer::default());
    // its stamp, and a track's picture as the program writes it; none is said so
    assert_eq!(source.ask(&Question::Stamp, 0).unwrap().stamp, "seven");
    assert_eq!(source.picture("low").unwrap(), b"a picture");
    assert!(source.picture("high").is_err());
    // the sound is what the program writes
    let mut heard = Vec::new();
    source
        .audio("low", 0)
        .unwrap()
        .read_to_end(&mut heard)
        .unwrap();
    assert_eq!(heard, sound(0.5));
    // a folder without the file is no source, nor one that says no way to run it
    assert!(ProgramSource::open(&folder).is_none());
    std::fs::write(dir.join("source.txt"), "name\tNo Program\n").unwrap();
    assert!(ProgramSource::open(&dir).is_none());
}
