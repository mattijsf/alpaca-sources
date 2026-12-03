// SPDX-License-Identifier: GPL-3.0-or-later

//! The checks every music source passes, whatever it connects to and however it is built
//! into the player. A source runs them from its own tests, against recorded answers of the
//! service it connects to, or a local server:
//!
//! ```no_run
//! # fn the_source() -> Box<dyn alpaca_sources::MusicSource> { unimplemented!() }
//! let source = the_source();
//! alpaca_sources_conformance::assert_conforms(source.as_ref(), &Default::default());
//! ```
//!
//! What is checked ([`Check`]):
//!
//! - Every list ends: asked page after page, a source says no more pages follow.
//! - Ids are asked back: the tracks of a group the source listed, an artist's albums, and a
//!   track by its id give an answer, and the track asked for is the one that comes back.
//! - The stamp is stable: asked twice with nothing changed, it is the same.
//! - A track's sound is whole frames, and starts where it is asked to: asked from the middle,
//!   it is shorter by what lies before the middle.
//! - A source with nobody signed in lists nothing.
//! - A question the source does not know is answered as `unknown`, with nothing in it.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use std::fmt;
use std::io::Read;

use alpaca_sources::{is_web, Account, Answer, MusicSource, Question, Sound, SAMPLE_RATE};

/// How far the checks go: a source with a large catalog is not asked for all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// The most pages asked of one question before its list is taken to have no end.
    pub pages: u32,
    /// How many groups of each list are asked back by their ids.
    pub groups: usize,
    /// How many tracks are asked back by their ids.
    pub tracks: usize,
    /// Whether a track's sound is checked.
    pub sound: bool,
    /// The longest track whose sound is read whole, in milliseconds: one longer is checked
    /// only by its start.
    pub whole_ms: i32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            pages: 1000,
            groups: 5,
            tracks: 5,
            sound: true,
            whole_ms: 60_000,
        }
    }
}

/// What a check is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Check {
    /// A list ends, and answers what it is asked.
    PagesEnd,
    /// An id the source gave is asked back.
    IdsAskedBack,
    /// The stamp stays the same.
    StampStable,
    /// A track's sound.
    Sound,
    /// A source nobody is signed in to lists nothing.
    SignedOut,
    /// An answer of `unknown` carries nothing.
    Unknown,
}

/// A check a source did not pass, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What the check is about.
    pub check: Check,
    /// What went wrong, with the question or the id it went wrong with.
    pub what: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.check, self.what)
    }
}

/// The questions that list what a source has, without an id.
fn lists() -> [Question; 6] {
    [
        Question::Tracks(String::new()),
        Question::Albums(String::new()),
        Question::Artists,
        Question::Playlists,
        Question::Folders,
        Question::Genres,
    ]
}

/// Every check run on `source`, within `limits`: what it did not pass, none when it
/// conforms.
pub fn check(source: &dyn MusicSource, limits: &Limits) -> Vec<Failure> {
    let mut failed = Vec::new();
    if source.account() == Account::Out {
        signed_out(source, &mut failed);
        return failed;
    }
    let mut listed = Vec::new();
    for question in lists() {
        if let Some(answer) = whole(source, &question, limits, &mut failed) {
            listed.push((question, answer));
        }
    }
    asked_back(source, &listed, limits, &mut failed);
    stamp(source, &mut failed);
    if limits.sound {
        let tracks = listed
            .iter()
            .find(|(q, _)| matches!(q, Question::Tracks(_)));
        if let Some(track) = tracks.and_then(|(_, answer)| answer.tracks.first()) {
            sound(source, &track.id, track.length_ms, limits, &mut failed);
        }
    }
    failed
}

/// Runs [`check`] and panics with every failure, one a line, when there is any.
///
/// # Panics
/// When `source` does not pass a check.
pub fn assert_conforms(source: &dyn MusicSource, limits: &Limits) {
    let failed = check(source, limits);
    let lines: Vec<String> = failed.iter().map(Failure::to_string).collect();
    assert!(
        lines.is_empty(),
        "{} does not conform:\n{}",
        source.name(),
        lines.join("\n")
    );
}

