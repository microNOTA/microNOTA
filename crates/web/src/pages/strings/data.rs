// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Data page and its card on the Settings page.
//! Part of [`super`] (re-exported there): the literal test of `pages/mod.rs` reads the files of
//! `pages/` and leaves this directory to the string table.

use nota_core::data::import::Counts;
use nota_core::date::CivilDate;
use nota_core::params::K_DOWNLOAD_PREFIX;

use crate::backend::ArchiveSize;

pub const DATA_TITLE: &str = "Data";
pub const DATA_LEDE: &str =
    "Take your data with you, or keep a copy. Nothing here changes the device.";
pub const DATA_EXPORT_TITLE: &str = "Export data";
pub const DATA_EXPORT_NOTE: &str = "One file in the JSON format. It holds the settings, every task, event, project and tag, the waiting questions, every memo with its title, summary, what it made and its transcript, and what the device has used. The recordings themselves are not in it.";
pub const DATA_EXPORT_SECRETS: &str = "Left out on purpose: Wi-Fi passwords, the transcription key, the outlet's address and token, the page password and the API tokens. A file can be shared without giving any of them away.";
pub const DATA_EXPORT_BUTTON: &str = "Export data";
pub const DATA_EXPORT_WAIT: &str =
    "A long list of memos takes a moment: the device writes the file while it is sent.";

// Export everything.
pub const DATA_ALL_TITLE: &str = "Export everything";
pub const DATA_ALL_NOTE: &str = "One archive, a .tar file that every computer opens. It holds the data file above as DATA.JSON and every recording as a WAV file in a folder named NOTA, in the order they were made.";
pub const DATA_ALL_WAIT: &str = "The device reads its card while it sends the archive, so a long list takes a long time. It first adds up the sizes, which can take a moment before the download starts. Keep this page open until the download has finished.";
pub const DATA_ALL_BUTTON: &str = "Export everything";
pub const DATA_RESTORE_TITLE: &str = "Bringing the recordings back";
pub const DATA_RESTORE_NOTE: &str = "Memos, transcripts and recordings are not imported over this page. To put the recordings back, unpack the archive on a computer, switch the device off, put its card in a card reader and copy the files from the NOTA folder of the archive into the NOTA folder on the card. A recording with the same number on the card is replaced. The transcripts and results stay in DATA.JSON for you to keep.";
pub const DATA_IMPORT_TITLE: &str = "Import data";
pub const DATA_IMPORT_NOTE: &str = "Choose a data file exported from a microNOTA. The device reads the whole file and checks it before it changes anything; a file it does not accept changes nothing.";
pub const DATA_IMPORT_SECRETS: &str = "Settings in the file never include a password, key or token: after an import the device asks for the transcription key, the outlet's token and the Wi-Fi passwords again.";
pub const DATA_IMPORT_FILE: &str = "Data file";
pub const DATA_IMPORT_BUTTON: &str = "Check file";
pub const DATA_IMPORT_WAIT: &str = "Reading the file…";
pub const DATA_IMPORT_FAILED: &str = "The file could not be sent. Try again.";
pub const DATA_IMPORT_SCRIPT: &str = "Importing needs the page's script, which this browser does not run. Turn scripts on for this page, or restore the memos and the list by copying the card.";

/// What the check found, said to the person (before the preview exists).
pub fn import_checked(counts: &Counts, settings: bool) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut what = vec![
        plural(counts.tasks, "task", "tasks"),
        plural(counts.events, "event", "events"),
        plural(counts.projects, "project", "projects"),
        plural(counts.tags, "tag", "tags"),
    ];
    if settings {
        what.push("the settings".to_owned());
    }
    format!(
        "The file is a good data file: {}. Nothing has been changed.",
        what.join(", ")
    )
}

/// The Settings page's card.
pub const DATA_CARD_NOTE: &str = "Export a copy of your settings, tasks, events and memos.";
pub const DATA_CARD_OPEN: &str = "Open Data";

/// The file name of the download: `NOTA 2026-11-02.json`, or `NOTA.json` while the clock is not set.
pub fn data_download_name(date: Option<CivilDate>) -> String {
    match date {
        Some(date) => format!("{K_DOWNLOAD_PREFIX} {date}.json"),
        None => format!("{K_DOWNLOAD_PREFIX}.json"),
    }
}

/// "312 MB", "1.2 GB" or "less than 1 MB": the size as a person says it, rounded.
fn size_words(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    const GB: u64 = 1_000 * MB;
    if bytes >= 995 * MB {
        let tenths = (bytes + GB / 20) / (GB / 10);
        return format!("{}.{} GB", tenths / 10, tenths % 10);
    }
    match (bytes + MB / 2) / MB {
        0 => "less than 1 MB".to_owned(),
        mb => format!("{mb} MB"),
    }
}

/// The sentence that names the archive's size before the button: "The download is
/// about 312 MB: the data file and 14 recordings." `None`: the list cannot be read now.
pub fn data_all_size(size: Option<&ArchiveSize>) -> String {
    let Some(size) = size else {
        return "The size cannot be told right now: the card is not readable.".to_owned();
    };
    let about = size_words(size.bytes);
    let about = if about.starts_with("less") {
        about
    } else {
        format!("about {about}")
    };
    match size.memos {
        0 => format!("The download is {about}: the data file alone, there are no recordings yet."),
        1 => format!("The download is {about}: the data file and 1 recording."),
        n => format!("The download is {about}: the data file and {n} recordings."),
    }
}

/// The file name of the archive: `NOTA 2026-11-02.tar`, or `NOTA.tar` while the clock is not set.
pub fn data_archive_name(date: Option<CivilDate>) -> String {
    match date {
        Some(date) => format!("{K_DOWNLOAD_PREFIX} {date}.tar"),
        None => format!("{K_DOWNLOAD_PREFIX}.tar"),
    }
}
