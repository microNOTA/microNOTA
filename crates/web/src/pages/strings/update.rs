// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Updates section and its confirmation. Part of [`super`] (re-exported there): the literal test of
//! `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table. English only; no text
//! assumes the language of an answer.

use nota_core::params::{UpdateChannel, P_UPD_BAT, P_UPD_ROOM};
use nota_core::update::flow::start::Missing;
use nota_core::update::flow::store::LookFailure;
use nota_core::update::manifest::{Refusal, Relation};
use nota_core::update::version::Version;

use crate::backend::UpdateCannot;

pub const UPD_TITLE: &str = "Updates";
pub const UPD_UNAVAILABLE: &str = "This device takes no updates from this page.";

/// The form fields and the values of `from`.
pub const F_UPD_CHANNEL: &str = "channel";
pub const F_UPD_FROM: &str = "from";
pub const F_UPD_VERSION: &str = "version";
pub const F_UPD_CONFIRM: &str = "confirm";
pub const UPD_FROM_RELEASE: &str = "release";
pub const UPD_FROM_PREVIOUS: &str = "previous";
pub const UPD_FROM_CARD: &str = "card";

pub const MSG_UPD_CHECKING: &str = "upd-checking";
pub const MSG_UPD_STARTED: &str = "upd-started";
pub const MSG_UPD_CHANNEL: &str = "upd-channel";
pub const MSG_UPD_GONE: &str = "upd-gone";
pub const MSG_UPD_NOT_NOW: &str = "upd-not-now";
pub const NOTICE_UPD_CHECKING: &str =
    "The device is looking for an update. The result is on this page in a minute.";
pub const NOTICE_UPD_STARTED: &str =
    "The update has started. The device shows its progress and restarts when the copy is ready.";
pub const NOTICE_UPD_CHANNEL: &str = "Channel saved. It applies at the next look.";
pub const NOTICE_UPD_GONE: &str =
    "That version is no longer there to install. The list below is current.";
pub const NOTICE_UPD_NOT_NOW: &str = "The device cannot do that now. Nothing was changed.";

pub const UPD_VERSIONS_TITLE: &str = "Versions";
pub const UPD_APP: &str = "Application";
pub const UPD_UPDATER: &str = "Updater";
pub const UPD_NO_UPDATER: &str =
    "Not installed. One install over USB is needed; it keeps your settings.";

/// B's version number as the page says it.
pub fn upd_updater(version: u32) -> String {
    format!("Version {version}")
}

pub const UPD_CHANNEL_TITLE: &str = "Channel";
pub const UPD_CHANNEL_NOTE: &str = "A new channel applies at the next look.";
pub const UPD_SAVE: &str = "Save";

/// The channel as the page says it.
pub const fn upd_channel(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "Stable: releases only",
        UpdateChannel::Preview => "Preview: releases and pre-releases",
    }
}

/// The value of a channel in the form.
pub const fn upd_channel_value(channel: UpdateChannel) -> &'static str {
    channel.name()
}

pub const UPD_LOOK_TITLE: &str = "Last look";
pub const UPD_LOOK_NEVER: &str = "The device has not looked for an update yet.";
pub const UPD_CHECK_NOW: &str = "Check now";
pub const UPD_CHECK_NOTE: &str =
    "The device joins your home network for the look alone and turns the radio off after it.";
pub const UPD_HOTSPOT_NOTE: &str =
    "A look needs your home network. The device is on its own network now.";

/// A look that answered, at `when` (none: the clock was not set).
pub fn upd_look_answered(when: Option<&str>) -> String {
    match when {
        Some(when) => format!("Looked on {when}."),
        None => "Looked; the clock was not set.".to_string(),
    }
}

/// A look that failed, at `when`.
pub fn upd_look_failed(when: Option<&str>, failure: LookFailure) -> String {
    let why = upd_look_failure(failure);
    match when {
        Some(when) => format!("The look on {when} failed: {why}."),
        None => format!("The last look failed: {why}."),
    }
}

pub const fn upd_look_failure(failure: LookFailure) -> &'static str {
    match failure {
        LookFailure::NoAnswer => "no answer",
        LookFailure::BadAnswer => "the answer could not be used",
    }
}

pub const UPD_OFFER_TITLE: &str = "New version";
pub const UPD_NOTHING_OFFERED: &str = "No newer version is on offer.";
pub const UPD_PUBLISHED: &str = "Published";
pub const UPD_NOTES: &str = "Release notes";
pub const UPD_INSTALL: &str = "Install";

pub fn upd_offered(version: &Version) -> String {
    format!("Version {version} is on offer.")
}

pub const UPD_CARD_TITLE: &str = "File on the card";

