// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deletes in both directions as records: what `act` makes of the other
//! side's delete, of its change after a device delete, and of its confirmation of one.

use super::record::{agenda_with, modified, tomb, wrote};
use super::*;
use crate::agenda::arena::TextRef;
use crate::agenda::journal::{apply, Op, Record, Src};
use crate::agenda::model::{Agenda, Event, EventId, Source};
use crate::connect::apply::{act, confirmed, missing, Act, Did};
use crate::connect::conv::Pushed;
use crate::connect::{Link, Subject};
use crate::outlet::undo::{Item, Prior, What};

/// The record as the App sends it, applied as the journal does.
fn run(agenda: &mut Agenda, op: Op, at: i64) {
    let record = Record::new(1, at, Src::Connector, op);
    apply(agenda, &record).expect("the record applies");
}

fn deleted(id: &str, at: Option<i64>) -> RemoteItem {
    let mut gone = RemoteItem::gone(RemoteRef::new(id, "v2"));
    gone.modified = at.map(UnixSecs::new);
    gone
}

/// The agenda of `agenda_with`, its task changed after the sync.
fn waiting(agenda: &mut Agenda, changed: i64) {
    let id = agenda.tasks().next().unwrap().id;
    agenda.task_mut(id).unwrap().changed = UnixSecs::new(changed);
}

#[test]
fn a_remote_delete_of_an_unchanged_item_is_followed_with_a_line_that_makes_it_again() {
    let agenda = agenda_with(epoch());
    let Act::Delete(write) = act(&agenda, &deleted("r1", None), &tasks(Kind::CalDav), &[]) else {
        panic!("followed");
    };
    assert!(matches!(write.op, Op::TaskDelete { id: 1 }));
    assert_eq!(write.did, Some(Did::Deleted));
    let draft = write.draft.expect("a line");
    assert_eq!((draft.item, draft.what), (Item::Task(1), What::Deleted));
    let Some(Prior::Task(row)) = draft.before else {
        panic!("the item as it was");
    };
    assert_eq!(row.body.title, "Water");
    assert!(row.link.is_none(), "nothing on the other side to follow");
    assert_eq!(write.names, ["r1".to_owned(), "t1".to_owned()]);
}

#[test]
fn a_followed_delete_leaves_no_tombstone() {
    let mut agenda = agenda_with(epoch());
    let Act::Delete(write) = act(&agenda, &deleted("r1", None), &tasks(Kind::CalDav), &[]) else {
        panic!("followed");
    };
    run(&mut agenda, write.op, NOW);
    assert!(agenda.tasks().next().is_none());
    assert!(agenda.gone().is_empty(), "the other side knows");
}

#[test]
fn a_device_change_wins_over_a_delete_without_a_time_and_the_item_goes_out_again() {
    let mut agenda = agenda_with(epoch());
    waiting(&mut agenda, SYNCED + 60);
    let write = wrote(act(
        &agenda,
        &deleted("r1", None),
        &tasks(Kind::CalDav),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Remade));
    assert!(write.draft.is_none(), "nothing the device could take back");
    let Op::TaskSet { task } = &write.op else {
        panic!("the task again");
    };
    assert!(
        task.link.is_none(),
        "the old link names an item that is gone"
    );
    assert_eq!(task.changed, SYNCED + 60, "not touched otherwise");
    assert_eq!(write.at.get(), SYNCED + 60);
    run(&mut agenda, write.op, NOW);
    let held = agenda.tasks().next().unwrap();
    assert!(held.link.is_none());
    assert_eq!(agenda.text(held.body.title), "Water");
}

#[test]
fn a_later_remote_delete_wins_over_a_device_change() {
    let mut agenda = agenda_with(epoch());
    waiting(&mut agenda, SYNCED + 60);
    let later = deleted("r1", Some(SYNCED + 61));
    assert!(matches!(
        act(&agenda, &later, &tasks(Kind::CalDav), &[]),
        Act::Delete(_)
    ));
    let tie = deleted("r1", Some(SYNCED + 60));
    assert!(
        matches!(act(&agenda, &tie, &tasks(Kind::CalDav), &[]), Act::Write(_)),
        "a tie leaves the device in front"
    );
}

