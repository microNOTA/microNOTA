// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The owner's install in the sessions, in virtual time: the start from the `UPDATE` card joins like Check now and the radio goes down
//! after the thread's answer, the page's start in web mode keeps web mode and its station, a recording during the download halts it and
//! the session it queues waits for the thread, and a session never overlaps the thread's TLS client. The real `App`, the sim's `tx` and
//! `net`, `FakeReleases`, and the install thread as `InstallScript` (the job itself is `update_install_job.rs`).

mod common;

use common::outlet::web_on_home;
use common::{boot, uploads, KEY};
use nota_core::app::Effect;
use nota_core::nav::Screen;
use nota_core::settings::tree::{self, SettingsLevel};
use nota_core::time::UnixSecs;
use nota_core::update::flow::install::{Ended, Stop};
use nota_core::update::flow::ports::{FetchError, Phase};
use nota_core::update::job::{InstallEnd, Pick, RunEvent, Want};
use nota_core::update::version::Version;
use nota_core::view::{SettingKey, ToastKind, ViewModel};
use nota_core::web::{NetCmd, Ticket, WebEvent, WebReply};
use nota_core::Button;
use nota_sim::{card_with, home, ms, InstallScript, Radio, UpdateJobLog, World};

const BASE: i64 = 1_790_000_000;

fn version(text: &str) -> Version {
    Version::parse(text).expect("version")
}

/// A device on 0.1.0 with 0.2.0 on the fake GitHub, the clock set, the home network in range; Check now has found the release.
fn rig() -> World {
    rig_with(false)
}

/// As [`rig`], with `TRANSCRIBE` on or off.
fn rig_with(transcribe: bool) -> World {
    let card = card_with(&[(1, common::recording_bytes(30))]);
    let mut world = World::new(boot(true, true), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(transcribe)
        .with_api_key(KEY)
        .with_organise(false);
    world.utc_at_boot = Some(UnixSecs::new(BASE));
    world.update_run = Some(version("0.1.0"));
    world.releases.publish("v0.2.0", false).expect("a tag");
    world.start();
    world.run_for(ms(2_000));
    world.request(WebEvent::UpdateCheck {
        ticket: Ticket::new(1),
    });
    world.run_for(ms(30_000));
    let parts = world.app.update_parts().expect("the update state");
    assert!(parts.flow.offers(parts.running).release.is_some());
    assert_eq!(world.net.radio(), Radio::Off);
    world
}

/// Settings, `UPDATE ›` and B long on it.
fn open_card(world: &mut World) {
    if world.app.screen() == Screen::Standby {
        common::short(world, Button::A);
        world.run_for(ms(3_000));
    }
    common::open_settings(world);
    let rows = tree::rows(
        SettingsLevel::Top,
        &world.app.ui_settings(),
        world.app.settings_present(),
    );
    let at = rows
        .iter()
        .position(|k| *k == SettingKey::Update)
        .expect("the row");
    for _ in 0..at {
        common::short(world, Button::B);
    }
    common::long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::Update);
}

/// A short on the card, the question, YES.
fn start(world: &mut World) {
    common::short(world, Button::A);
    assert!(matches!(
        common::last_frame(world),
        ViewModel::InstallDialog(_)
    ));
    common::short(world, Button::A);
}

fn installs(world: &World) -> Vec<Want> {
    world
        .update_jobs
        .iter()
        .filter_map(|job| match job {
            UpdateJobLog::Install(want, _) => Some(want.clone()),
            _ => None,
        })
        .collect()
}

fn assert_clean(world: &World) {
    assert_eq!(world.tls.overlaps(), 0, "one client at a time");
    assert_eq!(
        world.tls.stopped_under(),
        0,
        "the radio never stops under a client"
    );
    assert_eq!(world.tls.now(), 0, "every client is dropped");
}

fn starts_of(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Net(NetCmd::StartSync { .. })))
        .count()
}

#[test]
fn the_start_joins_like_check_now_runs_the_thread_and_the_radio_goes_down_after_its_answer() {
    let mut world = rig();
    open_card(&mut world);
    let joins = starts_of(&world);
    start(&mut world);
    assert_eq!(world.app.screen(), Screen::UpdateRun);
    world.run_for(ms(30_000));
    assert_eq!(starts_of(&world), joins + 1, "one join for the download");
    assert_eq!(installs(&world), [Want::Release(version("0.2.0"))]);
    assert!(
        matches!(common::last_frame(&world), ViewModel::UpdateRun(ref v) if v.phase == Phase::HandingOver),
        "the hand-over is on the panel when the board would restart"
    );
    assert_eq!(world.net.radio(), Radio::Off, "after the answer");
    assert_clean(&world);
}

