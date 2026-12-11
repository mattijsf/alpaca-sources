// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's transport: a source that is a program, started for each question and for
//! each track. The listener puts it in a folder of the app's `Sources` folder, with a
//! `source.txt` beside it that says what it is called, how it is run and the version of the
//! contract it answers to ([`crate::Version`]); without a version it is taken for 1.0, and
//! a source of another major version is not offered at all. With `kind<TAB>plugin` it is a
//! program that stays running instead ([`crate::plugin`]). The program answers
//! on its standard output in the lines the crate's top says, and writes a track's sound
//! there.
//!
//! ```text
//! <program> describe            api<TAB>1.1
//!                               name<TAB>What it is called
//! <program> ask <kind> <id> <page>
//!                               the answer's lines
//! <program> audio <track> <milliseconds>
//!                               the samples from there on, until the track is over
//! <program> picture <track>     the cover of the track's album, a PNG or a JPEG file;
//!                               nothing when there is none. In place of a track, the
//!                               id of an album the program named as a group: its cover
//! <program> account             account<TAB>out, or account<TAB>in<TAB>who is signed in;
//!                               nothing from a source with no accounts
//! <program> account in          signs the listener in, and ends once that is done. While
//!                               it runs, a line each: open<TAB>a page for the browser,
//!                               say<TAB>something to tell the listener. The player stops
//!                               the program when the listener gives up.
//! <program> account out         forgets who was signed in
//! <program> settings            a `setting` line for each thing the listener can set;
//!                               nothing from a source with no settings
//! <program> set <id> <value>    sets it: 1 or 0 for a switch, an option's value for a
//!                               choice
//! ```
//!
//! `kind` is `tracks` (every track, or with an id those of a group), `albums` (with an
//! id those of that artist), `artists` (those the listener keeps at the source),
//! `playlists`, `search` (the id is what to look for), `track` (the one with that id),
//! `stamp` (a `stamp` line, the same while all the source has is as it was), `folders` or
//! `genres`. A kind the program does not know it answers with an `unknown` line. A search
//! answers tracks, and albums and artists as `group` lines that end in their kind; asked
//! for the tracks of such a group by its id, the source says what the album holds or what
//! the artist plays.
//!
//! A program that cannot do what was asked ends with a failure, and the last line it
//! wrote on its standard error is why, in words for the listener. A program that does
//! not know a verb ends with a failure too, or writes nothing: `picture`, `account` and
//! `settings` are a source's to leave out.
//!
//! The program is started in its folder. Where the player has a place for it, the
//! environment's `ALPACA_SOURCE_DATA` names a folder that is the source's to keep things
//! in between runs: who is signed in, what it fetched. It is apart from the program's
//! folder, so a newer copy of the source replaces that one whole and loses nothing. On a
//! Unix it is made for the listener alone; elsewhere it has the rights of the folder the
//! app keeps its settings in.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    sniff_image_mime, Account, Answer, ArtworkData, MusicSource, Question, Setting, Step,
    TrackDetail, Version,
};

/// The name in a program's environment of the folder that is the source's to keep things
/// in.
pub const DATA: &str = "ALPACA_SOURCE_DATA";

/// A source that is a program of its own, started for each question and each track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramSource {
    id: String,
    name: String,
    /// The program and what goes before the question, as `source.txt` says.
    run: Vec<String>,
    /// The folder it is in, which it is started in.
    folder: PathBuf,
    /// The folder that is the source's to keep things in, when the player has one for it.
    kept: Option<PathBuf>,
    /// Whether it is a program that stays running.
    stays: bool,
}

