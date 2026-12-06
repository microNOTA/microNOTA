// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::expect_used)] // helpers of a test file

//! The words of `SENDING ›` have one source. The device's card (`nota-ui`) and the
//! page's settings section (`nota-web`) draw what `nota_core::settings::sending` says; no
//! crate that draws them holds a copy, so the two cannot drift apart (no crate sees both, so the
//! check is on the source text).

use std::fs;
use std::io;
use std::path::PathBuf;

use nota_core::outlet::answer::{Class, Problem};
use nota_core::outlet::state::{Line, Note, Status};
use nota_core::settings::sending::{
    Day, Hm, OutletCard, Stamp, DROPPED, LAST_DELIVERY, MOMENTS, NOTHING_STOPS, NOW, OUTLET,
    OUTLET_STOPPED_BY, SENT_FOR, STOPPED_BY, TEST_ON_THE_PAGE, TURN_IT_ON,
};
use nota_core::time::{LocalTime, UnixSecs};

fn source(path: &str) -> io::Result<String> {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(path);
    fs::read_to_string(file)
}

/// Every phrase the card says without a stop's own words, and the stops' words themselves.
fn phrases() -> Vec<&'static str> {
    let mut words = vec![SENT_FOR, NOW, NOTHING_STOPS, STOPPED_BY];
    words.extend([
        OUTLET,
        TURN_IT_ON,
        LAST_DELIVERY,
        OUTLET_STOPPED_BY,
        DROPPED,
        TEST_ON_THE_PAGE,
        "On the page",
        "Token refused",
        "URL not found",
        "Certificate refused",
        "Request too large",
        "Answer unreadable",
        "nothing waiting",
        "Yesterday",
        "Today",
    ]);
    words.extend(MOMENTS);
    words.extend([
        "TRANSCRIBE is off",
        "No API key",
        "No saved network",
        "Battery below",
        "Battery saver",
        "No network found",
        "tries again",
    ]);
    words
}

#[test]
fn the_card_and_the_page_hold_no_copy_of_the_words() -> io::Result<()> {
    for file in [
        "ui/src/screens/card.rs",
        "ui/src/strings.rs",
        "web/src/pages/settings.rs",
        "web/src/pages/settings/transcription.rs",
    ] {
        let text = source(file)?;
        // the tests of a file may spell the words out to check what is drawn
        let text = text.split("#[cfg(test)]").next().unwrap_or_default();
        for phrase in phrases() {
            let quoted = format!("\"{phrase}");
            assert!(!text.contains(&quoted), "{file} holds a copy of {phrase:?}");
        }
    }
    Ok(())
}

#[test]
fn both_surfaces_read_the_core_module() -> io::Result<()> {
    for file in [
        "ui/src/screens/card.rs",
        "web/src/pages/settings/transcription.rs",
    ] {
        let text = source(file)?;
        assert!(
            text.contains("nota_core::settings::sending"),
            "{file} reads the shared text"
        );
        assert!(text.contains("MOMENTS"), "{file} draws the three moments");
    }
    Ok(())
}

// --- the outlet's page ---------------------------------------------------

fn local(month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
    LocalTime::new(2026, month, day, hour, minute, 0).expect("a time")
}

fn card(line: Line, note: Note, stamp: Option<Stamp>) -> OutletCard {
    OutletCard {
        status: Status { line, note },
        stamp,
    }
}

fn last(class: Class) -> Note {
    Note::Last {
        at: UnixSecs::new(0),
        class,
    }
}

fn note(card: &OutletCard) -> (&'static str, Vec<String>) {
    let note = card.note().expect("a note");
    (note.head, note.lines)
}

#[test]
fn the_state_line_counts_what_waits() {
    let say = |line| card(line, Note::None, None).state();
    assert_eq!(say(Line::Off), "Off");
    assert_eq!(say(Line::Idle), "On, nothing waiting");
    assert_eq!(say(Line::Waiting(1)), "On, 1 waiting");
    assert_eq!(say(Line::Waiting(12)), "On, 12 waiting");
}

#[test]
fn an_off_outlet_says_where_to_turn_it_on_and_a_new_one_says_nothing() {
    let (head, lines) = note(&card(Line::Off, Note::None, None));
    assert_eq!(
        (head, lines),
        ("TURN IT ON", vec!["On the page".to_string()])
    );
    assert_eq!(card(Line::Idle, Note::None, None).note(), None);
}

#[test]
fn a_problem_is_named_and_points_at_the_test_and_is_never_the_last_delivery() {
    let words = [
        (Problem::Token, "Token refused"),
        (Problem::NotFound, "URL not found"),
        (Problem::Certificate, "Certificate refused"),
        (Problem::TooLarge, "Request too large"),
        (Problem::Unreadable, "Answer unreadable"),
    ];
    for (problem, word) in words {
        let state = card(Line::Waiting(12), Note::Problem(problem), None);
        let (head, lines) = note(&state);
        assert_eq!(head, "STOPPED BY", "{problem:?}");
        assert_eq!(lines, [word, "Test it on the page"], "{problem:?}");
    }
}

#[test]
fn a_gap_counts_the_dropped_events_or_says_some() {
    let say = |gap| note(&card(Line::Waiting(3), Note::Gap(gap), None));
    assert_eq!(
        say(Some(34)),
        ("DROPPED, OUTBOX FULL", vec!["34 events".to_string()])
    );
    assert_eq!(say(Some(1)).1, ["1 event"]);
    assert_eq!(say(None).1, ["Some events"]);
}

#[test]
fn the_last_delivery_has_its_day_and_time_or_leaves_the_time_out() {
    let today = Some(Stamp::of(&local(10, 22, 14, 32), &local(10, 22, 20, 0)));
    let yesterday = Some(Stamp::of(&local(10, 21, 9, 5), &local(10, 22, 0, 10)));
    let older = Some(Stamp::of(&local(10, 21, 18, 40), &local(10, 23, 8, 0)));
    let lines = |class, stamp| note(&card(Line::Idle, last(class), stamp)).1;
    assert_eq!(lines(Class::Delivered, today), ["Today 14:32"]);
    assert_eq!(lines(Class::Delivered, yesterday), ["Yesterday 09:05"]);
    assert_eq!(lines(Class::Delivered, older), ["21 Oct 18:40"]);
    assert_eq!(
        lines(Class::TryAgain, today),
        ["Today 14:32 failed,", "tries again"]
    );
    assert_eq!(
        lines(Class::Problem(Problem::Token), today),
        ["Today 14:32 refused"]
    );
    assert_eq!(lines(Class::Delivered, None), ["Delivered"]);
    assert_eq!(lines(Class::TryAgain, None), ["Failed, tries again"]);
    assert_eq!(
        note(&card(Line::Idle, last(Class::Delivered), today)).0,
        "LAST DELIVERY"
    );
}

#[test]
fn the_day_is_counted_in_calendar_days_not_hours() {
    let now = local(11, 1, 0, 5);
    assert_eq!(Stamp::of(&local(11, 1, 0, 1), &now).day, Day::Today);
    assert_eq!(Stamp::of(&local(10, 31, 23, 59), &now).day, Day::Yesterday);
    let old = Stamp::of(&local(10, 30, 23, 59), &now);
    assert_eq!(old.day, Day::On { day: 30, month: 10 });
    assert_eq!(
        old.at,
        Hm {
            hour: 23,
            minute: 59
        }
    );
    // a delivery dated after now (a clock that moved back) is not "today" or "yesterday"
    let after = Stamp::of(&local(11, 3, 9, 0), &now);
    assert_eq!(after.day, Day::On { day: 3, month: 11 });
}
