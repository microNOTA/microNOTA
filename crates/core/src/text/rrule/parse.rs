// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `RRULE` value as a [`Rule`]: the subset the expander computes (daily to yearly, `INTERVAL`, `COUNT`, `UNTIL`, `BYDAY` with ordinals, `BYMONTHDAY`, `BYMONTH`, one `BYSETPOS`, `WKST`).
//! A part or a combination outside the subset is an [`Outside`] naming why, never a guess; every list is bounded and every parser is total.

use super::super::ical::{parse_local, Form, Local};
use crate::tz::days_from_civil;

/// Longest list in one part (`BYDAY=…`), so a hostile value costs a bounded amount.
const MAX_LIST: usize = 64;
/// Most digits of a number in the rule.
const MAX_DIGITS: usize = 9;

/// Why a series is outside the subset (the series is *not synced: repeat rule*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outside {
    /// `FREQ` below a day (`HOURLY`, `MINUTELY`, `SECONDLY`) or unknown.
    Frequency,
    /// A part the expander does not compute (`BYHOUR`, `BYWEEKNO`, `BYYEARDAY`, `X-…`) or one the frequency does not allow (`BYMONTHDAY` with `WEEKLY`, an ordinal with `DAILY`).
    Part,
    /// More than one `BYSETPOS` value.
    SetPos,
    /// `RANGE=THISANDFUTURE` on an override.
    Range,
    /// A `TZID` of an `EXDATE`, `RDATE` or override that no table or `VTIMEZONE` knows, or a date list of the wrong kind.
    Dates,
    /// A rule or a date list that does not parse.
    Syntax,
}

impl Outside {
    /// A short word for logs; no text of the object.
    pub const fn word(self) -> &'static str {
        match self {
            Outside::Frequency => "frequency",
            Outside::Part => "part",
            Outside::SetPos => "setpos",
            Outside::Range => "range",
            Outside::Dates => "dates",
            Outside::Syntax => "syntax",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// One `BYDAY` entry: a weekday (0 = Monday … 6 = Sunday) and its ordinal (0 = every, `-1` the last, `2` the second).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ByDay {
    pub ord: i8,
    pub day: u8,
}

/// `UNTIL` as written; it is compared in the form it has (RFC 5545 §3.3.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Until {
    pub local: Local,
    pub form: Form,
}

