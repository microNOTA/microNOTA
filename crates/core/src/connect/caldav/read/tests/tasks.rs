// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tasks: due dates, priority, tags, done, reminders, and what a task read does with an event and the reverse.

use super::*;
use crate::connect::conv::{RemoteReminder, When};
use crate::time::UnixSecs;
use crate::tz::days_from_civil;

fn tasks(name: &str, data: &str, known: Vec<(&str, &str, &str, Option<&str>)>) -> Got {
    let mut dav = server("T1", &[(name, "t1", data.to_owned())]);
    let mut s = spec(token(TOKEN0), Box::new(links(known)));
    s.want = Want::Tasks;
    s.window = None;
    let got = drive(&mut Read::new(s).unwrap(), &mut dav);
    assert!(got.done, "{:?}", got.failed);
    got
}

fn unix(y: i64, m: u8, d: u8, h: i64, mi: i64) -> UnixSecs {
    UnixSecs::new(days_from_civil(y, m, d) * 86_400 + h * 3_600 + mi * 60)
}

#[test]
fn a_task_keeps_its_due_time_priority_tags_and_reminder() {
    let data = ics(&todo(
        "t1",
        "SUMMARY:Buy milk\\, bread\r\nDESCRIPTION:two\\nlitres\r\nDUE;TZID=Europe/Berlin:20261125T170000\r\nPRIORITY:2\r\nCATEGORIES:home,errands\\, big\r\nCATEGORIES:home\r\nSTATUS:NEEDS-ACTION\r\nLAST-MODIFIED:20261110T080000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT30M\r\nEND:VALARM",
    ));
    let got = tasks("t", &data, vec![]);
    let item = got.item("t1");
    let f = &item.fields;
    assert_eq!(f.title, "Buy milk, bread");
    assert_eq!(f.notes, "two\nlitres");
    assert_eq!(
        f.due,
        Some(When {
            date: CivilDate::new(2026, 11, 25).unwrap(),
            time: crate::date::Clock::new(17, 0),
            zone: Some("Europe/Berlin".into()),
        })
    );
    assert_eq!(f.priority, Some(5), "1 and 2 are the device's do-now");
    assert_eq!(f.tags, ["home", "errands, big"]);
    assert_eq!(f.reminders, [RemoteReminder::Before(30)]);
    assert!(!f.done && f.done_at.is_none() && !f.repeats);
    assert_eq!(f.list.as_deref(), Some(CAL));
    assert_eq!(
        (f.start.clone(), f.end.clone(), f.place.as_str()),
        (None, None, "")
    );
    assert_eq!(item.modified, Some(unix(2026, 11, 10, 8, 0)));
    assert_eq!(item.link.occ, None);
    assert_eq!(item.link.href.as_deref(), Some("/user/calendar/t.ics"));
}

#[test]
fn priority_folds_to_the_devices_scale_and_none_stays_none() {
    for (wire, device) in [
        ("1", 5),
        ("2", 5),
        ("3", 3),
        ("4", 3),
        ("5", 2),
        ("6", 1),
        ("9", 1),
        ("0", 0),
    ] {
        let data = ics(&todo("t1", &format!("SUMMARY:p\r\nPRIORITY:{wire}")));
        assert_eq!(
            tasks("t", &data, vec![]).item("t1").fields.priority,
            Some(device),
            "{wire}"
        );
    }
    let data = ics(&todo("t1", "SUMMARY:p"));
    assert_eq!(tasks("t", &data, vec![]).item("t1").fields.priority, None);
}

#[test]
fn a_task_done_by_status_completed_or_percent() {
    let by_status = ics(&todo(
        "t1",
        "SUMMARY:a\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261120T080000Z",
    ));
    let f = tasks("a", &by_status, vec![]).item("t1").fields.clone();
    assert!(f.done);
    assert_eq!(f.done_at, Some(unix(2026, 11, 20, 8, 0)));
    let no_time = ics(&todo("t2", "SUMMARY:b\r\nSTATUS:COMPLETED"));
    let f = tasks("b", &no_time, vec![]).item("t2").fields.clone();
    assert!(f.done && f.done_at.is_none());
    let percent = ics(&todo("t3", "SUMMARY:c\r\nPERCENT-COMPLETE:100"));
    assert!(tasks("c", &percent, vec![]).item("t3").fields.done);
    let started = ics(&todo(
        "t4",
        "SUMMARY:d\r\nPERCENT-COMPLETE:40\r\nSTATUS:IN-PROCESS",
    ));
    assert!(!tasks("d", &started, vec![]).item("t4").fields.done);
}

