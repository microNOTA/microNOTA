// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A read's batch applied through the edit queue, end to end in virtual time: the real `App`, the sim's store on an
//! in-memory card, items as a provider's conversation yields them. Each item is one record with `src: connector` and counts
//! after the card has it; the undo lines go to `OUT/UNDO.JSL` and are undone from the page as a pulled command's.

mod common;

use common::org::{agenda_of, event_op, org_device, seed, task_named, task_op, MONDAY};
use nota_core::agenda::journal::{LinkRow, Op, TagRow};
use nota_core::app::{Applied, ConnApply};
use nota_core::connect::conv::{Batch, RemoteFields, RemoteItem, RemoteRef, RemoteReminder};
use nota_core::connect::{ConnState, Epoch, Kind, Reason, Remind, Slot, Window};
use nota_core::outlet::undo::{Head, What};
use nota_core::time::UnixSecs;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda::JOURNAL_PATH;
use nota_storage::outbox::undo;
use nota_storage::{MemVfs, Persistence};
use serde_json::Value;

/// When the device last synced the linked tasks below, and its own change after that.
const SYNCED: i64 = 1_759_000_000;
const EDITED: i64 = 1_759_500_000;
/// The other side's changes: older and newer than `EDITED`.
const REMOTE_OLD: i64 = 1_759_400_000;
const REMOTE_NEW: i64 = MONDAY - 100;

fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

fn linked(n: u32, title: &str, id: &str, v: &str, changed: i64) -> Op {
    let Op::TaskSet { mut task } = task_op(n, title, None) else {
        panic!("a task op");
    };
    task.changed = changed;
    task.link = Some(LinkRow {
        c: Slot::Task.number(),
        e: epoch(),
        id: id.to_owned(),
        v: v.to_owned(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    });
    Op::TaskSet { task }
}

fn world(ops: impl IntoIterator<Item = Op>) -> World {
    let mut card = card_with(&[]);
    seed(&mut card, ops);
    org_device(card, MONDAY, false, false)
}

fn titled(title: &str) -> RemoteFields {
    RemoteFields {
        title: title.to_owned(),
        ..RemoteFields::default()
    }
}

fn item(id: &str, v: &str, title: &str) -> RemoteItem {
    RemoteItem::new(RemoteRef::new(id, v), titled(title))
}

fn modified(mut item: RemoteItem, at: i64) -> RemoteItem {
    item.modified = Some(UnixSecs::new(at));
    item
}

fn order(slot: Slot, kind: Kind, items: &[RemoteItem]) -> ConnApply {
    ConnApply {
        slot,
        kind,
        epoch: epoch(),
        lists: Vec::new(),
        items: Batch::from_slice(items).expect("a batch"),
        ends: true,
        window: None,
        first: false,
        records: Vec::new(),
    }
}

fn apply_kind(world: &mut World, kind: Kind, items: &[RemoteItem]) -> Applied {
    world.conn_apply(order(Slot::Task, kind, items));
    world.run_for(ms(10_000));
    assert!(!world.app.conn_applying(), "the batch is done");
    world.app.conn_applied().expect("a report")
}

fn apply(world: &mut World, items: &[RemoteItem]) -> Applied {
    apply_kind(world, Kind::CalDav, items)
}

fn journal(card: &MemVfs) -> Vec<Value> {
    let Some(bytes) = card.contents(JOURNAL_PATH) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|text| serde_json::from_str(text.rsplit_once(' ')?.0).ok())
        .collect()
}

fn connector_records(world: &World) -> Vec<Value> {
    journal(world.card())
        .into_iter()
        .filter(|r| r["src"] == "connector")
        .collect()
}

fn page_undo(world: &mut World, n: u32) -> WebReply {
    let ticket = Ticket::new(n + 100);
    world.request(WebEvent::OutletUndo {
        ticket,
        n,
        anyway: false,
    });
    world.run_for(ms(3_000));
    world.reply_to(ticket).expect("an answer")
}

fn newest(world: &World) -> Head {
    world
        .app
        .outlet_changes()
        .into_iter()
        .next()
        .expect("an undo line")
}

fn title_of(world: &World, title: &str) -> bool {
    task_named(world, title).is_some()
}

// --- a new item ---------------------------------------------------------------------------------

