// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the import's preview and of the page after it. Part of [`super`] (re-exported
//! there).

use nota_core::data::import::{Counts, Mode, Why};

pub const F_IMPORT_PLAN: &str = "plan";
pub const F_IMPORT_SETTINGS: &str = "settings";

pub const IMPORT_TITLE: &str = "Import preview";
pub const IMPORT_RESTORE: &str =
    "This device has no tasks, events, projects or tags yet, so the file is restored as it is.";
pub const IMPORT_MERGE: &str = "This device already has a list, so the file is merged into it. Nothing on the list is deleted, and nothing changes until you press Import.";
pub const IMPORT_ADDED: &str = "Added";
pub const IMPORT_UPDATED: &str = "Updated";
pub const IMPORT_SKIPPED: &str = "Left out";
pub const IMPORT_NONE: &str = "none";
pub const IMPORT_NOTHING: &str =
    "Everything in the file is on the list already: the list stays as it is.";
pub const IMPORT_SKIPPED_TITLE: &str = "Left out items";
pub const IMPORT_DOWNLOAD_FIRST: &str = "Download the current data first";
pub const IMPORT_DOWNLOAD_NOTE: &str = "The import cannot be undone. A copy of the device's data as it is now keeps the way back open.";
pub const IMPORT_SETTINGS: &str = "Also take the settings from the file";
pub const IMPORT_SETTINGS_NOTE: &str = "The language of the screen, the volume, the time zone and the other choices of the file. Never a password, key or token.";
pub const IMPORT_APPLY: &str = "Import";
pub const IMPORT_CHANGED: &str = "The list changed. Preview again.";
pub const IMPORT_AGAIN: &str = "Choose the file again";
pub const BACK_TO_DATA: &str = "Back to Data";
pub const IMPORT_BUSY: &str = "The device is still reading its list. Try again in a moment.";
pub const IMPORT_NOT_SAVED: &str = "The device could not save the import. Nothing was changed.";
pub const IMPORT_DONE_TITLE: &str = "Imported";
pub const IMPORT_DONE: &str = "The data of the file is on the device.";
pub const IMPORT_DONE_SETTINGS: &str = "The settings of the file are applied.";
pub const IMPORT_ASK_TITLE: &str = "Enter these again";
pub const IMPORT_ASK_NOTE: &str =
    "A data file never holds a secret, so the device does not have these yet:";
/// Where each secret is entered, with its name.
pub const IMPORT_ASK: [(&str, &str); 3] = [
    (
        "/settings/transcription#transcription",
        "The transcription key",
    ),
    ("/settings/connections#outlet", "The outlet's token"),
    ("/settings/wifi#network", "The Wi-Fi passwords"),
];
pub const IMPORT_KIND_TASK: &str = "task";
pub const IMPORT_KIND_EVENT: &str = "event";

/// How the plan reads the device.
pub fn import_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Restore => IMPORT_RESTORE,
        Mode::Merge => IMPORT_MERGE,
    }
}

/// `2 tasks, 1 project`, or `none`.
pub fn import_counts(counts: &Counts) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let parts: Vec<String> = [
        (counts.tasks, "task", "tasks"),
        (counts.events, "event", "events"),
        (counts.projects, "project", "projects"),
        (counts.tags, "tag", "tags"),
        (counts.questions, "question", "questions"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| plural(n, one, many))
    .collect();
    if parts.is_empty() {
        IMPORT_NONE.to_owned()
    } else {
        parts.join(", ")
    }
}

/// Why an item of the file is left out.
pub fn import_why(why: Why) -> &'static str {
    match why {
        Why::Listed => "it is on the list already",
        Why::Kept => "the list has the same or a newer version",
        Why::Series => "its series does not fit the one on the list",
        Why::Reference => "its reference belongs to several items on the list",
    }
}

/// The waiting questions the import leaves out.
pub fn import_questions_left_out(n: usize) -> String {
    let (what, verb) = if n == 1 {
        ("question of the file is", "it")
    } else {
        ("questions of the file are", "they")
    };
    format!("{n} waiting {what} not brought: {verb} can only be asked again on the device.")
}

/// The items beyond the ones listed.
pub fn import_more(n: usize) -> String {
    format!("and {n} more")
}
