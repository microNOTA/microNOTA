// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Crash capture: a slot in `.rtc_noinit`, which a restart does not touch, filled by the Rust panic
//! hook (file and line, never the message) and by the wrap of `esp_panic_handler` (`-Wl,--wrap=esp_panic_handler`, a link argument of
//! A's binary in `firmware/build.rs`: the reason, the exception cause of the frame, up to 16 return addresses), and read at the next
//! start by [`save_previous`], which appends a `nota_core::crash::Record` to the NVS key `crash.rec`.
//!
//! The slot is `nota_core::crash::Slot` (words, magic, CRC-32): after a power-up the memory holds anything and reads as nothing.
//! The reason is settled against `esp_reset_reason` at the next start; the wrap's own is the fallback when the updater B ran in
//! between. B writes none of this and, built without the wrap, never reaches [`__wrap_esp_panic_handler`]. Nothing here wakes the
//! device, starts a timer or powers a peripheral. Like `rtc_mem`, the section keeps the RTC slow memory powered in deep sleep.
//! The wrap is flash code, as the board ran it for a fault, a Rust panic and the task watchdog (a crash with the flash cache off was
//! not tried); the stack walk is IDF's `esp_backtrace_get_next_frame` after a check of the first stack pointer.

use core::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use esp_idf_svc::sys;
use nota_core::crash::{classify, stack_sane, Record, Records, Slot, PCS_MAX, SLOT_WORDS};
use nota_core::fieldlog::reset_word;
use nota_core::format::is_plausible_time;
use nota_core::time::UnixSecs;

use crate::settings::PlatformSettings;

/// The slot's words. A fixed section name and no other `.rtc_noinit` data of this crate beside it are all that B would have to share.
#[link_section = ".rtc_noinit.nota_crash"]
static SLOT: [AtomicU32; SLOT_WORDS] = [const { AtomicU32::new(0) }; SLOT_WORDS];

/// The running image's version, for the wrap: the record names the image that crashed, which is not the one that reads it when the
/// updater put another back in between.
static VERSION: OnceLock<&'static str> = OnceLock::new();

/// B's room. The bootloader loads `.rtc.force_slow` of the image it starts to the bottom of the RTC slow memory when nothing of the
/// image's own is below it, and B has no RTC data: without these bytes B's would land on A's slot and a crash that rolled back into B
/// would reach A's next start damaged. With them B's start at `ROOM`, past everything A's release image keeps in RTC memory.
#[cfg(feature = "updater")]
const ROOM: usize = 256;

#[cfg(feature = "updater")]
#[link_section = ".rtc_noinit.nota_crash_room"]
static RESERVED: [AtomicU32; ROOM / 4] = [const { AtomicU32::new(0) }; ROOM / 4];

/// What this start collected, once.
static PREVIOUS: OnceLock<Option<Record>> = OnceLock::new();

extern "C" {
    fn __real_esp_panic_handler(info: *mut sys::panic_info_t);
    /// `esp_system/include/esp_private/system_internal.h`: the hint IDF sets before an abort that is a watchdog or a brownout.
    fn esp_reset_reason_get_hint() -> sys::esp_reset_reason_t;
}

fn load() -> Slot {
    Slot::from_words(core::array::from_fn(|i| SLOT[i].load(Ordering::Relaxed)))
}

fn store(slot: &Slot) {
    for (cell, word) in SLOT.iter().zip(slot.words()) {
        cell.store(*word, Ordering::Relaxed);
    }
}

/// Installs the panic hook (it calls the hook that was there, so the message is still printed) and notes `version`. Call once, early in
/// `main`; it also refers to the wrap, which keeps the linker from dropping it.
pub fn install(version: &'static str) {
    let _ = VERSION.set(version);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            let mut slot = load();
            slot.set_location(at.file(), at.line());
            store(&slot);
        }
        previous(info);
    }));
    let wrap: unsafe extern "C" fn(*mut sys::panic_info_t) = __wrap_esp_panic_handler;
    core::hint::black_box(wrap);
}

/// `-Wl,--wrap=esp_panic_handler` sends every panic here first: the slot is sealed with what the handler knows, then the real
/// handler runs (the dump, the restart).
///
/// # Safety
/// Called by ESP-IDF's panic path with a valid `panic_info_t` (or null).
#[no_mangle]
pub unsafe extern "C" fn __wrap_esp_panic_handler(info: *mut sys::panic_info_t) {
    // SAFETY: the panic path passes a valid pointer or null.
    if let Some(info) = unsafe { info.as_ref() } {
        // SAFETY: `info` is the panic path's own.
        unsafe { seal(info) };
    }
    // SAFETY: the real handler, linked by the wrap, takes the same pointer.
    unsafe { __real_esp_panic_handler(info) };
}

