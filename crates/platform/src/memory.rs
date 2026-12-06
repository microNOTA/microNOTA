// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed buffers in internal RAM that the SD host and I2S can use directly (the audio
//! block pool): allocated once, never in PSRAM, never moved. `InternalSamples` is the pre-roll
//! ring's `i16` storage.

use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;

use esp_idf_svc::sys::{self, EspError};

/// Where a buffer must not live: the SD host and the I2S DMA read and write internal RAM, and
/// buffers above `SPIRAM_MALLOC_ALWAYSINTERNAL` (32 KiB) go to PSRAM unless asked otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotInternal {
    pub what: &'static str,
    pub address: usize,
}

impl core::fmt::Display for NotInternal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{} at {:#x} is not in internal RAM",
            self.what, self.address
        )
    }
}

impl std::error::Error for NotInternal {}

/// Whether `address` lies in the internal data RAM of the chip.
pub fn is_internal_ram(address: usize) -> bool {
    (sys::SOC_DRAM_LOW as usize..sys::SOC_DRAM_HIGH as usize).contains(&address)
}

/// Checks that a buffer meant for DMA, the SD host or an ISR lives in internal RAM (those buffers come from [`InternalBuffer`]). An empty slice always passes.
pub fn require_internal<T>(buffer: &[T], what: &'static str) -> Result<(), NotInternal> {
    let address = buffer.as_ptr() as usize;
    if buffer.is_empty() || is_internal_ram(address) {
        Ok(())
    } else {
        Err(NotInternal { what, address })
    }
}

const CAPS: u32 = sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_DMA | sys::MALLOC_CAP_8BIT;

/// A zero-filled byte buffer from the internal, DMA-capable heap.
pub struct InternalBuffer {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: the buffer is owned by this value alone; the memory is plain bytes that no other code
// holds a pointer to, so moving it to another thread is sound.
unsafe impl Send for InternalBuffer {}

impl InternalBuffer {
    /// Allocates `len` bytes of internal DMA-capable RAM, or fails with `ESP_ERR_NO_MEM`.
    pub fn new(len: usize) -> Result<Self, EspError> {
        // SAFETY: plain allocation call; a null result is handled below.
        let raw = unsafe { sys::heap_caps_calloc(1, len, CAPS) };
        NonNull::new(raw.cast::<u8>())
            .map(|ptr| Self { ptr, len })
            .ok_or_else(EspError::from_infallible::<{ sys::ESP_ERR_NO_MEM }>)
    }

    /// Address of the first byte, for logging where the memory is.
    pub fn address(&self) -> usize {
        self.ptr.as_ptr() as usize
    }
}

impl Deref for InternalBuffer {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: `ptr` points at `len` initialized (zeroed) bytes owned by `self` until `drop`.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl DerefMut for InternalBuffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `deref`, and `&mut self` guarantees exclusive access.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for InternalBuffer {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from `heap_caps_calloc` and is freed exactly once.
        unsafe { sys::heap_caps_free(self.ptr.as_ptr().cast()) };
    }
}

/// A zero-filled `i16` buffer from the internal heap (the pre-roll ring's storage: a ring that
/// the microphone thread writes every 20 ms must not wait for PSRAM, and its size is fixed).
pub struct InternalSamples {
    ptr: NonNull<i16>,
    len: usize,
}

// SAFETY: as for `InternalBuffer`: the buffer is owned by this value alone.
unsafe impl Send for InternalSamples {}

impl InternalSamples {
    /// Allocates `len` samples (2-byte aligned, the heap gives at least 4) of internal RAM, or
    /// fails with `ESP_ERR_NO_MEM`.
    pub fn new(len: usize) -> Result<Self, EspError> {
        // SAFETY: plain allocation call; a null result is handled below.
        let raw = unsafe {
            sys::heap_caps_calloc(len, 2, sys::MALLOC_CAP_INTERNAL | sys::MALLOC_CAP_8BIT)
        };
        NonNull::new(raw.cast::<i16>())
            .map(|ptr| Self { ptr, len })
            .ok_or_else(EspError::from_infallible::<{ sys::ESP_ERR_NO_MEM }>)
    }
}

impl Deref for InternalSamples {
    type Target = [i16];

    fn deref(&self) -> &[i16] {
        // SAFETY: `ptr` points at `len` initialized (zeroed) samples owned by `self` until `drop`.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl DerefMut for InternalSamples {
    fn deref_mut(&mut self) -> &mut [i16] {
        // SAFETY: as in `deref`, and `&mut self` guarantees exclusive access.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for InternalSamples {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from `heap_caps_calloc` and is freed exactly once.
        unsafe { sys::heap_caps_free(self.ptr.as_ptr().cast()) };
    }
}
