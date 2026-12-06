// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The keep rule: `fold(device) == remote` leaves the device's value alone.

use super::*;
use crate::connect::apply::fold::{self, Importance};
use crate::connect::apply::{plan, Device};
use crate::connect::conv::RemoteReminder;

fn changed_task(kind: Kind, row: &TaskRow, remote: &RemoteItem) -> Plan {
    plan(&Device::held(held_task(row)), remote, &tasks(kind))
}

#[test]
fn the_priority_tables_round_trip_what_they_can() {
    for p in [0, 1, 2, 3, 5] {
        assert_eq!(
            fold::caldav_priority_from(fold::caldav_priority_to(p)),
            p,
            "CalDAV {p}"
        );
    }
    assert_eq!(
        fold::caldav_priority_from(fold::caldav_priority_to(4)),
        5,
        "4 comes back as 5"
    );
    assert_eq!(fold::priority(Kind::CalDav, 4), Some(5));
    assert_eq!(fold::priority(Kind::Microsoft, 4), Some(5));
    assert_eq!(fold::priority(Kind::Microsoft, 2), Some(0));
    assert_eq!(fold::priority(Kind::Microsoft, 1), Some(1));
    assert_eq!(fold::priority(Kind::Google, 4), None);
    assert_eq!(fold::importance_to(3), Importance::High);
    assert_eq!(fold::caldav_priority_from(Some(9)), 1);
    assert_eq!(fold::caldav_priority_from(Some(5)), 2);
}

#[test]
fn priority_four_stays_four_under_to_dos_high_and_caldavs_do_now() {
    let mut row = task_row("Buy milk");
    row.body.priority = 4;
    for (kind, said) in [(Kind::Microsoft, 5), (Kind::CalDav, 5)] {
        let mut remote = remote_task("t-1", "v2", "Buy milk");
        remote.fields.priority = Some(said);
        let p = changed_task(kind, &row, &remote);
        assert!(
            matches!(p, Plan::Link(_)),
            "{kind:?}: nothing changes: {p:?}"
        );
    }
}

#[test]
fn a_changed_coarse_priority_replaces_the_devices() {
    let mut row = task_row("Buy milk");
    row.body.priority = 4;
    let mut remote = remote_task("t-1", "v2", "Buy milk");
    remote.fields.priority = Some(1);
    let p = changed_task(Kind::Microsoft, &row, &remote);
    assert_eq!(
        task_of(&p).body.priority,
        1,
        "low is not what high would say"
    );
    remote.fields.priority = None;
    let p = changed_task(Kind::Microsoft, &row, &remote);
    assert_eq!(
        task_of(&p).body.priority,
        0,
        "cleared on the other side, where the table says it can be held"
    );
}

#[test]
fn google_holds_no_priority_so_a_read_never_touches_it() {
    let mut row = task_row("Buy milk");
    row.body.priority = 3;
    let mut remote = remote_task("t-1", "v2", "Buy milk, 2 l");
    remote.fields.priority = Some(5);
    let p = changed_task(Kind::Google, &row, &remote);
    assert_eq!(task_of(&p).body.priority, 3);
}

#[test]
fn google_holds_no_tags_so_a_read_never_touches_them() {
    let row = task_row("Buy milk");
    let tags = vec!["home".to_owned()];
    let device = Device::held(Held::Task {
        row: &row,
        tags: &tags,
    });
    let remote = remote_task("t-1", "v2", "Buy milk, 2 l");
    let p = plan(&device, &remote, &tasks(Kind::Google));
    assert_eq!(p.made().unwrap().tags, None);

    let p = plan(&device, &remote, &tasks(Kind::CalDav));
    assert_eq!(
        p.made().unwrap().tags.as_deref(),
        Some(&[][..]),
        "where they can be held, empty is empty"
    );
}

#[test]
fn tags_that_match_by_name_keep_the_devices_spelling() {
    let row = task_row("Buy milk");
    let tags = vec!["Home".to_owned(), "errands".to_owned()];
    let mut remote = remote_task("t-1", "v2", "Buy milk");
    remote.fields.tags = vec!["errands".to_owned(), "home".to_owned()];
    let p = plan(
        &Device::held(Held::Task {
            row: &row,
            tags: &tags,
        }),
        &remote,
        &tasks(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Link(_)), "{p:?}");
}

fn dated(time: Option<&str>) -> TaskRow {
    let mut row = task_row("Call");
    row.body.due_date = Some("2026-11-20".to_owned());
    row.body.due_time = time.map(str::to_owned);
    row.body.zone = Some("Europe/Berlin".to_owned());
    row
}

#[test]
fn googles_date_for_a_date_and_time_keeps_the_time_and_a_moved_date_keeps_it_too() {
    let row = dated(Some("15:00"));
    let mut remote = remote_task("t-1", "v2", "Call");
    remote.fields.due = Some(when(date(2026, 11, 20), None, None));
    let p = changed_task(Kind::Google, &row, &remote);
    assert!(matches!(p, Plan::Link(_)), "same day: {p:?}");

    remote.fields.due = Some(when(date(2026, 11, 25), None, None));
    let p = changed_task(Kind::Google, &row, &remote);
    let t = task_of(&p);
    assert_eq!(
        (
            t.body.due_date.as_deref(),
            t.body.due_time.as_deref(),
            t.body.zone.as_deref()
        ),
        (Some("2026-11-25"), Some("15:00"), Some("Europe/Berlin"))
    );

    remote.fields.due = None;
    let p = changed_task(Kind::Google, &row, &remote);
    assert_eq!(
        task_of(&p).body.due_date,
        None,
        "a date cleared there is cleared here"
    );
}