impl ProgramSource {
    /// The source in `folder`, whose `source.txt` says in lines of a word, a tab and the
    /// rest what it is called (`name`), how it is run (`run`, the program and what it is
    /// given first, with tabs between; a program with no folder in its name is looked for
    /// in `folder` first) and the version of the contract it answers to (`api`, 1.0 when
    /// left out). `None` without the file, without a way to run it, or for a version this
    /// player does not ask ([`crate::Version::is_asked`]). Its id is the folder's name.
    pub fn open(folder: &Path) -> Option<ProgramSource> {
        let text = std::fs::read_to_string(folder.join("source.txt")).ok()?;
        let id = folder.file_name()?.to_string_lossy().into_owned();
        let (mut name, mut run) = (id.clone(), Vec::new());
        let mut version = Some(Version { major: 1, minor: 0 });
        let mut stays = false;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            match line.split_once('\t') {
                Some(("name", rest)) if !rest.is_empty() => name = rest.to_string(),
                Some(("run", rest)) => run = rest.split('\t').map(str::to_string).collect(),
                Some(("api", rest)) => version = Version::read(rest),
                Some(("kind", rest)) => stays = rest == "plugin",
                _ => {}
            }
        }
        if !version.is_some_and(Version::is_asked) {
            return None;
        }
        if run.first().is_none_or(String::is_empty) || id.contains('/') {
            return None;
        }
        Some(ProgramSource {
            id,
            name,
            run,
            folder: folder.to_path_buf(),
            kept: None,
            stays,
        })
    }

    /// Whether `source.txt` says the program stays running (`kind<TAB>plugin`): it is then
    /// asked as a [`crate::plugin::PluginSource`], not started for each question.
    pub fn stays_running(&self) -> bool {
        self.stays
    }

    /// The source with `folder` as the one that is its to keep things in: made before the
    /// program is started, on a Unix for the listener alone, and named in the program's
    /// environment ([`DATA`]).
    #[must_use]
    pub fn keeping(mut self, folder: &Path) -> ProgramSource {
        self.kept = Some(folder.to_path_buf());
        self
    }

    /// The program, ready to be given `words`. The first word of `run` is a file in the
    /// source's folder where there is one, also with the system's suffix for programs
    /// (`.exe` on Windows), so one `source.txt` serves every system. On Windows it is
    /// started with no console window.
    pub(crate) fn command(&self, words: &[&str]) -> Command {
        let first = &self.run[0];
        let suffixed = format!("{first}{}", std::env::consts::EXE_SUFFIX);
        let own = [first, &suffixed].map(|name| self.folder.join(name));
        let mut command = match own.into_iter().find(|own| own.is_file()) {
            Some(own) => Command::new(own),
            None => Command::new(first),
        };
        command
            .args(&self.run[1..])
            .args(words)
            .current_dir(&self.folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(kept) = &self.kept {
            make(kept);
            command.env(DATA, kept);
        }
        // a console program started by a windowed player opens a console window of its
        // own on Windows, unless it is told not to
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }

    /// The program started with `words`, and what it writes.
    fn start(&self, words: &[&str]) -> Result<(Started, ChildStdout), String> {
        let mut child = self
            .command(words)
            .spawn()
            .map_err(|e| format!("{}: {e}", self.name))?;
        let (saying, said) = channel();
        if let Some(errors) = child.stderr.take() {
            let read = move || {
                let _ = saying.send(last_line(errors));
            };
            // without the thread nothing is known of why; the program runs all the same
            let _ = std::thread::Builder::new()
                .name("source says".into())
                .spawn(read);
        }
        let out = child.stdout.take();
        let program = Started { child, said };
        out.map(|out| (program, out))
            .ok_or_else(|| format!("{}: the program has no output", self.name))
    }

    /// The program run with `words` to its end: what it wrote, of `most` bytes at most.
    /// A failure says why in the program's words, or with `failed` after its name when it
    /// said nothing.
    fn run(&self, words: &[&str], most: u64, failed: &str) -> Result<Vec<u8>, String> {
        let (mut program, out) = self.start(words)?;
        let mut bytes = Vec::new();
        let read = out.take(most).read_to_end(&mut bytes);
        if bytes.len() as u64 >= most {
            return Err(format!("{}: too much to read", self.name));
        }
        read.map_err(|e| format!("{}: {e}", self.name))?;
        match program.end() {
            Ok(()) => Ok(bytes),
            Err(said) => Err(self.why(&said, failed)),
        }
    }

    /// Why the program failed, for the listener: what it `said`, or `failed` when it
    /// said nothing.
    fn why(&self, said: &str, failed: &str) -> String {
        if said.is_empty() {
            format!("{} {failed}", self.name)
        } else {
            format!("{}: {said}", self.name)
        }
    }
}

