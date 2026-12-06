// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Events: dates and zones, the fields, reminders, versions, and the objects that cannot be used.

use super::*;
use crate::connect::conv::{RemoteReminder, When};
use crate::time::UnixSecs;
use crate::tz::days_from_civil;

fn unix(y: i64, m: u8, d: u8, h: i64, mi: i64) -> UnixSecs {
    UnixSecs::new(days_from_civil(y, m, d) * 86_400 + h * 3_600 + mi * 60)
}

/// Reads one object `name` holding `data` and gives what came of it.
pub(super) fn one(
    name: &str,
    tag: &str,
    data: &str,
    known: Vec<(&str, &str, &str, Option<&str>)>,
) -> Got {
    let mut dav = server("T1", &[(name, tag, data.to_owned())]);
    let mut r = read(token(TOKEN0), known);
    let got = drive(&mut r, &mut dav);
    assert!(got.done, "{:?}", got.failed);
    got
}

fn when(date: (u16, u8, u8), time: Option<(u8, u8)>, zone: Option<&str>) -> When {
    When {
        date: CivilDate::new(date.0, date.1, date.2).unwrap(),
        time: time.and_then(|(h, m)| crate::date::Clock::new(h, m)),
        zone: zone.map(str::to_owned),
    }
}

#[test]
fn a_timed_event_keeps_its_zone_and_every_field() {
    let data = ics(&event(
        "u1",
        "DTSTART;TZID=Europe/Berlin:20261125T090000\r\nDTEND;TZID=Europe/Berlin:20261125T100000\r\nSUMMARY:Dentist\\, Dr. Who\r\nLOCATION:Main Street 4\r\nDESCRIPTION:line one\\nline two\r\nLAST-MODIFIED:20261110T080000Z\r\nATTENDEE;CN=Someone:mailto:someone@example.test\r\nORGANIZER:mailto:boss@example.test",
    ));
    let got = one("e", "e1", &data, vec![]);
    let item = got.item("u1");
    let f = &item.fields;
    assert_eq!(f.title, "Dentist, Dr. Who");
    assert_eq!(f.place, "Main Street 4");
    assert_eq!(f.notes, "line one\nline two");
    assert_eq!(
        f.start,
        Some(when((2026, 11, 25), Some((9, 0)), Some("Europe/Berlin")))
    );
    assert_eq!(
        f.end,
        Some(when((2026, 11, 25), Some((10, 0)), Some("Europe/Berlin")))
    );
    assert_eq!(item.modified, Some(unix(2026, 11, 10, 8, 0)));
    assert_eq!(item.link.version, "\"e1\"");
    assert_eq!(item.link.href.as_deref(), Some("/user/calendar/e.ics"));
    assert_eq!(item.link.occ, None);
    assert_eq!(item.key, None);
    assert!(!item.deleted && !f.repeats && f.tags.is_empty() && f.due.is_none());
    assert_eq!(f.list, None);
    let all = format!("{item:?}{f:?}");
    assert!(
        !all.contains("someone") && !all.contains("boss"),
        "people are never read"
    );
}

#[test]
fn an_all_day_event_ends_on_the_day_after_its_last_one() {
    let data = ics(&event(
        "u1",
        "DTSTART;VALUE=DATE:20261125\r\nDTEND;VALUE=DATE:20261127\r\nSUMMARY:Trip",
    ));
    let f = one("e", "e1", &data, vec![]).item("u1").fields.clone();
    assert_eq!(f.start, Some(when((2026, 11, 25), None, None)));
    assert_eq!(f.end, Some(when((2026, 11, 27), None, None)));
}

#[test]
fn an_all_day_event_without_an_end_lasts_a_day() {
    let data = ics(&event(
        "u1",
        "DTSTART;VALUE=DATE:20261125\r\nSUMMARY:Holiday",
    ));
    let f = one("e", "e1", &data, vec![]).item("u1").fields.clone();
    assert_eq!(f.end, Some(when((2026, 11, 26), None, None)));
}

#[test]
fn utc_and_floating_times_keep_what_they_mean() {
    let utc = ics(&event(
        "u1",
        "DTSTART:20261125T080000Z\r\nDTEND:20261125T090000Z\r\nSUMMARY:U",
    ));
    let f = one("a", "e1", &utc, vec![]).item("u1").fields.clone();
    assert_eq!(
        f.start,
        Some(when((2026, 11, 25), Some((8, 0)), Some("Etc/UTC")))
    );
    let floating = ics(&event("u2", "DTSTART:20261125T090000\r\nSUMMARY:F"));
    let f = one("b", "e1", &floating, vec![]).item("u2").fields.clone();
    assert_eq!(
        f.start,
        Some(when((2026, 11, 25), Some((9, 0)), None)),
        "the device's zone is applied later"
    );
    assert_eq!(f.end, f.start, "an event with no end is a point");
}

