// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A read's batch in the application's edit queue: one record in flight, the next
//! item only after `Appended`, the report after the last, an agenda that is not there yet, a card that refuses a record.
//! The cards, the undo file and the page's undo are `crates/sim/tests/app_conn_apply.rs`.

use super::*;
use crate::agenda::journal::{Record, Src};
use crate::agenda::model::Agenda;
use crate::connect::conv::{Batch, RemoteFields, RemoteItem, RemoteRef};
use crate::connect::{ConnState, Epoch, Kind, Slot};

const NOW: i64 = 1_790_000_000;

fn item(n: u32) -> RemoteItem {
    RemoteItem::new(
        RemoteRef::new(&format!("r{n}"), "v1"),
        RemoteFields {
            title: format!("Task {n}"),
            ..RemoteFields::default()
        },
    )
}

fn apply(n: u32) -> ConnApply {
    let items: Vec<_> = (1..=n).map(item).collect();
    ConnApply {
        slot: Slot::Task,
        kind: Kind::CalDav,
        epoch: Epoch::new(0x3f9a_1c22).unwrap(),
        lists: Vec::new(),
        items: Batch::from_slice(&items).unwrap(),
        ends: true,
        window: None,
        first: false,
        records: Vec::new(),
    }
}

fn rig(load: bool) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(NOW)));
    rig.start(0);
    rig.load(1_000, 1);
    if load {
        rig.store(
            3_000,
            StoreEvent::AgendaLoaded {
                agenda: LoadedAgenda::new(Agenda::new()),
                seq: 0,
                journal_len: 0,
            },
        );
        assert!(rig.app.agenda().is_some());
    }
    rig
}

fn sent(fx: &[Effect]) -> Vec<Record> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::Append(record))) => {
                Some((**record).clone())
            }
            _ => None,
        })
        .collect()
}

fn start(rig: &mut Rig, n: u32) -> Vec<Effect> {
    let t = rig.now.get() + 300;
    rig.advance_to(t);
    let mut fx = Vec::new();
    rig.app.conn_apply(rig.now, apply(n), &mut fx);
    rig.effects.extend(fx.clone());
    fx
}

fn appended(rig: &mut Rig, seq: u64) -> Vec<Effect> {
    let t = rig.now.get() + 300;
    rig.store(
        t,
        StoreEvent::Appended {
            seq,
            journal_len: 100,
        },
    )
}

#[test]
fn one_record_is_in_flight_and_the_next_item_follows_appended() {
    let mut rig = rig(true);
    let fx = start(&mut rig, 3);
    let first = sent(&fx);
    assert_eq!(first.len(), 1, "one record at a time");
    assert_eq!(first[0].src, Some(Src::Connector));
    assert!(rig.app.conn_applied().is_none());

    let second = sent(&appended(&mut rig, 1));
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].seq, 2);
    assert!(rig.app.conn_applied().is_none(), "not before the last");

    let third = sent(&appended(&mut rig, 2));
    assert_eq!(third.len(), 1);
    assert!(rig.app.conn_applying());
    let last = appended(&mut rig, 3);
    assert!(sent(&last).is_empty());

    let report = rig.app.conn_applied().expect("the report after the last");
    assert!(report.complete);
    assert_eq!(report.created, 3);
    assert!(!rig.app.conn_applying());
}

#[test]
fn an_agenda_that_is_not_there_yet_is_asked_for_and_the_batch_waits() {
    let mut rig = rig(false);
    let fx = start(&mut rig, 2);
    assert!(sent(&fx).is_empty(), "nothing before the agenda");
    assert!(rig.app.conn_applying());
    let t = rig.now.get() + 300;
    let fx = rig.store(
        t,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: 0,
        },
    );
    assert_eq!(
        sent(&fx).len(),
        1,
        "the first item once the agenda is in memory"
    );
}

