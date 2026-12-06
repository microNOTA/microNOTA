// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Civil-time conversion and the POSIX time-zone rule.
//!
//! Supported rule: `std offset [dst [offset] ,start[/time],end[/time]]` with `Mm.w.d` dates, the
//! form tzdata uses for daylight saving worldwide. Names are three or more letters or
//! `<...>`-quoted. The `Jn` and `n` date forms are rejected with [`TzError::UnsupportedDateForm`].
//! A daylight-saving name without rules is rejected too: the implementation-defined default of
//! POSIX is not something a build config should silently rely on.
//!
//! `TzRule::{std_east_secs, daylight}`, `Dst` and `Transition::{month, week, weekday, time_secs, wall_secs}`
//! are public for `data::ics`.

use std::fmt;

use crate::time::{LocalTime, UnixSecs};

const SECS_PER_DAY: i64 = 86_400;
const SECS_PER_HOUR: i32 = 3600;
/// Last second of 9999-12-31 UTC: the end of what [`LocalTime`] can hold.
const MAX_CIVIL_SECS: i64 = 253_402_300_799;

// The calendar below is done in 32-bit integers for every date a device can hold: Xtensa has a
// hardware 32-bit divide and none for 64 bits (a call to `__divdi3`, hundreds of cycles), and the
// agenda converts thousands of dates per scan. The 64-bit bodies stay for the dates
// outside +-1 000 000 years, which only the tests ask for.

/// Days since 1970-01-01 of a proleptic Gregorian date. `month` is 1..=12, `day` 1..=31.
pub const fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    if year > -1_000_000 && year < 1_000_000 {
        return days_from_civil_32(year as i32, month, day) as i64;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

const fn days_from_civil_32(year: i32, month: u8, day: u8) -> i32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month as i32 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The `(year, month, day)` of a day count since 1970-01-01.
pub const fn civil_from_days(days: i64) -> (i64, u8, u8) {
    if days > -1_000_000_000 && days < 1_000_000_000 {
        let (year, month, day) = civil_from_days_32(days as i32);
        return (year as i64, month, day);
    }
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

const fn civil_from_days_32(days: i32) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// 0 = Sunday … 6 = Saturday.
pub(crate) const fn weekday_of_days(days: i64) -> u8 {
    if days > -1_000_000_000 && days < 1_000_000_000 {
        return (days as i32 + 4).rem_euclid(7) as u8;
    }
    (days + 4).rem_euclid(7) as u8
}

/// The whole days of `secs` since the epoch, rounded down. For the seconds a date can hold it
/// divides 32 bits by 675 (`86 400 = 128 * 675`; the floor of a floor is the floor).
const fn days_of_secs(secs: i64) -> i64 {
    if secs >= 0 && secs < (1 << 38) {
        return ((secs >> 7) as u32 / 675) as i64;
    }
    secs.div_euclid(SECS_PER_DAY)
}

/// Reads `t` as a calendar time of day in whatever zone the caller means; `None` outside
/// 1970-01-01 … 9999-12-31.
pub const fn civil_from_unix(t: UnixSecs) -> Option<LocalTime> {
    let secs = t.get();
    if secs < 0 || secs > MAX_CIVIL_SECS {
        return None;
    }
    let days = days_of_secs(secs);
    let (year, month, day) = civil_from_days(days);
    // The true value is under 86 400, so the difference modulo 2^32 is exact.
    let in_day = (secs as u32).wrapping_sub((days as u32).wrapping_mul(86_400));
    LocalTime::new(
        year as u16,
        month,
        day,
        (in_day / 3600) as u8,
        (in_day % 3600 / 60) as u8,
        (in_day % 60) as u8,
    )
}

/// The inverse of [`civil_from_unix`]: the calendar fields read as if they were UTC.
pub const fn unix_from_civil(t: &LocalTime) -> UnixSecs {
    let days = days_from_civil(t.year() as i64, t.month(), t.day());
    UnixSecs::new(
        days * SECS_PER_DAY + t.hour() as i64 * 3600 + t.minute() as i64 * 60 + t.second() as i64,
    )
}

/// Why a rule string was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TzError {
    Empty,
    /// Something else was found at byte offset `at`.
    Expected {
        what: &'static str,
        at: usize,
    },
    /// A number is outside its allowed range.
    OutOfRange {
        what: &'static str,
        at: usize,
    },
    /// `Jn` or `n` date: only `Mm.w.d` is supported.
    UnsupportedDateForm {
        at: usize,
    },
    /// A daylight-saving name without `,start,end` rules.
    MissingDstRules,
    /// Characters left after a complete rule.
    TrailingInput {
        at: usize,
    },
}

impl fmt::Display for TzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TzError::Empty => write!(f, "the time-zone rule is empty"),
            TzError::Expected { what, at } => write!(f, "expected {what} at position {at}"),
            TzError::OutOfRange { what, at } => write!(f, "{what} out of range at position {at}"),
            TzError::UnsupportedDateForm { at } => write!(
                f,
                "date form at position {at} is not supported: use Mm.w.d (month.week.weekday), \
                 not Jn or n"
            ),
            TzError::MissingDstRules => write!(
                f,
                "a daylight-saving zone needs explicit rules, for example \
                 CET-1CEST,M3.5.0,M10.5.0/3"
            ),
            TzError::TrailingInput { at } => write!(f, "unexpected input at position {at}"),
        }
    }
}

