// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fakes of B's ports: `UpdHw` is the flash slot `ota_0`, `otadata`, the card's `NOTA/UPD/` files, the
//! power and the panel in one shared state (clone it for each port). Every operation that changes something is counted, and the power can
//! be cut **before** it (it did not happen) or **after** it (it happened, the caller never learns): from then on every call fails
//! until `restore_power`, the state stays as the cut left it. `power_up` plays the boot chain (bootloader, B, the new or old A in its trial)
//! so a scenario ends in a device that runs A or sleeps in B's last resort. `Write` lists what was written and `Place` where, so a test can
//! say B touches nothing but `ota_0`, `otadata`, `NOTA/UPD/` and `upd.fail`.

pub mod images;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::params::K_BOARD_ID;
use nota_core::time::Millis;
use nota_core::update::check::Expect;
use nota_core::update::flow::ports::Rollback;
use nota_core::update::image::{parse_header, read_version};
use nota_core::update::plan::{Plan, Step};
use nota_core::update::updater::{
    Card, CardError, Ended, Fault, File, Flash, Need, Ota0, Otadata, Ports, Power, Screen, Screens,
    UpdSettings, Updater, Wake,
};
use nota_core::update::version::Version;

use images::{AcceptKey, Image, Signer, OURS};

/// The size of the `ota_0` fake (the board's is 6.75 MiB; the images of the scenarios are a few KiB).
pub const FLASH_SIZE: usize = 64 * 1024;
const SECTOR: usize = 4096;
/// Boots in one `power_up` before the sim calls it a boot loop.
const MAX_BOOTS: u32 = 12;

/// What B wrote, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    MarkUpdaterValid,
    InvalidateOta0,
    Erase(u32),
    FlashWrite { offset: u32, len: usize },
    BootOta0,
    Plan(Vec<u8>),
    AdoptFirmware,
    MarkFailed(Version),
}

/// Where a write lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Ota0Flash,
    Otadata,
    CardFile(&'static str),
    CardMove {
        from: &'static str,
        to: &'static str,
    },
    Nvs(&'static str),
}

/// The only places B may touch.
pub const ALLOWED: [Place; 5] = [
    Place::Ota0Flash,
    Place::Otadata,
    Place::CardFile(nota_core::card_path!("UPD/PLAN.TXT")),
    Place::CardMove {
        from: nota_core::card_path!("FIRMWARE.BIN"),
        to: nota_core::card_path!("UPD/NEW.BIN"),
    },
    Place::Nvs("upd.fail"),
];

impl Write {
    pub fn place(&self) -> Place {
        match self {
            Write::Erase(_) | Write::FlashWrite { .. } => Place::Ota0Flash,
            Write::MarkUpdaterValid | Write::InvalidateOta0 | Write::BootOta0 => Place::Otadata,
            Write::Plan(_) => Place::CardFile(nota_core::card_path!("UPD/PLAN.TXT")),
            Write::AdoptFirmware => Place::CardMove {
                from: nota_core::card_path!("FIRMWARE.BIN"),
                to: nota_core::card_path!("UPD/NEW.BIN"),
            },
            Write::MarkFailed(_) => Place::Nvs("upd.fail"),
        }
    }
}

/// When the power goes: at the operation with this index (0 is the first), before it or after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Before(u32),
    After(u32),
}

/// Which slot `otadata` makes the boot target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Updater,
    Ota0,
}

/// What a `power_up` ended in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot {
    /// A started and reached its healthy start (or was already valid).
    A(Version),
    /// B showed the last resort and went to sleep.
    Asleep(Need),
    /// The power was cut.
    Cut,
    /// The device restarted `MAX_BOOTS` times without settling: B repeats itself.
    Loop,
}

/// What B's `Expect` is made of for a run.
#[derive(Debug, Clone)]
pub struct Setup {
    pub device_gen: u32,
    pub updater_version: u32,
    pub trusted: Vec<[u8; 32]>,
    /// The fake mbedTLS: whether a trusted block's RSA signature verifies.
    pub signature_ok: bool,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            device_gen: nota_core::params::K_DATA_GEN,
            updater_version: nota_core::params::K_UPDATER_VERSION,
            trusted: vec![OURS.digest()],
            signature_ok: true,
        }
    }
}

