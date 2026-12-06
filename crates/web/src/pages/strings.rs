// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every text the page shows, and the message codes of the redirects. No other file
//! under `pages/` holds a word (the grep test in `pages/mod.rs`). English only.

use std::net::Ipv4Addr;

use nota_core::params::{
    K_DOWNLOAD_PREFIX, K_TX_STALL, P_JOIN_TIMEOUT, P_NETWORKS_MAX, P_SET_ASIDE,
};
use nota_core::recording::RecordingId;
use nota_core::settings::{Invalid, Ssid, ZoneName};
use nota_core::time::LocalTime;
use nota_core::transcribe::answer::{Class, NetKind, Problem};
use nota_core::transcribe::session::{FailureClass, SkipReason};
use nota_core::transcribe::state::Reason;
use nota_core::web::JoinError;

use crate::backend::TxStatus;

mod calendar;
mod card;
mod card_crypt;
mod conn;
mod conn_caldav;
mod conn_sign;
mod crash;
mod data;
mod first_run;
mod import;
mod keys;
mod login;
mod organise;
mod outlet;
mod password;
mod prices;
mod projects;
mod questions;
mod sections;
mod states;
mod stats;
mod tasks;
mod update;
mod vocab;

pub use calendar::*;
pub use card::*;
pub use card_crypt::*;
pub use conn::*;
pub use conn_caldav::*;
pub use conn_sign::*;
pub use crash::*;
pub use data::*;
pub use first_run::*;
pub use import::*;
pub use keys::*;
pub use login::*;
pub use organise::*;
pub use outlet::*;
pub use password::*;
pub use prices::*;
pub use projects::*;
pub use questions::*;
pub use sections::*;
pub use states::*;
pub use stats::*;
pub use tasks::*;
pub use update::*;
pub use vocab::*;

pub const SITE: &str = "microNOTA";
pub const TITLE_SEP: &str = " · ";
pub const SEP: &str = " · ";

/// The shell: the rail's sections, lowercase like the device's menu.
pub const NAV_LABEL: &str = "Sections";
pub const NAV_MEMOS: &str = "memos";
pub const NAV_PROJECTS: &str = "projects";
pub const NAV_TASKS: &str = "tasks";
pub const NAV_CALENDAR: &str = "calendar";
pub const NAV_TAGS: &str = "tags";
pub const NAV_SETTINGS: &str = "settings";

/// The header's A-style action labels per section (uppercase chrome words).
pub const ACT_OPEN: &str = "OPEN";
pub const ACT_SET: &str = "SET";
pub const ACT_RELOAD: &str = "RELOAD";
pub const ACT_HOME: &str = "HOME";
pub const ACT_BACK: &str = "BACK";

/// The header's readouts.
pub const READ_WIFI: &str = "WIFI";
pub const WIFI_HOME: &str = "HOME";
pub const WIFI_HOTSPOT: &str = "HOTSPOT";
pub const WIFI_UNKNOWN: &str = "--";
pub const READ_STORAGE: &str = "STO";
pub const READ_BATTERY: &str = "BAT";
pub const NO_VALUE: &str = "--";
pub const NO_CLOCK: &str = "--:--";
pub const INVERT: &str = "INVERT";
pub const TITLE_ADDRESS: &str = "The page's address: the status";
pub const TITLE_NETWORK: &str = "Network";
pub const TITLE_STORAGE: &str = "Card space used";
pub const TITLE_BATTERY: &str = "Battery: the status";
pub const TITLE_CLOCK: &str = "Device clock";
pub const TITLE_INVERT: &str = "Light or dark page (kept in this browser)";

/// The key legend (the keyboard in `app.js`; the test in `assets/tests.rs` keeps
/// the legend and the script in step).
pub const KEYS_LABEL: &str = "Keyboard";
pub const KEY_NEXT: &str = "↓ j";
pub const KEY_PREV: &str = "↑ k";
pub const KEY_ACT: &str = "↵";
pub const KEY_BACK: &str = "esc";
pub const KEY_JUMP: &str = "1–8";
pub const KEY_PLAY: &str = "space";
pub const KEY_INVERT: &str = "i";
pub const LEGEND_NEXT: &str = "next";
pub const LEGEND_PREV: &str = "prev";
pub const LEGEND_ACT: &str = "act";
pub const LEGEND_BACK: &str = "back";
pub const LEGEND_JUMP: &str = "jump";
pub const LEGEND_PLAY: &str = "play";
pub const LEGEND_INVERT: &str = "invert";
pub const TITLE_BACK: &str = "Back to the memos";

