// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! B, the updater's machine: the updater's table row by row, the re-check before the first erase, the tries, the last resort, a
//! malformed `PLAN.TXT`, and a power cut before and after every operation of four whole updates: each leaves a device that starts,
//! ends where the uncut run ends and repeats at most one step. `UpdHw` is the sim's flash, `otadata`, card, power and panel.

use std::collections::BTreeMap;

use nota_core::params::P_UPD_TRIES;
use nota_core::update::check::Refusal;
use nota_core::update::plan::{Outcome, Plan, Step};
use nota_core::update::updater::{File, Need, Ota0, Screen, Wake};
use nota_core::update::version::Version;
use nota_sim::updater::images::{Image, Signer};
use nota_sim::updater::{Boot, Cut, Setup, Slot, UpdHw, Write, ALLOWED};

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn old() -> Image {
    Image::of("0.1.0")
}

fn new() -> Image {
    Image::of("0.2.0")
}

fn all_healthy(_: &Version) -> bool {
    true
}

fn new_fails(version: &Version) -> bool {
    *version != v("0.2.0")
}

fn none_healthy(_: &Version) -> bool {
    false
}

/// A running old A, the download and the kept old image on the card, `copy-new` in the plan, B the boot target.
fn handed_over() -> UpdHw {
    let hw = UpdHw::new();
    hw.install_a(&old());
    hw.hand_over(&new(), &old());
    hw
}

fn plan_lines(writes: &[Write]) -> Vec<Plan> {
    writes
        .iter()
        .filter_map(|w| match w {
            Write::Plan(line) => Plan::decode(line).ok(),
            _ => None,
        })
        .collect()
}

fn steps(writes: &[Write]) -> Vec<(Step, u32)> {
    plan_lines(writes)
        .iter()
        .map(|p| (p.step, p.tries))
        .collect()
}

fn erases(writes: &[Write]) -> usize {
    writes
        .iter()
        .filter(|w| matches!(w, Write::Erase(_)))
        .count()
}

/// The progress screens of one copy of `len` bytes in 4 KiB pieces: the bar at 0, then once for every new tenth written.
fn bars(len: u32, from: &str, to: &str, back: bool) -> Vec<Screen> {
    let mut done = vec![0u8];
    for at in (0..len).step_by(4096) {
        let written = u64::from((at + 4096).min(len));
        let tenths = u8::try_from(written * 10 / u64::from(len)).unwrap();
        if done.last() != Some(&tenths) {
            done.push(tenths);
        }
    }
    done.into_iter()
        .map(|done| Screen::Installing {
            from: v(from),
            to: v(to),
            back,
            done,
        })
        .collect()
}

#[test]
fn a_good_update_is_one_copy_one_plan_line_and_the_boot_choice() {
    let hw = handed_over();
    let setup = Setup::default();
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &all_healthy),
        Boot::A(v("0.2.0"))
    );
    assert!(hw.flash_holds(&new()));
    let writes = hw.writes();
    let image_len = new().bytes().len() as u32;
    let mut expect = vec![
        Write::MarkUpdaterValid,
        Write::InvalidateOta0,
        Write::Erase(image_len),
    ];
    for at in (0..image_len).step_by(4096) {
        expect.push(Write::FlashWrite {
            offset: at,
            len: 4096.min((image_len - at) as usize),
        });
    }
    expect.push(Write::Plan(plan_lines(&writes)[0].encode()));
    expect.push(Write::BootOta0);
    assert_eq!(writes, expect);
    assert_eq!(steps(&writes), vec![(Step::TrialNew, 1)]);
    let done = hw.plan().unwrap();
    assert_eq!((done.step, done.outcome), (Step::Done, Outcome::Ok));
    assert_eq!(hw.restarts(), 1);
    assert!(hw.failed().is_empty());
    assert_eq!(
        hw.screens(),
        bars(image_len, "0.1.0", "0.2.0", false),
        "the bar fills with the pieces written"
    );
    assert!(hw.file(File::Old).is_some(), "the previous version stays");
}