/// Makes the folder a source keeps things in, where it is not there: on a Unix for the
/// listener alone.
fn make(folder: &Path) {
    if folder.is_dir() {
        return;
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let _ = builder.create(folder);
}

/// The last line of what a program wrote on its standard error, read until it closes it:
/// why it failed, when it did. No more is kept than a line could be.
fn last_line(mut errors: ChildStderr) -> String {
    let (mut tail, mut block) = (Vec::new(), [0u8; 1024]);
    while let Ok(read @ 1..) = errors.read(&mut block) {
        tail.extend_from_slice(&block[..read]);
        let over = tail.len().saturating_sub(2 * block.len());
        tail.drain(..over);
    }
    let text = String::from_utf8_lossy(&tail);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty());
    line.unwrap_or("").chars().take(LONGEST_WHY).collect()
}

/// A program that runs: ended when dropped.
struct Started {
    child: Child,
    /// The last line it wrote on its standard error, once it closed it.
    said: Receiver<String>,
}

impl Started {
    /// Waits for the program to end, which it does as a rule the moment it has written
    /// all it had. One that stays on after that is not waited for long, and is ended
    /// when this is dropped.
    ///
    /// # Errors
    /// What it said last on its standard error when it ended with a failure; empty when
    /// it said nothing.
    fn end(&mut self) -> Result<(), String> {
        let until = Instant::now() + ENDS_WITHIN;
        let failed = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break !status.success(),
                Ok(None) if Instant::now() < until => std::thread::sleep(END_LOOKED_AT),
                _ => break false,
            }
        };
        if !failed {
            return Ok(());
        }
        // something the program started may hold its standard error open: not waited for
        Err(self.said.recv_timeout(SAID_WITHIN).unwrap_or_default())
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl MusicSource for ProgramSource {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        let (kind, id) = question.words();
        let words = ["ask", kind, id, &page.to_string()];
        let out = self.run(&words, LARGEST, "could not answer")?;
        Ok(Answer::read(&String::from_utf8_lossy(&out)))
    }

    fn audio(&self, track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let from = from_ms.max(0).to_string();
        let (program, out) = self.start(&["audio", track, &from])?;
        Ok(Box::new(Sound {
            name: self.name.clone(),
            program,
            out,
            over: false,
        }))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let none = format!("has no picture of {track}");
        let bytes = self.run(&["picture", track], LARGEST, &none)?;
        if bytes.is_empty() {
            return Err(self.why("", &none));
        }
        Ok(bytes)
    }

    fn account(&self) -> Account {
        // a program that does not know the verb has no accounts
        let out = self.run(&["account"], LARGEST, "").unwrap_or_default();
        Account::read(&String::from_utf8_lossy(&out))
    }

    fn sign_in(&self, stop: &AtomicBool, told: &mut dyn FnMut(Step)) -> Result<(), String> {
        let (mut program, out) = self.start(&["account", "in"])?;
        let (reading, lines) = channel();
        let read = move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if reading.send(line).is_err() {
                    break;
                }
            }
        };
        std::thread::Builder::new()
            .name("source sign-in".into())
            .spawn(read)
            .map_err(|e| format!("{}: {e}", self.name))?;
        loop {
            // dropping the program ends it
            if stop.load(Ordering::Relaxed) {
                return Err(format!("{}: the sign-in was stopped", self.name));
            }
            match lines.recv_timeout(STOP_LOOKED_AT) {
                Ok(line) => {
                    if let Some(step) = Step::read(&line) {
                        told(step);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let ended = program.end();
                    return ended.map_err(|said| self.why(&said, "did not sign in"));
                }
            }
        }
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        // a program that does not know the verb fails, or says nothing: no settings
        // are known of it either way
        let out = self.run(&["settings"], LARGEST, "has no settings")?;
        Ok(Setting::read(&String::from_utf8_lossy(&out)))
    }

    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        let ran = self.run(&["set", id, value], LARGEST, "could not set that");
        ran.map(|_| ())
    }

    fn sign_out(&self) -> Result<(), String> {
        let ran = self.run(&["account", "out"], LARGEST, "could not sign out");
        ran.map(|_| ())
    }

    fn track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        if let Ok(out) = self.run(&["detail", track], LARGEST, "has no detail") {
            if !out.is_empty() {
                return Ok(TrackDetail::read(&String::from_utf8_lossy(&out)));
            }
        }
        let answer = self.ask(&Question::Track(track.to_string()), 0)?;
        let found = answer
            .tracks
            .into_iter()
            .next()
            .ok_or_else(|| format!("{} has no track {track}", self.name))?;
        Ok(TrackDetail::from_track(found))
    }

    fn artwork(&self, track: &str, art_id: &str) -> Result<ArtworkData, String> {
        if let Ok(bytes) = self.run(&["artwork", track, art_id], LARGEST, "has no artwork") {
            if !bytes.is_empty() {
                return Ok(ArtworkData {
                    mime: sniff_image_mime(&bytes).to_string(),
                    bytes,
                });
            }
        }
        if art_id.is_empty() || art_id == "front" || art_id == "primary" {
            let bytes = self.picture(track)?;
            Ok(ArtworkData {
                mime: sniff_image_mime(&bytes).to_string(),
                bytes,
            })
        } else {
            Err(format!("{} has no artwork {art_id}", self.name))
        }
    }
}

