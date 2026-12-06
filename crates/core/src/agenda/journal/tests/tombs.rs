// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A delete the device makes leaves the tombstone of a linked item, in the record that deletes it:
//! page, voice, series and memo deletes; none for one a connector applied; the undo of a voice delete
//! takes the tombstone away and keeps the link only while the tombstone stood; the tables survive the snapshot.

use super::delete::{agenda, delete, task_row, tid, undo};
use super::fixture::{canon, event, link, put};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, ConfirmRow, Op, Record, RenewRow,
    Snapshot, Src,
};
use crate::agenda::model::{Agenda, ItemRef};
use crate::connect::{Slot, What};
use crate::time::UnixSecs;

const E1: u32 = 0x3f9a_1c22;
const AT: i64 = 9_000;

/// The delete fixture's task 4 (project 2, a series, from memo 5) and event 2, both linked; task 5 stays unlinked.
fn linked() -> Agenda {
    let mut a = agenda();
    let mut t = task_row(&a, 4);
    t.link = Some(link(2, E1, "r-4", 100));
    put(&mut a, 50, AT, Op::TaskSet { task: t });
    let mut e = event(2, "Climbing");
    e.link = Some(link(1, E1, "ev-2", 100));
    e.source = crate::agenda::journal::SourceRow::Memo(5);
    put(&mut a, 51, AT, Op::EventSet { event: e });
    a
}

fn run(a: &mut Agenda, src: Src, op: Op) {
    apply(a, &Record::new(60, AT, src, op)).expect("the record applies");
}

#[test]
fn a_page_delete_of_a_linked_task_leaves_its_tombstone_in_the_same_record() {
    let mut a = linked();
    run(&mut a, Src::Page, Op::TaskDelete { id: 4 });
    assert!(a.task(tid(4)).is_none());
    let [g] = a.gone() else {
        panic!("one tombstone");
    };
    assert_eq!(
        (g.slot, g.what, g.at),
        (Slot::Task, What::Task, UnixSecs::new(AT))
    );
    assert_eq!((a.text(g.id), a.text(g.version)), ("r-4", "v-r-4"));
    assert_eq!(
        a.text(g.list),
        "",
        "Work has no list: the task sat in a project that is not linked"
    );
}

#[test]
fn the_tombstone_names_the_list_the_task_was_in() {
    let mut a = linked();
    let mut work = super::fixture::project(2, "Work", 1);
    work.link = Some(link(2, E1, "list-w", 0));
    put(&mut a, 52, AT, Op::ProjectSet { project: work });
    run(&mut a, Src::Device, Op::TaskDelete { id: 4 });
    assert_eq!(a.text(a.gone()[0].list), "list-w");
}

#[test]
fn deleting_an_event_a_series_instance_or_a_memos_items_leaves_tombstones_too() {
    let mut a = linked();
    run(&mut a, Src::Page, Op::EventDelete { id: 2 });
    assert_eq!(a.gone().len(), 1);
    assert_eq!(
        (a.gone()[0].slot, a.gone()[0].what),
        (Slot::Cal, What::Event)
    );

    let mut a = linked();
    run(
        &mut a,
        Src::Page,
        Op::SeriesSet {
            tasks: vec![],
            delete: vec![4],
        },
    );
    assert_eq!(a.gone().len(), 1);

    let mut a = linked();
    run(
        &mut a,
        Src::Device,
        Op::MemoDelete {
            memo: 5,
            keep_items: false,
        },
    );
    assert!(a.task(tid(4)).is_none());
    assert_eq!(a.gone().len(), 2, "its linked task and its linked event");

    let mut a = linked();
    run(
        &mut a,
        Src::Device,
        Op::MemoDelete {
            memo: 5,
            keep_items: true,
        },
    );
    assert!(a.gone().is_empty(), "the items stay");
}

#[test]
fn an_unlinked_item_and_a_delete_the_connector_applied_leave_none() {
    let mut a = linked();
    run(&mut a, Src::Page, Op::TaskDelete { id: 5 });
    assert!(
        a.gone().is_empty(),
        "never synced: nothing to tell the other side"
    );
    run(&mut a, Src::Connector, Op::TaskDelete { id: 4 });
    assert!(a.task(tid(4)).is_none());
    assert!(a.gone().is_empty(), "the other side deleted it");
}

