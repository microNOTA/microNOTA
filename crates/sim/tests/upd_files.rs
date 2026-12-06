// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! B over the real card files: A's side of the hand-over written with `nota_storage::updfiles::UpdFiles` on a `MemVfs` (the download
//! in pieces, the promote, `OLD.BIN` with its read-back, `PLAN.TXT`), then B's machine reading those files through the same type,
//! with the power cut at every state change of the card during B's run. The flash, `otadata`, power and panel are the sim's `UpdHw`.

use nota_core::params::K_BOARD_ID;
use nota_core::update::check::Expect;
use nota_core::update::plan::{Plan, Step};
use nota_core::update::updater::{Card, Ended, Ota0, Ports, Updater, Wake};
use nota_sim::updater::images::{AcceptKey, Image, OURS};
use nota_sim::updater::{Slot, UpdHw};
use nota_storage::updfiles::{Part, UpdFiles};
use nota_storage::{MemVfs, Persistence};

fn old() -> Image {
    Image::of("0.1.0")
}

fn new() -> Image {
    Image::of("0.2.0")
}

/// A's hand-over through the real files: the download resumed once, promoted, the running image kept, `copy-new`.
fn hand_over(files: &mut UpdFiles<MemVfs>) {
    let image = new().bytes();
    let mut dl = files.download(false).unwrap();
    dl.append(&image[..1500]).unwrap();
    drop(dl);
    let mut dl = files.download(false).unwrap();
    assert_eq!(dl.len(), 1500);
    dl.append(&image[1500..]).unwrap();
    drop(dl);
    files.promote().unwrap();
    let kept = old().bytes();
    let old_sha = files.write_old(&kept[..]).unwrap();
    assert_eq!(old_sha, old().sha256());
    let plan = Plan::new(
        Step::CopyNew,
        new().version(),
        new().sha256(),
        old().version(),
        old_sha,
    );
    files.write_plan(&plan.encode()).unwrap();
}

fn board() -> UpdHw {
    let hw = UpdHw::new();
    hw.install_a(&old());
    hw.set_boot(Slot::Updater);
    hw
}

fn run_b(hw: &UpdHw, files: &mut UpdFiles<MemVfs>, wake: Wake) -> Ended {
    let trusted = [OURS.digest()];
    let expect = Expect {
        board: K_BOARD_ID,
        device_gen: nota_core::params::K_DATA_GEN,
        updater_version: nota_core::params::K_UPDATER_VERSION,
        trusted: &trusted,
        manifest: None,
    };
    let verifier = AcceptKey(true);
    let (mut flash, mut otadata, mut power, mut screens, mut settings) =
        (hw.clone(), hw.clone(), hw.clone(), hw.clone(), hw.clone());
    let ports = Ports {
        flash: &mut flash,
        otadata: &mut otadata,
        card: files,
        power: &mut power,
        screens: &mut screens,
        settings: &mut settings,
    };
    Updater::new(ports, expect, &verifier).run(wake)
}

#[test]
fn b_installs_the_image_the_files_hold() {
    let hw = board();
    let vfs = MemVfs::new();
    let mut files = UpdFiles::new(vfs.clone());
    hand_over(&mut files);
    assert_eq!(run_b(&hw, &mut files, Wake::Power), Ended::Restarted);
    assert!(hw.flash_holds(&new()));
    assert_eq!(hw.boot_slot(), Slot::Ota0);
    let plan = Plan::decode(&files.read_plan().unwrap().unwrap()).unwrap();
    assert_eq!((plan.step, plan.tries), (Step::TrialNew, 1));
}

#[test]
fn a_damaged_download_is_not_installed_and_the_old_version_stays() {
    let hw = board();
    let vfs = MemVfs::new();
    let mut files = UpdFiles::new(vfs.clone());
    hand_over(&mut files);
    let mut bytes = vfs.contents(nota_core::card_path!("UPD/NEW.BIN")).unwrap();
    bytes[100] ^= 1;
    vfs.put(nota_core::card_path!("UPD/NEW.BIN"), &bytes);
    hw.set_ota0(Ota0::Valid);
    run_b(&hw, &mut files, Wake::Power);
    assert!(hw.flash_holds(&old()), "nothing was erased for a bad file");
}

#[test]
fn a_power_cut_at_every_state_change_of_the_card_still_installs() {
    let total = {
        let hw = board();
        let vfs = MemVfs::new();
        let mut files = UpdFiles::new(vfs.clone());
        hand_over(&mut files);
        let before = vfs.events();
        assert_eq!(run_b(&hw, &mut files, Wake::Power), Ended::Restarted);
        vfs.events() - before
    };
    assert!(total >= 2, "B writes its plan lines: {total}");
    for n in 0..total {
        for torn in [false, true] {
            for keep in [Persistence::Synced, Persistence::Written] {
                let label = format!("cut after {n} of {total}, torn {torn}, {keep:?}");
                let hw = board();
                let vfs = MemVfs::new();
                let mut files = UpdFiles::new(vfs.clone());
                hand_over(&mut files);
                vfs.cut_power_after(n, torn);
                let _ = run_b(&hw, &mut files, Wake::Power);
                let mut files = UpdFiles::new(vfs.reboot(keep));
                let mut ended = None;
                for _ in 0..4 {
                    hw.restore_power();
                    let end = run_b(&hw, &mut files, Wake::Power);
                    if end == Ended::Restarted {
                        ended = Some(end);
                        break;
                    }
                }
                assert_eq!(ended, Some(Ended::Restarted), "{label}");
                assert!(hw.flash_holds(&new()), "{label}");
                assert!(hw.startable(&[&old(), &new()]), "{label}");
                assert!(files.source(Part::New).unwrap().is_some(), "{label}");
            }
        }
    }
}
