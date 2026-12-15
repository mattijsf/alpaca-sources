// SPDX-License-Identifier: GPL-3.0-or-later

//! Music sources: what a source's lines say, and a source that is a program.

#[cfg(unix)]
use std::io::Read;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use alpaca_sources::{address, is_web, parts, Account, Answer, Group, Kind, Step, Track};
// a program is a script here, which only a Unix runs
#[cfg(unix)]
use alpaca_sources::{MusicSource, ProgramSource, Question};

/// The folder `name` of the test that asks, empty: the same folder at every run, so the
/// tests leave one behind for each use and not one for each run.
#[cfg(unix)]
fn scratch(name: &str) -> PathBuf {
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("unnamed").replace("::", "-");
    let folder = std::env::temp_dir()
        .join("alpaca-sources-tests")
        .join(format!("{test}-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("a folder for the test to write in");
    folder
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
         track\tt3\tAll Said\tA Guest\tAn Album\t60000\t7\t2\t1999\tJazz\tAn Artist\t80\tand more\n\
         group\tg1\tAn Album\tAn Artist\n\
         group\tg2\tAn Artist\t\tartist\tand more\n\
         group\tg3\tA Thing\t\tof a kind not known\n\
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
                rating: 80,
            },
        ]
    );
    assert_eq!(
        answer.groups,
        [
            Group {
                id: "g1".into(),
                name: "An Album".into(),
                detail: "An Artist".into(),
                kind: Kind::Unsaid,
            },
            Group {
                id: "g2".into(),
                name: "An Artist".into(),
                detail: String::new(),
                kind: Kind::Artist,
            },
            Group {
                id: "g3".into(),
                name: "A Thing".into(),
                detail: String::new(),
                kind: Kind::Unsaid,
            },
        ]
    );
    assert_eq!(
        ["album", "playlist", "Album", ""].map(Kind::of),
        [Kind::Album, Kind::Playlist, Kind::Unsaid, Kind::Unsaid]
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
        ask) if [ \"$2\" = playlists ]; then echo 'first this' >&2; echo ' the shop is closed ' >&2; exit 3; fi\n\
        cat \"$2-$4.txt\" 2>/dev/null || true ;;\n\
        audio) [ \"$2\" = low ] || [ \"$2\" = high ] || exit 1; cat sound.pcm ;;\n\
        picture) if [ \"$2\" = slow ]; then printf 'a slow picture'; exec 1>&-; sleep 30; fi\n\
        [ \"$2\" = low ] && printf 'a picture' ;;\n\
        account) who=\"$ALPACA_SOURCE_DATA/who\"\n\
        case \"$2\" in\n\
        '') if [ -f \"$who\" ]; then printf 'account\\tin\\t%s\\n' \"$(cat \"$who\")\"; else printf 'account\\tout\\n'; fi ;;\n\
        in) printf 'open\\thttps://shop.example/in\\nopen\\tfile:///etc/passwd\\nsay\\tType 1234 there\\n'\n\
        while [ -f talks ]; do printf 'say\\tStill waiting\\n'; sleep 0.01; done\n\
        while [ ! -f answer ]; do sleep 0.02; done\n\
        if [ \"$(cat answer)\" = no ]; then echo 'the shop said no' >&2; exit 1; fi\n\
        printf 'A Listener' > \"$who\" ;;\n\
        out) rm -f \"$who\" ;;\n\
        esac ;;\n\
        *) exit 2 ;;\n\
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
    assert_eq!(
        source.ask(&Question::Albums(String::new()), 0).unwrap(),
        Answer::default()
    );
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

#[cfg(unix)]
#[test]
fn a_program_of_another_major_version_is_not_offered() {
    let folder = scratch("versions");
    let dir = program(&folder);
    let said = |api: &str| {
        let text = format!("name\tTest Tones\n{api}run\tsource.sh\n");
        std::fs::write(dir.join("source.txt"), text).unwrap();
        ProgramSource::open(&dir).is_some()
    };
    // none said is 1.0; a later minor version is asked as well
    assert!(said(""));
    assert!(said("api\t1\n"));
    assert!(said("api\t1.7\n"));
    assert!(!said("api\t2.0\n"));
    assert!(!said("api\t0.9\n"));
    assert!(!said("api\tnew\n"));
}

#[test]
fn a_sources_lines_say_who_is_signed_in_and_how_to_sign_in() {
    assert_eq!(Account::read("account\tout\r\n"), Account::Out);
    assert_eq!(
        Account::read("something\naccount\tin\tA Listener\n"),
        Account::In("A Listener".into())
    );
    assert_eq!(Account::read("account\tin\n"), Account::In(String::new()));
    // a source that says nothing of an account has none
    assert_eq!(Account::read("track\tt1\tA Song\n"), Account::None);
    assert_eq!(Account::read("account\tperhaps\n"), Account::None);
    assert_eq!(
        Step::read("open\thttps://shop.example/in?code=12\r"),
        Some(Step::Open("https://shop.example/in?code=12".into()))
    );
    assert_eq!(
        Step::read("say\tType 1234 there"),
        Some(Step::Say("Type 1234 there".into()))
    );
    // only a page on the web is opened, and other lines are passed over
    for line in [
        "open\tfile:///etc/passwd",
        "open\tsomething://else",
        "open\thttps://",
        "open\thttps://shop.example/a b",
        "open",
        "say\t",
        "track\tt1\tA Song",
    ] {
        assert_eq!(Step::read(line), None, "{line}");
    }
    assert!(is_web("http://127.0.0.1:5588/login"));
    assert!(!is_web("HTTPS://shop.example") && !is_web("https://shop.example\n"));
}

#[cfg(unix)]
#[test]
fn a_program_says_who_is_signed_in_and_signs_the_listener_in_and_out() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = scratch("account");
    let dir = program(&folder);
    let kept = folder.join("Source Data").join("tones");
    let source = ProgramSource::open(&dir).unwrap().keeping(&kept);
    // the folder that is its to keep things in is made for it, for the listener alone
    assert_eq!(source.account(), Account::Out);
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    // a sign-in the shop refuses says why in the program's last words
    let never = AtomicBool::new(false);
    std::fs::write(dir.join("answer"), "no").unwrap();
    let mut steps = Vec::new();
    let refused = source.sign_in(&never, &mut |step| steps.push(step));
    assert_eq!(refused, Err("Test Tones: the shop said no".into()));
    // what it said on the way: the page that is not on the web was passed over
    assert_eq!(
        steps,
        [
            Step::Open("https://shop.example/in".into()),
            Step::Say("Type 1234 there".into()),
        ]
    );
    assert_eq!(source.account(), Account::Out);
    // one the listener gives up is stopped, and nobody is signed in
    std::fs::remove_file(dir.join("answer")).unwrap();
    let stop = AtomicBool::new(false);
    let stopped = source.sign_in(&stop, &mut |step| {
        if matches!(step, Step::Say(_)) {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(stopped, Err("Test Tones: the sign-in was stopped".into()));
    assert_eq!(source.account(), Account::Out);
    // and so is one that goes on talking
    std::fs::write(dir.join("talks"), "").unwrap();
    stop.store(false, Ordering::Relaxed);
    let mut heard = 0;
    let stopped = source.sign_in(&stop, &mut |_| {
        heard += 1;
        stop.store(heard > 5, Ordering::Relaxed);
    });
    assert_eq!(stopped, Err("Test Tones: the sign-in was stopped".into()));
    std::fs::remove_file(dir.join("talks")).unwrap();
    // one that works
    std::fs::write(dir.join("answer"), "yes").unwrap();
    assert_eq!(source.sign_in(&never, &mut |_| {}), Ok(()));
    assert_eq!(source.account(), Account::In("A Listener".into()));
    // the program's folder replaced by a newer copy: still signed in
    std::fs::remove_dir_all(&dir).unwrap();
    let dir = program(&folder);
    let source = ProgramSource::open(&dir).unwrap().keeping(&kept);
    assert_eq!(source.account(), Account::In("A Listener".into()));
    assert_eq!(source.sign_out(), Ok(()));
    assert_eq!(source.account(), Account::Out);
}

#[cfg(unix)]
#[test]
fn a_program_that_fails_says_why_in_its_last_words() {
    let folder = scratch("why");
    let dir = program(&folder);
    let source = ProgramSource::open(&dir).unwrap();
    assert_eq!(
        source.ask(&Question::Playlists, 0),
        Err("Test Tones: the shop is closed".into())
    );
    // one that says nothing is named
    assert_eq!(
        source.picture("high"),
        Err("Test Tones has no picture of high".into())
    );
    let mut heard = Vec::new();
    let failed = source.audio("gone", 0).unwrap().read_to_end(&mut heard);
    assert_eq!(
        failed.unwrap_err().to_string(),
        "Test Tones could not play this"
    );
    assert!(heard.is_empty());
    // a program that wrote all it had and stays on is not waited for
    let asked = std::time::Instant::now();
    assert_eq!(source.picture("slow").unwrap(), b"a slow picture");
    assert!(asked.elapsed() < std::time::Duration::from_secs(10));
    // a program with no accounts does not know the verb, and is one with none
    std::fs::write(dir.join("source.sh"), "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(source.account(), Account::None);
    assert!(source
        .sign_in(&std::sync::atomic::AtomicBool::new(false), &mut |_| {})
        .is_err());
    // nor the one for settings: it has none, and nothing can be set
    assert_eq!(source.settings(), Err("Test Tones has no settings".into()));
    assert_eq!(
        source.set("wave", "square"),
        Err("Test Tones could not set that".into())
    );
}

/// What the page at `address` on this computer answers: the test is the browser.
#[cfg(unix)]
fn fetched(address: &str) -> String {
    use std::io::Write;
    let rest = address.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut page = std::net::TcpStream::connect(host).unwrap();
    write!(page, "GET /{path} HTTP/1.0\r\n\r\n").unwrap();
    let mut answer = String::new();
    page.read_to_string(&mut answer).unwrap();
    answer
}

#[cfg(unix)]
#[test]
fn the_example_source_signs_the_listener_in_on_a_page_it_serves() {
    use std::sync::atomic::AtomicBool;
    let python = std::process::Command::new("python3")
        .arg("--version")
        .output();
    if !python.is_ok_and(|ran| ran.status.success()) {
        eprintln!("skipped: the example source needs python3");
        return;
    }
    let folder = scratch("example");
    let dir = folder.join("Sources").join("tones");
    std::fs::create_dir_all(&dir).unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tones");
    for file in ["source.txt", "tones.py"] {
        std::fs::copy(example.join(file), dir.join(file)).unwrap();
    }
    let kept = folder.join("Source Data").join("tones");
    let source = ProgramSource::open(&dir).unwrap().keeping(&kept);
    // nobody is signed in: it lists and plays nothing, and says why
    assert_eq!(source.account(), Account::Out);
    let all = Question::Tracks(String::new());
    assert_eq!(source.ask(&all, 0), Err("Tones: sign in first".into()));
    let mut heard = Vec::new();
    let silent = source.audio("a4", 0).unwrap().read_to_end(&mut heard);
    assert_eq!(silent.unwrap_err().to_string(), "Tones: sign in first");
    // the page it asks to have opened is asked for, and told who is listening
    let mut said = Vec::new();
    let done = source.sign_in(&AtomicBool::new(false), &mut |step| {
        if let Step::Open(page) = &step {
            assert!(fetched(page).contains("Sign in to Tones"));
            let answer = fetched(&format!("{page}in?who=A+%3CTester%3E"));
            assert!(answer.contains("Signed in as A &lt;Tester&gt;"), "{answer}");
        }
        said.push(step);
    });
    assert_eq!(done, Ok(()));
    assert!(matches!(said[0], Step::Open(_)) && matches!(said[1], Step::Say(_)));
    assert_eq!(source.account(), Account::In("A <Tester>".into()));
    assert_eq!(source.ask(&all, 0).unwrap().tracks.len(), 3);
    // who is signed in is kept apart from the program, where only the listener reads it
    assert!(kept.join("account.txt").is_file());
    assert!(!dir.join("account.txt").exists());
    // what it has to set: a choice, a switch and a line to read, as they start
    let spelled = |source: &ProgramSource| -> Vec<(String, String)> {
        let settings = source.settings().unwrap().into_iter();
        settings.map(|s| (s.id, s.value.spelled())).collect()
    };
    let pair = |id: &str, value: &str| (id.to_string(), value.to_string());
    let made = pair("made", "20 seconds");
    assert_eq!(
        spelled(&source),
        [pair("wave", "sine"), pair("soft", "0"), made.clone()]
    );
    let quiet = |source: &ProgramSource| {
        let mut heard = Vec::new();
        source
            .audio("a4", 19_000)
            .unwrap()
            .read_to_end(&mut heard)
            .unwrap();
        let samples = heard.chunks_exact(2);
        let loudest = samples.map(|pair| i16::from_le_bytes([pair[0], pair[1]]).abs());
        loudest.max().unwrap()
    };
    assert!(quiet(&source) > 5000);
    // set, they are kept beside who is signed in, and the sound is as they say
    assert_eq!(source.set("wave", "square"), Ok(()));
    assert_eq!(source.set("soft", "1"), Ok(()));
    assert_eq!(
        spelled(&source),
        [pair("wave", "square"), pair("soft", "1"), made]
    );
    assert_eq!(quiet(&source), 1000);
    assert!(kept.join("settings.txt").is_file());
    // what it does not take it says why
    assert_eq!(
        source.set("wave", "triangle"),
        Err("Tones: wave cannot be triangle".into())
    );
    assert_eq!(
        source.set("speed", "2"),
        Err("Tones: there is no setting speed".into())
    );
    assert_eq!(source.sign_out(), Ok(()));
    assert_eq!(source.account(), Account::Out);
    assert!(!kept.join("account.txt").exists());
    // signed out, what was set stays
    assert_eq!(spelled(&source)[0], pair("wave", "square"));
}

#[test]
fn folders_genres_and_unknown_questions_are_read() {
    use alpaca_sources::Question;

    let answer = Answer::read(
        "group\tf1\tMusic/Jazz\t12 tracks\tfolder\n\
         group\tg1\tJazz\t40 tracks\tgenre\n",
    );
    let kinds: Vec<Kind> = answer.groups.iter().map(|g| g.kind).collect();
    assert_eq!(kinds, [Kind::Folder, Kind::Genre]);
    assert!(!answer.unknown);
    assert_eq!(Answer::read("unknown\n"), Answer::unknown());
    assert!(Answer::unknown().unknown);
    assert_eq!(Question::Folders.words(), ("folders", ""));
    assert_eq!(Question::Genres.words(), ("genres", ""));
}

#[test]
fn a_version_is_read_and_compared_by_its_major_part() {
    use alpaca_sources::{Version, VERSION};
    assert_eq!(Version::read(" 1.2 "), Some(Version { major: 1, minor: 2 }));
    assert_eq!(Version::read("1."), None);
    assert_eq!(Version::read(""), None);
    assert!(VERSION.is_asked());
    assert!(Version {
        major: VERSION.major,
        minor: 99
    }
    .is_asked());
    assert!(!Version {
        major: VERSION.major + 1,
        minor: 0
    }
    .is_asked());
    assert_eq!(Version { major: 1, minor: 1 }.to_string(), "1.1");
}