impl std::error::Error for TzError {}

/// A `Mm.w.d/time` transition date: weekday `weekday` (0 = Sunday) of week `week` of `month`,
/// with week 5 meaning the last one, at `time_secs` wall-clock seconds after midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    month: u8,
    week: u8,
    weekday: u8,
    time_secs: i32,
}

impl Transition {
    /// The month, 1 to 12.
    pub const fn month(&self) -> u8 {
        self.month
    }

    /// The week of the month, 1 to 5 (5 is the last one).
    pub const fn week(&self) -> u8 {
        self.week
    }

    /// The weekday, 0 = Sunday.
    pub const fn weekday(&self) -> u8 {
        self.weekday
    }

    /// The wall-clock seconds after midnight; outside `0..86400` for a rule such as `M3.5.0/-1`.
    pub const fn time_secs(&self) -> i32 {
        self.time_secs
    }

    /// Wall-clock seconds since the epoch of this transition in `year`, as if the wall clock
    /// were UTC.
    pub fn wall_secs(&self, year: i64) -> i64 {
        let first = days_from_civil(year, self.month, 1);
        let ahead = (i64::from(self.weekday) - i64::from(weekday_of_days(first))).rem_euclid(7);
        let mut day = first + ahead + 7 * (i64::from(self.week) - 1);
        let next_month = if self.month == 12 {
            days_from_civil(year + 1, 1, 1)
        } else {
            days_from_civil(year, self.month + 1, 1)
        };
        while day >= next_month {
            day -= 7;
        }
        day * SECS_PER_DAY + i64::from(self.time_secs)
    }
}

/// The daylight-saving half of a rule: its offset and the two transitions, each told in the wall
/// clock in force just before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dst {
    pub east_secs: i32,
    pub start: Transition,
    pub end: Transition,
}

/// A parsed POSIX time-zone rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TzRule {
    std_east_secs: i32,
    dst: Option<Dst>,
}

/// The offset in force at an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offset {
    /// Seconds to add to UTC to get local time.
    pub east_secs: i32,
    pub is_dst: bool,
}

/// UTC with no daylight saving.
pub const UTC: TzRule = TzRule {
    std_east_secs: 0,
    dst: None,
};