/// The device block.
pub const DEVICE: &str = "DEVICE";
pub const FW: &str = "FW";
pub const LAST_SYNC: &str = "LAST SYNC";
pub const NO_SYNC: &str = "—";
pub const TITLE_DEVICE: &str = "The device: the status";

/// The memos list and detail ("memo" wording); the section title is
/// lowercase like the rail.
pub const MEMOS: &str = "memos";
pub const MEMOS_TERM: &str = "Memos";
pub const NEWEST_FIRST: &str = "NEWEST FIRST";
pub const EMPTY: &str =
    "No memos yet. Record on the device; new memos appear here when the page is loaded again.";
pub const NO_CARD: &str = "There is no card in the device.";
pub const NO_DATE: &str = "no date";
pub const NEWER: &str = "Newer";
pub const OLDER: &str = "Older";
pub const PAGER_LABEL: &str = "Pages";
pub const DOWNLOAD: &str = "Download";
pub const DELETE: &str = "Delete";
pub const PLAY_LABEL: &str = "Play ";
pub const OPEN_LABEL: &str = "Open ";
pub const PROCESSING_SAMPLE: &str = "Processing (sample state)";
/// The detail's blocks: the eyebrow word, the audio, the placeholder blocks.
pub const EYEBROW_MEMO: &str = "MEMO";
pub const BLOCK_AUDIO: &str = "AUDIO";
pub const BLOCK_SUMMARY: &str = "SUMMARY";
pub const BLOCK_EXTRACTED: &str = "EXTRACTED";
pub const BLOCK_TRANSCRIPT: &str = "TRANSCRIPT";
pub const PENDING: &str = "PENDING";
pub const SUMMARY_PENDING: &str = "The summary arrives when the processing ends.";
/// The transcript block.
pub const TRANSCRIBED: &str = "Transcribed";
pub const DOWNLOAD_TRANSCRIPT: &str = "Download transcript";
pub const UPLOADING: &str = "Uploading…";
pub const TRANSCRIPT_UNREADABLE: &str = "The transcript could not be read.";
pub const TRANSCRIPT_NOT_FOUND: &str = "This memo has no transcript.";
/// Between the lines of one transcript paragraph.
pub const LINE_BREAK: &str = "\n";
/// The memo detail's one queue action and the list's.
pub const PROCESS_AGAIN: &str = "Process again";
pub const TX_ALL_TITLE: &str = "Transcribe all";
pub const TX_ALL_COST: &str =
    "Each memo is sent to the transcription service, which can charge for it.";
pub const TX_ALL_STALE: &str =
    "The number of memos changed since you looked. Nothing was queued; check the number and confirm again.";
pub const WORD_TASKS: &str = "TASKS";
pub const WORD_EVENTS: &str = "EVENTS";

pub const EYEBROW_PROJECT: &str = "PROJECT";
pub const BLOCK_PROGRESS: &str = "PROGRESS";
pub const WORD_TAGS: &str = "TAGS";
pub const WORD_MEMOS: &str = "MEMOS";
pub const WORD_OPEN: &str = "OPEN";
pub const WORD_DONE: &str = "DONE";
pub const WORD_TODAY: &str = "TODAY";
pub const FROM_MEMO: &str = "from memo ";
pub const OPEN_PROJECT: &str = "Open";
pub const MARK_DONE: &str = "Mark done: ";
pub const REOPEN: &str = "Reopen: ";
pub const FILTER_BY: &str = "Filter by ";

pub const DELETE_TITLE: &str = "Delete memo";
pub const DELETE_QUESTION: &str = "Delete this memo? This cannot be undone.";
pub const CANCEL: &str = "Cancel";

pub const MSG_DELETED: &str = "deleted";
pub const MSG_GONE: &str = "gone";
pub const MSG_IN_USE: &str = "in-use";
pub const MSG_FAILED: &str = "failed";
pub const NOTICE_DELETED: &str = "The memo was deleted.";
pub const NOTICE_GONE: &str = "That memo was already deleted.";
pub const NOTICE_IN_USE: &str =
    "The memo is in use on the device (playing or about to be deleted there). Try again later.";