#[test]
fn a_new_version_that_fails_its_trial_is_replaced_by_the_old_one_and_marked_failed() {
    let hw = handed_over();
    let setup = Setup::default();
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &new_fails),
        Boot::A(v("0.1.0"))
    );
    assert!(hw.flash_holds(&old()));
    assert_eq!(hw.failed(), vec![v("0.2.0")]);
    let done = hw.plan().unwrap();
    assert_eq!(done.step, Step::Done);
    assert_eq!(
        done.outcome,
        Outcome::Failed(v("0.2.0")),
        "A shows 'Update to 0.2.0 failed' once"
    );
    assert_eq!(
        steps(&hw.writes()),
        vec![(Step::TrialNew, 1), (Step::CopyOld, 0), (Step::TrialOld, 1)]
    );
    assert!(hw.screens().contains(&Screen::Installing {
        from: v("0.2.0"),
        to: v("0.1.0"),
        back: true,
        done: 0
    }));
}

#[test]
fn when_the_old_version_fails_too_b_sleeps_and_never_repeats_on_its_own() {
    let hw = handed_over();
    let setup = Setup::default();
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &none_healthy),
        Boot::Asleep(Need::PutFile)
    );
    let plan = hw.plan().unwrap();
    assert_eq!(plan.step, Step::Stuck);
    assert_eq!(plan.outcome, Outcome::Failed(v("0.2.0")));
    let before = hw.writes();
    let sleeps = hw.sleeps();
    // A power-up, a restart: B only shows the screen again.
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &none_healthy),
        Boot::Asleep(Need::PutFile)
    );
    assert_eq!(hw.writes()[before.len()..], [Write::MarkUpdaterValid]);
    assert_eq!(hw.sleeps(), sleeps + 1);
    assert_eq!(erases(&hw.writes()), 2, "one copy of each image");
}

#[test]
fn a_trial_whose_image_is_not_aborted_is_set_to_boot_again() {
    // The cut came after the trial line and before the boot choice: ota_0 is whole and was never started.
    for state in [Ota0::Empty, Ota0::New, Ota0::Valid] {
        let hw = UpdHw::new();
        hw.put_flash_image(&new());
        hw.set_ota0(state);
        hw.put_file(File::New, &new().bytes());
        hw.put_file(File::Old, &old().bytes());
        hw.set_plan(
            &Plan::new(
                Step::TrialNew,
                v("0.2.0"),
                new().sha256(),
                v("0.1.0"),
                old().sha256(),
            )
            .with(Step::TrialNew, 1),
        );
        assert_eq!(
            hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
            Boot::A(v("0.2.0")),
            "ota_0 {state:?}"
        );
        assert!(hw.failed().is_empty(), "ota_0 {state:?}");
        assert_eq!(erases(&hw.writes()), 0);
    }
}

#[test]
fn a_trial_of_the_old_version_that_aborted_is_the_last_resort() {
    let hw = UpdHw::new();
    hw.put_flash_image(&old());
    hw.set_ota0(Ota0::Aborted);
    hw.put_file(File::Old, &old().bytes());
    let plan = Plan::new(
        Step::TrialOld,
        v("0.2.0"),
        new().sha256(),
        v("0.1.0"),
        old().sha256(),
    );
    hw.set_plan(&plan);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::Asleep(Need::PutFile)
    );
    assert_eq!(hw.plan().unwrap().step, Step::Stuck);
}

#[test]
fn b_tries_an_image_at_most_p_upd_tries_times() {
    // Every flash write fails: each image is copied P_UPD_TRIES times, the new one first, then the old one, then the last resort.
    let hw = handed_over();
    hw.fail_flash_writes(1000);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::Asleep(Need::PutFile)
    );
    let tries = P_UPD_TRIES;
    assert_eq!(erases(&hw.writes()), 2 * tries as usize);
    assert_eq!(
        steps(&hw.writes()),
        vec![
            (Step::CopyNew, 1),
            (Step::CopyNew, 2),
            (Step::CopyOld, 0),
            (Step::CopyOld, 1),
            (Step::CopyOld, 2),
            (Step::Stuck, 0),
        ]
    );
    assert_eq!(hw.failed(), vec![v("0.2.0")]);
}

#[test]
fn a_failed_copy_is_tried_again_and_the_trial_carries_the_count() {
    let hw = handed_over();
    hw.fail_flash_writes(1);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::A(v("0.2.0"))
    );
    assert_eq!(
        steps(&hw.writes()),
        vec![(Step::CopyNew, 1), (Step::TrialNew, 2)]
    );
    assert!(hw.failed().is_empty());
}

