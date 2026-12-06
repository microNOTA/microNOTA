// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! CalDAV end to end in the `World`: the real `App`, the sim's store and `tx` with the board's driver over the `FakeDav`;
//! events both ways (tasks: `app_conn_caldav_tasks.rs`, sessions, failures and cuts: `app_conn_caldav_sync.rs`).

mod common;

use common::conn::session;
use common::dav::{
    again, body, cal_state, dav, device_in, edit_event, events_of, page_delete_event, server,
};
use common::org::agenda_of;
use nota_core::agenda::journal::EndRow;
use nota_core::connect::conv::Verb;
use nota_core::connect::Slot;
use nota_sim::World;

const BERLIN: &str = "Europe/Berlin";

const WEEKLY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:weekly\r\nDTSTAMP:20250101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20250901T100000\r\nDTEND;TZID=Europe/Berlin:20250901T110000\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Standup\r\nATTENDEE:mailto:boss@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// The date and time of day of every event titled `title`, sorted.
fn starts(world: &World, title: &str) -> Vec<String> {
    let mut out: Vec<String> = events_of(world, title)
        .iter()
        .map(|e| {
            format!(
                "{} {}",
                e.start_date.as_deref().unwrap_or("-"),
                e.start_time.as_deref().unwrap_or("-")
            )
        })
        .collect();
    out.sort();
    out
}

fn weekly_world() -> World {
    let mut server = server();
    server.put("cal", "weekly.ics", WEEKLY);
    let state = cal_state(&server, None);
    let mut world = device_in(vec![], server, Some(state), None, BERLIN);
    session(&mut world);
    world
}

/// The Mondays at ten from 2025-09-29 to 2025-12-29, the window of the scenarios' day (2025-10-06) without the margins.
fn mondays() -> Vec<String> {
    let mut out = Vec::new();
    let (mut y, mut m, mut d) = (2025, 9, 29);
    loop {
        out.push(format!("{y}-{m:02}-{d:02} 10:00"));
        d += 7;
        let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m - 1];
        if d > days {
            d -= days;
            m += 1;
        }
        if m > 12 {
            m = 1;
            y += 1;
        }
        if (y, m) > (2025, 12) || (y == 2025 && m == 12 && d > 31) {
            break;
        }
    }
    out
}

#[test]
fn a_weekly_meeting_is_one_event_per_occurrence_in_the_window_and_none_outside() {
    let world = weekly_world();
    let got = starts(&world, "Standup");
    assert_eq!(got, mondays(), "one event per Monday of the window");
    assert!(got.len() == 14);
    for outside in ["2025-09-22 10:00", "2026-01-05 10:00", "2025-09-01 10:00"] {
        assert!(!got.contains(&outside.to_owned()), "{outside}");
    }
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert!(state.last_read().is_some());
    // each is linked to the series and to its own occurrence
    let agenda = agenda_of(&world);
    let mut occ: Vec<String> = agenda
        .events()
        .map(|e| {
            let link = e.link.expect("a link");
            assert_eq!(agenda.text(link.id), "weekly");
            assert_eq!(
                agenda.text(link.href),
                dav(&world).object_path("cal", "weekly.ics")
            );
            agenda.text(link.occ).to_owned()
        })
        .collect();
    occ.sort();
    occ.dedup();
    assert_eq!(occ.len(), 14, "{occ:?}");
    assert!(occ.contains(&"20251013T100000".to_owned()));
}

#[test]
fn moving_one_occurrence_on_the_device_moves_only_that_one_and_the_series_stays() {
    let mut world = weekly_world();
    let before = body(&world, "cal", "weekly.ics");
    edit_event(&mut world, "Standup", "2025-10-13", |row| {
        row.start_date = Some("2025-10-14".to_owned());
        row.start_time = Some("11:00".to_owned());
        row.end = EndRow::Length(60);
    });
    again(&mut world);

    let data = body(&world, "cal", "weekly.ics");
    assert!(
        data.contains("RECURRENCE-ID;TZID=Europe/Berlin:20251013T100000"),
        "{data}"
    );
    assert!(
        data.contains("DTSTART;TZID=Europe/Berlin:20251014T110000"),
        "{data}"
    );
    assert_eq!(
        data.matches("BEGIN:VEVENT").count(),
        2,
        "the series and one override"
    );
    assert_eq!(data.matches("RRULE:FREQ=WEEKLY").count(), 1);
    // the series' own lines are as the other user wrote them, the attendee included
    let master = before
        .split("BEGIN:VEVENT\r\n")
        .nth(1)
        .and_then(|rest| rest.split("END:VEVENT\r\n").next())
        .unwrap();
    assert!(data.contains(master), "the series is unchanged:\n{data}");

    let mut want = mondays();
    want.retain(|s| s != "2025-10-13 10:00");
    want.push("2025-10-14 11:00".to_owned());
    want.sort();
    assert_eq!(
        starts(&world, "Standup"),
        want,
        "the other 13 stay, one is moved"
    );
    assert_eq!(dav(&world).of(Verb::Put).len(), 1, "one write");
    assert!(dav(&world).of(Verb::Delete).is_empty());
}

