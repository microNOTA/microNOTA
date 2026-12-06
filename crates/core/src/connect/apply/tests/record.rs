// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A plan as a record: what `act` makes of one remote item against an agenda.

use super::*;
use crate::agenda::arena::TextRef;
use crate::agenda::journal::Op;
use crate::agenda::journal::{ReminderSpecRow, ReminderStateRow};
use crate::agenda::model::{Agenda, Source, Task, TaskBody};
use crate::connect::apply::{act, Act, Did};
use crate::connect::conv::RemoteReminder;
use crate::connect::{Gone, Link, Reason, Subject, What};
use crate::outlet::undo::Item;

fn link_of(agenda: &mut Agenda, id: &str, v: &str, ds: i64, e: Epoch) -> Link {
    let mut text = |s: &str| agenda.add_text(s).unwrap();
    Link {
        slot: Slot::Task,
        epoch: e,
        id: text(id),
        version: text(v),
        ds: UnixSecs::new(ds),
        href: TextRef::EMPTY,
        occ: TextRef::EMPTY,
    }
}

/// An agenda with one task `Water` linked to `r1` (version `v1`, synced at `SYNCED`).
pub(super) fn agenda_with(e: Epoch) -> Agenda {
    let mut agenda = Agenda::new();
    let title = agenda.add_text("Water").unwrap();
    let id = agenda
        .add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, crate::agenda::model::ProjectId::INBOX),
                Source::Page,
                UnixSecs::new(SYNCED),
            )
        })
        .unwrap();
    let link = link_of(&mut agenda, "r1", "v1", SYNCED, e);
    assert!(agenda.set_link(Subject::Task(id), Some(link)));
    agenda
}

pub(super) fn tomb(agenda: &mut Agenda, id: &str, v: &str, at: i64) {
    let mut text = |s: &str| agenda.add_text(s).unwrap();
    let gone = Gone {
        slot: Slot::Task,
        epoch: epoch(),
        what: What::Task,
        id: text(id),
        version: text(v),
        href: TextRef::EMPTY,
        occ: TextRef::EMPTY,
        list: TextRef::EMPTY,
        at: UnixSecs::new(at),
    };
    agenda.add_gone(gone).unwrap();
}

pub(super) fn modified(mut item: RemoteItem, at: i64) -> RemoteItem {
    item.modified = Some(UnixSecs::new(at));
    item
}

pub(super) fn wrote(act: Act) -> crate::connect::apply::Write {
    match act {
        Act::Write(write) => write,
        Act::Nothing => panic!("nothing"),
        Act::Deferred => panic!("deferred"),
        Act::Refuse { why, .. } => panic!("refused {why:?}"),
        Act::Tag(..) => panic!("a tag"),
        Act::Delete(_) => panic!("a delete"),
    }
}

#[test]
fn an_item_is_found_by_its_link_in_its_own_connection_only() {
    let agenda = agenda_with(epoch());
    let env = tasks(Kind::CalDav);
    let item = modified(remote_task("r1", "v2", "Water more"), NOW);
    let write = wrote(act(&agenda, &item, &env, &[]));
    assert_eq!(
        write.did,
        Some(Did::Changed),
        "found: a change, not a second task"
    );
    assert!(matches!(&write.op, Op::TaskSet { task } if task.id == 1));

    let other = agenda_with(Epoch::new(0x0102_0304).unwrap());
    let write = wrote(act(&other, &item, &env, &[]));
    assert_eq!(
        write.did,
        Some(Did::Created),
        "a link of another epoch is not this connection's"
    );
}

#[test]
fn a_new_item_takes_the_next_free_number_and_leaves_a_create_line() {
    let agenda = agenda_with(epoch());
    let write = wrote(act(
        &agenda,
        &remote_task("r9", "v1", "Fresh"),
        &tasks(Kind::CalDav),
        &[],
    ));
    let Op::TaskSet { task } = &write.op else {
        panic!("a task");
    };
    assert_eq!(task.id, agenda.next_ids().task);
    let draft = write.draft.expect("a line");
    assert_eq!(draft.item, Item::Task(task.id));
    assert!(draft.before.is_none());
    assert_eq!(write.names, ["r9".to_owned(), format!("t{}", task.id)]);
}

