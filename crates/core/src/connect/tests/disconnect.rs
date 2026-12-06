// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Disconnect keeps every item and sends nothing to the other side (the host half of the
//! scenario): the row's links, tombstones and pending creates go in one `link.drop`; a reconnect with *Only new items* sends none
//! of the items; the other row, the device's items and the reminders of the other side stay.

use super::super::apply::disconnect;
use super::super::{
    waiting, ConnSettings, ConnState, Epoch, First, Gone, Link, ListChoice, Pending, Remind, Slot,
    Subject, What,
};
use super::{caldav, epoch};
use crate::agenda::arena::TextRef;
use crate::agenda::journal::{apply, Record, Src};
use crate::agenda::model::{
    Agenda, Event, ProjectId, Reminder, ReminderSpec, Source, Task, TaskBody, TaskId,
};
use crate::time::UnixSecs;

const OLD: i64 = 500;
const FROM: i64 = 1_000;

fn ts(n: i64) -> UnixSecs {
    UnixSecs::new(n)
}

fn link(agenda: &mut Agenda, slot: Slot, id: &str) -> Link {
    Link {
        slot,
        epoch: epoch(),
        id: agenda.add_text(id).unwrap(),
        version: agenda.add_text("v1").unwrap(),
        ds: ts(OLD),
        href: TextRef::EMPTY,
        occ: TextRef::EMPTY,
    }
}

/// Two linked tasks (one with a reminder of the other side), a task never synced, a linked event of the other row, a
/// tombstone and a pending create of each row.
struct Rig {
    agenda: Agenda,
    synced: TaskId,
    other_row: crate::agenda::model::EventId,
}

fn rig() -> Rig {
    let mut agenda = Agenda::new();
    let task = |agenda: &mut Agenda, title: &str| -> TaskId {
        let title = agenda.add_text(title).unwrap();
        agenda
            .add_task(|id| {
                Task::new(
                    id,
                    TaskBody::new(title, ProjectId::INBOX),
                    Source::Page,
                    ts(OLD),
                )
            })
            .unwrap()
    };
    let synced = task(&mut agenda, "Synced");
    let second = task(&mut agenda, "Second");
    let _unsynced = task(&mut agenda, "Never sent");
    for (id, remote) in [(synced, "r1"), (second, "r2")] {
        let l = link(&mut agenda, Slot::Task, remote);
        agenda.set_link(Subject::Task(id), Some(l));
    }
    let reminders = agenda
        .add_reminders(&[Reminder {
            other: true,
            ..Reminder::new(ReminderSpec::Before(15))
        }])
        .unwrap();
    agenda.task_mut(synced).unwrap().body.reminders = reminders;
    let title = agenda.add_text("Dentist").unwrap();
    let other_row = agenda
        .add_event(|id| Event::new(id, title, Source::Page, ts(OLD)))
        .unwrap();
    let l = link(&mut agenda, Slot::Cal, "ev1");
    agenda.set_link(Subject::Event(other_row), Some(l));
    for (slot, what, id) in [
        (Slot::Task, What::Task, "gone-t"),
        (Slot::Cal, What::Event, "gone-e"),
    ] {
        let gone = Gone {
            slot,
            epoch: epoch(),
            what,
            id: agenda.add_text(id).unwrap(),
            version: TextRef::EMPTY,
            href: TextRef::EMPTY,
            occ: TextRef::EMPTY,
            list: TextRef::EMPTY,
            at: ts(OLD),
        };
        agenda.add_gone(gone).unwrap();
    }
    for slot in [Slot::Task, Slot::Cal] {
        agenda
            .set_pending(Pending {
                slot,
                epoch: epoch(),
                task: second,
                at: ts(OLD),
            })
            .unwrap();
    }
    Rig {
        agenda,
        synced,
        other_row,
    }
}

fn state(settings: &ConnSettings, from: i64, first: First) -> ConnState {
    let mut state = ConnState::new(settings.kind, settings.epoch, ts(from));
    state.first = Some(first);
    state.lists = vec![ListChoice {
        id: "inbox-list".to_owned(),
        name: "Inbox".to_owned(),
        project: ProjectId::INBOX.get(),
        default: true,
        cursor: None,
    }];
    state
}

