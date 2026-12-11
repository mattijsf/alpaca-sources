// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's transport for a source that stays running: a plugin. Its folder in the
//! app's `Sources` folder has a `source.txt` as a program source's has ([`crate::program`]),
//! with `kind<TAB>plugin` in it. The player starts the program the first time the source is
//! asked anything and keeps it running until it lets go of the source or quits; questions
//! and answers go over the program's standard input and output as [`crate::wire`] frames.
//!
//! So a question costs a frame each way, not a program started, and what the source holds
//! between questions stays: a signed-in session, open connections, what it fetched.
//!
//! A plugin's `main` hands its source to [`serve`]:
//!
//! ```no_run
//! # fn the_source() -> std::sync::Arc<dyn alpaca_sources::MusicSource> { unimplemented!() }
//! fn main() -> std::io::Result<()> {
//!     alpaca_sources::plugin::serve(the_source())
//! }
//! ```
//!
//! The player's side is [`PluginSource`]. It asks `describe` first and lets go of a program
//! that does not answer within ten seconds, or answers to another major version of the
//! contract. A program that stops fails what was waiting for it, with the last line it wrote
//! on its standard error as why, and is started again at the next question. The folder in
//! `ALPACA_SOURCE_DATA` is the source's to keep things in, as for a program source.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::panic::AssertUnwindSafe;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::program::LONGEST_WHY;
use crate::wire::{self, Reply, Request};
use crate::{
    sniff_image_mime, Account, Answer, ArtworkData, MusicSource, ProgramSource, Question, Setting,
    Step, TrackDetail, TrackEdit, Version,
};

/// How much sound one read asks for, in bytes: about a third of a second.
const CHUNK: u32 = 64 * 1024;
/// The most bytes a plugin hands over for one read.
const MOST_READ: usize = 1024 * 1024;
/// How long a plugin that was started is given to say what it is.
const DESCRIBED_WITHIN: Duration = Duration::from_secs(10);
/// How long after a start that failed the next start is not tried.
const RESTART_AFTER: Duration = Duration::from_secs(2);
/// How often a sign-in looks whether it was stopped.
const STOP_LOOKED_AT: Duration = Duration::from_millis(50);

/// A lock, also one a panic left: what is behind it is kept consistent by each writer.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------------------
// The plugin's side

/// Answers the player on standard input and output until standard input closes, as it does
/// when the player quits: the `main` of a plugin.
///
/// # Errors
/// When standard input fails, or a frame on it is not one.
pub fn serve(source: Arc<dyn MusicSource>) -> io::Result<()> {
    serve_on(source, io::stdin().lock(), io::stdout())
}

/// Answers the requests read from `input` on `output`, until `input` ends. Each request is
/// answered on a thread of its own, so a slow one keeps no other waiting.
///
/// # Errors
/// When `input` fails, or a frame on it is not one.
pub fn serve_on(
    source: Arc<dyn MusicSource>,
    mut input: impl Read,
    output: impl Write + Send + 'static,
) -> io::Result<()> {
    let server = Arc::new(Server {
        source,
        output: Mutex::new(Box::new(output)),
        streams: Mutex::new(HashMap::new()),
        next_stream: AtomicU32::new(1),
        sign_ins: Mutex::new(HashMap::new()),
    });
    let ended = loop {
        let (number, verb, payload) = match wire::read(&mut input) {
            Ok(Some(frame)) => frame,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        };
        let Some(request) = Request::from(verb, &payload) else {
            let reply = if Request::unknown_kind(verb, &payload) {
                Reply::Done(Answer::unknown().write().into_bytes())
            } else {
                Reply::Failed(format!("{}: not a request it knows", server.source.name()))
            };
            server.answer(number, &reply);
            continue;
        };
        match request {
            // quick, and what a sign-in or a read waits on: answered here
            Request::Stop(sign_in) => {
                if let Some(stop) = lock(&server.sign_ins).get(&sign_in) {
                    stop.store(true, Ordering::Relaxed);
                }
                server.answer(number, &Reply::Done(Vec::new()));
            }
            Request::Close(stream) => {
                lock(&server.streams).remove(&stream);
                server.answer(number, &Reply::Done(Vec::new()));
            }
            request => {
                let on = Arc::clone(&server);
                let answer = move || {
                    // a request that panics is answered all the same, not left waiting
                    let handled = AssertUnwindSafe(|| on.handle(number, request));
                    if std::panic::catch_unwind(handled).is_err() {
                        on.answer(number, &Reply::Failed("the plugin broke".into()));
                    }
                };
                let spawned = std::thread::Builder::new()
                    .name("plugin request".into())
                    .spawn(answer);
                if let Err(e) = spawned {
                    server.answer(number, &Reply::Failed(e.to_string()));
                }
            }
        }
    };
    // the player is gone: every sign-in gives up
    for stop in lock(&server.sign_ins).values() {
        stop.store(true, Ordering::Relaxed);
    }
    ended
}

