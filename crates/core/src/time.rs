// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Time types: monotonic milliseconds, UTC seconds, calendar local time, clock state.

use crate::tz::{days_from_civil, weekday_of_days};

/// Milliseconds since boot (monotonic). Always passed in, never read by core code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Millis(u64);

impl Millis {
    pub const ZERO: Millis = Millis(0);

    pub const fn new(ms: u64) -> Millis {
        Millis(ms)
    }

    pub const fn from_secs(secs: u64) -> Millis {
        Millis(secs.saturating_mul(1000))
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub const fn saturating_add(self, other: Millis) -> Millis {
        Millis(self.0.saturating_add(other.0))
    }

    /// Time elapsed from `earlier` to `self`; zero if `earlier` is later.
    pub const fn saturating_since(self, earlier: Millis) -> Millis {
        Millis(self.0.saturating_sub(earlier.0))
    }
}

/// Seconds since 1970-01-01 00:00:00 UTC (`time_t`, 64-bit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixSecs(i64);

impl UnixSecs {
    pub const fn new(secs: i64) -> UnixSecs {
        UnixSecs(secs)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    /// The 32-bit word that RTC memory keeps (Xtensa has no 64-bit atomics): zero means no
    /// time; a time before 1970 reads as none and one after 2106 saturates.
    pub fn to_stamp(self) -> u32 {
        u32::try_from(self.0.max(0)).unwrap_or(u32::MAX)
    }

    /// The time a stamp stands for; zero is none (the RTC memory after a power-up).
    pub const fn from_stamp(stamp: u32) -> Option<UnixSecs> {
        if stamp == 0 {
            None
        } else {
            Some(UnixSecs(stamp as i64))
        }
    }
}

/// Whether the wall clock is trustworthy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockState {
    Set,
    NotSet,
}

impl ClockState {
    pub const fn is_set(self) -> bool {
        matches!(self, ClockState::Set)
    }
}

pub const fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in `month` (1..=12) of `year`, or `None` for an invalid month.
pub const fn days_in_month(year: u16, month: u8) -> Option<u8> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 if is_leap_year(year) => Some(29),
        2 => Some(28),
        _ => None,
    }
}

/// A calendar date and time of day in the user's local zone.
/// Fields are ordered so that the derived `Ord` is chronological.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl LocalTime {
    pub const MIN_YEAR: u16 = 1970;
    pub const MAX_YEAR: u16 = 9999;

    /// `None` unless the calendar date exists and the time of day is 00:00:00..=23:59:59.
    pub const fn new(
        year: u16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Option<LocalTime> {
        if year < Self::MIN_YEAR || year > Self::MAX_YEAR {
            return None;
        }
        let Some(last_day) = days_in_month(year, month) else {
            return None;
        };
        if day < 1 || day > last_day || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        Some(LocalTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        })
    }

    pub const fn year(&self) -> u16 {
        self.year
    }

    pub const fn month(&self) -> u8 {
        self.month
    }

    pub const fn day(&self) -> u8 {
        self.day
    }

    pub const fn hour(&self) -> u8 {
        self.hour
    }

    pub const fn minute(&self) -> u8 {
        self.minute
    }

    pub const fn second(&self) -> u8 {
        self.second
    }

    /// The day of the week of this date (`Thu`).
    pub const fn weekday(&self) -> Weekday {
        let days = days_from_civil(self.year as i64, self.month, self.day);
        Weekday::from_sunday_index(weekday_of_days(days))
    }
}

