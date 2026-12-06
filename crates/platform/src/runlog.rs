// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The SD run log of device checks: file handling is `nota_storage::runlog`
//! (host-tested); this module adds the header of a run and the serial fallback.
//!
//! Never write from the audio, capture or UI thread while they work: collect lines in memory
//! and call [`RunLog::flush`] after the run or from a thread that does no real-time work.

use std::io;
use std::path::Path;

pub use nota_storage::runlog::RunLog;

use crate::sdcard::{CardInfo, MOUNT_POINT};
use crate::sysinfo;

/// Creates `<tag>_<NNNN>.LOG` in `/sdcard/NOTA/LOG` and writes the header lines (tag, build,
/// uptime, card, heap) into the buffer. The card must be mounted.
pub fn open(tag: &str, build: &str, card: &CardInfo) -> io::Result<RunLog> {
    let mut log = RunLog::create(&nota_storage::runlog::log_dir(Path::new(MOUNT_POINT)), tag)?;
    let memory = sysinfo::memory();
    log.line(format_args!("# spike={tag}"));
    log.line(format_args!("# build={build}"));
    log.line(format_args!("# idf={}", sysinfo::idf_version()));
    log.line(format_args!("# uptime_ms={}", sysinfo::uptime_us() / 1000));
    log.line(format_args!("# reset={}", sysinfo::reset_reason()));
    log.line(format_args!(
        "# card={} capacity_mb={} clock_khz={}",
        card.name,
        card.capacity_bytes / (1024 * 1024),
        card.real_freq_khz
    ));
    log.line(format_args!(
        "# heap internal_free={} internal_largest={} psram_free={}",
        memory.internal_free, memory.internal_largest_block, memory.psram_free
    ));
    Ok(log)
}

/// Writes what is left, then the `RESULT` lines, and prints `LOG written: <name>` on the serial
/// console. If the card refuses, one serial line says so and the full text follows on serial.
pub fn finish(log: RunLog) {
    let name = log.name().to_string();
    match log.finish() {
        Ok(()) => log::info!("LOG written: {name}"),
        Err((e, text)) => report_failure(&name, &e, &text),
    }
}

fn report_failure(name: &str, error: &io::Error, text: &str) {
    log::error!("LOG NOT written ({name}): {error}; the report follows on serial");
    for line in text.lines() {
        log::info!("{line}");
    }
}