#[test]
fn deleting_one_occurrence_cancels_only_it() {
    let mut world = weekly_world();
    page_delete_event(&mut world, "Standup", "2025-10-20");
    again(&mut world);
    let data = body(&world, "cal", "weekly.ics");
    assert!(
        data.contains("EXDATE;TZID=Europe/Berlin:20251020T100000"),
        "{data}"
    );
    assert_eq!(data.matches("RRULE:FREQ=WEEKLY").count(), 1);
    assert!(
        dav(&world).of(Verb::Delete).is_empty(),
        "the series is not deleted"
    );
    let mut want = mondays();
    want.retain(|s| s != "2025-10-20 10:00");
    assert_eq!(starts(&world, "Standup"), want);
    // and the next read does not bring it back
    again(&mut world);
    assert_eq!(starts(&world, "Standup"), want);
}

#[test]
fn two_occurrences_changed_together_are_both_sent_once_and_both_settled() {
    let mut world = weekly_world();
    for (date, to) in [("2025-10-13", "11:00"), ("2025-10-27", "12:00")] {
        edit_event(&mut world, "Standup", date, |row| {
            row.start_time = Some(to.to_owned());
            row.end = EndRow::Length(30);
        });
    }
    again(&mut world);
    let data = body(&world, "cal", "weekly.ics");
    assert!(
        data.contains("RECURRENCE-ID;TZID=Europe/Berlin:20251013T100000"),
        "{data}"
    );
    assert!(
        data.contains("RECURRENCE-ID;TZID=Europe/Berlin:20251027T100000"),
        "{data}"
    );
    assert_eq!(data.matches("BEGIN:VEVENT").count(), 3);
    let puts = dav(&world).of(Verb::Put).len();
    assert_eq!(puts, 2, "one write for each occurrence");
    // both are settled: the next session has nothing to send
    again(&mut world);
    assert_eq!(
        dav(&world).of(Verb::Put).len(),
        puts,
        "nothing is sent twice"
    );
    let state = world.app.conn_state(Slot::Cal).unwrap();
    assert_eq!(state.not_synced(), 0);
    let agenda = agenda_of(&world);
    for event in agenda.events() {
        let link = event.link.expect("a link");
        assert!(
            link.ds >= event.changed,
            "{}: the link records the change as sent",
            agenda.text(link.occ)
        );
        assert_eq!(
            agenda.text(link.version),
            dav(&world).object("cal", "weekly.ics").unwrap().etag,
            "{}: the link holds the object's tag",
            agenda.text(link.occ)
        );
    }
}

// --- events both ways -------------------------------------------------------------------------------

use common::dav::{event_device, summaries};
use common::org::event_op;
use nota_core::agenda::journal::{EventRow, Op};
use nota_sim::connect::sample_event;

#[test]
fn events_come_from_the_chosen_calendar_only_and_go_to_it() {
    let mut server = server();
    server.add_calendar("birthdays", "Birthdays", &[nota_sim::connect::Comp::Event]);
    server.put(
        "birthdays",
        "b.ics",
        &sample_event("b", "Anna's birthday", "20251008T080000Z"),
    );
    server.put(
        "tasks",
        "t.ics",
        &nota_sim::connect::sample_todo("t", "A task"),
    );
    server.put(
        "cal",
        "e.ics",
        &sample_event("e", "Dentist", "20251008T080000Z"),
    );
    let mut world = event_device(
        server,
        vec![event_op(1, "Lunch", "2025-10-09", "12:00", 60)],
    );
    session(&mut world);
    assert_eq!(starts(&world, "Dentist"), ["2025-10-08 08:00"]);
    assert!(events_of(&world, "Anna's birthday").is_empty());
    assert_eq!(summaries(&world, "cal"), ["Dentist", "Lunch"]);
    assert_eq!(
        summaries(&world, "birthdays"),
        ["Anna's birthday"],
        "the other calendar is not touched"
    );
    assert!(dav(&world).of(Verb::Delete).is_empty());
}

