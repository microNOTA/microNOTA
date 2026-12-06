// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A create without a key is found again by its list and title: what `act`
//! makes of a Google task that has no link on the device while the device holds a pending row for an unlinked task.

use super::first::{agenda_of, unlinked_task};
use super::record::{modified, wrote};
use super::*;
use crate::agenda::journal::{apply, Op, Record, Src};
use crate::agenda::model::{Agenda, TaskId};
use crate::connect::apply::{act, Act, Did};
use crate::connect::Pending;

/// When the device wrote the pending row.
const AT: i64 = NOW - 600;

fn env_in(project: Option<u32>) -> Env<'static> {
    Env {
        project,
        ..env(Slot::Task, Kind::Google)
    }
}

/// The agenda with the unlinked tasks of `titles` (numbers 1, 2, …) and a pending row for each, written at `AT`.
fn pended(titles: &[&str]) -> Agenda {
    let rows: Vec<_> = titles
        .iter()
        .zip(1..)
        .map(|(title, n)| {
            let mut row = unlinked_task(title, 1);
            row.id = n;
            row
        })
        .collect();
    let mut agenda = agenda_of(&rows, &[]);
    for n in 1..=titles.len() as u32 {
        agenda
            .set_pending(Pending {
                slot: Slot::Task,
                epoch: epoch(),
                task: TaskId::new(n).unwrap(),
                at: UnixSecs::new(AT),
            })
            .unwrap();
    }
    agenda
}

fn made_at(title: &str, at: i64) -> RemoteItem {
    modified(remote_task("g1", "e1", title), at)
}

fn linked_task(write: &crate::connect::apply::Write) -> u32 {
    let Op::LinkSet { rows, .. } = &write.op else {
        panic!("only the link is set");
    };
    match rows[0].subject {
        crate::agenda::journal::SubjectRow::Task(n) => n,
        _ => panic!("a task"),
    }
}

#[test]
fn the_remote_task_of_the_same_list_and_title_made_after_the_row_is_the_create_and_is_linked() {
    let agenda = pended(&["Call Anna"]);
    let write = wrote(act(
        &agenda,
        &made_at("Call Anna", AT + 5),
        &env_in(Some(1)),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Linked));
    assert_eq!(linked_task(&write), 1);
}

#[test]
fn the_title_is_compared_as_the_device_compares_titles() {
    let agenda = pended(&["Call Anna"]);
    let write = wrote(act(
        &agenda,
        &made_at("call anna", AT + 5),
        &env_in(Some(1)),
        &[],
    ));
    assert_ne!(write.did, Some(Did::Created), "found, not imported");
    assert_eq!(write.name, "t1");
}

#[test]
fn a_task_older_than_the_row_another_list_another_title_or_another_kind_is_not_the_create() {
    let agenda = pended(&["Call Anna"]);
    let found = |item: &RemoteItem, env: &Env| matches!(act(&agenda, item, env, &[]), Act::Write(w) if w.name == "t1");
    // an hour before the row: somebody else's
    assert!(!found(&made_at("Call Anna", AT - 3_600), &env_in(Some(1))));
    // the clocks may differ by a minute, no more
    assert!(found(&made_at("Call Anna", AT - 59), &env_in(Some(1))));
    assert!(!found(&made_at("Call Anna", AT - 61), &env_in(Some(1))));
    assert!(!found(&made_at("Call Anna", AT + 5), &env_in(Some(2))));
    assert!(!found(&made_at("Call Annie", AT + 5), &env_in(Some(1))));
    // no change time to tell by, no list the device knows
    assert!(!found(
        &remote_task("g1", "e1", "Call Anna"),
        &env_in(Some(1))
    ));
    assert!(!found(&made_at("Call Anna", AT + 5), &env_in(None)));
    // only Google Tasks creates without a key
    let caldav = Env {
        project: Some(1),
        ..env(Slot::Task, Kind::CalDav)
    };
    assert!(!found(&made_at("Call Anna", AT + 5), &caldav));
}

#[test]
fn a_task_with_no_pending_row_or_a_link_of_its_own_is_never_taken() {
    let mut agenda = pended(&["Call Anna"]);
    agenda.clear_pending(Slot::Task, TaskId::new(1).unwrap());
    let write = wrote(act(
        &agenda,
        &made_at("Call Anna", AT + 5),
        &env_in(Some(1)),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Created), "no row, no match");
    // a task of this connection that is linked already is not the create of anything
    let mut linked = unlinked_task("Call Anna", 1);
    linked.link = Some(link(Slot::Task, "g9", "e9", SYNCED));
    let mut agenda = agenda_of(&[linked], &[]);
    agenda
        .set_pending(Pending {
            slot: Slot::Task,
            epoch: epoch(),
            task: TaskId::new(7).unwrap(),
            at: UnixSecs::new(AT),
        })
        .unwrap();
    let write = wrote(act(
        &agenda,
        &made_at("Call Anna", AT + 5),
        &env_in(Some(1)),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Created));
}

#[test]
fn two_creates_of_one_title_are_found_one_remote_task_each_in_the_order_of_their_rows() {
    let mut agenda = pended(&["Call Anna", "Call Anna"]);
    let first = wrote(act(
        &agenda,
        &made_at("Call Anna", AT + 5),
        &env_in(Some(1)),
        &[],
    ));
    assert_eq!(linked_task(&first), 1);
    // the record applies: the link takes the first row away, so the next remote task is the second create's
    let record = Record::new(1, NOW, Src::Connector, first.op.clone());
    apply(&mut agenda, &record).unwrap();
    assert_eq!(agenda.pending_creates().len(), 1);
    let mut second = made_at("Call Anna", AT + 6);
    second.link = RemoteRef::new("g2", "e2");
    let second = wrote(act(&agenda, &second, &env_in(Some(1)), &[]));
    assert_eq!(linked_task(&second), 2);
}