#[test]
fn a_due_day_is_a_day_and_a_floating_due_has_no_zone() {
    let day = ics(&todo("t1", "SUMMARY:a\r\nDUE;VALUE=DATE:20261125"));
    let f = tasks("a", &day, vec![]).item("t1").fields.clone();
    assert_eq!(
        f.due,
        Some(When::day(CivilDate::new(2026, 11, 25).unwrap()))
    );
    let floating = ics(&todo("t2", "SUMMARY:b\r\nDUE:20261125T090000"));
    let f = tasks("b", &floating, vec![]).item("t2").fields.clone();
    assert_eq!(f.due.as_ref().unwrap().zone, None);
    let none = ics(&todo("t3", "SUMMARY:c"));
    assert_eq!(tasks("c", &none, vec![]).item("t3").fields.due, None);
}

#[test]
fn a_reminder_of_a_task_counts_from_its_due_time() {
    let with = ics(&todo(
        "t1",
        "SUMMARY:a\r\nDUE;TZID=Europe/Berlin:20261125T170000\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT1H\r\nEND:VALARM",
    ));
    assert_eq!(
        tasks("a", &with, vec![]).item("t1").fields.reminders,
        [RemoteReminder::Before(60)]
    );
    let without = ics(&todo(
        "t2",
        "SUMMARY:b\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT1H\r\nEND:VALARM",
    ));
    assert!(tasks("b", &without, vec![])
        .item("t2")
        .fields
        .reminders
        .is_empty());
}

#[test]
fn a_repeating_task_is_its_current_instance_with_the_flag() {
    let data = ics(&todo(
        "t1",
        "SUMMARY:water\r\nDUE;VALUE=DATE:20261125\r\nRRULE:FREQ=WEEKLY",
    ));
    let got = tasks("t", &data, vec![]);
    let item = got.item("t1");
    assert!(item.fields.repeats);
    assert_eq!(item.link.occ, None);
    assert!(got.refused.is_empty());
}

#[test]
fn a_cancelled_task_is_a_deletion() {
    let data = ics(&todo("t1", "SUMMARY:a\r\nSTATUS:CANCELLED"));
    let a = href("t");
    let got = tasks("t", &data, vec![(&a, "t1", "\"t0\"", None)]);
    assert!(got.live().is_empty());
    assert_eq!(got.gone().len(), 1);
}

#[test]
fn a_task_with_a_zone_nobody_defines_is_refused() {
    let data = ics(&todo(
        "t1",
        "SUMMARY:a\r\nDUE;TZID=Nowhere/Land:20261125T170000",
    ));
    let got = tasks("t", &data, vec![]);
    assert!(got.items.is_empty());
    assert_eq!(got.refused, [("t1".to_owned(), Reason::Malformed)]);
}

#[test]
fn a_task_that_carries_this_devices_create_key_says_so() {
    let key = format!("n{:08x}t12", epoch().get());
    let data = ics(&todo(&key, "SUMMARY:ours"));
    assert_eq!(
        tasks("t", &data, vec![]).item(&key).key.as_deref(),
        Some(key.as_str())
    );
}

#[test]
fn a_task_read_ignores_events_and_the_reverse_ignores_tasks() {
    let event_only = ics(&event("e1", "DTSTART:20261125T080000Z\r\nSUMMARY:E"));
    let got = tasks("e", &event_only, vec![]);
    assert!(got.items.is_empty() && got.refused.is_empty());
    let mixed = ics(&format!(
        "{}{}",
        event("e1", "DTSTART:20261125T080000Z\r\nSUMMARY:E"),
        todo("t1", "SUMMARY:T")
    ));
    assert_eq!(tasks("m", &mixed, vec![]).live().len(), 1);
    assert_eq!(super::map::one("m", "t1", &mixed, vec![]).live().len(), 1);
}