/// The transitions around a year, found once and read for many instants: a scan of
/// the agenda asks for thousands of offsets in the same one or two years, and each answer from
/// scratch is six transitions of date arithmetic.
#[derive(Debug, Clone, Copy)]
pub struct OffsetCache<'a> {
    rule: &'a TzRule,
    year: i64,
    /// `(instant, goes to daylight saving)` of the year before, the year and the year after.
    events: [(i64, bool); 6],
}

impl<'a> OffsetCache<'a> {
    pub fn new(rule: &'a TzRule) -> OffsetCache<'a> {
        OffsetCache {
            rule,
            year: i64::MIN,
            events: [(0, false); 6],
        }
    }

    /// The offset in force at the wall time `wall` (seconds read as if UTC) when it is the same
    /// for three days either side, which is nearly always: `to_utc` then needs this one answer
    /// and not five. `None` near a transition (or outside the years a date can hold).
    pub(crate) fn steady_east(&mut self, wall: i64) -> Option<i64> {
        let rule = self.rule;
        let Some(dst) = &rule.dst else {
            return Some(i64::from(rule.std_east_secs));
        };
        let year = civil_from_days(days_of_secs(wall)).0;
        if !(1971..=9998).contains(&year) {
            return None;
        }
        self.load(rule, dst, year);
        let near = self
            .events
            .iter()
            .any(|&(at, _)| (at - wall).abs() <= 3 * SECS_PER_DAY);
        (!near).then(|| i64::from(self.offset_at(UnixSecs::new(wall)).east_secs))
    }

    fn load(&mut self, rule: &TzRule, dst: &Dst, year: i64) {
        if year != self.year {
            self.year = year;
            for (i, y) in (year - 1..=year + 1).enumerate() {
                let start = dst.start.wall_secs(y) - i64::from(rule.std_east_secs);
                let end = dst.end.wall_secs(y) - i64::from(dst.east_secs);
                self.events[2 * i] = (start, true);
                self.events[2 * i + 1] = (end, false);
            }
        }
    }

    /// The offset in force at `t`: the same answer as [`TzRule::offset_at`].
    pub fn offset_at(&mut self, t: UnixSecs) -> Offset {
        let rule = self.rule;
        let std = Offset {
            east_secs: rule.std_east_secs,
            is_dst: false,
        };
        let Some(dst) = &rule.dst else {
            return std;
        };
        let year = civil_from_days(days_of_secs(t.get())).0.clamp(1969, 10_000);
        self.load(rule, dst, year);
        // The latest transition not after `t`, the later one of two at the same instant.
        let mut latest = i64::MIN;
        let mut in_dst = false;
        for &(at, to_dst) in &self.events {
            if at <= t.get() && at >= latest {
                latest = at;
                in_dst = to_dst;
            }
        }
        if in_dst {
            Offset {
                east_secs: dst.east_secs,
                is_dst: true,
            }
        } else {
            std
        }
    }
}

impl TzRule {
    /// Seconds east of UTC outside daylight saving.
    pub const fn std_east_secs(&self) -> i32 {
        self.std_east_secs
    }

    /// The daylight-saving half, `None` for a fixed offset.
    pub const fn daylight(&self) -> Option<Dst> {
        self.dst
    }

    pub fn offset_at(&self, t: UnixSecs) -> Offset {
        OffsetCache::new(self).offset_at(t)
    }