#[test]
fn a_record_without_a_source_is_the_devices() {
    let mut a = linked();
    let old = Record {
        src: None,
        cmd: None,
        seq: 60,
        at: AT,
        op: Op::TaskDelete { id: 4 },
    };
    apply(&mut a, &old).unwrap();
    assert_eq!(
        a.gone().len(),
        1,
        "a card written before the links deletes as the device"
    );
}

#[test]
fn a_voice_delete_leaves_a_tombstone_and_its_undo_takes_it_away_and_keeps_the_link() {
    let mut a = linked();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    assert_eq!(a.gone().len(), 1);
    assert!(a.kept(id).is_some(), "the page's undo has the whole item");
    undo(&mut a, id, 101);
    assert!(
        a.gone().is_empty(),
        "the other side never heard of the delete"
    );
    let back = task_row(&a, 4);
    assert_eq!(back.link.as_ref().map(|l| l.id.as_str()), Some("r-4"));
}

#[test]
fn an_undo_after_the_other_side_confirmed_the_delete_brings_the_item_back_unlinked() {
    let mut a = linked();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    run(
        &mut a,
        Src::Connector,
        Op::LinkGone {
            c: 2,
            ids: vec!["r-4".to_owned()],
            occ: vec![],
            renew: vec![],
        },
    );
    undo(&mut a, id, 101);
    assert!(
        task_row(&a, 4).link.is_none(),
        "the link names an item that is gone: a new one for the push"
    );
}

#[test]
fn an_undo_after_disconnect_brings_the_item_back_unlinked_too() {
    let mut a = linked();
    let id = delete(&mut a, ItemRef::Task(tid(4)), 100);
    run(
        &mut a,
        Src::Connector,
        Op::LinkDrop {
            c: 2,
            e: super::fixture::epoch(E1),
            list: None,
        },
    );
    assert!(a.gone().is_empty());
    undo(&mut a, id, 101);
    assert!(task_row(&a, 4).link.is_none());
}

#[test]
fn an_undone_event_delete_keeps_its_link_while_the_tombstone_stands() {
    let mut a = linked();
    let id = delete(&mut a, ItemRef::Event(super::delete::eid(2)), 100);
    assert_eq!(a.gone().len(), 1);
    undo(&mut a, id, 101);
    assert!(a.gone().is_empty());
    assert!(a.event(super::delete::eid(2)).unwrap().link.is_some());
}

#[test]
fn a_tombstone_that_cannot_be_kept_for_lack_of_room_gives_up_the_oldest() {
    let mut a = linked();
    let cap = {
        let c = crate::params::P_CAPACITY;
        (c.tasks + c.events + c.projects) as usize
    };
    let text = |a: &mut Agenda, s: &str| a.add_text(s).unwrap();
    for n in 0..cap {
        let g = crate::connect::Gone {
            slot: Slot::Task,
            epoch: super::fixture::epoch(E1),
            what: What::Task,
            id: text(&mut a, &format!("old-{n}")),
            version: crate::agenda::arena::TextRef::EMPTY,
            href: crate::agenda::arena::TextRef::EMPTY,
            occ: crate::agenda::arena::TextRef::EMPTY,
            list: crate::agenda::arena::TextRef::EMPTY,
            at: UnixSecs::new(1),
        };
        a.add_gone(g).unwrap();
    }
    run(&mut a, Src::Page, Op::TaskDelete { id: 4 });
    assert_eq!(a.gone().len(), cap);
    assert_eq!(a.text(a.gone()[cap - 1].id), "r-4", "the newest is there");
    assert_eq!(a.text(a.gone()[0].id), "old-1", "the oldest gave way");
}

