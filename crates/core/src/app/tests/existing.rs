// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Send existing data** in the application: a run asks
//! the card for 50 memos, makes their lines, appends them and waits for the store's answer before it
//! asks for the next 50; it ends with its last slice, a failed append, the outlet turned off or the
//! outbox cleared, and starts only for the count it was told. The cards and the whole flow are
//! `crates/sim/tests/app_outlet_existing.rs`.

use super::outlet_phase::{loaded, orders, settings};
use super::*;
use crate::agenda::model::Agenda;
use crate::app::{Known, OutletEvent, OutletStore};
use crate::outlet::existing::SLICE;
use crate::outlet::line::Kind;
use crate::settings::SettingsChange;
use crate::web::{Ticket, WebEvent, WebReply};

const UTC: i64 = 1_790_000_000;

/// A device with `memos` recordings on the card, the outlet on, the agenda empty and loaded.
fn rig(memos: u32) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_outlet(settings());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    rig.store(450, loaded(0));
    rig.load(500, memos);
    rig.store(
        600,
        StoreEvent::AgendaLoaded {
            agenda: LoadedAgenda::new(Agenda::new()),
            seq: 0,
            journal_len: 0,
        },
    );
    rig
}

fn ask(rig: &mut Rig, t: u64, lines: u32) -> Vec<Effect> {
    rig.send(
        t,
        Event::Web(WebEvent::OutletExisting {
            ticket: Ticket::new(7),
            lines,
            audio: false,
        }),
    )
}

fn reply_of(fx: &[Effect]) -> WebReply {
    fx.iter()
        .find_map(|e| match e {
            Effect::WebReply(ticket, reply) if *ticket == Ticket::new(7) => Some(*reply),
            _ => None,
        })
        .expect("an answer")
}

/// The card's answer for the memos a `Known` order named.
fn known_for(order: &OutletStore) -> StoreEvent {
    let OutletStore::Known(ids) = order else {
        panic!("a Known order: {order:?}");
    };
    StoreEvent::Outlet(OutletEvent::Known(
        ids.iter()
            .map(|id| Known {
                id: *id,
                started: Some(UnixSecs::new(1_760_000_000 + i64::from(id.number()))),
                length_s: 20,
                bytes: 44 + 32_000 * 20,
                text_len: None,
            })
            .collect(),
    ))
}

fn written(waiting: u32) -> StoreEvent {
    StoreEvent::Outlet(OutletEvent::Written {
        jseq: 0,
        rec: 1,
        waiting,
    })
}

/// The one outlet order of a step.
fn one(fx: &[Effect]) -> OutletStore {
    let mut all = orders(fx);
    all.retain(|o| !matches!(o, OutletStore::Status));
    assert_eq!(all.len(), 1, "one order: {all:?}");
    all.remove(0)
}

#[test]
fn a_run_asks_for_fifty_memos_and_waits_for_each_answer_before_the_next() {
    let mut rig = rig(120);
    let view = rig.app.outlet_existing();
    assert!(view.ready, "{view:?}");
    assert_eq!(view.counts.recorded, 120);
    let fx = ask(&mut rig, 1_000, 120);
    assert_eq!(reply_of(&fx), WebReply::Saved);
    assert!(rig.app.outlet_existing().running);
    let asked = one(&fx);
    let OutletStore::Known(ids) = &asked else {
        panic!("{asked:?}");
    };
    assert_eq!(ids.len(), SLICE);
    assert_eq!((ids[0], ids[SLICE - 1]), (id(1), id(50)), "oldest first");

    // the card answers: 50 lines go out as one append, and nothing else until it is written
    let fx = rig.store(1_100, known_for(&asked));
    let OutletStore::Append { lines, jseq, rec } = one(&fx) else {
        panic!("an append");
    };
    assert_eq!((lines.len(), jseq, rec), (SLICE, None, None));
    assert!(lines.iter().all(|l| l.kind == Kind::MemoRecorded));
    assert!(orders(&rig.send(1_150, Event::Tick)).is_empty(), "it waits");

    let fx = rig.store(1_200, written(50));
    let second = one(&fx);
    let OutletStore::Known(ids) = &second else {
        panic!("{second:?}");
    };
    assert_eq!((ids[0], ids.len()), (id(51), SLICE));
    rig.store(1_300, known_for(&second));
    let fx = rig.store(1_400, written(100));
    let third = one(&fx);
    let OutletStore::Known(ids) = &third else {
        panic!("{third:?}");
    };
    assert_eq!((ids[0], ids[ids.len() - 1]), (id(101), id(120)));
    rig.store(1_500, known_for(&third));
    let fx = rig.store(1_600, written(120));
    assert_eq!(
        orders(&fx),
        [OutletStore::Status],
        "the run is over: the status follows"
    );
    assert!(!rig.app.outlet_existing().running);
}

#[test]
fn the_count_must_be_the_count_named() {
    let mut rig = rig(3);
    let fx = ask(&mut rig, 1_000, 4);
    assert_eq!(reply_of(&fx), WebReply::ChangedSince);
    assert!(orders(&fx).is_empty());
    assert!(!rig.app.outlet_existing().running);
}

#[test]
fn it_does_not_start_without_a_clock_or_twice() {
    // no clock: the lines would have no time
    let mut rig = rig(3);
    rig.app.set_utc(None);
    assert_eq!(reply_of(&ask(&mut rig, 1_000, 3)), WebReply::Failed);
    // a run under way is not started again
    let mut rig = self::rig(3);
    assert_eq!(reply_of(&ask(&mut rig, 1_000, 3)), WebReply::Saved);
    assert_eq!(reply_of(&ask(&mut rig, 1_100, 3)), WebReply::Failed);
}

#[test]
fn a_failed_append_ends_the_run() {
    let mut rig = rig(120);
    let asked = one(&ask(&mut rig, 1_000, 120));
    rig.store(1_100, known_for(&asked));
    let fx = rig.store(1_200, StoreEvent::Outlet(OutletEvent::Failed));
    assert!(orders(&fx).is_empty(), "nothing more is asked");
    assert!(!rig.app.outlet_existing().running);
}

#[test]
fn turning_the_outlet_off_or_clearing_the_outbox_ends_the_run() {
    let mut rig = rig(120);
    let asked = one(&ask(&mut rig, 1_000, 120));
    let mut off = settings();
    off.form.on = false;
    rig.send(
        1_050,
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(8),
            change: SettingsChange::Outlet(off.form),
        }),
    );
    rig.send(1_060, Event::SettingsWritten(Ok(())));
    assert!(!rig.app.outlet_existing().running, "OUTLET off");
    let fx = rig.store(1_100, known_for(&asked));
    assert!(orders(&fx).is_empty(), "the answer finds no run");

    let mut rig = self::rig(120);
    let asked = one(&ask(&mut rig, 1_000, 120));
    let fx = rig.send(
        1_050,
        Event::Web(WebEvent::OutletClear {
            ticket: Ticket::new(9),
        }),
    );
    assert!(!rig.app.outlet_existing().running, "Clear");
    assert!(orders(&fx)
        .iter()
        .all(|o| matches!(o, OutletStore::Clear { .. })));
    assert!(orders(&rig.store(1_100, known_for(&asked))).is_empty());
}
