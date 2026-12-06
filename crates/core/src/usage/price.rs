// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The prices as the page's Prices group and the NVS keys `prtx`, `prin`, `prout` keep them
//! : the rules of a price typed in US dollars and
//! [`StoredPrices`], the keys as pure data. A key never stored (or damaged) means the reference
//! price, so an older device reads unchanged and a corrected reference reaches every
//! device that never changed its prices.
//!
//! `parse_price(PriceField, text) -> Result<MicroUsd, PriceError>`: USD, above 0, at most 6 decimals,
//! `PRICE_TX_MAX` 10 and `PRICE_TOKENS_MAX` 1 000; `price_text`; `StoredPrices` is the NVS words `prtx`,
//! `prin`, `prout` (`read` gives `Prices`, `of(&Prices)`; absent, 0 or over the bound is the reference, and a
//! price equal to the reference is no key). It is reached through `SettingsChange::Prices(Prices)`,
//! `Settings::{prices, set_prices}` and `App::{prices, set_prices}`; `export_settings` carries the prices.

use std::fmt;

use super::Prices;
use crate::params::MicroUsd;

/// The most the page accepts for the transcription, in micro-USD per audio minute (USD 10).
pub const PRICE_TX_MAX: MicroUsd = MicroUsd::new(10_000_000);
/// The most the page accepts per million tokens (USD 1 000; the dearest model on the provider's
/// list on 2026-11-02 is USD 300).
pub const PRICE_TOKENS_MAX: MicroUsd = MicroUsd::new(1_000_000_000);

const MICRO_PER_USD: u64 = 1_000_000;
const DECIMALS: usize = 6;

/// The three prices of the group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceField {
    /// USD per audio minute of the transcription (`prtx`).
    Transcription,
    /// USD per million input tokens of the language model (`prin`).
    Input,
    /// USD per million output tokens of the language model (`prout`).
    Output,
}

impl PriceField {
    pub const ALL: [PriceField; 3] = [
        PriceField::Transcription,
        PriceField::Input,
        PriceField::Output,
    ];

    /// The highest price the page accepts for the field.
    pub const fn max(self) -> MicroUsd {
        match self {
            PriceField::Transcription => PRICE_TX_MAX,
            PriceField::Input | PriceField::Output => PRICE_TOKENS_MAX,
        }
    }

    /// The reference price of the field.
    pub const fn reference(self) -> MicroUsd {
        match self {
            PriceField::Transcription => Prices::REFERENCE.tx,
            PriceField::Input => Prices::REFERENCE.input,
            PriceField::Output => Prices::REFERENCE.output,
        }
    }

    /// The field's price in `prices`.
    pub const fn of(self, prices: &Prices) -> MicroUsd {
        match self {
            PriceField::Transcription => prices.tx,
            PriceField::Input => prices.input,
            PriceField::Output => prices.output,
        }
    }
}

/// Why a price was refused; [`fmt::Display`] is the page's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceError {
    Empty,
    /// Anything but digits and one decimal point (a sign, an exponent, a comma, a currency sign).
    NotANumber,
    /// More than six places: a price is counted in millionths of a dollar.
    TooManyDecimals,
    Zero,
    TooHigh {
        max: MicroUsd,
    },
}

impl fmt::Display for PriceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PriceError::Empty => f.write_str("enter a price in US dollars, for example 0.0045"),
            PriceError::NotANumber => f.write_str(
                "a price is a plain number in US dollars with a decimal point, for example 0.10",
            ),
            PriceError::TooManyDecimals => {
                f.write_str("a price has at most 6 decimal places (millionths of a dollar)")
            }
            PriceError::Zero => f.write_str("the price must be greater than 0"),
            PriceError::TooHigh { max } => {
                write!(
                    f,
                    "the price must be at most {} US dollars",
                    price_text(*max)
                )
            }
        }
    }
}

/// Checks one price as typed, in US dollars: surrounding spaces are dropped; the amount is
/// greater than 0, has at most six decimal places and is within the field's [`PriceField::max`].
pub fn parse_price(field: PriceField, text: &str) -> Result<MicroUsd, PriceError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(PriceError::Empty);
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || (whole.is_empty() && fraction.is_empty()) {
        return Err(PriceError::NotANumber);
    }
    if fraction.len() > DECIMALS {
        return Err(PriceError::TooManyDecimals);
    }
    let too_high = PriceError::TooHigh { max: field.max() };
    let mut micro = 0u64;
    for b in whole.bytes() {
        micro = micro.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        if micro > u64::from(field.max().get()) / MICRO_PER_USD {
            return Err(too_high);
        }
    }
    micro *= MICRO_PER_USD;
    let mut place = MICRO_PER_USD / 10;
    for b in fraction.bytes() {
        micro += u64::from(b - b'0') * place;
        place /= 10;
    }
    match u32::try_from(micro) {
        Ok(0) => Err(PriceError::Zero),
        Ok(micro) if micro <= field.max().get() => Ok(MicroUsd::new(micro)),
        _ => Err(too_high),
    }
}

/// A price as the page shows it in a field: dollars with the places it needs, at least two
/// (`0.0045`, `0.10`, `0.50`, `12.00`). [`parse_price`] reads it back.
pub fn price_text(price: MicroUsd) -> String {
    let micro = u64::from(price.get());
    let whole = micro / MICRO_PER_USD;
    let mut fraction = format!("{:0width$}", micro % MICRO_PER_USD, width = DECIMALS);
    while fraction.len() > 2 && fraction.ends_with('0') {
        fraction.pop();
    }
    format!("{whole}.{fraction}")
}

/// A price the settings storage can hold: more than 0 and within the field's maximum. Anything
/// else (damage, a limit a later firmware lowered) reads as the reference.
const fn usable(field: PriceField, stored: u32) -> bool {
    stored > 0 && stored <= field.max().get()
}

/// The NVS words `prtx`, `prin` and `prout`, micro-USD (`u32`); each absent when never stored or
/// when equal to the reference price.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoredPrices {
    pub tx: Option<u32>,
    pub input: Option<u32>,
    pub output: Option<u32>,
}

impl StoredPrices {
    /// The prices in force: a key that is absent or unusable is the reference price.
    pub fn read(&self) -> Prices {
        let price = |field: PriceField, stored: Option<u32>| {
            stored
                .filter(|&micro| usable(field, micro))
                .map_or(field.reference(), MicroUsd::new)
        };
        Prices {
            tx: price(PriceField::Transcription, self.tx),
            input: price(PriceField::Input, self.input),
            output: price(PriceField::Output, self.output),
        }
    }

    /// The words a save of `prices` writes: a price equal to the reference is stored as no key,
    /// so the reset button and typing the reference are the same, and a later correction of the
    /// reference reaches the device.
    pub fn of(prices: &Prices) -> StoredPrices {
        let word = |field: PriceField| {
            let price = field.of(prices);
            (price != field.reference()).then_some(price.get())
        };
        StoredPrices {
            tx: word(PriceField::Transcription),
            input: word(PriceField::Input),
            output: word(PriceField::Output),
        }
    }
}

#[cfg(test)]
mod tests;
