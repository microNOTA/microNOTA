// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The OTA slots: `Slot` is an app partition of the table with its
//! `otadata` state; `Ota0Flash` and `OtaData` are B's `Flash` and `Otadata` ports (`ota_0` and the boot choice); `OtaRollback` is A's
//! `Rollback` port (the trial's state, marking valid, the one-shot `P_UPD_HEALTHY` restart, B as the boot target); `OwnImage` reads A's
//! own signed image out of `ota_0` (the flash layer decrypts it on a locked device). Rollback is IDF's own: the bootloader
//! marks a trial that restarts *aborted*, and B reads an image it refused (*pending verify*) as aborted too. `mark_running_valid` is
//! what B does first, so that a power cut in B boots B again.

use core::ffi::c_void;

use esp_idf_svc::sys::{self, EspError};
use nota_core::params::K_COPY_CHUNK;
use nota_core::time::Millis;
use nota_core::update::flow::ports::Rollback;
use nota_core::update::image::{self, ImageError, ImageSource, Kind};
use nota_core::update::updater::{Fault, Flash, Ota0, Otadata};

use crate::memory::{is_internal_ram, InternalBuffer};

/// Flash sector: what an erase rounds up to.
const SECTOR: usize = 4096;

/// Marks the running image valid and cancels the rollback of a trial (`esp_ota_mark_app_valid_cancel_rollback`).
pub fn mark_running_valid() -> Result<(), EspError> {
    // SAFETY: no arguments; it reads the running partition and writes its `otadata` entry under the OTA lock.
    sys::esp!(unsafe { sys::esp_ota_mark_app_valid_cancel_rollback() })
}

fn not_found() -> EspError {
    EspError::from_infallible::<{ sys::ESP_ERR_NOT_FOUND }>()
}

/// An image's rollback state in `otadata` (`esp_ota_img_states_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Set to boot, not started yet.
    New,
    /// Started by the bootloader and not marked valid: a trial.
    PendingVerify,
    Valid,
    /// Marked invalid by its own code.
    Invalid,
    /// A trial that restarted or crashed: the bootloader's mark.
    Aborted,
    /// No rollback information (the image boots without limits).
    Undefined,
}

impl State {
    fn from_raw(raw: sys::esp_ota_img_states_t) -> State {
        match raw {
            sys::esp_ota_img_states_t_ESP_OTA_IMG_NEW => State::New,
            sys::esp_ota_img_states_t_ESP_OTA_IMG_PENDING_VERIFY => State::PendingVerify,
            sys::esp_ota_img_states_t_ESP_OTA_IMG_VALID => State::Valid,
            sys::esp_ota_img_states_t_ESP_OTA_IMG_INVALID => State::Invalid,
            sys::esp_ota_img_states_t_ESP_OTA_IMG_ABORTED => State::Aborted,
            _ => State::Undefined,
        }
    }
}

/// An app partition of the table (`ota_0`: A, `ota_1`: B).
#[derive(Clone, Copy)]
pub struct Slot(*const sys::esp_partition_t);

// SAFETY: the pointer is into the partition table, which lives for the whole program and is never written after start-up.
unsafe impl Send for Slot {}
// SAFETY: as above; every method only reads the entry or calls the partition API, which locks for itself.
unsafe impl Sync for Slot {}

impl Slot {
    fn find(subtype: sys::esp_partition_subtype_t) -> Option<Slot> {
        // SAFETY: a plain lookup in the partition table; the label is a null pointer (any).
        let part = unsafe {
            sys::esp_partition_find_first(
                sys::esp_partition_type_t_ESP_PARTITION_TYPE_APP,
                subtype,
                core::ptr::null(),
            )
        };
        (!part.is_null()).then_some(Slot(part))
    }

    /// `ota_0`, where A lives.
    pub fn ota_0() -> Option<Slot> {
        Slot::find(sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_APP_OTA_0)
    }

    /// `ota_1`, B's slot; a device installed before the current flash layout has none.
    pub fn ota_1() -> Option<Slot> {
        Slot::find(sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_APP_OTA_1)
    }

    /// The slot the running image was started from.
    pub fn running() -> Option<Slot> {
        // SAFETY: returns a pointer into the partition table or null.
        let part = unsafe { sys::esp_ota_get_running_partition() };
        (!part.is_null()).then_some(Slot(part))
    }

    pub fn size(&self) -> usize {
        // SAFETY: `self.0` is a partition table entry, valid for the program's life.
        unsafe { (*self.0).size as usize }
    }