#[test]
fn a_record_the_card_refused_gives_the_rest_up_and_counts_nothing() {
    let mut rig = rig(true);
    start(&mut rig, 3);
    let t = rig.now.get() + 300;
    let fx = rig.store(t, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert!(sent(&fx).is_empty(), "the other items are not sent");
    let report = rig.app.conn_applied().expect("a report");
    assert!(!report.complete);
    assert_eq!(report.created, 0);
    assert!(!rig.app.conn_applying());
}

#[test]
fn a_device_without_a_clock_applies_nothing() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.load(1_000, 1);
    rig.store(
        3_000,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: 0,
        },
    );
    let fx = start(&mut rig, 2);
    assert!(sent(&fx).is_empty());
    assert!(!rig.app.conn_applied().expect("a report").complete);
}

// --- the window and the capacity -----------------------------------

use crate::agenda::arena::TextRef;
use crate::agenda::journal::Op;
use crate::agenda::model::{End, Event, ProjectId, Source, Task, TaskBody, When as EventWhen};
use crate::connect::conv::When;
use crate::connect::{Link, Subject, Window};
use crate::date::CivilDate;
use crate::params::P_CAPACITY;

const SYNCED: i64 = NOW - 3_600;

fn epoch() -> Epoch {
    Epoch::new(0x3f9a_1c22).unwrap()
}

/// The device's today: `NOW` is 2026-09-21 in UTC, the zone the rig runs in.
fn today() -> CivilDate {
    CivilDate::new(2026, 9, 21).unwrap()
}

fn day(offset: i64) -> CivilDate {
    today().add_days(offset).unwrap()
}

fn link(agenda: &mut Agenda, slot: Slot, n: u32) -> Link {
    Link {
        slot,
        epoch: epoch(),
        id: agenda.add_text(&format!("old{n}")).unwrap(),
        version: agenda.add_text("v1").unwrap(),
        ds: UnixSecs::new(SYNCED),
        href: TextRef::EMPTY,
        occ: TextRef::EMPTY,
    }
}

/// Events (all day) on the given days from today, in this order; ids 1, 2, …; `linked` ones were synced and not changed.
fn events(offsets: &[i64], linked: bool) -> Agenda {
    let mut agenda = Agenda::new();
    let zone = agenda.intern_zone("UTC").unwrap();
    for (n, offset) in offsets.iter().enumerate() {
        let title = agenda.add_text("Event").unwrap();
        let date = day(*offset);
        let id = agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, UnixSecs::new(SYNCED));
                e.start = Some(EventWhen {
                    date,
                    clock: None,
                    zone,
                });
                e.end = End::Point;
                e
            })
            .unwrap();
        if linked {
            let l = link(&mut agenda, Slot::Cal, n as u32);
            assert!(agenda.set_link(Subject::Event(id), Some(l)));
        }
    }
    agenda
}

/// Tasks: `(done at, linked)`.
fn tasks(spec: &[(Option<i64>, bool)]) -> Agenda {
    let mut agenda = Agenda::new();
    for (n, (done_at, linked)) in spec.iter().enumerate() {
        let title = agenda.add_text("Task").unwrap();
        let id = agenda
            .add_task(|id| {
                let mut t = Task::new(
                    id,
                    TaskBody::new(title, ProjectId::INBOX),
                    Source::Page,
                    UnixSecs::new(SYNCED),
                );
                t.done = done_at.is_some();
                t.done_at = done_at.map(UnixSecs::new);
                t
            })
            .unwrap();
        if *linked {
            let l = link(&mut agenda, Slot::Task, n as u32);
            assert!(agenda.set_link(Subject::Task(id), Some(l)));
        }
    }
    agenda
}

fn rig_with(agenda: Agenda) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(NOW)));
    rig.start(0);
    rig.load(1_000, 1);
    rig.store(
        3_000,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(agenda),
            seq: 0,
            journal_len: 0,
        },
    );
    rig
}

fn cal_item(n: u32, offset: i64) -> RemoteItem {
    RemoteItem::new(
        RemoteRef::new(&format!("new{n}"), "v1"),
        RemoteFields {
            title: format!("Remote {n}"),
            start: Some(When::day(day(offset))),
            ..RemoteFields::default()
        },
    )
}

