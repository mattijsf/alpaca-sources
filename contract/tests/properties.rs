// SPDX-License-Identifier: GPL-3.0-or-later

//! What holds for any answer a source could give, tried with random ones.

use alpaca_sources::wire::{self, Reply, Request};
use alpaca_sources::{
    address, parts, Account, Answer, Group, Kind, Question, Setting, Step, Track, Value,
};
use proptest::prelude::*;

/// A part of a line: any text with no tab and no line end in it.
fn part() -> impl Strategy<Value = String> {
    "[^\t\r\n]{0,24}"
}

proptest! {
    #[test]
    fn any_text_is_read_without_a_panic(text in any::<String>()) {
        let _ = Answer::read(&text);
        let _ = Account::read(&text);
        let _ = Step::read(&text);
    }

    #[test]
    fn who_is_signed_in_is_read_back(who in part()) {
        let said = Account::read(&format!("account\tin\t{who}\n"));
        prop_assert_eq!(said, Account::In(who));
    }

    #[test]
    fn tracks_spelled_as_lines_are_read_back(
        tracks in prop::collection::vec((part(), part(), part(), part(), 0..36_000_000i32), 0..20),
        rest in prop::collection::vec((0..100i32, 0..10i32, 0..3000i32, part(), part()), 20),
        more in any::<bool>(),
    ) {
        let mut text = String::new();
        for ((id, title, artist, album, ms), (number, disc, year, genre, by)) in tracks.iter().zip(&rest) {
            text.push_str(&format!(
                "track\t{id}\t{title}\t{artist}\t{album}\t{ms}\t{number}\t{disc}\t{year}\t{genre}\t{by}\n"
            ));
        }
        if more {
            text.push_str("more\n");
        }
        let answer = Answer::read(&text);
        prop_assert_eq!(answer.more, more);
        prop_assert_eq!(answer.tracks.len(), tracks.len());
        for (read, (id, title, artist, album, ms)) in answer.tracks.iter().zip(&tracks) {
            prop_assert_eq!(&read.id, id);
            prop_assert_eq!(&read.title, title);
            prop_assert_eq!(&read.artist, artist);
            prop_assert_eq!(&read.album, album);
            prop_assert_eq!(read.length_ms, *ms);
        }
        for (read, (number, disc, year, genre, by)) in answer.tracks.iter().zip(&rest) {
            prop_assert_eq!((read.number, read.disc, read.year), (*number, *disc, *year));
            prop_assert_eq!(&read.genre, genre);
            prop_assert_eq!(&read.album_artist, by);
        }
    }

    #[test]
    fn an_address_gives_back_the_source_and_the_track(
        source in "[a-z0-9_.-]{1,16}",
        track in "[^\\x00]{0,40}",
    ) {
        prop_assert_eq!(parts(&address(&source, &track)), Some((source, track)));
    }

    #[test]
    fn answers_written_are_read_back(
        tracks in prop::collection::vec(track(), 0..10),
        groups in prop::collection::vec(group(), 0..10),
        stamp in part(),
        more in any::<bool>(),
        unknown in any::<bool>(),
    ) {
        let answer = Answer { tracks, groups, more, stamp, unknown };
        prop_assert_eq!(Answer::read(&answer.write()), answer);
    }

    #[test]
    fn a_tab_or_a_line_end_in_a_part_is_written_as_a_space(title in "[a-z\t\r\n]{0,12}") {
        let track = Track { id: "t".into(), title: title.clone(), ..Track::default() };
        let read = Answer::read(&Answer { tracks: vec![track], ..Answer::default() }.write());
        prop_assert_eq!(&read.tracks[0].title, &title.replace(['\t', '\r', '\n'], " "));
    }

    #[test]
    fn a_setting_written_is_read_back(setting in setting()) {
        prop_assert_eq!(Setting::read(&setting.line()), vec![setting]);
    }

    #[test]
    fn an_account_and_a_step_written_are_read_back(who in part(), said in "[^\t\r\n]{1,24}") {
        for account in [Account::None, Account::Out, Account::In(who.clone())] {
            prop_assert_eq!(Account::read(&account.write()), account);
        }
        let step = Step::Say(said);
        prop_assert_eq!(Step::read(step.line().strip_suffix('\n').unwrap()), Some(step.clone()));
        let reply = Reply::Step(step);
        prop_assert_eq!(Reply::from(reply.verb(), reply.payload()), Some(reply));
    }

    #[test]
    fn requests_in_frames_are_read_back(request in request(), number in any::<u32>()) {
        let mut bytes = Vec::new();
        wire::write(&mut bytes, number, request.verb(), &request.payload()).unwrap();
        let (read_number, verb, payload) = wire::read(&mut bytes.as_slice()).unwrap().unwrap();
        prop_assert_eq!(read_number, number);
        prop_assert_eq!(Request::from(verb, &payload), Some(request));
    }

    #[test]
    fn replies_in_frames_are_read_back(bytes in prop::collection::vec(any::<u8>(), 0..64), why in part()) {
        for reply in [Reply::Done(bytes.clone()), Reply::Failed(why.clone())] {
            prop_assert_eq!(Reply::from(reply.verb(), reply.payload()), Some(reply));
        }
    }

    #[test]
    fn any_bytes_are_read_as_frames_without_a_panic(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
        let mut input = bytes.as_slice();
        while let Ok(Some((_, verb, payload))) = wire::read(&mut input) {
            let _ = Request::from(verb, &payload);
            let _ = Reply::from(verb, payload);
        }
    }
}

