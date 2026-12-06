// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The USB-Serial/JTAG console as a byte port for the Improv reader.
//!
//! [`Port::open`] installs the IDF's interrupt-driven driver and switches the console's file
//! system to it, so a read blocks (with a deadline) and our frames and the log lines go through
//! one transmit ring: a frame written by one call is never split by a log character. Dropping the
//! port gives the console back its polling mode and removes the driver (on the core that
//! installed it, so the thread that opened the port drops it). No host attached: reads time
//! out and the ring drops what it cannot send; nothing blocks for good. The bytes are never
//! logged here.

use std::time::Duration;

use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::sys::{
    esp, usb_serial_jtag_driver_config_t, usb_serial_jtag_driver_install,
    usb_serial_jtag_driver_uninstall, usb_serial_jtag_read_bytes, usb_serial_jtag_vfs_use_driver,
    usb_serial_jtag_vfs_use_nonblocking, usb_serial_jtag_write_bytes, EspError,
};

/// The receive ring: more than the 64-byte packet the driver requires, room for one whole frame.
const RX_BUFFER: u32 = 512;
/// The transmit ring: the largest frame is 261 bytes.
const TX_BUFFER: u32 = 512;
/// How long a write may wait for room in the ring (no host attached: it gives up).
const WRITE_WAIT: Duration = Duration::from_millis(100);

/// The installed driver; only one exists at a time.
pub struct Port {
    _installed: (),
}

impl Port {
    /// Installs the driver on the calling thread's core and makes the console use it.
    pub fn open() -> Result<Port, EspError> {
        let mut config = usb_serial_jtag_driver_config_t {
            tx_buffer_size: TX_BUFFER,
            rx_buffer_size: RX_BUFFER,
        };
        // SAFETY: `config` outlives the call, which copies it; a second install fails with
        // `ESP_ERR_INVALID_STATE` instead of doing anything.
        esp!(unsafe { usb_serial_jtag_driver_install(&mut config) })?;
        // SAFETY: the driver is installed (the line above), which the call requires.
        unsafe { usb_serial_jtag_vfs_use_driver() };
        Ok(Port { _installed: () })
    }

    /// Waits up to `wait` for bytes and returns how many were read; 0 when none came.
    pub fn read(&mut self, buf: &mut [u8], wait: Duration) -> usize {
        let Ok(len) = u32::try_from(buf.len()) else {
            return 0;
        };
        // SAFETY: `buf` is valid for `len` bytes and the driver is installed while `self` exists.
        let got = unsafe {
            usb_serial_jtag_read_bytes(buf.as_mut_ptr().cast(), len, TickType::from(wait).0)
        };
        usize::try_from(got).unwrap_or(0)
    }

    /// Queues the bytes as one piece; what does not fit within [`WRITE_WAIT`] is dropped (nobody
    /// is listening then).
    pub fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // SAFETY: `bytes` is valid for its length and the driver is installed while `self` exists.
        unsafe {
            usb_serial_jtag_write_bytes(
                bytes.as_ptr().cast(),
                bytes.len(),
                TickType::from(WRITE_WAIT).0,
            );
        }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // SAFETY: the driver is installed (`open`); the console goes back to polling before the
        // driver it was using is removed.
        unsafe {
            usb_serial_jtag_vfs_use_nonblocking();
            usb_serial_jtag_driver_uninstall();
        }
    }
}
