// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first read links instead of doubling: what `act` makes
//! of a remote item that has no link on the device when the read is the connection's first.

use super::record::{modified, wrote};
use super::*;
use crate::agenda::journal::{apply, Op, ProjectRow, Record, Src};
use crate::agenda::model::Agenda;
use crate::connect::apply::{act, Act, Did};
use crate::outlet::undo::{Prior, What};

fn run(agenda: &mut Agenda, op: Op) {
    let record = Record::new(1, NOW, Src::Page, op);
    apply(agenda, &record).expect("the record applies");
}

fn first(slot: Slot, project: Option<u32>) -> Env<'static> {
    Env {
        first: true,
        project,
        ..env(slot, Kind::CalDav)
    }
}

/// A device task "Call Anna" in Inbox, not linked, changed an hour ago.
pub(super) fn unlinked_task(title: &str, project_id: u32) -> TaskRow {
    let mut row = task_row(title);
    row.body.project_id = project_id;
    row.link = None;
    row
}

pub(super) fn agenda_of(tasks: &[TaskRow], events: &[EventRow]) -> Agenda {
    let mut agenda = Agenda::new();
    for task in tasks {
        run(&mut agenda, Op::TaskSet { task: task.clone() });
    }
    for event in events {
        run(
            &mut agenda,
            Op::EventSet {
                event: event.clone(),
            },
        );
    }
    agenda
}

fn unlinked_event(title: &str) -> EventRow {
    EventRow {
        link: None,
        ..event_row(title)
    }
}

fn written(act: Act) -> crate::connect::apply::Write {
    wrote(act)
}

fn apply_write(agenda: &mut Agenda, write: &crate::connect::apply::Write) {
    run(agenda, write.op.clone());
}

#[test]
fn an_unlinked_task_and_the_remote_one_of_the_same_title_and_list_are_linked_as_one() {
    let agenda = agenda_of(&[unlinked_task("Call Anna", 1)], &[]);
    let remote = remote_task("r5", "v1", "Call Anna");
    let write = written(act(&agenda, &remote, &first(Slot::Task, Some(1)), &[]));
    assert_eq!(write.did, Some(Did::Linked), "linked, nothing doubled");
    let Op::LinkSet { rows, .. } = &write.op else {
        panic!("only the link is set, got a record that changes the task");
    };
    assert_eq!((rows[0].id.as_str(), rows[0].v.as_str()), ("r5", "v1"));
    assert_eq!(rows[0].ds, SYNCED, "in sync: the device's stamp");
}

#[test]
fn the_match_is_for_the_first_read_only() {
    let agenda = agenda_of(&[unlinked_task("Call Anna", 1)], &[]);
    let remote = remote_task("r5", "v1", "Call Anna");
    let env = Env {
        first: false,
        ..first(Slot::Task, Some(1))
    };
    let write = written(act(&agenda, &remote, &env, &[]));
    assert_eq!(write.did, Some(Did::Created), "a later read creates it");
}

#[test]
fn the_title_is_matched_the_way_names_are_normalised() {
    let agenda = agenda_of(&[unlinked_task("Café  bestellen", 1)], &[]);
    let remote = remote_task("r5", "v1", "cafe-Bestellen");
    let write = written(act(&agenda, &remote, &first(Slot::Task, Some(1)), &[]));
    assert_eq!(
        write.did,
        Some(Did::Lost),
        "matched: the spelling differs, so the device's wins"
    );
    assert!(
        matches!(write.op, Op::LinkSet { .. }),
        "and nothing is doubled"
    );
}

#[test]
fn another_list_another_title_or_a_list_nobody_chose_matches_nothing() {
    let mut agenda = agenda_of(&[unlinked_task("Call Anna", 1)], &[]);
    let project = ProjectRow {
        id: 2,
        title: "Garden".to_owned(),
        description: String::new(),
        aliases: Vec::new(),
        archived: false,
        order: 2,
        changed: SYNCED,
        parent: None,
        link: None,
    };
    run(&mut agenda, Op::ProjectSet { project });
    for (title, project) in [
        ("Call Anna", Some(2)),
        ("Call Anne", Some(1)),
        ("Call Anna", None),
    ] {
        let remote = remote_task("r5", "v1", title);
        let write = written(act(&agenda, &remote, &first(Slot::Task, project), &[]));
        assert_eq!(write.did, Some(Did::Created), "{title} {project:?}");
    }
}