    /// Local calendar time at the UTC instant `t`; `None` outside 1970…9999 local.
    pub fn local_from_utc(&self, t: UnixSecs) -> Option<LocalTime> {
        let east = i64::from(self.offset_at(t).east_secs);
        civil_from_unix(UnixSecs::new(t.get().saturating_add(east)))
    }
}

/// Parses a POSIX time-zone rule such as `CET-1CEST,M3.5.0,M10.5.0/3` or `UTC0`.
pub fn parse(rule: &str) -> Result<TzRule, TzError> {
    if rule.is_empty() {
        return Err(TzError::Empty);
    }
    let mut p = Parser {
        text: rule.as_bytes(),
        at: 0,
    };
    p.name("standard-time name")?;
    let std_east = -p.offset("standard-time offset", 24)?;
    if p.done() {
        return Ok(TzRule {
            std_east_secs: std_east,
            dst: None,
        });
    }
    p.name("daylight-saving name")?;
    let dst_east = if p.done() || p.peek() == Some(b',') {
        std_east + SECS_PER_HOUR
    } else {
        -p.offset("daylight-saving offset", 24)?
    };
    if !p.eat(b',') {
        return Err(if p.done() {
            TzError::MissingDstRules
        } else {
            TzError::Expected {
                what: "`,` before the rules",
                at: p.at,
            }
        });
    }
    let start = p.transition()?;
    if !p.eat(b',') {
        return Err(TzError::Expected {
            what: "`,` and the end rule",
            at: p.at,
        });
    }
    let end = p.transition()?;
    if !p.done() {
        return Err(TzError::TrailingInput { at: p.at });
    }
    Ok(TzRule {
        std_east_secs: std_east,
        dst: Some(Dst {
            east_secs: dst_east,
            start,
            end,
        }),
    })
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn done(&self) -> bool {
        self.at >= self.text.len()
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn name(&mut self, what: &'static str) -> Result<(), TzError> {
        let start = self.at;
        if self.eat(b'<') {
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-')
            {
                self.at += 1;
            }
            if self.at == start + 1 || !self.eat(b'>') {
                return Err(TzError::Expected { what, at: start });
            }
            return Ok(());
        }
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.at += 1;
        }
        if self.at - start < 3 {
            return Err(TzError::Expected { what, at: start });
        }
        Ok(())
    }

    fn number(&mut self, what: &'static str) -> Result<u32, TzError> {
        let start = self.at;
        let mut value: u32 = 0;
        while let Some(digit) = self.peek().filter(u8::is_ascii_digit) {
            value = value
                .saturating_mul(10)
                .saturating_add(u32::from(digit - b'0'));
            self.at += 1;
        }
        if self.at == start {
            return Err(TzError::Expected { what, at: start });
        }
        Ok(value)
    }

    /// `[+-]hh[:mm[:ss]]` in seconds, hours up to `max_hours`.
    fn offset(&mut self, what: &'static str, max_hours: u32) -> Result<i32, TzError> {
        let start = self.at;
        let negative = if self.eat(b'-') {
            true
        } else {
            self.eat(b'+');
            false
        };
        let hours = self.number(what)?;
        let mut minutes = 0;
        let mut seconds = 0;
        if self.eat(b':') {
            minutes = self.number(what)?;
            if self.eat(b':') {
                seconds = self.number(what)?;
            }
        }
        if hours > max_hours || minutes > 59 || seconds > 59 {
            return Err(TzError::OutOfRange { what, at: start });
        }
        let total = (hours * 3600 + minutes * 60 + seconds) as i32;
        Ok(if negative { -total } else { total })
    }

    fn transition(&mut self) -> Result<Transition, TzError> {
        let at = self.at;
        if !self.eat(b'M') {
            return Err(
                if self.peek().is_some_and(|c| c == b'J' || c.is_ascii_digit()) {
                    TzError::UnsupportedDateForm { at }
                } else {
                    TzError::Expected {
                        what: "a date of the form Mm.w.d",
                        at,
                    }
                },
            );
        }
        let month = self.number("month")?;
        if !self.eat(b'.') {
            return Err(TzError::Expected {
                what: "`.` after the month",
                at: self.at,
            });
        }
        let week = self.number("week")?;
        if !self.eat(b'.') {
            return Err(TzError::Expected {
                what: "`.` after the week",
                at: self.at,
            });
        }
        let weekday = self.number("weekday")?;
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
            return Err(TzError::OutOfRange {
                what: "month 1-12, week 1-5 or weekday 0-6",
                at,
            });
        }
        let time_secs = if self.eat(b'/') {
            self.offset("transition time", 167)?
        } else {
            2 * SECS_PER_HOUR
        };
        Ok(Transition {
            month: month as u8,
            week: week as u8,
            weekday: weekday as u8,
            time_secs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_and_known_dates_convert_to_day_counts() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(1970, 1, 2), 1);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        assert_eq!(days_from_civil(2099, 12, 31), 47_481);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(47_481), (2099, 12, 31));
    }