#[test]
fn a_new_remote_task_is_made_with_its_link_as_a_connector_record() {
    let mut world = world([]);
    let report = apply(&mut world, &[item("r1", "v1", "Call Anna")]);
    assert!(report.complete);
    assert_eq!((report.created, report.changed), (1, 0));
    let task = task_named(&world, "Call Anna").expect("made");
    let agenda = agenda_of(&world);
    let link = task.link.expect("linked");
    assert_eq!(agenda.text(link.id), "r1");
    assert_eq!(agenda.text(link.version), "v1");
    assert_eq!(link.slot, Slot::Task);
    assert_eq!(
        link.ds, task.changed,
        "in sync: the link and the item in one record"
    );
    let records = connector_records(&world);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["op"], "task.set");
    assert_eq!(records[0]["task"]["link"]["id"], "r1");
}

#[test]
fn a_create_leaves_an_undo_line_the_page_lists_and_undoes() {
    let mut world = world([]);
    apply(&mut world, &[item("r1", "v1", "Call Anna")]);
    let head = newest(&world);
    assert_eq!(
        (head.what, head.lost, head.title.as_str()),
        (What::Created, false, "Call Anna")
    );
    assert_eq!(
        undo::heads(&mut world.card().clone()).len(),
        1,
        "on the card too"
    );
    assert_eq!(page_undo(&mut world, head.n), WebReply::Saved);
    assert!(!title_of(&world, "Call Anna"), "a created item is deleted");
}

#[test]
fn a_batch_is_one_record_at_a_time_and_reported_after_the_last() {
    let mut world = world([]);
    let items: Vec<_> = (1..=4)
        .map(|n| item(&format!("r{n}"), "v1", &format!("Task {n}")))
        .collect();
    world.conn_apply(order(Slot::Task, Kind::CalDav, &items));
    assert!(world.app.conn_applying());
    assert!(
        world.app.conn_applied().is_none(),
        "no report before the end"
    );
    assert!(
        task_named(&world, "Task 1").is_none(),
        "nothing before the card has it"
    );
    world.run_for(ms(10_000));
    let report = world.app.conn_applied().expect("a report");
    assert_eq!((report.complete, report.created), (true, 4));
    let ids: Vec<u32> = (1..=4)
        .map(|n| task_named(&world, &format!("Task {n}")).unwrap().id.get())
        .collect();
    assert!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "in the order read: {ids:?}"
    );
    assert_eq!(connector_records(&world).len(), 4);
}

// --- a change -----------------------------------------------------------------------------------

#[test]
fn a_remote_change_replaces_an_unchanged_item_and_the_undo_brings_the_old_row_back() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    let report = apply(
        &mut world,
        &[modified(item("r1", "v2", "Water the garden"), REMOTE_NEW)],
    );
    assert_eq!((report.changed, report.created), (1, 0));
    let task = task_named(&world, "Water the garden").expect("changed");
    assert_eq!(agenda_of(&world).text(task.link.unwrap().version), "v2");
    let head = newest(&world);
    assert_eq!((head.what, head.lost), (What::Changed, false));

    assert_eq!(page_undo(&mut world, head.n), WebReply::Saved);
    let back = task_named(&world, "Water").expect("the device's row is back");
    assert!(
        back.changed.get() > back.link.unwrap().ds.get(),
        "the undo is a device change: it waits for the push"
    );
}

#[test]
fn only_a_done_flag_gives_a_marked_done_line() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    let mut done = item("r1", "v2", "Water");
    done.fields.done = true;
    done.fields.done_at = Some(UnixSecs::new(REMOTE_NEW));
    apply(&mut world, &[modified(done, REMOTE_NEW)]);
    assert_eq!(newest(&world).what, What::Done);
    assert!(task_named(&world, "Water").unwrap().done);
}

#[test]
fn the_same_version_again_is_no_record() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    let first = apply(
        &mut world,
        &[item("r1", "v1", "Water"), item("r2", "v1", "New")],
    );
    assert_eq!((first.created, first.changed), (1, 0));
    let before = journal(world.card()).len();
    let again = apply(
        &mut world,
        &[item("r1", "v1", "Water"), item("r2", "v1", "New")],
    );
    assert_eq!((again.created, again.changed, again.linked), (0, 0, 0));
    assert_eq!(journal(world.card()).len(), before, "nothing journaled");
}

// --- conflicts ----------------------------------------------------------------------------------

#[test]
fn a_conflict_the_remote_wins_is_applied_with_the_device_row_in_the_undo_line() {
    let mut world = world([linked(1, "Water", "r1", "v1", EDITED)]);
    let report = apply(
        &mut world,
        &[modified(item("r1", "v2", "Water remote"), REMOTE_NEW)],
    );
    assert_eq!((report.changed, report.lost), (1, 0));
    assert!(title_of(&world, "Water remote"));
    let head = newest(&world);
    assert!(!head.lost);
    assert_eq!(page_undo(&mut world, head.n), WebReply::Saved);
    assert!(title_of(&world, "Water"), "the device's version is back");
}