#[test]
fn an_event_made_on_the_device_goes_out_whatever_its_date() {
    let world = {
        let mut world = event_device(
            server(),
            vec![
                event_op(1, "Next year's conference", "2027-03-02", "09:00", 120),
                event_op(2, "Last year's reunion", "2024-06-01", "18:00", 120),
            ],
        );
        session(&mut world);
        world
    };
    assert_eq!(
        summaries(&world, "cal"),
        ["Last year's reunion", "Next year's conference"]
    );
}

#[test]
fn an_undated_event_is_not_sent_until_it_gets_a_date() {
    let Op::EventSet { event } = event_op(1, "Visit the museum", "2025-10-09", "12:00", 60) else {
        unreachable!("an event op");
    };
    let undated = EventRow {
        start_date: None,
        start_time: None,
        zone: None,
        end: EndRow::Point,
        ..event
    };
    let mut world = event_device(server(), vec![Op::EventSet { event: undated }]);
    session(&mut world);
    assert!(dav(&world).names("cal").is_empty());
    assert!(dav(&world).of(Verb::Put).is_empty());
    edit_event_by_title(&mut world, "Visit the museum", |row| {
        row.start_date = Some("2025-10-12".to_owned());
        row.start_time = Some("14:00".to_owned());
        row.zone = Some("UTC".to_owned());
        row.end = EndRow::Length(90);
    });
    again(&mut world);
    assert_eq!(summaries(&world, "cal"), ["Visit the museum"]);
}

fn edit_event_by_title(world: &mut World, title: &str, change: impl FnOnce(&mut EventRow)) {
    let mut row = events_of(world, title).remove(0);
    change(&mut row);
    row.changed = common::dav::utc(world) + 600;
    world.commit(Op::EventSet { event: row }).expect("accepted");
    world.run_for(nota_sim::ms(2_000));
}

#[test]
fn timed_all_day_and_several_day_events_keep_their_kind_both_ways() {
    let mut all_day = event_row_of(1, "All day", "2025-10-08");
    all_day.start_time = None;
    all_day.end = EndRow::Until {
        date: "2025-10-08".to_owned(),
        time: None,
    };
    let mut several = event_row_of(2, "Retreat", "2025-10-10");
    several.start_time = None;
    several.end = EndRow::Until {
        date: "2025-10-12".to_owned(),
        time: None,
    };
    let timed = event_row_of(3, "Timed", "2025-10-09");
    let mut world = event_device(
        server(),
        vec![
            Op::EventSet { event: all_day },
            Op::EventSet { event: several },
            Op::EventSet { event: timed },
        ],
    );
    session(&mut world);
    let object = |title: &str| {
        let dav = dav(&world);
        dav.names("cal")
            .iter()
            .map(|n| dav.object("cal", n).unwrap().data.clone())
            .find(|d| d.contains(&format!("SUMMARY:{title}")))
            .unwrap()
    };
    let all_day = object("All day");
    assert!(
        all_day.contains("DTSTART;VALUE=DATE:20251008")
            && all_day.contains("DTEND;VALUE=DATE:20251009"),
        "{all_day}"
    );
    let several = object("Retreat");
    assert!(
        several.contains("DTSTART;VALUE=DATE:20251010")
            && several.contains("DTEND;VALUE=DATE:20251013"),
        "{several}"
    );
    assert!(object("Timed").contains("DTSTART;TZID=Europe/Berlin:20251009T100000"));

    // and back: the same three from another server come in as they were
    let mut other = server();
    for (name, data) in [
        ("a.ics", all_day),
        ("r.ics", several),
        ("t.ics", object("Timed")),
    ] {
        other.put("cal", name, &data);
    }
    let mut back = event_device(other, vec![]);
    session(&mut back);
    let one = |title: &str| events_of(&back, title).remove(0);
    let day = one("All day");
    assert_eq!(day.start_time, None);
    assert_eq!(end_text(&day.end), "point", "a one-day event is a day");
    let retreat = one("Retreat");
    assert_eq!(
        end_text(&retreat.end),
        "until 2025-10-12 None",
        "the last day, not the exclusive end"
    );
    assert_eq!(one("Timed").start_time.as_deref(), Some("10:00"));
}