#[test]
fn a_device_item_is_matched_once_a_second_remote_item_of_the_title_is_new() {
    let mut agenda = agenda_of(&[unlinked_task("Call Anna", 1)], &[]);
    let env = first(Slot::Task, Some(1));
    let one = written(act(
        &agenda,
        &remote_task("r5", "v1", "Call Anna"),
        &env,
        &[],
    ));
    assert_eq!(one.did, Some(Did::Linked));
    apply_write(&mut agenda, &one);
    let two = written(act(
        &agenda,
        &remote_task("r6", "v1", "Call Anna"),
        &env,
        &[],
    ));
    assert_eq!(two.did, Some(Did::Created), "the first one holds the task");
    let again = act(&agenda, &remote_task("r5", "v1", "Call Anna"), &env, &[]);
    assert!(
        matches!(again, Act::Nothing),
        "the same version of the linked one again is nothing"
    );
}

#[test]
fn an_item_linked_to_another_epoch_counts_as_unlinked_and_one_of_this_connection_is_not_matched() {
    let mut other = unlinked_task("Call Anna", 1);
    other.link = Some(LinkRow {
        e: Epoch::new(0x0102_0304).unwrap(),
        ..link(Slot::Task, "old", "v9", SYNCED)
    });
    let agenda = agenda_of(&[other], &[]);
    let env = first(Slot::Task, Some(1));
    let write = written(act(
        &agenda,
        &remote_task("r5", "v1", "Call Anna"),
        &env,
        &[],
    ));
    assert_eq!(
        write.did,
        Some(Did::Linked),
        "a reconnect links the old item"
    );

    let mut mine = unlinked_task("Call Anna", 1);
    mine.link = Some(link(Slot::Task, "r1", "v1", SYNCED));
    let agenda = agenda_of(&[mine], &[]);
    let write = written(act(
        &agenda,
        &remote_task("r5", "v1", "Call Anna"),
        &env,
        &[],
    ));
    assert_eq!(write.did, Some(Did::Created), "linked to r1 already");
}

#[test]
fn when_they_differ_the_devices_version_wins_even_against_a_later_remote_time() {
    let agenda = agenda_of(&[unlinked_task("Call Anna", 1)], &[]);
    let mut remote = modified(remote_task("r5", "v1", "Call Anna"), NOW - 60);
    remote.fields.notes = "number is on the fridge".to_owned();
    let write = written(act(&agenda, &remote, &first(Slot::Task, Some(1)), &[]));
    assert_eq!(write.did, Some(Did::Lost), "the device wins");
    let Op::LinkSet { rows, .. } = &write.op else {
        panic!("the device's task is not changed");
    };
    assert_eq!(rows[0].ds, SYNCED - 1, "it waits as an update");
    let draft = write.draft.expect("the other side's version is kept");
    assert_eq!(draft.what, What::Changed);
    assert!(
        matches!(&draft.before, Some(Prior::Task(row)) if row.body.description == "number is on the fridge"),
        "the line brings the other side's version back"
    );
}

#[test]
fn the_same_remote_change_in_a_later_read_still_wins_by_time() {
    let mut row = unlinked_task("Call Anna", 1);
    row.link = Some(link(Slot::Task, "r5", "v0", SYNCED - 10));
    row.changed = SYNCED;
    let agenda = agenda_of(&[row], &[]);
    let mut remote = modified(remote_task("r5", "v1", "Call Anna"), NOW - 60);
    remote.fields.notes = "number is on the fridge".to_owned();
    let write = written(act(&agenda, &remote, &first(Slot::Task, Some(1)), &[]));
    assert_eq!(
        write.did,
        Some(Did::Changed),
        "a linked item follows the conflict rule"
    );
}

#[test]
fn a_deleted_remote_item_or_one_without_a_title_matches_nothing() {
    let agenda = agenda_of(&[unlinked_task("Call Anna", 1), unlinked_task("", 1)], &[]);
    let env = first(Slot::Task, Some(1));
    let gone = RemoteItem::gone(RemoteRef::new("r5", "v2"));
    assert!(matches!(act(&agenda, &gone, &env, &[]), Act::Nothing));
    let bare = remote_task("r6", "v1", "");
    let outcome = act(&agenda, &bare, &env, &[]);
    assert!(
        !matches!(&outcome, Act::Write(w) if w.did == Some(Did::Linked)),
        "an empty title is no match"
    );
}