fn assert_refused_before_any_erase(bad: &Image, setup: &Setup) {
    let hw = UpdHw::new();
    hw.install_a(&old());
    hw.hand_over(bad, &old());
    assert_eq!(
        hw.power_up(setup, Wake::Power, &all_healthy),
        Boot::A(v("0.1.0"))
    );
    let writes = hw.writes();
    assert!(
        writes.iter().all(|w| !matches!(
            w,
            Write::Erase(_) | Write::InvalidateOta0 | Write::FlashWrite { .. }
        )),
        "the refusal comes before the first erase: {writes:?}"
    );
    assert_eq!(hw.failed(), vec![bad.version()]);
    assert!(hw.flash_holds(&old()));
    let plan = hw.plan().unwrap();
    assert_eq!(
        (plan.step, plan.outcome),
        (Step::Done, Outcome::Failed(bad.version()))
    );
}

#[test]
fn an_image_that_fails_the_check_never_reaches_the_flash() {
    let stranger = Image::of("0.2.0").signed_by(Signer(9));
    assert_refused_before_any_erase(&stranger, &Setup::default());
    let board = Image::of("0.2.0").for_board("other-board");
    assert_refused_before_any_erase(&board, &Setup::default());
    let mut data = Image::of("0.2.0");
    data.data_gen = 0;
    assert_refused_before_any_erase(&data, &Setup::default());
}

#[test]
fn a_new_file_that_is_not_the_image_of_the_plan_is_not_copied() {
    let hw = handed_over();
    hw.damage_file(File::New, 700);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::A(v("0.1.0"))
    );
    assert_eq!(erases(&hw.writes()), 0);
    assert_eq!(hw.failed(), vec![v("0.2.0")]);
}

#[test]
fn a_missing_new_file_leaves_the_running_a_alone_and_with_no_old_one_either_it_is_the_last_resort()
{
    let hw = handed_over();
    hw.remove_file(File::New);
    hw.remove_file(File::Old);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::A(v("0.1.0"))
    );
    assert_eq!(erases(&hw.writes()), 0, "nothing was erased");
    // ota_0 was erased by an earlier copy and the old file is gone: nothing can start.
    let hw = handed_over();
    hw.set_ota0(Ota0::Aborted);
    hw.remove_file(File::New);
    hw.remove_file(File::Old);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::Asleep(Need::PutFile)
    );
    assert_eq!(erases(&hw.writes()), 0);
}

#[test]
fn without_the_card_b_asks_for_it_and_boots_a_valid_a() {
    let hw = UpdHw::new();
    hw.set_card_present(false);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::Asleep(Need::InsertCard)
    );
    assert!(hw.screens().contains(&Screen::LastResort {
        need: Need::InsertCard,
        refused: None
    }));
    let hw = handed_over();
    hw.set_card_present(false);
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Power, &all_healthy),
        Boot::A(v("0.1.0")),
        "no plan can be read: ota_0 holds a valid image, so it boots"
    );
}

#[test]
fn no_plan_boots_a_valid_ota0_and_sleeps_on_an_empty_or_aborted_one() {
    for (state, boots) in [
        (Ota0::Valid, true),
        (Ota0::New, true),
        (Ota0::Aborted, false),
        (Ota0::Empty, false),
    ] {
        let hw = UpdHw::new();
        hw.put_flash_image(&old());
        hw.set_ota0(state);
        let boot = hw.power_up(&Setup::default(), Wake::Power, &all_healthy);
        if boots {
            assert_eq!(boot, Boot::A(v("0.1.0")), "{state:?}");
        } else {
            assert_eq!(boot, Boot::Asleep(Need::PutFile), "{state:?}");
        }
    }
}

#[test]
fn a_good_file_on_the_card_is_installed_at_a_press_and_not_at_a_power_up() {
    let hw = UpdHw::new();
    hw.put_file(File::Firmware, &new().bytes());
    let setup = Setup::default();
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &all_healthy),
        Boot::Asleep(Need::PutFile)
    );
    assert_eq!(erases(&hw.writes()), 0);
    assert_eq!(
        hw.power_up(&setup, Wake::Button, &all_healthy),
        Boot::A(v("0.2.0"))
    );
    assert!(hw.flash_holds(&new()));
    assert!(
        hw.file(File::Firmware).is_none(),
        "the file moved to NEW.BIN"
    );
    assert_eq!(
        steps(&hw.writes()),
        vec![(Step::CopyNew, 0), (Step::TrialNew, 1)]
    );
}