fn titles(agenda: &Agenda) -> Vec<String> {
    agenda
        .tasks()
        .map(|t| agenda.text(t.body.title).to_owned())
        .collect()
}

#[test]
fn disconnect_drops_the_rows_links_tombstones_and_pending_creates_and_keeps_every_item() {
    let mut r = rig();
    let before = titles(&r.agenda);
    let record = Record::new(1, FROM, Src::Connector, disconnect(Slot::Task, epoch()));
    apply(&mut r.agenda, &record).unwrap();
    assert_eq!(
        titles(&r.agenda),
        before,
        "every item stays, none is deleted"
    );
    assert!(r.agenda.tasks().all(|t| t.link.is_none()), "unlinked");
    assert_eq!(r.agenda.gone().len(), 1, "the other row's tombstone stays");
    assert_eq!(r.agenda.gone()[0].slot, Slot::Cal);
    assert_eq!(r.agenda.pending_creates().len(), 1);
    assert_eq!(r.agenda.pending_creates()[0].slot, Slot::Cal);
    assert!(
        r.agenda.event(r.other_row).unwrap().link.is_some(),
        "the Calendar row is another connection"
    );
}

#[test]
fn disconnect_of_another_connection_epoch_drops_nothing() {
    let mut r = rig();
    let other = Epoch::new(0x0000_00aa).unwrap();
    apply(
        &mut r.agenda,
        &Record::new(1, FROM, Src::Connector, disconnect(Slot::Task, other)),
    )
    .unwrap();
    assert!(r.agenda.tasks().filter(|t| t.link.is_some()).count() == 2);
    assert_eq!(r.agenda.gone().len(), 2);
}

#[test]
fn nothing_is_left_to_send_to_the_dropped_connection() {
    let mut r = rig();
    let settings = caldav();
    let old = state(&settings, OLD, First::Send);
    assert_eq!(
        waiting(&r.agenda, &old, &settings, Slot::Task)
            .deletes
            .len(),
        1
    );
    apply(
        &mut r.agenda,
        &Record::new(1, FROM, Src::Connector, disconnect(Slot::Task, epoch())),
    )
    .unwrap();
    assert!(
        waiting(&r.agenda, &old, &settings, Slot::Task)
            .deletes
            .is_empty(),
        "no delete goes to the other side after Disconnect"
    );
}

#[test]
fn a_reconnect_with_only_new_items_sends_none_of_them_and_send_my_items_sends_them_as_new() {
    let mut r = rig();
    apply(
        &mut r.agenda,
        &Record::new(1, FROM, Src::Connector, disconnect(Slot::Task, epoch())),
    )
    .unwrap();
    let mut again = caldav();
    again.epoch = Epoch::new(0x7777_0001).unwrap();
    let new_only = state(&again, FROM + 100, First::New);
    let w = waiting(&r.agenda, &new_only, &again, Slot::Task);
    assert!(w.is_empty(), "none of the items goes out: {w:?}");
    let send = state(&again, FROM + 100, First::Send);
    let w = waiting(&r.agenda, &send, &again, Slot::Task);
    assert_eq!(
        w.creates.len(),
        3,
        "the user's other choice: as new items of the new link"
    );
    assert!(w.deletes.is_empty() && w.updates.is_empty());
}

#[test]
fn the_reminders_of_the_other_side_stay_and_stop_ringing() {
    let mut r = rig();
    let held = |agenda: &Agenda| {
        let task = agenda.task(r.synced).unwrap();
        (agenda.reminders(task.body.reminders).to_vec(), task.link)
    };
    let (list, linked) = held(&r.agenda);
    assert!(
        Remind::ALL.rings(&list[0], linked.map(|l| l.slot)),
        "rings while connected"
    );
    apply(
        &mut r.agenda,
        &Record::new(1, FROM, Src::Connector, disconnect(Slot::Task, epoch())),
    )
    .unwrap();
    let (list, linked) = held(&r.agenda);
    assert_eq!(list.len(), 1, "stays on the item");
    assert!(list[0].other);
    assert!(
        !Remind::ALL.rings(&list[0], linked.map(|l| l.slot)),
        "no connection, no switch: it never rings"
    );
}
