// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B, the updater's machine: one `run` per boot reads `PLAN.TXT` and the state of
//! `ota_0` and does the row of the table: copy the new image (`copy-new`), set it to boot (`trial-new`), put the previous version back
//! when the trial failed (`copy-old`, `trial-old`), or stop with the last-resort screen (`stuck`). Every step writes its `PLAN.TXT` line
//! **before** it acts, so a power cut repeats at most one step. B re-checks an image with `update::check` before it erases the first
//! byte, copies it in 4 KiB pieces, reads it back against the plan's SHA-256, and counts a failed copy (`tries`, at most `P_UPD_TRIES`
//! per image); when the new image never got as far as the first erase, `ota_0` still holds the previous version and simply starts. It touches `ota_0`, `otadata`, `NOTA/UPD/` (and moves `NOTA/FIRMWARE.BIN`) and `upd.fail`, through the `ports`; the
//! sim's fakes cut the power before and after each of those operations.

mod ports;

pub use ports::{
    Card, CardError, Fault, File, Flash, Need, Ota0, Otadata, Power, Screen, Screens, UpdSettings,
    BAR_SEGMENTS,
};

use super::check::{check, Expect, Refusal, Verifier};
use super::image::{ImageError, ImageSource};
use super::plan::{Outcome, Plan, Step, NO_OLD};
use super::version::Version;
use crate::params::P_UPD_TRIES;
use sha2::{Digest, Sha256};

/// The size of one read, hash step and flash write.
const CHUNK: usize = 4096;

/// What B acts through.
pub struct Ports<'a> {
    pub flash: &'a mut dyn Flash,
    pub otadata: &'a mut dyn Otadata,
    pub card: &'a mut dyn Card,
    pub power: &'a mut dyn Power,
    pub screens: &'a mut dyn Screens,
    pub settings: &'a mut dyn UpdSettings,
}

/// Why B started: a press of A's pin wakes a sleeping B and lets it accept the owner's file; everything else (a power-up, a restart
/// from A or the bootloader) does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    Power,
    Button,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// `ota_0` is the boot target and B asked for the restart.
    Restarted,
    /// B showed the last-resort screen and went to deep sleep.
    Slept(Need),
}

/// Why one attempt at an image did not end in a copy.
enum Failure {
    /// The card or the flash failed: counted, then tried again.
    Io,
    /// The file is not there or is not the image the plan names.
    Gone,
    /// `update::check` refused the image: no copy, no retry.
    Refused(Refusal),
}

/// A card file as an image.
struct CardFile<'a> {
    card: &'a dyn Card,
    file: File,
    len: u64,
}

impl ImageSource for CardFile<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        self.card
            .read_at(self.file, offset, buf)
            .map_err(|_| ImageError::Read)
    }
}

pub struct Updater<'a> {
    ports: Ports<'a>,
    expect: Expect<'a>,
    verifier: &'a dyn Verifier,
}

