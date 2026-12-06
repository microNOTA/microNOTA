// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device-side steps of the reset that need the chip:
//! the crash dump partition, and the pieces of RAM that survive a restart. The card, the clock
//! chip and the settings storage have their own modules ([`crate::fatvfs`], [`crate::rtc`],
//! [`crate::settings`]).

use esp_idf_svc::sys::{self, EspError};

/// Erases the whole `coredump` partition: a dump can hold memory, the transcription key included
/// A board without that partition has nothing to erase.
pub fn erase_core_dump() -> Result<(), EspError> {
    // SAFETY: `esp_partition_find_first` returns a pointer into the static partition table or
    // null; it is only read and passed to `esp_partition_erase_range`, which takes the whole
    // partition (offset 0, its own size, a multiple of the sector size).
    unsafe {
        let part = sys::esp_partition_find_first(
            sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
            sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_COREDUMP,
            core::ptr::null(),
        );
        if part.is_null() {
            return Ok(());
        }
        sys::esp!(sys::esp_partition_erase_range(
            part,
            0,
            (*part).size as usize
        ))
    }
}