#[test]
fn a_conflict_the_device_wins_keeps_the_item_waiting_and_lists_the_other_version_as_lost() {
    let mut world = world([linked(1, "Water", "r1", "v1", EDITED)]);
    let report = apply(
        &mut world,
        &[modified(item("r1", "v2", "Water remote"), REMOTE_OLD)],
    );
    assert_eq!((report.changed, report.lost), (0, 1));
    let task = task_named(&world, "Water").expect("the device's item stays");
    assert_eq!(task.changed.get(), EDITED, "the item is not touched");
    let link = task.link.unwrap();
    assert_eq!(
        agenda_of(&world).text(link.version),
        "v2",
        "the push's precondition is current"
    );
    assert_eq!(link.ds.get(), SYNCED, "still waiting");
    let records = connector_records(&world);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["op"], "link.set");

    let head = newest(&world);
    assert_eq!((head.what, head.lost), (What::Changed, true));
    assert_eq!(page_undo(&mut world, head.n), WebReply::Saved);
    assert!(
        title_of(&world, "Water remote"),
        "the other side's version is the device's now"
    );
    let page = journal(world.card())
        .into_iter()
        .filter(|r| r["src"] == "page")
        .count();
    assert_eq!(page, 1, "a page edit, which goes out again");
}

// --- items the device refuses -------------------------------------------------------------------

#[test]
fn an_item_the_device_refuses_is_not_synced_and_the_others_go_on() {
    let mut world = world([linked(5, "Water", "r5", "v1", SYNCED)]);
    let long = "x".repeat(2_001);
    let report = apply(
        &mut world,
        &[
            item("r1", "v1", &long),
            item("r2", "v1", "Fine"),
            item("r3", "v1", ""),
            modified(item("r5", "v2", &long), REMOTE_NEW),
        ],
    );
    assert!(report.complete);
    assert_eq!(report.created, 1);
    assert_eq!(
        report.refused,
        [
            ("r1".to_owned(), Reason::TooLong),
            ("r3".to_owned(), Reason::Malformed),
            ("t5".to_owned(), Reason::TooLong),
        ]
    );
    assert!(title_of(&world, "Water"), "the linked item stays as it was");
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(MONDAY));
    report.settle(&mut state);
    assert_eq!(state.not_synced(), 3);
}

#[test]
fn a_refused_item_that_applies_later_leaves_the_list() {
    let mut world = world([]);
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(MONDAY));
    state.refuse("r1", Reason::TooLong);
    let report = apply(&mut world, &[item("r1", "v2", "Short now")]);
    report.settle(&mut state);
    assert_eq!(state.not_synced(), 0);
}

#[test]
fn a_hostile_item_is_a_refusal_not_a_panic() {
    let mut world = world([]);
    let mut weird = item("r1", "v1", "Dated");
    weird.fields.due = Some(nota_core::connect::conv::When {
        date: nota_core::date::CivilDate::new(2026, 2, 28).unwrap(),
        time: None,
        zone: Some("Nowhere/Land".to_owned()),
    });
    let report = apply(&mut world, &[weird, item("", "v1", "No id")]);
    assert!(report.complete);
    assert_eq!(report.created, 0);
    assert_eq!(report.refused.len(), 2, "{:?}", report.refused);
}

// --- the card -----------------------------------------------------------------------------------

#[test]
fn a_card_that_refuses_a_record_gives_the_batch_up_and_nothing_is_counted() {
    let mut world = world([]);
    world.remove_card();
    let items: Vec<_> = (1..=3)
        .map(|n| item(&format!("r{n}"), "v1", &format!("Task {n}")))
        .collect();
    world.conn_apply(order(Slot::Task, Kind::CalDav, &items));
    world.run_for(ms(10_000));
    let report = world.app.conn_applied().expect("a report");
    assert!(!report.complete, "the cursor must not move");
    assert_eq!(report.created, 0);
    assert!(!world.app.conn_applying());
}

#[test]
fn a_power_cut_between_two_records_loses_nothing_and_doubles_nothing() {
    let mut world = world([]);
    let items: Vec<_> = (1..=4)
        .map(|n| item(&format!("r{n}"), "v1", &format!("Task {n}")))
        .collect();
    world.conn_apply(order(Slot::Task, Kind::CalDav, &items));
    while connector_records(&world).is_empty() {
        world.run_for(ms(10));
    }
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let kept = connector_records(&back).len();
    assert!((1..4).contains(&kept), "cut in the middle: {kept} of 4");
    let report = apply(&mut back, &items);
    assert_eq!((report.created, report.changed), (4 - kept as u32, 0));
    for n in 1..=4 {
        let found = back_count(&back, &format!("Task {n}"));
        assert_eq!(found, 1, "Task {n} once");
    }
}

