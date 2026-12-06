// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Usage counts, local months, estimates and money.
//!
//! Pure: the store keeps the file and the counting sites call [`Months::add`]. Counts
//! are kept as the service reported them and as the device estimated them, apart, so a sum can say
//! that it holds an estimate. Money is never stored: [`cost`] computes it from the counts and the
//! prices in force when it is shown, so a changed price changes every month.
//!
//! `Usage` keeps reported and `_est` counts apart (serde names of `STATS.JSN`); `Month` is local `YYYY-MM`;
//! `Months` keeps 24 and folds older ones (`add(at, &TzRule, &Usage)`; flatten it into the file);
//! `estimate_tokens`, `Prices` and `cost(&Usage, &Prices) -> Cost` (`tx()`, `org()`, `total()` in `Cents`,
//! `estimated()`).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::date;
use crate::params::{MicroUsd, P_COST_CHARS, P_COST_MONTHS, P_PRICE_IN, P_PRICE_OUT, P_PRICE_TX};
use crate::time::UnixSecs;
use crate::tz::TzRule;

mod price;

pub use price::{
    parse_price, price_text, PriceError, PriceField, StoredPrices, PRICE_TOKENS_MAX, PRICE_TX_MAX,
};

const MICRO_PER_CENT: u128 = 10_000;
const MICRO_PER_TOKEN_UNIT: u128 = 1_000_000;
const SECS_PER_MINUTE: u128 = 60;

/// What was used: audio seconds the transcription service transcribed and the language model's
/// tokens in and out. Each count has an estimated twin that the device counted itself where the
/// service reported nothing; the two are never mixed. The serde names are the file's
/// (`STATS.JSN`); a missing count reads as 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub tx_s: u64,
    #[serde(default)]
    pub tx_s_est: u64,
    #[serde(default, rename = "in")]
    pub tok_in: u64,
    #[serde(default, rename = "in_est")]
    pub tok_in_est: u64,
    #[serde(default, rename = "out")]
    pub tok_out: u64,
    #[serde(default, rename = "out_est")]
    pub tok_out_est: u64,
}

impl Usage {
    pub const ZERO: Usage = Usage {
        tx_s: 0,
        tx_s_est: 0,
        tok_in: 0,
        tok_in_est: 0,
        tok_out: 0,
        tok_out_est: 0,
    };

    /// Audio seconds the service reported.
    pub const fn transcribed(seconds: u64) -> Usage {
        Usage {
            tx_s: seconds,
            ..Usage::ZERO
        }
    }

    /// Audio seconds the device estimated from the sent file's length.
    pub const fn transcribed_est(seconds: u64) -> Usage {
        Usage {
            tx_s_est: seconds,
            ..Usage::ZERO
        }
    }

    /// Tokens of a request the model reported.
    pub const fn tokens(input: u64, output: u64) -> Usage {
        Usage {
            tok_in: input,
            tok_out: output,
            ..Usage::ZERO
        }
    }

    /// Tokens of a request the device estimated from the lengths of the sent and received text
    /// ([`estimate_tokens`]).
    pub const fn tokens_est(input: u64, output: u64) -> Usage {
        Usage {
            tok_in_est: input,
            tok_out_est: output,
            ..Usage::ZERO
        }
    }

    pub const fn is_zero(&self) -> bool {
        self.tx_s == 0
            && self.tx_s_est == 0
            && self.tok_in == 0
            && self.tok_in_est == 0
            && self.tok_out == 0
            && self.tok_out_est == 0
    }

    /// Whether any count in this sum is estimated: the page and `COSTS ›` mark it.
    pub const fn has_estimate(&self) -> bool {
        self.tx_s_est > 0 || self.tok_in_est > 0 || self.tok_out_est > 0
    }

    /// Whether the transcription part holds an estimate.
    pub const fn tx_estimated(&self) -> bool {
        self.tx_s_est > 0
    }

    /// Whether the organising part holds an estimate.
    pub const fn org_estimated(&self) -> bool {
        self.tok_in_est > 0 || self.tok_out_est > 0
    }

    /// All audio seconds, reported and estimated.
    pub const fn audio_seconds(&self) -> u64 {
        self.tx_s.saturating_add(self.tx_s_est)
    }

