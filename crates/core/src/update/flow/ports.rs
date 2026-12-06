// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ports A's update flow acts through: `Staging` is the update's card files beyond B's `Card`
//! (the download file, `NEW.BIN`, `OLD.BIN`, `PLAN.TXT`'s removal; `nota_storage::updfiles::UpdFiles` implements it), `Fetch` is the release
//! image over HTTP (the release client; the sim's `FakeFetch`), `Rollback` is A's own slot and the one-shot trial timer, `Watch` is
//! what the owner sees and does (the recording gesture, the phase, the bytes). The flow never sees an asset URL: a `Fetch` is made for one
//! release by the caller, so nothing here can leak a token the URL may carry .

use super::super::image::ImageSource;
use super::super::updater::{Card, CardError, Fault};
use crate::time::Millis;

/// A file of the update's folder (or the owner's file) read as an image or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// `NOTA/UPD/NEW.TMP`, the download in progress.
    Tmp,
    /// `NOTA/UPD/NEW.BIN`.
    New,
    /// `NOTA/UPD/OLD.BIN`.
    Old,
    /// `NOTA/FIRMWARE.BIN`, the owner's file.
    Firmware,
}

/// Why keeping the running image failed (`Staging::write_old`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// The running image cannot be read (or has nothing).
    Source,
    /// The card failed.
    Card,
    /// What the card holds is not what was written (the file is removed again).
    Mismatch,
}

/// The download file, open for appending; each `append` is written and synced, so `len` is what survives a cut.
pub trait Append {
    fn len(&self) -> u64;

    fn append(&mut self, bytes: &[u8]) -> Result<(), CardError>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The update's card files beyond B's `Card`: the same object serves both (B's reads, A's writes).
pub trait Staging: Card {
    /// `NEW.TMP`'s length, `None` without the file: the `Range` start.
    fn tmp_len(&self) -> Result<Option<u64>, CardError>;
    /// Opens `NEW.TMP` for appending (made when missing); `restart` throws what it holds away first.
    fn download(&mut self, restart: bool) -> Result<Box<dyn Append + '_>, CardError>;
    /// `NEW.TMP` (complete and checked) becomes `NEW.BIN`, replacing an older one.
    fn promote(&mut self) -> Result<(), CardError>;
    /// Removes a file; one that is not there is fine.
    fn remove(&mut self, part: Part) -> Result<(), CardError>;
    /// Removes `PLAN.TXT` and a `PLAN.TMP` beside it.
    fn remove_plan(&mut self) -> Result<(), CardError>;
    /// A file as an image, `None` when it does not exist.
    fn source(&self, part: Part) -> Result<Option<Box<dyn ImageSource + '_>>, CardError>;
    /// Moves `OLD.BIN` to `NEW.BIN` (replacing it): installing the kept previous version.
    fn adopt_old(&mut self) -> Result<(), CardError>;
    /// Copies `src` to `OLD.BIN` and reads it back; the SHA-256 is the plan's `old` field.
    fn write_old(&mut self, src: &dyn ImageSource) -> Result<[u8; 32], Keep>;
}

/// How the server answered a request for the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// The body starts at the offset asked for (`206`, or `200` for offset 0).
    Resumed,
    /// The body is the whole image although an offset was asked for (`200`): the part on the card is worthless.
    Whole,
}

/// Why the image could not be fetched or its body broke off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// No network or no answer within `P_UPD_TIMEOUT`.
    Unreachable,
    /// The server answered something else than the image.
    Refused,
    /// The connection broke during the body.
    Cut,
}

/// The release image over HTTP, for one release. The radio is the caller's: it is up for the call and goes down after `close`.
pub trait Fetch {
    /// Asks for the image from byte `from` (a `Range` request when above 0).
    fn open(&mut self, from: u64) -> Result<Reply, FetchError>;
    /// The next piece of the body into `buf`; `Ok(0)` is its end. May block up to the request timeout.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, FetchError>;
    /// Ends the request; the connection is not needed any more.
    fn close(&mut self);
}

/// A's own slot (`ota_0`), the updater's slot and the trial timer (esp_ota_*, `esp_timer`).
pub trait Rollback {
    /// The running image is on trial: set to boot by B and not marked valid yet.
    fn pending(&self) -> Result<bool, Fault>;
    /// The running image proved itself.
    fn mark_valid(&mut self) -> Result<(), Fault>;
    /// A one-shot restart after `after`: a trial that does not become valid ends in B.
    fn arm_restart(&mut self, after: Millis);
    fn cancel_restart(&mut self);
    /// B becomes the boot target (A's hand-over).
    fn boot_updater(&mut self) -> Result<(), Fault>;
    /// Restarts into the boot target. On the board it does not return.
    fn restart(&mut self);
}

/// What the update's screens show, so the buttons know whose they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nothing runs.
    Idle,
    /// The image comes in; the buttons are the owner's (the recording gesture stops it).
    Downloading,
    /// The image is read once more for its size, hash and signature.
    Checking,
    /// A copies itself to `OLD.BIN`.
    Keeping,
    /// The plan is written and B is the boot target.
    HandingOver,
    /// The new A runs on trial, up to its healthy start.
    Trial,
}

impl Phase {
    /// From the keeping of the old version to the new A's healthy start the buttons answer only the update's screens.
    pub const fn owns_buttons(self) -> bool {
        matches!(self, Phase::Keeping | Phase::HandingOver | Phase::Trial)
    }
}

/// The owner's side of a run.
pub trait Watch {
    /// A recording is wanted or running: the download stops at once.
    fn recording_first(&mut self) -> bool;
    /// The update takes the buttons for the keeping and the hand-over, unless a recording is wanted or running. **One step**: a
    /// gesture made after `true` is the update's to ignore, one made before makes this `false` (a restart must never cut a recording
    /// that began in the gap between a poll and the phase change). `phase(Idle)` gives the buttons back.
    fn take_buttons(&mut self) -> bool;
    fn phase(&mut self, phase: Phase);
    /// The download's progress; `total` is the image's size.
    fn progress(&mut self, _done: u64, _total: u64) {}
}
