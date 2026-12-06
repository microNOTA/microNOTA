// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Crash records page and its download: one card per record, the newest first, with the time in the
//! device's zone, the version, the reason in words, the Rust panic's file and line and the return addresses;
//! the download button; and, on an open device, a note that the core dump exists and is not offered (it can
//! hold keys). Server-rendered, no script, no new style.
//!
//! [`file`] is the download's text: a `#` header (what it is, the firmware that wrote it, the line format, the
//! decoding hint) and one `Record::fields()` line per record, the same words as the page.

use nota_core::crash::Record;
use nota_core::format::fmt_date_time;
use nota_core::tz::TzRule;

use super::{layout, strings, Readouts, Section};
use crate::backend::CrashLog;
use crate::html::Html;

/// `GET /crashes`.
pub fn page(readouts: &Readouts, log: &CrashLog, tz: &TzRule) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::CRASH_TITLE)
        .raw("</h1><p class=\"lede\">")
        .text(strings::CRASH_LEDE)
        .raw("</p>");
    if log.is_empty() {
        main.raw("<p class=\"card\">")
            .text(strings::CRASH_EMPTY)
            .raw("</p>");
    } else {
        for record in log.newest_first() {
            card(&mut main, record, tz);
        }
        main.raw("<section class=\"card\" id=\"download\"><p class=\"note\">")
            .text(strings::CRASH_DOWNLOAD_NOTE)
            .raw("</p><div class=\"actions\"><a class=\"button\" href=\"/crashes.txt\" download>")
            .text(strings::CRASH_DOWNLOAD)
            .raw("</a></div></section>");
    }
    if log.core_dump() {
        main.raw("<section class=\"card\" id=\"core-dump\"><h2>")
            .text(strings::CRASH_CORE_DUMP_TITLE)
            .raw("</h2><p class=\"note\">")
            .text(strings::CRASH_CORE_DUMP)
            .raw("</p></section>");
    }
    layout(
        Some(Section::Status),
        strings::CRASH_TITLE,
        None,
        readouts,
        &main,
    )
}

fn card(main: &mut Html, record: &Record, tz: &TzRule) {
    let when = record
        .utc()
        .and_then(|at| tz.local_from_utc(at))
        .map_or_else(
            || strings::CRASH_NO_CLOCK.to_string(),
            |local| fmt_date_time(&local),
        );
    let place = record.location().map_or_else(
        || strings::CRASH_NO_PLACE.to_string(),
        |at| strings::crash_place(at.file(), at.line()),
    );
    let addresses = if record.pcs().is_empty() {
        strings::CRASH_NO_ADDRESSES.to_string()
    } else {
        strings::crash_addresses(record.pcs())
    };
    main.raw("<dl class=\"card facts\">");
    for (term, value) in [
        (strings::CRASH_WHEN, when),
        (strings::CRASH_VERSION, record.version().to_string()),
        (strings::CRASH_WHY, strings::crash_reason(record.reason())),
        (strings::CRASH_WHERE, place),
        (strings::CRASH_ADDRESSES, addresses),
    ] {
        main.raw("<dt>")
            .text(term)
            .raw("</dt><dd>")
            .text(&value)
            .raw("</dd>");
    }
    main.raw("</dl>");
}

/// `GET /crashes.txt`: the download's text.
pub fn file(log: &CrashLog, firmware: &str) -> String {
    let mut lines = vec![
        strings::CRASH_FILE_TITLE.to_string(),
        strings::crash_file_firmware(firmware),
        strings::CRASH_FILE_FORMAT.to_string(),
        strings::CRASH_FILE_HINT.to_string(),
    ];
    if log.is_empty() {
        lines.push(strings::CRASH_FILE_NONE.to_string());
    }
    lines.extend(log.newest_first().map(Record::fields));
    strings::crash_file_text(&lines)
}
