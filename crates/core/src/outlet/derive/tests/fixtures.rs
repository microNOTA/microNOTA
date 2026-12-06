// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An older version's journal derives: the records of the fixture from before the outlet, none naming a
//! source, applied one by one, give events that fit the schema.

use super::{step, Rig};
use crate::agenda::journal::{decode_record, read_snapshot};
use crate::agenda::model::Agenda;
use crate::outlet::derive::Draft;
use crate::outlet::wire::EventKind;

const OLD_JOURNAL: &str = include_str!("../../../agenda/journal/tests/before_series_op/LOG.JSL");
const OLD_SNAPSHOT: &str = include_str!("../../../agenda/journal/tests/before_series_op/BASE.JSL");

/// Applies the journal's records above `from` to `a` and gives their events.
fn run(a: &mut Agenda, from: u64) -> (usize, Vec<Draft>) {
    let rig = Rig::new();
    let mut events = Vec::new();
    let mut records = 0;
    for line in OLD_JOURNAL.lines() {
        let rec = decode_record(line).expect("the old line reads");
        assert_eq!(rec.src, None, "it names no source");
        if rec.seq > from {
            events.extend(step(&rig, a, &rec));
            records += 1;
        }
    }
    (records, events)
}

fn assert_events(events: &[Draft]) {
    let of = |kind| events.iter().filter(|d| d.event.kind == kind).count();
    assert_eq!(of(EventKind::MemoOrganised), 1, "the commit of memo 7");
    assert!(of(EventKind::TaskChanged) >= 3);
    assert!(events.iter().all(|d| d.jseq.is_some()));
}

#[test]
fn the_whole_old_journal_derives_and_its_events_fit_the_schema() {
    let (records, events) = run(&mut Agenda::new(), 0);
    assert_eq!(records, 10);
    assert_events(&events);
}

#[test]
fn the_tail_of_the_old_journal_over_its_snapshot_derives_too() {
    let snapshot = read_snapshot(OLD_SNAPSHOT).expect("the old snapshot reads");
    let mut a = snapshot.agenda;
    let (records, events) = run(&mut a, snapshot.seq);
    assert!(records > 0 && records < 10, "{records}");
    assert!(events
        .iter()
        .all(|d| d.jseq.is_some_and(|s| s > snapshot.seq)));
}