/// A sound a plugin was asked to open.
type Stream = Arc<Mutex<Box<dyn Read + Send>>>;

struct Server {
    source: Arc<dyn MusicSource>,
    output: Mutex<Box<dyn Write + Send>>,
    streams: Mutex<HashMap<u32, Stream>>,
    next_stream: AtomicU32,
    /// The sign-ins running, by their requests' numbers, each with what stops it.
    sign_ins: Mutex<HashMap<u32, Arc<AtomicBool>>>,
}

impl Server {
    fn answer(&self, number: u32, reply: &Reply) {
        let (mut verb, mut payload) = (reply.verb(), reply.payload());
        if payload.len() > wire::LARGEST {
            // the player waits for an answer: it gets one that says why there is none
            let why = format!("{}: the answer is too large", self.source.name());
            let failed = Reply::Failed(why);
            (verb, payload) = (failed.verb(), failed.payload());
        }
        // a player that is gone is not answered: its input ends next
        let _ = wire::write(&mut *lock(&self.output), number, verb, &payload);
    }

    fn handle(&self, number: u32, request: Request) {
        let source = &*self.source;
        let done = |text: String| Ok(text.into_bytes());
        let result: Result<Vec<u8>, String> = match request {
            Request::Describe => done(format!(
                "api\t{}\nname\t{}\n",
                crate::VERSION,
                source.name()
            )),
            Request::Ask(question, page) => source.ask(&question, page).map(|a| a.write().into()),
            Request::Open(track, from_ms) => source.audio(&track, from_ms).map(|sound| {
                let stream = self.next_stream.fetch_add(1, Ordering::Relaxed);
                lock(&self.streams).insert(stream, Arc::new(Mutex::new(sound)));
                stream.to_string().into_bytes()
            }),
            Request::Read(stream, most) => self.read(stream, most),
            Request::Picture(track) => source.picture(&track),
            Request::Account => done(source.account().write()),
            Request::SignIn => self.sign_in(number),
            Request::SignOut => source.sign_out().map(|()| Vec::new()),
            Request::Settings => source.settings().map(|settings| {
                settings
                    .iter()
                    .map(Setting::line)
                    .collect::<String>()
                    .into()
            }),
            Request::Set(id, value) => source.set(&id, &value).map(|()| Vec::new()),
            Request::Detail(track) => source
                .track_detail(&track)
                .map(|detail| detail.write().into_bytes()),
            Request::Artwork(track, art_id) => source.artwork(&track, &art_id).map(|art| art.bytes),
            Request::Update(track, edit) => source
                .update_track(&track, &TrackEdit::read(&edit))
                .map(|detail| detail.write().into_bytes()),
            // answered as they were read
            Request::Stop(_) | Request::Close(_) => Ok(Vec::new()),
        };
        let reply = match result {
            Ok(bytes) => Reply::Done(bytes),
            Err(why) => Reply::Failed(why),
        };
        self.answer(number, &reply);
    }

