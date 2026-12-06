// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `connect::waiting` gives the thread up while it walks: a point every 200 items, so a full
//! agenda cannot starve the idle task. One test only: the hook is installed once per process.

use std::sync::atomic::{AtomicUsize, Ordering};

use nota_core::agenda::model::{Agenda, Event, Source};
use nota_core::connect::{waiting, ConnSettings, ConnState, Epoch, Kind, Slot};
use nota_core::pause;
use nota_core::time::UnixSecs;

static POINTS: AtomicUsize = AtomicUsize::new(0);

fn count() {
    POINTS.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn the_walk_over_the_agenda_is_a_point_every_two_hundred_items() {
    assert!(pause::install(count));
    let now = UnixSecs::new(1_000);
    let epoch = Epoch::new(7).unwrap();
    let settings = ConnSettings::new(Kind::CalDav, epoch);
    let state = ConnState::new(Kind::CalDav, epoch, now);
    let mut agenda = Agenda::new();
    for _ in 0..450 {
        let title = agenda.add_text("Event").unwrap();
        agenda
            .add_event(|id| Event::new(id, title, Source::Page, now))
            .unwrap();
    }
    let before = POINTS.load(Ordering::Relaxed);
    waiting(&agenda, &state, &settings, Slot::Cal);
    assert_eq!(
        POINTS.load(Ordering::Relaxed) - before,
        2,
        "450 events: points at 200 and 400"
    );
}
