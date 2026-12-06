// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The password hash gives the thread up while it iterates: one point per iteration, so the device lock's
//! check on a worker cannot starve the idle task. One test only: the hook is installed once per process.

use std::sync::atomic::{AtomicUsize, Ordering};

use nota_core::auth::hash::pbkdf2_sha256;
use nota_core::pause;

static POINTS: AtomicUsize = AtomicUsize::new(0);

fn count() {
    POINTS.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn every_iteration_of_the_hash_is_a_point() {
    assert!(pause::install(count));
    let before = POINTS.load(Ordering::Relaxed);
    let hash = pbkdf2_sha256(b"password", b"salt", 250);
    assert_eq!(POINTS.load(Ordering::Relaxed) - before, 250);
    assert_eq!(hash, pbkdf2_sha256(b"password", b"salt", 250));
}
