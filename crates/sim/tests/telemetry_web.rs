// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file

//! The telemetry session counts web mode time by the real application's icon: the core `Session` is
//! fed from the sim world the way the executor feeds it.

mod common;

use common::*;
use nota_core::app::BootInfo;
use nota_core::params::P_WEB_IDLE;
use nota_core::telemetry::{Line, Session};
use nota_core::web::WebState;
use nota_core::WakeReason;
use nota_sim::{ms, World};

/// Runs the world for `by_ms`, looking at the icon every 50 ms.
fn watch(world: &mut World, session: &mut Session, by_ms: u64) {
    for _ in 0..by_ms / 50 {
        world.run_for(ms(50));
        session.web(world.now(), world.app.web().icon());
    }
}

fn line(world: &World, session: &Session) -> Line {
    session.line(world.now(), None, 0, None)
}

#[test]
fn home_network_time_runs_from_the_start_to_the_idle_close() {
    let mut world = device(true, true);
    let mut session = Session::new(1, WakeReason::PowerOn);
    combo(&mut world);
    session.web(world.now(), world.app.web().icon());
    watch(&mut world, &mut session, P_WEB_IDLE.get() + 5_000);
    assert_eq!(world.app.web().state(), WebState::Off);
    let line = line(&world, &session);
    assert!(
        (295..=300).contains(&line.web_home_s),
        "home {} s",
        line.web_home_s
    );
    assert_eq!(line.web_ap_s, 0);
}

#[test]
fn nothing_counts_after_web_mode_ended() {
    let mut world = device(true, true);
    let mut session = Session::new(1, WakeReason::PowerOn);
    combo(&mut world);
    watch(&mut world, &mut session, P_WEB_IDLE.get() + 5_000);
    let before = line(&world, &session);
    watch(&mut world, &mut session, 120_000);
    let after = line(&world, &session);
    assert_eq!(after.web_home_s, before.web_home_s);
    assert_eq!(after.web_ap_s, before.web_ap_s);
}

#[test]
fn setup_mode_counts_as_hotspot_time() {
    let boot = BootInfo {
        wake: nota_core::app::Wake::PowerOn,
        ..boot(false, true)
    };
    let mut world = World::new(boot, Some(nota_sim::card_with(&[])));
    let mut session = Session::new(1, WakeReason::PowerOn);
    world.start();
    session.web(world.now(), world.app.web().icon());
    watch(&mut world, &mut session, 60_000);
    assert!(matches!(world.app.web().state(), WebState::Hotspot(_)));
    let line = line(&world, &session);
    assert!(
        (58..=60).contains(&line.web_ap_s),
        "hotspot {} s",
        line.web_ap_s
    );
    assert_eq!(line.web_home_s, 0);
}

#[test]
fn a_session_that_never_opens_web_mode_counts_none() {
    let mut world = device(true, false);
    let mut session = Session::new(1, WakeReason::ButtonA);
    watch(&mut world, &mut session, 20_000);
    let line = line(&world, &session);
    assert_eq!((line.web_home_s, line.web_ap_s, line.req), (0, 0, 0));
}