#[test]
fn the_fold_of_the_records_and_the_snapshot_agree_on_the_tombstones() {
    let mut a = linked();
    run(&mut a, Src::Page, Op::TaskDelete { id: 4 });
    run(&mut a, Src::Page, Op::EventDelete { id: 2 });
    let text = canon(&a, 70);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    assert!(lines.iter().any(|l| l.starts_with(r#"{"t":"gone""#)));
    let snapshot: Snapshot = read_snapshot(&text).expect("it reads back");
    assert_eq!(snapshot.agenda.gone().len(), 2);
    assert_eq!(canon(&snapshot.agenda, 70), text);
    let again = fold(snapshot, std::iter::empty());
    assert_eq!(again.agenda.gone().len(), 2);
}

#[test]
fn link_gone_renew_is_written_only_when_used_and_a_record_without_it_reads() {
    let plain = Record::new(
        1,
        AT,
        Src::Connector,
        Op::LinkGone {
            c: 2,
            ids: vec!["r-4".to_owned()],
            occ: vec![],
            renew: vec![],
        },
    );
    let line = encode_record(&plain).unwrap();
    assert!(
        !line.contains("renew"),
        "a reader of the first version sees the same bytes: {line}"
    );
    assert_eq!(decode_record(&line).unwrap(), plain);
    let renewing = Record::new(
        2,
        AT,
        Src::Connector,
        Op::LinkGone {
            c: 2,
            ids: vec![],
            occ: vec![],
            renew: vec![RenewRow {
                id: "r-4".to_owned(),
                v: "v9".to_owned(),
                o: "occ".to_owned(),
            }],
        },
    );
    let line = encode_record(&renewing).unwrap();
    assert!(
        line.contains(r#""renew":[{"id":"r-4","v":"v9","o":"occ"}]"#),
        "{line}"
    );
    assert_eq!(decode_record(&line).unwrap(), renewing);
}

#[test]
fn a_renewal_changes_the_tombstone_of_its_occurrence_only() {
    let mut a = linked();
    run(&mut a, Src::Page, Op::TaskDelete { id: 4 });
    let renew = |o: &str| Op::LinkGone {
        c: 2,
        ids: vec![],
        occ: vec![],
        renew: vec![RenewRow {
            id: "r-4".to_owned(),
            v: "v9".to_owned(),
            o: o.to_owned(),
        }],
    };
    run(&mut a, Src::Connector, renew("another-occurrence"));
    assert_eq!(a.text(a.gone()[0].version), "v-r-4", "not this one");
    run(&mut a, Src::Connector, renew(""));
    assert_eq!(a.text(a.gone()[0].version), "v9");
    assert_eq!(a.gone().len(), 1);
}

/// Two occurrences of one series, both linked by the series' id and their own `o`, both deleted on the device.
fn occurrences() -> Agenda {
    let mut a = agenda();
    for (n, o) in [(2, "2026-11-16"), (3, "2026-11-23")] {
        let mut e = event(n, "Standup");
        let mut l = link(1, E1, "series-1", 100);
        l.o = o.to_owned();
        e.link = Some(l);
        e.source = crate::agenda::journal::SourceRow::Memo(5);
        put(&mut a, 50 + u64::from(n), AT, Op::EventSet { event: e });
    }
    run(&mut a, Src::Page, Op::EventDelete { id: 2 });
    run(&mut a, Src::Page, Op::EventDelete { id: 3 });
    assert_eq!(a.gone().len(), 2);
    a
}

#[test]
fn an_occurrences_delete_is_confirmed_on_its_own() {
    let mut a = occurrences();
    run(
        &mut a,
        Src::Connector,
        Op::LinkGone {
            c: 1,
            ids: vec![],
            occ: vec![ConfirmRow {
                id: "series-1".to_owned(),
                o: "2026-11-16".to_owned(),
            }],
            renew: vec![],
        },
    );
    let [g] = a.gone() else {
        panic!("the other occurrence stays");
    };
    assert_eq!(a.text(g.occ), "2026-11-23");
}

#[test]
fn a_confirmation_by_id_alone_leaves_the_occurrences_tombstones() {
    let mut a = occurrences();
    run(
        &mut a,
        Src::Connector,
        Op::LinkGone {
            c: 1,
            ids: vec!["series-1".to_owned()],
            occ: vec![],
            renew: vec![],
        },
    );
    assert_eq!(
        a.gone().len(),
        2,
        "the series' own id is not an occurrence's"
    );
}

#[test]
fn the_occurrence_rows_are_on_the_wire_only_when_there_are_some() {
    let with = Record::new(
        1,
        AT,
        Src::Connector,
        Op::LinkGone {
            c: 1,
            ids: vec![],
            occ: vec![ConfirmRow {
                id: "s".to_owned(),
                o: "o1".to_owned(),
            }],
            renew: vec![],
        },
    );
    let line = encode_record(&with).unwrap();
    assert!(line.contains(r#""occ":[{"id":"s","o":"o1"}]"#), "{line}");
    assert_eq!(decode_record(&line).unwrap(), with);
}
