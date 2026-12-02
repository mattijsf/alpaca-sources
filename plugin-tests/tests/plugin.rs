// SPDX-License-Identifier: GPL-3.0-or-later

//! A plugin asked as the player asks it: one program for every question, answers that do
//! not wait on each other, sound read a chunk at a time, a program that stops started again.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use alpaca_sources::{Account, MusicSource, PluginSource, Question, Step, Value, SAMPLE_RATE};
use alpaca_sources_conformance::{assert_conforms, Limits};

/// A folder with the test plugin in it, as the listener's `Sources` folder has one; `args`
/// go before what it is asked.
fn folder(name: &str, args: &[&str]) -> PathBuf {
    let thread = std::thread::current();
    let test = thread.name().unwrap_or("unnamed").replace("::", "-");
    let dir = std::env::temp_dir()
        .join("alpaca-sources-tests")
        .join(format!("{test}-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut run = vec![env!("CARGO_BIN_EXE_test-plugin")];
    run.extend(args);
    let text = format!(
        "name\tTest Plugin\nkind\tplugin\napi\t1.1\nrun\t{}\n",
        run.join("\t")
    );
    std::fs::write(dir.join("source.txt"), text).unwrap();
    dir
}

fn plugin(dir: &Path) -> PluginSource {
    PluginSource::open(dir).expect("a folder with kind plugin is a plugin")
}

/// The process id of the program the plugin runs in, as it says.
fn pid(source: &PluginSource) -> String {
    let answer = source.ask(&Question::Search("pid".into()), 0).unwrap();
    answer.groups[0].id.clone()
}

#[test]
fn a_plugin_keeps_the_contract() {
    let dir = folder("plugin", &[]);
    assert_conforms(&plugin(&dir), &Limits::default());
}

#[test]
fn every_question_goes_to_one_program() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    // its id is its folder's name, its name what source.txt says
    assert!(source.id().ends_with("-plugin"), "{}", source.id());
    assert_eq!(source.name(), "Test Plugin");
    let first = pid(&source);
    for _ in 0..20 {
        source.ask(&Question::Artists, 0).unwrap();
    }
    assert_eq!(pid(&source), first);
    // a question of a kind it does not know is answered so
    assert!(source.ask(&Question::Folders, 0).unwrap().unknown);
    let genres = source.ask(&Question::Genres, 0).unwrap();
    assert_eq!(genres.groups[0].name, "Tests");
}

#[test]
fn a_slow_answer_keeps_no_other_waiting() {
    let dir = folder("plugin", &[]);
    let source = std::sync::Arc::new(plugin(&dir));
    source.ask(&Question::Stamp, 0).unwrap();
    let slow = {
        let source = std::sync::Arc::clone(&source);
        std::thread::spawn(move || source.ask(&Question::Search("slow".into()), 0))
    };
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    let artists = source.ask(&Question::Artists, 0).unwrap();
    assert_eq!(artists.groups[0].name, "The Tester");
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    slow.join().unwrap().unwrap();
}

#[test]
fn an_answer_too_large_for_a_frame_fails_and_the_plugin_goes_on() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    let first = pid(&source);
    let why = source.ask(&Question::Search("huge".into()), 0).unwrap_err();
    assert!(why.contains("too large"), "{why}");
    assert_eq!(pid(&source), first);
}

#[test]
fn a_request_that_panics_fails_and_the_plugin_goes_on() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    let first = pid(&source);
    let why = source
        .ask(&Question::Search("panic".into()), 0)
        .unwrap_err();
    assert!(why.contains("broke"), "{why}");
    assert_eq!(pid(&source), first);
}

