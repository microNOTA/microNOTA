// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ports B's machine (`update::updater`) acts through: `Flash` (`ota_0` and nothing else), `Otadata`,
//! `Card` (`NOTA/UPD/` and the owner's `NOTA/FIRMWARE.BIN`), `Power`, `Screens` and `UpdSettings` (the `upd.*` keys B may write). The
//! firmware implements them on the board, `nota-sim` as fakes that cut the power before and after every write.
//! Every call that changes something is one **operation**: it either happened or did not, and the caller learns which from the `Result`.

use super::super::check::Refusal;
use super::super::version::Version;

/// An operation failed; B needs no more than that (a failed copy is counted and retried, `P_UPD_TRIES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault;

/// Why the card could not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardError {
    /// No card, or not mounted.
    NoCard,
    /// The card is there and the operation failed.
    Io,
}

/// The image files B reads from the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    /// `NOTA/UPD/NEW.BIN`.
    New,
    /// `NOTA/UPD/OLD.BIN`.
    Old,
    /// `NOTA/FIRMWARE.BIN`, the owner's file.
    Firmware,
}

/// The application slot `ota_0`, as a byte range. B writes nothing else on the flash.
pub trait Flash {
    /// Erases the first `len` bytes (rounded up to whole sectors).
    fn erase(&mut self, len: u32) -> Result<(), Fault>;
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault>;
    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), Fault>;
}

/// What `otadata` says about `ota_0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ota0 {
    /// Nothing bootable: erased, never set, or invalidated by B.
    Empty,
    /// Set to boot and not started yet (or running its trial: B cannot tell, and does not run then).
    New,
    /// An image that reached its healthy start.
    Valid,
    /// A trial that restarted, crashed or hung: the bootloader marked it so.
    Aborted,
}

/// The boot choice and the slots' states (`esp_ota_*`).
pub trait Otadata {
    fn ota0(&self) -> Result<Ota0, Fault>;
    /// B is the boot target and is marked valid, so a power cut in B boots B again.
    fn mark_updater_valid(&mut self) -> Result<(), Fault>;
    /// `ota_0` is not bootable and its state is forgotten (`Empty`); B stays the boot target. Before B erases it.
    fn invalidate_ota0(&mut self) -> Result<(), Fault>;
    /// `ota_0` becomes the boot target: its state is `New`, a `Valid` one stays; `Err` when the bootloader would refuse the image.
    fn boot_ota0(&mut self) -> Result<(), Fault>;
}

/// The update's card files. Reads take `&self`; `write_plan` is atomic (`.TMP`, sync, remove, rename: the old line or the new one).
pub trait Card {
    fn present(&self) -> bool;
    /// `PLAN.TXT`'s bytes, `None` when the file does not exist.
    fn read_plan(&self) -> Result<Option<Vec<u8>>, CardError>;
    fn write_plan(&mut self, line: &[u8]) -> Result<(), CardError>;
    /// A file's length, `None` when it does not exist.
    fn len(&self, file: File) -> Result<Option<u64>, CardError>;
    fn read_at(&self, file: File, offset: u64, buf: &mut [u8]) -> Result<(), CardError>;
    /// Moves `NOTA/FIRMWARE.BIN` to `NOTA/UPD/NEW.BIN` (replacing it).
    fn adopt_firmware(&mut self) -> Result<(), CardError>;
}

/// The end of a B run.
pub trait Power {
    /// Restarts into the boot target. On the board it does not return.
    fn restart(&mut self);
    /// Deep sleep until A's pin; B wakes at the next press. On the board it does not return.
    fn deep_sleep(&mut self);
}

/// The segments of the progress bars: B's copy and A's download (`nota_ui::components::PROGRESS_SEGMENTS`, a test holds them equal).
pub const BAR_SEGMENTS: u8 = 10;

/// What B asks the panel to show (`nota_ui::screens::updater` draws them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// The progress screen: the versions, "do not remove the card" and the copy's bar; `back` when it puts
    /// the previous version back. Shown again each time `done` (of [`BAR_SEGMENTS`]) grows: the panel refreshes partly, 10 times at most.
    Installing {
        from: Version,
        to: Version,
        back: bool,
        done: u8,
    },
    /// What B needs, and why a file on the card was refused when it was.
    LastResort {
        need: Need,
        refused: Option<Refusal>,
    },
}

/// The last resort's two lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// "Insert the card".
    InsertCard,
    /// "Put a firmware file on the card".
    PutFile,
}

pub trait Screens {
    fn show(&mut self, screen: &Screen);
}

/// The `upd.*` values B writes (the key's encoding is `update::flow`'s).
pub trait UpdSettings {
    /// Adds a version to `upd.fail` (not offered again). Adding one that is there changes nothing.
    fn mark_failed(&mut self, version: &Version) -> Result<(), Fault>;
}