fn number() -> impl Strategy<Value = i32> {
    0..100_000i32
}

fn track() -> impl Strategy<Value = Track> {
    (
        (part(), part(), part(), part(), number()),
        (number(), number(), number(), part(), part(), 0u8..=100),
    )
        .prop_map(
            |(
                (id, title, artist, album, length_ms),
                (number, disc, year, genre, album_artist, rating),
            )| {
                Track {
                    id,
                    title,
                    artist,
                    album,
                    length_ms,
                    number,
                    disc,
                    year,
                    genre,
                    album_artist,
                    rating,
                }
            },
        )
}

fn group() -> impl Strategy<Value = Group> {
    let kinds = [
        Kind::Unsaid,
        Kind::Album,
        Kind::Artist,
        Kind::Playlist,
        Kind::Folder,
        Kind::Genre,
    ];
    (part(), part(), part(), prop::sample::select(kinds.to_vec())).prop_map(
        |(id, name, detail, kind)| Group {
            id,
            name,
            detail,
            kind,
        },
    )
}

fn setting() -> impl Strategy<Value = Setting> {
    let option = ("[^\t\r\n=]{0,8}", part());
    let value = prop_oneof![
        any::<bool>().prop_map(Value::Toggle),
        part().prop_map(Value::Text),
        (part(), prop::collection::vec(option, 1..5))
            .prop_map(|(value, options)| Value::Choice { value, options }),
    ];
    ("[^\t\r\n]{1,12}", part(), value).prop_map(|(id, label, value)| Setting { id, label, value })
}

fn request() -> impl Strategy<Value = Request> {
    // text from the listener may have tabs in it; an id from a source has none
    let words = "[^\r\n]{0,24}";
    let question = prop_oneof![
        part().prop_map(Question::Tracks),
        part().prop_map(Question::Albums),
        Just(Question::Artists),
        Just(Question::Playlists),
        words.prop_map(Question::Search),
        part().prop_map(Question::Track),
        Just(Question::Stamp),
        Just(Question::Folders),
        Just(Question::Genres),
    ];
    prop_oneof![
        Just(Request::Describe),
        (question, any::<u32>()).prop_map(|(q, page)| Request::Ask(q, page)),
        (part(), any::<i32>()).prop_map(|(track, ms)| Request::Open(track, ms)),
        (any::<u32>(), any::<u32>()).prop_map(|(stream, most)| Request::Read(stream, most)),
        any::<u32>().prop_map(Request::Close),
        words.prop_map(Request::Picture),
        Just(Request::Account),
        Just(Request::SignIn),
        any::<u32>().prop_map(Request::Stop),
        Just(Request::SignOut),
        Just(Request::Settings),
        (part(), words).prop_map(|(id, value)| Request::Set(id, value)),
    ]
}
