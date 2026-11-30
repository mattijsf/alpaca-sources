// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's transport: a source that is a program, started for each question and for
//! each track. The listener puts it in a folder of the app's `Sources` folder, with a
//! `source.txt` beside it that says what it is called and how it is run. The program answers
//! on its standard output in the lines the crate's top says, and writes a track's sound
//! there.
//!
//! ```text
//! <program> describe            api<TAB>1
//!                               name<TAB>What it is called
//! <program> ask <kind> <id> <page>
//!                               the answer's lines
//! <program> audio <track> <milliseconds>
//!                               the samples from there on, until the track is over
//! <program> picture <track>     the cover of the track's album, a PNG or a JPEG file;
//!                               nothing when there is none
//! ```
//!
//! `kind` is `tracks` (every track, or with an id those of a group), `albums`, `artists`,
//! `playlists`, `search` (the id is what to look for), `track` (the one with that id) or
//! `stamp` (a `stamp` line, the same while all the source has is as it was).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use crate::{Answer, MusicSource, Question};

/// A source that is a program of its own, started for each question and each track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramSource {
    id: String,
    name: String,
    /// The program and what goes before the question, as `source.txt` says.
    run: Vec<String>,
    /// The folder it is in, which it is started in.
    folder: PathBuf,
}

impl ProgramSource {
    /// The source in `folder`, whose `source.txt` says in lines of a word, a tab and the
    /// rest what it is called (`name`) and how it is run (`run`, the program and what it is
    /// given first, with tabs between; a program with no folder in its name is looked for
    /// in `folder` first). `None` without the file or without a way to run it. Its id is the
    /// folder's name.
    pub fn open(folder: &Path) -> Option<ProgramSource> {
        let text = std::fs::read_to_string(folder.join("source.txt")).ok()?;
        let id = folder.file_name()?.to_string_lossy().into_owned();
        let (mut name, mut run) = (id.clone(), Vec::new());
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            match line.split_once('\t') {
                Some(("name", rest)) if !rest.is_empty() => name = rest.to_string(),
                Some(("run", rest)) => run = rest.split('\t').map(str::to_string).collect(),
                _ => {}
            }
        }
        if run.first().is_none_or(String::is_empty) || id.contains('/') {
            return None;
        }
        Some(ProgramSource {
            id,
            name,
            run,
            folder: folder.to_path_buf(),
        })
    }

    /// The program, ready to be given a question.
    fn command(&self) -> Command {
        let first = &self.run[0];
        let own = self.folder.join(first);
        let mut command = if own.is_file() {
            Command::new(own)
        } else {
            Command::new(first)
        };
        command
            .args(&self.run[1..])
            .current_dir(&self.folder)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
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
        let out = self
            .command()
            .args(["ask", kind, id, &page.to_string()])
            .output()
            .map_err(|e| format!("{}: {e}", self.name))?;
        if !out.status.success() {
            return Err(format!("{} could not answer", self.name));
        }
        Ok(Answer::read(&String::from_utf8_lossy(&out.stdout)))
    }

    fn audio(&self, track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let mut child = self
            .command()
            .args(["audio", track, &from_ms.max(0).to_string()])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", self.name))?;
        let out = child.stdout.take().ok_or("the program has no output")?;
        Ok(Box::new(Running { child, out }))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let mut child = self
            .command()
            .args(["picture", track])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", self.name))?;
        let out = child.stdout.take().ok_or("the program has no output")?;
        // no more is read than a picture could be
        let mut bytes = Vec::new();
        let read = out.take(LARGEST + 1).read_to_end(&mut bytes);
        let _ = child.kill();
        let _ = child.wait();
        match read {
            Ok(1..) if bytes.len() as u64 <= LARGEST => Ok(bytes),
            Ok(0) => Err(format!("{} has no picture of {track}", self.name)),
            Ok(_) => Err(format!(
                "{}: the picture of {track} is too large",
                self.name
            )),
            Err(e) => Err(format!("{}: {e}", self.name)),
        }
    }
}

/// The largest picture a program is read for, in bytes.
const LARGEST: u64 = 24 * 1024 * 1024;

/// A program writing a track's sound: read from until it is over, stopped when dropped.
struct Running {
    child: Child,
    out: std::process::ChildStdout,
}

impl Read for Running {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.out.read(buffer)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The program sources in the folders of `folder`, by their ids in order: the listener's
/// `Sources` folder.
pub fn find(folder: &Path) -> Vec<Arc<dyn MusicSource>> {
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
        .map(|source| Arc::new(source) as Arc<dyn MusicSource>)
        .collect()
}
