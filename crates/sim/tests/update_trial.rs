// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The new A's trial and its healthy start in the application, in virtual time: a slot on trial arms the restart, never sleeps and drops the
//! buttons until Home (or the lock screen) is drawn and the card is mounted, then marks itself valid, cancels the timer, finishes the plan and
//! tells "Updated to Y" once; a plan that says `failed:X` is told once and X is not offered; a start without a trial only raises the data
//! generation. The real `App` and the card's files (`UpdFiles<MemVfs>`), the board's slot as `UpdHw`.

mod common;

use common::{boot, last_toast, long, toast_frames};
use nota_core::app::{Effect, Screen, TrialStep, UpdateCmd};
use nota_core::lock::input::{Pattern, Pin, Symbol};
use nota_core::lock::policy::{LockRecord, Wipe, SALT_LEN};
use nota_core::params::{K_CARD_POLL, K_DATA_GEN, P_UPD_HEALTHY};
use nota_core::update::flow::store::UpdState;
use nota_core::update::flow::trial::Notice;
use nota_core::update::plan::{Outcome, Plan, Step};
use nota_core::update::updater::{Card, File, Ota0};
use nota_core::update::version::Version;
use nota_core::view::ToastKind;
use nota_core::{Button, Millis, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::updfiles::UpdFiles;
use nota_storage::{MemVfs, Persistence};

const BASE: i64 = 1_790_000_000;
fn v(text: &str) -> Version {
    Version::parse(text).expect("version")
}

fn card() -> MemVfs {
    card_with(&[(1, common::recording_bytes(30))])
}

fn plan(step: Step) -> Plan {
    Plan::new(step, v("0.2.0"), [1; 32], v("0.1.0"), [2; 32])
}

fn put_plan(card: &MemVfs, plan: &Plan) {
    UpdFiles::new(card.clone())
        .write_plan(&plan.encode())
        .expect("the plan");
}

fn put_new(card: &MemVfs) {
    let mut files = UpdFiles::new(card.clone());
    files
        .download(true)
        .expect("a file")
        .append(&[7; 100])
        .expect("bytes");
    files.promote().expect("promote");
}

fn has_new(card: &MemVfs) -> bool {
    UpdFiles::new(card.clone())
        .len(File::New)
        .expect("a length")
        .is_some()
}

fn plan_on(card: &MemVfs) -> Option<Plan> {
    let bytes = UpdFiles::new(card.clone()).read_plan().expect("the plan")?;
    Some(Plan::decode(&bytes).expect("a plan"))
}

/// A restart of A (not a wake) at 0.2.0 on the card; `trial` puts the slot on trial.
fn world(card: Option<MemVfs>, running: &str, trial: bool) -> World {
    let mut world = World::new(boot(true, false), card);
    world.utc_at_boot = Some(UnixSecs::new(BASE));
    world.update_run = Some(v(running));
    if trial {
        world.trial_hw.set_ota0(Ota0::New);
    }
    world
}

fn run(world: &mut World, by: Millis) {
    world.start();
    world.run_for(by);
}

fn steps(world: &World) -> Vec<TrialStep> {
    world
        .effects
        .items()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Update(UpdateCmd::Trial(step)) => Some(step),
            _ => None,
        })
        .collect()
}

fn state(world: &World) -> UpdState {
    UpdState::load(&mut world.upd_kv.clone())
}

fn tried(world: &World) -> Millis {
    world.trial_hw.trial_timer().expect("an armed restart")
}

fn lock_record() -> LockRecord {
    LockRecord::setup(
        &Pattern::new(&[Symbol::A, Symbol::Both, Symbol::B, Symbol::B]),
        [7; SALT_LEN],
        &Pin::new(&[1, 3, 3, 7]).expect("a pin"),
        [9; SALT_LEN],
        Wipe::OFF,
        false,
    )
    .expect("a lock")
}

