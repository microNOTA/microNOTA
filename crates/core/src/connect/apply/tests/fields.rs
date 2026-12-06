// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A remote item's fields on the device's rows.

use super::*;
use crate::agenda::journal::SeriesRow;
use crate::connect::apply::{plan, Device};
use crate::connect::conv::RemoteReminder;
use crate::connect::Reason;
use crate::params::P_CONN_DONE_PAST;

fn created_event(remote: &RemoteItem) -> EventRow {
    let p = plan(&Device::none(), remote, &events(Kind::CalDav));
    assert!(matches!(p, Plan::Create(_)), "{p:?}");
    event_of(&p).clone()
}

#[test]
fn a_timed_event_keeps_its_start_end_zone_place_and_notes() {
    let mut remote = remote_event("e-9", "v1", "Dentist");
    remote.fields.place = "Praxis".to_owned();
    remote.fields.notes = "Bring the card".to_owned();
    remote.fields.start = Some(when(date(2026, 12, 1), at(9, 30), Some("America/New_York")));
    remote.fields.end = Some(when(
        date(2026, 12, 1),
        at(10, 15),
        Some("America/New_York"),
    ));
    let e = created_event(&remote);
    assert_eq!(e.start_date.as_deref(), Some("2026-12-01"));
    assert_eq!(e.start_time.as_deref(), Some("09:30"));
    assert_eq!(
        e.zone.as_deref(),
        Some("America/New_York"),
        "the zone is kept"
    );
    assert_eq!(
        e.end,
        EndRow::Until {
            date: "2026-12-01".to_owned(),
            time: Some("10:15".to_owned())
        }
    );
    assert_eq!(
        (e.place.as_str(), e.notes.as_str()),
        ("Praxis", "Bring the card")
    );
    assert!(e.people.is_empty(), "attendees are never read");
}

#[test]
fn a_floating_time_takes_the_devices_zone() {
    let mut remote = remote_event("e-9", "v1", "Call");
    remote.fields.start = Some(when(date(2026, 12, 1), at(9, 0), None));
    remote.fields.end = Some(when(date(2026, 12, 1), at(9, 30), None));
    let e = created_event(&remote);
    assert_eq!(e.zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(
        e.end,
        EndRow::Until {
            date: "2026-12-01".to_owned(),
            time: Some("09:30".to_owned())
        }
    );
}

#[test]
fn a_zone_the_table_does_not_know_is_the_items_refusal() {
    let mut remote = remote_event("e-9", "v1", "Call");
    remote.fields.start = Some(when(date(2026, 12, 1), at(9, 0), Some("Mars/Olympus")));
    let p = plan(&Device::none(), &remote, &events(Kind::CalDav));
    assert!(matches!(p, Plan::Refuse(Reason::Malformed)), "{p:?}");
}

#[test]
fn an_all_day_event_is_a_day_and_ends_on_its_last_day() {
    let mut remote = remote_event("e-9", "v1", "Holiday");
    remote.fields.start = Some(When::day(date(2026, 12, 24)));
    remote.fields.end = Some(When::day(date(2026, 12, 25)));
    let e = created_event(&remote);
    assert_eq!(
        (e.start_time, e.end.clone()),
        (None, EndRow::Point),
        "one day, no invented end"
    );

    remote.fields.end = Some(When::day(date(2026, 12, 28)));
    let e = created_event(&remote);
    assert_eq!(e.start_date.as_deref(), Some("2026-12-24"));
    assert_eq!(
        e.end,
        EndRow::Until {
            date: "2026-12-27".to_owned(),
            time: None
        },
        "the exclusive end less a day"
    );
}

#[test]
fn a_timed_event_over_several_days_keeps_its_end_date_and_time() {
    let mut remote = remote_event("e-9", "v1", "Trip");
    remote.fields.end = Some(when(date(2026, 12, 3), at(18, 0), Some("Europe/Berlin")));
    let e = created_event(&remote);
    assert_eq!(
        e.end,
        EndRow::Until {
            date: "2026-12-03".to_owned(),
            time: Some("18:00".to_owned())
        }
    );
}

#[test]
fn an_end_the_device_cannot_express_is_kept_as_start_and_length() {
    let mut remote = remote_event("e-9", "v1", "Flight");
    remote.fields.start = Some(when(date(2026, 12, 1), at(9, 0), Some("Europe/Berlin")));
    remote.fields.end = Some(when(date(2026, 12, 1), at(12, 0), Some("America/New_York")));
    let e = created_event(&remote);
    // 09:00 CET is 08:00 UTC; 12:00 EST is 17:00 UTC.
    assert_eq!(e.end, EndRow::Length(9 * 60));
    assert_eq!(e.zone.as_deref(), Some("Europe/Berlin"));

    let mut mixed = remote_event("e-9", "v1", "Mixed");
    mixed.fields.start = Some(When::day(date(2026, 12, 1)));
    mixed.fields.end = Some(when(date(2026, 12, 1), at(12, 0), Some("Europe/Berlin")));
    assert_eq!(created_event(&mixed).end, EndRow::Length(12 * 60));
}

#[test]
fn an_end_that_does_not_follow_the_start_is_none_and_a_missing_end_is_none() {
    let mut remote = remote_event("e-9", "v1", "Odd");
    remote.fields.end = Some(when(date(2026, 12, 1), at(8, 0), Some("Europe/Berlin")));
    assert_eq!(created_event(&remote).end, EndRow::Point);
    remote.fields.end = None;
    assert_eq!(created_event(&remote).end, EndRow::Point);
}

#[test]
fn an_event_without_a_start_is_not_synced() {
    let mut remote = remote_event("e-9", "v1", "Odd");
    remote.fields.start = None;
    let p = plan(&Device::none(), &remote, &events(Kind::CalDav));
    assert!(matches!(p, Plan::Refuse(Reason::Malformed)), "{p:?}");
}

#[test]
fn a_task_without_a_title_is_not_synced_but_a_linked_one_keeps_its_title() {
    let p = plan(
        &Device::none(),
        &remote_task("t-9", "v1", ""),
        &tasks(Kind::Google),
    );
    assert!(matches!(p, Plan::Refuse(Reason::Malformed)), "{p:?}");
    let row = task_row("Buy milk");
    let mut remote = remote_task("t-1", "v2", "");
    remote.fields.notes = "2 l".to_owned();
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::Google),
    );
    let new = task_of(&p);
    assert_eq!(
        (new.body.title.as_str(), new.body.description.as_str()),
        ("Buy milk", "2 l")
    );
}