/// The most a program is read for one question or one picture, in bytes.
const LARGEST: u64 = 24 * 1024 * 1024;
/// The most letters kept of why a program failed.
pub(crate) const LONGEST_WHY: usize = 300;
/// How long a program that wrote all it had is given to end, and how often that is
/// looked at.
const ENDS_WITHIN: Duration = Duration::from_secs(2);
const END_LOOKED_AT: Duration = Duration::from_millis(2);
/// How long a program that ended is given to have its last words read.
const SAID_WITHIN: Duration = Duration::from_millis(200);
/// How often a sign-in looks whether it was stopped.
const STOP_LOOKED_AT: Duration = Duration::from_millis(50);

/// A program writing a track's sound: read from until it is over, stopped when dropped.
struct Sound {
    name: String,
    program: Started,
    out: ChildStdout,
    /// Whether the program's end was looked at.
    over: bool,
}

impl Read for Sound {
    /// What the program wrote. At the end of it, a program that ended with a failure is
    /// an error that says why, once.
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.out.read(buffer)?;
        if read == 0 && !buffer.is_empty() && !std::mem::replace(&mut self.over, true) {
            if let Err(said) = self.program.end() {
                let why = if said.is_empty() {
                    format!("{} could not play this", self.name)
                } else {
                    format!("{}: {said}", self.name)
                };
                return Err(std::io::Error::other(why));
            }
        }
        Ok(read)
    }
}

/// The program sources in the folders of `folder`, by their ids in order: the listener's
/// `Sources` folder. With `kept`, each has the folder of its id in it to keep things in. A
/// program that stays running is a [`crate::plugin::PluginSource`].
pub fn find(folder: &Path, kept: Option<&Path>) -> Vec<Arc<dyn MusicSource>> {
    let mut found: Vec<ProgramSource> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| ProgramSource::open(&entry.path()))
                .collect()
        })
        .unwrap_or_default();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
        .into_iter()
        .map(|source| match kept.map(|kept| kept.join(&source.id)) {
            Some(kept) => source.keeping(&kept),
            None => source,
        })
        .map(|source| {
            if source.stays {
                Arc::new(crate::plugin::PluginSource::from(source)) as Arc<dyn MusicSource>
            } else {
                Arc::new(source) as Arc<dyn MusicSource>
            }
        })
        .collect()
}