#[test]
fn a_start_without_a_trial_asks_both_steps_once_and_goes_to_sleep_as_before() {
    let mut world = world(Some(card()), "0.1.0", false);
    run(&mut world, ms(3_000));
    assert_eq!(steps(&world), [TrialStep::Boot, TrialStep::Healthy]);
    assert_eq!(world.trial_hw.trial_timer(), None);
    assert!(toast_frames(&world).is_empty());
    world.run_for(ms(120_000));
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn a_trial_marks_itself_valid_at_home_cancels_the_timer_and_finishes_the_plan() {
    let card = card();
    put_plan(&card, &plan(Step::TrialNew));
    put_new(&card);
    let mut world = world(Some(card), "0.2.0", true);
    run(&mut world, ms(4_000));
    assert_eq!(steps(&world), [TrialStep::Boot, TrialStep::Healthy]);
    assert_eq!(world.trial_hw.ota0_state(), Ota0::Valid);
    assert_eq!(world.trial_hw.trial_timer(), None);
    let done = plan_on(world.card()).expect("a plan");
    assert_eq!((done.step, done.outcome), (Step::Done, Outcome::Ok));
    assert!(!has_new(world.card()));
    assert_eq!(
        toast_frames(&world),
        [ToastKind::UpdateNotice(Notice::Updated(v("0.2.0")))]
    );
    assert_eq!(state(&world).data_gen, K_DATA_GEN);
    // proven, the device sleeps again after its idle time
    world.run_for(ms(120_000));
    assert_eq!(world.app.screen(), Screen::Standby);
}

#[test]
fn a_trial_arms_the_restart_at_the_healthy_limit_and_never_sleeps_before_it_is_valid() {
    // no card: Home is drawn but the card is not mounted, so the start is not healthy
    let mut world = world(None, "0.2.0", true);
    run(&mut world, ms(1_000));
    assert_eq!(steps(&world), [TrialStep::Boot]);
    assert_eq!(tried(&world), P_UPD_HEALTHY);
    world.run_for(ms(600_000));
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.trial_hw.ota0_state(), Ota0::New);
    assert_eq!(steps(&world), [TrialStep::Boot]);
    assert!(toast_frames(&world).is_empty());
}

#[test]
fn the_card_that_comes_later_makes_the_start_healthy() {
    let card = card();
    put_plan(&card, &plan(Step::TrialNew));
    let mut world = world(None, "0.2.0", true);
    run(&mut world, ms(1_000));
    assert_eq!(world.trial_hw.ota0_state(), Ota0::New);
    world.insert_card(card);
    world.run_for(K_CARD_POLL.saturating_add(ms(3_000)));
    assert_eq!(
        steps(&world),
        [TrialStep::Boot, TrialStep::Boot, TrialStep::Healthy]
    );
    assert_eq!(world.trial_hw.ota0_state(), Ota0::Valid);
    assert_eq!(world.trial_hw.trial_timer(), None);
    assert_eq!(
        toast_frames(&world),
        [ToastKind::UpdateNotice(Notice::Updated(v("0.2.0")))]
    );
}

#[test]
fn the_buttons_are_dropped_until_the_start_is_valid() {
    let mut world = world(None, "0.2.0", true);
    run(&mut world, ms(1_000));
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Home);
    let mut control = self::world(Some(card()), "0.2.0", false);
    run(&mut control, ms(3_000));
    long(&mut control, Button::B);
    assert_eq!(control.app.screen(), Screen::Menu);
}

#[test]
fn a_locked_device_is_healthy_at_the_lock_screen() {
    let mut world = world(Some(card()), "0.2.0", true);
    world.lock = Some(lock_record().to_raw());
    run(&mut world, ms(4_000));
    assert_eq!(world.app.screen(), Screen::Locked);
    assert_eq!(world.trial_hw.ota0_state(), Ota0::Valid);
    assert_eq!(steps(&world), [TrialStep::Boot, TrialStep::Healthy]);
    // nothing is shown over the lock screen
    assert!(toast_frames(&world).is_empty());
}

#[test]
fn a_failed_update_is_told_once_and_the_version_is_not_offered_again() {
    let card = card();
    let mut failed = plan(Step::Done);
    failed.outcome = Outcome::Failed(v("0.2.0"));
    put_plan(&card, &failed);
    let mut world = world(Some(card), "0.1.0", false);
    run(&mut world, ms(4_000));
    assert_eq!(
        toast_frames(&world),
        [ToastKind::UpdateNotice(Notice::Failed {
            failed: v("0.2.0"),
            back_on: v("0.1.0"),
        })]
    );
    assert!(state(&world).failed.contains(&v("0.2.0")));
    assert_eq!(plan_on(world.card()), None);
    let mut again = world.reboot(Persistence::Written);
    run(&mut again, ms(4_000));
    assert!(toast_frames(&again).is_empty());
    assert!(last_toast(&again).is_none());
}

#[test]
fn a_plan_cut_after_the_mark_is_finished_at_the_start() {
    let card = card();
    put_plan(&card, &plan(Step::TrialNew));
    put_new(&card);
    let mut world = world(Some(card), "0.2.0", false);
    run(&mut world, ms(4_000));
    assert_eq!(
        toast_frames(&world),
        [ToastKind::UpdateNotice(Notice::Updated(v("0.2.0")))]
    );
    assert!(!has_new(world.card()));
}

#[test]
fn a_stale_plan_is_removed_quietly() {
    let card = card();
    put_plan(&card, &plan(Step::CopyNew));
    let mut world = world(Some(card), "0.1.0", false);
    run(&mut world, ms(4_000));
    assert_eq!(plan_on(world.card()), None);
    assert!(toast_frames(&world).is_empty());
}