pub const NOTICE_FAILED: &str = "The memo could not be deleted.";
pub const MSG_NETWORK_SAVED: &str = "network-saved";
pub const MSG_NETWORK_REMOVED: &str = "network-removed";
pub const MSG_NETWORK_REMOVED_LAST: &str = "network-removed-last";
pub const MSG_ZONE_SAVED: &str = "zone-saved";
pub const MSG_ZONE_UNDONE: &str = "zone-undone";
pub const MSG_ZONE_UNDO_GONE: &str = "zone-undo-gone";
pub const MSG_NOT_SAVED: &str = "not-saved";
pub const MSG_CLOCK_SET: &str = "clock-set";
pub const MSG_CLOCK_FAILED: &str = "clock-failed";
pub const MSG_SETTING_SAVED: &str = "setting-saved";
pub const NOTICE_SETTING_SAVED: &str = "The setting was saved.";
/// The transcription's message codes and notices.
pub const MSG_QUEUED: &str = "queued";
pub const MSG_QUEUED_N: &str = "queued-n";
pub const MSG_NOT_QUEUED: &str = "not-queued";
pub const MSG_TRANSCRIBE_OFF: &str = "transcribe-off";
pub const MSG_NO_KEY: &str = "no-key";
pub const MSG_RETRYING: &str = "retrying";
pub const MSG_KEY_SAVED: &str = "key-saved";
pub const MSG_KEY_REMOVED: &str = "key-removed";
pub const MSG_KEY_OK: &str = "key-ok";
pub const MSG_KEY_REJECTED: &str = "key-rejected";
pub const MSG_KEY_UNREACHABLE: &str = "key-unreachable";
pub const MSG_KEY_CHECK_OFFLINE: &str = "key-check-offline";
pub const MSG_KEY_INVALID: &str = "key-invalid";
pub const NOTICE_QUEUED: &str = "The memo is queued for transcription.";
pub const NOTICE_QUEUED_N: &str = "The memos are queued for transcription.";
pub const NOTICE_NOT_QUEUED: &str =
    "Nothing was queued: the memos changed. Look at the list again.";
pub const NOTICE_TRANSCRIBE_OFF: &str = "TRANSCRIBE is off. Turn it on in the settings first.";
pub const NOTICE_NO_KEY: &str = "No API key is saved. Save one in the settings first.";
pub const NOTICE_RETRYING: &str = "The problem was cleared; the device tries again.";
pub const NOTICE_KEY_SAVED: &str = "The key was saved.";
pub const NOTICE_KEY_REMOVED: &str = "The key was removed.";
pub const NOTICE_KEY_OK: &str =
    "The service accepts the key. Whether the account has credit shows at the first transcription.";
pub const NOTICE_KEY_REJECTED: &str = "The service refused the key. A key restricted by permissions may be refused here although it could transcribe.";
pub const NOTICE_KEY_UNREACHABLE: &str =
    "The service could not be asked, so the key is neither accepted nor refused. Try again later.";
pub const NOTICE_KEY_CHECK_OFFLINE: &str =
    "The key can be checked only while web mode runs on a home network.";
pub const NOTICE_KEY_INVALID: &str = "The key was not saved: the device refused it.";
/// The clock form's `from` codes.
pub const FROM_MEMOS: &str = "memos";
pub const FROM_STATUS: &str = "status";
pub const NOTICE_NETWORK_SAVED: &str = "The network was saved.";
pub const NOTICE_NETWORK_REMOVED: &str = "The network was removed.";
pub const NOTICE_NETWORK_REMOVED_LAST: &str =
    "The network was removed. No network is saved now: the next start of web mode is setup mode.";
pub const NOTICE_ZONE_SAVED: &str = "The time zone was saved.";
pub const NOTICE_ZONE_UNDONE: &str = "The items are back as they were.";
pub const NOTICE_ZONE_UNDO_GONE: &str = "There is nothing left to undo.";
pub const NOTICE_NOT_SAVED: &str = "The setting could not be saved. Try again.";
pub const NOTICE_CLOCK_SET: &str = "The clock was set from this browser.";
pub const NOTICE_CLOCK_FAILED: &str =
    "The clock was not set: it is set already, or the device could not write it.";

pub const SETTINGS: &str = "settings";
/// The device block of the settings page (the device's rows and words).
pub const DEVICE_TITLE: &str = "Device";
pub const DEVICE_NOTE: &str =
    "A press steps a setting to its next value, as on the device; it is saved at once.";
