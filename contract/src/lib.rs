// SPDX-License-Identifier: GPL-3.0-or-later

//! Music from somewhere else than a file or a radio stream: a source. A source says what it
//! has, a page at a time, and hands over a track's sound as plain samples, which the player
//! runs through the same chain as a file: the equalizer, the effects, the volume, the
//! visualizer.
//!
//! This crate is the contract, the same on every system: what can be asked ([`Question`]),
//! what comes back ([`Answer`], [`Track`], [`Group`]), how an answer is spelled as text
//! ([`Answer::read`]), a track's address in a playlist ([`address`], [`parts`]) and what the
//! player needs of a source ([`MusicSource`]). How a source is reached is a transport, and
//! each system has its own; a source is never part of the app, it is registered with it.
//!
//! With the feature `program`, which is on unless switched off, the desktop has two
//! transports: [`plugin`], a source that is a program that stays running and is asked in
//! [`wire`] frames, and [`program`], a program started for each question and each track.
//!
//! An answer is lines of text, the parts with tabs between:
//!
//! ```text
//! track<TAB>id<TAB>title<TAB>artist<TAB>album<TAB>milliseconds<TAB>number<TAB>disc<TAB>year<TAB>genre<TAB>album artist
//! group<TAB>id<TAB>name<TAB>detail<TAB>kind
//! stamp<TAB>text    (the answer to a question for the source's stamp)
//! more              (when another page follows)
//! unknown           (the source does not know the question)
//! ```
//!
//! A `track` line may end after its title or after any later part: what is left off is not
//! known. The number is the track's on its album, and the album artist says who the album
//! is by where that is not the track's artist, as on a compilation. A Media Library files a
//! source's tracks by these parts, beside the listener's files.
//!
//! A `group` line may end after its name. Its kind is `album`, `artist`, `playlist`,
//! `folder` or `genre`. A question for albums, artists, playlists, folders or genres says
//! the kind of its groups already; the answer to a search has groups of several kinds, and
//! there a group that names no kind is passed over. An album's detail is who it is by.
//!
//! Folders ([`Question::Folders`]) and genres ([`Question::Genres`]) are for a source that
//! files its tracks so: a folder's name is its path from the top, a genre's its name, and
//! the detail of each how many tracks it holds. Asked for a folder's tracks by its id, a
//! source says those in it and not those in folders below it.
//!
//! A question a source does not know, as one newer than the source, is answered with
//! `unknown`: the player then leaves out what needs it. So a new kind of question does not
//! change the contract's major [`Version`]; only a change an older source or player would
//! read wrongly does.
//!
//! The artists a source lists ([`Question::Artists`]) are those the listener keeps there,
//! as a service has artists one follows: a Media Library shows them among the artists of
//! the tracks, and asks for one's albums ([`Question::Albums`]) and for what it plays
//! ([`Question::Tracks`]) by its id when it is picked. A source with nothing of the kind
//! answers nothing.
//!
//! A track's sound is 16-bit samples, two channels, 44,100 a second, the low byte first.
//! A track's picture, the cover of its album, is a PNG or a JPEG file as it is. An
//! album a source named as a group is asked for its picture by the group's id, the same
//! way: a Media Library shows the cover of an album it holds no track of. So an album's
//! id is not also a track's: a source whose ids are numbers of each kind says the kind
//! in the id.
//!
//! A source that can tell cheaply whether what it has changed says a stamp
//! ([`Question::Stamp`]): any text, the same for as long as all its tracks are as they
//! were. A Media Library then lists the source again only when the stamp is another.
//!
//! A source may have accounts ([`account`]): the listener signs in to it from the player,
//! and until then it lists and plays nothing. A source with none is asked as before.
//!
//! A source may have settings ([`settings`]): what the listener can set of it, which the
//! player shows with the source and the source keeps.
//!
//! This crate depends on no other crate of Alpaca. Without `program` it opens no file and
//! starts no program, and builds for every system.
//!
//! Reading an answer, and a track's address in a playlist:
//!
//! ```
//! use alpaca_sources::{address, parts, Answer};
//!
//! let answer = Answer::read("track\tt1\tA Song\tSomebody\tAn Album\t183000\t4\t1\t1999\nmore\n");
//! assert_eq!(answer.tracks[0].title, "A Song");
//! assert_eq!(answer.tracks[0].length_ms, 183_000);
//! assert_eq!((answer.tracks[0].number, answer.tracks[0].year), (4, 1999));
//! assert!(answer.more);
//!
//! let at = address("tones", "t1");
//! assert_eq!(parts(&at), Some(("tones".to_string(), "t1".to_string())));
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod account;
pub mod info;
#[cfg(feature = "program")]
pub mod plugin;
#[cfg(feature = "program")]
pub mod program;
pub mod settings;
pub mod wire;
pub use account::{is_web, Account, Field, Step};
pub use info::{
    ArtworkData, ArtworkRef, ArtworkRole, EditCapabilities, LyricsInfo, SyncedLine, TechnicalInfo,
    TrackDetail, TrackEdit, TrackStats,
};
#[cfg(feature = "program")]
pub use plugin::PluginSource;
#[cfg(feature = "program")]
pub use program::{find, ProgramSource};
pub use settings::{Setting, Value};

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The version of the contract this crate is: a source of the same major version is
/// asked, of another not at all.
pub const VERSION: Version = Version { major: 1, minor: 4 };
/// The sample rate of a source's sound.
pub const SAMPLE_RATE: u32 = 44_100;
/// What a playlist entry of a source starts with, before the source's id, a slash and the
/// track's id.
pub const SCHEME: &str = "source:";