    /// All input tokens, reported and estimated.
    pub const fn input_tokens(&self) -> u64 {
        self.tok_in.saturating_add(self.tok_in_est)
    }

    /// All output tokens, reported and estimated.
    pub const fn output_tokens(&self) -> u64 {
        self.tok_out.saturating_add(self.tok_out_est)
    }

    /// Adds `other` count by count; a sum never wraps.
    pub fn add(&mut self, other: &Usage) {
        self.tx_s = self.tx_s.saturating_add(other.tx_s);
        self.tx_s_est = self.tx_s_est.saturating_add(other.tx_s_est);
        self.tok_in = self.tok_in.saturating_add(other.tok_in);
        self.tok_in_est = self.tok_in_est.saturating_add(other.tok_in_est);
        self.tok_out = self.tok_out.saturating_add(other.tok_out);
        self.tok_out_est = self.tok_out_est.saturating_add(other.tok_out_est);
    }
}

/// Tokens the device assumes for `chars` characters of text where a model reported no usage:
/// `ceil(chars / P_COST_CHARS)`.
pub const fn estimate_tokens(chars: u64) -> u64 {
    chars.div_ceil(P_COST_CHARS as u64)
}

/// The characters of a request or answer body, the unit of [`estimate_tokens`]: a body that is not
/// UTF-8 counts its bytes.
pub fn body_chars(body: &[u8]) -> u64 {
    let n = std::str::from_utf8(body).map_or(body.len(), |text| text.chars().count());
    n as u64
}

/// The audio a memo was transcribed from, as the `.TXS` version 2 line keeps it: the
/// seconds, and whether any of them is an estimate (`<audio_s>[e]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audio {
    pub secs: u32,
    pub estimated: bool,
}

impl Audio {
    /// The audio seconds of `usage` (reported and estimated added); `None` where it holds none.
    pub fn of(usage: &Usage) -> Option<Audio> {
        let secs = usage.audio_seconds();
        (secs > 0).then(|| Audio {
            secs: u32::try_from(secs).unwrap_or(u32::MAX),
            estimated: usage.tx_estimated(),
        })
    }
}

/// What a memo cost, one count per kind as a commit's `MemoRow.usage` keeps it: the seconds of audio (`None`: not known, a transcript from before version 2), the
/// tokens in and out of all its organising requests, and which of the three are estimates. A kind
/// that mixes reported and estimated counts is estimated as a whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoUsage {
    pub tx_s: Option<u32>,
    pub tok_in: u32,
    pub tok_out: u32,
    pub tx_est: bool,
    pub in_est: bool,
    pub out_est: bool,
}

impl MemoUsage {
    /// The memo's transcription (`.TXS`) and the sum of its organising requests.
    pub fn new(audio: Option<Audio>, org: &Usage) -> MemoUsage {
        let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        MemoUsage {
            tx_s: audio.map(|a| a.secs),
            tok_in: clamp(org.input_tokens()),
            tok_out: clamp(org.output_tokens()),
            tx_est: audio.is_some_and(|a| a.estimated),
            in_est: org.tok_in_est > 0,
            out_est: org.tok_out_est > 0,
        }
    }

    /// The counts as a [`Usage`], each in its reported or estimated column.
    pub fn to_usage(&self) -> Usage {
        let secs = u64::from(self.tx_s.unwrap_or(0));
        let (tok_in, tok_out) = (u64::from(self.tok_in), u64::from(self.tok_out));
        let (mut usage, mut tokens) = (Usage::ZERO, Usage::ZERO);
        if self.tx_est {
            usage.tx_s_est = secs;
        } else {
            usage.tx_s = secs;
        }
        if self.in_est {
            tokens.tok_in_est = tok_in;
        } else {
            tokens.tok_in = tok_in;
        }
        if self.out_est {
            tokens.tok_out_est = tok_out;
        } else {
            tokens.tok_out = tok_out;
        }
        usage.add(&tokens);
        usage
    }
}

/// A calendar month of the user's zone, `YYYY-MM` on disk. The derived order is chronological.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Month {
    year: u16,
    month: u8,
}

impl Month {
    /// The month an instant outside the representable years falls back to, so no usage is lost.
    pub const FIRST: Month = Month {
        year: 1970,
        month: 1,
    };

