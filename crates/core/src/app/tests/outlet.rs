// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet in the application: the derivation after `Appended`, the records the load applies one at a time, and
//! the journal that is not compacted before the outbox has its marks. The cards, the power cuts
//! and the store are `crates/sim/tests/app_outlet_events.rs`.

use super::*;
use crate::agenda::journal::{BodyRow, Op, OriginRow, ProjectRow, Record, SourceRow, Src, TaskRow};
use crate::agenda::model::Agenda;
use crate::app::{OutletEvent, OutletStore};
use crate::outlet::derive::Switches;
use crate::outlet::line::{Entry, Kind};
use crate::outlet::settings::{OutletForm, OutletSettings, OutletUrl};
use crate::params::K_JOURNAL_COMPACT;

fn settings(on: bool) -> OutletSettings {
    OutletSettings {
        form: OutletForm {
            on,
            url: Some(OutletUrl::parse("https://n8n.example.com/hook-9f3").unwrap()),
            switches: Switches::ALL,
            transcripts: true,
            audio: false,
            pull: true,
        },
        token_set: false,
    }
}

fn project(seq: u64, n: u32) -> Record {
    Record {
        seq,
        at: 1_760_000_000 + seq as i64,
        src: Some(Src::Device),
        cmd: None,
        op: Op::ProjectSet {
            project: ProjectRow {
                id: n,
                title: format!("Project {n}"),
                description: String::new(),
                aliases: Vec::new(),
                parent: None,
                archived: false,
                order: n,
                changed: 100,
                link: None,
            },
        },
    }
}

fn task(seq: u64, n: u32) -> Record {
    Record {
        seq,
        at: 1_760_000_000 + seq as i64,
        src: Some(Src::Page),
        cmd: None,
        op: Op::TaskSet {
            task: TaskRow {
                id: n,
                body: BodyRow {
                    title: format!("Task {n}"),
                    description: String::new(),
                    project_id: 1,
                    labels: vec![],
                    priority: 0,
                    due_date: None,
                    due_time: None,
                    zone: None,
                    date_phrase: String::new(),
                    date_origin: OriginRow::Unknown,
                    reminders: vec![],
                },
                done: false,
                done_at: None,
                series: None,
                source: SourceRow::Page,
                created: 100,
                changed: 100,
                remote_id: String::new(),
                link: None,
            },
        },
    }
}

/// Home with one recording, the outlet as given and the agenda loaded with `tail` still to apply.
fn rig(outlet: OutletSettings, journal_len: u64, tail: Vec<Record>) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(outlet);
    rig.start(0);
    rig.load(1_000, 1);
    rig.store(
        1_050,
        StoreEvent::Outlet(OutletEvent::Loaded {
            blocked: false,
            jseq: 0,
            rec: 1,
            waiting: 0,
            fresh: Vec::new(),
            cmd: None,
            undo: Vec::new(),
        }),
    );
    rig.store(
        1_100,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::with_tail(Agenda::new(), tail),
            seq: 0,
            journal_len,
        },
    );
    rig
}

/// The outbox orders of a step, the status question that follows a load aside (it is tested in
/// `outlet_status.rs`).
fn outlet_orders(fx: &[Effect]) -> Vec<OutletStore> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Outlet(OutletStore::Status)) => None,
            Effect::Store(StoreCmd::Outlet(order)) => Some(order.clone()),
            _ => None,
        })
        .collect()
}

fn compactions(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::Compact { .. }))
            )
        })
        .count()
}

fn due() -> u64 {
    K_JOURNAL_COMPACT.get() + 1
}

#[test]
fn the_records_above_the_outbox_are_applied_one_at_a_time_and_derived() {
    let rig = rig(settings(true), 10, vec![project(1, 2), task(2, 1)]);
    assert_eq!(rig.app.agenda_seq(), 2);
    assert!(rig.app.agenda().is_some_and(|a| a.tasks().count() == 1));
    let orders = outlet_orders(&rig.effects);
    let [OutletStore::Append { lines, jseq, rec }] = orders.as_slice() else {
        panic!("one append for the whole tail: {orders:?}");
    };
    assert_eq!((*jseq, *rec), (Some(2), None));
    let kinds: Vec<Kind> = lines.iter().map(|l: &Entry| l.kind).collect();
    assert_eq!(kinds, [Kind::TaskChanged], "a project gives no event");
}

