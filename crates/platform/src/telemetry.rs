// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Platform side of the debug telemetry. Only built with the feature
//! `telemetry`: a release image has neither this counter nor the RTC slow memory data it needs.

use core::sync::atomic::{AtomicU32, Ordering};

/// Starts since the last power-up or reset. `.rtc.data` is loaded by the bootloader after every
/// start but a deep-sleep wake, so the value starts at 0 then and survives each sleep. Its
/// presence keeps the RTC slow memory powered during deep sleep (ESP-IDF `sleep_modes.c`).
#[link_section = ".rtc.data.nota_boot_count"]
static BOOT_COUNT: AtomicU32 = AtomicU32::new(0);

/// Counts this start and returns its number (1 for the first). Call once per start.
pub fn count_boot() -> u32 {
    BOOT_COUNT.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// Short wake cycles (the wake gate sent a lone press back to sleep) since the last session that
/// took the count. Kept like [`BOOT_COUNT`].
#[link_section = ".rtc.data.nota_wake_short"]
static WAKE_SHORT: AtomicU32 = AtomicU32::new(0);

/// Counts one short wake cycle; called by the wake gate just before it sleeps again.
pub fn count_wake_short() {
    WAKE_SHORT.fetch_add(1, Ordering::Relaxed);
}

/// The short wake cycles since the previous call, and resets the count. Call once per session.
pub fn take_wake_short() -> u32 {
    WAKE_SHORT.swap(0, Ordering::Relaxed)
}