pub const ROW_VOLUME: &str = "VOLUME";
pub const ROW_SLEEP: &str = "SLEEP";
pub const ROW_INVERT: &str = "INVERT";
pub const ROW_HOLD: &str = "HOLD";
pub const ROW_REFRESH: &str = "REFRESH";
pub const ROW_RAIL: &str = "RAIL";
/// The read-only `DRAW MODE` line: set on the device, `ADVANCED ›`.
pub const ROW_DRAW_MODE: &str = "DRAW MODE";
pub const DRAW_MODE_NOTE: &str =
    "Set on the device (ADVANCED). FAST and SUPER FAST are experimental.";
pub const ROW_SHORTCUT_A: &str = "A SHORT";
pub const ROW_SHORTCUT_B: &str = "B SHORT";
pub const VALUE_ON: &str = "ON";
pub const VALUE_OFF: &str = "OFF";
pub const VALUE_AUTO: &str = "AUTO";
pub const VALUE_SLIM: &str = "SLIM";
pub const UNIT_MS: &str = "MS";
pub const UNIT_S: &str = "S";
pub const NEXT_VALUE: &str = "Next value of ";
/// The fields of `POST /settings/device`, one per request; the page's forms name
/// them in their markup.
pub const FIELD_HOLD: &str = "hold";
pub const FIELD_RAIL: &str = "rail";
pub const FIELD_SHORTCUT_A: &str = "a_short";
pub const FIELD_SHORTCUT_B: &str = "b_short";
pub const FIELD_VOLUME: &str = "volume";
pub const FIELD_SLEEP: &str = "sleep";
pub const FIELD_INVERT: &str = "invert";
pub const FIELD_REFRESH: &str = "refresh";
pub const NO_LOGIN: &str =
    "No page password is set: anyone on this network can use this page while web mode runs.";
pub const LOGIN_SET: &str = "A page password is set: this page asks for it once in each browser, until web mode ends or you log out.";
pub const NETWORK_TITLE: &str = "Home networks";
pub const NETWORK_NONE: &str = "No network is saved: the device is not set up.";
pub const NOTE_SETUP: &str = "Saving joins the network at once; this page then shows how it went.";
pub const NOTE_HOTSPOT: &str =
    "Web mode runs on the device's own hotspot now; a saved network is used the next time web mode starts.";
pub const SSID_LABEL: &str = "Network name";
pub const PASS_LABEL: &str = "Password";
pub const PASS_HINT: &str =
    "Leave it empty to keep the saved password of the same network, or for an open network.";
pub const ADD_TITLE: &str = "Add or update a network";
pub const LIST_FULL: &str =
    "The list is full: remove a network before adding another name. A saved name can still be updated.";
pub const SAVE_NETWORK: &str = "Save network";
pub const REMOVE_NETWORK: &str = "Remove network";
pub const REMOVE_EFFECT_LAST: &str = "The device is then not set up: web mode goes on until it ends, and its next start is setup mode with the device's own hotspot.";
pub const REMOVE_EFFECT_OTHERS: &str =
    "The other saved networks stay. Web mode goes on until it ends.";
pub const REMOVE: &str = "Remove";
pub const ZONE_TITLE: &str = "Time zone";
pub const ZONE_NONE: &str =
    "No time zone is saved: times are in UTC, and the device says so on Home and in Settings. Save one so dates and reminders land at your local time.";
pub const ZONE_SETUP_HINT: &str =
    "The device needs your zone to place dates and reminders: it is saved with the network.";
/// The ids of the zone select on the settings card and in setup mode's network form.
pub const ID_ZONE_PAGE: &str = "zone-name";
pub const ID_ZONE_SETUP: &str = "setup-zone";
pub const ZONE_LABEL: &str = "Zone";
pub const ZONE_HINT: &str =
    "The zone changes how times are shown, never the recordings or their names.";
pub const SAVE_ZONE: &str = "Save time zone";
pub const UNDO_ZONE: &str = "Undo";

/// The transcription group of the settings page.
pub const TX_TITLE: &str = "Transcription";
pub const TX_NOTE: &str = "A memo is sent to the transcription service only while TRANSCRIBE is on and a key is saved. The key is write-only: no page shows it.";
pub const ROW_TRANSCRIBE: &str = "TRANSCRIBE";
pub const ROW_API_KEY: &str = "API KEY";
pub const PROBLEM_KEY: &str = "The service refused the key, so nothing is sent. Save a new key, or retry if the key is right.";
pub const PROBLEM_CREDIT: &str =
    "The service says the account has no credit left, so nothing is sent. Add credit, then retry.";
pub const RETRY: &str = "Retry";
pub const KEY_LABEL: &str = "New key";
pub const KEY_HINT: &str =
    "Saving replaces the saved key and clears a pending problem. Printable characters, no spaces.";