#[test]
fn the_other_sides_confirmation_of_a_device_delete_takes_the_tombstone_away() {
    let mut agenda = Agenda::new();
    tomb(&mut agenda, "r1", "v1", SYNCED);
    let write = wrote(act(
        &agenda,
        &deleted("r1", None),
        &tasks(Kind::CalDav),
        &[],
    ));
    assert_eq!(write.did, Some(Did::Confirmed));
    run(&mut agenda, write.op, NOW);
    assert!(agenda.gone().is_empty());
    let nothing = act(&agenda, &deleted("r1", None), &tasks(Kind::CalDav), &[]);
    assert!(matches!(nothing, Act::Nothing), "and nothing more is asked");
}

#[test]
fn the_same_version_again_leaves_the_tombstone_for_the_push() {
    let mut agenda = Agenda::new();
    tomb(&mut agenda, "r1", "v1", SYNCED);
    let same = modified(remote_task("r1", "v1", "Water"), NOW);
    assert!(matches!(
        act(&agenda, &same, &tasks(Kind::CalDav), &[]),
        Act::Nothing
    ));
}

#[test]
fn a_later_remote_change_after_a_device_delete_makes_a_new_item_and_the_tombstone_goes() {
    let mut agenda = Agenda::new();
    tomb(&mut agenda, "r1", "v1", SYNCED);
    let changed = modified(remote_task("r1", "v2", "Water more"), SYNCED + 10);
    let write = wrote(act(&agenda, &changed, &tasks(Kind::CalDav), &[]));
    assert_eq!(write.did, Some(Did::Created));
    let Op::TaskSet { task } = &write.op else {
        panic!("a new task");
    };
    assert_eq!(task.link.as_ref().map(|l| l.id.as_str()), Some("r1"));
    run(&mut agenda, write.op, NOW);
    assert!(
        agenda.gone().is_empty(),
        "the delete is moot: the item is back"
    );
    let made = agenda.tasks().next().unwrap();
    assert!(made.link.is_some_and(|l| agenda.text(l.id) == "r1"));
}

#[test]
fn an_earlier_remote_change_after_a_device_delete_renews_the_tombstone_and_the_delete_stands() {
    let mut agenda = Agenda::new();
    tomb(&mut agenda, "r1", "v1", SYNCED);
    let changed = modified(remote_task("r1", "v2", "Water more"), SYNCED - 10);
    let write = wrote(act(&agenda, &changed, &tasks(Kind::CalDav), &[]));
    assert_eq!(write.did, Some(Did::Lost));
    run(&mut agenda, write.op, NOW);
    assert_eq!(agenda.gone().len(), 1, "the delete still waits");
    assert_eq!(
        agenda.text(agenda.gone()[0].version),
        "v2",
        "with the version it will meet"
    );
    assert!(agenda.tasks().next().is_none());
    assert!(
        matches!(
            act(&agenda, &changed, &tasks(Kind::CalDav), &[]),
            Act::Nothing
        ),
        "the next read of the same version asks nothing: no loop"
    );
}

#[test]
fn a_tie_and_an_unknown_time_leave_the_device_delete_in_front() {
    let mut agenda = Agenda::new();
    tomb(&mut agenda, "r1", "v1", SYNCED);
    for at in [Some(SYNCED), None] {
        let item = RemoteItem {
            modified: at.map(UnixSecs::new),
            ..remote_task("r1", "v2", "Water")
        };
        let write = wrote(act(&agenda, &item, &tasks(Kind::CalDav), &[]));
        assert!(matches!(write.op, Op::LinkGone { .. }), "{at:?}");
    }
}

#[test]
fn an_events_delete_is_followed_the_same_way() {
    let mut agenda = Agenda::new();
    let title = agenda.add_text("Dentist").unwrap();
    let id: EventId = agenda
        .add_event(|id| Event::new(id, title, Source::Page, UnixSecs::new(SYNCED)))
        .unwrap();
    let mut text = |s: &str| agenda.add_text(s).unwrap();
    let link = Link {
        slot: Slot::Cal,
        epoch: epoch(),
        id: text("ev1"),
        version: text("v1"),
        ds: UnixSecs::new(SYNCED),
        href: TextRef::EMPTY,
        occ: TextRef::EMPTY,
    };
    assert!(agenda.set_link(Subject::Event(id), Some(link)));
    let Act::Delete(write) = act(&agenda, &deleted("ev1", None), &events(Kind::CalDav), &[]) else {
        panic!("followed");
    };
    assert!(matches!(write.op, Op::EventDelete { .. }));
    assert_eq!(write.draft.map(|d| d.what), Some(What::Deleted));
}

