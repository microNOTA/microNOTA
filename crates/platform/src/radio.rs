// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Observations about the radio stack, used to prove that Wi-Fi is fully shut down after the
//! time sync.

use std::sync::atomic::{AtomicBool, Ordering};

use esp_idf_svc::sys;

/// A Wi-Fi driver was started since the boot: `esp_random` is a true generator from then on.
static HAS_RUN: AtomicBool = AtomicBool::new(false);

/// Called when a driver is created.
pub(crate) fn note_started() {
    HAS_RUN.store(true, Ordering::Release);
}

/// Whether the radio has run since the boot, so that [`crate::sysinfo::random_u64`] can be
/// trusted for an identity such as the outbox epoch.
pub fn has_run() -> bool {
    HAS_RUN.load(Ordering::Acquire)
}

/// `true` while the Wi-Fi driver is initialized (`esp_wifi_init` done, `esp_wifi_deinit` not yet).
pub fn wifi_initialized() -> bool {
    let mut mode: sys::wifi_mode_t = 0;
    // SAFETY: `mode` is a valid out-pointer; the call only reads driver state and reports
    // `ESP_ERR_WIFI_NOT_INIT` when the driver is not initialized.
    let code = unsafe { sys::esp_wifi_get_mode(&mut mode) };
    code != sys::ESP_ERR_WIFI_NOT_INIT
}

/// Number of network interfaces that exist in `esp_netif`.
pub fn netif_count() -> usize {
    // SAFETY: only reads a counter of the netif list.
    unsafe { sys::esp_netif_get_nr_of_ifs() }
}