pub const SAVE_KEY: &str = "Save key";
pub const REMOVE_KEY: &str = "Remove key";
pub const CHECK_KEY: &str = "Check key";
pub const CHECK_KEY_NOTE: &str = "Check key proves the key is accepted; whether the account has credit shows at the first transcription.";
pub const KEY_REMOVE_QUESTION: &str = "Remove the saved API key?";
pub const KEY_REMOVE_EFFECT: &str = "Nothing is sent to the transcription service until a new key is saved. Memos already queued stay queued.";
pub const KEY_CHECK_TITLE: &str = "Checking the key";

/// The reset: the settings block, its two questions and the page
/// that says the device is restarting.
pub const RESET_TITLE: &str = "Reset";
pub const RESET_NOTE: &str = "Makes the device brand new: its settings, saved networks, the transcription key and the clock are erased. Memos stay on the card unless you choose to erase it too.";
pub const RESET_OPEN: &str = "Reset the device…";
pub const RESET_QUESTION: &str = "Reset the device?";
pub const RESET_EFFECT: &str = "The settings, the saved networks, the transcription key and the clock are erased, and the device restarts. This cannot be undone. The page stops answering until you join the device again.";
pub const RESET_YES: &str = "Yes, reset";
pub const RESET_CARD_QUESTION: &str = "Also erase the SD card?";
pub const RESET_CARD_EFFECT: &str = "Erasing the card deletes every file and folder on it: all memos, transcripts, tasks and events. The card is not formatted.";
pub const RESET_CARD_YES: &str = "Yes, erase the card too";
pub const RESET_CARD_NO: &str = "No, keep the card";
pub const RESETTING_TITLE: &str = "Resetting the device";
pub const RESETTING_NOTE: &str = "The device is resetting and restarts by itself. This page stops answering; the device starts as a new one.";
pub const FIELD_RESET_STEP: &str = "step";
pub const FIELD_RESET: &str = "reset";
pub const FIELD_SCOPE: &str = "scope";
pub const SCOPE_DEVICE: &str = "device";
pub const SCOPE_CARD: &str = "card";

/// The status view's transcription fields.
pub const TX_TRANSCRIBE_TERM: &str = "Transcribe";
pub const TX_KEY_TERM: &str = "API key";
pub const TX_MEMOS_TERM: &str = "Memos by state";
pub const TX_LAST_DONE_TERM: &str = "Last transcription";
pub const TX_LAST_FAILURE_TERM: &str = "Last failure";
pub const TX_SKIPPED_TERM: &str = "Last trigger ignored";
pub const TX_NEVER: &str = "Never";
pub const TX_NONE: &str = "None";
pub const FAILURE_TRANSIENT: &str = "Network or service (tried again later)";
pub const FAILURE_MEMO: &str = "Memo refused";
pub const FAILURE_SERVICE: &str = "Key or credit";
pub const WORD_NOT_QUEUED: &str = "not queued";
pub const WORD_QUEUED: &str = "queued";
pub const WORD_WORKING: &str = "working";
pub const WORD_DONE_LOWER: &str = "done";
pub const WORD_NO_SPEECH: &str = "no speech";
pub const WORD_FAILED: &str = "failed";
pub const WORD_SET_ASIDE: &str = "set aside";
pub const SKIP_OFF: &str = "TRANSCRIBE is off";
pub const SKIP_NO_KEY: &str = "no key is saved";
pub const SKIP_KEY: &str = "the service refused the key";
pub const SKIP_CREDIT: &str = "the account has no credit";
pub const SKIP_NO_NETWORK: &str = "no home network is saved";
pub const SKIP_BATTERY: &str = "the battery is too low";
pub const SKIP_SAVER: &str = "battery saver is on";
pub const SKIP_NOTHING: &str = "nothing is queued";
pub const SKIP_COOLDOWN: &str = "a connection failed a moment ago";
pub const SKIP_HOTSPOT: &str = "web mode runs on the hotspot";
pub const SKIP_ENDING: &str = "a session was just ending";