#[test]
fn an_event_changed_on_the_other_side_keeps_the_people_of_the_device() {
    let mut row = event_row("Dentist");
    row.people = vec!["Dr. Weber".to_owned()];
    let mut remote = remote_event("e-1", "v2", "Dentist, moved");
    remote.fields.start = Some(when(date(2026, 12, 2), at(9, 0), Some("Europe/Berlin")));
    remote.fields.end = Some(when(date(2026, 12, 2), at(10, 0), Some("Europe/Berlin")));
    let p = plan(
        &Device::held(Held::Event(&row)),
        &remote,
        &events(Kind::CalDav),
    );
    let e = event_of(&p);
    assert_eq!(
        (e.title.as_str(), e.start_date.as_deref()),
        ("Dentist, moved", Some("2026-12-02"))
    );
    assert_eq!(e.people, vec!["Dr. Weber".to_owned()]);
    assert_eq!(e.id, 3);
}

#[test]
fn the_same_moment_in_another_zone_changes_nothing() {
    let row = event_row("Dentist");
    let mut remote = remote_event("e-1", "v2", "Dentist");
    remote.fields.start = Some(when(date(2026, 12, 1), at(8, 0), Some("Etc/UTC")));
    remote.fields.end = Some(when(date(2026, 12, 1), at(9, 0), Some("Etc/UTC")));
    let p = plan(
        &Device::held(Held::Event(&row)),
        &remote,
        &events(Kind::Microsoft),
    );
    assert!(
        matches!(p, Plan::Link(_)),
        "the device keeps its own zone: {p:?}"
    );
}

#[test]
fn a_length_and_the_end_it_makes_are_the_same_end() {
    let mut row = event_row("Dentist");
    row.end = EndRow::Length(60);
    let remote = remote_event("e-1", "v2", "Dentist");
    let p = plan(
        &Device::held(Held::Event(&row)),
        &remote,
        &events(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Link(_)), "{p:?}");
}

#[test]
fn done_and_reopen_come_with_their_times() {
    let row = task_row("Buy milk");
    let mut remote = remote_task("t-1", "v2", "Buy milk");
    remote.fields.done = true;
    remote.fields.done_at = Some(UnixSecs::new(SYNCED + 120));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    let done = task_of(&p).clone();
    assert!(done.done);
    assert_eq!(done.done_at, Some(SYNCED + 120));

    let mut again = remote_task("t-1", "v3", "Buy milk");
    again.fields.done = false;
    let mut held = done;
    held.link = Some(link(Slot::Task, "t-1", "v2", held.changed));
    let p = plan(
        &Device::held(held_task(&held)),
        &again,
        &tasks(Kind::CalDav),
    );
    let reopened = task_of(&p);
    assert!(!reopened.done);
    assert_eq!(reopened.done_at, None, "a reopened task has no done time");
}

#[test]
fn a_done_task_without_a_time_takes_the_devices_then_the_change_time_then_now() {
    let mut row = task_row("Buy milk");
    row.done = true;
    row.done_at = Some(SYNCED - 5);
    let mut remote = remote_task("t-1", "v2", "Buy milk, 2 l");
    remote.fields.done = true;
    remote.modified = Some(UnixSecs::new(SYNCED + 30));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::Google),
    );
    assert_eq!(task_of(&p).done_at, Some(SYNCED - 5));

    let open = task_row("Buy milk");
    let p = plan(
        &Device::held(held_task(&open)),
        &remote,
        &tasks(Kind::Google),
    );
    assert_eq!(task_of(&p).done_at, Some(SYNCED + 30));

    remote.modified = None;
    let p = plan(
        &Device::held(held_task(&open)),
        &remote,
        &tasks(Kind::Google),
    );
    assert_eq!(task_of(&p).done_at, Some(NOW));
}