/// Every page of `question`, as one answer; `None` when the source failed, did not end the
/// list, or does not know the question.
fn whole(
    source: &dyn MusicSource,
    question: &Question,
    limits: &Limits,
    failed: &mut Vec<Failure>,
) -> Option<Answer> {
    let mut all = Answer::default();
    for page in 0..limits.pages {
        let answer = match source.ask(question, page) {
            Ok(answer) => answer,
            Err(why) => {
                failed.push(fail(
                    Check::PagesEnd,
                    format!("{question:?} page {page}: {why}"),
                ));
                return None;
            }
        };
        if answer.unknown {
            if !answer.tracks.is_empty() || !answer.groups.is_empty() || answer.more {
                failed.push(fail(
                    Check::Unknown,
                    format!("{question:?} is unknown, and still answered"),
                ));
            }
            return None;
        }
        if let Some(track) = answer.tracks.iter().find(|t| t.id.is_empty()) {
            let what = format!("{question:?} has a track with no id: {}", track.title);
            failed.push(fail(Check::PagesEnd, what));
        }
        if let Some(group) = answer.groups.iter().find(|g| g.id.is_empty()) {
            let what = format!("{question:?} has a group with no id: {}", group.name);
            failed.push(fail(Check::PagesEnd, what));
        }
        all.tracks.extend(answer.tracks);
        all.groups.extend(answer.groups);
        if !answer.more {
            return Some(all);
        }
    }
    let what = format!("{question:?} did not end in {} pages", limits.pages);
    failed.push(fail(Check::PagesEnd, what));
    None
}

/// Asks back the first groups of each list and the first tracks by their ids.
fn asked_back(
    source: &dyn MusicSource,
    listed: &[(Question, Answer)],
    limits: &Limits,
    failed: &mut Vec<Failure>,
) {
    for (question, answer) in listed {
        for group in answer.groups.iter().take(limits.groups) {
            // an artist is asked for its albums; any other group for its tracks
            let back = match question {
                Question::Artists => Question::Albums(group.id.clone()),
                _ => Question::Tracks(group.id.clone()),
            };
            if let Err(why) = source.ask(&back, 0) {
                let what = format!("{back:?}, from {question:?}: {why}");
                failed.push(fail(Check::IdsAskedBack, what));
            }
        }
    }
    let every = listed
        .iter()
        .find(|(q, _)| matches!(q, Question::Tracks(_)));
    let tracks = every
        .map(|(_, answer)| answer.tracks.as_slice())
        .unwrap_or(&[]);
    for track in tracks.iter().take(limits.tracks) {
        let back = Question::Track(track.id.clone());
        match source.ask(&back, 0) {
            Ok(answer) if answer.tracks.iter().any(|t| t.id == track.id) => {}
            Ok(_) => {
                let what = format!("{back:?} did not answer that track");
                failed.push(fail(Check::IdsAskedBack, what));
            }
            Err(why) => failed.push(fail(Check::IdsAskedBack, format!("{back:?}: {why}"))),
        }
    }
}

/// The stamp, asked twice, is the same.
fn stamp(source: &dyn MusicSource, failed: &mut Vec<Failure>) {
    let ask = || source.ask(&Question::Stamp, 0).map(|answer| answer.stamp);
    match (ask(), ask()) {
        (Ok(first), Ok(second)) if first == second => {}
        (Ok(first), Ok(second)) => {
            let what = format!("the stamp was {first:?}, then {second:?}");
            failed.push(fail(Check::StampStable, what));
        }
        (Err(why), _) | (_, Err(why)) => failed.push(fail(Check::StampStable, why)),
    }
}

/// The bytes of a second of sound.
const SECOND: usize = SAMPLE_RATE as usize * 4;