pub const STATUS: &str = "status";
pub const BATTERY: &str = "Battery";
pub const LAST_SYNC_TERM: &str = "Last sync";
pub const NEVER_SYNCED: &str = "Never";
/// The last transcription session that reached the service, the last delivery and the last pull; `Never` is `NEVER_SYNCED`.
pub const LAST_CONTACT_TERM: &str = "Last service contact";
pub const LAST_DELIVERY_TERM: &str = "Last delivery";
pub const LAST_PULL_TERM: &str = "Last pull";
pub const NO_READING: &str = "No reading";
pub const CARD: &str = "Card";
pub const NO_CARD_SHORT: &str = "No card";
pub const CLOCK: &str = "Clock";
pub const CLOCK_NOT_SET: &str = "Not set";
pub const NETWORK: &str = "Network";
pub const ADDRESS: &str = "Address";
pub const FIRMWARE: &str = "Firmware";
/// The device block's line for the device lock: on or off, nothing more.
pub const LOCK_TERM: &str = "Device lock";
pub const UTC_NAME: &str = "UTC";
/// The zone of the table selected while none is saved (UTC applies).
pub const UTC_ZONE: &str = "Etc/UTC";

pub const CLOCK_OFFER_TITLE: &str = "The clock is not set";
pub const CLOCK_OFFER_TEXT: &str =
    "Until it is set, new recordings get a number instead of a date and time.";
pub const SET_CLOCK: &str = "Set the clock from this browser";
pub const CLOCK_NEEDS_SCRIPT: &str =
    "Setting the clock needs JavaScript in this browser: it uses the browser's time.";

pub const JOIN_TITLE: &str = "Joining the network";
pub const JOINED_TITLE: &str = "Joined";
pub const JOIN_IDLE: &str = "No network is being joined.";
pub const JOINED: &str = "The device joined the network. Its hotspot closes in a few seconds: connect this device to the home network again, then open one of these addresses:";
pub const JOIN_RETRY: &str = "Check the name and the password, then save the network again.";
pub const TO_SETTINGS: &str = "Back to the settings";

pub const ERROR_TITLE: &str = "Problem";
pub const BAD_REQUEST: &str = "The request was not understood.";
pub const FORBIDDEN: &str = "This request came from another site and was refused.";
pub const NOT_FOUND: &str = "There is nothing at this address.";
pub const RECORDING_NOT_FOUND: &str = "This memo is not on the card.";
pub const NOT_ALLOWED: &str = "This address does not accept that request.";
pub const UNAVAILABLE: &str = "The device is busy. Try again in a moment.";
pub const READ_FAILED: &str = "The card could not be read.";
pub const BAD_CLOCK: &str = "The browser's time was not usable.";
pub const BACK: &str = "Back to the memos";

/// `Page 2 of 20`.
pub fn page_of(page: usize, pages: usize) -> String {
    format!("Page {page} of {pages}")
}

/// Why a setting was refused: `Not saved: the network name is empty.`
pub fn not_saved(reason: &Invalid) -> String {
    match reason {
        Invalid::ZoneMissing => "Choose a time zone to continue.".to_string(),
        _ => format!("Not saved: {reason}."),
    }
}

/// The note while web mode runs on the home network.
pub fn stays_on(ssid: &Ssid) -> String {
    format!("Web mode runs on {ssid} now; changed networks are used from the next join on. The strongest saved network in range is joined.")
}

/// `Saved networks: 2 of 5.`
pub fn networks_saved(count: usize) -> String {
    format!("Saved networks: {count} of {P_NETWORKS_MAX}.")
}

pub fn remove_label(ssid: &Ssid) -> String {
    format!("Remove {ssid}")
}

/// The script's confirmation before a delete: `Delete Memo 048? This cannot be undone.`
pub fn delete_question(title: &str) -> String {
    format!("Delete {title}? This cannot be undone.")
}

/// `2 TASKS · 1 EVENTS`: the extracted block's count line (the words are not inflected, as on
/// the device's pills).
pub fn extracted(tasks: u32, events: u32) -> String {
    use nota_core::format::fmt_counted;
    format!(
        "{}{SEP}{}",
        fmt_counted(tasks, WORD_TASKS),
        fmt_counted(events, WORD_EVENTS)
    )
}

/// `500 MS`, `20 S`: a settings value with its unit (the device's form).
pub fn with_unit(value: u64, unit: &str) -> String {
    format!("{value} {unit}")
}

/// `30%`: a project's progress.
pub fn percent(tenths: u8) -> String {
    format!("{}%", u32::from(tenths) * 10)
}

pub fn remove_question(ssid: &Ssid) -> String {
    format!("Remove the saved network {ssid}?")
}

/// `3 items moved to Europe/Berlin.`: the dates and times stay, the zone they
/// are meant in is the saved one.
pub fn zone_moved(items: u32, zone: ZoneName) -> String {
    let noun = if items == 1 { "item" } else { "items" };
    format!("{items} {noun} moved to {zone}.")
}