#[test]
fn a_zone_only_the_object_defines_is_told_in_utc() {
    let tz = "BEGIN:VTIMEZONE\r\nTZID:Custom Plus Two\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0200\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
    let data = ics(&format!(
        "{tz}{}",
        event("u1", "DTSTART;TZID=Custom Plus Two:20261125T090000\r\nDTEND;TZID=Custom Plus Two:20261125T100000\r\nSUMMARY:Z")
    ));
    let f = one("e", "e1", &data, vec![]).item("u1").fields.clone();
    assert_eq!(
        f.start,
        Some(when((2026, 11, 25), Some((7, 0)), Some("Etc/UTC")))
    );
    assert_eq!(
        f.end,
        Some(when((2026, 11, 25), Some((8, 0)), Some("Etc/UTC")))
    );
}

#[test]
fn a_zone_nobody_defines_refuses_the_event() {
    let data = ics(&event(
        "u1",
        "DTSTART;TZID=Nowhere/Land:20261125T090000\r\nSUMMARY:Z",
    ));
    let got = one("e", "e1", &data, vec![]);
    assert!(got.items.is_empty());
    assert_eq!(got.refused, [("u1".to_owned(), Reason::Malformed)]);
}

#[test]
fn an_event_without_a_start_or_a_uid_is_refused() {
    let no_start = ics(&event("u1", "SUMMARY:No start"));
    let got = one("a", "e1", &no_start, vec![]);
    assert_eq!(got.refused, [("u1".to_owned(), Reason::Malformed)]);
    let no_uid =
        ics("BEGIN:VEVENT\r\nDTSTART:20261125T080000Z\r\nSUMMARY:Anonymous\r\nEND:VEVENT\r\n");
    let got = one("b", "e1", &no_uid, vec![]);
    assert!(got.items.is_empty());
    assert_eq!(
        got.refused,
        [("/user/calendar/b.ics".to_owned(), Reason::Malformed)]
    );
}

#[test]
fn the_etag_is_kept_as_sent() {
    let a = href("a");
    let data = ics(&event("u1", "DTSTART:20261125T080000Z\r\nSUMMARY:W"));
    let list = format!(
        "<response><href>{a}</href><propstat><prop><getetag>W/\"weak-1\"</getetag></prop><status>HTTP/1.1 200 OK</status></propstat></response>"
    );
    let obj = format!(
        "<response><href>{a}</href><propstat><prop><getetag>W/\"weak-1\"</getetag><C:calendar-data>{}</C:calendar-data></prop><status>HTTP/1.1 200 OK</status></propstat></response>",
        escape(&data)
    );
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[list])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[obj])),
        );
    let mut r = read(token(TOKEN0), vec![]);
    let got = drive(&mut r, &mut dav);
    assert_eq!(got.item("u1").link.version, "W/\"weak-1\"");
}

#[test]
fn the_etag_may_come_after_the_data() {
    let a = href("a");
    let data = ics(&event("u1", "DTSTART:20261125T080000Z\r\nSUMMARY:Late"));
    let obj = format!(
        "<response><href>{a}</href><propstat><prop><C:calendar-data>{}</C:calendar-data><getetag>\"late\"</getetag></prop><status>HTTP/1.1 200 OK</status></propstat></response>",
        escape(&data)
    );
    let mut dav = Dav::new()
        .on(
            Verb::Report,
            &["sync-collection"],
            xml(&report(Some("T1"), &[row(&a, "late")])),
        )
        .on(
            Verb::Report,
            &["calendar-multiget"],
            xml(&multistatus(&[obj])),
        );
    let got = drive(&mut read(token(TOKEN0), vec![]), &mut dav);
    assert_eq!(got.item("u1").link.version, "\"late\"");
}

