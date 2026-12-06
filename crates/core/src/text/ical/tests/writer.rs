// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The iCalendar writer: folding at 75 octets, escaping, a new object read back by the reader, and the fields it may hold.

use super::back::{assert_says, items, master};
use super::*;
use crate::data::ics::Zone;
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;
use write::{create, fold, Alarm, End, Error as WriteError, Kind, Ours, Time};

pub(super) const NOW: i64 = 1_795_000_000;
pub(super) const BERLIN: Zone = Zone::Named("Europe/Berlin");

pub(super) fn day(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

pub(super) fn at(y: u16, m: u8, d: u8, h: u8, mi: u8, zone: Zone) -> Time {
    Time::at(day(y, m, d), Clock::new(h, mi).unwrap(), zone)
}

/// An `Ours` of `kind` with nothing set.
pub(super) fn bare(kind: Kind) -> Ours<'static> {
    Ours {
        kind,
        title: "",
        notes: "",
        place: "",
        start: None,
        end: End::None,
        due: None,
        priority: 0,
        tags: &[],
        alarms: &[],
        done: false,
        done_at: None,
    }
}

pub(super) fn event_at(title: &str, start: Time) -> Ours<'_> {
    Ours {
        title,
        start: Some(start),
        ..bare(Kind::Event)
    }
}

