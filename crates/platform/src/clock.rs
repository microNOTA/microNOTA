// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The clocks of the board: the monotonic one (`nota_core::Clock`), the system time that
//! the C library keeps, and the boot-time helpers (`nota_core::boot::BootTime`).

use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use esp_idf_svc::sys;
use nota_core::boot::BootTime;
use nota_core::{Clock, LocalTime, Millis, UnixSecs};

use crate::sysinfo;

/// Milliseconds since the application timer started (reset or wake from deep sleep).
#[derive(Debug, Clone, Copy, Default)]
pub struct UptimeClock;

impl Clock for UptimeClock {
    fn now(&self) -> Millis {
        Millis::new(u64::try_from(sysinfo::uptime_us() / 1000).unwrap_or(0))
    }
}

/// The time base of the boot sequence. `uptime_secs` is the system time (`time()`) while the
/// clock is not set: the C library keeps it on the RTC timer, which counts through deep sleep and
/// restarts but not through a power loss.
#[derive(Debug, Clone, Copy, Default)]
pub struct BootTimer;

impl Clock for BootTimer {
    fn now(&self) -> Millis {
        UptimeClock.now()
    }
}

impl BootTime for BootTimer {
    fn uptime_secs(&self) -> u64 {
        u64::try_from(system_secs()).unwrap_or(0)
    }

    fn pause(&self, duration: Millis) {
        std::thread::sleep(Duration::from_millis(duration.get()));
    }
}

/// The system time in seconds since 1970 (`time()`).
pub fn system_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The system time in milliseconds since 1970, 0 when it was never set (the field log's drift).
#[cfg(feature = "fieldlog")]
pub fn system_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

/// Sets the system time (`settimeofday`), as the boot does from the clock chip.
pub fn set_system_time(utc: UnixSecs) -> io::Result<()> {
    let value = sys::timeval {
        tv_sec: utc.get() as sys::time_t,
        tv_usec: 0,
    };
    // SAFETY: `value` is a valid `timeval` that outlives the call; a null time zone is allowed.
    let rc = unsafe { sys::settimeofday(&value, core::ptr::null()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `utc` as local time under the process time zone (`localtime_r`), the way the FAT layer sees
/// it. `None` if the C library cannot convert it.
pub fn local_time(utc: UnixSecs) -> Option<LocalTime> {
    let t = utc.get() as sys::time_t;
    // SAFETY: `tm` is plain integers, so all-zero is a valid value.
    let mut tm: sys::tm = unsafe { core::mem::zeroed() };
    // SAFETY: both pointers are valid for the call; `localtime_r` only writes `tm`.
    let converted = unsafe { sys::localtime_r(&t, &mut tm) };
    if converted.is_null() {
        return None;
    }
    LocalTime::new(
        u16::try_from(tm.tm_year + 1900).ok()?,
        u8::try_from(tm.tm_mon + 1).ok()?,
        u8::try_from(tm.tm_mday).ok()?,
        u8::try_from(tm.tm_hour).ok()?,
        u8::try_from(tm.tm_min).ok()?,
        u8::try_from(tm.tm_sec).ok()?,
    )
}