#[test]
fn with_the_outlet_off_the_tail_is_only_applied() {
    let rig = rig(settings(false), 10, vec![task(1, 1)]);
    assert_eq!(rig.app.agenda_seq(), 1);
    assert!(rig.app.agenda().is_some_and(|a| a.tasks().count() == 1));
    assert!(
        outlet_orders(&rig.effects).is_empty(),
        "nothing is derived with the outlet off"
    );
}

#[test]
fn a_tail_that_gives_no_line_still_moves_the_mark_once() {
    let rig = rig(settings(true), 10, vec![project(1, 2), project(2, 3)]);
    let orders = outlet_orders(&rig.effects);
    let [OutletStore::Append { lines, jseq, .. }] = orders.as_slice() else {
        panic!("{orders:?}");
    };
    assert!(lines.is_empty());
    assert_eq!(*jseq, Some(2), "not applied again at every boot");
}

#[test]
fn the_journal_is_compacted_only_after_the_outbox_has_its_marks() {
    // no outbox on the card: the marks are sent first and compaction waits for their answer
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(settings(true));
    rig.start(0);
    rig.load(1_000, 1);
    let fx = rig.store(
        1_100,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: due(),
        },
    );
    assert_eq!(outlet_orders(&fx), [OutletStore::Start { jseq: 0 }]);
    assert_eq!(compactions(&fx), 0, "the marks are on their way");
    let fx = rig.store(
        1_200,
        StoreEvent::Outlet(OutletEvent::Written {
            jseq: 0,
            rec: 1,
            waiting: 0,
        }),
    );
    assert_eq!(compactions(&fx), 1, "jseq >= seq");
}

#[test]
fn a_failed_append_keeps_the_journal_from_being_compacted() {
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(settings(true));
    rig.start(0);
    rig.load(1_000, 1);
    rig.store(
        1_100,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: due(),
        },
    );
    rig.store(1_200, StoreEvent::Outlet(OutletEvent::Failed));
    rig.advance_to(5_000);
    assert_eq!(
        compactions(&rig.effects),
        0,
        "the records above the card's jseq are derived again at the next load"
    );
}

#[test]
fn with_the_outlet_off_compaction_is_as_before() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.load(1_000, 1);
    let fx = rig.store(
        1_100,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: due(),
        },
    );
    assert_eq!(compactions(&fx), 1);
    assert!(outlet_orders(&fx).is_empty());
}

#[test]
fn the_orders_print_sizes_and_never_the_events() {
    let entry = Entry::event(
        crate::outlet::wire::EventKind::TaskChanged,
        crate::outlet::line::Src::Journal(1),
        UnixSecs::new(1),
        None,
        r#"{"title":"call the plumber about the secret"}"#.to_owned(),
    );
    let order = OutletStore::Append {
        lines: vec![entry],
        jseq: Some(1),
        rec: None,
    };
    let shown = format!("{order:?}");
    assert!(
        !shown.contains("plumber") && !shown.contains("secret"),
        "{shown}"
    );
    assert!(shown.contains("1 lines"));
}

// --- audio entries ----------------------------------------------------

/// The orders of the step in which a recording the store found without a line is derived (the
/// agenda is in memory, the outlet has **send audio** `audio`).
fn fresh_recording(audio: bool, length_s: u32) -> Vec<OutletStore> {
    let mut outlet = settings(true);
    outlet.form.audio = audio;
    let mut rig = Rig::new(boot());
    rig.app.set_outlet(outlet);
    rig.app.set_utc(Some(UnixSecs::new(1_760_000_000)));
    rig.start(0);
    rig.load(1_000, 1);
    let fresh = crate::app::Fresh {
        id: id(1),
        started: Some(UnixSecs::new(1_759_999_000)),
        length_s,
        bytes: u64::from(length_s) * 32_000 + 44,
    };
    rig.store(
        1_050,
        StoreEvent::Outlet(OutletEvent::Loaded {
            blocked: false,
            jseq: 0,
            rec: 0,
            waiting: 0,
            fresh: vec![fresh],
            cmd: None,
            undo: Vec::new(),
        }),
    );
    let fx = rig.store(
        1_100,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::with_tail(Agenda::new(), Vec::new()),
            seq: 0,
            journal_len: 10,
        },
    );
    outlet_orders(&fx)
}

fn kinds_of(orders: &[OutletStore]) -> Vec<Kind> {
    match orders {
        [OutletStore::Append { lines, .. }] => lines.iter().map(|l| l.kind).collect(),
        other => panic!("one append: {other:?}"),
    }
}

