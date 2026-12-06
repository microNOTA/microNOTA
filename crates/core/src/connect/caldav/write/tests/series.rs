// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Occurrences: an override for a change, an `EXDATE` for a delete, the series left alone.

use super::*;
use crate::connect::Reason;

const HREF: &str = "/user/cal/weekly.ics";
const UID: &str = "weekly-standup";

fn series(start: &str) -> String {
    crlf(&format!(
        "BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Other//EN
BEGIN:VEVENT
UID:{UID}
DTSTAMP:20260101T000000Z
{start}
RRULE:FREQ=WEEKLY;COUNT=6
SUMMARY:Standup
ATTENDEE:mailto:boss@example.test
ORGANIZER:mailto:boss@example.test
SEQUENCE:4
END:VEVENT
END:VCALENDAR
"
    ))
}

fn berlin() -> String {
    series("DTSTART;TZID=Europe/Berlin:20261207T100000")
}

fn script(steps: Vec<(Verb, &str, Reply)>) -> Script {
    Script::new(steps)
}

#[test]
fn a_changed_occurrence_is_an_override_and_the_series_is_untouched() {
    let (out, seen) = run(
        vec![update(
            UID,
            HREF,
            Some("20261214T100000"),
            event("Standup long", "2026-12-14 10:00", "2026-12-14 10:45"),
        )],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", berlin())),
            (Verb::Put, HREF, Reply::Tag(204, "\"s2\"")),
        ]),
    );
    let body = &seen[1].body;
    assert_eq!(seen[1].if_match.as_deref(), Some("\"s1\""));
    assert!(
        body.contains("RECURRENCE-ID;TZID=Europe/Berlin:20261214T100000\r\n"),
        "{body}"
    );
    assert!(body.contains("SUMMARY:Standup long"));
    let master_text = berlin();
    let master: Vec<&str> = master_text.split("\r\n").collect();
    let kept = master
        .iter()
        .filter(|l| l.starts_with(['A', 'O', 'R', 'D']) && !l.starts_with("DTSTAMP"))
        .all(|l| body.contains(*l));
    assert!(kept, "the master's lines survive:\n{body}");
    assert!(body.contains("SEQUENCE:4\r\n"), "the master's SEQUENCE");
    assert_eq!(
        body.matches("RRULE:FREQ=WEEKLY").count(),
        1,
        "the rule is not copied"
    );
    let push = pushed(&out, 0);
    assert_eq!(push.occ.as_deref(), Some("20261214T100000"));
    let remote = push.remote.as_ref().unwrap();
    assert_eq!(
        (
            remote.id.as_str(),
            remote.occ.as_deref(),
            remote.version.as_str()
        ),
        (UID, Some("20261214T100000"), "\"s2\"")
    );
}