fn back_count(world: &World, title: &str) -> usize {
    common::org::tasks_named(world, title).len()
}

// --- tags and reminders -------------------------------------------------------------------------

#[test]
fn tags_are_matched_by_their_normalised_key_and_made_when_missing() {
    let mut world = world([Op::TagSet {
        tag: TagRow {
            id: 1,
            title: "Home".to_owned(),
            changed: SYNCED,
        },
    }]);
    let mut tagged = item("r1", "v1", "Paint the door");
    tagged.fields.tags = vec!["home".to_owned(), "Errands".to_owned()];
    let report = apply_kind(&mut world, Kind::Microsoft, &[tagged]);
    assert_eq!((report.created, report.complete), (1, true));
    let agenda = agenda_of(&world);
    assert_eq!(
        agenda.tags().count(),
        2,
        "Errands was made, home matched Home"
    );
    let task = task_named(&world, "Paint the door").unwrap();
    let names: Vec<String> = common::org::agenda_of(&world)
        .tags()
        .filter(|t| {
            let row = nota_core::agenda::journal::TaskRow::of(agenda, &task);
            row.body.labels.contains(&t.id.get())
        })
        .map(|t| agenda.text(t.name).to_owned())
        .collect();
    assert_eq!(names, ["Home", "Errands"]);
    let ops: Vec<String> = connector_records(&world)
        .iter()
        .map(|r| r["op"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ops,
        ["tag.set", "task.set"],
        "the tag first, each its own record"
    );
}

#[test]
fn a_past_at_reminder_is_missed_not_alerted() {
    let mut world = world([]);
    let mut reminded = item("r1", "v1", "Pay the rent");
    reminded.fields.reminders = vec![RemoteReminder::At(UnixSecs::new(MONDAY - 86_400))];
    apply(&mut world, &[reminded]);
    let agenda = agenda_of(&world);
    let rule = nota_core::tz::UTC;
    let now = UnixSecs::new(MONDAY);
    let missed = nota_core::agenda::reminder::missed(agenda, now, &rule, Remind::ALL);
    assert_eq!(
        missed.len(),
        1,
        "the reminder is marked missed when the alarm is next set"
    );
    let off = nota_core::agenda::reminder::missed(agenda, now, &rule, Remind::OFF);
    assert!(off.is_empty(), "and only with the connection's switch on");
}

// --- deletes -------------------------------------------------------------------------------

fn gone_item(id: &str, at: Option<i64>) -> RemoteItem {
    let mut gone = RemoteItem::gone(RemoteRef::new(id, "v2"));
    gone.modified = at.map(UnixSecs::new);
    gone
}

fn page_delete(world: &mut World, title: &str) {
    let task = task_named(world, title).expect("the task");
    let ticket = Ticket::new(900);
    world.request(WebEvent::Edit {
        ticket,
        edit: Box::new(nota_core::agenda::edit::Edit::TaskDelete {
            id: task.id,
            seen: task.changed,
        }),
    });
    world.run_for(ms(3_000));
    assert_eq!(world.reply_to(ticket), Some(WebReply::Saved));
}

fn tombstones(world: &World) -> Vec<(String, String)> {
    let agenda = agenda_of(world);
    agenda
        .gone()
        .iter()
        .map(|g| {
            (
                agenda.text(g.id).to_owned(),
                agenda.text(g.version).to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_remote_delete_is_followed_without_a_tombstone_and_the_page_can_make_the_task_again() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    let report = apply(&mut world, &[gone_item("r1", None)]);
    assert_eq!(
        (report.complete, report.deleted, report.deferred),
        (true, 1, 0)
    );
    assert_eq!(report.changes(), 1, "it counts for the toast");
    assert!(!title_of(&world, "Water"));
    assert!(tombstones(&world).is_empty(), "the other side did it");
    let records = connector_records(&world);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["op"], "task.delete");

    let head = newest(&world);
    assert_eq!((head.what, head.title.as_str()), (What::Deleted, "Water"));
    assert_eq!(page_undo(&mut world, head.n), WebReply::SavedAs(2));
    let again = task_named(&world, "Water").expect("made again");
    assert_ne!(again.id.get(), 1, "a new number");
    assert!(
        again.link.is_none(),
        "an unlinked item for the push to send"
    );
}

#[test]
fn a_device_change_since_the_sync_wins_over_a_delete_without_a_time_and_the_item_loses_its_link() {
    let mut world = world([linked(1, "Water", "r1", "v1", EDITED)]);
    let report = apply(&mut world, &[gone_item("r1", None)]);
    assert_eq!((report.deleted, report.lost), (0, 1));
    let kept = task_named(&world, "Water").expect("the device's change stands");
    assert!(
        kept.link.is_none(),
        "the other side gets it again as a new item"
    );
    assert_eq!(kept.changed.get(), EDITED, "not touched");
    assert!(
        world.app.outlet_changes().is_empty(),
        "nothing to take back"
    );
}

#[test]
fn an_old_item_that_won_over_a_delete_is_sent_again_after_only_new_items() {
    use nota_core::connect::{waiting, ConnSettings, First, ListChoice, Subject};
    let mut world = world([linked(1, "Water", "r1", "v1", EDITED)]);
    let report = apply(&mut world, &[gone_item("r1", None)]);
    assert_eq!(report.again, ["t1"]);
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(MONDAY));
    state.first = Some(First::New);
    state.lists = vec![ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    }];
    let settings = ConnSettings::new(Kind::CalDav, epoch());
    let agenda = agenda_of(&world);
    assert!(
        waiting(agenda, &state, &settings, Slot::Task).is_empty(),
        "an old item stays device only after Only new items"
    );
    report.settle(&mut state);
    let task = task_named(&world, "Water").unwrap();
    assert_eq!(
        waiting(agenda, &state, &settings, Slot::Task).creates,
        [Subject::Task(task.id)],
        "but the device won: the other side gets it again"
    );
}

#[test]
fn a_later_remote_delete_wins_over_a_device_change() {
    let mut world = world([linked(1, "Water", "r1", "v1", EDITED)]);
    let report = apply(&mut world, &[gone_item("r1", Some(REMOTE_NEW))]);
    assert_eq!((report.deleted, report.lost), (1, 0));
    assert!(!title_of(&world, "Water"));
}

#[test]
fn a_device_delete_waits_as_a_tombstone_and_the_other_sides_answer_takes_it_away() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    page_delete(&mut world, "Water");
    assert_eq!(tombstones(&world), [("r1".to_owned(), "v1".to_owned())]);
    let report = apply(&mut world, &[gone_item("r1", None)]);
    assert!(report.complete);
    assert_eq!((report.deleted, report.deferred, report.created), (0, 0, 0));
    assert!(tombstones(&world).is_empty(), "confirmed");
    assert_eq!(connector_records(&world)[0]["op"], "link.gone");
}

