// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The switches, the source and the command, the order.

use super::{data, fresh, kinds, record, shape, source_word, step, Library};
use crate::agenda::journal::{
    command_ref, ChangeKindRow, ChangeRow, FieldsRow, ItemRow, MemoRow, Op, Outcome, Record, Src,
};
use crate::outlet::derive::{
    derive, memo_deleted, memo_recorded, memo_transcribed, snapshot, Before, Switches,
};
use crate::outlet::wire::tests::fixture::plain_task;
use crate::outlet::wire::{
    EventKind, MemoFacts, MemoStates, OrganiseState, Source, TranscribeState,
};
use crate::time::UnixSecs;

fn commit() -> Op {
    let change = ChangeRow {
        id: 2,
        memo: 8,
        kind: ChangeKindRow::Done,
        item: ItemRow::Task(1),
        title: "the item".to_owned(),
        phrase: "that one".to_owned(),
        before: FieldsRow::Done {
            done: false,
            done_at: None,
        },
        after: FieldsRow::Done {
            done: true,
            done_at: Some(super::NOW),
        },
        at: super::NOW,
        stamp: super::NOW,
        undone: false,
        more: vec![],
    };
    Op::Commit {
        memo: MemoRow {
            memo: 8,
            title: "Memo 8".to_owned(),
            summary: vec![],
            labels: vec![],
            people: vec![],
            projects: vec![],
            tasks: vec![4],
            events: vec![],
            changes: vec![2],
            notes: vec![],
            model: "m".to_owned(),
            schema: 3,
            at: super::NOW,
            usage: None,
        },
        outcome: Outcome {
            tasks: vec![plain_task(4, "Buy milk", 1)],
            changes: vec![change],
            ..Outcome::default()
        },
    }
}

#[test]
fn a_switched_off_kind_gives_nothing_and_the_others_stay() {
    for (off, left) in [
        (
            EventKind::MemoOrganised,
            vec![EventKind::TaskChanged, EventKind::TaskChanged],
        ),
        (EventKind::TaskChanged, vec![EventKind::MemoOrganised]),
    ] {
        let (mut rig, mut a) = fresh();
        rig.switches = Switches::ALL.with(off, false);
        let drafts = step(&rig, &mut a, &record(10, Src::Voice, commit()));
        assert_eq!(kinds(&drafts), left, "{off} off");
    }
}

#[test]
fn every_kind_off_gives_nothing_for_a_record_a_memo_event_and_a_snapshot() {
    let (mut rig, mut a) = fresh();
    rig.switches = Switches::NONE;
    assert!(step(&rig, &mut a, &record(10, Src::Voice, commit())).is_empty());
    let drop = Op::QuestionDrop {
        id: 1,
        note: String::new(),
    };
    assert!(step(&rig, &mut a, &record(11, Src::Voice, drop)).is_empty());
    let f = MemoFacts {
        started: None,
        length_s: None,
        states: MemoStates {
            transcribe: TranscribeState::Done,
            organise: OrganiseState::NotOrganised,
        },
    };
    let at = UnixSecs::new(super::NOW);
    let ctx = rig.ctx();
    assert!(memo_recorded(&ctx, at, 1, f).is_none());
    assert!(memo_transcribed(&ctx, at, 1, f, 5).is_none());
    assert!(memo_deleted(&ctx, at, Source::Device, 1).is_none());
    assert!(snapshot(&ctx, at, &a, 0, 100).is_empty());
}

#[test]
fn the_switch_of_a_kind_reaches_the_kind_and_no_other() {
    for kind in EventKind::ALL {
        let on = Switches::NONE.with(kind, true);
        for other in EventKind::ALL {
            assert_eq!(on.allows(other), other == kind, "{kind} on, {other}");
        }
        assert!(!Switches::ALL.with(kind, false).allows(kind));
    }
}

