// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The yield point of the long passes: the firmware installs one function and every
//! read or write of a `Packed` record calls it, so a pass over a full list can give the thread up.
//! One test only: the hook is installed once per process.

use std::sync::atomic::{AtomicUsize, Ordering};

use nota_core::packed::Packed;
use nota_core::pause;

static POINTS: AtomicUsize = AtomicUsize::new(0);

fn count() {
    POINTS.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn every_packed_record_is_a_point_of_the_long_pass() {
    let rows: Vec<u32> = (0..50).collect();
    let before = POINTS.load(Ordering::Relaxed);
    let list = Packed::from_slice(&rows).expect("packs");
    assert_eq!(
        POINTS.load(Ordering::Relaxed),
        before,
        "nothing installed yet"
    );

    assert!(pause::install(count));
    assert!(!pause::install(count), "the first one stays");

    let list = Packed::from_slice(&rows).unwrap_or(list);
    assert_eq!(POINTS.load(Ordering::Relaxed), 50, "a push is a point");
    let read: Vec<u32> = list.iter().map(|row| row.expect("reads")).collect();
    assert_eq!(read, rows);
    assert_eq!(POINTS.load(Ordering::Relaxed), 100, "a read is a point");
}