    pub fn address(&self) -> u32 {
        // SAFETY: as in `size`.
        unsafe { (*self.0).address }
    }

    /// Reads `buf.len()` bytes from `offset` (decrypted when the partition is encrypted).
    pub fn read(&self, offset: usize, buf: &mut [u8]) -> Result<(), EspError> {
        // SAFETY: `buf` is a live, writable slice of the length given; the partition is valid.
        sys::esp!(unsafe {
            sys::esp_partition_read(self.0, offset, buf.as_mut_ptr().cast(), buf.len())
        })
    }

    /// The state `otadata` holds for this slot; `None` when it holds no entry (never set, or forgotten by `invalidate_ota0`).
    pub fn state(&self) -> Result<Option<State>, EspError> {
        let mut raw: sys::esp_ota_img_states_t = 0;
        // SAFETY: the partition is valid; `raw` is a live local the call writes.
        let code = unsafe { sys::esp_ota_get_state_partition(self.0, &mut raw) };
        match EspError::from(code) {
            None => Ok(Some(State::from_raw(raw))),
            Some(e) if e.code() == sys::ESP_ERR_NOT_FOUND => Ok(None),
            Some(e) => Err(e),
        }
    }

    /// Makes this slot the one the bootloader starts next; IDF checks the image first and the slot's state becomes `New`.
    pub fn set_boot(&self) -> Result<(), EspError> {
        // SAFETY: the partition is valid; the call verifies the image and writes `otadata`.
        sys::esp!(unsafe { sys::esp_ota_set_boot_partition(self.0) })
    }

    fn is(&self, other: &Slot) -> bool {
        self.address() == other.address()
    }
}

/// Whether the table has B's slot: without it the update cannot start (`start::Facts::updater_slot`).
pub fn updater_slot_present() -> bool {
    Slot::ota_1().is_some()
}

/// B's version from the descriptor in `ota_1`; `None` without the slot, without an image or with an image that is not B
/// (`ABOUT ›` shows `NONE`).
pub fn updater_version() -> Option<u32> {
    let slot = Slot::ota_1()?;
    let view = SlotView {
        slot,
        len: slot.size() as u64,
    };
    let header = image::parse_header(&view).ok()?;
    match image::read_descriptor(&view, &header).ok()?.kind {
        Kind::B { updater_version } => Some(updater_version),
        Kind::A { .. } => None,
    }
}

/// A partition read as bytes, `len` of them.
struct SlotView {
    slot: Slot,
    len: u64,
}

impl ImageSource for SlotView {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(ImageError::Read)?;
        if end > self.len {
            return Err(ImageError::Read);
        }
        let offset = usize::try_from(offset).map_err(|_| ImageError::Read)?;
        self.slot.read(offset, buf).map_err(|_| ImageError::Read)
    }
}

/// A's own signed image in `ota_0`: the length comes from its header (`image::slot_len`), so the keeping copies the image
/// and its signature sector and nothing of the blank flash after it. The flash layer decrypts a locked device's slot on the read.
pub struct OwnImage(SlotView);

impl OwnImage {
    /// `Err(Read)` when A does not run from `ota_0`; the image errors of `slot_len` when the slot holds no whole signed image (a
    /// development image flashed unsigned): the keeping then fails with `Keep::Source`.
    pub fn open() -> Result<OwnImage, ImageError> {
        let (running, ota_0) = (Slot::running(), Slot::ota_0());
        let slot = match (running, ota_0) {
            (Some(r), Some(a)) if r.is(&a) => a,
            _ => return Err(ImageError::Read),
        };
        let mut view = SlotView {
            slot,
            len: slot.size() as u64,
        };
        view.len = image::slot_len(&view)?;
        Ok(OwnImage(view))
    }
}

impl ImageSource for OwnImage {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ImageError> {
        self.0.read_at(offset, buf)
    }
}

/// B's `Flash` port: `ota_0` and nothing else. A write goes in `K_COPY_CHUNK` pieces from internal RAM (from PSRAM `esp_flash_write`
/// moves 32 bytes per operation) and each piece is read back and compared before the next, so a bad write ends the copy at
/// once; the machine's hash of the whole slot stays its own check.
pub struct Ota0Flash {
    slot: Slot,
    stage: InternalBuffer,
    back: InternalBuffer,
}