/// The owner's file on the card, how it stands to the running version.
pub fn upd_card_line(version: &Version, relation: Relation, failed: bool) -> String {
    let mut line = match relation {
        Relation::Newer => format!("Version {version} is on the card."),
        Relation::Running => format!("Version {version} on the card is the one running."),
        Relation::Older => format!("Version {version} on the card is older than the running one: installing it is a downgrade."),
    };
    if failed {
        line.push(' ');
        line.push_str(UPD_FAILED_BEFORE);
    }
    line
}

pub const UPD_PREVIOUS_TITLE: &str = "Previous version";
pub const UPD_PREVIOUS_NONE: &str =
    "No previous version is kept on the card yet. The device keeps one at every update.";
pub const UPD_PREVIOUS_NOTE: &str = "Installing it is a downgrade and needs no network.";

pub fn upd_previous(version: &Version) -> String {
    format!("Version {version} is kept on the card.")
}

pub const UPD_LIST_TITLE: &str = "Versions you can install";
pub const UPD_LIST_NONE: &str = "The device holds no list of releases yet. Check now fetches it.";
pub const UPD_REL_NEWER: &str = "Newer";
pub const UPD_REL_RUNNING: &str = "Running now";
pub const UPD_REL_OLDER: &str = "Older: a downgrade";
pub const UPD_FAILED_MARK: &str = "Failed on this device, not offered";
pub const UPD_FAILED_BEFORE: &str = "This version failed on this device before.";

/// The versions that failed here, listed apart so a failed version outside the list is still named.
pub fn upd_failed_line(versions: &[Version]) -> String {
    let list: Vec<String> = versions.iter().map(Version::to_string).collect();
    format!(
        "Failed on this device and not offered again: {}.",
        list.join(", ")
    )
}

pub fn upd_release_title(version: &Version, name: Option<&str>) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("{version}: {name}"),
        _ => version.to_string(),
    }
}

pub const UPD_CONFIRM_TITLE: &str = "Install this version?";
pub const UPD_CONFIRM_DOWNLOAD: &str = "The device downloads the file, keeps the running version on the card, then restarts to copy. A recording gesture stops the download. From the copy on, the buttons belong to the update until it is done.";
pub const UPD_CONFIRM_LOCAL: &str = "The device keeps the running version on the card, then restarts to copy. From the copy on, the buttons belong to the update until it is done. It needs no network.";
pub const UPD_CONFIRM_YES: &str = "Install";
pub const UPD_CONFIRM_DOWNGRADE_YES: &str = "Install the older version";
pub const UPD_CANNOT_TITLE: &str = "The update cannot start";
pub const UPD_CANNOT_NOTE: &str = "Nothing was changed.";
pub const UPD_BACK: &str = "Back to updates";

pub fn upd_confirm_target(version: &Version) -> String {
    format!("Version {version}")
}

pub fn upd_confirm_previous(version: Option<&Version>) -> String {
    match version {
        Some(version) => format!("Version {version}, the previous version"),
        None => "The previous version".to_string(),
    }
}

/// The downgrade's question: data made by the newer version may be lost.
pub fn upd_downgrade(running: &Version) -> String {
    format!("This is an older version than the running {running}. Data made by the newer version may be lost.")
}

/// The reason an update cannot start, in plain words.
pub fn upd_cannot(cannot: UpdateCannot) -> String {
    match cannot {
        UpdateCannot::Missing(missing) => upd_missing(missing),
        UpdateCannot::NoNetwork => {
            "The device is not on your home network. Join it to your network first.".to_string()
        }
        UpdateCannot::NoManifest => {
            "The release's description could not be fetched or could not be used.".to_string()
        }
        UpdateCannot::Busy => "An update is already under way.".to_string(),
        UpdateCannot::Unavailable => UPD_UNAVAILABLE.to_string(),
    }
}

fn upd_missing(missing: Missing) -> String {
    match missing {
        Missing::Card => "The update needs a card the device can read.".to_string(),
        Missing::Room => format!("The card needs at least {} MiB free for the update.", P_UPD_ROOM.get() / (1024 * 1024)),
        Missing::Battery => format!("The battery is under {P_UPD_BAT} %, or its level cannot be read. Charge it first."),
        Missing::Recording => "A recording is running. Stop it first.".to_string(),
        Missing::Playing => "A memo is playing. Stop it first.".to_string(),
        Missing::Slot => "This device has no room for the updater yet. One install over USB is needed; it keeps your settings.".to_string(),
        Missing::Fit(refusal) => upd_refusal(refusal),
    }
}

/// Why a release does not fit this device (a manifest's `Refusal`).
pub fn upd_refusal(refusal: Refusal) -> String {
    match refusal {
        Refusal::Inconsistent => "The files of this release do not agree with each other, so it is not installed.".to_string(),
        Refusal::Board => "This release is for another board.".to_string(),
        Refusal::Chip => "This release is for another chip.".to_string(),
        Refusal::UpdaterTooOld => "This release needs a newer updater than this device has. One install over USB is needed; it keeps your settings.".to_string(),
        Refusal::DataGeneration => "This release cannot read the data this device already holds, so it is refused.".to_string(),
    }
}
