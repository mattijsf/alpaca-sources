// SPDX-License-Identifier: GPL-3.0-or-later

//! The frames a player and a source that stays running ask and answer in, the same on
//! every transport: a desktop plugin's standard input and output ([`crate::plugin`]), and
//! Android's Binder later.
//!
//! A frame is its length, the request's number, a verb and a payload:
//!
//! ```text
//! length   u32, little-endian: the bytes after it, at least 5
//! request  u32, little-endian: the player's number for the request, which every frame of
//!          its answer carries back
//! verb     u8: a request's (1 to 12) or an answer's (100 to 102)
//! payload  the rest: parts with tabs between, or bytes of sound or a picture
//! ```
//!
//! The requests' payloads:
//!
//! ```text
//! 1  describe   nothing                 lines: api<TAB>1.1, name<TAB>what it is called
//! 2  ask        kind, page, id          the answer's lines (see the crate's top)
//! 3  open       milliseconds, track     the number of a stream of the track's sound
//! 4  read       stream, most bytes      up to that many bytes; none once it is over
//! 5  close      stream                  nothing
//! 6  picture    track or album          a PNG or a JPEG file
//! 7  account    nothing                 an account line, or nothing
//! 8  sign in    nothing                 steps, then nothing
//! 9  stop       a sign-in's request     nothing
//! 10 sign out   nothing                 nothing
//! 11 settings   nothing                 setting lines
//! 12 set        id, value               nothing
//! 13 detail     track                   TrackDetail lines
//! 14 artwork    track, art_id           raw image bytes
//! 15 update     track, TrackEdit lines  refreshed TrackDetail lines
//! ```
//!
//! The player numbers its requests and may have many waiting at once; the source answers
//! each when it is done, in any order. Every request is answered once with [`Reply::Done`]
//! or [`Reply::Failed`]; a sign-in says its steps first ([`Reply::Step`]).
//!
//! ```
//! use alpaca_sources::wire::{self, Request};
//! use alpaca_sources::Question;
//!
//! let mut bytes = Vec::new();
//! let asked = Request::Ask(Question::Search("blue".into()), 2);
//! wire::write(&mut bytes, 7, asked.verb(), &asked.payload()).unwrap();
//! let (number, verb, payload) = wire::read(&mut bytes.as_slice()).unwrap().unwrap();
//! assert_eq!(number, 7);
//! assert_eq!(Request::from(verb, &payload), Some(asked));
//! ```

use std::io::{self, Read, Write};

use crate::{Question, Step};

/// The largest frame read, in bytes: a page of an answer, a picture or a piece of sound
/// fits many times over.
pub const LARGEST: usize = 32 * 1024 * 1024;

/// What the player asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The source's name and the version of the contract it answers to, as lines:
    /// `api<TAB>1.1` and `name<TAB>…`.
    Describe,
    /// A page of an answer, the first being 0.
    Ask(Question, u32),
    /// The sound of a track from a point in milliseconds: the answer is the number of the
    /// stream it is read from.
    Open(String, i32),
    /// Up to this many bytes of a stream's sound; none when it is over.
    Read(u32, u32),
    /// The stream is not read any more.
    Close(u32),
    /// The picture of a track, or of an album by its id.
    Picture(String),
    /// Who is signed in, as an `account` line; nothing from a source with no accounts.
    Account,
    /// Signs the listener in: each step is said, then it is done or failed.
    SignIn,
    /// The sign-in that is the request of this number gives up.
    Stop(u32),
    /// Signs the listener out.
    SignOut,
    /// What the listener can set, as `setting` lines.
    Settings,
    /// Sets a setting to a value.
    Set(String, String),
    /// Rich metadata, lyrics, artwork slots, technical specs and edit capabilities of a track.
    Detail(String),
    /// Artwork bytes for a track and slot id.
    Artwork(String, String),
    /// Applies a serialized [`crate::TrackEdit`] to a track and returns refreshed [`crate::TrackDetail`].
    Update(String, String),
}

impl Request {
    /// The request's verb.
    pub fn verb(&self) -> u8 {
        match self {
            Request::Describe => 1,
            Request::Ask(..) => 2,
            Request::Open(..) => 3,
            Request::Read(..) => 4,
            Request::Close(_) => 5,
            Request::Picture(_) => 6,
            Request::Account => 7,
            Request::SignIn => 8,
            Request::Stop(_) => 9,
            Request::SignOut => 10,
            Request::Settings => 11,
            Request::Set(..) => 12,
            Request::Detail(_) => 13,
            Request::Artwork(..) => 14,
            Request::Update(..) => 15,
        }
    }

    /// The request's payload: its parts with tabs between. A part that is text from the
    /// listener or the source (an id, words to look for, a value) comes last, so a tab in
    /// it stays.
    pub fn payload(&self) -> Vec<u8> {
        let text = match self {
            Request::Ask(question, page) => {
                let (kind, id) = question.words();
                format!("{kind}\t{page}\t{id}")
            }
            Request::Open(track, from_ms) => format!("{from_ms}\t{track}"),
            Request::Read(stream, most) => format!("{stream}\t{most}"),
            Request::Close(number) | Request::Stop(number) => number.to_string(),
            Request::Picture(track) => track.clone(),
            Request::Set(id, value) => format!("{id}\t{value}"),
            Request::Detail(track) => track.clone(),
            Request::Artwork(track, art_id) => format!("{track}\t{art_id}"),
            Request::Update(track, edit) => format!("{track}\n{edit}"),
            Request::Describe
            | Request::Account
            | Request::SignIn
            | Request::SignOut
            | Request::Settings => String::new(),
        };
        text.into_bytes()
    }