#[test]
fn a_tag_the_agenda_lacks_comes_first_and_one_that_cannot_be_made_is_left_off() {
    let agenda = Agenda::new();
    let mut item = remote_task("r1", "v1", "Paint");
    item.fields.tags = vec!["Errands".to_owned()];
    let env = tasks(Kind::Microsoft);
    let Act::Tag(key, write) = act(&agenda, &item, &env, &[]) else {
        panic!("the tag first");
    };
    assert_eq!(key, "errands");
    assert!(matches!(write.op, Op::TagSet { .. }));
    let write = wrote(act(&agenda, &item, &env, &[key]));
    let Op::TaskSet { task } = write.op else {
        panic!("a task");
    };
    assert!(task.body.labels.is_empty(), "left off");
}

#[test]
fn an_event_without_a_start_or_a_task_over_the_limit_is_refused_with_its_reason() {
    let agenda = Agenda::new();
    let bare = remote_task("e1", "v1", "No start");
    let refused = act(&agenda, &bare, &events(Kind::CalDav), &[]);
    assert!(matches!(
        refused,
        Act::Refuse {
            why: Reason::Malformed,
            ..
        }
    ));
    let long = remote_task("r1", "v1", &"x".repeat(2_001));
    assert!(matches!(
        act(&agenda, &long, &tasks(Kind::CalDav), &[]),
        Act::Refuse {
            why: Reason::TooLong,
            ..
        }
    ));
    let spaces = remote_task("r2", "v1", "   ");
    assert!(matches!(
        act(&agenda, &spaces, &tasks(Kind::CalDav), &[]),
        Act::Refuse {
            why: Reason::Malformed,
            ..
        }
    ));
}

#[test]
fn a_title_is_trimmed_as_the_page_does() {
    let agenda = Agenda::new();
    let write = wrote(act(
        &agenda,
        &remote_task("r1", "v1", "  Padded  "),
        &tasks(Kind::CalDav),
        &[],
    ));
    let Op::TaskSet { task } = write.op else {
        panic!("a task");
    };
    assert_eq!(task.body.title, "Padded");
}

#[test]
fn a_reminder_of_the_other_side_arrives_pending_and_marked() {
    let agenda = Agenda::new();
    let mut item = remote_task("r1", "v1", "Call");
    item.fields.reminders = vec![RemoteReminder::At(UnixSecs::new(NOW - 86_400))];
    let write = wrote(act(&agenda, &item, &tasks(Kind::CalDav), &[]));
    let Op::TaskSet { task } = write.op else {
        panic!("a task");
    };
    assert_eq!(task.body.reminders.len(), 1);
    assert!(task.body.reminders[0].o);
    assert!(matches!(
        task.body.reminders[0].spec,
        ReminderSpecRow::At(_)
    ));
    assert_eq!(task.body.reminders[0].state, ReminderStateRow::Pending);
}

mod hostile {
    use proptest::prelude::*;

    use super::*;
    use crate::agenda::journal::{validate, Record, Src};

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// Whatever the other side says, `act` is a refusal or a record the agenda accepts: never a panic,
        /// never a record `validate` would turn down.
        #[test]
        fn an_item_is_refused_or_a_record_the_agenda_accepts(
            title in ".{0,3000}",
            notes in ".{0,3000}",
            tags in proptest::collection::vec(".{0,60}", 0..4),
            zone in proptest::option::of("[A-Za-z/_]{0,20}"),
            done in any::<bool>(),
            minutes in 0u32..=u32::MAX,
            slot_is_task in any::<bool>(),
            kind in prop_oneof![Just(Kind::CalDav), Just(Kind::Microsoft), Just(Kind::Google)],
        ) {
            let agenda = Agenda::new();
            let mut remote = remote_task("x1", "v1", &title);
            remote.fields.notes = notes;
            remote.fields.tags = tags;
            remote.fields.done = done;
            remote.fields.start = Some(when(date(2026, 12, 2), at(9, 0), zone.as_deref()));
            remote.fields.due = Some(when(date(2026, 12, 2), None, None));
            remote.fields.reminders = vec![RemoteReminder::Before(minutes)];
            let env = if slot_is_task { tasks(kind) } else { events(kind) };
            let mut skipped = Vec::new();
            for _ in 0..8 {
                match act(&agenda, &remote, &env, &skipped) {
                    Act::Tag(key, write) => {
                        // a tag is not made here: the round after must not ask for it again
                        let is_tag = matches!(write.op, Op::TagSet { .. });
                        prop_assert!(is_tag);
                        skipped.push(key);
                    }
                    Act::Write(write) | Act::Delete(write) => {
                        let record = Record { seq: 1, at: write.at.get(), src: Some(Src::Connector), cmd: None, op: write.op };
                        prop_assert!(validate(&agenda, &record).is_ok());
                        break;
                    }
                    _ => break,
                }
            }
        }
    }
}
