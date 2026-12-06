// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Links in the agenda and the journal:
//! the link on a task, event and project row, the five new ops, the tombstone and pending tables, the
//! snapshot, the image and the compaction, and that cards without links read and write as before.

use serde::Deserialize;

use super::fixture::{canon, epoch, event, link, project, put, rec, reminder_before, task};
use crate::agenda::edit::{plan_edit, Edit, Env, TaskForm};
use crate::agenda::journal::{
    apply, decode_record, encode_record, fold, read_snapshot, snapshot_image, snapshot_lines,
    validate, Error, LinkRow, LinkSetRow, Op, Record, SourceRow, SubjectRow,
};
use crate::agenda::model::image::decode;
use crate::agenda::model::{Agenda, EventId, ProjectId, TaskId};
use crate::connect::{Gone, Link, Pending, Slot, Subject, What, LINK_MAX};
use crate::packed::Packed;
use crate::time::UnixSecs;

const E1: u32 = 0x3f9a_1c22;
const E2: u32 = 0x00c0_ffee;

fn tid(n: u32) -> TaskId {
    TaskId::new(n).unwrap()
}

fn eid(n: u32) -> EventId {
    EventId::new(n).unwrap()
}

fn pid(n: u32) -> ProjectId {
    ProjectId::new(n).unwrap()
}

/// Work (a list, linked), a linked task, an unlinked one, a linked event with an href and an
/// occurrence, and an unlinked event: every row kind that can carry a link.
fn linked() -> Agenda {
    let mut a = Agenda::new();
    let mut work = project(2, "Work", 1);
    work.link = Some(link(2, E1, "list-1", 0));
    put(&mut a, 1, 100, Op::ProjectSet { project: work });
    let mut t = task(1, "Send the invoice", 2);
    t.link = Some(link(2, E1, "t-1", 100));
    put(&mut a, 2, 110, Op::TaskSet { task: t });
    put(
        &mut a,
        3,
        120,
        Op::TaskSet {
            task: task(2, "Water the plants", 1),
        },
    );
    let mut e = event(1, "Dentist");
    let mut l = link(1, E1, "uid-1", 100);
    l.h = "/cal/uid-1.ics".to_owned();
    l.o = "20261027T093000".to_owned();
    e.link = Some(l);
    put(&mut a, 4, 130, Op::EventSet { event: e });
    put(
        &mut a,
        5,
        140,
        Op::EventSet {
            event: event(2, "Lunch"),
        },
    );
    a
}

fn text(a: &Agenda, r: crate::agenda::arena::TextRef) -> &str {
    a.text(r)
}