fn unfolded(text: &str, eol: &str) -> Vec<String> {
    let body = text.strip_suffix(eol).unwrap_or(text);
    let mut out: Vec<String> = Vec::new();
    for physical in body.split(eol) {
        assert!(
            physical.len() <= 75,
            "{} octets: {physical:?}",
            physical.len()
        );
        match physical.strip_prefix(' ') {
            Some(more) => out.last_mut().expect("a line to continue").push_str(more),
            None => out.push(physical.to_owned()),
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn a_folded_line_has_physical_lines_of_at_most_75_octets_and_unfolds_to_itself(
        content in "[A-Za-z][ -~é€😀]{0,400}",
        lf in any::<bool>(),
    ) {
        let eol = if lf { "\n" } else { "\r\n" };
        let mut out = String::new();
        fold(&mut out, &content, eol);
        prop_assert!(out.ends_with(eol));
        prop_assert_eq!(unfolded(&out, eol), vec![content.clone()]);
        prop_assert!(!lf || !out.contains('\r'));
    }
}

#[test]
fn the_fold_counts_the_continuation_space_and_never_cuts_a_character() {
    let mut out = String::new();
    fold(&mut out, &"a".repeat(75), "\r\n");
    assert_eq!(out, format!("{}\r\n", "a".repeat(75)));
    out.clear();
    fold(&mut out, &"a".repeat(76), "\r\n");
    assert_eq!(out, format!("{}\r\n a\r\n", "a".repeat(75)));
    out.clear();
    // 74 octets and a 3-octet character: it does not fit the first line
    fold(&mut out, &format!("{}€", "a".repeat(74)), "\r\n");
    assert_eq!(out, format!("{}\r\n €\r\n", "a".repeat(74)));
    // a continuation line holds 74 characters of content
    out.clear();
    fold(&mut out, &"b".repeat(75 + 74 + 1), "\r\n");
    let lines: Vec<&str> = out.trim_end().split("\r\n").collect();
    assert_eq!(
        lines.iter().map(|l| l.len()).collect::<Vec<_>>(),
        [75, 75, 2]
    );
}

#[test]
fn a_new_event_reads_back_with_its_zone_and_without_people() {
    let tags = vec!["work".to_owned(), "a, b".to_owned()];
    let alarms = [Alarm::Before(15), Alarm::At(UnixSecs::new(1_800_000_000))];
    let ours = Ours {
        notes: "line one\nline two; with, specials \\",
        place: "Café Zürich",
        end: End::At(at(2026, 11, 10, 10, 30, BERLIN)),
        tags: &tags,
        alarms: &alarms,
        ..event_at("Planning ✓", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let object = create(&ours, "key-1@nota", UnixSecs::new(NOW)).unwrap();
    assert!(object.ends_with("END:VCALENDAR\r\n"));
    assert_eq!(object.matches('\n').count(), object.matches("\r\n").count());
    let (all, zones) = items(object.as_bytes());
    assert_eq!(all.len(), 1);
    assert_says(&all[0], &zones, &ours);
    assert_eq!(all[0].text("UID").as_deref(), Some("key-1@nota"));
    assert_eq!(all[0].text("SEQUENCE").as_deref(), Some("0"));
    assert!(object.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\n"));
    assert!(object.contains("DTSTART;TZID=Europe/Berlin:20261110T090000\r\n"));
    for people in ["ATTENDEE", "ORGANIZER"] {
        assert!(!object.contains(people));
    }
}

#[test]
fn a_new_task_reads_back_done_with_its_time() {
    let tags = vec!["home".to_owned()];
    let done_at = UnixSecs::new(1_794_000_000);
    let ours = Ours {
        kind: Kind::Todo,
        title: "Buy stamps",
        notes: "ten",
        due: Some(Time::day(day(2026, 11, 12))),
        priority: 5,
        tags: &tags,
        done: true,
        done_at: Some(done_at),
        ..bare(Kind::Todo)
    };
    let object = create(&ours, "key-2@nota", UnixSecs::new(NOW)).unwrap();
    let (all, zones) = items(object.as_bytes());
    assert_says(&all[0], &zones, &ours);
    assert!(object.contains("DUE;VALUE=DATE:20261112\r\n"));
    assert!(object.contains("PRIORITY:1\r\n"));
    assert!(object.contains("STATUS:COMPLETED\r\n"));
    assert!(object.contains("COMPLETED:"));
    assert!(!object.contains("VTIMEZONE"));
}

#[test]
fn an_object_holds_only_the_fields_of_the_mapping() {
    let tags = vec!["t".to_owned()];
    let alarms = [Alarm::Before(5)];
    let event = Ours {
        notes: "n",
        place: "p",
        end: End::Length(90),
        tags: &tags,
        alarms: &alarms,
        ..event_at("e", at(2026, 11, 10, 9, 0, Zone::Utc))
    };
    let task = Ours {
        notes: "n",
        due: Some(at(2026, 11, 10, 9, 0, Zone::Utc)),
        priority: 3,
        tags: &tags,
        alarms: &alarms,
        done: true,
        done_at: Some(UnixSecs::new(NOW)),
        title: "t",
        ..bare(Kind::Todo)
    };
    let allowed = [
        "BEGIN",
        "END",
        "VERSION",
        "PRODID",
        "CALSCALE",
        "UID",
        "DTSTAMP",
        "LAST-MODIFIED",
        "SEQUENCE",
        "SUMMARY",
        "DESCRIPTION",
        "DTSTART",
        "DTEND",
        "DURATION",
        "LOCATION",
        "DUE",
        "PRIORITY",
        "CATEGORIES",
        "STATUS",
        "COMPLETED",
        "TRIGGER",
        "ACTION",
        "X-NOTA",
    ];
    for ours in [&event, &task] {
        let object = create(ours, "k@nota", UnixSecs::new(NOW)).unwrap();
        for line in unfolded(&object, "\r\n") {
            let name = line.split([':', ';']).next().unwrap();
            assert!(
                allowed.contains(&name),
                "{name} is not a field of the mapping"
            );
        }
    }
}

#[test]
fn a_length_from_a_day_is_in_days_and_otherwise_in_minutes() {
    let day_event = Ours {
        end: End::Length(2880),
        ..event_at("d", Time::day(day(2026, 11, 10)))
    };
    assert!(create(&day_event, "k", UnixSecs::new(NOW))
        .unwrap()
        .contains("DURATION:P2D\r\n"));
    let timed = Ours {
        end: End::Length(90),
        ..event_at("d", at(2026, 11, 10, 9, 0, Zone::Utc))
    };
    assert!(create(&timed, "k", UnixSecs::new(NOW))
        .unwrap()
        .contains("DURATION:PT90M\r\n"));
}

#[test]
fn nothing_is_written_that_cannot_be_told() {
    let no_start = Ours {
        start: None,
        ..bare(Kind::Event)
    };
    assert_eq!(
        create(&no_start, "k", UnixSecs::new(NOW)),
        Err(WriteError::NoStart)
    );
    let ok = event_at("x", Time::day(day(2026, 1, 1)));
    assert_eq!(
        create(&ok, "k", UnixSecs::new(-5)),
        Err(WriteError::Unwritable)
    );
    let huge = "x".repeat(crate::params::K_CONN_ITEM_MAX);
    let big = Ours {
        notes: &huge,
        ..event_at("x", Time::day(day(2026, 1, 1)))
    };
    assert_eq!(
        create(&big, "k", UnixSecs::new(NOW)),
        Err(WriteError::Unwritable)
    );
}

#[test]
fn debug_prints_sizes_and_no_text() {
    let ours = Ours {
        notes: "secret notes",
        ..event_at("secret title", Time::day(day(2026, 1, 1)))
    };
    let text = format!("{ours:?}");
    assert!(!text.contains("secret"), "{text}");
}

#[test]
fn an_alarm_without_a_title_still_has_a_description() {
    let alarms = [Alarm::Before(0)];
    let ours = Ours {
        alarms: &alarms,
        ..event_at("", Time::day(day(2026, 1, 1)))
    };
    let object = create(&ours, "k", UnixSecs::new(NOW)).unwrap();
    assert!(object.contains(
        "TRIGGER:PT0M\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nX-NOTA:1\r\nEND:VALARM"
    ));
    let (all, _) = items(object.as_bytes());
    assert_eq!(all[0].alarms.len(), 1);
    let _ = master(&object);
}