impl Setup {
    pub fn trusting(signers: &[Signer]) -> Setup {
        Setup {
            trusted: signers.iter().map(|s| s.digest()).collect(),
            ..Setup::default()
        }
    }
}

#[derive(Debug)]
struct State {
    flash: Vec<u8>,
    ota0: Ota0,
    boot: Slot,
    card: bool,
    plan: Option<Vec<u8>>,
    new: Option<Vec<u8>>,
    old: Option<Vec<u8>>,
    firmware: Option<Vec<u8>>,
    failed: Vec<Version>,
    screens: Vec<Screen>,
    restarts: u32,
    sleeps: u32,
    ops: u32,
    cut: Option<Cut>,
    dead: bool,
    writes: Vec<Write>,
    fail_flash_writes: u32,
    /// A's trial timer: the delay it was armed with.
    timer: Option<Millis>,
}

/// The board as B sees it; clones share the state.
#[derive(Debug, Clone)]
pub struct UpdHw {
    state: Arc<Mutex<State>>,
}

impl Default for UpdHw {
    fn default() -> UpdHw {
        UpdHw::new()
    }
}

impl UpdHw {
    /// An erased `ota_0`, B the boot target, a card with nothing on it.
    pub fn new() -> UpdHw {
        UpdHw {
            state: Arc::new(Mutex::new(State {
                flash: vec![0xFF; FLASH_SIZE],
                ota0: Ota0::Empty,
                boot: Slot::Updater,
                card: true,
                plan: None,
                new: None,
                old: None,
                firmware: None,
                failed: Vec::new(),
                screens: Vec::new(),
                restarts: 0,
                sleeps: 0,
                ops: 0,
                cut: None,
                dead: false,
                writes: Vec::new(),
                fail_flash_writes: 0,
                timer: None,
            })),
        }
    }