    /// `None` unless `month` is 1 … 12 and the year is 1970 … 9999.
    pub const fn new(year: u16, month: u8) -> Option<Month> {
        if year < 1970 || year > 9999 || month < 1 || month > 12 {
            None
        } else {
            Some(Month { year, month })
        }
    }

    pub const fn year(self) -> u16 {
        self.year
    }

    pub const fn month(self) -> u8 {
        self.month
    }

    /// The local month at the instant `t` by the zone rule in force at that instant's day; the
    /// month is the one the user's wall clock showed, so it changes at local midnight, not at UTC's.
    pub fn of(t: UnixSecs, rule: &TzRule) -> Month {
        date::local_date(t, rule)
            .and_then(|d| Month::new(d.year(), d.month()))
            .unwrap_or(Month::FIRST)
    }

    /// Exactly `YYYY-MM`.
    pub fn parse(text: &str) -> Option<Month> {
        let b = text.as_bytes();
        let [y0, y1, y2, y3, b'-', m0, m1] = b else {
            return None;
        };
        let digits = [*y0, *y1, *y2, *y3, *m0, *m1];
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let num = |a: u8, b: u8| u16::from(a - b'0') * 10 + u16::from(b - b'0');
        Month::new(num(*y0, *y1) * 100 + num(*y2, *y3), num(*m0, *m1) as u8)
    }
}

impl fmt::Display for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

impl Serialize for Month {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Month {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Month, D::Error> {
        let text = String::deserialize(d)?;
        Month::parse(&text).ok_or_else(|| serde::de::Error::custom("not a month"))
    }
}

/// One month's usage, as `{"m":"2026-11","tx_s":…,"in":…}` in `STATS.JSN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthUsage {
    pub m: Month,
    #[serde(flatten)]
    pub usage: Usage,
}

/// The file's shape of [`Months`], before its rules are applied.
#[derive(Deserialize)]
struct MonthsWire {
    #[serde(default)]
    months: Vec<MonthUsage>,
    #[serde(default)]
    older: Usage,
}

impl From<MonthsWire> for Months {
    fn from(wire: MonthsWire) -> Months {
        Months::from_parts(wire.months, wire.older)
    }
}

/// Usage per local month, the newest [`P_COST_MONTHS`] months kept and everything older summed
/// into one. Serialises as `{"months":[…],"older":{…}}` (flatten it into
/// `STATS.JSN`'s object); a file read is normalised: sorted, a repeated month summed, the oldest
/// beyond the limit folded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "MonthsWire")]
pub struct Months {
    months: Vec<MonthUsage>,
    older: Usage,
}

impl Months {
    pub const fn new() -> Months {
        Months {
            months: Vec::new(),
            older: Usage::ZERO,
        }
    }

    /// Builds from stored parts, applying the rules of a valid file.
    pub fn from_parts(months: Vec<MonthUsage>, older: Usage) -> Months {
        let mut all = Months {
            months: Vec::new(),
            older,
        };
        for m in months {
            all.add_to(m.m, &m.usage);
        }
        all
    }

    /// Counts `usage` in the local month of `at`. Zero usage creates no month.
    pub fn add(&mut self, at: UnixSecs, rule: &TzRule, usage: &Usage) {
        self.add_to(Month::of(at, rule), usage);
    }

    /// Counts `usage` in `month`; when more than [`P_COST_MONTHS`] months would be kept the
    /// oldest folds into [`Months::older`] (also the new usage itself, if its month is the oldest).
    pub fn add_to(&mut self, month: Month, usage: &Usage) {
        if usage.is_zero() {
            return;
        }
        match self.months.binary_search_by_key(&month, |m| m.m) {
            Ok(i) => self.months[i].usage.add(usage),
            Err(i) => self.months.insert(
                i,
                MonthUsage {
                    m: month,
                    usage: *usage,
                },
            ),
        }
        while self.months.len() > P_COST_MONTHS as usize {
            let oldest = self.months.remove(0);
            self.older.add(&oldest.usage);
        }
    }

    /// The kept months, oldest first.
    pub fn months(&self) -> &[MonthUsage] {
        &self.months
    }

    /// The sum of the months that were folded away.
    pub fn older(&self) -> &Usage {
        &self.older
    }

