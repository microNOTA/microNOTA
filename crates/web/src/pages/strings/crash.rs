// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Crash records page and of its download. Part of [`super`] (re-exported there):
//! the literal test of `pages/mod.rs` reads the files of `pages/` and leaves this directory to the
//! string table. English only; no text assumes the language of an answer.

use nota_core::crash::Reason;

pub const CRASH_TITLE: &str = "Crash records";
pub const CRASH_LEDE: &str = "When the device crashes and restarts it keeps a short record: when, which version, why and where. It keeps the last five. A record holds no memory, no message and nothing you typed or recorded: no password, key or token, no memo.";
pub const CRASH_EMPTY: &str = "No crash has been recorded.";
pub const CRASH_WHEN: &str = "When";
pub const CRASH_VERSION: &str = "Version";
pub const CRASH_WHY: &str = "Reason";
pub const CRASH_WHERE: &str = "Place";
pub const CRASH_ADDRESSES: &str = "Addresses";
pub const CRASH_NO_CLOCK: &str = "The clock was not set";
pub const CRASH_NO_PLACE: &str = "None recorded";
pub const CRASH_NO_ADDRESSES: &str = "None recorded";
pub const CRASH_DOWNLOAD: &str = "Download the records";
pub const CRASH_DOWNLOAD_NOTE: &str = "A text file, the newest record first, for whoever looks into the crash. It carries the same words as this page and nothing more.";
pub const CRASH_CORE_DUMP_TITLE: &str = "Core dump";
pub const CRASH_CORE_DUMP: &str = "This device is not locked down, so it also keeps a full core dump of its last crash in its own partition. A dump can hold memory, including the keys the device uses, so this page does not offer it: read it over the USB cable with the developer tools.";

/// The first lines of the download (`#` lines, ignored when the records are read).
pub const CRASH_FILE_TITLE: &str = "# microNOTA crash records, the newest first";
pub const CRASH_FILE_FORMAT: &str = "# One record a line: utc (seconds since 1970, na without a clock), ver (the release), reason, at (the source file and line of a Rust panic, na without one), pcs (return addresses in hexadecimal, joined by colons, na without any).";
pub const CRASH_FILE_HINT: &str = "# To read the addresses, take the ELF file of the release named in ver and decode them against it (tools/stack/ in the source).";
pub const CRASH_FILE_NONE: &str = "# No crash has been recorded.";

/// The file's line naming the firmware that wrote it.
pub fn crash_file_firmware(firmware: &str) -> String {
    format!("# Written by firmware {firmware}")
}

/// The name of the download.
pub const CRASH_FILE_NAME: &str = "NOTA crash records.txt";

/// A reason in words.
pub fn crash_reason(reason: Reason) -> String {
    match reason {
        Reason::Panic => "Panic".to_string(),
        Reason::Exception(cause) => format!("Processor exception (cause {cause})"),
        Reason::IntWdt => "Interrupt watchdog".to_string(),
        Reason::TaskWdt => "Task watchdog".to_string(),
        Reason::Wdt => "Watchdog".to_string(),
        Reason::Brownout => "Brownout".to_string(),
    }
}

/// A place: `file:line` of the panic.
pub fn crash_place(file: &str, line: u32) -> String {
    format!("{file}:{line}")
}

/// The return addresses of a record as the page lists them.
pub fn crash_addresses(pcs: &[u32]) -> String {
    let list: Vec<String> = pcs.iter().map(|pc| format!("{pc:08x}")).collect();
    list.join(" · ")
}

/// The download's lines as one text, each ended by a line feed.
pub fn crash_file_text(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}
