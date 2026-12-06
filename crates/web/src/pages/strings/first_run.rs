// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the first run's pages: the step's
//! header and the four steps. Part of [`super`] (re-exported there): the literal test of `pages/mod.rs`
//! reads the files of `pages/` and leaves this directory to the string table.

/// The first run's steps, as the page counts them (`Step::number()` of `nota_core::setup` is 1 to this).
pub const STEP_COUNT: u8 = 4;

pub const PW_STEP_TITLE: &str = "Choose a page password";
pub const PW_STEP_LEDE: &str = "The page and the device's API stay closed until this password is set. You can change it later in Settings.";
pub const PW_STEP_SUBMIT: &str = "Set password";

pub const ZONE_STEP_TITLE: &str = "Choose your time zone";
pub const ZONE_STEP_LEDE: &str = "The device places dates, times and reminders in this zone. The zone of this browser is selected when it is known.";
pub const ZONE_STEP_CLOCK: &str =
    "The device clock is not set: it is set from the time of this browser when you save.";

pub const NET_STEP_TITLE: &str = "Home networks";
pub const NET_STEP_LEDE: &str = "The device joins one of these networks to set its clock and when its page opens at home. Add one, or continue with the list as it is.";
pub const NET_STEP_NONE: &str = "No network is saved yet.";

pub const KEY_STEP_TITLE: &str = "Transcription key";
pub const KEY_STEP_LEDE: &str = "The key of the transcription service turns your memos into text. You can add it later in Settings.";
pub const KEY_STEP_SKIP: &str = "Skip for now";

pub const STEP_CONTINUE: &str = "Continue";
/// The field of a step's second button: the step is passed without a change.
pub const F_SKIP: &str = "skip";

/// The step line of the page: `Step 1 of 4`.
pub fn step_of(number: u8) -> String {
    format!("Step {number} of {STEP_COUNT}")
}