    fn s(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One operation that changes something: counted, cut, logged.
    fn op(&self, write: Write, apply: impl FnOnce(&mut State)) -> Result<(), Fault> {
        let mut s = self.s();
        if s.dead {
            return Err(Fault);
        }
        let n = s.ops;
        s.ops += 1;
        if s.cut == Some(Cut::Before(n)) {
            s.dead = true;
            return Err(Fault);
        }
        apply(&mut s);
        s.writes.push(write);
        if s.cut == Some(Cut::After(n)) {
            s.dead = true;
            return Err(Fault);
        }
        Ok(())
    }

    // ---- the scenario's setup (these are not operations of B: never counted, never cut) ----

    /// An installed A: its image in `ota_0`, valid, the boot target.
    pub fn install_a(&self, image: &Image) {
        let mut s = self.s();
        let bytes = image.bytes();
        s.flash.fill(0xFF);
        s.flash[..bytes.len()].copy_from_slice(&bytes);
        s.ota0 = Ota0::Valid;
        s.boot = Slot::Ota0;
    }

    /// A's hand-over: the download as `NEW.BIN`, the kept `OLD.BIN`, `copy-new`, B the boot target.
    pub fn hand_over(&self, new: &Image, old: &Image) {
        let plan = Plan::new(
            Step::CopyNew,
            new.version(),
            new.sha256(),
            old.version(),
            old.sha256(),
        );
        let mut s = self.s();
        s.new = Some(new.bytes());
        s.old = Some(old.bytes());
        s.plan = Some(plan.encode());
        s.boot = Slot::Updater;
    }

    pub fn set_plan(&self, plan: &Plan) {
        self.s().plan = Some(plan.encode());
    }

    pub fn set_plan_bytes(&self, bytes: &[u8]) {
        self.s().plan = Some(bytes.to_vec());
    }

    pub fn clear_plan(&self) {
        self.s().plan = None;
    }

    pub fn put_file(&self, file: File, bytes: &[u8]) {
        let mut s = self.s();
        *slot(&mut s, file) = Some(bytes.to_vec());
    }

    pub fn remove_file(&self, file: File) {
        let mut s = self.s();
        *slot(&mut s, file) = None;
    }

    /// Flips one bit of a card file.
    pub fn damage_file(&self, file: File, at: usize) {
        let mut s = self.s();
        if let Some(bytes) = slot(&mut s, file) {
            let len = bytes.len();
            bytes[at % len] ^= 0x01;
        }
    }

    pub fn set_card_present(&self, present: bool) {
        self.s().card = present;
    }

    pub fn set_ota0(&self, state: Ota0) {
        self.s().ota0 = state;
    }

    pub fn set_boot(&self, boot: Slot) {
        self.s().boot = boot;
    }

    /// Writes an image into `ota_0` without a state (a copy that was read back and not yet set to boot).
    pub fn put_flash_image(&self, image: &Image) {
        let mut s = self.s();
        let bytes = image.bytes();
        s.flash.fill(0xFF);
        s.flash[..bytes.len()].copy_from_slice(&bytes);
    }

    /// The next `n` flash writes fail without changing anything and without counting.
    pub fn fail_flash_writes(&self, n: u32) {
        self.s().fail_flash_writes = n;
    }

    pub fn cut(&self, cut: Cut) {
        self.s().cut = Some(cut);
    }

    /// The power is back: the state stays as the cut left it, the next operations work, no cut is armed.
    pub fn restore_power(&self) {
        let mut s = self.s();
        s.dead = false;
        s.cut = None;
    }

    // ---- the boot chain ----

    /// Runs B once with the sim's check inputs.
    pub fn run(&self, setup: &Setup, wake: Wake) -> Ended {
        let (mut flash, mut otadata, mut card, mut power, mut screens, mut settings) = (
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
        );
        let verifier = AcceptKey(setup.signature_ok);
        let expect = Expect {
            board: K_BOARD_ID,
            device_gen: setup.device_gen,
            updater_version: setup.updater_version,
            trusted: &setup.trusted,
            manifest: None,
        };
        let ports = Ports {
            flash: &mut flash,
            otadata: &mut otadata,
            card: &mut card,
            power: &mut power,
            screens: &mut screens,
            settings: &mut settings,
        };
        Updater::new(ports, expect, &verifier).run(wake)
    }

    /// The bootloader, B and A until the device runs A, sleeps in B or loses power. `healthy(version)` says whether an A of that
    /// version reaches its healthy start (A's side is played here: `Valid`, `done`, `NEW.BIN` removed).
    pub fn power_up(&self, setup: &Setup, wake: Wake, healthy: &dyn Fn(&Version) -> bool) -> Boot {
        let mut wake = wake;
        for _ in 0..MAX_BOOTS {
            if self.s().dead {
                return Boot::Cut;
            }
            let boot = self.s().boot;
            match boot {
                Slot::Ota0 => {
                    let version = self.flash_version();
                    if healthy(&version) {
                        self.a_reaches_healthy();
                        return Boot::A(version);
                    }
                    self.bootloader_aborts();
                }
                Slot::Updater => {
                    let ended = self.run(setup, wake);
                    wake = Wake::Power;
                    if self.s().dead {
                        return Boot::Cut;
                    }
                    if let Ended::Slept(need) = ended {
                        return Boot::Asleep(need);
                    }
                }
            }
        }
        Boot::Loop
    }

    /// After a cut: the power comes back and the owner presses A (`wake`) until the device settles.
    pub fn settle(&self, setup: &Setup, wake: Wake, healthy: &dyn Fn(&Version) -> bool) -> Boot {
        for _ in 0..6 {
            self.restore_power();
            let boot = self.power_up(setup, wake, healthy);
            if boot != Boot::Cut {
                return boot;
            }
        }
        Boot::Cut
    }

    /// The version of the image in `ota_0` (what A reports as running).
    pub fn flash_version(&self) -> Version {
        let s = self.s();
        let flash: &[u8] = &s.flash;
        parse_header(flash)
            .and_then(|header| read_version(flash, &header))
            .unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    fn a_reaches_healthy(&self) {
        let mut s = self.s();
        if s.ota0 == Ota0::New {
            s.ota0 = Ota0::Valid;
            let trial_new = s.plan.as_deref().and_then(|b| Plan::decode(b).ok());
            if let Some(plan) = trial_new {
                if matches!(plan.step, Step::TrialNew | Step::TrialOld) {
                    if plan.step == Step::TrialNew {
                        s.new = None;
                    }
                    s.plan = Some(plan.with(Step::Done, 0).encode());
                }
            }
        }
    }

    /// A's trial ends badly (a crash, a hang or the trial timer): the bootloader marks the slot aborted and B is the boot target.
    pub fn crash_in_trial(&self) {
        self.bootloader_aborts();
    }

    /// The delay A's trial timer is armed with, `None` when it is not.
    pub fn trial_timer(&self) -> Option<Millis> {
        self.s().timer
    }

    fn bootloader_aborts(&self) {
        let mut s = self.s();
        if s.ota0 == Ota0::New {
            s.ota0 = Ota0::Aborted;
        }
        s.timer = None;
        s.boot = Slot::Updater;
    }

    // ---- what the scenario reads ----

    /// Operations so far (the first is 0).
    pub fn ops(&self) -> u32 {
        self.s().ops
    }

    pub fn writes(&self) -> Vec<Write> {
        self.s().writes.clone()
    }

    pub fn plan(&self) -> Option<Plan> {
        self.s().plan.as_deref().and_then(|b| Plan::decode(b).ok())
    }

    pub fn plan_bytes(&self) -> Option<Vec<u8>> {
        self.s().plan.clone()
    }

    pub fn file(&self, file: File) -> Option<Vec<u8>> {
        let mut s = self.s();
        slot(&mut s, file).clone()
    }

    pub fn ota0_state(&self) -> Ota0 {
        self.s().ota0
    }

    pub fn boot_slot(&self) -> Slot {
        self.s().boot
    }

    pub fn failed(&self) -> Vec<Version> {
        self.s().failed.clone()
    }

    pub fn screens(&self) -> Vec<Screen> {
        self.s().screens.clone()
    }

    pub fn restarts(&self) -> u32 {
        self.s().restarts
    }

    pub fn sleeps(&self) -> u32 {
        self.s().sleeps
    }

    /// Whether `ota_0` starts with this image, byte for byte.
    pub fn flash_holds(&self, image: &Image) -> bool {
        let bytes = image.bytes();
        self.s().flash[..bytes.len()] == bytes[..]
    }

    /// The device can start: B is the boot target (always valid), or `ota_0` is and holds one of the `good` images whole.
    pub fn startable(&self, good: &[&Image]) -> bool {
        let (boot, ota0) = {
            let s = self.s();
            (s.boot, s.ota0)
        };
        match boot {
            Slot::Updater => true,
            Slot::Ota0 => {
                matches!(ota0, Ota0::New | Ota0::Valid) && good.iter().any(|i| self.flash_holds(i))
            }
        }
    }
}

fn slot(s: &mut State, file: File) -> &mut Option<Vec<u8>> {
    match file {
        File::New => &mut s.new,
        File::Old => &mut s.old,
        File::Firmware => &mut s.firmware,
    }
}

impl Flash for UpdHw {
    fn erase(&mut self, len: u32) -> Result<(), Fault> {
        let end = (len as usize).next_multiple_of(SECTOR).min(FLASH_SIZE);
        self.op(Write::Erase(len), |s| s.flash[..end].fill(0xFF))
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault> {
        {
            let mut s = self.s();
            if s.dead {
                return Err(Fault);
            }
            if s.fail_flash_writes > 0 {
                s.fail_flash_writes -= 1;
                return Err(Fault);
            }
        }
        let at = offset as usize;
        if at + data.len() > FLASH_SIZE {
            return Err(Fault);
        }
        self.op(
            Write::FlashWrite {
                offset,
                len: data.len(),
            },
            // Flash clears bits: a write without an erase before it leaves the old bits that are zero.
            |s| {
                for (cell, byte) in s.flash[at..at + data.len()].iter_mut().zip(data) {
                    *cell &= byte;
                }
            },
        )
    }

    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), Fault> {
        let s = self.s();
        let at = offset as usize;
        match s.flash.get(at..at + buf.len()) {
            Some(bytes) if !s.dead => {
                buf.copy_from_slice(bytes);
                Ok(())
            }
            _ => Err(Fault),
        }
    }
}

impl Otadata for UpdHw {
    fn ota0(&self) -> Result<Ota0, Fault> {
        let s = self.s();
        if s.dead {
            Err(Fault)
        } else {
            Ok(s.ota0)
        }
    }

    fn mark_updater_valid(&mut self) -> Result<(), Fault> {
        self.op(Write::MarkUpdaterValid, |_| {})
    }

    fn invalidate_ota0(&mut self) -> Result<(), Fault> {
        self.op(Write::InvalidateOta0, |s| {
            s.ota0 = Ota0::Empty;
            s.boot = Slot::Updater;
        })
    }

    fn boot_ota0(&mut self) -> Result<(), Fault> {
        // The bootloader's own look at the image: a header it can read.
        if parse_header(&self.s().flash[..]).is_err() {
            return Err(Fault);
        }
        self.op(Write::BootOta0, |s| {
            if s.ota0 != Ota0::Valid {
                s.ota0 = Ota0::New;
            }
            s.boot = Slot::Ota0;
        })
    }
}

impl Card for UpdHw {
    fn present(&self) -> bool {
        self.s().card
    }

    fn read_plan(&self) -> Result<Option<Vec<u8>>, CardError> {
        let s = self.s();
        if s.dead {
            Err(CardError::Io)
        } else if !s.card {
            Err(CardError::NoCard)
        } else {
            Ok(s.plan.clone())
        }
    }

    fn write_plan(&mut self, line: &[u8]) -> Result<(), CardError> {
        if !self.s().card {
            return Err(CardError::NoCard);
        }
        let line = line.to_vec();
        self.op(Write::Plan(line.clone()), |s| s.plan = Some(line))
            .map_err(|_| CardError::Io)
    }

    fn len(&self, file: File) -> Result<Option<u64>, CardError> {
        let mut s = self.s();
        if s.dead {
            return Err(CardError::Io);
        }
        if !s.card {
            return Err(CardError::NoCard);
        }
        Ok(slot(&mut s, file).as_ref().map(|b| b.len() as u64))
    }

    fn read_at(&self, file: File, offset: u64, buf: &mut [u8]) -> Result<(), CardError> {
        let mut s = self.s();
        if s.dead {
            return Err(CardError::Io);
        }
        if !s.card {
            return Err(CardError::NoCard);
        }
        let at = offset as usize;
        match slot(&mut s, file)
            .as_ref()
            .and_then(|b| b.get(at..at + buf.len()))
        {
            Some(bytes) => {
                buf.copy_from_slice(bytes);
                Ok(())
            }
            None => Err(CardError::Io),
        }
    }

    fn adopt_firmware(&mut self) -> Result<(), CardError> {
        if !self.s().card || self.s().firmware.is_none() {
            return Err(CardError::NoCard);
        }
        self.op(Write::AdoptFirmware, |s| s.new = s.firmware.take())
            .map_err(|_| CardError::Io)
    }
}

/// A's side of the slots: the trial is the slot `New`, a valid one stays valid; the hand-over makes B the boot target. These
/// calls are A's, not B's: never counted as operations and never cut (the card's cuts are `MemVfs`'s).
impl Rollback for UpdHw {
    fn pending(&self) -> Result<bool, Fault> {
        Ok(self.s().ota0 == Ota0::New)
    }

    fn mark_valid(&mut self) -> Result<(), Fault> {
        let mut s = self.s();
        if s.ota0 == Ota0::New {
            s.ota0 = Ota0::Valid;
        }
        Ok(())
    }

    fn arm_restart(&mut self, after: Millis) {
        self.s().timer = Some(after);
    }

    fn cancel_restart(&mut self) {
        self.s().timer = None;
    }

    fn boot_updater(&mut self) -> Result<(), Fault> {
        self.s().boot = Slot::Updater;
        Ok(())
    }

    fn restart(&mut self) {
        self.s().restarts += 1;
    }
}

impl Power for UpdHw {
    fn restart(&mut self) {
        let mut s = self.s();
        if !s.dead {
            s.restarts += 1;
        }
    }

    fn deep_sleep(&mut self) {
        let mut s = self.s();
        if !s.dead {
            s.sleeps += 1;
        }
    }
}

impl Screens for UpdHw {
    fn show(&mut self, screen: &Screen) {
        let mut s = self.s();
        if !s.dead {
            s.screens.push(screen.clone());
        }
    }
}

impl UpdSettings for UpdHw {
    fn mark_failed(&mut self, version: &Version) -> Result<(), Fault> {
        let version = version.clone();
        self.op(Write::MarkFailed(version.clone()), |s| {
            if !s.failed.contains(&version) {
                s.failed.push(version);
            }
        })
    }
}