#[test]
fn an_event_that_carries_this_devices_create_key_says_so() {
    let key = format!("n{:08x}e5", epoch().get());
    let ours = ics(&event(&key, "DTSTART:20261125T080000Z\r\nSUMMARY:Ours"));
    assert_eq!(
        one("a", "e1", &ours, vec![]).item(&key).key.as_deref(),
        Some(key.as_str())
    );
    let other = format!("n{:08x}e5", epoch().get() ^ 1);
    let theirs = ics(&event(&other, "DTSTART:20261125T080000Z\r\nSUMMARY:Theirs"));
    assert_eq!(one("b", "e1", &theirs, vec![]).item(&other).key, None);
    let plain = ics(&event(
        "random-uid",
        "DTSTART:20261125T080000Z\r\nSUMMARY:P",
    ));
    assert_eq!(one("c", "e1", &plain, vec![]).item("random-uid").key, None);
}

#[test]
fn reminders_are_read_before_the_start_and_the_devices_own_are_not() {
    let alarm = |lines: &str| format!("BEGIN:VALARM\r\n{lines}\r\nEND:VALARM\r\n");
    let alarms = [
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT15M"),
        alarm("ACTION:AUDIO\r\nTRIGGER:-P1D"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT15M"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:ours\r\nTRIGGER:-PT5M\r\nX-NOTA:1"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:late\r\nTRIGGER:PT5M"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:end\r\nTRIGGER;RELATED=END:-PT90M"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:too early at the end\r\nTRIGGER;RELATED=END:-PT10M"),
        alarm("ACTION:DISPLAY\r\nDESCRIPTION:abs\r\nTRIGGER;VALUE=DATE-TIME:20261125T070000Z"),
    ]
    .concat();
    let body = format!(
        "DTSTART;TZID=Europe/Berlin:20261125T090000\r\nDTEND;TZID=Europe/Berlin:20261125T100000\r\nSUMMARY:R\r\n{alarms}"
    );
    let data = ics(&format!(
        "BEGIN:VEVENT\r\nUID:u1\r\nDTSTAMP:20261101T120000Z\r\n{body}END:VEVENT\r\n"
    ));
    let f = one("e", "e1", &data, vec![]).item("u1").fields.clone();
    assert_eq!(
        f.reminders,
        [
            RemoteReminder::Before(15),
            RemoteReminder::Before(1_440),
            RemoteReminder::Before(30),
            RemoteReminder::At(unix(2026, 11, 25, 7, 0)),
        ]
    );
}

#[test]
fn an_object_that_is_no_event_brings_nothing_and_deletes_what_was_linked() {
    let data = ics(&todo("t1", "SUMMARY:A task in a calendar read"));
    let got = one("e", "e1", &data, vec![]);
    assert!(got.items.is_empty() && got.refused.is_empty());
    let a = href("e");
    let got = one("e", "e1", &data, vec![(&a, "t1", "\"e0\"", None)]);
    assert_eq!(got.gone().len(), 1, "the object is not an event any more");
}

#[test]
fn a_cancelled_event_is_a_deletion() {
    let data = ics(&event(
        "u1",
        "DTSTART:20261125T080000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Off",
    ));
    let a = href("e");
    let got = one("e", "e1", &data, vec![(&a, "u1", "\"e0\"", None)]);
    assert!(got.live().is_empty());
    assert_eq!(got.gone().len(), 1);
    assert_eq!(got.gone()[0].link.version, "\"e0\"");
    let got = one("e", "e1", &data, vec![]);
    assert!(
        got.items.is_empty(),
        "nothing the device holds, nothing to delete"
    );
}

#[test]
fn an_event_that_moved_out_of_the_window_is_still_delivered() {
    let data = ics(&event("u1", "DTSTART:20290101T080000Z\r\nSUMMARY:Far"));
    let a = href("e");
    let got = one("e", "e1", &data, vec![(&a, "u1", "\"e0\"", None)]);
    assert_eq!(
        got.live().len(),
        1,
        "the device follows a linked event wherever it went"
    );
}

#[test]
fn the_seed_objects_all_read_without_a_panic() {
    use std::fs;
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/src/text/tests/fixtures/ical");
    let mut files = 0;
    for dir in ["seed_py", "seed", "rfc"] {
        let Ok(entries) = fs::read_dir(format!("{root}/{dir}")) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "ics") {
                continue;
            }
            let data = fs::read_to_string(&path).unwrap();
            let mut dav = server("T1", &[("o", "e1", data)]);
            let mut r = read(token(TOKEN0), vec![]);
            let got = drive(&mut r, &mut dav);
            assert!(got.done, "{path:?}");
            files += 1;
        }
    }
    assert!(files >= 20, "{files} files");
}