#[test]
fn to_do_and_caldav_differ_on_a_date_alone() {
    let row = dated(Some("15:00"));
    let mut remote = remote_task("t-1", "v2", "Call");
    remote.fields.due = Some(when(date(2026, 11, 20), None, None));
    let p = changed_task(Kind::Microsoft, &row, &remote);
    assert!(
        matches!(p, Plan::Link(_)),
        "To Do may keep only the date: {p:?}"
    );
    let p = changed_task(Kind::CalDav, &row, &remote);
    assert_eq!(
        task_of(&p).body.due_time,
        None,
        "CalDAV holds the time: its date alone is a change"
    );
}

#[test]
fn a_time_that_names_the_same_moment_in_another_zone_is_kept_as_it_is() {
    let row = dated(Some("15:00"));
    let mut remote = remote_task("t-1", "v2", "Call");
    remote.fields.due = Some(when(date(2026, 11, 20), at(14, 0), Some("Etc/UTC")));
    let p = changed_task(Kind::CalDav, &row, &remote);
    assert!(matches!(p, Plan::Link(_)), "{p:?}");
}

#[test]
fn googles_reminders_are_never_touched_and_to_dos_second_one_stays() {
    let mut row = task_row("Call");
    row.body.reminders = vec![before(10), before(60)];
    let mut remote = remote_task("t-1", "v2", "Call, today");
    remote.fields.reminders = vec![RemoteReminder::Before(5)];
    let p = changed_task(Kind::Google, &row, &remote);
    assert_eq!(task_of(&p).body.reminders, row.body.reminders);

    let p = changed_task(Kind::Microsoft, &row, &remote);
    let rs = &task_of(&p).body.reminders;
    assert_eq!(rs.len(), 2);
    assert_eq!(
        (rs[0].spec.clone(), rs[0].o),
        (ReminderSpecRow::Before(5), true)
    );
    assert_eq!(
        rs[1],
        before(60),
        "the second one is the device's: To Do holds only the first"
    );

    remote.fields.reminders = vec![RemoteReminder::Before(10)];
    let p = changed_task(Kind::Microsoft, &row, &remote);
    assert!(
        matches!(p, Plan::Link(_)) || task_of(&p).body.reminders == row.body.reminders,
        "{p:?}"
    );
}

#[test]
fn googles_calendar_holds_the_first_reminder_of_an_event_and_the_others_stay() {
    let mut remote = remote_event("e-9", "v1", "Dentist");
    remote.fields.reminders = vec![RemoteReminder::Before(15)];
    let p = plan(&Device::none(), &remote, &events(Kind::Google));
    let made = event_of(&p);
    assert_eq!(made.reminders.len(), 1, "the popup comes to the device");
    assert!(made.reminders[0].o, "marked as the other side's");

    // a second reminder of the device stays beside the one Google holds, and the first follows Google's change
    let mut row = event_row("Dentist");
    row.reminders = vec![before(10), before(60)];
    let mut remote = remote_event("e-9", "v2", "Dentist");
    remote.fields.reminders = vec![RemoteReminder::Before(5)];
    let p = plan(
        &Device::held(Held::Event(&row)),
        &remote,
        &events(Kind::Google),
    );
    let rs = &event_of(&p).reminders;
    assert_eq!(rs.len(), 2);
    assert_eq!(rs[0].spec, ReminderSpecRow::Before(5));
    assert_eq!(rs[1], before(60), "Google holds only the first");
}

#[test]
fn caldav_reminders_the_device_has_keep_their_state_and_a_missing_one_goes() {
    let mut row = task_row("Call");
    let mut snoozed = before(10);
    snoozed.state = ReminderStateRow::Snoozed(NOW + 100);
    row.body.reminders = vec![snoozed.clone(), before(60)];
    let mut remote = remote_task("t-1", "v2", "Call");
    remote.fields.reminders = vec![RemoteReminder::Before(10), RemoteReminder::Before(30)];
    let p = changed_task(Kind::CalDav, &row, &remote);
    let rs = &task_of(&p).body.reminders;
    assert_eq!(rs.len(), 2);
    assert_eq!(
        rs[0], snoozed,
        "a reminder both have keeps its row and state"
    );
    assert_eq!(
        (rs[1].spec.clone(), rs[1].o),
        (ReminderSpecRow::Before(30), true)
    );
}

#[test]
fn what_the_device_holds_alone_is_never_lost_to_a_read() {
    let mut row = event_row("Dentist");
    row.date_phrase = "next Tuesday".to_owned();
    row.people = vec!["Anna".to_owned()];
    let p = plan(
        &Device::held(Held::Event(&row)),
        &remote_event("e-1", "v2", "Dentist"),
        &events(Kind::Google),
    );
    let Plan::Link(_) = p else { panic!("{p:?}") };
}
