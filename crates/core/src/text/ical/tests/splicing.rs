// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CalDAV splice: the device's fields replace only what it owns and every other byte of the stored object survives;
//! tested on small objects by hand, on every fixture with random fields, and with cut points of the stamps, the break style and the alarms.

use std::ops::Range;

use super::back::{assert_says, items, master};
use super::writer::{at, bare, day, event_at, BERLIN, NOW};
use super::*;
use crate::data::ics::Zone;
use crate::time::UnixSecs;
use splice::{exclude, update, Target};
use write::{Alarm, End, Error as WriteError, Kind, Ours, Time};

fn now() -> UnixSecs {
    UnixSecs::new(NOW)
}

fn stamp() -> String {
    crate::data::ics::utc_stamp(now()).unwrap()
}

const FOREIGN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//other//x//EN\r\nBEGIN:VEVENT\r\nUID:abc@x\r\nDTSTAMP:20260101T000000Z\r\nSEQUENCE:4\r\n\
DTSTART;TZID=Europe/Berlin:20261110T090000\r\nDTEND;TZID=Europe/Berlin:20261110T100000\r\nSUMMARY:Old\r\nORGANIZER;CN=Boss:mailto:boss@x\r\n\
ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nBEGIN:VALARM\r\nTRIGGER:-PT10M\r\nACTION:DISPLAY\r\n\
DESCRIPTION:Theirs\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn run(stored: &str, ours: &Ours<'_>) -> String {
    update(stored.as_bytes(), Target::Master, ours, now()).unwrap()
}