fn task_item(n: u32, done: bool) -> RemoteItem {
    let mut item = RemoteItem::new(
        RemoteRef::new(&format!("new{n}"), "v1"),
        RemoteFields {
            title: format!("Remote {n}"),
            done,
            done_at: done.then(|| UnixSecs::new(NOW - 60)),
            ..RemoteFields::default()
        },
    );
    item.modified = Some(UnixSecs::new(NOW - 60));
    item
}

fn order(slot: Slot, items: &[RemoteItem], window: Option<Window>) -> ConnApply {
    ConnApply {
        slot,
        kind: Kind::CalDav,
        epoch: epoch(),
        lists: Vec::new(),
        items: Batch::from_slice(items).unwrap(),
        ends: true,
        window,
        first: false,
        records: Vec::new(),
    }
}

/// Applies `order` the way the card would answer it; the records sent, in order, and the report.
fn drive(rig: &mut Rig, order: ConnApply) -> (Vec<Op>, Applied) {
    let t = rig.now.get() + 300;
    rig.advance_to(t);
    let mut fx = Vec::new();
    rig.app.conn_apply(rig.now, order, &mut fx);
    rig.effects.extend(fx.clone());
    let mut ops = Vec::new();
    let mut next = fx;
    for _ in 0..50 {
        let records = sent(&next);
        if records.is_empty() {
            break;
        }
        let last = records.last().map_or(0, |r| r.seq);
        ops.extend(records.into_iter().map(|r| r.op));
        next = appended(rig, last);
    }
    (ops, rig.app.conn_applied().expect("a report"))
}

fn window_now() -> Window {
    Window::around(today()).unwrap()
}

#[test]
fn a_batch_with_the_window_first_removes_the_events_that_left_it() {
    let mut rig = rig_with(events(&[-20, -3, 5], true));
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &[], Some(window_now())));
    assert!(report.complete);
    let [Op::ConnTrim { c, events }] = &ops[..] else {
        panic!("one clean-up record: {ops:?}");
    };
    assert_eq!((*c, events.as_slice()), (Slot::Cal.number(), &[1][..]));
    assert_eq!(rig.app.agenda().unwrap().events().count(), 2);
}

#[test]
fn nothing_to_clean_up_writes_nothing_and_no_window_does_not_clean_up() {
    let mut rig = rig_with(events(&[-3, 5], true));
    let (ops, _) = drive(&mut rig, order(Slot::Cal, &[], Some(window_now())));
    assert!(ops.is_empty());

    let mut rig = rig_with(events(&[-20], true));
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &[], None));
    assert!(ops.is_empty() && report.complete);
    assert_eq!(rig.app.agenda().unwrap().events().count(), 1);
}

#[test]
fn the_clean_up_is_made_before_the_items_and_only_once() {
    let mut rig = rig_with(events(&[-20, -30], true));
    let items = [cal_item(1, 2), cal_item(2, 3)];
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &items, Some(window_now())));
    assert!(matches!(&ops[0], Op::ConnTrim { events, .. } if events.len() == 2));
    assert_eq!(ops.len(), 3, "the trim, then one record each: {ops:?}");
    assert_eq!(report.created, 2);
}

#[test]
fn the_tasks_row_has_no_window() {
    let mut rig = rig_with(tasks(&[(None, true)]));
    let (ops, _) = drive(&mut rig, order(Slot::Task, &[], Some(window_now())));
    assert!(ops.is_empty());
}

#[test]
fn a_new_event_outside_the_window_is_not_made_and_is_counted() {
    let mut rig = rig_with(Agenda::new());
    let items = [cal_item(1, 200), cal_item(2, -9), cal_item(3, 5)];
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &items, Some(window_now())));
    assert_eq!((report.created, report.outside), (1, 2));
    assert_eq!(ops.len(), 1);
    assert!(report.complete);

    // the same without a window: the provider's query was the window
    let mut rig = rig_with(Agenda::new());
    let (_, report) = drive(&mut rig, order(Slot::Cal, &items, None));
    assert_eq!((report.created, report.outside), (3, 0));
}

