// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! ESP-IDF adapters implementing the ports of the portable crates.
//!
//! This crate is the only one allowed to contain `unsafe`; every block carries a `// SAFETY:`
//! comment. It builds with the `esp` toolchain only.

pub mod audio;
pub mod battery;
pub mod board;
pub mod buttons;
pub mod clock;
pub mod codec;
pub mod connect;
pub mod crashcap;
pub mod cryptdisk;
pub mod fatvfs;
#[cfg(feature = "fieldlog")]
pub mod fieldlog;
pub mod https;
pub mod i2c;
pub mod image_desc;
pub mod imagecheck;
pub mod lockdown;
pub mod logging;
pub mod mdns;
pub mod memory;
pub mod openai;
pub mod ota;
pub mod outlet;
pub mod panel;
#[cfg(feature = "fieldlog")]
pub mod pm;
pub mod power;
pub mod radio;
pub mod release;
pub mod reset;
pub mod rtc;
pub mod rtc_mem;
pub mod runlog;
pub mod sdcard;
pub mod settings;
pub mod sysinfo;
#[cfg(feature = "telemetry")]
pub mod telemetry;
pub mod timesync;
pub mod usbdrive;
pub mod usjserial;
pub mod wdt;
pub mod wifi;