/// # Safety
/// `info.frame` is null or the exception frame of this panic.
unsafe fn seal(info: &sys::panic_info_t) {
    let frame = info.frame.cast::<sys::XtExcFrame>();
    let mut pcs = [0u32; PCS_MAX];
    // SAFETY: `frame` is null or valid (see above).
    let frame = unsafe { frame.as_ref() };
    let cause = frame.map_or(0, |f| f.exccause as u32);
    // SAFETY: the frame is the panic's own.
    let count = frame.map_or(0, |f| unsafe { walk(f, &mut pcs) });
    // SAFETY: plain reads of IDF's flag and hint.
    let (aborted, hint) = unsafe { (sys::g_panic_abort, esp_reset_reason_get_hint()) };
    let reason = classify(info.exception, hint, aborted, info.pseudo_excause, cause);
    let mut slot = load();
    slot.seal(reason, VERSION.get().copied().unwrap_or(""), &pcs[..count]);
    store(&slot);
}

/// The frame's pc and the return addresses below it, as IDF's backtrace print walks them (stopping where its sanity check fails);
/// the number of addresses written. The first stack pointer is checked first: the walk reads below it.
///
/// # Safety
/// `frame` is the exception frame of the panic.
unsafe fn walk(frame: &sys::XtExcFrame, out: &mut [u32; PCS_MAX]) -> usize {
    let mut bt = sys::esp_backtrace_frame_t {
        pc: frame.pc as u32,
        sp: frame.a1 as u32,
        next_pc: frame.a0 as u32,
        exc_frame: core::ptr::from_ref(frame).cast(),
    };
    out[0] = bt.pc;
    let mut n = 1;
    while stack_sane(bt.sp) && n < PCS_MAX && bt.next_pc != 0 {
        // SAFETY: `bt.sp` passed the check above (the first one) or the previous call's own sanity check.
        if !unsafe { sys::esp_backtrace_get_next_frame(&mut bt) } {
            break;
        }
        out[n] = bt.pc;
        n += 1;
    }
    n
}

/// The crash the previous run left, once per start: it becomes a `Record` with this start's time and reset reason, is
/// appended to `crash.rec` and the slot is cleared (a failed write is logged and not retried: the record would repeat at every
/// start). Call once, after the system time is set and the settings are usable. The log line says the reason only.
pub fn save_previous(settings: &mut PlatformSettings) -> Option<&'static Record> {
    PREVIOUS
        .get_or_init(|| {
            let slot = load();
            store(&Slot::empty());
            let utc =
                Some(UnixSecs::new(crate::clock::system_secs())).filter(|&t| is_plausible_time(t));
            let word = reset_word(crate::sysinfo::reset_reason_code());
            let record = slot.read()?.into_record(utc, word);
            keep(settings, &record);
            Some(record)
        })
        .as_ref()
}

fn keep(settings: &mut PlatformSettings, record: &Record) {
    let stored = settings.crash_blob().unwrap_or_else(|e| {
        log::warn!("crash: records not read ({e}), starting a new list");
        None
    });
    let blob = Records::append_blob(stored.as_deref(), record.clone());
    match settings.store_crash_blob(&blob) {
        Ok(()) => log::warn!(
            "crash: the last run ended in {}, record kept",
            record.reason()
        ),
        Err(e) => log::error!("crash: record not kept: {e}"),
    }
}

/// B only: refers to the reserved room so the linker keeps it (the section is not kept by the linker script).
#[cfg(feature = "updater")]
pub fn reserve_room() -> usize {
    core::hint::black_box(&RESERVED).len()
}

/// The record `save_previous` made at this start, for the field log's line.
pub fn collected() -> Option<&'static Record> {
    PREVIOUS.get().and_then(Option::as_ref)
}

/// Forgets a crash the slot holds (the reset that erases the device).
pub fn clear() {
    store(&Slot::empty());
}

/// Whether the dump partition holds a valid core dump: an open device's, as today. A locked device's table has no such partition.
pub fn core_dump_kept() -> bool {
    // SAFETY: only reads the partition table (a pointer into it or null) and the dump's header.
    unsafe {
        let part = sys::esp_partition_find_first(
            sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
            sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_COREDUMP,
            core::ptr::null(),
        );
        !part.is_null() && sys::esp_core_dump_image_check() == sys::ESP_OK
    }
}