    /// Up to `most` bytes of a stream, fewer only at its end; none once it is over.
    fn read(&self, stream: u32, most: u32) -> Result<Vec<u8>, String> {
        let sound = lock(&self.streams).get(&stream).cloned();
        let sound = sound.ok_or_else(|| format!("no sound is open as {stream}"))?;
        let mut sound = lock(&sound);
        let mut bytes = vec![0u8; (most as usize).min(MOST_READ)];
        let mut filled = 0;
        while filled < bytes.len() {
            match sound.read(&mut bytes[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        bytes.truncate(filled);
        Ok(bytes)
    }

    fn sign_in(&self, number: u32) -> Result<Vec<u8>, String> {
        let stop = Arc::new(AtomicBool::new(false));
        lock(&self.sign_ins).insert(number, Arc::clone(&stop));
        let mut told = |step: Step| self.answer(number, &Reply::Step(step));
        let signed = self.source.sign_in(&stop, &mut told);
        lock(&self.sign_ins).remove(&number);
        signed.map(|()| Vec::new())
    }
}

// ---------------------------------------------------------------------------------------
// The player's side

/// A source that is a program that stays running, asked in frames.
pub struct PluginSource {
    shared: Arc<Shared>,
}

impl PluginSource {
    /// The plugin in `folder`: as [`ProgramSource::open`] reads it, with `kind<TAB>plugin`
    /// in its `source.txt`. `None` for a folder that is no program source, or one started
    /// for each question.
    pub fn open(folder: &std::path::Path) -> Option<PluginSource> {
        let program = ProgramSource::open(folder)?;
        program.stays_running().then(|| PluginSource::from(program))
    }

    /// The plugin with `folder` as the one that is its to keep things in, as
    /// [`ProgramSource::keeping`]. Taken before it is first started.
    #[must_use]
    pub fn keeping(self, folder: &std::path::Path) -> PluginSource {
        let program = self.shared.program.clone().keeping(folder);
        PluginSource::from(program)
    }
}

impl From<ProgramSource> for PluginSource {
    /// The program, asked as a plugin.
    fn from(program: ProgramSource) -> PluginSource {
        PluginSource {
            shared: Arc::new(Shared {
                name: program.name().to_string(),
                program,
                running: Mutex::new(None),
                failed: Mutex::new(None),
                numbers: AtomicU32::new(1),
            }),
        }
    }
}

struct Shared {
    name: String,
    program: ProgramSource,
    running: Mutex<Option<Arc<Running>>>,
    /// When a start failed last, and why.
    failed: Mutex<Option<(Instant, String)>>,
    numbers: AtomicU32,
}

/// The program as it runs.
struct Running {
    name: String,
    child: Mutex<Child>,
    input: Mutex<ChildStdin>,
    /// Who waits for the answer to each request, by its number.
    waiting: Mutex<HashMap<u32, Sender<Reply>>>,
    gone: AtomicBool,
    /// The last line the program wrote on its standard error.
    said: Arc<Mutex<String>>,
}

impl Running {
    /// Sends `request` as the request `number`: the answer comes to what is given back.
    fn send(&self, number: u32, request: &Request) -> Result<Receiver<Reply>, String> {
        let (answer, answered) = channel();
        lock(&self.waiting).insert(number, answer);
        let payload = request.payload();
        let sent = wire::write(&mut *lock(&self.input), number, request.verb(), &payload);
        if let Err(e) = sent {
            lock(&self.waiting).remove(&number);
            self.gone.store(true, Ordering::Relaxed);
            return Err(format!("{}: {e}", self.name));
        }
        // a program that stopped as this was sent: who still waits is told here, as no
        // answer comes; one already told has the failure in `answered`
        if self.gone.load(Ordering::Relaxed) && lock(&self.waiting).remove(&number).is_some() {
            return Err(self.why_gone());
        }
        Ok(answered)
    }

    /// Why the program is not there any more, in words for the listener.
    fn why_gone(&self) -> String {
        let said = lock(&self.said).clone();
        if said.is_empty() {
            format!("{} stopped", self.name)
        } else {
            format!("{} stopped: {said}", self.name)
        }
    }

    /// Hands each answer the program writes to who waits for it, until its output ends;
    /// then everyone still waiting is told it stopped.
    fn answer_all(&self, mut output: impl Read) {
        while let Ok(Some((number, verb, payload))) = wire::read(&mut output) {
            let Some(reply) = Reply::from(verb, payload) else {
                continue;
            };
            let last = !matches!(reply, Reply::Step(_));
            let mut waiting = lock(&self.waiting);
            let waits = if last {
                waiting.remove(&number)
            } else {
                waiting.get(&number).cloned()
            };
            drop(waiting);
            if let Some(waits) = waits {
                // one who stopped waiting has gone
                let _ = waits.send(reply);
            }
        }
        self.gone.store(true, Ordering::Relaxed);
        // the program's last words come after its output closed, as a rule
        std::thread::sleep(Duration::from_millis(20));
        let why = self.why_gone();
        for (_, waits) in lock(&self.waiting).drain() {
            let _ = waits.send(Reply::Failed(why.clone()));
        }
    }

    fn end(&self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Shared {
    /// The program as it runs: started if it is not, or stopped.
    fn running(&self) -> Result<Arc<Running>, String> {
        let mut running = lock(&self.running);
        if let Some(now) = running.as_ref().filter(|r| !r.gone.load(Ordering::Relaxed)) {
            return Ok(Arc::clone(now));
        }
        if let Some((when, why)) = lock(&self.failed).as_ref() {
            if when.elapsed() < RESTART_AFTER {
                return Err(why.clone());
            }
        }
        if let Some(old) = running.take() {
            old.end();
        }
        match self.start() {
            Ok(started) => {
                *lock(&self.failed) = None;
                *running = Some(Arc::clone(&started));
                Ok(started)
            }
            Err(why) => {
                *lock(&self.failed) = Some((Instant::now(), why.clone()));
                Err(why)
            }
        }
    }

    fn start(&self) -> Result<Arc<Running>, String> {
        let name = &self.name;
        let mut command = self.program.command(&[]);
        command.stdin(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("{name}: {e}"))?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(format!("{name}: the program has no input or output"));
        };
        let said = Arc::new(Mutex::new(String::new()));
        let running = Arc::new(Running {
            name: name.clone(),
            child: Mutex::new(child),
            input: Mutex::new(input),
            waiting: Mutex::new(HashMap::new()),
            gone: AtomicBool::new(false),
            said: Arc::clone(&said),
        });
        let threads = [
            spawn("plugin errors", move || keep_last_line(errors, &said)),
            spawn("plugin answers", {
                let running = Arc::clone(&running);
                move || running.answer_all(output)
            }),
        ];
        if let Some(Err(e)) = threads.into_iter().find(Result::is_err) {
            running.end();
            return Err(format!("{name}: {e}"));
        }
        let number = self.numbers.fetch_add(1, Ordering::Relaxed);
        let described =
            running
                .send(number, &Request::Describe)
                .and_then(|answered| match answered.recv_timeout(DESCRIBED_WITHIN) {
                    Ok(Reply::Done(lines)) => Ok(lines),
                    Ok(Reply::Failed(why)) => Err(format!("{name}: {why}")),
                    Ok(Reply::Step(_)) => Err(format!("{name} did not say what it is")),
                    Err(RecvTimeoutError::Timeout) => Err(format!("{name} did not answer")),
                    Err(RecvTimeoutError::Disconnected) => Err(running.why_gone()),
                });
        let version = described.and_then(|lines| {
            let text = String::from_utf8_lossy(&lines);
            let api = text.lines().find_map(|line| line.strip_prefix("api\t"));
            match api.and_then(Version::read) {
                Some(version) if version.is_asked() => Ok(version),
                Some(version) => Err(format!(
                    "{name} answers to version {version} of the contract, this player to {}",
                    crate::VERSION
                )),
                None => Err(format!("{name} did not say its version")),
            }
        });
        match version {
            Ok(_) => Ok(running),
            Err(why) => {
                running.end();
                Err(why)
            }
        }
    }

    /// Sends `request`: the program that runs, the request's number, and where its answer
    /// comes.
    fn send(&self, request: &Request) -> Result<(Arc<Running>, u32, Receiver<Reply>), String> {
        let running = self.running()?;
        let number = self.numbers.fetch_add(1, Ordering::Relaxed);
        let answered = running.send(number, request)?;
        Ok((running, number, answered))
    }

    /// The answer to `request` once it is done; why, when it failed.
    fn call(&self, request: &Request) -> Result<Vec<u8>, String> {
        let (running, _, answered) = self.send(request)?;
        loop {
            match answered.recv() {
                Ok(Reply::Done(bytes)) => return Ok(bytes),
                Ok(Reply::Failed(why)) => return Err(format!("{}: {why}", self.name)),
                Ok(Reply::Step(_)) => {}
                Err(_) => return Err(running.why_gone()),
            }
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(running) = lock(&self.running).take() {
            running.end();
        }
    }
}

fn spawn(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(work)
}

/// Keeps the last line `errors` says that is not empty, until it closes.
fn keep_last_line(errors: impl Read, said: &Mutex<String>) {
    for line in BufReader::new(errors).lines().map_while(Result::ok) {
        let line = line.trim();
        if !line.is_empty() {
            *lock(said) = line.chars().take(LONGEST_WHY).collect();
        }
    }
}

impl MusicSource for PluginSource {
    fn id(&self) -> &str {
        self.shared.program.id()
    }

    fn name(&self) -> &str {
        &self.shared.name
    }

    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String> {
        let lines = self.shared.call(&Request::Ask(question.clone(), page))?;
        Ok(Answer::read(&String::from_utf8_lossy(&lines)))
    }

    fn audio(&self, track: &str, from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        let (running, _, answered) =
            (self.shared).send(&Request::Open(track.to_string(), from_ms.max(0)))?;
        let stream = match answered.recv() {
            Ok(Reply::Done(number)) => String::from_utf8_lossy(&number).parse().ok(),
            Ok(Reply::Failed(why)) => return Err(format!("{}: {why}", self.shared.name)),
            Ok(Reply::Step(_)) => None,
            Err(_) => return Err(running.why_gone()),
        };
        let stream = stream.ok_or_else(|| format!("{} opened no sound", self.shared.name))?;
        Ok(Box::new(Sound {
            shared: Arc::clone(&self.shared),
            running,
            stream,
            chunk: Vec::new(),
            at: 0,
            ahead: None,
            over: false,
        }))
    }

    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        let bytes = self.shared.call(&Request::Picture(track.to_string()))?;
        if bytes.is_empty() {
            return Err(format!("{} has no picture of {track}", self.shared.name));
        }
        Ok(bytes)
    }

    fn account(&self) -> Account {
        let lines = self.shared.call(&Request::Account).unwrap_or_default();
        Account::read(&String::from_utf8_lossy(&lines))
    }

    fn sign_in(&self, stop: &AtomicBool, told: &mut dyn FnMut(Step)) -> Result<(), String> {
        let (running, number, answered) = self.shared.send(&Request::SignIn)?;
        loop {
            if stop.load(Ordering::Relaxed) {
                // the answer to the stop is not waited for: the sign-in fails as it ends
                let stop_number = self.shared.numbers.fetch_add(1, Ordering::Relaxed);
                let _ = running.send(stop_number, &Request::Stop(number));
                return Err(format!("{}: the sign-in was stopped", self.shared.name));
            }
            match answered.recv_timeout(STOP_LOOKED_AT) {
                Ok(Reply::Step(step)) => told(step),
                Ok(Reply::Done(_)) => return Ok(()),
                Ok(Reply::Failed(why)) => return Err(format!("{}: {why}", self.shared.name)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(running.why_gone()),
            }
        }
    }

    fn sign_out(&self) -> Result<(), String> {
        self.shared.call(&Request::SignOut).map(|_| ())
    }

    fn settings(&self) -> Result<Vec<Setting>, String> {
        let lines = self.shared.call(&Request::Settings)?;
        Ok(Setting::read(&String::from_utf8_lossy(&lines)))
    }

    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        let request = Request::Set(id.to_string(), value.to_string());
        self.shared.call(&request).map(|_| ())
    }

    fn track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        match self.shared.call(&Request::Detail(track.to_string())) {
            Ok(bytes) if !bytes.is_empty() => {
                Ok(TrackDetail::read(&String::from_utf8_lossy(&bytes)))
            }
            _ => {
                let answer = self.ask(&Question::Track(track.to_string()), 0)?;
                let found = answer
                    .tracks
                    .into_iter()
                    .next()
                    .ok_or_else(|| format!("{} has no track {track}", self.shared.name))?;
                Ok(TrackDetail::from_track(found))
            }
        }
    }

    fn artwork(&self, track: &str, art_id: &str) -> Result<ArtworkData, String> {
        let req = Request::Artwork(track.to_string(), art_id.to_string());
        match self.shared.call(&req) {
            Ok(bytes) if !bytes.is_empty() => Ok(ArtworkData {
                mime: sniff_image_mime(&bytes).to_string(),
                bytes,
            }),
            _ if art_id.is_empty() || art_id == "front" || art_id == "primary" => {
                let bytes = self.picture(track)?;
                Ok(ArtworkData {
                    mime: sniff_image_mime(&bytes).to_string(),
                    bytes,
                })
            }
            Err(why) => Err(why),
            Ok(_) => Err(format!("{} has no artwork {art_id}", self.shared.name)),
        }
    }

    fn update_track(&self, track: &str, edit: &TrackEdit) -> Result<TrackDetail, String> {
        let req = Request::Update(track.to_string(), edit.write());
        let bytes = self.shared.call(&req)?;
        Ok(TrackDetail::read(&String::from_utf8_lossy(&bytes)))
    }
}

/// A track's sound from a plugin: read a chunk at a time, with the next chunk asked for
/// while this one is read. Closed at the plugin when dropped.
struct Sound {
    shared: Arc<Shared>,
    /// The program the sound is open in: a program started again has it no more.
    running: Arc<Running>,
    stream: u32,
    chunk: Vec<u8>,
    at: usize,
    ahead: Option<Receiver<Reply>>,
    over: bool,
}

impl Sound {
    fn ask_ahead(&mut self) -> io::Result<()> {
        let number = self.shared.numbers.fetch_add(1, Ordering::Relaxed);
        let read = Request::Read(self.stream, CHUNK);
        let answered = self.running.send(number, &read).map_err(io::Error::other)?;
        self.ahead = Some(answered);
        Ok(())
    }
}

impl Read for Sound {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at == self.chunk.len() && !self.over && !buffer.is_empty() {
            if self.ahead.is_none() {
                self.ask_ahead()?;
            }
            let answered = self.ahead.take().map(|ahead| ahead.recv());
            match answered {
                Some(Ok(Reply::Done(bytes))) if bytes.is_empty() => self.over = true,
                Some(Ok(Reply::Done(bytes))) => {
                    (self.chunk, self.at) = (bytes, 0);
                    self.ask_ahead()?;
                }
                Some(Ok(Reply::Failed(why))) => {
                    self.over = true;
                    return Err(io::Error::other(format!("{}: {why}", self.shared.name)));
                }
                _ => {
                    self.over = true;
                    return Err(io::Error::other(self.running.why_gone()));
                }
            }
        }
        let read = buffer.len().min(self.chunk.len() - self.at);
        buffer[..read].copy_from_slice(&self.chunk[self.at..self.at + read]);
        self.at += read;
        Ok(read)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        if !self.running.gone.load(Ordering::Relaxed) {
            let number = self.shared.numbers.fetch_add(1, Ordering::Relaxed);
            // the answer is not waited for
            let _ = self.running.send(number, &Request::Close(self.stream));
        }
    }
}