#[test]
fn a_later_remote_change_after_a_device_delete_makes_a_new_item_and_the_tombstone_goes() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    page_delete(&mut world, "Water");
    let report = apply(
        &mut world,
        &[modified(item("r1", "v2", "Water more"), MONDAY + 600)],
    );
    assert_eq!((report.created, report.lost), (1, 0));
    assert!(tombstones(&world).is_empty(), "the delete is moot");
    let made = task_named(&world, "Water more").expect("a new item");
    assert_ne!(made.id.get(), 1);
    assert_eq!(agenda_of(&world).text(made.link.unwrap().id), "r1");
}

#[test]
fn an_unknown_time_leaves_the_device_delete_standing_with_the_version_it_will_meet() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    page_delete(&mut world, "Water");
    let changed = item("r1", "v2", "Water more");
    let report = apply(&mut world, std::slice::from_ref(&changed));
    assert_eq!((report.created, report.lost), (0, 1));
    assert!(task_named(&world, "Water more").is_none());
    assert_eq!(tombstones(&world), [("r1".to_owned(), "v2".to_owned())]);
    let before = connector_records(&world).len();
    apply(&mut world, &[changed]);
    assert_eq!(connector_records(&world).len(), before, "no loop");
}

#[test]
fn an_events_delete_is_followed_too() {
    let mut world = world([]);
    let made = dated("ev1", "e1", "Standup", None);
    world.conn_apply(order(Slot::Cal, Kind::CalDav, std::slice::from_ref(&made)));
    world.run_for(ms(10_000));
    assert_eq!(world.app.conn_applied().expect("a report").created, 1);
    world.conn_apply(order(Slot::Cal, Kind::CalDav, &[gone_item("ev1", None)]));
    world.run_for(ms(10_000));
    let report = world.app.conn_applied().expect("a report");
    assert_eq!(report.deleted, 1);
    assert!(events_of(&world, "Standup").is_empty());
    assert!(tombstones(&world).is_empty());
}

// --- a task that moved to another list shows as a delete and a create ---------------------------

fn in_list(mut made: RemoteItem, list: &str) -> RemoteItem {
    made.fields.list = Some(list.to_owned());
    made
}