#[test]
fn a_remote_change_and_its_link_are_one_record() {
    let mut t = task(7, "Pick up the parcel", 1);
    t.source = SourceRow::Page;
    t.link = Some(link(2, E1, "remote-7", 500));
    let record = Record::new(
        1,
        600,
        crate::agenda::journal::Src::Connector,
        Op::TaskSet { task: t },
    );
    let line = encode_record(&record).unwrap();
    assert!(
        line.contains(r#""src":"connector""#)
            && line.contains(
                r#""link":{"c":2,"e":"3f9a1c22","id":"remote-7","v":"v-remote-7","ds":500}"#
            ),
        "{line}"
    );
    assert_eq!(decode_record(&line).unwrap(), record);
    let mut a = Agenda::new();
    apply(&mut a, &record).unwrap();
    let held = a.task(tid(7)).unwrap();
    assert_eq!(
        held.changed,
        UnixSecs::new(100),
        "the link does not touch the item"
    );
    let l = held.link.unwrap();
    assert_eq!(
        (l.slot, l.epoch.get(), l.ds),
        (Slot::Task, E1, UnixSecs::new(500))
    );
    assert_eq!(
        (text(&a, l.id), text(&a, l.version)),
        ("remote-7", "v-remote-7")
    );
    assert_eq!(a.link_of(Subject::Task(tid(7))), Some(l));
}

#[test]
fn the_link_of_every_row_kind_survives_the_snapshot_the_image_and_the_compaction() {
    let mut a = linked();
    let list = text(&a, a.link_of(Subject::Project(pid(2))).unwrap().id).to_owned();
    assert_eq!(list, "list-1");
    for (id, what, h, o, list) in [
        ("t-9", What::Task, "", "", "list-1"),
        ("uid-9", What::Event, "/cal/9.ics", "20261101", ""),
    ] {
        let g = Gone {
            slot: what.slot(),
            epoch: epoch(E1),
            what,
            id: a.add_text(id).unwrap(),
            version: a.add_text("etag-9").unwrap(),
            href: a.add_text(h).unwrap(),
            occ: a.add_text(o).unwrap(),
            list: a.add_text(list).unwrap(),
            at: UnixSecs::new(900),
        };
        a.add_gone(g).unwrap();
    }
    a.set_pending(Pending {
        slot: Slot::Task,
        epoch: epoch(E1),
        task: tid(2),
        at: UnixSecs::new(950),
    })
    .unwrap();
    let text_now = canon(&a, 5);
    assert!(
        text_now.contains(r#"{"t":"gone","c":2,"e":"3f9a1c22","w":"task","id":"t-9""#),
        "{text_now}"
    );
    assert!(
        text_now.contains(r#"{"t":"pend","c":2,"e":"3f9a1c22","task":2,"at":950}"#),
        "{text_now}"
    );

    let read = read_snapshot(&text_now).unwrap();
    assert_eq!(
        canon(&read.agenda, 5),
        text_now,
        "the text reads back to itself"
    );
    assert_eq!(
        (
            read.agenda.gone().len(),
            read.agenda.pending_creates().len()
        ),
        (2, 1)
    );

    let tie = super::image::tie_of(&text_now);
    let bytes = snapshot_image(&a, 5, &text_now).unwrap();
    let (_, from_image) = decode(&bytes, tie).unwrap();
    assert_eq!(canon(&from_image, 5), text_now, "and so does the image");

    a.compact();
    assert_eq!(
        canon(&a, 5),
        text_now,
        "and the compaction keeps the texts of every link"
    );
}

#[test]
fn a_reminder_from_the_other_side_keeps_its_mark_everywhere() {
    let mut a = Agenda::new();
    let mut t = task(1, "Bring the cake", 1);
    let mut mine = reminder_before(10);
    mine.o = false;
    let mut theirs = reminder_before(30);
    theirs.o = true;
    t.body.reminders = vec![mine, theirs];
    put(&mut a, 1, 100, Op::TaskSet { task: t });
    let text_now = canon(&a, 1);
    assert_eq!(text_now.matches(r#""o":true"#).count(), 1, "{text_now}");
    assert_eq!(
        canon(&read_snapshot(&text_now).unwrap().agenda, 1),
        text_now
    );
    let tie = super::image::tie_of(&text_now);
    let bytes = snapshot_image(&a, 1, &text_now).unwrap();
    let (_, loaded) = decode(&bytes, tie).unwrap();
    let marks: Vec<bool> = loaded
        .reminders(loaded.task(tid(1)).unwrap().body.reminders)
        .iter()
        .map(|r| r.other)
        .collect();
    assert_eq!(marks, [false, true]);
}

#[test]
fn journal_and_snapshots_without_links_fold_to_the_same_agenda_and_write_back_byte_for_byte() {
    // made by the code before the links from `rich_records`, each record naming a source
    const LOG: &str = include_str!("before_task_links/LOG.JSL");
    const BASE: &str = include_str!("before_task_links/BASE.JSL");
    const AFTER: &str = include_str!("before_task_links/AFTER.SNAP");
    let records: Vec<Record> = LOG.lines().map(|l| decode_record(l).unwrap()).collect();
    let again: String = records.iter().map(|r| encode_record(r).unwrap()).collect();
    assert_eq!(again, LOG, "the journal re-encodes byte for byte");

    let whole = fold(crate::agenda::journal::Snapshot::empty(), records.clone());
    assert_eq!((whole.applied, whole.rejected), (records.len(), 0));
    assert_eq!(canon(&whole.agenda, whole.seq), AFTER);

    let base = read_snapshot(BASE).unwrap();
    let rewritten: String = snapshot_lines(&base.agenda, base.seq)
        .map(Result::unwrap)
        .collect();
    assert_eq!(rewritten, BASE, "the snapshot re-encodes byte for byte");
    let rest = fold(base, records);
    assert_eq!(
        canon(&rest.agenda, rest.seq),
        AFTER,
        "from the snapshot on, the same agenda"
    );
    for line in AFTER.lines().chain(LOG.lines()) {
        assert!(
            !line.contains("\"link\"") && !line.contains("\"gone\""),
            "{line}"
        );
    }
}

#[test]
fn a_reader_without_links_ignores_a_link_and_stops_at_the_first_new_op() {
    /// What a firmware without links reads of a task row: its fields, `deny_unknown_fields` not set.
    #[derive(Deserialize)]
    struct OldTask {
        id: u32,
        title: String,
    }
    #[derive(Deserialize)]
    struct OldRecord {
        seq: u64,
        task: OldTask,
    }
    let mut t = task(4, "Linked", 1);
    t.link = Some(link(2, E1, "x", 7));
    let line = encode_record(&Record::new(
        3,
        9,
        crate::agenda::journal::Src::Page,
        Op::TaskSet { task: t },
    ))
    .unwrap();
    let body = crate::agenda::journal::unseal(&line).unwrap();
    let old: OldRecord = serde_json::from_str(body).unwrap();
    assert_eq!(
        (old.seq, old.task.id, old.task.title.as_str()),
        (3, 4, "Linked")
    );

    // a link of a later firmware with a field this one does not know reads too
    let future = body.replace(r#""ds":7"#, r#""ds":7,"z":"later""#);
    assert!(serde_json::from_str::<Record>(&future).is_ok());

    // the new ops are unknown to a reader without links (`decode_record` fails on an unknown op, which ends its journal there)
    for op in [
        "link.set",
        "link.drop",
        "link.gone",
        "conn.pending",
        "conn.trim",
    ] {
        let record = op_record(op);
        assert_eq!(record.op.name(), op);
        let line = encode_record(&record).unwrap();
        assert!(line.contains(&format!(r#""op":"{op}""#)), "{line}");
        let hidden = line.replace(&format!(r#""op":"{op}""#), r#""op":"link.future""#);
        assert!(decode_record(&hidden).is_err(), "{op}");
    }
}

fn op_record(name: &str) -> Record {
    let op = match name {
        "link.set" => Op::LinkSet {
            c: 2,
            e: epoch(E1),
            rows: vec![set_row(SubjectRow::Task(1), "t-1", 5)],
        },
        "link.drop" => Op::LinkDrop {
            c: 2,
            e: epoch(E1),
            list: Some("list-1".to_owned()),
        },
        "link.gone" => Op::LinkGone {
            c: 2,
            ids: vec!["t-9".to_owned()],
            occ: vec![],
            renew: vec![],
        },
        "conn.pending" => Op::ConnPending {
            c: 2,
            e: epoch(E1),
            task: 1,
        },
        _ => Op::ConnTrim {
            c: 1,
            events: vec![1],
        },
    };
    Record::new(1, 2, crate::agenda::journal::Src::Connector, op)
}

fn set_row(subject: SubjectRow, id: &str, ds: i64) -> LinkSetRow {
    LinkSetRow {
        subject,
        id: id.to_owned(),
        v: "v2".to_owned(),
        ds,
        h: String::new(),
        o: String::new(),
    }
}

fn run(a: &mut Agenda, op: Op) -> Result<(), Error> {
    let record = Record::new(99, 1_000, crate::agenda::journal::Src::Connector, op);
    let checked = validate(a, &record);
    let applied = apply(a, &record);
    assert_eq!(checked, applied, "validate and apply agree");
    applied
}

#[test]
fn a_link_is_as_long_as_k_conn_link_max_and_no_longer() {
    let mut a = Agenda::new();
    let mut t = task(1, "x", 1);
    // id + version + href + occurrence together
    for (version, ok) in [
        (LINK_MAX - 200 - 10 - 4, true),
        (LINK_MAX - 200 - 10 - 3, false),
    ] {
        let l = LinkRow {
            c: 2,
            e: epoch(E1),
            id: "i".repeat(200),
            v: "v".repeat(version),
            ds: 1,
            h: "h".repeat(10),
            o: "oooo".to_owned(),
        };
        t.link = Some(l);
        assert_eq!(
            run(&mut a, Op::TaskSet { task: t.clone() }).is_ok(),
            ok,
            "version of {version} B"
        );
    }
    t.link = Some(link(2, E1, "", 1));
    assert!(
        run(&mut a, Op::TaskSet { task: t }).is_err(),
        "a link has an id"
    );
}

#[test]
fn a_link_belongs_to_the_connection_row_of_its_kind() {
    let mut a = Agenda::new();
    let mut t = task(1, "x", 1);
    t.link = Some(link(1, E1, "t", 1));
    assert!(
        run(&mut a, Op::TaskSet { task: t }).is_err(),
        "a task is the Tasks row's"
    );
    let mut e = event(1, "x");
    e.link = Some(link(2, E1, "e", 1));
    assert!(
        run(&mut a, Op::EventSet { event: e }).is_err(),
        "an event is the Calendar row's"
    );
    let mut p = project(2, "P", 1);
    p.link = Some(link(1, E1, "l", 1));
    assert!(
        run(&mut a, Op::ProjectSet { project: p }).is_err(),
        "a list is the Tasks row's"
    );
    let mut t = task(1, "x", 1);
    t.link = Some(link(3, E1, "t", 1));
    assert!(
        run(&mut a, Op::TaskSet { task: t }).is_err(),
        "there are two rows"
    );
    assert!(a.tasks().next().is_none() && a.events().next().is_none());

    let mut a = linked();
    let wrong = Op::LinkSet {
        c: 1,
        e: epoch(E1),
        rows: vec![set_row(SubjectRow::Task(1), "t", 1)],
    };
    assert!(run(&mut a, wrong).is_err());
}

#[test]
fn link_set_links_after_a_push_and_leaves_the_item_alone() {
    let mut a = linked();
    let before = *a.task(tid(2)).unwrap();
    let rows = vec![
        set_row(SubjectRow::Task(2), "t-2", 120),
        set_row(SubjectRow::Task(1), "t-1", 130),
        set_row(SubjectRow::Task(77), "gone-since", 130),
        set_row(SubjectRow::Project(pid(1).get()), "inbox-list", 0),
    ];
    run(
        &mut a,
        Op::LinkSet {
            c: 2,
            e: epoch(E1),
            rows,
        },
    )
    .unwrap();
    let after = a.task(tid(2)).unwrap();
    assert_eq!(
        (after.changed, after.body, after.created),
        (before.changed, before.body, before.created)
    );
    let l = after.link.unwrap();
    assert_eq!(
        (text(&a, l.id), text(&a, l.version), l.ds),
        ("t-2", "v2", UnixSecs::new(120))
    );
    assert_eq!(
        a.task(tid(1)).unwrap().link.unwrap().ds,
        UnixSecs::new(130),
        "an update moves ds"
    );
    assert!(
        a.link_of(Subject::Project(ProjectId::INBOX)).is_some(),
        "Inbox may be linked to its list"
    );
    assert!(
        a.task(tid(77)).is_none(),
        "an item deleted since is skipped"
    );
}

#[test]
fn link_set_takes_a_pending_create_away() {
    let mut a = linked();
    run(
        &mut a,
        Op::ConnPending {
            c: 2,
            e: epoch(E1),
            task: 2,
        },
    )
    .unwrap();
    run(
        &mut a,
        Op::ConnPending {
            c: 2,
            e: epoch(E1),
            task: 2,
        },
    )
    .unwrap();
    assert_eq!(
        a.pending_creates().len(),
        1,
        "a task has one pending create"
    );
    assert_eq!(a.pending_creates()[0].at, UnixSecs::new(1_000));
    assert!(
        run(
            &mut a,
            Op::ConnPending {
                c: 2,
                e: epoch(E1),
                task: 99
            }
        )
        .is_err(),
        "the task is there"
    );
    run(
        &mut a,
        Op::LinkSet {
            c: 2,
            e: epoch(E1),
            rows: vec![set_row(SubjectRow::Task(2), "g-2", 130)],
        },
    )
    .unwrap();
    assert!(a.pending_creates().is_empty());
}

#[test]
fn link_drop_takes_a_connections_links_and_keeps_the_items() {
    let mut a = linked();
    let (before_tasks, before_events) = (a.tasks().count(), a.events().count());
    run(
        &mut a,
        Op::ConnPending {
            c: 2,
            e: epoch(E1),
            task: 2,
        },
    )
    .unwrap();
    // another connection's links are not touched
    let mut foreign = task(3, "Foreign", 1);
    foreign.link = Some(link(2, E2, "old", 1));
    run(&mut a, Op::TaskSet { task: foreign }).unwrap();
    run(
        &mut a,
        Op::LinkDrop {
            c: 2,
            e: epoch(E1),
            list: None,
        },
    )
    .unwrap();
    assert!(a.link_of(Subject::Task(tid(1))).is_none());
    assert!(a.link_of(Subject::Project(pid(2))).is_none());
    assert!(
        a.link_of(Subject::Task(tid(3))).is_some(),
        "another epoch is another connection"
    );
    assert!(
        a.link_of(Subject::Event(eid(1))).is_some(),
        "the other row stays"
    );
    assert!(a.pending_creates().is_empty());
    assert_eq!(
        (a.tasks().count(), a.events().count()),
        (before_tasks + 1, before_events)
    );
    run(
        &mut a,
        Op::LinkDrop {
            c: 1,
            e: epoch(E1),
            list: None,
        },
    )
    .unwrap();
    assert!(a.link_of(Subject::Event(eid(1))).is_none());
}

#[test]
fn link_drop_of_one_list_takes_that_lists_tasks_and_nothing_else() {
    let mut a = linked();
    let mut home = project(3, "Home", 2);
    home.link = Some(link(2, E1, "list-2", 0));
    run(&mut a, Op::ProjectSet { project: home }).unwrap();
    let mut other = task(3, "Other list", 3);
    other.link = Some(link(2, E1, "t-3", 5));
    run(&mut a, Op::TaskSet { task: other }).unwrap();
    for (id, list) in [("t-7", "list-1"), ("t-8", "list-2")] {
        let g = Gone {
            slot: Slot::Task,
            epoch: epoch(E1),
            what: What::Task,
            id: a.add_text(id).unwrap(),
            version: crate::agenda::arena::TextRef::EMPTY,
            href: crate::agenda::arena::TextRef::EMPTY,
            occ: crate::agenda::arena::TextRef::EMPTY,
            list: a.add_text(list).unwrap(),
            at: UnixSecs::new(5),
        };
        a.add_gone(g).unwrap();
    }
    run(
        &mut a,
        Op::LinkDrop {
            c: 2,
            e: epoch(E1),
            list: Some("list-1".to_owned()),
        },
    )
    .unwrap();
    assert!(
        a.link_of(Subject::Project(pid(2))).is_none() && a.link_of(Subject::Task(tid(1))).is_none()
    );
    assert!(
        a.link_of(Subject::Project(pid(3))).is_some() && a.link_of(Subject::Task(tid(3))).is_some()
    );
    let left: Vec<&str> = a.gone().iter().map(|g| a.text(g.id)).collect();
    assert_eq!(left, ["t-8"], "the tombstones of the list go with it");
    assert!(
        a.link_of(Subject::Event(eid(1))).is_some(),
        "a list is never the calendar"
    );
}

#[test]
fn link_gone_confirms_tombstones_by_id() {
    let mut a = linked();
    for id in ["t-7", "t-8"] {
        let g = Gone {
            slot: Slot::Task,
            epoch: epoch(E1),
            what: What::Task,
            id: a.add_text(id).unwrap(),
            version: crate::agenda::arena::TextRef::EMPTY,
            href: crate::agenda::arena::TextRef::EMPTY,
            occ: crate::agenda::arena::TextRef::EMPTY,
            list: crate::agenda::arena::TextRef::EMPTY,
            at: UnixSecs::new(5),
        };
        a.add_gone(g).unwrap();
    }
    run(
        &mut a,
        Op::LinkGone {
            c: 1,
            ids: vec!["t-7".to_owned()],
            occ: vec![],
            renew: vec![],
        },
    )
    .unwrap();
    assert_eq!(a.gone().len(), 2, "the other row's ids are not these");
    run(
        &mut a,
        Op::LinkGone {
            c: 2,
            ids: vec!["t-7".to_owned(), "nope".to_owned()],
            occ: vec![],
            renew: vec![],
        },
    )
    .unwrap();
    assert_eq!(a.gone().len(), 1);
    assert_eq!(a.text(a.gone()[0].id), "t-8");
}

#[test]
fn conn_trim_removes_events_with_no_tombstone() {
    let mut a = linked();
    run(
        &mut a,
        Op::ConnTrim {
            c: 1,
            events: vec![1, 9],
        },
    )
    .unwrap();
    assert!(a.event(eid(1)).is_none() && a.event(eid(2)).is_some());
    assert!(a.gone().is_empty());
    assert!(
        run(
            &mut a,
            Op::ConnTrim {
                c: 2,
                events: vec![2]
            }
        )
        .is_err(),
        "only the Calendar row trims"
    );
}

#[test]
fn a_page_edit_of_a_linked_item_keeps_the_link_and_the_item_waits() {
    let mut a = linked();
    let env = Env {
        now: Some(UnixSecs::new(2_000)),
        zone: "Europe/Berlin",
    };
    let t = *a.task(tid(1)).unwrap();
    let form = TaskForm {
        title: "Send the invoice today".into(),
        description: String::new(),
        project: 2,
        tags: Vec::new(),
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: Vec::new(),
        done: false,
    };
    let planned = plan_edit(
        &a,
        &Edit::Task {
            id: t.id,
            seen: t.changed,
            form,
        },
        &env,
    )
    .unwrap();
    let record = rec(10, planned.at.get(), planned.op);
    validate(&a, &record).unwrap();
    apply(&mut a, &record).unwrap();
    let edited = a.task(tid(1)).unwrap();
    let l: Link = edited.link.expect("the edit keeps the link");
    assert_eq!(text(&a, l.id), "t-1");
    assert!(edited.changed > l.ds, "changed after ds: it waits");
}

/// A data file brings no link and takes none away. The row of an import that
/// replaces a linked task or event (a merge by id) keeps the link, so the next
/// sync does not take the item for a new one; an item the file adds has none.
#[test]
fn an_import_replaces_a_linked_item_without_losing_its_link() {
    let mut a = linked();
    let before = (
        a.link_of(Subject::Task(tid(1))).unwrap(),
        a.link_of(Subject::Event(eid(1))).unwrap(),
    );
    let op = Op::Import {
        from: "nota-9999".to_owned(),
        same: true,
        projects: Packed::new(),
        tags: Packed::new(),
        tasks: Packed::from_slice(&[task(1, "Send the invoice, again", 2), task(9, "New", 2)])
            .unwrap(),
        events: Packed::from_slice(&[event(1, "Dentist, moved")]).unwrap(),
        questions: Packed::new(),
    };
    let record = rec(10, 2_000, op);
    validate(&a, &record).unwrap();
    apply(&mut a, &record).unwrap();
    let held = a.task(tid(1)).unwrap();
    assert_eq!(text(&a, held.body.title), "Send the invoice, again");
    assert_eq!(a.link_of(Subject::Task(tid(1))), Some(before.0));
    assert_eq!(a.link_of(Subject::Event(eid(1))), Some(before.1));
    assert_eq!(a.link_of(Subject::Task(tid(9))), None);
}