#[test]
fn a_refused_file_is_left_on_the_card_with_its_reason() {
    let hw = UpdHw::new();
    hw.put_file(
        File::Firmware,
        &Image::of("0.2.0").signed_by(Signer(9)).bytes(),
    );
    assert_eq!(
        hw.power_up(&Setup::default(), Wake::Button, &all_healthy),
        Boot::Asleep(Need::PutFile)
    );
    assert!(hw.screens().contains(&Screen::LastResort {
        need: Need::PutFile,
        refused: Some(Refusal::UnknownKey)
    }));
    assert!(hw.file(File::Firmware).is_some());
    assert!(hw
        .writes()
        .iter()
        .all(|w| matches!(w, Write::MarkUpdaterValid)));
}

#[test]
fn a_file_put_on_a_stuck_device_keeps_the_old_version_as_the_way_back() {
    let hw = handed_over();
    let setup = Setup::default();
    assert_eq!(
        hw.power_up(&setup, Wake::Power, &none_healthy),
        Boot::Asleep(Need::PutFile)
    );
    let third = Image::of("0.3.0");
    hw.put_file(File::Firmware, &third.bytes());
    assert_eq!(
        hw.power_up(&setup, Wake::Button, &only_the_old_one_is_healthy),
        Boot::A(v("0.1.0"))
    );
    assert_eq!(hw.failed(), vec![v("0.2.0"), v("0.3.0")]);
}

fn only_the_old_one_is_healthy(version: &Version) -> bool {
    version.to_string() == "0.1.0"
}

#[test]
fn a_malformed_plan_never_stops_the_device_from_starting() {
    let good = handed_over().plan_bytes().unwrap();
    let mut runs = 0;
    for at in 0..good.len() {
        for byte in [0x00, b'|', b'x', 0xFF, b'9'] {
            let mut bytes = good.clone();
            bytes[at] = byte;
            let hw = handed_over();
            hw.set_plan_bytes(&bytes);
            let boot = hw.power_up(&Setup::default(), Wake::Power, &all_healthy);
            assert!(
                matches!(boot, Boot::A(_) | Boot::Asleep(_)),
                "{bytes:?}: {boot:?}"
            );
            assert!(hw.writes().iter().all(|w| ALLOWED.contains(&w.place())));
            runs += 1;
        }
    }
    for cut in 0..good.len() {
        let hw = handed_over();
        hw.set_plan_bytes(&good[..cut]);
        let boot = hw.power_up(&Setup::default(), Wake::Power, &all_healthy);
        assert!(
            matches!(boot, Boot::A(_) | Boot::Asleep(_)),
            "cut at {cut}: {boot:?}"
        );
        runs += 1;
    }
    assert!(runs > 300);
}

/// One update from its start to the end: what each sweep runs.
struct Scenario {
    name: &'static str,
    make: fn() -> UpdHw,
    setup: Setup,
    wake: Wake,
    healthy: fn(&Version) -> bool,
    good: Vec<Image>,
}

fn adoption() -> UpdHw {
    let hw = UpdHw::new();
    hw.put_flash_image(&old());
    hw.set_ota0(Ota0::Aborted);
    hw.put_file(File::Firmware, &new().bytes());
    hw
}

fn refused_new() -> UpdHw {
    let hw = UpdHw::new();
    hw.install_a(&old());
    hw.hand_over(&Image::of("0.2.0").signed_by(Signer(9)), &old());
    hw
}

fn without_old() -> UpdHw {
    let hw = handed_over();
    hw.remove_file(File::Old);
    hw
}

fn scenarios() -> Vec<Scenario> {
    let both = vec![old(), new()];
    vec![
        Scenario {
            name: "a good update",
            make: handed_over,
            setup: Setup::default(),
            wake: Wake::Power,
            healthy: all_healthy,
            good: both.clone(),
        },
        Scenario {
            name: "the trial fails",
            make: handed_over,
            setup: Setup::default(),
            wake: Wake::Power,
            healthy: new_fails,
            good: both.clone(),
        },
        Scenario {
            name: "the owner's file",
            make: adoption,
            setup: Setup::default(),
            wake: Wake::Button,
            healthy: all_healthy,
            good: both.clone(),
        },
        Scenario {
            name: "a refused download",
            make: refused_new,
            setup: Setup::default(),
            wake: Wake::Power,
            healthy: all_healthy,
            good: both.clone(),
        },
        Scenario {
            name: "no old file, the trial fails",
            make: without_old,
            setup: Setup::default(),
            wake: Wake::Power,
            healthy: new_fails,
            good: both,
        },
    ]
}

