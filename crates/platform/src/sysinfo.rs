// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Read-only facts about the running system: memory, flash, partitions, reset reason, tasks.

use std::ffi::CStr;

use esp_idf_svc::sys;

/// Heap figures in bytes; `psram_*` are zero without PSRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfo {
    pub internal_total: usize,
    pub internal_free: usize,
    pub internal_min_free: usize,
    pub internal_largest_block: usize,
    pub psram_total: usize,
    pub psram_free: usize,
}

pub fn memory() -> MemoryInfo {
    let internal = sys::MALLOC_CAP_INTERNAL;
    let psram = sys::MALLOC_CAP_SPIRAM;
    // SAFETY: the `heap_caps_*` getters only read allocator statistics and accept any capability mask.
    unsafe {
        MemoryInfo {
            internal_total: sys::heap_caps_get_total_size(internal),
            internal_free: sys::heap_caps_get_free_size(internal),
            internal_min_free: sys::heap_caps_get_minimum_free_size(internal),
            internal_largest_block: sys::heap_caps_get_largest_free_block(internal),
            psram_total: sys::heap_caps_get_total_size(psram),
            psram_free: sys::heap_caps_get_free_size(psram),
        }
    }
}

/// Size of the main flash chip in bytes.
pub fn flash_size_bytes() -> Result<u32, sys::EspError> {
    let mut size: u32 = 0;
    // SAFETY: a null chip pointer selects the default flash chip; `size` is a valid out-pointer.
    sys::esp!(unsafe { sys::esp_flash_get_size(core::ptr::null_mut(), &mut size) })?;
    Ok(size)
}

/// Size of the PSRAM the system initialized, 0 if there is none.
pub fn psram_size_bytes() -> usize {
    // SAFETY: only reads a value the PSRAM driver stored at startup.
    unsafe { sys::esp_psram_get_size() }
}

/// The memory sizes this board reports. With the `fake-unsupported` feature (debug builds only) the
/// PSRAM is reported as missing, to see the unsupported-hardware path.
pub fn hardware_facts() -> nota_core::HardwareFacts {
    nota_core::HardwareFacts {
        flash_bytes: u64::from(flash_size_bytes().unwrap_or(0)),
        psram_bytes: if cfg!(feature = "fake-unsupported") {
            0
        } else {
            psram_size_bytes() as u64
        },
    }
}

/// `Ok` with the facts if the board has the required flash and PSRAM.
pub fn check_hardware() -> Result<nota_core::HardwareFacts, nota_core::Unsupported> {
    let facts = hardware_facts();
    nota_core::hardware::check(facts).map(|()| facts)
}

/// Microseconds since the system timer started (shortly before `main`).
pub fn uptime_us() -> i64 {
    // SAFETY: the high-resolution timer is initialized before `main`.
    unsafe { sys::esp_timer_get_time() }
}

pub fn idf_version() -> String {
    // SAFETY: returns a pointer to a static NUL-terminated string.
    let text = unsafe { CStr::from_ptr(sys::esp_get_idf_version()) };
    text.to_string_lossy().into_owned()
}

/// The raw `esp_reset_reason_t` value of this boot.
pub fn reset_reason_code() -> u32 {
    // SAFETY: only reads the reset reason latched at boot.
    unsafe { sys::esp_reset_reason() }
}

pub fn reset_reason() -> &'static str {
    reset_reason_name(reset_reason_code())
}

/// Name of an `esp_reset_reason_t` value; `0` (unknown or an unused history slot) is "unknown".
pub fn reset_reason_name(code: u32) -> &'static str {
    match code {
        sys::esp_reset_reason_t_ESP_RST_POWERON => "power-on",
        sys::esp_reset_reason_t_ESP_RST_EXT => "external pin",
        sys::esp_reset_reason_t_ESP_RST_SW => "software (esp_restart)",
        sys::esp_reset_reason_t_ESP_RST_PANIC => "panic",
        sys::esp_reset_reason_t_ESP_RST_INT_WDT => "interrupt watchdog",
        sys::esp_reset_reason_t_ESP_RST_TASK_WDT => "task watchdog",
        sys::esp_reset_reason_t_ESP_RST_WDT => "other watchdog",
        sys::esp_reset_reason_t_ESP_RST_DEEPSLEEP => "deep sleep",
        sys::esp_reset_reason_t_ESP_RST_BROWNOUT => "brownout",
        sys::esp_reset_reason_t_ESP_RST_USB => "USB",
        sys::esp_reset_reason_t_ESP_RST_UNKNOWN => "unknown",
        _ => "other",
    }
}

/// `true` for a software reset (`esp_restart`).
pub fn is_software_reset() -> bool {
    // SAFETY: only reads the reset reason latched at boot.
    unsafe { sys::esp_reset_reason() == sys::esp_reset_reason_t_ESP_RST_SW }
}

/// One entry of the partition table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionInfo {
    pub label: String,
    pub kind: u32,
    pub subtype: u32,
    pub address: u32,
    pub size: u32,
}

pub fn partitions() -> Vec<PartitionInfo> {
    let mut found = Vec::new();
    // SAFETY: the iterator returned by `esp_partition_find` is advanced with
    // `esp_partition_next`, which releases it and returns null at the end; the pointers from
    // `esp_partition_get` point into the static partition table and are only read.
    unsafe {
        let mut iter = sys::esp_partition_find(
            sys::esp_partition_type_t_ESP_PARTITION_TYPE_ANY,
            sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_ANY,
            core::ptr::null(),
        );
        while !iter.is_null() {
            let part = sys::esp_partition_get(iter);
            if !part.is_null() {
                let part = &*part;
                found.push(PartitionInfo {
                    label: CStr::from_ptr(part.label.as_ptr())
                        .to_string_lossy()
                        .into_owned(),
                    kind: part.type_ as u32,
                    subtype: part.subtype as u32,
                    address: part.address,
                    size: part.size,
                });
            }
            iter = sys::esp_partition_next(iter);
        }
    }
    found
}

/// What the calling FreeRTOS task looks like from the inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    pub name: String,
    pub priority: u32,
    pub core: i32,
    /// Smallest amount of free stack the task has ever had, in bytes.
    pub stack_min_free: u32,
}

pub fn current_task() -> TaskInfo {
    // SAFETY: all calls refer to the calling task, which exists; the name pointer is a
    // NUL-terminated string owned by the task control block and copied before returning.
    unsafe {
        let handle = sys::xTaskGetCurrentTaskHandle();
        TaskInfo {
            name: CStr::from_ptr(sys::pcTaskGetName(handle))
                .to_string_lossy()
                .into_owned(),
            priority: sys::uxTaskPriorityGet(handle),
            core: sys::xTaskGetCoreID(handle),
            stack_min_free: sys::uxTaskGetStackHighWaterMark(handle),
        }
    }
}

/// Number of FreeRTOS tasks that exist now (system tasks included).
pub fn task_count() -> u32 {
    // SAFETY: only reads the task counter.
    unsafe { sys::uxTaskGetNumberOfTasks() }
}

/// 64 random bits (`esp_random`; a true generator only while the radio runs, which is when the
/// multipart boundary of a request is made).
pub fn random_u64() -> u64 {
    // SAFETY: `esp_random` has no preconditions.
    let (high, low) = unsafe { (sys::esp_random(), sys::esp_random()) };
    (u64::from(high) << 32) | u64::from(low)
}