#[test]
fn an_event_matches_on_title_and_the_same_start_to_the_minute() {
    let agenda = agenda_of(&[], &[unlinked_event("Dentist")]);
    let env = first(Slot::Cal, None);
    let same = remote_event("e5", "v1", "Dentist");
    let write = written(act(&agenda, &same, &env, &[]));
    assert_eq!(write.did, Some(Did::Linked), "the same for events");

    let mut later = remote_event("e5", "v1", "Dentist");
    later.fields.start = Some(when(date(2026, 12, 1), at(9, 1), Some("Europe/Berlin")));
    later.fields.end = Some(when(date(2026, 12, 1), at(10, 0), Some("Europe/Berlin")));
    let write = written(act(&agenda, &later, &env, &[]));
    assert_eq!(
        write.did,
        Some(Did::Created),
        "a minute off is another event"
    );

    let mut other_day = remote_event("e5", "v1", "Dentist");
    other_day.fields.start = Some(when(date(2026, 12, 2), at(9, 0), Some("Europe/Berlin")));
    other_day.fields.end = None;
    let write = written(act(&agenda, &other_day, &env, &[]));
    assert_eq!(write.did, Some(Did::Created));
}

#[test]
fn the_same_moment_in_another_zone_is_the_same_start() {
    let agenda = agenda_of(&[], &[unlinked_event("Dentist")]);
    let mut remote = remote_event("e5", "v1", "Dentist");
    remote.fields.start = Some(when(date(2026, 12, 1), at(8, 0), Some("UTC")));
    remote.fields.end = Some(when(date(2026, 12, 1), at(9, 0), Some("UTC")));
    let write = written(act(&agenda, &remote, &first(Slot::Cal, None), &[]));
    assert_eq!(write.did, Some(Did::Linked), "09:00 Berlin is 08:00 UTC");
}

#[test]
fn a_whole_day_event_matches_the_day_and_a_timed_one_does_not_match_a_whole_day() {
    let mut day = unlinked_event("Holiday");
    (day.start_time, day.end) = (None, EndRow::Point);
    let agenda = agenda_of(&[], &[day]);
    let env = first(Slot::Cal, None);
    let mut remote = remote_event("e5", "v1", "Holiday");
    remote.fields.start = Some(when(date(2026, 12, 1), None, None));
    remote.fields.end = Some(when(date(2026, 12, 2), None, None));
    assert_eq!(
        written(act(&agenda, &remote, &env, &[])).did,
        Some(Did::Linked)
    );
    let timed = remote_event("e6", "v1", "Holiday");
    assert_eq!(
        written(act(&agenda, &timed, &env, &[])).did,
        Some(Did::Created)
    );
}

#[test]
fn an_undated_device_event_is_never_matched() {
    let mut undated = unlinked_event("Dentist");
    (undated.start_date, undated.start_time, undated.zone) = (None, None, None);
    undated.end = EndRow::Point;
    let agenda = agenda_of(&[], &[undated]);
    let write = written(act(
        &agenda,
        &remote_event("e5", "v1", "Dentist"),
        &first(Slot::Cal, None),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Created));
}

mod hostile {
    use proptest::prelude::*;

    use super::*;
    use crate::normalise;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Whatever the other side's title, zone and start are, the first read is a record or a refusal, and only a title that
        /// normalises to the device's is ever linked.
        #[test]
        fn a_first_read_never_links_what_does_not_match_and_never_panics(
            title in ".{0,60}",
            zone in proptest::option::of("[A-Za-z/_]{0,20}"),
            hour in 0u8..24,
            slot_is_task in any::<bool>(),
        ) {
            let agenda = agenda_of(
                &[unlinked_task("Call Anna", 1)],
                &[unlinked_event("Dentist")],
            );
            let mut remote = remote_event("x1", "v1", &title);
            remote.fields.start = Some(when(date(2026, 12, 1), at(hour, 0), zone.as_deref()));
            let env = if slot_is_task { first(Slot::Task, Some(1)) } else { first(Slot::Cal, None) };
            let device = if slot_is_task { "Call Anna" } else { "Dentist" };
            let outcome = act(&agenda, &remote, &env, &[]);
            if let Act::Write(write) = outcome {
                if matches!(write.did, Some(Did::Linked | Did::Lost)) {
                    prop_assert_eq!(normalise::key(&title), normalise::key(device));
                }
            }
        }
    }
}