#[test]
fn a_deleted_occurrence_is_an_exdate_on_the_master() {
    let (out, seen) = run(
        vec![delete(UID, HREF, Some("\"s1\""), Some("20261214T100000"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", berlin())),
            (Verb::Put, HREF, Reply::Tag(204, "\"s2\"")),
        ]),
    );
    let body = &seen[1].body;
    assert_eq!(seen[1].if_match.as_deref(), Some("\"s1\""));
    assert!(
        body.contains("EXDATE;TZID=Europe/Berlin:20261214T100000\r\n"),
        "{body}"
    );
    assert!(body.contains("RRULE:FREQ=WEEKLY;COUNT=6"));
    assert!(body.contains("ATTENDEE:mailto:boss@example.test"));
    let done = pushed(&out, 0);
    assert!(done.remote.is_none());
    assert_eq!(done.occ.as_deref(), Some("20261214T100000"));
}

#[test]
fn an_occurrence_of_a_series_that_is_gone_is_a_delete_done() {
    let (out, _) = run(
        vec![delete(UID, HREF, None, Some("20261214T100000"))],
        script(vec![(Verb::Get, HREF, Reply::Status(404))]),
    );
    assert!(pushed(&out, 0).remote.is_none());
}

#[test]
fn a_412_on_an_exdate_is_done_when_it_is_there_and_a_conflict_when_it_is_not() {
    let excluded = berlin().replace(
        "SUMMARY:Standup",
        "EXDATE;TZID=Europe/Berlin:20261214T100000\r\nSUMMARY:Standup",
    );
    let (out, _) = run(
        vec![delete(UID, HREF, None, Some("20261214T100000"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", berlin())),
            (Verb::Put, HREF, Reply::Status(412)),
            (Verb::Get, HREF, Reply::Object("\"s2\"", excluded)),
        ]),
    );
    assert!(pushed(&out, 0).remote.is_none());
    let (out, _) = run(
        vec![delete(UID, HREF, None, Some("20261214T100000"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", berlin())),
            (Verb::Put, HREF, Reply::Status(412)),
            (Verb::Get, HREF, Reply::Object("\"s2\"", berlin())),
        ]),
    );
    assert_eq!(refused(&out, 0).reason, Reason::Conflict);
}

#[test]
fn a_utc_series_and_an_all_day_one_are_told_in_their_own_form() {
    let utc = series("DTSTART:20261207T090000Z");
    let (_, seen) = run(
        vec![delete(UID, HREF, None, Some("20261214T090000Z"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", utc)),
            (Verb::Put, HREF, Reply::Tag(204, "\"s2\"")),
        ]),
    );
    assert!(seen[1].body.contains("EXDATE:20261214T090000Z\r\n"));
    let days = series("DTSTART;VALUE=DATE:20261207");
    let (_, seen) = run(
        vec![delete(UID, HREF, None, Some("20261214"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", days)),
            (Verb::Put, HREF, Reply::Tag(204, "\"s2\"")),
        ]),
    );
    assert!(seen[1].body.contains("EXDATE;VALUE=DATE:20261214\r\n"));
}

#[test]
fn a_series_the_device_cannot_name_exactly_is_refused_as_a_repeat() {
    let floating = series("DTSTART:20261207T100000");
    let windows = series("DTSTART;TZID=Nowhere/Land:20261207T100000");
    for stored in [floating, windows] {
        let (out, seen) = run(
            vec![delete(UID, HREF, None, Some("20261214T100000"))],
            script(vec![(Verb::Get, HREF, Reply::Object("\"s1\"", stored))]),
        );
        assert_eq!(seen.len(), 1, "nothing is written");
        assert_eq!(refused(&out, 0).reason, Reason::Repeat);
    }
    let (out, _) = run(
        vec![delete(UID, HREF, None, Some("20261214T100030"))],
        script(vec![(Verb::Get, HREF, Reply::Object("\"s1\"", berlin()))]),
    );
    assert_eq!(
        refused(&out, 0).reason,
        Reason::Repeat,
        "an id with seconds"
    );
}

#[test]
fn an_override_is_changed_in_place_when_the_object_has_it() {
    let moved = berlin().replace(
        "END:VCALENDAR",
        &crlf(
            "BEGIN:VEVENT
UID:weekly-standup
RECURRENCE-ID;TZID=Europe/Berlin:20261214T100000
DTSTAMP:20260101T000000Z
DTSTART;TZID=Europe/Berlin:20261214T110000
DTEND;TZID=Europe/Berlin:20261214T120000
SUMMARY:Standup
SEQUENCE:1
END:VEVENT
END:VCALENDAR",
        ),
    );
    let (_, seen) = run(
        vec![update(
            UID,
            HREF,
            Some("20261214T100000"),
            event("Standup", "2026-12-14 11:00", "2026-12-14 12:30"),
        )],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"s1\"", moved)),
            (Verb::Put, HREF, Reply::Tag(204, "\"s2\"")),
        ]),
    );
    let body = &seen[1].body;
    assert_eq!(body.matches("RECURRENCE-ID").count(), 1, "one override");
    assert!(
        body.contains("DTEND;TZID=Europe/Berlin:20261214T123000"),
        "{body}"
    );
}
