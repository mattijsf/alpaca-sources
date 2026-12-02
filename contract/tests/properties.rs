// SPDX-License-Identifier: GPL-3.0-or-later

//! What holds for any answer a source could give, tried with random ones.

use alpaca_sources::{address, parts, Account, Answer, Step};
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
}