    /// One month's usage; zero for a month with none (or one already folded).
    pub fn month(&self, month: Month) -> Usage {
        self.months
            .binary_search_by_key(&month, |m| m.m)
            .map_or(Usage::ZERO, |i| self.months[i].usage)
    }

    /// The local month of `at`.
    pub fn this_month(&self, at: UnixSecs, rule: &TzRule) -> Usage {
        self.month(Month::of(at, rule))
    }

    /// Everything counted since the last reset: the kept months and the folded sum.
    pub fn total(&self) -> Usage {
        let mut sum = self.older;
        for m in &self.months {
            sum.add(&m.usage);
        }
        sum
    }

    pub fn is_empty(&self) -> bool {
        self.months.is_empty() && self.older.is_zero()
    }
}

/// The three prices in force: per audio minute, per million input tokens, per
/// million output tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prices {
    pub tx: MicroUsd,
    pub input: MicroUsd,
    pub output: MicroUsd,
}

impl Prices {
    /// The reference prices a setting that is absent means.
    pub const REFERENCE: Prices = Prices {
        tx: P_PRICE_TX,
        input: P_PRICE_IN,
        output: P_PRICE_OUT,
    };
}

impl Default for Prices {
    fn default() -> Prices {
        Prices::REFERENCE
    }
}

/// A whole number of US cents, rounded half up. Displays as `D.CC` (dollars).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cents(pub u64);

impl Cents {
    /// Cents of `micro` millionths of a dollar, half a cent rounding up.
    pub const fn of_micro(micro: u64) -> Cents {
        Cents(((micro as u128 + MICRO_PER_CENT / 2) / MICRO_PER_CENT) as u64)
    }
}

impl fmt::Display for Cents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

/// The money of a [`Usage`], split as the cards show it. The exact amounts are in millionths of a
/// dollar; the cents are each part rounded on its own, so the card's total is the sum of the two
/// lines it shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cost {
    pub tx_micro: u64,
    pub org_micro: u64,
    pub tx_estimated: bool,
    pub org_estimated: bool,
}

impl Cost {
    pub const fn tx(&self) -> Cents {
        Cents::of_micro(self.tx_micro)
    }

    pub const fn org(&self) -> Cents {
        Cents::of_micro(self.org_micro)
    }

    /// The two lines' cents added.
    pub const fn total(&self) -> Cents {
        Cents(self.tx().0.saturating_add(self.org().0))
    }

    /// Whether the transcription line is money, but under half a cent: shown `<0.01`, not `0.00`.
    pub const fn tx_small(&self) -> bool {
        self.tx_micro > 0 && self.tx().0 == 0
    }

    /// The same for the organising line.
    pub const fn org_small(&self) -> bool {
        self.org_micro > 0 && self.org().0 == 0
    }

    /// The same for the sum: both lines round to nothing, and something was used.
    pub const fn total_small(&self) -> bool {
        self.total().0 == 0 && (self.tx_micro > 0 || self.org_micro > 0)
    }

    /// Whether any count behind this sum is estimated (`~` on the device, "includes estimates"
    /// on the page).
    pub const fn estimated(&self) -> bool {
        self.tx_estimated || self.org_estimated
    }
}

/// The money of `usage` at `prices`: seconds ÷ 60 × the price per minute, tokens ÷ 10⁶ × the price
/// per million, each rounded half up to a millionth of a dollar. Reported and estimated counts are
/// both priced; the flags say which parts hold an estimate.
pub fn cost(usage: &Usage, prices: &Prices) -> Cost {
    let tx = scaled(usage.audio_seconds(), prices.tx, SECS_PER_MINUTE);
    let input = scaled(usage.input_tokens(), prices.input, MICRO_PER_TOKEN_UNIT);
    let output = scaled(usage.output_tokens(), prices.output, MICRO_PER_TOKEN_UNIT);
    Cost {
        tx_micro: tx,
        org_micro: input.saturating_add(output),
        tx_estimated: usage.tx_estimated(),
        org_estimated: usage.org_estimated(),
    }
}

/// `count × price ÷ per`, half up, in millionths of a dollar.
fn scaled(count: u64, price: MicroUsd, per: u128) -> u64 {
    let exact = u128::from(count) * u128::from(price.get());
    u64::try_from((exact + per / 2) / per).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