/// A day of the week, Monday first (the order of a calendar week).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ];

    /// From the calendar's `0 = Sunday … 6 = Saturday` numbering; other values wrap.
    pub const fn from_sunday_index(i: u8) -> Weekday {
        Self::ALL[((i % 7) + 6) as usize % 7]
    }

    /// `0` for Monday … `6` for Sunday.
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn next(self) -> Weekday {
        Self::ALL[(self.index() + 1) % 7]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_round_trips_and_zero_is_none() {
        let t = UnixSecs::new(1_793_000_000);
        assert_eq!(UnixSecs::from_stamp(t.to_stamp()), Some(t));
        assert_eq!(UnixSecs::from_stamp(0), None);
        assert_eq!(UnixSecs::new(0).to_stamp(), 0);
        assert_eq!(UnixSecs::new(-5).to_stamp(), 0, "before 1970 is none");
        assert_eq!(UnixSecs::new(i64::MAX).to_stamp(), u32::MAX);
        assert_eq!(
            UnixSecs::from_stamp(u32::MAX),
            Some(UnixSecs::new(i64::from(u32::MAX)))
        );
    }

    #[test]
    fn millis_arithmetic_saturates() {
        assert_eq!(Millis::from_secs(3).get(), 3000);
        assert_eq!(Millis::from_secs(u64::MAX), Millis::new(u64::MAX));
        assert_eq!(
            Millis::new(u64::MAX).saturating_add(Millis::new(1)),
            Millis::new(u64::MAX)
        );
        assert_eq!(
            Millis::new(500).saturating_since(Millis::new(200)),
            Millis::new(300)
        );
        assert_eq!(
            Millis::new(200).saturating_since(Millis::new(500)),
            Millis::ZERO
        );
    }

    #[test]
    fn millis_and_unix_secs_order_numerically() {
        assert!(Millis::new(1) < Millis::new(2));
        assert!(UnixSecs::new(-1) < UnixSecs::new(0));
        assert_eq!(UnixSecs::new(1_700_000_000).get(), 1_700_000_000);
    }

    #[test]
    fn weekdays_follow_the_calendar() {
        let date = |y, m, d| LocalTime::new(y, m, d, 0, 0, 0).expect("valid date");
        assert_eq!(date(2026, 10, 22).weekday(), Weekday::Thu);
        assert_eq!(date(1970, 1, 1).weekday(), Weekday::Thu);
        assert_eq!(date(2024, 2, 29).weekday(), Weekday::Thu);
        assert_eq!(date(2025, 10, 19).weekday(), Weekday::Sun);
        assert_eq!(date(2025, 10, 20).weekday(), Weekday::Mon);
        assert_eq!(Weekday::from_sunday_index(0), Weekday::Sun);
        assert_eq!(Weekday::from_sunday_index(1), Weekday::Mon);
        assert_eq!(Weekday::from_sunday_index(6), Weekday::Sat);
        assert_eq!(Weekday::from_sunday_index(8), Weekday::Mon);
        assert_eq!(Weekday::Sun.next(), Weekday::Mon);
        for (i, day) in Weekday::ALL.iter().enumerate() {
            assert_eq!(day.index(), i);
            assert_eq!(day.next(), Weekday::ALL[(i + 1) % 7]);
        }
    }

    #[test]
    fn clock_state_reports_set() {
        assert!(ClockState::Set.is_set());
        assert!(!ClockState::NotSet.is_set());
    }

    #[test]
    fn leap_years_follow_the_gregorian_rule() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(2100));
        assert!(!is_leap_year(2023));
    }

    #[test]
    fn days_in_month_covers_every_month() {
        let common = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        for (i, expected) in common.into_iter().enumerate() {
            assert_eq!(days_in_month(2023, i as u8 + 1), Some(expected));
        }
        assert_eq!(days_in_month(2024, 2), Some(29));
        assert_eq!(days_in_month(2024, 0), None);
        assert_eq!(days_in_month(2024, 13), None);
    }

    #[test]
    fn local_time_accepts_valid_and_edge_values() {
        let t = LocalTime::new(2024, 2, 29, 23, 59, 59);
        assert_eq!(
            t.map(|t| (t.year(), t.month(), t.day())),
            Some((2024, 2, 29))
        );
        assert_eq!(
            t.map(|t| (t.hour(), t.minute(), t.second())),
            Some((23, 59, 59))
        );
        assert!(LocalTime::new(1970, 1, 1, 0, 0, 0).is_some());
        assert!(LocalTime::new(9999, 12, 31, 0, 0, 0).is_some());
    }

    #[test]
    fn local_time_rejects_impossible_values() {
        assert!(LocalTime::new(2023, 2, 29, 0, 0, 0).is_none());
        assert!(LocalTime::new(2100, 2, 29, 0, 0, 0).is_none());
        assert!(LocalTime::new(2024, 4, 31, 0, 0, 0).is_none());
        assert!(LocalTime::new(2024, 0, 1, 0, 0, 0).is_none());
        assert!(LocalTime::new(2024, 1, 0, 0, 0, 0).is_none());
        assert!(LocalTime::new(2024, 1, 1, 24, 0, 0).is_none());
        assert!(LocalTime::new(2024, 1, 1, 0, 60, 0).is_none());
        assert!(LocalTime::new(2024, 1, 1, 0, 0, 60).is_none());
        assert!(LocalTime::new(1969, 12, 31, 0, 0, 0).is_none());
        assert!(LocalTime::new(10_000, 1, 1, 0, 0, 0).is_none());
    }

    #[test]
    fn local_time_orders_chronologically() {
        let a = LocalTime::new(2024, 12, 31, 23, 59, 59);
        let b = LocalTime::new(2025, 1, 1, 0, 0, 0);
        assert!(a < b);
    }
}