fn read_in(world: &mut World, items: &[RemoteItem], ends: bool) -> Applied {
    let mut order = order(Slot::Task, Kind::Microsoft, items);
    order.lists = vec![("L-work".to_owned(), 5)];
    order.ends = ends;
    world.conn_apply(order);
    world.run_for(ms(10_000));
    world.app.conn_applied().expect("a report")
}

#[test]
fn a_task_deleted_in_one_list_and_made_in_another_is_the_same_task_moved() {
    let mut world = world([
        common::org::project_op(5, "Work"),
        linked(1, "Water", "r1", "v1", SYNCED),
    ]);
    let first = read_in(&mut world, &[gone_item("r1", None)], false);
    assert_eq!(
        (first.complete, first.deleted),
        (true, 0),
        "held until the read ends"
    );
    assert!(title_of(&world, "Water"), "still there");
    let second = read_in(
        &mut world,
        &[in_list(item("r2", "v1", "Water"), "L-work")],
        true,
    );
    assert!(second.complete);
    let tasks = tasks_titled(&world, "Water");
    assert_eq!(tasks.len(), 1, "one task, not two");
    let kept = tasks[0];
    assert_eq!(kept.id.get(), 1, "the one the user knows, with its history");
    assert_eq!(kept.body.project.get(), 5);
    assert_eq!(agenda_of(&world).text(kept.link.unwrap().id), "r2");
    assert!(
        tombstones(&world).is_empty(),
        "no delete to tell the other side"
    );
    let ops: Vec<String> = connector_records(&world)
        .iter()
        .map(|r| r["op"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ops,
        ["task.set", "task.set", "task.delete"],
        "the create, the move, the removal"
    );
}

#[test]
fn a_delete_with_no_create_to_pair_with_is_followed_when_the_read_ends() {
    let mut world = world([
        common::org::project_op(5, "Work"),
        linked(1, "Water", "r1", "v1", SYNCED),
        linked(2, "Other", "r3", "v1", SYNCED),
    ]);
    read_in(&mut world, &[gone_item("r1", None)], false);
    assert!(title_of(&world, "Water"));
    let end = read_in(
        &mut world,
        &[in_list(item("r2", "v1", "Different"), "L-work")],
        true,
    );
    assert_eq!((end.created, end.deleted), (1, 1));
    assert!(!title_of(&world, "Water"));
    assert!(title_of(&world, "Different") && title_of(&world, "Other"));
}

#[test]
fn a_read_that_ends_without_items_still_settles_the_held_deletes() {
    let mut world = world([linked(1, "Water", "r1", "v1", SYNCED)]);
    read_in(&mut world, &[gone_item("r1", None)], false);
    assert!(title_of(&world, "Water"));
    let end = read_in(&mut world, &[], true);
    assert_eq!((end.complete, end.deleted), (true, 1));
    assert!(!title_of(&world, "Water"));
}

fn tasks_titled(world: &World, title: &str) -> Vec<nota_core::agenda::model::Task> {
    common::org::tasks_named(world, title)
}

#[test]
fn the_undo_of_a_connector_create_is_a_page_delete_that_reaches_the_other_side() {
    let mut world = world([]);
    apply(&mut world, &[item("r1", "v1", "Call Anna")]);
    let head = newest(&world);
    assert_eq!(page_undo(&mut world, head.n), WebReply::Saved);
    assert!(!title_of(&world, "Call Anna"));
    assert_eq!(
        tombstones(&world),
        [("r1".to_owned(), "v1".to_owned())],
        "the delete waits for the push"
    );
}

// --- events, occurrences and lists --------------------------------------------------------------

fn dated(id: &str, v: &str, title: &str, occ: Option<&str>) -> RemoteItem {
    use nota_core::connect::conv::When;
    use nota_core::date::{CivilDate, Clock};
    let mut link = RemoteRef::new(id, v);
    link.occ = occ.map(str::to_owned);
    let mut fields = titled(title);
    fields.start = Some(When {
        date: CivilDate::new(2025, 10, 8).unwrap(),
        time: Clock::new(14, 0),
        zone: Some("UTC".to_owned()),
    });
    RemoteItem::new(link, fields)
}

fn events_of(world: &World, title: &str) -> Vec<nota_core::agenda::model::Event> {
    let agenda = agenda_of(world);
    agenda
        .events()
        .filter(|e| agenda.text(e.title) == title)
        .copied()
        .collect()
}

#[test]
fn an_event_is_made_with_its_link_and_an_occurrence_is_an_event_of_its_own() {
    let mut world = world([]);
    let items = [
        dated("ev1", "e1", "Standup", Some("2025-10-08")),
        dated("ev1", "e1", "Standup", Some("2025-10-09")),
    ];
    world.conn_apply(order(Slot::Cal, Kind::CalDav, &items));
    world.run_for(ms(10_000));
    let report = world.app.conn_applied().expect("a report");
    assert_eq!((report.complete, report.created), (true, 2));
    let made = events_of(&world, "Standup");
    assert_eq!(made.len(), 2, "one per occurrence");
    let agenda = agenda_of(&world);
    let occs: Vec<&str> = made
        .iter()
        .map(|e| agenda.text(e.link.unwrap().occ))
        .collect();
    assert_eq!(occs, ["2025-10-08", "2025-10-09"]);

    world.conn_apply(order(Slot::Cal, Kind::CalDav, &items));
    world.run_for(ms(10_000));
    let again = world.app.conn_applied().expect("a report");
    assert_eq!(again.created, 0, "found again by id and occurrence");
    assert_eq!(events_of(&world, "Standup").len(), 2);
}

#[test]
fn a_task_of_a_chosen_list_goes_to_the_project_matched_to_it() {
    let mut world = world([common::org::project_op(5, "Work")]);
    let mut listed = item("r1", "v1", "File the report");
    listed.fields.list = Some("L-work".to_owned());
    let mut order = order(
        Slot::Task,
        Kind::Microsoft,
        &[listed, item("r2", "v1", "Loose")],
    );
    order.lists = vec![("L-work".to_owned(), 5)];
    world.conn_apply(order);
    world.run_for(ms(10_000));
    assert_eq!(world.app.conn_applied().expect("a report").created, 2);
    assert_eq!(
        task_named(&world, "File the report")
            .unwrap()
            .body
            .project
            .get(),
        5
    );
    assert_eq!(
        task_named(&world, "Loose").unwrap().body.project.get(),
        1,
        "Inbox"
    );
}

// --- the window and the clean-up ------------------

/// A linked event the device has not changed since the sync, `day` at 09:00.
fn linked_event(n: u32, title: &str, day: &str) -> Op {
    let Op::EventSet { mut event } = event_op(n, title, day, "09:00", 60) else {
        panic!("an event op");
    };
    event.changed = SYNCED;
    event.link = Some(LinkRow {
        c: Slot::Cal.number(),
        e: epoch(),
        id: format!("ev{n}"),
        v: "v1".to_owned(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    });
    Op::EventSet { event }
}

fn cal_item(id: &str, title: &str, day: &str) -> RemoteItem {
    use nota_core::connect::conv::When;
    use nota_core::date::CivilDate;
    let mut item = item(id, "v1", title);
    item.fields.start = Some(When::day(CivilDate::parse(day).expect("a date")));
    item
}

fn events_named(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut names: Vec<String> = agenda
        .events()
        .map(|e| agenda.text(e.title).to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_clean_up_survives_a_reboot_and_the_window_decides_which_new_events_come() {
    let mut world = world([
        linked_event(1, "Old", "2025-09-20"),
        linked_event(2, "Soon", "2025-10-20"),
    ]);
    let today = nota_core::date::CivilDate::new(2025, 10, 6).expect("a date");
    let window = Window::around(today).expect("a window");
    let mut batch = order(
        Slot::Cal,
        Kind::CalDav,
        &[
            cal_item("n1", "Inside", "2025-10-10"),
            cal_item("n2", "Beyond", "2026-03-01"),
        ],
    );
    batch.window = Some(window);
    world.conn_apply(batch);
    world.run_for(ms(10_000));
    let report = world.app.conn_applied().expect("a report");
    assert_eq!(
        (report.complete, report.created, report.outside),
        (true, 1, 1)
    );
    assert_eq!(events_named(&world), ["Inside", "Soon"]);

    let ops: Vec<String> = connector_records(&world)
        .iter()
        .map(|r| r["op"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ops, ["conn.trim", "event.set"], "the clean-up first");

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(events_named(&back), ["Inside", "Soon"], "on the card");
}

// --- the first sync ------------------------

fn first_order(slot: Slot, items: &[RemoteItem]) -> ConnApply {
    let mut order = order(slot, Kind::CalDav, items);
    order.first = true;
    order.lists = vec![("L-default".to_owned(), 1)];
    order
}

fn first_read(world: &mut World, slot: Slot, items: &[RemoteItem]) -> Applied {
    world.conn_apply(first_order(slot, items));
    world.run_for(ms(10_000));
    assert!(!world.app.conn_applying(), "the batch is done");
    world.app.conn_applied().expect("a report")
}

fn in_default(mut made: RemoteItem) -> RemoteItem {
    made.fields.list = Some("L-default".to_owned());
    made
}

fn link_of_task(world: &World, title: &str) -> Option<String> {
    let agenda = agenda_of(world);
    let task = task_named(world, title)?;
    task.link.map(|l| agenda.text(l.id).to_owned())
}

#[test]
fn the_same_task_on_both_sides_is_linked_as_one_and_nothing_is_doubled() {
    let mut world = world([task_op(1, "Call Anna", None)]);
    let items = [
        in_default(item("r1", "v1", "Call Anna")),
        in_default(item("r2", "v1", "Buy milk")),
    ];
    let report = first_read(&mut world, Slot::Task, &items);
    assert_eq!(
        (report.complete, report.linked, report.created),
        (true, 1, 1)
    );
    assert_eq!(back_count(&world, "Call Anna"), 1, "not doubled");
    assert_eq!(link_of_task(&world, "Call Anna").as_deref(), Some("r1"));
    assert_eq!(link_of_task(&world, "Buy milk").as_deref(), Some("r2"));
    assert_eq!(
        task_named(&world, "Call Anna").unwrap().changed.get(),
        1_759_000_000,
        "a link alone: the task itself is not touched"
    );
}

#[test]
fn a_later_read_that_is_not_the_first_does_not_match_by_title() {
    let mut world = world([task_op(1, "Call Anna", None)]);
    let items = [in_default(item("r1", "v1", "Call Anna"))];
    let report = apply(&mut world, &items);
    assert_eq!((report.linked, report.created), (0, 1));
    assert_eq!(
        back_count(&world, "Call Anna"),
        2,
        "the doubling the first read avoids"
    );
}

#[test]
fn a_matched_task_that_differs_keeps_the_devices_version_and_waits_as_an_update() {
    use nota_core::connect::{waiting, ConnSettings, Subject};
    let mut world = world([task_op(1, "Call Anna", None)]);
    let mut remote = modified(in_default(item("r1", "v1", "Call Anna")), REMOTE_NEW);
    remote.fields.notes = "number is on the fridge".to_owned();
    let report = first_read(&mut world, Slot::Task, &[remote]);
    assert_eq!((report.lost, report.created, report.changed), (1, 0, 0));
    let task = task_named(&world, "Call Anna").unwrap();
    let agenda = agenda_of(&world);
    assert_eq!(
        agenda.text(task.body.description),
        "",
        "the device's version"
    );
    let state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED));
    let settings = ConnSettings::new(Kind::CalDav, epoch());
    let waits = waiting(agenda, &state, &settings, Slot::Task);
    assert_eq!(waits.updates, [Subject::Task(task.id)], "the push sends it");
    assert!(waits.creates.is_empty());
    let kept = newest(&world);
    assert_eq!(
        kept.what,
        What::Changed,
        "the other version is in the change history"
    );
}

#[test]
fn an_event_of_the_same_title_and_start_is_linked_too() {
    let mut world = world([common::org::event_op(
        1,
        "Dentist",
        "2025-10-10",
        "09:00",
        60,
    )]);
    let mut remote = cal_item("e1", "Dentist", "2025-10-10");
    {
        use nota_core::connect::conv::When;
        use nota_core::date::{CivilDate, Clock};
        remote.fields.start = Some(When {
            date: CivilDate::parse("2025-10-10").expect("a date"),
            time: Clock::new(9, 0),
            zone: Some("UTC".to_owned()),
        });
        remote.fields.end = Some(When {
            date: CivilDate::parse("2025-10-10").expect("a date"),
            time: Clock::new(10, 0),
            zone: Some("UTC".to_owned()),
        });
    }
    let report = first_read(&mut world, Slot::Cal, &[remote]);
    assert_eq!((report.linked, report.created, report.lost), (1, 0, 0));
    assert_eq!(events_named(&world), ["Dentist"]);
}

#[test]
fn a_cut_in_the_first_read_then_the_same_batch_again_still_doubles_nothing() {
    let mut world = world([
        task_op(1, "Call Anna", None),
        task_op(2, "Water plants", None),
    ]);
    let items = [
        in_default(item("r1", "v1", "Call Anna")),
        in_default(item("r2", "v1", "Water plants")),
        in_default(item("r3", "v1", "Buy milk")),
    ];
    world.conn_apply(first_order(Slot::Task, &items));
    while connector_records(&world).is_empty() {
        world.run_for(ms(10));
    }
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    first_read(&mut back, Slot::Task, &items);
    for title in ["Call Anna", "Water plants", "Buy milk"] {
        assert_eq!(back_count(&back, title), 1, "{title} once");
    }
}