impl Until {
    /// Days since 1970 of the date part.
    pub fn days(&self) -> i64 {
        days_from_civil(i64::from(self.local.year), self.local.month, self.local.day)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rule {
    pub freq: Freq,
    pub interval: i64,
    pub count: Option<i64>,
    pub until: Option<Until>,
    pub by_day: Vec<ByDay>,
    pub by_month_day: Vec<i8>,
    pub by_month: Vec<u8>,
    pub set_pos: Option<i16>,
    /// The first day of a week for `WEEKLY` with an interval above 1 (0 = Monday).
    pub wkst: u8,
}

fn number(text: &str) -> Option<i64> {
    let digits = text.as_bytes();
    if digits.is_empty() || digits.len() > MAX_DIGITS || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.parse().ok()
}

fn signed(text: &str) -> Option<i64> {
    match text.as_bytes().first()? {
        b'-' => number(&text[1..]).map(|n| -n),
        b'+' => number(&text[1..]),
        _ => number(text),
    }
}

fn weekday(text: &str) -> Option<u8> {
    const NAMES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let at = NAMES.iter().position(|n| n.eq_ignore_ascii_case(text))?;
    u8::try_from(at).ok()
}

fn by_day(value: &str) -> Result<Vec<ByDay>, Outside> {
    let mut out = Vec::new();
    for item in value.split(',') {
        if out.len() >= MAX_LIST || item.len() < 2 || !item.is_char_boundary(item.len() - 2) {
            return Err(Outside::Syntax);
        }
        let (ord, day) = item.split_at(item.len() - 2);
        let day = weekday(day).ok_or(Outside::Syntax)?;
        let ord = if ord.is_empty() {
            0
        } else {
            let n = signed(ord).ok_or(Outside::Syntax)?;
            if n == 0 || n.abs() > 53 {
                return Err(Outside::Syntax);
            }
            i8::try_from(n).map_err(|_| Outside::Syntax)?
        };
        out.push(ByDay { ord, day });
    }
    Ok(out)
}

fn ranged<T: TryFrom<i64>>(value: &str, lo: i64, hi: i64) -> Result<Vec<T>, Outside> {
    let mut out = Vec::new();
    for item in value.split(',') {
        let n = signed(item).ok_or(Outside::Syntax)?;
        if out.len() >= MAX_LIST || n < lo || n > hi || n == 0 {
            return Err(Outside::Syntax);
        }
        out.push(T::try_from(n).map_err(|_| Outside::Syntax)?);
    }
    Ok(out)
}

fn until(value: &str) -> Result<Until, Outside> {
    let (local, form) = parse_local(value).ok_or(Outside::Syntax)?;
    Ok(Until { local, form })
}

/// Reads an `RRULE` value (`FREQ=WEEKLY;BYDAY=MO,WE`).
pub(super) fn parse(text: &str) -> Result<Rule, Outside> {
    let mut rule = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        by_month_day: Vec::new(),
        by_month: Vec::new(),
        set_pos: None,
        wkst: 0,
    };
    let mut seen = [false; 10];
    let mut freq = None;
    for part in text.split(';').filter(|p| !p.is_empty()) {
        let (name, value) = part.split_once('=').ok_or(Outside::Syntax)?;
        let slot = match name.to_ascii_uppercase().as_str() {
            "FREQ" => 0,
            "INTERVAL" => 1,
            "COUNT" => 2,
            "UNTIL" => 3,
            "BYDAY" => 4,
            "BYMONTHDAY" => 5,
            "BYMONTH" => 6,
            "BYSETPOS" => 7,
            "WKST" => 8,
            "BYHOUR" | "BYMINUTE" | "BYSECOND" | "BYWEEKNO" | "BYYEARDAY" => {
                return Err(Outside::Part)
            }
            _ if name.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("X-")) => {
                return Err(Outside::Part)
            }
            _ => return Err(Outside::Syntax),
        };
        if std::mem::replace(&mut seen[slot], true) {
            return Err(Outside::Syntax);
        }
        match slot {
            0 => {
                freq = Some(match value.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    "HOURLY" | "MINUTELY" | "SECONDLY" => return Err(Outside::Frequency),
                    _ => return Err(Outside::Syntax),
                })
            }
            1 => rule.interval = number(value).filter(|n| *n >= 1).ok_or(Outside::Syntax)?,
            2 => rule.count = Some(number(value).filter(|n| *n >= 1).ok_or(Outside::Syntax)?),
            3 => rule.until = Some(until(value)?),
            4 => rule.by_day = by_day(value)?,
            5 => rule.by_month_day = ranged(value, -31, 31)?,
            6 => rule.by_month = ranged(value, 1, 12)?,
            7 => {
                if value.contains(',') {
                    return Err(Outside::SetPos);
                }
                let n = signed(value).filter(|n| *n != 0 && n.abs() <= 366);
                rule.set_pos =
                    Some(i16::try_from(n.ok_or(Outside::Syntax)?).map_err(|_| Outside::Syntax)?);
            }
            _ => rule.wkst = weekday(value).ok_or(Outside::Syntax)?,
        }
    }
    rule.freq = freq.ok_or(Outside::Syntax)?;
    check(&rule)?;
    Ok(rule)
}

/// The combinations RFC 5545's table does not allow, and the one the expander does not compute (an ordinal beside `BYMONTHDAY`).
fn check(rule: &Rule) -> Result<(), Outside> {
    let ordinal = rule.by_day.iter().any(|d| d.ord != 0);
    let free = matches!(rule.freq, Freq::Monthly | Freq::Yearly);
    if (ordinal && !free) || (ordinal && !rule.by_month_day.is_empty()) {
        return Err(Outside::Part);
    }
    if rule.freq == Freq::Weekly && !rule.by_month_day.is_empty() {
        return Err(Outside::Part);
    }
    Ok(())
}