#[test]
fn a_task_done_longer_ago_than_the_limit_is_not_brought_in() {
    let past = P_CONN_DONE_PAST.get() as i64 / 1000;
    let mut remote = remote_task("t-9", "v1", "Old");
    remote.fields.done = true;
    remote.fields.done_at = Some(UnixSecs::new(NOW - past - 1));
    let p = plan(&Device::none(), &remote, &tasks(Kind::Google));
    assert!(matches!(p, Plan::Nothing), "{p:?}");

    remote.fields.done_at = Some(UnixSecs::new(NOW - past));
    let p = plan(&Device::none(), &remote, &tasks(Kind::Google));
    assert!(
        matches!(p, Plan::Create(_)),
        "the limit itself is in: {p:?}"
    );

    remote.fields.done_at = None;
    remote.modified = Some(UnixSecs::new(NOW - past - 1));
    let p = plan(&Device::none(), &remote, &tasks(Kind::Google));
    assert!(
        matches!(p, Plan::Nothing),
        "the change time stands in: {p:?}"
    );
}

#[test]
fn a_linked_task_done_long_ago_still_follows_the_other_side() {
    let row = task_row("Old");
    let mut remote = remote_task("t-1", "v2", "Old");
    remote.fields.done = true;
    remote.fields.done_at = Some(UnixSecs::new(NOW - 90 * 86_400));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::Google),
    );
    assert!(task_of(&p).done);
}

#[test]
fn a_repeating_remote_task_comes_as_its_current_instance() {
    let mut remote = remote_task("t-9", "v1", "Water plants");
    remote.fields.repeats = true;
    remote.fields.due = Some(when(date(2026, 11, 20), None, None));
    let p = plan(&Device::none(), &remote, &tasks(Kind::CalDav));
    let t = task_of(&p);
    assert!(t.series.is_none(), "a plain task");
    assert_eq!(t.body.due_date.as_deref(), Some("2026-11-20"));

    let mut row = task_row("Water plants");
    row.series = Some(SeriesRow {
        id: 2,
        rule: crate::agenda::journal::RuleRow::Days(7),
    });
    let mut next = remote_task("t-1", "v2", "Water plants");
    next.fields.due = Some(when(date(2026, 11, 27), None, None));
    let p = plan(&Device::held(held_task(&row)), &next, &tasks(Kind::CalDav));
    assert_eq!(
        task_of(&p).series,
        row.series,
        "a device series stays the device's"
    );
}

#[test]
fn a_remote_due_date_with_a_time_keeps_its_zone_and_the_phrase_goes() {
    let mut row = task_row("Call");
    row.body.due_date = Some("2026-11-20".to_owned());
    row.body.zone = Some("Europe/Berlin".to_owned());
    row.body.date_phrase = "on Friday".to_owned();
    let mut remote = remote_task("t-1", "v2", "Call");
    remote.fields.due = Some(when(date(2026, 11, 21), at(15, 0), Some("Europe/London")));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    let t = task_of(&p);
    assert_eq!(
        (
            t.body.due_date.as_deref(),
            t.body.due_time.as_deref(),
            t.body.zone.as_deref()
        ),
        (Some("2026-11-21"), Some("15:00"), Some("Europe/London"))
    );
    assert_eq!(
        t.body.date_phrase, "",
        "the speaker's words no longer describe the date"
    );
}

#[test]
fn remote_reminders_come_as_the_others_and_in_the_devices_zone() {
    let mut remote = remote_event("e-9", "v1", "Dentist");
    remote.fields.reminders = vec![
        RemoteReminder::Before(15),
        RemoteReminder::At(UnixSecs::new(1_796_108_400)), // 2026-12-01 07:00 UTC
    ];
    let e = created_event(&remote);
    assert_eq!(e.reminders.len(), 2);
    assert!(e
        .reminders
        .iter()
        .all(|r| r.o && r.state == ReminderStateRow::Pending));
    let ReminderSpecRow::At(w) = &e.reminders[1].spec else {
        panic!()
    };
    assert_eq!(
        (w.date.as_str(), w.time.as_deref(), w.zone.as_str()),
        ("2026-12-01", Some("08:00"), "Europe/Berlin")
    );
}

#[test]
fn tags_come_as_names_for_the_app_to_resolve() {
    let mut remote = remote_task("t-9", "v1", "Call");
    remote.fields.tags = vec!["Family".to_owned(), "family".to_owned(), "home".to_owned()];
    let p = plan(&Device::none(), &remote, &tasks(Kind::CalDav));
    assert_eq!(
        p.made().unwrap().tags.as_deref(),
        Some(&["Family".to_owned(), "home".to_owned()][..])
    );
    let none = plan(
        &Device::none(),
        &remote_task("t-9", "v1", "Call"),
        &tasks(Kind::CalDav),
    );
    assert_eq!(none.made().unwrap().tags, None);
}