fn kinds(writes: &[Write]) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for w in writes {
        let name = match w {
            Write::MarkUpdaterValid => "mark-valid",
            Write::InvalidateOta0 => "invalidate",
            Write::Erase(_) => "erase",
            Write::FlashWrite { .. } => "flash-write",
            Write::BootOta0 => "boot",
            Write::Plan(_) => "plan",
            Write::AdoptFirmware => "adopt",
            Write::MarkFailed(_) => "mark-failed",
        };
        *out.entry(name).or_insert(0) += 1;
    }
    out
}

#[test]
fn a_power_cut_before_and_after_every_operation_leaves_a_device_that_starts() {
    let mut seen_places = Vec::new();
    for s in scenarios() {
        let clean = (s.make)();
        let clean_boot = clean.power_up(&s.setup, s.wake, &s.healthy);
        let clean_writes = clean.writes();
        let n = clean.ops();
        assert!(n >= 4, "{}: {n} operations", s.name);
        let chunks = new().bytes().len().div_ceil(4096);
        let good: Vec<&Image> = s.good.iter().collect();
        let mut cut_runs = 0;
        for k in 0..n {
            for cut in [Cut::Before(k), Cut::After(k)] {
                let hw = (s.make)();
                hw.cut(cut);
                let first = hw.power_up(&s.setup, s.wake, &s.healthy);
                assert_eq!(
                    first,
                    Boot::Cut,
                    "{}: {cut:?} ended the first power-up as {first:?}",
                    s.name
                );
                assert!(
                    hw.startable(&good),
                    "{}: {cut:?} left a device that cannot start",
                    s.name
                );
                let last = hw.settle(&s.setup, s.wake, &s.healthy);
                assert_eq!(last, clean_boot, "{}: {cut:?}", s.name);
                assert_eq!(hw.failed(), clean.failed(), "{}: {cut:?}", s.name);
                assert_eq!(hw.plan(), clean.plan(), "{}: {cut:?}", s.name);
                assert_eq!(hw.boot_slot(), clean.boot_slot(), "{}: {cut:?}", s.name);
                assert_eq!(hw.ota0_state(), clean.ota0_state(), "{}: {cut:?}", s.name);
                let (cut_kinds, clean_kinds) = (kinds(&hw.writes()), kinds(&clean_writes));
                for (kind, count) in &cut_kinds {
                    let slack = if *kind == "flash-write" { chunks } else { 1 };
                    let base = clean_kinds.get(kind).copied().unwrap_or(0);
                    assert!(
                        *count <= base + slack,
                        "{}: {cut:?} repeated more than one step: {kind} {count} against {base}",
                        s.name
                    );
                }
                seen_places.extend(hw.writes().iter().map(Write::place));
                cut_runs += 1;
            }
        }
        assert_eq!(cut_runs, 2 * n);
        seen_places.extend(clean_writes.iter().map(Write::place));
    }
    for place in &seen_places {
        assert!(ALLOWED.contains(place), "B wrote to {place:?}");
    }
    for place in ALLOWED {
        assert!(
            seen_places.contains(&place),
            "no scenario wrote to {place:?}"
        );
    }
}

#[test]
fn the_sweep_sees_the_boot_slot_flip_only_after_a_complete_copy() {
    // The one window where ota_0 is the boot target is after the read-back: at every cut of a clean update the flash is whole when
    // it is the boot target.
    let s = &scenarios()[0];
    let clean = (s.make)();
    clean.power_up(&s.setup, s.wake, &s.healthy);
    for k in 0..clean.ops() {
        for cut in [Cut::Before(k), Cut::After(k)] {
            let hw = (s.make)();
            hw.cut(cut);
            hw.power_up(&s.setup, s.wake, &s.healthy);
            if hw.boot_slot() == Slot::Ota0 && hw.ota0_state() == Ota0::New {
                assert!(hw.flash_holds(&new()), "{cut:?}");
            }
        }
    }
}
