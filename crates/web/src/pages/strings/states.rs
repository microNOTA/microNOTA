// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts and tag pieces of the memo list's state icons: the opening of
//! each shape's span, the words of a state (the hidden text and the `title`) and the key under the list. Part of
//! [`super`] (re-exported there): the literal test of `pages/mod.rs` leaves this directory to the string table.

/// The opening of an icon's span, one per shape (`more.css` draws them; the device's marks at twice the size).
pub const ST_NONE: &str = "<span class=\"st none\"";
pub const ST_WAIT: &str = "<span class=\"st wait\"";
pub const ST_WORK: &str = "<span class=\"st work\"";
pub const ST_DONE: &str = "<span class=\"st done\"";
pub const ST_FAIL: &str = "<span class=\"st fail\"";
pub const ST_ASIDE: &str = "<span class=\"st aside\"";
pub const ST_NO_SPEECH: &str = "<span class=\"st nosp\"";

/// The two icons of a row, in this order; the key under the list says so.
pub const ST_TX_ATTR: &str = " data-step=\"tx\" title=\"";
pub const ST_ORG_ATTR: &str = " data-step=\"org\" title=\"";
pub const ST_TEXT_OPEN: &str = "\"><span class=\"vh\">";
pub const ST_CLOSE: &str = "</span></span>";
/// The key's icons carry no text of their own: the words beside them do.
pub const ST_KEY_ICON_END: &str = " aria-hidden=\"true\"></span>";

pub const ST_TRANSCRIPTION: &str = "Transcription";
pub const ST_ORGANISING: &str = "Organising";
pub const ST_NOT_QUEUED: &str = "not queued";
pub const ST_NOT_ORGANISED: &str = "not organised";
pub const ST_WAITING: &str = "waiting";
pub const ST_WORKING: &str = "working";
pub const ST_DONE_WORD: &str = "done";
pub const ST_NO_SPEECH_WORD: &str = "no speech";
pub const ST_SET_ASIDE_WORD: &str = "set aside";

/// `Transcription: waiting`.
pub fn state_words(step: &str, state: &str) -> String {
    format!("{step}: {state}")
}

/// `Transcription: failed (Rejected audio)`; the reason of a set-aside memo is on its detail.
pub fn state_failed(step: &str, reason: impl std::fmt::Display) -> String {
    format!("{step}: failed ({reason})")
}

pub const KEY_TITLE: &str = "STATES";
pub const KEY_ORDER: &str =
    "The first icon of a memo is its transcription, the second its organising.";
pub const KEY_NONE: &str = "Not queued, not organised";
pub const KEY_WAIT: &str = "Waiting";
pub const KEY_WORK: &str = "Working";
pub const KEY_DONE: &str = "Done";
pub const KEY_FAIL: &str = "Failed";
pub const KEY_ASIDE: &str = "Set aside";
pub const KEY_NO_SPEECH: &str = "No speech";