#[test]
fn the_pages_start_in_web_mode_runs_over_the_web_stations_and_keeps_web_mode() {
    let mut world = rig();
    web_on_home(&mut world);
    world.run_for(ms(20_000));
    let joins = starts_of(&world);
    world.request(WebEvent::UpdateStart {
        ticket: Ticket::new(20),
        pick: Pick::Release(version("0.2.0")),
    });
    world.run_for(ms(30_000));
    assert_eq!(world.reply_to(Ticket::new(20)), Some(WebReply::Saved));
    assert_eq!(installs(&world), [Want::Release(version("0.2.0"))]);
    assert_eq!(starts_of(&world), joins, "no join of its own");
    assert_eq!(
        world.net.radio(),
        Radio::Station,
        "web mode keeps the radio"
    );
    assert!(world.app.web().is_on());
    assert_clean(&world);
}

#[test]
fn the_pages_start_is_refused_for_a_pick_the_device_does_not_hold() {
    let mut world = rig();
    web_on_home(&mut world);
    // no file on the card, no kept version
    for (n, pick) in [Pick::Card, Pick::Previous].into_iter().enumerate() {
        let ticket = Ticket::new(21 + n as u32);
        world.request(WebEvent::UpdateStart { ticket, pick });
        world.run_for(ms(2_000));
        assert_eq!(world.reply_to(ticket), Some(WebReply::Failed));
    }
    assert!(installs(&world).is_empty());
}

/// The owner's recording gesture halts the download; the recording is made; the session it queues waits for the thread's answer.
#[test]
fn a_recording_during_the_download_halts_it_and_the_session_waits_for_the_thread() {
    let mut world = rig_with(true);
    world.install_script = InstallScript {
        step: ms(6_000),
        ..InstallScript::default()
    };
    open_card(&mut world);
    start(&mut world);
    world.run_for(ms(12_000));
    assert_eq!(installs(&world).len(), 1);
    // A long on the run screen: the recording starts at once
    common::long(&mut world, Button::A);
    assert!(
        matches!(world.app.screen(), Screen::RecStarting | Screen::Recording),
        "{:?}",
        world.app.screen()
    );
    let claim = world
        .update_jobs
        .iter()
        .find_map(|j| match j {
            UpdateJobLog::Install(_, claim) => Some(claim.clone()),
            _ => None,
        })
        .expect("the claim");
    assert!(claim.halted());
    world.run_for(ms(3_000));
    common::stop_recording(&mut world);
    world.run_for(ms(120_000));
    assert!(
        common::toast_frames(&world)
            .iter()
            .all(|t| !matches!(t, ToastKind::UpdatePaused(_))),
        "nothing is said over the recording: {:?}",
        common::toast_frames(&world)
    );
    assert_eq!(
        uploads(&world).len(),
        1,
        "the memo was sent after the thread ended"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_clean(&world);
}

#[test]
fn stop_ends_the_run_with_the_owners_toast_and_the_radio_goes_down() {
    let mut world = rig();
    world.install_script = InstallScript {
        step: ms(6_000),
        ..InstallScript::default()
    };
    open_card(&mut world);
    start(&mut world);
    world.run_for(ms(14_000));
    common::short(&mut world, Button::B);
    world.run_for(ms(20_000));
    assert_eq!(world.app.screen(), Screen::Update);
    assert!(common::toast_frames(&world).contains(&ToastKind::UpdatePaused(Stop::Owner)));
    assert_eq!(world.net.radio(), Radio::Off);
    assert_clean(&world);
}

#[test]
fn a_refused_image_is_said_and_the_radio_goes_down() {
    let mut world = rig();
    world.install_script = InstallScript {
        events: vec![
            RunEvent::Phase(Phase::Downloading),
            RunEvent::Phase(Phase::Checking),
        ],
        end: InstallEnd::Ended(Ended::Refused(
            nota_core::update::check::Refusal::BadSignature,
        )),
        step: ms(1_000),
    };
    open_card(&mut world);
    start(&mut world);
    world.run_for(ms(30_000));
    assert_eq!(world.app.screen(), Screen::Update);
    assert!(common::toast_frames(&world)
        .iter()
        .any(|t| matches!(t, ToastKind::UpdateRefused { .. })));
    assert_eq!(world.net.radio(), Radio::Off);
    assert_clean(&world);
}

#[test]
fn a_device_without_a_network_in_range_pauses_offline() {
    let mut world = rig();
    world.net.in_range.clear();
    open_card(&mut world);
    start(&mut world);
    world.run_for(ms(40_000));
    assert_eq!(world.app.screen(), Screen::Update);
    assert!(common::toast_frames(&world)
        .contains(&ToastKind::UpdatePaused(Stop::Net(FetchError::Unreachable))));
    assert!(installs(&world).is_empty());
    assert_eq!(world.net.radio(), Radio::Off);
}
