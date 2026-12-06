// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CPU clock and the power-management state for the field log's `k=pm` line: the clock now, the configuration (`esp_pm_get_configuration`) and the locks held by
//! type (`esp_pm_dump_locks` written into an `fmemopen` buffer and parsed by `PmLocks::parse`).
//! Only built with the feature `fieldlog`; read once a session, at the first frame.

use core::ffi::c_void;

use esp_idf_svc::sys;
use nota_core::fieldlog::{Pm, PmLocks};

/// The dump of a dozen locks is under 700 bytes; a dump that fills the buffer is cut and unread.
const DUMP_MAX: usize = 2048;

/// The CPU clock now in MHz, for the poll line: one ROM read, no lock.
pub fn mhz() -> u32 {
    // SAFETY: as in [`snapshot`], only reads the clock frequency the chip keeps for the ROM's
    // delay functions.
    unsafe { sys::esp_rom_get_cpu_ticks_per_us() }
}

/// The state now. The clock and the configuration come from the chip; `locks` is `None` when the
/// dump cannot be written or read (the line then prints `cpu=?`).
pub fn snapshot() -> Pm {
    // SAFETY: only reads the clock frequency the chip keeps for the ROM's delay functions (MHz; the same ROM function
    // as 5.5's `ets_get_cpu_frequency`, which 6.0 no longer declares for the ESP32-S3).
    let mhz = unsafe { sys::esp_rom_get_cpu_ticks_per_us() };
    let (max_mhz, min_mhz, light_sleep) = configuration().unwrap_or((0, 0, false));
    Pm {
        up_ms: crate::power::log_timestamp_ms(),
        mhz,
        max_mhz,
        min_mhz,
        light_sleep,
        locks: dump_locks().as_deref().and_then(PmLocks::parse),
    }
}

/// `(max, min, light sleep)` of the power-management configuration, `None` when it is not
/// available (power management off, or the call fails).
fn configuration() -> Option<(u32, u32, bool)> {
    let mut config = sys::esp_pm_config_t {
        max_freq_mhz: 0,
        min_freq_mhz: 0,
        light_sleep_enable: false,
    };
    // SAFETY: `config` is a valid `esp_pm_config_t` for the duration of the call, which is the
    // structure ESP32-S3 expects behind the `void *`.
    let err = unsafe { sys::esp_pm_get_configuration(core::ptr::from_mut(&mut config).cast()) };
    (err == sys::ESP_OK).then(|| {
        (
            u32::try_from(config.max_freq_mhz).unwrap_or(0),
            u32::try_from(config.min_freq_mhz).unwrap_or(0),
            config.light_sleep_enable,
        )
    })
}

/// The text `esp_pm_dump_locks` writes, or `None` when it cannot be written or did not fit.
fn dump_locks() -> Option<String> {
    let mut buffer = vec![0u8; DUMP_MAX];
    // SAFETY: `buffer` is valid for `DUMP_MAX` bytes and outlives the stream, which is closed
    // before it is read; the mode is a NUL-terminated literal.
    let stream = unsafe {
        sys::fmemopen(
            buffer.as_mut_ptr().cast::<c_void>(),
            DUMP_MAX,
            c"w".as_ptr(),
        )
    };
    if stream.is_null() {
        return None;
    }
    // SAFETY: `stream` is the open stream just made; the dump only writes to it.
    let err = unsafe { sys::esp_pm_dump_locks(stream) };
    // SAFETY: `stream` is open and closed exactly once, which flushes it into `buffer`.
    let closed = unsafe { sys::fclose(stream) };
    if err != sys::ESP_OK || closed != 0 {
        return None;
    }
    let len = buffer.iter().position(|b| *b == 0)?;
    // A text that reaches the end of the buffer was cut, and a cut line must not be counted.
    (len + 1 < DUMP_MAX).then(|| String::from_utf8_lossy(&buffer[..len]).into_owned())
}