pub fn zone_now(zone: ZoneName) -> String {
    format!("Times on the device and on this page are in {zone}.")
}

/// `71 % · 3.91 V`.
pub fn battery(percent: u8, millivolts: u16) -> String {
    let centivolts = (u32::from(millivolts) + 5) / 10;
    format!(
        "{percent} % · {}.{:02} V",
        centivolts / 100,
        centivolts % 100
    )
}

/// `7.6 GB free of 8.0 GB` (decimal units, as on the card's label).
pub fn card_space(free: u64, total: u64) -> String {
    format!("{} free of {}", size(free), size(total))
}

fn size(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    const GB: u64 = 1_000_000_000;
    if bytes >= GB {
        format!("{}.{} GB", bytes / GB, bytes % GB / (GB / 10))
    } else {
        format!("{} MB", bytes.div_ceil(MB))
    }
}

/// `Set · Wed 21 Oct 14:13 · Europe/Berlin`.
pub fn clock_set(local: &str, zone: &str) -> String {
    format!("Set · {local} · {zone}")
}

pub fn home_network(ssid: &Ssid) -> String {
    format!("Home network {ssid}")
}

pub fn hotspot(ssid: &str) -> String {
    format!("Hotspot {ssid}")
}

/// `http://nota.local/` for the name without `.local`.
pub fn host_url(host: &str) -> String {
    format!("http://{host}.local/")
}

pub fn addr_url(addr: Ipv4Addr) -> String {
    format!("http://{addr}/")
}

pub fn joining(ssid: &Ssid) -> String {
    format!("Joining {ssid}. This page updates by itself; it takes up to {JOIN_SECS} seconds.")
}

pub fn join_failed(ssid: &Ssid, error: JoinError) -> String {
    format!("Could not join {ssid}: {error}.")
}

/// `P_JOIN_TIMEOUT` in seconds.
const JOIN_SECS: u64 = P_JOIN_TIMEOUT.get() / 1000;

/// What a set-aside memo's last failure was, in words: `net-timeout` is
/// `the service did not answer in time (net-timeout)`; the code stays for the field log's sake.
pub fn class_words(class: Class) -> String {
    let words = match class {
        Class::Net(NetKind::Timeout) => "the service did not answer in time",
        Class::Net(NetKind::Lost) => "the connection was lost during the request",
        Class::Net(NetKind::Source) => "the memo could not be read from the card",
        Class::Net(_) => "the service could not be reached",
        Class::Http(status) if status.get() == 200 => "the answer could not be used",
        Class::Incomplete => "the answer was too long and was cut off",
        Class::Http(_) => "the service answered with an error",
    };
    format!("{words} ({class})")
}

/// A queued memo's line after a failed try: that it will be tried again, and why.
pub fn will_retry_line(class: Class) -> String {
    format!("{WILL_RETRY}: {}.", class_words(class))
}

pub const WILL_RETRY: &str = "Will retry";

/// A set-aside memo's line on the detail (transcription): why, after how many failed sessions.
pub fn set_aside_line(reason: Reason) -> String {
    match reason {
        Reason::Transient(class) => format!(
            "{SET_ASIDE_AFTER}{P_SET_ASIDE} failed sessions: {}. {SET_ASIDE_HINT}",
            class_words(class)
        ),
        other => format!("{SET_ASIDE}: {other}. {SET_ASIDE_HINT}"),
    }
}

pub const SET_ASIDE: &str = "Set aside";
pub const SET_ASIDE_AFTER: &str = "Set aside after ";
pub const SET_ASIDE_HINT: &str = "It is not sent again by itself.";

/// `1 memo`, `3 memos`.
fn memos_counted(count: u32) -> String {
    if count == 1 {
        "1 memo".to_string()
    } else {
        format!("{count} memos")
    }
}

/// The list's offer: `Transcribe all not yet transcribed (3)`.
pub fn tx_all_link(count: u32) -> String {
    format!("Transcribe all not yet transcribed ({count})")
}

/// The confirmation's question, which names the count: `Transcribe 3 memos not yet transcribed?`.
pub fn tx_all_question(count: u32) -> String {
    format!("Transcribe {} not yet transcribed?", memos_counted(count))
}

pub fn tx_all_button(count: u32) -> String {
    format!("Transcribe {}", memos_counted(count))
}