/// The sound of `track` is whole frames and starts where asked: for plain samples, from
/// the middle it is shorter by half the track, within a quarter of that and a second at
/// most. A track longer than [`Limits::whole_ms`], or of no known length, is checked by a
/// second from its start. For a stream address, both the start and the middle give a valid
/// web address.
fn sound(
    source: &dyn MusicSource,
    track: &str,
    length_ms: i32,
    limits: &Limits,
    failed: &mut Vec<Failure>,
) {
    let first = match source.sound(track, 0) {
        Ok(sound) => sound,
        Err(why) => {
            failed.push(fail(Check::Sound, format!("{track} from 0 ms: {why}")));
            return;
        }
    };
    match first {
        Sound::Stream(addr) => {
            if !is_web(&addr.url) {
                failed.push(fail(
                    Check::Sound,
                    format!("{track} gave a non-web stream address"),
                ));
                return;
            }
            if length_ms > 0 {
                let half = length_ms / 2;
                match source.sound(track, half) {
                    Ok(Sound::Stream(at)) if is_web(&at.url) => {}
                    Ok(Sound::Stream(_)) => failed.push(fail(
                        Check::Sound,
                        format!("{track} from {half} ms gave a non-web stream address"),
                    )),
                    Ok(Sound::Pcm(_)) => {}
                    Err(why) => {
                        failed.push(fail(Check::Sound, format!("{track} from {half} ms: {why}")));
                    }
                }
            }
        }
        Sound::Pcm(first_pcm) => {
            check_pcm(source, track, first_pcm, length_ms, limits, failed);
        }
    }
}

fn check_pcm(
    source: &dyn MusicSource,
    track: &str,
    first: Box<dyn Read + Send>,
    length_ms: i32,
    limits: &Limits,
    failed: &mut Vec<Failure>,
) {
    let read_box = |sound: Box<dyn Read + Send>, most: usize| -> Result<usize, String> {
        let mut bytes = Vec::new();
        sound
            .take(most as u64)
            .read_to_end(&mut bytes)
            .map(|_| bytes.len())
            .map_err(|e| e.to_string())
    };
    if length_ms <= 0 || length_ms > limits.whole_ms {
        match read_box(first, SECOND) {
            Ok(0) => failed.push(fail(Check::Sound, format!("{track} has no sound"))),
            Ok(_) => {}
            Err(why) => failed.push(fail(Check::Sound, format!("{track} from 0 ms: {why}"))),
        }
        return;
    }
    let most = (length_ms as usize / 1000 + 2) * SECOND;
    let half = length_ms / 2;
    let all = match read_box(first, most) {
        Ok(n) => n,
        Err(why) => {
            failed.push(fail(Check::Sound, format!("{track} from 0 ms: {why}")));
            return;
        }
    };
    let rest = match source.sound(track, half) {
        Ok(Sound::Pcm(reader)) => match read_box(reader, most) {
            Ok(n) => n,
            Err(why) => {
                failed.push(fail(Check::Sound, format!("{track} from {half} ms: {why}")));
                return;
            }
        },
        Ok(Sound::Stream(_)) => return,
        Err(why) => {
            failed.push(fail(Check::Sound, format!("{track} from {half} ms: {why}")));
            return;
        }
    };
    if all == 0 {
        failed.push(fail(Check::Sound, format!("{track} has no sound")));
        return;
    }
    if all % 4 != 0 || rest % 4 != 0 {
        let what = format!("{track} is not whole frames: {all} and {rest} bytes");
        failed.push(fail(Check::Sound, what));
    }
    // a source may start at a frame or a block near the point: a quarter of what lies
    // before it, a second at most, is let pass
    let before = half as usize * SECOND / 1000;
    let slack = (before / 4).min(SECOND) as u64;
    if (all as i64 - rest as i64 - before as i64).unsigned_abs() > slack {
        let what =
            format!("{track} from {half} ms is {rest} bytes of {all}: it does not start there");
        failed.push(fail(Check::Sound, what));
    }
}

/// With nobody signed in, every list is empty or fails.
fn signed_out(source: &dyn MusicSource, failed: &mut Vec<Failure>) {
    for question in lists() {
        if let Ok(answer) = source.ask(&question, 0) {
            if !answer.tracks.is_empty() || !answer.groups.is_empty() {
                let what = format!("{question:?} answered with nobody signed in");
                failed.push(fail(Check::SignedOut, what));
            }
        }
    }
}

fn fail(check: Check, what: impl Into<String>) -> Failure {
    Failure {
        check,
        what: what.into(),
    }
}
