// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the Prices group on the page: what the prices
//! are for, the three fields, the reference each is read against, the reset and the refusals.
//! Part of [`super`] (re-exported there): the literal test of `pages/mod.rs` reads the files of
//! `pages/` and leaves this directory to the string table.

use std::fmt::Display;

use nota_core::params::{P_ORG_MODEL, P_TX_MODEL};
use nota_core::usage::{price_text, PriceField};

/// The message codes of the redirects (the notices are in `pages/mod.rs`).
pub const MSG_PRICES_SAVED: &str = "prices-saved";
pub const MSG_PRICES_RESET: &str = "prices-reset";
pub const NOTICE_PRICES_SAVED: &str = "The prices were saved. Every cost shown now uses them.";
pub const NOTICE_PRICES_RESET: &str =
    "The prices are the reference prices again. Every cost shown now uses them.";

/// The form's field names: the page writes them and the route reads them.
pub const F_PRICE_TX: &str = "price_tx";
pub const F_PRICE_IN: &str = "price_in";
pub const F_PRICE_OUT: &str = "price_out";

/// The group.
pub const PRICES_TITLE: &str = "Prices";
pub const PRICES_NOTE: &str = "The costs on the device and in the statistics are estimates: the usage this device counted times these prices. Money is never stored, so a changed price changes every month shown. The usage is the service's report where it gave one and the device's own estimate where it did not.";
pub const PRICES_REFERENCE_IS: &str =
    "These are the reference prices, the provider's list prices when this firmware was made.";
pub const PRICES_CHANGED: &str = "At least one price differs from the reference.";
pub const PRICES_SAVE: &str = "Save prices";
pub const PRICES_RESET: &str = "Use the reference prices";

/// The form's field name of one price.
pub const fn price_field(field: PriceField) -> &'static str {
    match field {
        PriceField::Transcription => F_PRICE_TX,
        PriceField::Input => F_PRICE_IN,
        PriceField::Output => F_PRICE_OUT,
    }
}

/// The input's id, for its label.
pub const fn price_id(field: PriceField) -> &'static str {
    match field {
        PriceField::Transcription => "price-tx",
        PriceField::Input => "price-in",
        PriceField::Output => "price-out",
    }
}

/// The label of a price: what it is for and its unit.
pub const fn price_label(field: PriceField) -> &'static str {
    match field {
        PriceField::Transcription => "Transcription, US dollars per audio minute",
        PriceField::Input => "Organising, US dollars per million input tokens",
        PriceField::Output => "Organising, US dollars per million output tokens",
    }
}

/// The name of a price in a refusal, in front of its reason.
pub const fn price_name(field: PriceField) -> &'static str {
    match field {
        PriceField::Transcription => "the transcription price",
        PriceField::Input => "the input-token price",
        PriceField::Output => "the output-token price",
    }
}

/// The hint under a price: the model it is for, the reference and the highest accepted.
pub fn price_hint(field: PriceField) -> String {
    let model = match field {
        PriceField::Transcription => P_TX_MODEL,
        PriceField::Input | PriceField::Output => P_ORG_MODEL,
    };
    format!(
        "For {model}. Reference {}, at most {}.",
        price_text(field.reference()),
        price_text(field.max())
    )
}

/// `Not saved: the transcription price: the price must be greater than 0.`
pub fn prices_not_saved(field: PriceField, reason: impl Display) -> String {
    format!("Not saved: {}: {reason}.", price_name(field))
}