/// The key check's progress line; its whole time is `K_TX_STALL`.
pub fn key_checking() -> String {
    format!(
        "Asking the service whether it accepts the key. This page updates by itself; it takes up to {} seconds.",
        K_TX_STALL.get() / 1000
    )
}

/// `3 not queued · 1 queued · 0 working · 5 done · 1 no speech · 0 failed`.
pub fn tx_counts(status: &TxStatus) -> String {
    let counts = &status.counts;
    [
        (status.not_queued, WORD_NOT_QUEUED),
        (counts.queued, WORD_QUEUED),
        (counts.working, WORD_WORKING),
        (counts.done, WORD_DONE_LOWER),
        (counts.no_speech, WORD_NO_SPEECH),
        (counts.failed, WORD_FAILED),
        (counts.set_aside, WORD_SET_ASIDE),
    ]
    .map(|(count, word)| format!("{count} {word}"))
    .join(SEP)
}

/// `Memo refused: Rejected audio`, `Key or credit`, `Network or service (tried again later)`.
pub fn failure_word(class: FailureClass) -> String {
    match class {
        FailureClass::Transient | FailureClass::Retry(_) => FAILURE_TRANSIENT.to_string(),
        FailureClass::Memo(reason) => format!("{FAILURE_MEMO}: {reason}"),
        FailureClass::Service(_) => FAILURE_SERVICE.to_string(),
    }
}

/// `Key or credit · Wed 21 Oct 14:02`; the time is left out when the clock was not set.
pub fn failure_line(class: FailureClass, when: Option<&str>) -> String {
    match when {
        Some(when) => format!("{}{SEP}{when}", failure_word(class)),
        None => failure_word(class),
    }
}

/// Why the last trigger did nothing, in the page's words.
pub const fn skip_word(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::Off => SKIP_OFF,
        SkipReason::NoKey => SKIP_NO_KEY,
        SkipReason::ServiceProblem(Problem::KeyRejected) => SKIP_KEY,
        SkipReason::ServiceProblem(Problem::NoCredit) => SKIP_CREDIT,
        SkipReason::NoNetwork => SKIP_NO_NETWORK,
        SkipReason::BatteryLow => SKIP_BATTERY,
        SkipReason::BatterySaver => SKIP_SAVER,
        SkipReason::NothingQueued => SKIP_NOTHING,
        SkipReason::Cooldown => SKIP_COOLDOWN,
        SkipReason::Hotspot => SKIP_HOTSPOT,
        SkipReason::Ending => SKIP_ENDING,
    }
}

/// The file name of a download: `NOTA 2026-10-21 1403.wav`, or
/// `NOTA R0001019.wav` when the date is unknown.
pub fn download_name(id: RecordingId, local: Option<LocalTime>) -> String {
    named(id, local, "wav")
}

/// The file name of the transcript's download: the recording's name with `.txt`.
pub fn transcript_download_name(id: RecordingId, local: Option<LocalTime>) -> String {
    named(id, local, "txt")
}

fn named(id: RecordingId, local: Option<LocalTime>, extension: &str) -> String {
    match local {
        Some(t) => format!(
            "{} {:04}-{:02}-{:02} {:02}{:02}.{extension}",
            K_DOWNLOAD_PREFIX,
            t.year(),
            t.month(),
            t.day(),
            t.hour(),
            t.minute()
        ),
        None => format!("{} R{:07}.{extension}", K_DOWNLOAD_PREFIX, id.number()),
    }
}

/// The word of a draw mode, as the device's `DRAW MODE` row shows it.
pub const fn draw_word(mode: nota_core::settings::DrawMode) -> &'static str {
    use nota_core::settings::DrawMode;
    match mode {
        DrawMode::Normal => "NORMAL",
        DrawMode::Fast => "FAST",
        DrawMode::SuperFast => "SUPER FAST",
    }
}

/// The word of a Home shortcut, as the device's `A SHORT` / `B SHORT` rows show it.
pub const fn shortcut_word(shortcut: nota_core::nav::Shortcut) -> &'static str {
    use nota_core::nav::Shortcut;
    match shortcut {
        Shortcut::Menu => "MENU",
        Shortcut::Memos => "MEMOS",
        Shortcut::Tasks => "TASKS",
        Shortcut::Calendar => "CAL",
        Shortcut::Projects => "PROJ",
        Shortcut::Questions => "CLR",
        Shortcut::Settings => "SET",
        Shortcut::Web => "WEB",
        Shortcut::Off => "OFF",
    }
}
