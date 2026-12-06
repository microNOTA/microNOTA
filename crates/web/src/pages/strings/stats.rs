// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Statistics page and its card on the Settings page. Part of [`super`]
//! (re-exported there): the literal test of `pages/mod.rs` reads the files of `pages/` and leaves
//! this directory to the string table.

use nota_core::usage::{Cents, Cost};

pub const STATS_TITLE: &str = "Statistics";
pub const STATS_LEDE: &str = "What this device has used and made, month by month, in the device's time zone. The cost is an estimate: the usage the device counted times the prices in Settings. The memos, minutes and tasks are counted from what is on the device now, so a deleted memo or task leaves its month; the money it cost stays.";
pub const STATS_PRICES_LINK: &str = "Change the prices";
pub const STATS_EMPTY: &str = "Nothing has been counted yet.";

pub const STATS_MONTH: &str = "Month";
pub const STATS_TRANSCRIBING: &str = "Transcribing (USD)";
pub const STATS_ORGANISING: &str = "Organising (USD)";
pub const STATS_COST: &str = "Estimated cost (USD)";
pub const STATS_MEMOS: &str = "Memos";
pub const STATS_MINUTES: &str = "Minutes recorded";
pub const STATS_CREATED: &str = "Tasks made";
pub const STATS_DONE: &str = "Tasks done";
pub const STATS_EARLIER: &str = "Earlier";
pub const STATS_UNDATED: &str = "No date";
pub const STATS_TOTAL: &str = "Total";
pub const STATS_ESTIMATED: &str = "includes estimates";
pub const STATS_FOOT: &str = "Estimate: reported usage is the service's own count; where it reported none the device estimated from the length of the audio and of the text (marked \"includes estimates\"). \"No date\" is what was made or done while the clock was not set.";

pub const STATS_CARD_NOTE: &str =
    "What the device has used and made, and the estimated cost, month by month.";
pub const STATS_CARD_OPEN: &str = "Open Statistics";

/// An amount in US dollars as the page shows it: `D.CC`, or `<0.01` for a part under half a cent
/// that is not nothing.
pub fn money(micro: u64) -> String {
    match Cents::of_micro(micro) {
        Cents(0) if micro > 0 => "<0.01".to_string(),
        cents => cents.to_string(),
    }
}

/// The money of a [`Cost`] as three amounts: transcribing, organising and their sum.
pub fn money_parts(cost: &Cost) -> [String; 3] {
    [
        money(cost.tx_micro),
        money(cost.org_micro),
        if cost.total_small() {
            "<0.01".to_string()
        } else {
            cost.total().to_string()
        },
    ]
}

/// Whole minutes of `seconds`, half a minute rounding up.
pub fn minutes(seconds: u64) -> u64 {
    seconds.saturating_add(30) / 60
}
