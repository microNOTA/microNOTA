// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! What the connections show and say the
//! status of each row as `SENDING ›` gets it (a read, the waiting count, a problem that keeps it, the counts beside it),
//! the one toast of a session's reads, and the numbers of every request (`Conn s=…` lines and the field log's totals).

mod common;

#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
use common::conn::event_fields;
use common::conn::{device, fields, linked, session, state, EDITED, SYNCED};
use common::org::task_op;
use common::toast_frames;
use nota_core::app::{Event, TxEvent};
use nota_core::connect::phase::ConnReply;
use nota_core::connect::{Kind, Kinds, Line, Outcome, Problem, Reason, Slot, Wire};
use nota_core::settings::sending::{ConnCard, Day};
use nota_core::time::UnixSecs;
use nota_core::view::ToastKind;
use nota_sim::World;

fn tasks(ops: Vec<nota_core::agenda::journal::Op>, kind: Kind, read: Option<i64>) -> World {
    device(ops, [None, Some((kind, Some(state(kind, read))))])
}

fn synced_toasts(world: &World) -> Vec<(u32, Kinds)> {
    toast_frames(world)
        .into_iter()
        .filter_map(|kind| match kind {
            ToastKind::Synced(n, kinds) => Some((n, kinds)),
            _ => None,
        })
        .collect()
}

fn wires(world: &World) -> Vec<Wire> {
    world
        .events
        .items()
        .into_iter()
        .filter_map(|event| match event {
            Event::Tx(TxEvent::Conn(ConnReply::Wire(wire))) => Some(wire),
            _ => None,
        })
        .collect()
}

// --- the status of a row ------------------------------------------------------------------------------------------

#[test]
fn a_device_with_no_connection_shows_both_rows_not_connected() {
    let world = device(Vec::new(), [None, None]);
    assert_eq!(world.app.conn_cards(), ConnCard::NONE);
}

#[test]
fn a_connected_row_shows_its_provider_the_last_read_in_the_zone_and_what_waits() {
    let world = tasks(
        vec![
            linked(1, "Water plants", "r1", "v1", EDITED),
            linked(2, "Old news", "r2", "v1", SYNCED - 10),
        ],
        Kind::CalDav,
        Some(SYNCED),
    );
    let [cal, task] = world.app.conn_cards();
    assert_eq!(cal, ConnCard::not_connected(Slot::Cal));
    assert_eq!(task.kind, Some(Kind::CalDav));
    assert_eq!(
        task.status.line,
        Line::Connected {
            last_read: Some(UnixSecs::new(SYNCED)),
            waiting: 1
        },
        "one change is newer than its link"
    );
    let read = task.read.expect("a zone and a clock make a local time");
    assert_eq!(read.day, Day::On { day: 27, month: 9 });
    assert_eq!((read.at.hour, read.at.minute), (19, 6));
}

#[test]
fn a_problem_keeps_the_changes_it_holds_back() {
    for problem in Problem::ALL {
        let mut s = state(Kind::Google, Some(SYNCED));
        s.failed(Outcome::Problem(problem), Some(401), UnixSecs::new(SYNCED));
        let world = device(
            vec![linked(1, "Water plants", "r1", "v1", EDITED)],
            [None, Some((Kind::Google, Some(s)))],
        );
        let task = world.app.conn_cards()[1];
        assert_eq!(
            task.status.line,
            Line::Problem {
                cause: problem,
                waiting: 1
            },
            "the change waits and the card says so"
        );
        assert_eq!(task.read, None, "no read time under a problem");
        assert!(
            world.remotes[1].requests().is_empty(),
            "and no request is made"
        );
    }
}

#[test]
fn device_full_and_not_synced_are_counts_beside_the_line() {
    let mut s = state(Kind::CalDav, Some(SYNCED));
    s.full = 40;
    s.refuse("t12", Reason::TooLong);
    s.refuse("t13", Reason::Rejected);
    let world = device(Vec::new(), [None, Some((Kind::CalDav, Some(s)))]);
    let status = world.app.conn_cards()[1].status;
    assert_eq!((status.full, status.not_synced), (40, 2));
    assert!(matches!(status.line, Line::Connected { .. }));
}

// --- the toast ----------------------------------------------------------------------------------------------------

#[test]
fn a_read_that_changed_items_shows_one_toast_with_the_count_and_the_provider() {
    let mut world = tasks(Vec::new(), Kind::CalDav, Some(SYNCED));
    for title in ["Pay rent", "Call Anna", "Book flights"] {
        world.remotes[1].add(fields(title));
    }
    session(&mut world);
    assert_eq!(synced_toasts(&world), [(3, Kinds::one(Kind::CalDav))]);
    assert_eq!(world.alarm, None, "no wake is made for it");
}

#[test]
fn a_read_that_changed_nothing_shows_no_toast() {
    let mut world = tasks(Vec::new(), Kind::CalDav, Some(SYNCED));
    session(&mut world);
    assert!(!world.remotes[1].requests().is_empty(), "it did read");
    assert_eq!(synced_toasts(&world), []);
}

#[test]
fn the_devices_own_changes_going_out_are_no_toast() {
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    session(&mut world);
    assert_eq!(world.remotes[1].applied().len(), 1, "it was sent");
    assert_eq!(synced_toasts(&world), []);
}

#[cfg(all(feature = "microsoft-connector", feature = "google-connector"))]
#[test]
fn the_reads_of_both_rows_in_one_session_make_one_toast() {
    let mut world = device(
        Vec::new(),
        [
            Some((Kind::Google, Some(state(Kind::Google, Some(SYNCED))))),
            Some((Kind::Microsoft, Some(state(Kind::Microsoft, Some(SYNCED))))),
        ],
    );
    world.remotes[0].add(event_fields("Dentist", 8, 10));
    world.remotes[1].add(fields("Pay rent"));
    world.remotes[1].add(fields("Call Anna"));
    session(&mut world);
    assert_eq!(
        synced_toasts(&world),
        [(3, Kinds::two(Kind::Google, Kind::Microsoft))]
    );
}

// --- every request's numbers --------------------------------------------------------------------------------------

#[test]
fn every_request_reports_its_numbers_and_the_line_holds_nothing_else() {
    const MARK: &str = "TITLEMARK-ab12";
    let mut world = tasks(
        vec![task_op(1, "Buy milk", None)],
        Kind::CalDav,
        Some(SYNCED),
    );
    world.remotes[1].add(fields(MARK));
    session(&mut world);
    let seen = wires(&world);
    let ops: Vec<_> = seen.iter().map(|w| w.op.word()).collect();
    assert!(
        ops.contains(&"push") && ops.contains(&"read"),
        "a push and a read: {ops:?}"
    );
    let read_items: u32 = seen
        .iter()
        .filter(|w| w.op.word() == "read")
        .map(|w| w.items)
        .sum();
    assert_eq!(read_items, 2, "the other side's item and the device's own");
    for wire in &seen {
        let line = wire.to_string();
        assert!(line.starts_with("Conn s=2 k=caldav op="), "{line}");
        assert!(!line.contains("MARK") && !line.contains("milk"), "{line}");
        assert!(wire.bytes > 0 && wire.took.get() > 0, "{line}");
    }
    let debug = format!("{seen:?}");
    assert!(!debug.contains("MARK"), "{debug}");
}