/// Lines of an object, folds kept inside their line.
fn logical(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

#[test]
fn the_other_sides_lines_survive_and_the_stamps_are_rewritten() {
    let ours = event_at("New title", at(2026, 11, 10, 9, 0, BERLIN));
    let out = run(FOREIGN, &ours);
    for kept in [
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//other//x//EN\r\nBEGIN:VEVENT\r\nUID:abc@x\r\n",
        "ORGANIZER;CN=Boss:mailto:boss@x\r\n",
        "ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x\r\n",
        "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\n",
        "BEGIN:VALARM\r\nTRIGGER:-PT10M\r\nACTION:DISPLAY\r\nDESCRIPTION:Theirs\r\nEND:VALARM\r\n",
        "DTSTART;TZID=Europe/Berlin:20261110T090000\r\n",
    ] {
        assert!(out.contains(kept), "{kept:?} lost in\n{out}");
    }
    assert!(out.contains("SUMMARY:New title\r\n") && !out.contains("SUMMARY:Old"));
    assert!(!out.contains("DTEND"), "a point has no end");
    assert!(out.contains(&format!("DTSTAMP:{}\r\n", stamp())));
    assert!(!out.contains("DTSTAMP:20260101"));
    assert!(out.contains(&format!("LAST-MODIFIED:{}\r\n", stamp())));
    assert!(out.contains("SEQUENCE:5\r\n") && !out.contains("SEQUENCE:4"));
    assert!(out.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
}

#[test]
fn a_summary_is_replaced_where_it_was() {
    let out = run(FOREIGN, &event_at("New", at(2026, 11, 10, 9, 0, BERLIN)));
    let order = |t: &str| t.find("SUMMARY").unwrap() < t.find("ORGANIZER").unwrap();
    assert!(order(FOREIGN) && order(&out));
}

#[test]
fn a_missing_sequence_becomes_one_and_a_missing_last_modified_is_added() {
    let stored = FOREIGN.replace("SEQUENCE:4\r\n", "");
    let out = run(&stored, &event_at("Old", at(2026, 11, 10, 9, 0, BERLIN)));
    assert!(out.contains("SEQUENCE:1\r\n"));
    assert_eq!(out.matches("LAST-MODIFIED").count(), 1);
    assert_eq!(out.matches("DTSTAMP").count(), 1);
}

#[test]
fn an_owned_property_that_already_says_it_keeps_its_line() {
    let stored = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:W. Europe Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:u\r\nSUMMARY;LANGUAGE=de:Caf\\, Z\u{fc}rich\r\nDESCRIPTION:Long \r\n  text that is folded\r\nDTSTART;TZID=W. Europe Standard Time:20261110T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let ours = Ours {
        notes: "Long  text that is folded",
        ..event_at("Caf, Z\u{fc}rich", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let out = run(stored, &ours);
    assert!(
        out.contains("SUMMARY;LANGUAGE=de:Caf\\, Z\u{fc}rich\r\n"),
        "{out}"
    );
    assert!(
        out.contains("DESCRIPTION:Long \r\n  text that is folded\r\n"),
        "{out}"
    );
    assert!(
        out.contains("DTSTART;TZID=W. Europe Standard Time:20261110T090000\r\n"),
        "the same instant in the other side's zone name stays"
    );
    assert!(
        !out.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin"),
        "no second zone"
    );
}

#[test]
fn a_different_instant_is_replaced_and_its_zone_added() {
    let stored = FOREIGN.replace("TZID=Europe/Berlin", "TZID=Europe/Lisbon");
    let ours = event_at("Old", at(2026, 11, 10, 9, 0, BERLIN));
    let out = run(&stored, &ours);
    assert!(out.contains("DTSTART;TZID=Europe/Berlin:20261110T090000\r\n"));
    assert!(
        out.contains("BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\n"),
        "the object has no definition of the zone it was just given"
    );
    let (all, zones) = items(out.as_bytes());
    assert_says(&all[0], &zones, &ours);
    let again = run(&out, &ours);
    assert_eq!(
        again.matches("BEGIN:VTIMEZONE").count(),
        1,
        "a zone is added once"
    );
}

#[test]
fn a_zone_the_object_defines_is_not_added_again() {
    let ours = event_at("Old", at(2026, 11, 11, 9, 0, BERLIN));
    let with = FOREIGN.replace(
        "BEGIN:VEVENT",
        "BEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT",
    );
    let out = run(&with, &ours);
    assert_eq!(out.matches("BEGIN:VTIMEZONE").count(), 1);
}

#[test]
fn a_task_reopened_loses_its_completion_and_a_done_one_gains_it() {
    let stored = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261101T100000Z\r\nPERCENT-COMPLETE:100\r\nPRIORITY:1\r\nSUMMARY:Pay\r\nDESCRIPTION:\r\nRELATED-TO:parent\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let reopened = Ours {
        title: "Pay",
        priority: 5,
        ..bare(Kind::Todo)
    };
    let out = run(stored, &reopened);
    assert!(out.contains("STATUS:NEEDS-ACTION\r\n") && !out.contains("STATUS:COMPLETED"));
    assert!(!out.contains("COMPLETED:2026") && !out.contains("PERCENT-COMPLETE"));
    assert!(
        out.contains("PRIORITY:1\r\n"),
        "priority 5 is 1 and stays as stored"
    );
    assert!(out.contains("RELATED-TO:parent\r\n"));
    let (all, zones) = items(out.as_bytes());
    assert_says(&all[0], &zones, &reopened);
    let at_secs = UnixSecs::new(NOW - 3600);
    let done = Ours {
        done: true,
        done_at: Some(at_secs),
        ..reopened
    };
    let back = run(&out, &done);
    let (all, zones) = items(back.as_bytes());
    assert_says(&all[0], &zones, &done);
    assert!(back.contains(&format!(
        "COMPLETED:{}\r\n",
        crate::data::ics::utc_stamp(at_secs).unwrap()
    )));
}

#[test]
fn a_status_of_the_other_side_that_is_not_done_stays() {
    let stored = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nSTATUS:IN-PROCESS\r\nPERCENT-COMPLETE:40\r\nSUMMARY:Pay\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let ours = Ours {
        title: "Pay",
        ..bare(Kind::Todo)
    };
    let out = run(stored, &ours);
    assert!(out.contains("STATUS:IN-PROCESS\r\n") && out.contains("PERCENT-COMPLETE:40\r\n"));
    let done = Ours { done: true, ..ours };
    let out = run(stored, &done);
    assert!(out.contains("STATUS:COMPLETED\r\n") && out.contains("PERCENT-COMPLETE:100\r\n"));
}

#[test]
fn the_priority_that_folds_the_same_stays_as_the_other_side_wrote_it() {
    let stored = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nPRIORITY:1\r\nSUMMARY:Pay\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let four = Ours {
        title: "Pay",
        priority: 4,
        ..bare(Kind::Todo)
    };
    assert!(
        run(stored, &four).contains("PRIORITY:1\r\n"),
        "a device 4 reads back as 5: nothing to write"
    );
    let two = Ours {
        priority: 2,
        ..four
    };
    assert!(run(stored, &two).contains("PRIORITY:5\r\n"));
    let none = Ours {
        priority: 0,
        ..four
    };
    assert!(!run(stored, &none).contains("PRIORITY"));
}

#[test]
fn our_alarms_are_replaced_and_theirs_stay() {
    let stored = FOREIGN.replace(
        "END:VEVENT",
        "BEGIN:VALARM\r\nTRIGGER:-PT5M\r\nACTION:DISPLAY\r\nDESCRIPTION:Old\r\nX-NOTA:1\r\nEND:VALARM\r\nBEGIN:VALARM\r\nTRIGGER:-PT30M\r\nACTION:DISPLAY\r\nDESCRIPTION:Old\r\nX-NOTA:1\r\nEND:VALARM\r\nEND:VEVENT",
    );
    let alarms = [Alarm::Before(30), Alarm::At(UnixSecs::new(1_800_000_000))];
    let ours = Ours {
        alarms: &alarms,
        ..event_at("Old", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let out = run(&stored, &ours);
    assert!(
        out.contains("TRIGGER:-PT10M\r\nACTION:DISPLAY\r\nDESCRIPTION:Theirs"),
        "theirs stays"
    );
    assert!(!out.contains("TRIGGER:-PT5M"), "ours that is gone goes");
    assert!(
        out.contains("BEGIN:VALARM\r\nTRIGGER:-PT30M\r\nACTION:DISPLAY\r\nDESCRIPTION:Old\r\nX-NOTA:1\r\nEND:VALARM\r\n"),
        "ours that is still wanted is not touched"
    );
    let (all, zones) = items(out.as_bytes());
    assert_says(&all[0], &zones, &ours);
    assert_eq!(all[0].alarms.len(), 3);
    let none = Ours {
        alarms: &[],
        ..ours
    };
    let (all, _) = items(run(&out, &none).as_bytes());
    assert_eq!(all[0].alarms.len(), 1, "only theirs is left");
}

#[test]
fn an_alarm_with_an_old_title_is_written_again() {
    let alarms = [Alarm::Before(10)];
    let first = Ours {
        alarms: &alarms,
        ..event_at("First", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let stored = run(FOREIGN, &first);
    let renamed = Ours {
        title: "Second",
        ..first
    };
    let out = run(&stored, &renamed);
    assert!(out.contains("DESCRIPTION:Second\r\nX-NOTA:1") && !out.contains("DESCRIPTION:First"));
}

#[test]
fn the_break_style_of_the_object_is_kept() {
    let lf = FOREIGN.replace("\r\n", "\n");
    let ours = Ours {
        notes: &"word ".repeat(40),
        place: "Berlin",
        ..event_at("Now", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let out = run(&lf, &ours);
    assert!(!out.contains('\r'), "no CR written into an LF object");
    assert!(out.contains("\nLOCATION:Berlin\n"));
    assert!(out.contains("\n "), "a fold with the object's break");
    let (all, zones) = items(out.as_bytes());
    assert_says(&all[0], &zones, &ours);
    let crlf = run(FOREIGN, &ours);
    assert!(
        !crlf.replace("\r\n", "").contains('\n'),
        "no bare LF written into a CRLF object"
    );
}

#[test]
fn an_object_without_a_trailing_break_and_with_one_line_is_spliced() {
    let stored = FOREIGN.trim_end().to_owned();
    let out = run(&stored, &event_at("X", at(2026, 11, 10, 9, 0, BERLIN)));
    assert!(out.ends_with("END:VCALENDAR"));
    let (all, _) = items(out.as_bytes());
    assert_eq!(all.len(), 1);
}

#[test]
fn people_are_never_written_changed_or_removed() {
    let ours = Ours {
        notes: "met Ann; Bo",
        ..event_at("With people", at(2026, 11, 10, 9, 0, BERLIN))
    };
    let out = run(FOREIGN, &ours);
    assert_eq!(out.matches("ATTENDEE").count(), 1);
    assert_eq!(out.matches("ORGANIZER").count(), 1);
    assert!(out.contains("ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@x\r\n"));
}

#[test]
fn an_update_twice_changes_only_the_sequence() {
    let alarms = [Alarm::Before(10)];
    let tags = vec!["a".to_owned(), "b,c".to_owned()];
    let ours = Ours {
        notes: "n",
        place: "p",
        end: End::Length(45),
        alarms: &alarms,
        tags: &tags,
        ..event_at("Same", at(2026, 11, 10, 9, 0, Zone::Utc))
    };
    let once = run(FOREIGN, &ours);
    let twice = run(&once, &ours);
    let strip = |t: &str| {
        logical(t)
            .into_iter()
            .filter(|l| !l.starts_with("SEQUENCE"))
            .collect::<String>()
    };
    assert_eq!(strip(&once), strip(&twice));
    assert!(once.contains("SEQUENCE:5") && twice.contains("SEQUENCE:6"));
}

#[test]
fn the_end_is_a_length_a_time_or_nothing_and_never_two() {
    let start = at(2026, 11, 10, 9, 0, BERLIN);
    let length = Ours {
        end: End::Length(30),
        ..event_at("Old", start)
    };
    let a = run(FOREIGN, &length);
    assert!(a.contains("DURATION:PT30M") && !a.contains("DTEND"));
    let end = Ours {
        end: End::At(at(2026, 11, 10, 11, 0, BERLIN)),
        ..length
    };
    let b = run(&a, &end);
    assert!(b.contains("DTEND;TZID=Europe/Berlin:20261110T110000") && !b.contains("DURATION"));
    let none = Ours {
        end: End::None,
        ..end
    };
    let c = run(&b, &none);
    assert!(!c.contains("DTEND") && !c.contains("DURATION"));
    for (out, asked) in [(&a, &length), (&b, &end), (&c, &none)] {
        let (all, zones) = items(out.as_bytes());
        assert_says(&all[0], &zones, asked);
    }
}

#[test]
fn nothing_is_spliced_into_an_object_that_has_no_such_component() {
    let todo = Ours {
        title: "x",
        ..bare(Kind::Todo)
    };
    assert_eq!(
        update(FOREIGN.as_bytes(), Target::Master, &todo, now()),
        Err(WriteError::NoTarget)
    );
    let no_start = Ours {
        start: None,
        ..bare(Kind::Event)
    };
    // a start-less event is refused only when something is written for it
    assert_eq!(
        update(
            FOREIGN.as_bytes(),
            Target::Occurrence(&at(2026, 11, 17, 9, 0, BERLIN)),
            &no_start,
            now()
        ),
        Err(WriteError::NoStart)
    );
    assert_eq!(
        update(&[0xff, b'x'], Target::Master, &todo, now()),
        Err(WriteError::Read(Error::BadUtf8))
    );
    let truncated = &FOREIGN[..FOREIGN.len() - 15];
    assert_eq!(
        update(
            truncated.as_bytes(),
            Target::Master,
            &event_at("x", Time::day(day(2026, 1, 1))),
            now()
        ),
        Err(WriteError::Read(Error::Truncated))
    );
    let overlong = vec![b'a'; crate::params::K_CONN_ITEM_MAX + 1];
    assert_eq!(
        update(&overlong, Target::Master, &todo, now()),
        Err(WriteError::Read(Error::TooLong))
    );
}

#[test]
fn a_result_that_would_pass_the_item_bound_is_refused() {
    let big = "x".repeat(crate::params::K_CONN_ITEM_MAX);
    let ours = Ours {
        notes: &big,
        ..event_at("Old", at(2026, 11, 10, 9, 0, BERLIN))
    };
    assert_eq!(
        update(FOREIGN.as_bytes(), Target::Master, &ours, now()),
        Err(WriteError::Unwritable)
    );
}

// --- Series ------------------------------------------------------------------------------------

fn series() -> String {
    String::from_utf8(fixture("seed_py/gen-se-001.ics"))
        .unwrap()
        .replace('\n', "\r\n")
        .replace("\r\r\n", "\r\n")
}

#[test]
fn an_occurrence_with_an_override_changes_the_override_and_nothing_else() {
    let stored = series();
    let moved = at(2026, 12, 7, 10, 0, BERLIN);
    let ours = Ours {
        place: "Elsewhere",
        end: End::At(at(2026, 12, 7, 13, 0, BERLIN)),
        ..event_at(
            "Caf\u{e9} Z\u{fc}rich 1 (moved)",
            at(2026, 12, 7, 11, 30, BERLIN),
        )
    };
    let out = update(stored.as_bytes(), Target::Occurrence(&moved), &ours, now()).unwrap();
    let head = |t: &str| {
        let end = t.find("END:VEVENT").unwrap();
        t[..end].to_owned()
    };
    assert_eq!(
        head(&stored),
        head(&out),
        "the master is untouched, its sequence too"
    );
    let (all, zones) = items(out.as_bytes());
    assert_eq!(all.len(), 2);
    assert_says(&all[1], &zones, &ours);
    assert_eq!(all[1].text("UID"), all[0].text("UID"));
}

#[test]
fn an_occurrence_without_an_override_gets_one_with_the_masters_uid() {
    let stored = series();
    let occurrence = at(2026, 11, 16, 10, 0, BERLIN);
    let ours = Ours {
        end: End::At(at(2026, 11, 16, 12, 0, BERLIN)),
        ..event_at("Once", at(2026, 11, 16, 10, 0, BERLIN))
    };
    let out = update(
        stored.as_bytes(),
        Target::Occurrence(&occurrence),
        &ours,
        now(),
    )
    .unwrap();
    assert!(
        out.starts_with(&stored[..stored.find("END:VCALENDAR").unwrap()]),
        "everything before the new component is as it was"
    );
    let (all, zones) = items(out.as_bytes());
    assert_eq!(all.len(), 3);
    let made = all
        .iter()
        .find(|i| i.text("SUMMARY").as_deref() == Some("Once"))
        .unwrap();
    assert_says(made, &zones, &ours);
    assert_eq!(made.text("UID").as_deref(), Some("gen-se-001@nota.test"));
    let rid = made.when("RECURRENCE-ID").unwrap();
    assert!(occurrence.equals(&rid, &zones));
    assert_eq!(made.text("SEQUENCE").as_deref(), Some("0"));
    let again = update(
        out.as_bytes(),
        Target::Occurrence(&occurrence),
        &ours,
        now(),
    )
    .unwrap();
    assert_eq!(
        items(again.as_bytes()).0.len(),
        3,
        "the second change finds the override"
    );
}

#[test]
fn an_occurrence_of_an_object_without_a_master_cannot_be_made() {
    let only_override = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nRECURRENCE-ID:20261110T090000Z\r\nDTSTART:20261110T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let other = at(2026, 11, 17, 9, 0, Zone::Utc);
    assert_eq!(
        update(
            only_override.as_bytes(),
            Target::Occurrence(&other),
            &event_at("x", other),
            now()
        ),
        Err(WriteError::NoTarget)
    );
    assert_eq!(
        update(
            only_override.as_bytes(),
            Target::Master,
            &event_at("x", other),
            now()
        ),
        Err(WriteError::NoTarget)
    );
}

#[test]
fn an_excluded_occurrence_is_an_exdate_and_loses_its_override() {
    let stored = series();
    let occurrence = at(2026, 12, 7, 10, 0, BERLIN);
    let out = exclude(stored.as_bytes(), &occurrence, now()).unwrap();
    assert!(out.contains("EXDATE;TZID=Europe/Berlin:20261207T100000\r\n"));
    assert!(
        out.contains("EXDATE;TZID=Europe/Berlin:20261123T100000\r\n"),
        "the other exception stays"
    );
    assert!(!out.contains("RECURRENCE-ID") && !out.contains("(moved)"));
    assert!(out.contains("RRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=73\r\n"));
    let (all, _) = items(out.as_bytes());
    assert_eq!(all.len(), 1);
    let (m, _) = master(&out);
    assert_eq!(m.text("SEQUENCE").as_deref(), Some("1"));
    let twice = exclude(out.as_bytes(), &occurrence, now()).unwrap();
    assert_eq!(
        twice.matches("20261207T100000").count(),
        1,
        "an exception is added once"
    );
}

#[test]
fn a_day_can_be_excluded_and_an_object_without_a_master_cannot() {
    let stored = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTART;VALUE=DATE:20261101\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let out = exclude(stored.as_bytes(), &Time::day(day(2026, 11, 3)), now()).unwrap();
    assert!(out.contains("EXDATE;VALUE=DATE:20261103\r\n"));
    let todo = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:u\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    assert_eq!(
        exclude(todo.as_bytes(), &Time::day(day(2026, 11, 3)), now()),
        Err(WriteError::NoTarget)
    );
}

// --- Every fixture, random fields --------------------------------------------------------------

#[derive(Debug, Clone)]
struct Fields {
    title: String,
    notes: String,
    place: String,
    tags: Vec<String>,
    alarms: Vec<Alarm>,
    start: Time,
    end: u8,
    end_time: Time,
    length: u32,
    due: Option<Time>,
    priority: u8,
    done: bool,
    done_at: Option<i64>,
}

impl Fields {
    fn ours(&self, kind: Kind) -> Ours<'_> {
        Ours {
            kind,
            title: &self.title,
            notes: &self.notes,
            place: if kind == Kind::Event { &self.place } else { "" },
            start: (kind == Kind::Event).then_some(self.start),
            end: if kind == Kind::Event {
                match self.end % 3 {
                    0 => End::None,
                    1 => End::At(self.end_time),
                    _ => End::Length(self.length),
                }
            } else {
                End::None
            },
            due: if kind == Kind::Todo { self.due } else { None },
            priority: if kind == Kind::Todo { self.priority } else { 0 },
            tags: &self.tags,
            alarms: &self.alarms,
            done: kind == Kind::Todo && self.done,
            done_at: if kind == Kind::Todo && self.done {
                self.done_at.map(UnixSecs::new)
            } else {
                None
            },
        }
    }
}

fn zone() -> impl Strategy<Value = Zone> {
    prop::sample::select(vec![
        Zone::Utc,
        BERLIN,
        Zone::Named("America/New_York"),
        Zone::Named("Australia/Sydney"),
        Zone::Named("Asia/Kolkata"),
    ])
}

fn time() -> impl Strategy<Value = Time> {
    (
        2000u16..2040,
        1u8..=12,
        1u8..=28,
        prop::option::of((0u8..24, 0u8..60)),
        zone(),
    )
        .prop_map(|(y, m, d, clock, zone)| match clock {
            None => Time::day(day(y, m, d)),
            Some((h, mi)) => at(y, m, d, h, mi, zone),
        })
}

fn alarm() -> impl Strategy<Value = Alarm> {
    prop_oneof![
        (0u32..3000).prop_map(Alarm::Before),
        (1_700_000_000i64..2_000_000_000).prop_map(|s| Alarm::At(UnixSecs::new(s))),
    ]
}

fn fields() -> impl Strategy<Value = Fields> {
    let words = "[ -~\u{e9}\u{20ac}\u{1f600}\n\\\\;,]{0,200}";
    (
        (words, words, words),
        prop::collection::vec("[a-zA-Z0-9 ,;\u{e9}]{0,10}", 0..4),
        prop::collection::vec(alarm(), 0..3),
        (time(), 0u8..3, time(), 1u32..5000),
        (
            prop::option::of(time()),
            0u8..=5,
            any::<bool>(),
            prop::option::of(1_700_000_000i64..2_000_000_000),
        ),
    )
        .prop_map(
            |(
                (title, notes, place),
                tags,
                alarms,
                (start, end, end_time, length),
                (due, priority, done, done_at),
            )| Fields {
                title,
                notes,
                place,
                tags,
                alarms,
                start,
                end,
                end_time,
                length,
                due,
                priority,
                done,
                done_at,
            },
        )
}

/// The raw text of every line of `original` the device does not own in its component `kind` master (everything outside it, every line of it that is not an owned property or a stamp, every
/// alarm that is not marked), in order.
fn foreign(original: &str, kind: Kind) -> Vec<String> {
    let (all, _) = items(original.as_bytes());
    let target = all
        .iter()
        .position(|i| i.comp == kind.comp() && i.one("RECURRENCE-ID").is_none())
        .expect("a master");
    let marked: Vec<bool> = all[target]
        .alarms
        .iter()
        .map(|a| a.iter().any(|p| p.name == write::MARKER))
        .collect();
    struct Walk<'a> {
        text: &'a str,
        found: Vec<(Range<usize>, bool)>,
        depth: usize,
        index: usize,
        alarm: usize,
        in_alarm: Option<usize>,
        kind: Kind,
        target: usize,
        marked: &'a [bool],
    }
    impl Walk<'_> {
        fn mine(&self) -> bool {
            self.index == self.target + 1 && self.depth >= 2
        }
        fn take(&mut self, raw: Range<usize>, owned: bool) {
            self.found.push((raw, owned));
        }
    }
    let mut walk = Walk {
        text: original,
        found: Vec::new(),
        depth: 0,
        index: 0,
        alarm: 0,
        in_alarm: None,
        kind,
        target,
        marked: &marked,
    };
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |e: Event<'_>| {
        match e {
            Event::Begin { comp, raw } => {
                walk.depth += 1;
                if walk.depth == 2 && matches!(comp, Comp::Event | Comp::Todo) {
                    walk.index += 1;
                }
                if walk.mine() && comp == Comp::Alarm {
                    walk.in_alarm = Some(walk.alarm);
                    walk.alarm += 1;
                }
                let owned = walk.in_alarm.is_some_and(|a| walk.marked[a]);
                walk.take(raw, owned);
            }
            Event::End { comp, raw } => {
                let owned = walk.in_alarm.is_some_and(|a| walk.marked[a]);
                walk.take(raw, owned);
                if comp == Comp::Alarm {
                    walk.in_alarm = None;
                }
                walk.depth -= 1;
            }
            Event::Property(p) => {
                let name = write::Name::of(&p);
                let owned_name = write::order(walk.kind).contains(&name)
                    || matches!(
                        name,
                        write::Name::DtStamp
                            | write::Name::LastModified
                            | write::Name::Sequence
                            | write::Name::Percent
                    );
                let owned = walk.mine()
                    && match walk.in_alarm {
                        Some(a) => walk.marked[a],
                        None => owned_name,
                    };
                walk.take(p.raw(), owned);
            }
        }
        Ok(())
    };
    reader.feed(original.as_bytes(), sink).unwrap();
    reader.finish(sink).unwrap();
    walk.found
        .iter()
        .filter(|(_, owned)| !owned)
        .map(|(r, _)| walk.text[r.clone()].to_owned())
        .collect()
}

/// `needles` appear in `haystack` in order.
fn in_order(haystack: &str, needles: &[String]) -> Result<(), String> {
    let mut at = 0;
    for n in needles {
        match haystack[at..].find(n.as_str()) {
            Some(found) => at += found + n.len(),
            None => return Err(format!("{n:?} is lost (or moved) in\n{haystack}")),
        }
    }
    Ok(())
}

#[test]
fn every_fixture_keeps_every_foreign_line_byte_for_byte() {
    let fixed = Fields {
        title: "Spliced \u{e9}".into(),
        notes: "notes; with, specials".into(),
        place: "Somewhere".into(),
        tags: vec!["one".into(), "two".into()],
        alarms: vec![Alarm::Before(10)],
        start: at(2026, 11, 10, 9, 0, BERLIN),
        end: 1,
        end_time: at(2026, 11, 10, 10, 0, BERLIN),
        length: 60,
        due: Some(Time::day(day(2026, 11, 12))),
        priority: 3,
        done: true,
        done_at: Some(1_794_000_000),
    };
    let mut seen = 0;
    for f in fixtures() {
        let Ok(text) = String::from_utf8(f.bytes.clone()) else {
            continue;
        };
        let (all, _) = items(&f.bytes);
        for kind in [Kind::Event, Kind::Todo] {
            if !all
                .iter()
                .any(|i| i.comp == kind.comp() && i.one("RECURRENCE-ID").is_none())
            {
                continue;
            }
            let ours = fixed.ours(kind);
            let out = update(&f.bytes, Target::Master, &ours, now())
                .unwrap_or_else(|e| panic!("{}: {e}", f.name));
            in_order(&out, &foreign(&text, kind)).unwrap_or_else(|e| panic!("{}: {e}", f.name));
            let (m, zones) = master_of(&out, kind);
            assert_says(&m, &zones, &ours);
            seen += 1;
        }
    }
    assert!(seen >= 40, "{seen} splices");
}

fn master_of(out: &str, kind: Kind) -> (super::back::Item, Zones) {
    let (mut all, zones) = items(out.as_bytes());
    let at = all
        .iter()
        .position(|i| i.comp == kind.comp() && i.one("RECURRENCE-ID").is_none())
        .unwrap();
    (all.swap_remove(at), zones)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn the_devices_fields_round_trip_and_the_rest_survives(f in fields(), pick in any::<prop::sample::Index>(), as_lf in any::<bool>()) {
        let all = fixtures();
        let fixture = &all[pick.index(all.len())];
        let Ok(mut text) = String::from_utf8(fixture.bytes.clone()) else { return Ok(()) };
        if as_lf {
            text = text.replace("\r\n", "\n");
        }
        let (parsed, _) = items(text.as_bytes());
        for kind in [Kind::Event, Kind::Todo] {
            if !parsed.iter().any(|i| i.comp == kind.comp() && i.one("RECURRENCE-ID").is_none()) {
                continue;
            }
            let ours = f.ours(kind);
            let out = update(text.as_bytes(), Target::Master, &ours, now()).map_err(|e| TestCaseError::fail(format!("{}: {e}", fixture.name)))?;
            in_order(&out, &foreign(&text, kind)).map_err(TestCaseError::fail)?;
            if as_lf {
                prop_assert!(!out.contains('\r'));
            }
            let (m, zones) = master_of(&out, kind);
            assert_says(&m, &zones, &ours);
            let twice = update(out.as_bytes(), Target::Master, &ours, now()).unwrap();
            let strip = |t: &str| t.split_inclusive('\n').filter(|l| !l.starts_with("SEQUENCE")).collect::<String>();
            prop_assert_eq!(strip(&out), strip(&twice));
        }
    }
}