    #[test]
    fn day_counts_round_trip_across_1970_to_2099() {
        for days in 0..=47_482 {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "{y}-{m}-{d}");
        }
    }

    #[test]
    fn unix_and_civil_convert_both_ways() {
        let t = UnixSecs::new(1_709_210_096);
        let civil = civil_from_unix(t);
        assert_eq!(civil, LocalTime::new(2024, 2, 29, 12, 34, 56));
        assert_eq!(civil.map(|c| unix_from_civil(&c)), Some(t));
        assert_eq!(
            civil_from_unix(UnixSecs::new(0)),
            LocalTime::new(1970, 1, 1, 0, 0, 0)
        );
        assert_eq!(civil_from_unix(UnixSecs::new(-1)), None);
        assert_eq!(
            civil_from_unix(UnixSecs::new(MAX_CIVIL_SECS)),
            LocalTime::new(9999, 12, 31, 23, 59, 59)
        );
        assert_eq!(civil_from_unix(UnixSecs::new(MAX_CIVIL_SECS + 1)), None);
    }

    /// The calendar and offset code as it was before the 32-bit paths (64-bit throughout, a `Vec` and a
    /// sort per offset): the oracle of the 32-bit paths and the cache.
    mod before {
        use super::*;

        pub fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
            let y = if month <= 2 { year - 1 } else { year };
            let era = y.div_euclid(400);
            let yoe = y - era * 400;
            let mp = (month as i64 + 9) % 12;
            let doy = (153 * mp + 2) / 5 + day as i64 - 1;
            let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
            era * 146_097 + doe - 719_468
        }

        pub fn civil_from_days(days: i64) -> (i64, u8, u8) {
            let z = days + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
            let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
            let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
            (year, month, day)
        }

        fn wall_secs(t: &Transition, year: i64) -> i64 {
            let first = days_from_civil(year, t.month, 1);
            let ahead = (i64::from(t.weekday) - (first + 4).rem_euclid(7)).rem_euclid(7);
            let mut day = first + ahead + 7 * (i64::from(t.week) - 1);
            let next_month = if t.month == 12 {
                days_from_civil(year + 1, 1, 1)
            } else {
                days_from_civil(year, t.month + 1, 1)
            };
            while day >= next_month {
                day -= 7;
            }
            day * SECS_PER_DAY + i64::from(t.time_secs)
        }

        /// `to_utc` of a wall time, with the old offsets.
        pub fn to_utc_wall(wall: i64, rule: &TzRule) -> i64 {
            let east_at = |t: i64| i64::from(offset_at(rule, UnixSecs::new(t)).east_secs);
            let before = east_at(wall - SECS_PER_DAY);
            let after = east_at(wall + SECS_PER_DAY);
            let holds = |east: i64| east_at(wall - east) == east;
            match (holds(before), holds(after)) {
                (true, true) => (wall - before).min(wall - after),
                (false, true) => wall - after,
                _ => wall - before,
            }
        }

        pub fn offset_at(rule: &TzRule, t: UnixSecs) -> Offset {
            let std = Offset {
                east_secs: rule.std_east_secs,
                is_dst: false,
            };
            let Some(dst) = &rule.dst else {
                return std;
            };
            let year = civil_from_days(t.get().div_euclid(SECS_PER_DAY))
                .0
                .clamp(1969, 10_000);
            let mut events = Vec::with_capacity(6);
            for y in year - 1..=year + 1 {
                events.push((
                    wall_secs(&dst.start, y) - i64::from(rule.std_east_secs),
                    true,
                ));
                events.push((wall_secs(&dst.end, y) - i64::from(dst.east_secs), false));
            }
            events.sort_by_key(|&(at, _)| at);
            let in_dst = events
                .iter()
                .rev()
                .find(|&&(at, _)| at <= t.get())
                .is_some_and(|&(_, to_dst)| to_dst);
            if in_dst {
                Offset {
                    east_secs: dst.east_secs,
                    is_dst: true,
                }
            } else {
                std
            }
        }
    }

    #[test]
    fn the_32_bit_calendar_agrees_with_the_64_bit_one() {
        for days in (-800_000..3_000_000).step_by(7).chain(2_900_000..3_000_000) {
            assert_eq!(
                civil_from_days(days),
                before::civil_from_days(days),
                "{days}"
            );
            assert_eq!(
                weekday_of_days(days),
                ((days + 4).rem_euclid(7)) as u8,
                "{days}"
            );
        }
        for year in [
            -5_000_i64, -400, -1, 0, 1, 1969, 1970, 2026, 2400, 9999, 10_000, 999_999,
        ] {
            for month in 1..=12 {
                for day in [1, 15, 28, 31] {
                    assert_eq!(
                        days_from_civil(year, month, day),
                        before::days_from_civil(year, month, day),
                        "{year}-{month}-{day}"
                    );
                }
            }
        }
        for days in [
            -2_000_000_000_i64,
            -1_000_000_000,
            1_000_000_000,
            2_000_000_000,
            i64::from(i32::MAX),
        ] {
            assert_eq!(
                civil_from_days(days),
                before::civil_from_days(days),
                "{days}"
            );
        }
        for year in [-5_000_000_i64, -1_000_000, 1_000_000, 5_000_000] {
            assert_eq!(
                days_from_civil(year, 3, 1),
                before::days_from_civil(year, 3, 1),
                "{year}"
            );
        }
    }

    #[test]
    fn the_seconds_of_a_date_split_the_same_way_as_by_a_64_bit_divide() {
        let edges = [
            0,
            1,
            86_399,
            86_400,
            86_401,
            1_000_000_000,
            MAX_CIVIL_SECS - 86_400,
            MAX_CIVIL_SECS,
            MAX_CIVIL_SECS + 1,
            (1_i64 << 38) - 1,
            1 << 38,
            -1,
            -86_400,
            i64::MAX,
        ];
        for secs in edges
            .into_iter()
            .chain((0..MAX_CIVIL_SECS).step_by(1_000_003))
        {
            assert_eq!(days_of_secs(secs), secs.div_euclid(SECS_PER_DAY), "{secs}");
            let Some(civil) = civil_from_unix(UnixSecs::new(secs)) else {
                assert!(!(0..=MAX_CIVIL_SECS).contains(&secs), "{secs}");
                continue;
            };
            let in_day = secs.rem_euclid(SECS_PER_DAY);
            assert_eq!(
                (civil.hour(), civil.minute(), civil.second()),
                (
                    (in_day / 3600) as u8,
                    (in_day % 3600 / 60) as u8,
                    (in_day % 60) as u8
                ),
                "{secs}"
            );
            assert_eq!(unix_from_civil(&civil).get(), secs, "{secs}");
        }
    }

    #[test]
    fn the_cached_offset_is_the_old_offset_in_every_zone() {
        use crate::tzdb::ZONES;
        let instants: Vec<i64> = (0..=60)
            .map(|k| 1_000_000_000 + k * 31_536_000 / 4 + k * 3_601)
            .chain([-1, 0, 1, 253_402_300_799, 253_402_300_800])
            .collect();
        for &(name, _) in ZONES {
            let rule = crate::tzdb::lookup(name).expect(name);
            let mut cache = OffsetCache::new(&rule);
            let mut times = instants.clone();
            if let Some(dst) = &rule.dst {
                for year in [1970, 2024, 2025, 2026, 2027, 2038, 2100] {
                    for transition in [&dst.start, &dst.end] {
                        let at = transition.wall_secs(year) - i64::from(rule.std_east_secs);
                        times.extend([at - 1, at, at + 1, at - 3_600, at + 3_600]);
                    }
                }
            }
            for t in times {
                let t = UnixSecs::new(t);
                let old = before::offset_at(&rule, t);
                assert_eq!(rule.offset_at(t), old, "{name} at {t:?}");
                assert_eq!(cache.offset_at(t), old, "{name} cached at {t:?}");
            }
        }
    }

    #[test]
    fn to_utc_with_the_shortcut_is_the_old_to_utc_near_every_transition_of_every_zone() {
        use crate::date::{to_utc_in, CivilDate, Clock};
        use crate::tzdb::ZONES;
        for &(name, _) in ZONES {
            let rule = crate::tzdb::lookup(name).expect(name);
            let mut cache = OffsetCache::new(&rule);
            let mut walls: Vec<i64> = (0..40).map(|k| 1_700_000_000 + k * 3_600 * 91).collect();
            if let Some(dst) = &rule.dst {
                for year in [1971, 2024, 2026, 2027, 2037, 2100, 9998] {
                    for transition in [&dst.start, &dst.end] {
                        let at = transition.wall_secs(year);
                        walls.extend((-5..=5).map(|d| at + d * SECS_PER_DAY));
                        walls.extend((-4..=4).map(|h| at + h * 3_600));
                    }
                }
            }
            for wall in walls {
                let days = wall.div_euclid(SECS_PER_DAY);
                let (year, month, day) = civil_from_days(days);
                let in_day = wall.rem_euclid(SECS_PER_DAY);
                let date = CivilDate::new(year as u16, month, day).expect(name);
                let clock = Clock::new((in_day / 3_600) as u8, (in_day % 3_600 / 60) as u8);
                let wall = days * SECS_PER_DAY + clock.map_or(0, Clock::secs_of_day);
                assert_eq!(
                    to_utc_in(date, clock, &mut cache).get(),
                    before::to_utc_wall(wall, &rule),
                    "{name} at wall {wall}"
                );
            }
        }
    }

    #[test]
    fn two_transitions_at_one_instant_leave_the_later_one_in_force() {
        let rule = parse("CET-1CEST,M3.5.0/2,M3.5.0/3").unwrap();
        let dst = rule.dst.unwrap();
        let at = dst.start.wall_secs(2026) - i64::from(rule.std_east_secs);
        assert_eq!(at, dst.end.wall_secs(2026) - i64::from(dst.east_secs));
        for t in [at - 1, at, at + 1] {
            let t = UnixSecs::new(t);
            assert_eq!(rule.offset_at(t), before::offset_at(&rule, t), "{t:?}");
        }
        assert!(!rule.offset_at(UnixSecs::new(at)).is_dst);
    }

    #[test]
    fn utc_rule_parses_and_has_no_offset() {
        let rule = parse("UTC0").unwrap();
        assert_eq!(rule, UTC);
        let t = UnixSecs::new(1_709_210_096);
        assert_eq!(rule.local_from_utc(t), civil_from_unix(t));
        assert_eq!(
            rule.offset_at(t),
            Offset {
                east_secs: 0,
                is_dst: false
            }
        );
    }

    #[test]
    fn offsets_follow_the_posix_sign_convention() {
        assert_eq!(
            parse("EST5").unwrap().offset_at(UnixSecs::new(0)).east_secs,
            -5 * 3600
        );
        assert_eq!(
            parse("JST-9")
                .unwrap()
                .offset_at(UnixSecs::new(0))
                .east_secs,
            9 * 3600
        );
        assert_eq!(
            parse("IST-5:30")
                .unwrap()
                .offset_at(UnixSecs::new(0))
                .east_secs,
            19_800
        );
        assert_eq!(
            parse("<+0545>-5:45")
                .unwrap()
                .offset_at(UnixSecs::new(0))
                .east_secs,
            20_700
        );
        assert_eq!(
            parse("<-03>3")
                .unwrap()
                .offset_at(UnixSecs::new(0))
                .east_secs,
            -10_800
        );
    }

    #[test]
    fn full_rule_parses() {
        let rule = parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        let dst = rule.dst.unwrap();
        assert_eq!(rule.std_east_secs, 3600);
        assert_eq!(dst.east_secs, 7200);
        assert_eq!(
            dst.start,
            Transition {
                month: 3,
                week: 5,
                weekday: 0,
                time_secs: 7200
            }
        );
        assert_eq!(
            dst.end,
            Transition {
                month: 10,
                week: 5,
                weekday: 0,
                time_secs: 10_800
            }
        );
    }

    #[test]
    fn explicit_dst_offset_and_negative_times_parse() {
        let rule = parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(rule.dst.unwrap().east_secs, 39_600);
        let rule = parse("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap();
        assert_eq!(rule.dst.unwrap().start.time_secs, -3600);
        assert_eq!(rule.dst.unwrap().end.time_secs, 0);
    }

    #[test]
    fn julian_forms_are_rejected_with_a_clear_message() {
        for rule in ["EST5EDT,J60,J300", "EST5EDT,60,300", "EST5EDT,M3.2.0,J300"] {
            let err = parse(rule).unwrap_err();
            assert!(
                matches!(err, TzError::UnsupportedDateForm { .. }),
                "{rule}: {err:?}"
            );
            assert!(err.to_string().contains("Mm.w.d"), "{err}");
        }
    }

    #[test]
    fn malformed_rules_are_rejected() {
        let cases: [(&str, TzError); 6] = [
            ("", TzError::Empty),
            (
                "CET",
                TzError::Expected {
                    what: "standard-time offset",
                    at: 3,
                },
            ),
            ("CET-1CEST", TzError::MissingDstRules),
            ("CET-1CEST-2", TzError::MissingDstRules),
            (
                "CET-1CEST,M3.5.0,M10.5.0/3x",
                TzError::TrailingInput { at: 26 },
            ),
            (
                "CET-25",
                TzError::OutOfRange {
                    what: "standard-time offset",
                    at: 3,
                },
            ),
        ];
        for (rule, expected) in cases {
            assert_eq!(parse(rule), Err(expected), "{rule:?}");
        }
        for rule in [
            "1-1",
            "AB-1",
            "<>-1",
            "<A-1",
            "CET-1CEST,M13.1.0,M10.5.0",
            "CET-1CEST,M3.0.0,M10.5.0",
            "CET-1CEST,M3.6.0,M10.5.0",
            "CET-1CEST,M3.5.7,M10.5.0",
            "CET-1CEST,M3.5.0",
            "CET-1CEST,M3.5.0,",
            "CET-1CEST,M3.5,M10.5.0",
            "CET-1CEST,M3.5.0/168,M10.5.0",
            "CET-1CEST,M3.5.0/1:60,M10.5.0",
            "CET-1,M3.5.0,M10.5.0",
            "CET-1:60",
        ] {
            assert!(parse(rule).is_err(), "{rule:?} should be rejected");
        }
    }

    #[test]
    fn last_week_never_runs_into_the_next_month() {
        // Last Sunday of February 2024 (leap) and 2023.
        let t = Transition {
            month: 2,
            week: 5,
            weekday: 0,
            time_secs: 0,
        };
        assert_eq!(
            t.wall_secs(2024),
            days_from_civil(2024, 2, 25) * SECS_PER_DAY
        );
        assert_eq!(
            t.wall_secs(2023),
            days_from_civil(2023, 2, 26) * SECS_PER_DAY
        );
        let dec = Transition {
            month: 12,
            week: 5,
            weekday: 0,
            time_secs: 0,
        };
        assert_eq!(
            dec.wall_secs(2024),
            days_from_civil(2024, 12, 29) * SECS_PER_DAY
        );
    }
}
