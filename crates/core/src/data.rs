// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file and what is built on it.
//!
//! `export` writes the file, `import` reads it back and checks it, `ics` writes an event as
//! iCalendar and `tar` the headers of the archive of **Export everything**. Pure: the
//! device reads the agenda, the card and the settings and hands what it read to these functions.

pub mod export;
pub mod ics;
pub mod import;
pub mod tar;