#[test]
fn a_recording_with_send_audio_on_brings_its_audio_entry_right_behind_its_recorded_line() {
    let orders = fresh_recording(true, 95);
    assert_eq!(kinds_of(&orders), [Kind::MemoRecorded, Kind::Audio]);
    let OutletStore::Append { lines, rec, .. } = &orders[0] else {
        unreachable!()
    };
    assert_eq!(*rec, Some(1));
    assert_eq!(
        (lines[1].memo, lines[1].size, lines[1].json.as_str()),
        (Some(1), 95 * 32_000 + 44, "null"),
        "the outbox ties it to the line it follows"
    );
}

#[test]
fn a_recording_over_the_limit_gets_no_entry_and_its_event_says_too_long() {
    use crate::params::P_OUT_AUDIO_MAX;
    let limit = u32::try_from(P_OUT_AUDIO_MAX.get() / 1000).unwrap();
    let at_limit = fresh_recording(true, limit);
    assert_eq!(kinds_of(&at_limit), [Kind::MemoRecorded, Kind::Audio]);
    let over = fresh_recording(true, limit + 1);
    assert_eq!(kinds_of(&over), [Kind::MemoRecorded]);
    let OutletStore::Append { lines, .. } = &over[0] else {
        unreachable!()
    };
    assert!(lines[0].json.contains(r#""audio":"too_long""#));
}

#[test]
fn with_send_audio_off_there_is_no_entry_and_no_word_of_it() {
    use crate::params::P_OUT_AUDIO_MAX;
    let limit = u32::try_from(P_OUT_AUDIO_MAX.get() / 1000).unwrap();
    let orders = fresh_recording(false, limit + 1);
    assert_eq!(kinds_of(&orders), [Kind::MemoRecorded]);
    let OutletStore::Append { lines, .. } = &orders[0] else {
        unreachable!()
    };
    assert!(lines[0].json.contains(r#""audio":null"#));
}

// --- the pull's toast -----------------------------------------------------

/// A batch that creates two tasks, handed over as the machine does, and the card's answers to
/// both records; the effects of everything after the hand-over.
fn pulled_two(rig: &mut Rig) -> Vec<Effect> {
    let batch: crate::outlet::wire::CommandBatch = serde_json::from_value(serde_json::json!({
        "batch": "b-1",
        "items": [
            { "op": "create", "item": "task", "fields": { "title": "Call Anna" } },
            { "op": "create", "item": "task", "fields": { "title": "Book flights" } }
        ]
    }))
    .unwrap();
    let now = rig.now.get() + 100;
    let mut fx = Vec::new();
    rig.app.outlet_phase_out(
        at(now),
        crate::outlet::phase::OutletOut::Commands(batch),
        &mut fx,
    );
    let mut all = rig.send(now, Event::Tick);
    for seq in 1..=2 {
        all.extend(rig.store(rig.now.get() + 50, appended(seq)));
    }
    all
}

fn appended(seq: u64) -> StoreEvent {
    StoreEvent::Appended {
        seq,
        journal_len: 100,
    }
}

fn pulled_toast(rig: &Rig) -> Option<u32> {
    match rig.app.toast() {
        Some(ToastKind::Pulled(n)) => Some(*n),
        _ => None,
    }
}

#[test]
fn with_the_screen_on_the_applied_commands_show_one_toast_with_their_count() {
    let mut rig = rig(settings(true), 0, Vec::new());
    rig.app.set_utc(Some(UnixSecs::new(1_790_000_000)));
    let fx = pulled_two(&mut rig);
    assert_eq!(pulled_toast(&rig), Some(2), "{fx:?}");
    assert!(Rig::renders(&fx) > 0);
}

#[test]
fn asleep_the_commands_are_applied_and_nothing_is_shown_or_armed() {
    let mut rig = rig(settings(true), 0, Vec::new());
    rig.app.set_utc(Some(UnixSecs::new(1_790_000_000)));
    rig.advance_to(1_100 + crate::params::P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    let before = rig.app.next_deadline();
    let fx = pulled_two(&mut rig);
    assert_eq!(rig.app.toast(), None, "nothing while asleep");
    assert_eq!(Rig::renders(&fx), 0, "no frame for it");
    assert_eq!(rig.app.timers.get(Timer::Toast), None);
    assert_eq!(rig.app.next_deadline(), before, "no timer, no wake");
    assert!(
        !fx.iter().any(|e| matches!(e, Effect::SetAlarm(_))),
        "no alarm for it"
    );
    let applied = fx
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Outlet(OutletStore::Command(
                    CommandStore::Applied { .. }
                )))
            )
        })
        .count();
    assert_eq!(applied, 2, "the commands are applied all the same");
}