/// One track a source has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    /// What the source knows it by.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Who plays it; empty when not known.
    pub artist: String,
    /// The album it is on; empty when not known.
    pub album: String,
    /// How long it is, in milliseconds; 0 when not known.
    pub length_ms: i32,
    /// Its number on the album; 0 when not known.
    pub number: i32,
    /// The disc of the album it is on; 0 when not known.
    pub disc: i32,
    /// The year it came out; 0 when not known.
    pub year: i32,
    /// Its genre; empty when not known.
    pub genre: String,
    /// Who the album is by, where that is not the track's artist; empty when not said.
    pub album_artist: String,
    /// Listener rating on a 0..=100 scale; 0 when unrated or unknown.
    pub rating: u8,
}

/// What a [`Group`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    /// Not said: what was asked says it.
    #[default]
    Unsaid,
    /// An album.
    Album,
    /// An artist.
    Artist,
    /// A playlist.
    Playlist,
    /// A folder the source files tracks in.
    Folder,
    /// A genre.
    Genre,
}

impl Kind {
    /// The word a `group` line names the kind with; empty for [`Kind::Unsaid`].
    pub fn word(self) -> &'static str {
        match self {
            Kind::Unsaid => "",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Playlist => "playlist",
            Kind::Folder => "folder",
            Kind::Genre => "genre",
        }
    }

    /// The kind a `group` line names with `word`; [`Kind::Unsaid`] for any other word.
    pub fn of(word: &str) -> Kind {
        match word {
            "album" => Kind::Album,
            "artist" => Kind::Artist,
            "playlist" => Kind::Playlist,
            "folder" => Kind::Folder,
            "genre" => Kind::Genre,
            _ => Kind::Unsaid,
        }
    }
}

impl Track {
    /// The track as a `track` line, ending in a line break; what is not known is left off
    /// its end.
    pub fn line(&self) -> String {
        let number = |n: i32| if n == 0 { String::new() } else { n.to_string() };
        let mut parts = vec![
            "track".to_string(),
            self.id.clone(),
            self.title.clone(),
            self.artist.clone(),
            self.album.clone(),
            number(self.length_ms),
            number(self.number),
            number(self.disc),
            number(self.year),
            self.genre.clone(),
            self.album_artist.clone(),
            number(i32::from(self.rating.min(100))),
        ];
        while parts.len() > 3 && parts.last().is_some_and(String::is_empty) {
            parts.pop();
        }
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        line(&parts)
    }
}

/// Something that holds tracks: an album, an artist, a playlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Group {
    /// What the source knows it by.
    pub id: String,
    /// Its name.
    pub name: String,
    /// A word more about it: an album's artist, how many tracks.
    pub detail: String,
    /// What it is, where the source said so.
    pub kind: Kind,
}

impl Group {
    /// The group as a `group` line, ending in a line break.
    pub fn line(&self) -> String {
        let parts = [
            "group",
            &self.id,
            &self.name,
            &self.detail,
            self.kind.word(),
        ];
        let end = if self.kind == Kind::Unsaid { 4 } else { 5 };
        line(&parts[..end])
    }
}

/// `parts` with tabs between and a line break after: a tab or a line break in a part is a
/// space, so that the line reads back as written.
pub(crate) fn line(parts: &[&str]) -> String {
    let mut text = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            text.push('\t');
        }
        text.extend(part.chars().map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        }));
    }
    text.push('\n');
    text
}