#[test]
fn only_the_deletes_a_push_confirmed_get_a_link_gone() {
    let pushed = |key: &str, remote: Option<RemoteRef>| Pushed {
        key: key.to_owned(),
        remote,
        occ: None,
    };
    let list = [
        pushed("created-key", Some(RemoteRef::new("r5", "v1"))),
        pushed("r1", None),
        pushed("r2", Some(RemoteRef::new("r2", "v3"))),
        pushed("r3", None),
    ];
    let Some(Op::LinkGone { c, ids, renew, .. }) = confirmed(Slot::Task, &list) else {
        panic!("a record");
    };
    assert_eq!(
        (c, ids, renew.len()),
        (2, vec!["r1".to_owned(), "r3".to_owned()], 0)
    );
    assert!(confirmed(Slot::Task, &list[..1]).is_none());
    assert!(confirmed(Slot::Task, &[]).is_none());
}

#[test]
fn a_whole_listing_concludes_the_deletes_of_the_linked_items_it_lacks() {
    let agenda = agenda_with(epoch());
    let lacks = missing(&agenda, Slot::Task, epoch(), None, &|_, _, _| false);
    assert_eq!(lacks.len(), 1);
    assert!(lacks[0].deleted);
    assert_eq!(lacks[0].link.id, "r1");
    assert_eq!(lacks[0].link.version, "v1");
    let has = missing(&agenda, Slot::Task, epoch(), None, &|id, _, _| id == "r1");
    assert!(has.is_empty());
    let other = Epoch::new(0x0102_0304).unwrap();
    assert!(
        missing(&agenda, Slot::Task, other, None, &|_, _, _| false).is_empty(),
        "another connection's links are not this listing's business"
    );
    assert!(
        missing(&agenda, Slot::Cal, epoch(), None, &|_, _, _| false).is_empty(),
        "nor are the other row's"
    );
    assert!(
        missing(
            &agenda,
            Slot::Task,
            epoch(),
            Some("some-list"),
            &|_, _, _| false
        )
        .is_empty(),
        "a task of another list is not missing from this list"
    );
}

#[test]
fn what_the_listing_lacks_is_planned_as_a_delete_with_the_conflict_rule() {
    let mut agenda = agenda_with(epoch());
    let env = tasks(Kind::CalDav);
    let gone = missing(&agenda, Slot::Task, epoch(), None, &|_, _, _| false);
    assert!(matches!(act(&agenda, &gone[0], &env, &[]), Act::Delete(_)));
    waiting(&mut agenda, SYNCED + 5);
    let gone = missing(&agenda, Slot::Task, epoch(), None, &|_, _, _| false);
    assert!(
        matches!(act(&agenda, &gone[0], &env, &[]), Act::Write(_)),
        "the device's change since the sync wins an unknown time"
    );
}

#[test]
fn a_delete_of_an_address_the_item_has_left_is_not_about_it() {
    // CalDAV: the same UID now lives in another collection; the old address answers 404 in its own listing
    let mut agenda = agenda_with(epoch());
    let id = agenda.tasks().next().unwrap().id;
    let mut link = agenda.task(id).unwrap().link.unwrap();
    link.href = agenda.add_text("/user/work/r1.ics").unwrap();
    assert!(agenda.set_link(Subject::Task(id), Some(link)));
    let said = |href: &str| {
        let mut gone = deleted("r1", None);
        gone.link.href = Some(href.to_owned());
        gone
    };
    assert!(
        matches!(
            act(
                &agenda,
                &said("/user/tasks/r1.ics"),
                &tasks(Kind::CalDav),
                &[]
            ),
            Act::Nothing
        ),
        "the task is in Work now: the old address is no news"
    );
    assert!(
        matches!(
            act(
                &agenda,
                &said("/user/work/r1.ics"),
                &tasks(Kind::CalDav),
                &[]
            ),
            Act::Delete(_)
        ),
        "its own address going is a delete"
    );
    assert!(
        matches!(
            act(
                &agenda,
                &said("/user/work/r%31.ics"),
                &tasks(Kind::CalDav),
                &[]
            ),
            Act::Delete(_)
        ),
        "whatever the spelling of the address"
    );
}