#[test]
fn a_linked_event_that_moved_outside_the_window_is_still_followed() {
    let mut rig = rig_with(events(&[2], true));
    let mut item = cal_item(1, 300);
    item.link = RemoteRef::new("old0", "v2");
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &[item], Some(window_now())));
    assert_eq!((report.changed, report.outside), (1, 0));
    assert_eq!(ops.len(), 1);
}

#[test]
fn a_nearer_remote_event_takes_the_place_of_the_farthest_when_the_device_is_full() {
    let offsets: Vec<i64> = (0..P_CAPACITY.events as i64).map(|n| 100 + n).collect();
    let mut rig = rig_with(events(&offsets, true));
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &[cal_item(1, 3)], None));
    let [Op::ConnTrim { events, .. }, Op::EventSet { .. }] = &ops[..] else {
        panic!("room, then the event: {ops:?}");
    };
    assert_eq!(
        events,
        &[P_CAPACITY.events],
        "the farthest, the last one made"
    );
    assert_eq!((report.created, report.full), (1, 0));
    assert_eq!(
        rig.app.agenda().unwrap().events().count(),
        P_CAPACITY.events as usize
    );
}

#[test]
fn a_farther_remote_event_is_counted_and_nothing_goes() {
    let offsets: Vec<i64> = (0..P_CAPACITY.events as i64).map(|n| 100 + n).collect();
    let mut rig = rig_with(events(&offsets, true));
    let items = [cal_item(1, 5_000), cal_item(2, 5_001)];
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &items, None));
    assert!(ops.is_empty(), "{ops:?}");
    assert_eq!((report.created, report.full), (0, 2));
    assert!(report.complete);
}

#[test]
fn the_devices_own_events_are_never_given_up_for_a_remote_one() {
    let offsets: Vec<i64> = (0..P_CAPACITY.events as i64).map(|n| 100 + n).collect();
    let mut rig = rig_with(events(&offsets, false));
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &[cal_item(1, 0)], None));
    assert!(ops.is_empty());
    assert_eq!((report.created, report.full), (0, 1));
}

#[test]
fn each_nearer_event_replaces_one_more_and_the_farthest_goes_first() {
    let offsets: Vec<i64> = (0..P_CAPACITY.events as i64).map(|n| 100 + n).collect();
    let mut rig = rig_with(events(&offsets, true));
    let items = [cal_item(1, 1), cal_item(2, 2), cal_item(3, 3)];
    let (ops, report) = drive(&mut rig, order(Slot::Cal, &items, None));
    let gone: Vec<u32> = ops
        .iter()
        .filter_map(|op| match op {
            Op::ConnTrim { events, .. } => Some(events[0]),
            _ => None,
        })
        .collect();
    let n = P_CAPACITY.events;
    assert_eq!(gone, [n, n - 1, n - 2]);
    assert_eq!((report.created, report.full), (3, 0));
}

#[test]
fn an_open_task_takes_the_place_of_the_oldest_done_one_and_a_done_task_never_does() {
    let mut spec: Vec<(Option<i64>, bool)> = vec![(None, true); P_CAPACITY.tasks as usize - 2];
    spec.push((Some(NOW - 9_000), true));
    spec.push((Some(NOW - 5_000), true));
    let mut rig = rig_with(tasks(&spec));
    let items = [task_item(1, false), task_item(2, true)];
    let (ops, report) = drive(&mut rig, order(Slot::Task, &items, None));
    let [Op::TaskDelete { id }, Op::TaskSet { .. }] = &ops[..] else {
        panic!("room for the open task only: {ops:?}");
    };
    assert_eq!(*id, P_CAPACITY.tasks - 1, "done longest ago");
    assert_eq!((report.created, report.full), (1, 1));
}

#[test]
fn settling_a_report_adds_its_full_count_to_the_state() {
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED));
    state.begin_read(window_now());
    let mut report = Applied::new(Slot::Cal);
    report.full = 4;
    report.settle(&mut state);
    report.settle(&mut state);
    assert_eq!(state.full, 8, "two batches of the same read");
}