impl<'a> Updater<'a> {
    /// `expect` is the check's reference (`manifest` is `None`: B has the plan's hash instead); the caller reads `upd.gen` and the
    /// trusted key digests for it.
    pub fn new(ports: Ports<'a>, expect: Expect<'a>, verifier: &'a dyn Verifier) -> Updater<'a> {
        Updater {
            ports,
            expect,
            verifier,
        }
    }

    /// One boot of B.
    pub fn run(&mut self, wake: Wake) -> Ended {
        let _ = self.ports.otadata.mark_updater_valid();
        let ota0 = self.ports.otadata.ota0().unwrap_or(Ota0::Empty);
        let Some(plan) = self.read_plan() else {
            return self.without_plan(None, ota0, wake);
        };
        match plan.step {
            Step::CopyNew | Step::CopyOld => self.copy(plan),
            Step::TrialNew | Step::TrialOld if ota0 == Ota0::Aborted => self.give_up(plan, None),
            Step::TrialNew | Step::TrialOld => self.boot(plan),
            Step::Done => self.without_plan(Some(plan), ota0, wake),
            Step::Stuck => self.last_resort(Some(&plan), wake),
        }
    }

    /// No plan (or a finished one): boot `ota_0` when it holds an image, else the last resort.
    fn without_plan(&mut self, plan: Option<Plan>, ota0: Ota0, wake: Wake) -> Ended {
        if matches!(ota0, Ota0::New | Ota0::Valid) && self.ports.otadata.boot_ota0().is_ok() {
            self.ports.power.restart();
            return Ended::Restarted;
        }
        self.last_resort(plan.as_ref(), wake)
    }

    fn read_plan(&self) -> Option<Plan> {
        match self.ports.card.read_plan() {
            Ok(Some(bytes)) => Plan::decode(&bytes).ok(),
            _ => None,
        }
    }

    fn write_plan(&mut self, plan: &Plan) -> Result<(), CardError> {
        self.ports.card.write_plan(&plan.encode())
    }

    /// The trial's image is in `ota_0` and its plan line is written: set it to boot again (a cut came between the two).
    fn boot(&mut self, plan: Plan) -> Ended {
        if self.ports.otadata.boot_ota0().is_err() {
            return self.give_up(plan, None);
        }
        self.ports.power.restart();
        Ended::Restarted
    }

    /// Copies the image of a `copy-*` plan, with the retries of `P_UPD_TRIES`.
    fn copy(&mut self, mut plan: Plan) -> Ended {
        let new = plan.step == Step::CopyNew;
        let which = if new { File::New } else { File::Old };
        let mut adopted = false;
        loop {
            if plan.tries >= P_UPD_TRIES {
                return self.give_up(plan, None);
            }
            match self.install(which, &plan) {
                Ok(()) => return self.start_trial(plan),
                Err(Failure::Gone) if new && !adopted => {
                    adopted = true;
                    if !self.adopt_owner_file(&plan) {
                        return self.give_up(plan, None);
                    }
                }
                Err(Failure::Gone) => return self.give_up(plan, None),
                Err(Failure::Refused(why)) => return self.give_up(plan, Some(why)),
                Err(Failure::Io) => {
                    plan = plan.with(plan.step, plan.tries + 1);
                    if self.write_plan(&plan).is_err() {
                        return self.rest(None);
                    }
                }
            }
        }
    }

    /// Check, erase, write, read back. Nothing is erased before the check passed.
    fn install(&mut self, which: File, plan: &Plan) -> Result<(), Failure> {
        let back = which == File::Old;
        let (want, version, from) = if back {
            (plan.old_sha, &plan.old, &plan.new)
        } else {
            (plan.new_sha, &plan.new, &plan.old)
        };
        let len = match self.ports.card.len(which) {
            Ok(Some(len)) => len,
            Ok(None) => return Err(Failure::Gone),
            Err(_) => return Err(Failure::Io),
        };
        let size = u32::try_from(len).map_err(|_| Failure::Refused(Refusal::Size))?;
        let src = CardFile {
            card: &*self.ports.card,
            file: which,
            len,
        };
        match digest(len, |at, buf| src.read_at(at, buf).map_err(|_| Fault)) {
            Ok(sha) if sha == want => {}
            Ok(_) => return Err(Failure::Gone),
            Err(Fault) => return Err(Failure::Io),
        }
        match check(&src, &self.expect, self.verifier) {
            Ok(_) => {}
            Err(Refusal::Unreadable) => return Err(Failure::Io),
            Err(why) => return Err(Failure::Refused(why)),
        }
        let screens = &mut *self.ports.screens;
        let mut show = |done: u8| {
            screens.show(&Screen::Installing {
                from: from.clone(),
                to: version.clone(),
                back,
                done,
            });
        };
        show(0);
        self.ports
            .otadata
            .invalidate_ota0()
            .map_err(|_| Failure::Io)?;
        self.ports.flash.erase(size).map_err(|_| Failure::Io)?;
        let mut buf = [0u8; CHUNK];
        let mut at = 0u64;
        let mut shown = 0u8;
        while at < len {
            let n = CHUNK.min((len - at) as usize);
            src.read_at(at, &mut buf[..n]).map_err(|_| Failure::Io)?;
            self.ports
                .flash
                .write(at as u32, &buf[..n])
                .map_err(|_| Failure::Io)?;
            at += n as u64;
            let bar = u8::try_from(u128::from(at) * u128::from(BAR_SEGMENTS) / u128::from(len))
                .unwrap_or(BAR_SEGMENTS);
            if bar != shown {
                shown = bar;
                show(bar);
            }
            crate::pause::point();
        }
        let flash = &*self.ports.flash;
        match digest(len, |at, buf| flash.read(at as u32, buf)) {
            Ok(sha) if sha == want => Ok(()),
            _ => Err(Failure::Io),
        }
    }

    /// The copy is read back: the trial's line first, then `ota_0` becomes the boot target.
    fn start_trial(&mut self, plan: Plan) -> Ended {
        let step = if plan.step == Step::CopyNew {
            Step::TrialNew
        } else {
            Step::TrialOld
        };
        let trial = plan.with(step, plan.tries + 1);
        if self.write_plan(&trial).is_err() {
            return self.rest(None);
        }
        self.boot(trial)
    }

    /// The new image cannot go in or its trial failed: back to the previous version; the previous version cannot: the last resort.
    fn give_up(&mut self, plan: Plan, refused: Option<Refusal>) -> Ended {
        match plan.step {
            Step::CopyNew | Step::TrialNew => self.go_back(plan),
            _ => self.stuck(plan, refused),
        }
    }

    fn go_back(&mut self, plan: Plan) -> Ended {
        let _ = self.ports.settings.mark_failed(&plan.new);
        let mut next = plan.with(Step::CopyOld, 0);
        next.outcome = Outcome::Failed(plan.new.clone());
        if self.ports.otadata.ota0() == Ok(Ota0::Valid) {
            return self.keep_running(next);
        }
        if !plan.has_old() {
            return self.stuck(next, None);
        }
        if self.write_plan(&next).is_err() {
            return self.rest(None);
        }
        self.copy(next)
    }

    /// `ota_0` was never erased (the new image was refused or missing before the first erase): its image is the previous version,
    /// so it stays and starts; the plan ends `done` with the failed version for A to show.
    fn keep_running(&mut self, back: Plan) -> Ended {
        let done = back.with(Step::Done, 0);
        if self.write_plan(&done).is_err() {
            return self.rest(None);
        }
        self.boot(done)
    }

    fn stuck(&mut self, plan: Plan, refused: Option<Refusal>) -> Ended {
        if plan.step != Step::Stuck && self.write_plan(&plan.with(Step::Stuck, 0)).is_err() {
            return self.rest(None);
        }
        self.rest(refused)
    }

    /// The owner's file, at a press of A's pin: checked here, and when it passes a `copy-new` plan names it; the
    /// copy moves it to `NEW.BIN`. A refused file is left and its reason shown.
    fn last_resort(&mut self, plan: Option<&Plan>, wake: Wake) -> Ended {
        let mut refused = None;
        if wake == Wake::Button && self.ports.card.present() {
            match self.owner_file(plan) {
                Ok(Some(next)) => {
                    if self.write_plan(&next).is_err() {
                        return self.rest(None);
                    }
                    return self.copy(next);
                }
                Ok(None) => {}
                Err(why) => refused = Some(why),
            }
        }
        self.rest(refused)
    }

    fn owner_file(&self, plan: Option<&Plan>) -> Result<Option<Plan>, Refusal> {
        let len = match self.ports.card.len(File::Firmware) {
            Ok(Some(len)) => len,
            Ok(None) => return Ok(None),
            Err(_) => return Err(Refusal::Unreadable),
        };
        let src = CardFile {
            card: &*self.ports.card,
            file: File::Firmware,
            len,
        };
        let checked = check(&src, &self.expect, self.verifier)?;
        let sha = digest(len, |at, buf| src.read_at(at, buf).map_err(|_| Fault))
            .map_err(|_| Refusal::Unreadable)?;
        let (old, old_sha) = match plan {
            Some(plan) if plan.has_old() => (plan.old.clone(), plan.old_sha),
            _ => (Version::new(0, 0, 0), NO_OLD),
        };
        Ok(Some(Plan::new(
            Step::CopyNew,
            checked.version,
            sha,
            old,
            old_sha,
        )))
    }

    /// `NEW.BIN` is not the plan's image: when the owner's file is, it moves in (a cut came between the plan and the move).
    fn adopt_owner_file(&mut self, plan: &Plan) -> bool {
        let Ok(Some(len)) = self.ports.card.len(File::Firmware) else {
            return false;
        };
        let src = CardFile {
            card: &*self.ports.card,
            file: File::Firmware,
            len,
        };
        let same = digest(len, |at, buf| src.read_at(at, buf).map_err(|_| Fault))
            .is_ok_and(|sha| sha == plan.new_sha);
        same && self.ports.card.adopt_firmware().is_ok()
    }

    /// The last-resort screen and deep sleep until the next press; B repeats nothing on its own.
    fn rest(&mut self, refused: Option<Refusal>) -> Ended {
        let need = if self.ports.card.present() {
            Need::PutFile
        } else {
            Need::InsertCard
        };
        self.ports
            .screens
            .show(&Screen::LastResort { need, refused });
        self.ports.power.deep_sleep();
        Ended::Slept(need)
    }
}

/// SHA-256 of `len` bytes read in pieces.
fn digest(len: u64, read: impl Fn(u64, &mut [u8]) -> Result<(), Fault>) -> Result<[u8; 32], Fault> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; CHUNK];
    let mut at = 0u64;
    while at < len {
        let n = CHUNK.min((len - at) as usize);
        read(at, &mut buf[..n])?;
        hash.update(&buf[..n]);
        at += n as u64;
        crate::pause::point();
    }
    Ok(hash.finalize().into())
}