impl Ota0Flash {
    pub fn new() -> Result<Ota0Flash, EspError> {
        let slot = Slot::ota_0().ok_or_else(not_found)?;
        let piece = chunk();
        Ok(Ota0Flash {
            slot,
            stage: InternalBuffer::new(piece)?,
            back: InternalBuffer::new(piece)?,
        })
    }

    fn write_piece(&mut self, offset: usize, data: &[u8]) -> Result<(), Fault> {
        let source: &[u8] = if is_internal_ram(data.as_ptr() as usize) {
            data
        } else {
            let staged = self.stage.get_mut(..data.len()).ok_or(Fault)?;
            staged.copy_from_slice(data);
            staged
        };
        // SAFETY: `source` is a live slice of the length given; the range was checked against the slot's size by the caller.
        let written = sys::esp!(unsafe {
            sys::esp_partition_write(self.slot.0, offset, source.as_ptr().cast(), source.len())
        });
        written.map_err(|e| {
            log::warn!("ota: write at {offset:#x}: {e}");
            Fault
        })?;
        let back = self.back.get_mut(..data.len()).ok_or(Fault)?;
        self.slot.read(offset, back).map_err(|e| {
            log::warn!("ota: read-back at {offset:#x}: {e}");
            Fault
        })?;
        if back != data {
            log::warn!("ota: read-back at {offset:#x} differs");
            return Err(Fault);
        }
        Ok(())
    }
}

fn chunk() -> usize {
    usize::try_from(K_COPY_CHUNK.get()).unwrap_or(SECTOR)
}

impl Flash for Ota0Flash {
    fn erase(&mut self, len: u32) -> Result<(), Fault> {
        let len = (len as usize).next_multiple_of(SECTOR);
        if len > self.slot.size() {
            return Err(Fault);
        }
        let mut done = 0;
        while done < len {
            let piece = (len - done).min(chunk());
            // SAFETY: the partition is valid and the range lies inside it (checked above), sector aligned.
            sys::esp!(unsafe { sys::esp_partition_erase_range(self.slot.0, done, piece) })
                .map_err(|e| {
                    log::warn!("ota: erase at {done:#x}: {e}");
                    Fault
                })?;
            done += piece;
            nota_core::pause::point();
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault> {
        let offset = offset as usize;
        match offset.checked_add(data.len()) {
            Some(end) if end <= self.slot.size() => {}
            _ => return Err(Fault),
        }
        for (i, piece) in data.chunks(chunk()).enumerate() {
            self.write_piece(offset + i * chunk(), piece)?;
            nota_core::pause::point();
        }
        Ok(())
    }

    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), Fault> {
        self.slot.read(offset as usize, buf).map_err(|e| {
            log::warn!("ota: read at {offset:#x}: {e}");
            Fault
        })
    }
}

/// B's `Otadata` port: the boot choice and `ota_0`'s state.
pub struct OtaData {
    ota_0: Slot,
    updater: Slot,
}

impl OtaData {
    pub fn new() -> Result<OtaData, EspError> {
        Ok(OtaData {
            ota_0: Slot::ota_0().ok_or_else(not_found)?,
            updater: Slot::ota_1().ok_or_else(not_found)?,
        })
    }
}

impl Otadata for OtaData {
    /// `Empty` without an entry; a trial the bootloader refused reads *pending verify* in B and counts as `Aborted`, so does *invalid*.
    fn ota0(&self) -> Result<Ota0, Fault> {
        let state = self.ota_0.state().map_err(|e| {
            log::warn!("ota: ota_0 state: {e}");
            Fault
        })?;
        Ok(match state {
            None => Ota0::Empty,
            Some(State::New) => Ota0::New,
            Some(State::Valid | State::Undefined) => Ota0::Valid,
            Some(State::PendingVerify | State::Aborted | State::Invalid) => Ota0::Aborted,
        })
    }

    fn mark_updater_valid(&mut self) -> Result<(), Fault> {
        if !Slot::running().is_some_and(|r| r.is(&self.updater)) {
            return Err(Fault);
        }
        mark_running_valid().map_err(|e| {
            log::warn!("ota: mark B valid: {e}");
            Fault
        })
    }

    /// IDF forgets the entry of the slot B is not (it refuses when there is none, which already reads `Empty`).
    fn invalidate_ota0(&mut self) -> Result<(), Fault> {
        // SAFETY: no arguments; it erases the inactive `otadata` sector under the OTA lock.
        let code = unsafe { sys::esp_ota_invalidate_inactive_ota_data_slot() };
        match self.ota_0.state() {
            Ok(None) => Ok(()),
            _ => {
                log::warn!("ota: ota_0's entry stays (invalidate returned {code})");
                Err(Fault)
            }
        }
    }