#[test]
fn the_source_is_the_records_and_the_command_is_its_cmd() {
    let done = |src: Option<Src>, cmd: Option<String>| Record {
        seq: 10,
        at: super::NOW,
        src,
        cmd,
        op: Op::TaskDone {
            id: 1,
            done: true,
            done_at: Some(super::NOW),
        },
    };
    for (src, word) in [
        (Src::Voice, "voice"),
        (Src::Device, "device"),
        (Src::Page, "page"),
        (Src::Outlet, "outlet"),
        // a change that came from the other side of a connection
        (Src::Connector, "connector"),
    ] {
        let (rig, mut a) = fresh();
        let drafts = step(&rig, &mut a, &done(Some(src), None));
        assert_eq!(drafts[0].event.source.as_str(), word);
        assert_eq!(source_word(src), word);
        assert_eq!(drafts[0].event.command, None);
    }
    let (rig, mut a) = fresh();
    let cmd = Some(command_ref("b-18", 2));
    let drafts = step(&rig, &mut a, &done(Some(Src::Outlet), cmd));
    assert_eq!(drafts[0].event.source, Source::Outlet);
    assert_eq!(drafts[0].event.command.as_deref(), Some("b-18/2"));
}

#[test]
fn a_record_from_before_the_outlet_answers_from_its_operation() {
    let (rig, mut a) = fresh();
    let old = |op| Record {
        seq: 10,
        at: super::NOW,
        src: None,
        cmd: None,
        op,
    };
    let page = step(&rig, &mut a, &old(Op::TaskDelete { id: 2 }));
    assert_eq!(page[0].event.source, Source::Page);
    let voice = step(&rig, &mut a, &old(commit()));
    assert_eq!(voice[0].event.source, Source::Voice);
    // a task.done is a guess: the device
    let done = Op::TaskDone {
        id: 4,
        done: true,
        done_at: Some(super::NOW),
    };
    let guessed = step(&rig, &mut a, &old(done));
    assert_eq!(guessed[0].event.source, Source::Device);
}

#[test]
fn an_event_has_the_zone_and_the_wall_clock_of_its_moment_and_the_device_name() {
    let (rig, mut a) = fresh();
    // 2026-11-01T14:02:11Z is CET (+01:00); 2027-07-01 is CEST (+02:00)
    let op = |at| Record::new(10, at, Src::Page, Op::TaskDelete { id: 2 });
    let winter = step(&rig, &mut a, &op(1_793_541_731));
    let e = &winter[0].event;
    assert_eq!(
        (
            e.at.as_str(),
            e.local.as_str(),
            e.zone.as_str(),
            e.device.as_str()
        ),
        (
            "2026-11-01T14:02:11Z",
            "2026-11-01T15:02:11+01:00",
            "Europe/Berlin",
            "nota-1a2b"
        )
    );
    let summer = step(
        &rig,
        &mut a,
        &Record::new(11, 1_814_000_000, Src::Page, Op::TaskDelete { id: 1 }),
    );
    assert!(
        summer[0].event.local.ends_with("+02:00"),
        "{}",
        summer[0].event.local
    );
}

#[test]
fn a_draft_is_numbered_by_the_outbox_and_keeps_the_rest() {
    let (rig, mut a) = fresh();
    let drafts = step(
        &rig,
        &mut a,
        &record(10, Src::Page, Op::TaskDelete { id: 2 }),
    );
    let event = drafts[0].clone().numbered("00000001-77");
    assert_eq!(event.id, "00000001-77");
    assert_eq!(drafts[0].event.id, "");
    assert_eq!(event.kind, EventKind::TaskChanged);
    assert_eq!(data(&event)["id"], 2);
}

#[test]
fn the_same_record_derives_the_same_events_twice() {
    let (rig, mut a) = fresh();
    let rec = record(10, Src::Voice, commit());
    let before = Before::of(&rec, &a);
    crate::agenda::journal::apply(&mut a, &rec).expect("applies");
    let first = derive(&rec, &a, &before, &rig.ctx());
    let second = derive(&rec, &a, &before, &rig.ctx());
    assert_eq!(shape(&first), shape(&second));
    assert!(first == second);
    let _ = Library { transcript: None };
}