#[test]
fn a_tracks_sound_is_read_whole_and_from_a_point() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    let mut all = Vec::new();
    source
        .audio("mid", 0)
        .unwrap()
        .read_to_end(&mut all)
        .unwrap();
    assert_eq!(all.len(), 2 * SAMPLE_RATE as usize * 4);
    let mut rest = Vec::new();
    source
        .audio("mid", 500)
        .unwrap()
        .read_to_end(&mut rest)
        .unwrap();
    assert_eq!(rest[..], all[all.len() - rest.len()..]);
    assert_eq!(rest.len(), all.len() * 3 / 4);
    // a sound let go of halfway leaves the plugin as it was
    let mut part = [0u8; 1000];
    source
        .audio("low", 0)
        .unwrap()
        .read_exact(&mut part)
        .unwrap();
    assert!(source.audio("nothing", 0).is_err());
    assert_eq!(source.picture("low").unwrap(), b"\x89PNG a picture");
    assert!(source.picture("high").is_err());
}

#[test]
fn settings_and_the_account_go_through() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    assert_eq!(source.settings().unwrap()[0].value, Value::Toggle(false));
    source.set("soft", "1").unwrap();
    assert_eq!(source.settings().unwrap()[0].value, Value::Toggle(true));
    assert!(source
        .set("loud", "1")
        .unwrap_err()
        .contains("no setting loud"));
    assert_eq!(source.account(), Account::In("A Listener".into()));
    source.sign_out().unwrap();
    assert_eq!(source.account(), Account::Out);
    assert_conforms(&source, &Limits::default());
    let mut steps = Vec::new();
    source
        .sign_in(&AtomicBool::new(false), &mut |step| steps.push(step))
        .unwrap();
    assert_eq!(steps[0], Step::Open("https://shop.example/in".into()));
    assert_eq!(steps[1], Step::Say("Type 1234 there".into()));
    assert_eq!(source.account(), Account::In("A Listener".into()));
    // a sign-in given up
    source.sign_out().unwrap();
    let stop = AtomicBool::new(false);
    let why = source
        .sign_in(&stop, &mut |_| {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        })
        .unwrap_err();
    assert!(why.contains("stopped"), "{why}");
    assert_eq!(source.account(), Account::Out);
}

#[test]
fn a_program_that_stops_says_why_and_is_started_again() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    let first = pid(&source);
    let why = source.ask(&Question::Search("exit".into()), 0).unwrap_err();
    assert!(why.contains("asked to stop"), "{why}");
    // asked again after the pause a stopped program is given
    std::thread::sleep(Duration::from_millis(2100));
    assert_ne!(pid(&source), first);
}

#[cfg(unix)]
#[test]
fn letting_go_of_the_source_ends_the_program() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    let pid = pid(&source);
    drop(source);
    let alive = std::process::Command::new("kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "the program {pid} still runs");
}

#[test]
fn a_plugin_of_another_major_version_is_not_asked() {
    let dir = folder("old", &["--api", "2.0"]);
    let why = plugin(&dir).ask(&Question::Artists, 0).unwrap_err();
    assert!(why.contains("version 2.0"), "{why}");
    let dir = folder("newer", &["--api", "1.9"]);
    // a newer minor version is asked, and this one fails what it does not do
    let why = plugin(&dir).ask(&Question::Artists, 0).unwrap_err();
    assert!(why.contains("not asked"), "{why}");
}

/// What a question costs: a frame each way to a plugin, against the least a program
/// started for each question costs, a program that does nothing.
#[cfg(unix)]
#[test]
fn a_question_to_a_plugin_costs_far_less_than_a_program_started() {
    let dir = folder("plugin", &[]);
    let source = plugin(&dir);
    source.ask(&Question::Stamp, 0).unwrap();
    let asks = 1000;
    let started = Instant::now();
    for _ in 0..asks {
        source.ask(&Question::Track("mid".into()), 0).unwrap();
    }
    let plugin_us = started.elapsed().as_secs_f64() * 1e6 / f64::from(asks);
    let runs = 50;
    let started = Instant::now();
    for _ in 0..runs {
        std::process::Command::new("true").status().unwrap();
    }
    let program_us = started.elapsed().as_secs_f64() * 1e6 / f64::from(runs);
    eprintln!("a question: {plugin_us:.0} µs to a plugin, {program_us:.0} µs to start a program that does nothing");
    assert!(
        plugin_us * 5.0 < program_us,
        "{plugin_us} µs against {program_us} µs"
    );
}
