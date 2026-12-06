// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `connect::moves` gives the thread up while it walks: a point every 200 tasks. One test only: the
//! hook is installed once per process.

use std::sync::atomic::{AtomicUsize, Ordering};

use nota_core::agenda::model::{Agenda, ProjectId, Source, Task, TaskBody};
use nota_core::connect::{moves, ConnSettings, ConnState, Epoch, Kind};
use nota_core::pause;
use nota_core::time::UnixSecs;

static POINTS: AtomicUsize = AtomicUsize::new(0);

fn count() {
    POINTS.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn the_walk_over_the_tasks_is_a_point_every_two_hundred() {
    assert!(pause::install(count));
    let now = UnixSecs::new(1_000);
    let epoch = Epoch::new(7).unwrap();
    let settings = ConnSettings::new(Kind::CalDav, epoch);
    let state = ConnState::new(Kind::CalDav, epoch, now);
    let mut agenda = Agenda::new();
    for _ in 0..450 {
        let title = agenda.add_text("Task").unwrap();
        agenda
            .add_task(|id| {
                Task::new(
                    id,
                    TaskBody::new(title, ProjectId::INBOX),
                    Source::Page,
                    now,
                )
            })
            .unwrap();
    }
    let before = POINTS.load(Ordering::Relaxed);
    assert!(moves(&agenda, &state, &settings).is_empty());
    assert_eq!(
        POINTS.load(Ordering::Relaxed) - before,
        3,
        "450 tasks: points at 0, 200 and 400"
    );
}