    /// IDF verifies the image first (`Err` when the bootloader would refuse it) and writes the entry as *new*, also over a valid one:
    /// the slot then starts on trial and A's healthy start marks it valid again.
    fn boot_ota0(&mut self) -> Result<(), Fault> {
        self.ota_0.set_boot().map_err(|e| {
            log::warn!("ota: boot ota_0: {e}");
            Fault
        })
    }
}

/// The trial's restart: B takes over when A does not prove itself (`esp_restart`, from the `esp_timer` task).
unsafe extern "C" fn restart_callback(_arg: *mut c_void) {
    // SAFETY: no arguments; the chip restarts and the call does not return.
    unsafe { sys::esp_restart() }
}

/// An `esp_timer` handle, owned by one `OtaRollback`.
struct Timer(sys::esp_timer_handle_t);

// SAFETY: an `esp_timer` handle is an opaque pointer that the timer API accepts from any task.
unsafe impl Send for Timer {}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: the handle came from `esp_timer_create` and is deleted once; stopping a stopped timer only returns an error.
        unsafe {
            sys::esp_timer_stop(self.0);
            sys::esp_timer_delete(self.0);
        }
    }
}

/// A's `Rollback` port: the running slot's trial state, marking it valid, the one-shot restart that ends a
/// trial in B, and B as the next boot target.
#[derive(Default)]
pub struct OtaRollback {
    timer: Option<Timer>,
}

impl OtaRollback {
    pub fn new() -> OtaRollback {
        OtaRollback::default()
    }

    fn handle(&mut self) -> Option<sys::esp_timer_handle_t> {
        if self.timer.is_none() {
            let args = sys::esp_timer_create_args_t {
                callback: Some(restart_callback),
                dispatch_method: sys::esp_timer_dispatch_t_ESP_TIMER_TASK,
                name: c"trial".as_ptr(),
                ..Default::default()
            };
            let mut handle: sys::esp_timer_handle_t = core::ptr::null_mut();
            // SAFETY: `args` is valid for the call (the library copies it) and `handle` is a valid out-pointer.
            if unsafe { sys::esp_timer_create(&args, &mut handle) } != sys::ESP_OK {
                return None;
            }
            self.timer = Some(Timer(handle));
        }
        self.timer.as_ref().map(|t| t.0)
    }
}

impl Rollback for OtaRollback {
    /// A slot with no entry is no trial (nothing was set to boot); an unreadable one is, as the flow counts it.
    fn pending(&self) -> Result<bool, Fault> {
        let slot = Slot::running().ok_or(Fault)?;
        match slot.state() {
            Ok(Some(State::New | State::PendingVerify)) => Ok(true),
            Ok(_) => Ok(false),
            Err(e) => {
                log::warn!("ota: running state: {e}");
                Err(Fault)
            }
        }
    }

    fn mark_valid(&mut self) -> Result<(), Fault> {
        mark_running_valid().map_err(|e| {
            log::warn!("ota: mark valid: {e}");
            Fault
        })
    }

    fn arm_restart(&mut self, after: Millis) {
        let Some(handle) = self.handle() else {
            log::error!("ota: the trial's timer was not created");
            return;
        };
        // SAFETY: the handle is valid while `self.timer` holds it; stopping a timer that is not running only returns an error.
        unsafe { sys::esp_timer_stop(handle) };
        // SAFETY: as above; the callback is `restart_callback`.
        let started =
            unsafe { sys::esp_timer_start_once(handle, after.get().saturating_mul(1000)) };
        if started != sys::ESP_OK {
            log::error!("ota: the trial's timer did not start ({started})");
        }
    }

    fn cancel_restart(&mut self) {
        self.timer = None;
    }

    fn boot_updater(&mut self) -> Result<(), Fault> {
        let slot = Slot::ota_1().ok_or(Fault)?;
        slot.set_boot().map_err(|e| {
            log::warn!("ota: boot ota_1: {e}");
            Fault
        })
    }

    fn restart(&mut self) {
        // The install thread never gets to log its own end (the restart does not return): its stack margin is said here.
        let task = crate::sysinfo::current_task();
        log::info!(
            "ota: restarting into the boot target from {}, stack never below {} B free",
            task.name,
            task.stack_min_free
        );
        // SAFETY: no arguments; the chip restarts into the boot target and the call does not return.
        unsafe { sys::esp_restart() }
    }
}