    /// The request a verb and a payload say; `None` for a verb not known, or a payload
    /// that is not what the verb needs. A question of a kind not known is
    /// [`Request::Ask`] of nothing: see [`Request::unknown_kind`].
    pub fn from(verb: u8, payload: &[u8]) -> Option<Request> {
        let text = std::str::from_utf8(payload).ok()?;
        if verb == 15 {
            let (track, edit) = text.split_once('\n')?;
            return Some(Request::Update(track.to_string(), edit.to_string()));
        }
        let mut parts = text.splitn(if matches!(verb, 12 | 14) { 2 } else { 3 }, '\t');
        let mut part = || parts.next().unwrap_or("");
        Some(match verb {
            1 => Request::Describe,
            2 => {
                let (kind, page, id) = (part(), part(), part());
                Request::Ask(Question::from_words(kind, id)?, page.parse().ok()?)
            }
            3 => {
                let from_ms = part().parse().ok()?;
                Request::Open(part().to_string(), from_ms)
            }
            4 => Request::Read(part().parse().ok()?, part().parse().ok()?),
            5 => Request::Close(text.parse().ok()?),
            6 => Request::Picture(text.to_string()),
            7 => Request::Account,
            8 => Request::SignIn,
            9 => Request::Stop(text.parse().ok()?),
            10 => Request::SignOut,
            11 => Request::Settings,
            12 => Request::Set(part().to_string(), part().to_string()),
            13 => Request::Detail(text.to_string()),
            14 => Request::Artwork(part().to_string(), part().to_string()),
            _ => return None,
        })
    }

    /// Whether a request that [`Request::from`] does not read is a question of a kind this
    /// side does not know: one newer than it, to be answered `unknown`.
    pub fn unknown_kind(verb: u8, payload: &[u8]) -> bool {
        verb == 2
            && std::str::from_utf8(payload).is_ok_and(|text| {
                let kind = text.split('\t').next().unwrap_or("");
                Question::from_words(kind, "").is_none()
            })
    }
}

/// What the source answers to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Done: the lines or the bytes of the answer, none where the request wants none.
    Done(Vec<u8>),
    /// Failed, and why, in words for the listener.
    Failed(String),
    /// A step of a sign-in.
    Step(Step),
}

impl Reply {
    /// The answer's verb.
    pub fn verb(&self) -> u8 {
        match self {
            Reply::Done(_) => 100,
            Reply::Failed(_) => 101,
            Reply::Step(_) => 102,
        }
    }

    /// The answer's payload.
    pub fn payload(&self) -> Vec<u8> {
        match self {
            Reply::Done(bytes) => bytes.clone(),
            Reply::Failed(why) => why.clone().into_bytes(),
            Reply::Step(step) => {
                let line = step.line();
                line.strip_suffix('\n').unwrap_or(&line).as_bytes().to_vec()
            }
        }
    }

    /// The answer a verb and a payload say; `None` for a verb not known or a step that is
    /// not one.
    pub fn from(verb: u8, payload: Vec<u8>) -> Option<Reply> {
        match verb {
            100 => Some(Reply::Done(payload)),
            101 => Some(Reply::Failed(
                String::from_utf8_lossy(&payload).into_owned(),
            )),
            102 => Step::read(&String::from_utf8_lossy(&payload)).map(Reply::Step),
            _ => None,
        }
    }
}

/// Writes one frame: the request's `number`, the `verb` and the `payload`.
///
/// # Errors
/// When the frame cannot be written, or its payload is larger than [`LARGEST`].
pub fn write(out: &mut impl Write, number: u32, verb: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > LARGEST {
        return Err(io::Error::other("the frame is too large"));
    }
    let length = (payload.len() + 5) as u32;
    let mut frame = Vec::with_capacity(payload.len() + 9);
    frame.extend(length.to_le_bytes());
    frame.extend(number.to_le_bytes());
    frame.push(verb);
    frame.extend(payload);
    out.write_all(&frame)?;
    out.flush()
}

/// Reads one frame: the request's number, the verb and the payload; `None` where the input
/// ends before a frame starts.
///
/// # Errors
/// When the input fails or ends inside a frame, or a frame is shorter than its header or
/// larger than [`LARGEST`].
pub fn read(input: &mut impl Read) -> io::Result<Option<(u32, u8, Vec<u8>)>> {
    let mut length = [0u8; 4];
    match input.read_exact(&mut length) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let length = u32::from_le_bytes(length) as usize;
    if !(5..=LARGEST + 5).contains(&length) {
        return Err(io::Error::other(format!("a frame of {length} bytes")));
    }
    let mut header = [0u8; 5];
    input.read_exact(&mut header)?;
    let number = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let mut payload = vec![0u8; length - 5];
    input.read_exact(&mut payload)?;
    Ok(Some((number, header[4], payload)))
}