fn end_text(end: &EndRow) -> String {
    match end {
        EndRow::Length(minutes) => format!("length {minutes}"),
        EndRow::Until { date, time } => format!("until {date} {time:?}"),
        EndRow::Point => "point".to_owned(),
    }
}

fn event_row_of(n: u32, title: &str, day: &str) -> EventRow {
    let Op::EventSet { event } = event_op(n, title, day, "10:00", 60) else {
        unreachable!("an event op");
    };
    EventRow {
        zone: Some(BERLIN.to_owned()),
        ..event
    }
}

#[test]
fn an_end_the_device_cannot_state_exactly_is_kept_with_the_start_and_the_length() {
    let mut server = server();
    server.put(
        "cal",
        "x.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTAMP:20250101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20251009T220000\r\nDTEND;TZID=America/New_York:20251009T170000\r\nSUMMARY:Call across zones\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    );
    let mut world = event_device(server, vec![]);
    session(&mut world);
    let row = events_of(&world, "Call across zones").remove(0);
    assert_eq!(row.start_time.as_deref(), Some("22:00"));
    assert_eq!(
        end_text(&row.end),
        "until 2025-10-09 Some(\"23:00\")",
        "17:00 in New York is 23:00 in the start's zone: the same instant"
    );
}

#[test]
fn an_event_keeps_its_zone_both_ways_and_a_floating_one_takes_the_devices() {
    let mut server = server();
    server.put(
        "cal",
        "f.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTAMP:20250101T000000Z\r\nDTSTART:20251009T100000\r\nDTEND:20251009T110000\r\nSUMMARY:Floating\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    );
    server.put(
        "cal",
        "ny.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:ny\r\nDTSTAMP:20250101T000000Z\r\nDTSTART;TZID=America/New_York:20251010T090000\r\nDTEND;TZID=America/New_York:20251010T100000\r\nSUMMARY:Elsewhere\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    );
    let mut world = event_device(
        server,
        vec![event_op(1, "Made here", "2025-10-11", "08:00", 30)],
    );
    session(&mut world);
    let floating = events_of(&world, "Floating").remove(0);
    assert_eq!(
        (floating.start_time.as_deref(), floating.zone.as_deref()),
        (Some("10:00"), Some(BERLIN))
    );
    let elsewhere = events_of(&world, "Elsewhere").remove(0);
    assert_eq!(
        (elsewhere.start_time.as_deref(), elsewhere.zone.as_deref()),
        (Some("09:00"), Some("America/New_York"))
    );
    // the device's own event is sent in the zone it was made in (the device's)
    assert!(
        first_object_with(&world, "Made here")
            .contains("DTSTART;TZID=Europe/Berlin:20251011T080000")
            || first_object_with(&world, "Made here").contains("DTSTART:20251011T080000Z")
    );
    // changing the one from another zone keeps its zone
    edit_event_by_title(&mut world, "Elsewhere", |row| {
        row.start_time = Some("11:00".to_owned())
    });
    again(&mut world);
    assert!(first_object_with(&world, "Elsewhere")
        .contains("DTSTART;TZID=America/New_York:20251010T110000"));
}

fn first_object_with(world: &World, title: &str) -> String {
    let dav = dav(world);
    dav.names("cal")
        .iter()
        .map(|n| dav.object("cal", n).unwrap().data.clone())
        .find(|d| d.contains(&format!("SUMMARY:{title}")))
        .unwrap_or_else(|| panic!("no object with {title}"))
}

#[test]
fn people_stay_on_the_device_and_attendees_are_not_imported() {
    let mut server = server();
    server.put(
        "cal",
        "m.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTAMP:20250101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20251009T100000\r\nDTEND;TZID=Europe/Berlin:20251009T110000\r\nSUMMARY:Review\r\nORGANIZER:mailto:boss@example.test\r\nATTENDEE:mailto:ann@example.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    );
    let Op::EventSet { mut event } = event_op(1, "Lunch with Anna", "2025-10-10", "12:00", 60)
    else {
        unreachable!("an event op");
    };
    event.people = vec!["Anna".to_owned(), "Ben".to_owned()];
    event.place = "Canteen".to_owned();
    event.notes = "Bring the plan".to_owned();
    let mut world = event_device(server, vec![Op::EventSet { event }]);
    session(&mut world);
    assert!(events_of(&world, "Review").remove(0).people.is_empty());
    let data = first_object_with(&world, "Lunch with Anna");
    assert!(
        data.contains("LOCATION:Canteen") && data.contains("DESCRIPTION:Bring the plan"),
        "{data}"
    );
    assert!(
        !data.contains("ATTENDEE") && !data.contains("ORGANIZER"),
        "{data}"
    );
    for sent in dav(&world).requests() {
        let text = sent.body_text();
        assert!(
            !text.contains("ATTENDEE") && !text.contains("mailto:"),
            "no invitation is ever sent"
        );
    }
    // the device's people are still there after the round trip
    assert_eq!(
        events_of(&world, "Lunch with Anna").remove(0).people,
        ["Anna", "Ben"]
    );
}

#[test]
fn events_that_enter_the_window_as_days_pass_come_with_the_next_read() {
    let mut server = server();
    // the window of Monday 2025-10-06 ends on 2026-01-04
    server.put(
        "cal",
        "far.ics",
        &sample_event("far", "Far away", "20260106T100000Z"),
    );
    let mut world = event_device(server, vec![]);
    session(&mut world);
    assert!(
        events_of(&world, "Far away").is_empty(),
        "outside the window"
    );

    let mut back = world.reboot(nota_storage::Persistence::Synced);
    back.utc_at_boot = Some(nota_core::UnixSecs::new(common::org::MONDAY + 3 * 86_400));
    back.net.in_range = vec![nota_sim::home()];
    back.store_latency = nota_sim::ms(100);
    back.start();
    back.run_for(nota_sim::ms(3_000));
    session(&mut back);
    assert_eq!(
        starts(&back, "Far away"),
        ["2026-01-06 10:00"],
        "(it keeps its UTC) three days later the window reaches it"
    );
    let queries = dav(&back)
        .of(Verb::Report)
        .iter()
        .filter(|r| r.report() == Some(nota_sim::connect::Report::CalendarQuery))
        .count();
    assert_eq!(queries, 1, "one look-up for the days that entered");
}

#[test]
fn an_event_of_the_server_that_ended_before_the_window_goes_from_the_device_only() {
    use nota_core::agenda::journal::LinkRow;
    use nota_core::connect::Slot as S;
    let mut server = server();
    let etag = server.put(
        "cal",
        "old.ics",
        &sample_event("old", "Old news", "20250801T080000Z"),
    );
    server.put(
        "cal",
        "new.ics",
        &sample_event("new", "New one", "20251008T080000Z"),
    );
    let href = server.object_path("cal", "old.ics");
    let Op::EventSet { mut event } = event_op(1, "Old news", "2025-08-01", "10:00", 60) else {
        unreachable!("an event op");
    };
    event.zone = Some(BERLIN.to_owned());
    event.changed = common::conn::SYNCED - 10;
    event.link = Some(LinkRow {
        c: S::Cal.number(),
        e: common::conn::epoch(),
        id: "old".to_owned(),
        v: etag,
        ds: common::conn::SYNCED,
        h: href,
        o: String::new(),
    });
    let state = common::dav::cal_state(&server, Some(common::conn::SYNCED));
    let mut world = common::dav::device_in(
        vec![Op::EventSet { event }],
        server,
        Some(state),
        None,
        BERLIN,
    );
    assert_eq!(
        events_of(&world, "Old news").len(),
        1,
        "it is on the device before the read"
    );
    session(&mut world);
    assert!(
        events_of(&world, "Old news").is_empty(),
        "the window fills the device, not the history"
    );
    assert_eq!(starts(&world, "New one"), ["2025-10-08 08:00"]);
    assert_eq!(
        summaries(&world, "cal"),
        ["New one", "Old news"],
        "and it stays on the server"
    );
    assert!(dav(&world).of(Verb::Delete).is_empty());
}