/// What a source is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// The tracks of the group with this id; every track with an empty one.
    Tracks(String),
    /// The albums of the artist with this id; the source's albums with an empty one.
    Albums(String),
    /// The artists the listener keeps at the source, whether or not a track of theirs
    /// is among its tracks.
    Artists,
    /// The playlists.
    Playlists,
    /// What matches these words.
    Search(String),
    /// The track with this id.
    Track(String),
    /// The source's stamp: a text that stays the same while all the source has is as it
    /// was. A source with no such text answers nothing.
    Stamp,
    /// The folders that hold tracks: their tracks are asked for by a folder's id.
    Folders,
    /// The genres the tracks have: their tracks are asked for by a genre's id.
    Genres,
}

impl Question {
    /// The question spelled with `kind` and `id`, as [`Question::words`] spells it; `None`
    /// for a kind not known.
    pub fn from_words(kind: &str, id: &str) -> Option<Question> {
        let id = id.to_string();
        Some(match kind {
            "tracks" => Question::Tracks(id),
            "albums" => Question::Albums(id),
            "artists" => Question::Artists,
            "playlists" => Question::Playlists,
            "search" => Question::Search(id),
            "track" => Question::Track(id),
            "stamp" => Question::Stamp,
            "folders" => Question::Folders,
            "genres" => Question::Genres,
            _ => return None,
        })
    }

    /// The kind and the id the question is spelled with, the same for every transport.
    pub fn words(&self) -> (&'static str, &str) {
        match self {
            Question::Tracks(id) => ("tracks", id),
            Question::Albums(id) => ("albums", id),
            Question::Artists => ("artists", ""),
            Question::Playlists => ("playlists", ""),
            Question::Search(words) => ("search", words),
            Question::Track(id) => ("track", id),
            Question::Stamp => ("stamp", ""),
            Question::Folders => ("folders", ""),
            Question::Genres => ("genres", ""),
        }
    }
}

/// One page of what a source has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    /// The tracks on the page.
    pub tracks: Vec<Track>,
    /// The groups on the page.
    pub groups: Vec<Group>,
    /// Whether another page follows.
    pub more: bool,
    /// The source's stamp, in the answer to [`Question::Stamp`]; empty when it has none.
    pub stamp: String,
    /// Whether the source does not know the question: the player leaves out what needs it.
    pub unknown: bool,
}

impl Answer {
    /// The answer of a source that does not know the question.
    pub fn unknown() -> Answer {
        Answer {
            unknown: true,
            ..Answer::default()
        }
    }

    /// The answer as lines, as [`Answer::read`] reads them back.
    ///
    /// ```
    /// use alpaca_sources::{Answer, Track};
    ///
    /// let answer = Answer {
    ///     tracks: vec![Track { id: "t1".into(), title: "A\tSong".into(), ..Track::default() }],
    ///     more: true,
    ///     ..Answer::default()
    /// };
    /// let read = Answer::read(&answer.write());
    /// assert_eq!(read.tracks[0].title, "A Song");
    /// assert!(read.more);
    /// ```
    pub fn write(&self) -> String {
        let mut text = String::new();
        if self.unknown {
            text.push_str("unknown\n");
        }
        for track in &self.tracks {
            text.push_str(&track.line());
        }
        for group in &self.groups {
            text.push_str(&group.line());
        }
        if !self.stamp.is_empty() {
            text.push_str(&line(&["stamp", &self.stamp]));
        }
        if self.more {
            text.push_str("more\n");
        }
        text
    }

    /// The answer in the lines a program source wrote: a `track`, a `group`, a `stamp`,
    /// `more` or `unknown` a line.
    /// A line that is none of these is passed over.
    pub fn read(text: &str) -> Answer {
        let mut answer = Answer::default();
        for line in text.lines() {
            let parts: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            let part = |n: usize| parts.get(n).copied().unwrap_or("").to_string();
            let number = |n: usize| parts.get(n).and_then(|p| p.parse().ok()).unwrap_or(0);
            match parts.first().copied() {
                Some("track") if parts.len() >= 3 => answer.tracks.push(Track {
                    id: part(1),
                    title: part(2),
                    artist: part(3),
                    album: part(4),
                    length_ms: number(5),
                    number: number(6),
                    disc: number(7),
                    year: number(8),
                    genre: part(9),
                    album_artist: part(10),
                    rating: number(11).clamp(0, 100) as u8,
                }),
                Some("group") if parts.len() >= 3 => answer.groups.push(Group {
                    id: part(1),
                    name: part(2),
                    detail: part(3),
                    kind: Kind::of(&part(4)),
                }),
                Some("stamp") => answer.stamp = part(1),
                Some("more") => answer.more = true,
                Some("unknown") => answer.unknown = true,
                _ => {}
            }
        }
        answer
    }
}

/// A version of the contract: the major part changes when an older source or player would
/// read the new one wrongly, the minor part when something is added that it may leave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Changes with what an older side would read wrongly.
    pub major: u32,
    /// Changes with what an older side may leave out.
    pub minor: u32,
}

impl Version {
    /// The version spelled `text`: a major part, and a dot and a minor part or not, as `1`
    /// or `1.1`. `None` for anything else.
    ///
    /// ```
    /// use alpaca_sources::Version;
    ///
    /// assert_eq!(Version::read("1.1"), Some(Version { major: 1, minor: 1 }));
    /// assert_eq!(Version::read("2"), Some(Version { major: 2, minor: 0 }));
    /// assert_eq!(Version::read("one"), None);
    /// ```
    pub fn read(text: &str) -> Option<Version> {
        let (major, minor) = text.trim().split_once('.').unwrap_or((text.trim(), "0"));
        Some(Version {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    /// Whether a source of this version is asked by a player of [`VERSION`]: when their
    /// major parts are the same.
    pub fn is_asked(self) -> bool {
        self.major == VERSION.major
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Where the player fetches a track's encoded audio itself over HTTP(S).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamAddress {
    /// The `http://` or `https://` address to fetch.
    pub url: String,
    /// Optional HTTP headers to send with each request.
    pub headers: Vec<(String, String)>,
    /// File extension hint (such as `"mp3"` or `"flac"`), empty when not known.
    pub extension: String,
    /// Whether the server already started the stream at the requested time, as for a
    /// transcoded stream with a time offset, so the player plays from byte 0 rather
    /// than seeking into it.
    pub sought: bool,
}

/// How a source hands over a track's sound.
pub enum Sound {
    /// Plain 16-bit stereo samples at [`SAMPLE_RATE`] (44,100 Hz), low byte first.
    Pcm(Box<dyn Read + Send>),
    /// An HTTP(S) address the player fetches and decodes itself, seeking by byte range.
    Stream(StreamAddress),
}

/// What the player needs of a source.
pub trait MusicSource: Send + Sync {
    /// What the source is known by: the first part of its tracks' places in the playlist.
    fn id(&self) -> &str;
    /// What it is called.
    fn name(&self) -> &str;
    /// One page of what it has, the first being 0; or why it cannot say.
    ///
    /// # Errors
    /// Says why the source could not answer.
    fn ask(&self, question: &Question, page: u32) -> Result<Answer, String>;
    /// The sound of `track` from `from_ms` on: 16-bit samples, two channels, 44,100 a second,
    /// the low byte first, until the track is over. Dropping the reader ends it. A source
    /// that gives a [`StreamAddress`] overrides [`MusicSource::sound`] instead.
    ///
    /// # Errors
    /// Says why the track's sound could not be opened.
    fn audio(&self, _track: &str, _from_ms: i32) -> Result<Box<dyn Read + Send>, String> {
        Err(format!("{} gives no plain audio", self.name()))
    }
    /// The sound of `track` from `from_ms` on: plain samples or an HTTP(S) stream address.
    /// Defaults to [`MusicSource::audio`].
    ///
    /// # Errors
    /// Says why the track's sound could not be opened.
    fn sound(&self, track: &str, from_ms: i32) -> Result<Sound, String> {
        self.audio(track, from_ms).map(Sound::Pcm)
    }
    /// The picture of `track`, the cover of the album it is on: a PNG or a JPEG file's
    /// bytes. `track` may also be the id of an album the source named as a group: the
    /// picture is that album's cover. A source need not have pictures.
    ///
    /// # Errors
    /// Says why there is no picture: the source has none, as a rule.
    fn picture(&self, track: &str) -> Result<Vec<u8>, String> {
        Err(format!("{} has no picture of {track}", self.name()))
    }
    /// How the listener stands with the source's account. A source need not have
    /// accounts.
    fn account(&self) -> Account {
        Account::None
    }
    /// Fields the listener fills in to sign in, in order. Empty for a source that signs in
    /// through a browser page or has no accounts.
    fn sign_in_fields(&self) -> Vec<Field> {
        Vec::new()
    }
    /// Signs the listener in with values for [`MusicSource::sign_in_fields`], keyed by
    /// each field's [`Field::id`].
    ///
    /// # Errors
    /// Says why sign-in failed, in words for the listener.
    fn sign_in_with(&self, _values: &[(String, String)]) -> Result<(), String> {
        Err(format!("{} does not take sign-in fields", self.name()))
    }
    /// Signs the listener in, which may take as long as the listener does: each thing
    /// the source says on the way goes to `told`, and it gives up once `stop` is set.
    ///
    /// # Errors
    /// Says why nobody was signed in: the source's own words, for the listener.
    fn sign_in(&self, stop: &AtomicBool, told: &mut dyn FnMut(Step)) -> Result<(), String> {
        let _ = (stop, told);
        Err(format!("{} has no accounts", self.name()))
    }
    /// Signs the listener out: the source forgets who was signed in.
    ///
    /// # Errors
    /// Says why it could not.
    fn sign_out(&self) -> Result<(), String> {
        Err(format!("{} has no accounts", self.name()))
    }

    /// What the listener can set of the source, each with the value it has; nothing for
    /// a source with no settings.
    ///
    /// # Errors
    /// Says why the source could not say just now: what it said before still holds.
    fn settings(&self) -> Result<Vec<Setting>, String> {
        Ok(Vec::new())
    }

    /// Sets the setting `id` to `value`, spelled as [`Value::spelled`] spells it. The
    /// source keeps it.
    ///
    /// # Errors
    /// Says why it could not, in words for the listener.
    fn set(&self, _id: &str, _value: &str) -> Result<(), String> {
        Err(format!("{} has no settings", self.name()))
    }

    /// Detailed metadata, technical specs, lyrics, artwork slots, stats, and edit
    /// capabilities for `track`.
    ///
    /// Defaults to querying [`Question::Track`] so existing sources still provide basic info
    /// without overriding this method.
    ///
    /// # Errors
    /// Says why the track's detail could not be loaded.
    fn track_detail(&self, track: &str) -> Result<TrackDetail, String> {
        let answer = self.ask(&Question::Track(track.to_string()), 0)?;
        let found = answer
            .tracks
            .into_iter()
            .next()
            .ok_or_else(|| format!("{} has no track {track}", self.name()))?;
        let mut detail = TrackDetail::from_track(found);
        detail.artworks.push(ArtworkRef {
            id: "front".into(),
            role: ArtworkRole::FrontCover,
            ..ArtworkRef::default()
        });
        Ok(detail)
    }

    /// Fetches artwork bytes for slot `art_id` of `track` (where `art_id` comes from
    /// [`TrackDetail::artworks`]). Defaults to [`MusicSource::picture`] for the primary cover.
    ///
    /// # Errors
    /// Says why the artwork could not be fetched.
    fn artwork(&self, track: &str, art_id: &str) -> Result<ArtworkData, String> {
        if art_id.is_empty() || art_id == "front" || art_id == "primary" {
            let bytes = self.picture(track)?;
            Ok(ArtworkData {
                mime: sniff_image_mime(&bytes).to_string(),
                bytes,
            })
        } else {
            Err(format!("{} has no artwork slot {art_id}", self.name()))
        }
    }

    /// Applies `edit` to `track` on the source and returns the refreshed [`TrackDetail`].
    /// Sources that are read-only keep the default error implementation.
    ///
    /// # Errors
    /// Says why the track could not be updated.
    fn update_track(&self, _track: &str, _edit: &TrackEdit) -> Result<TrackDetail, String> {
        Err(format!("{} does not support editing metadata", self.name()))
    }
}

/// Guesses `"image/png"`, `"image/jpeg"`, `"image/webp"`, or `"image/gif"` from magic bytes.
pub fn sniff_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else {
        ""
    }
}

/// The place in the playlist of `track` of the source `source`.
pub fn address(source: &str, track: &str) -> PathBuf {
    PathBuf::from(format!("{SCHEME}{source}/{track}"))
}

/// The source's id and the track's id of a place in the playlist; `None` for a file or a
/// radio stream.
pub fn parts(location: &Path) -> Option<(String, String)> {
    let text = location.to_string_lossy();
    let (source, track) = text.strip_prefix(SCHEME)?.split_once('/')?;
    Some((source.to_string(), track.to_string()))
}
