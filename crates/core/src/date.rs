// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The civil date and local-to-UTC conversion by the target day's rule.
//!
//! A date the user meant is kept as a local [`CivilDate`] and an optional [`Clock`]; [`to_utc`]
//! turns it into an instant once, with the offset the zone has **on that day**, not today's.
//! A local time inside a spring-forward gap does not exist and moves forward by the gap; one
//! inside a fall-back overlap exists twice and takes the earlier instant.

use std::fmt;

use crate::time::{days_in_month, LocalTime, UnixSecs, Weekday};
use crate::tz::{civil_from_days, days_from_civil, weekday_of_days, OffsetCache, TzRule};

const SECS_PER_DAY: i64 = 86_400;
/// Day count of 9999-12-31, the last date [`LocalTime`] can hold.
const LAST_DAYS: i64 = days_from_civil(LocalTime::MAX_YEAR as i64, 12, 31);

/// A calendar date in the user's zone, 1970-01-01 … 9999-12-31. The derived order is chronological.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    year: u16,
    month: u8,
    day: u8,
}

impl CivilDate {
    /// `None` unless the date exists and lies in 1970 … 9999.
    pub const fn new(year: u16, month: u8, day: u8) -> Option<CivilDate> {
        if year < LocalTime::MIN_YEAR || year > LocalTime::MAX_YEAR {
            return None;
        }
        let Some(last_day) = days_in_month(year, month) else {
            return None;
        };
        if day < 1 || day > last_day {
            return None;
        }
        Some(CivilDate { year, month, day })
    }

    /// The date `days` after 1970-01-01; `None` outside the range of [`CivilDate::new`].
    pub const fn from_days(days: i64) -> Option<CivilDate> {
        if days < 0 || days > LAST_DAYS {
            return None;
        }
        let (year, month, day) = civil_from_days(days);
        Some(CivilDate {
            year: year as u16,
            month,
            day,
        })
    }

    pub const fn year(self) -> u16 {
        self.year
    }

    pub const fn month(self) -> u8 {
        self.month
    }

    pub const fn day(self) -> u8 {
        self.day
    }

    /// Days since 1970-01-01.
    pub const fn days(self) -> i64 {
        days_from_civil(self.year as i64, self.month, self.day)
    }

    pub const fn weekday(self) -> Weekday {
        Weekday::from_sunday_index(weekday_of_days(self.days()))
    }

    /// `n` days later (earlier when negative); `None` outside the range of [`CivilDate::new`].
    pub const fn add_days(self, n: i64) -> Option<CivilDate> {
        match self.days().checked_add(n) {
            Some(days) => CivilDate::from_days(days),
            None => None,
        }
    }

    /// The last day of this date's month (the 30th, 28th or 29th for a rule that says the 31st).
    pub const fn last_of_month(self) -> CivilDate {
        match days_in_month(self.year, self.month) {
            Some(day) => CivilDate { day, ..self },
            None => self,
        }
    }

    /// Exactly `YYYY-MM-DD` with a date that exists; anything else is `None`.
    pub fn parse(text: &str) -> Option<CivilDate> {
        let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = text.as_bytes() else {
            return None;
        };
        let year = u16::from(two_digits(y0, y1)?) * 100 + u16::from(two_digits(y2, y3)?);
        CivilDate::new(year, two_digits(m0, m1)?, two_digits(d0, d1)?)
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// A time of day on a local wall clock, 00:00 … 23:59.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Clock {
    hour: u8,
    minute: u8,
}

impl Clock {
    pub const fn new(hour: u8, minute: u8) -> Option<Clock> {
        if hour > 23 || minute > 59 {
            return None;
        }
        Some(Clock { hour, minute })
    }

    pub const fn hour(self) -> u8 {
        self.hour
    }

    pub const fn minute(self) -> u8 {
        self.minute
    }

    pub const fn secs_of_day(self) -> i64 {
        self.hour as i64 * 3600 + self.minute as i64 * 60
    }

    /// Exactly `HH:MM`, 00:00 … 23:59; anything else (`24:00`, `9:05`) is `None`.
    pub fn parse(text: &str) -> Option<Clock> {
        let [h0, h1, b':', m0, m1] = text.as_bytes() else {
            return None;
        };
        Clock::new(two_digits(h0, h1)?, two_digits(m0, m1)?)
    }
}

impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

fn two_digits(tens: &u8, ones: &u8) -> Option<u8> {
    let digit = |c: &u8| c.checked_sub(b'0').filter(|d| *d <= 9);
    Some(digit(tens)? * 10 + digit(ones)?)
}

/// A local date with its time of day to the minute: what a recording's request carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDateTime {
    pub date: CivilDate,
    pub clock: Clock,
}

impl LocalDateTime {
    pub fn from_local(t: LocalTime) -> Option<LocalDateTime> {
        Some(LocalDateTime {
            date: CivilDate::new(t.year(), t.month(), t.day())?,
            clock: Clock::new(t.hour(), t.minute())?,
        })
    }

    pub const fn weekday(self) -> Weekday {
        self.date.weekday()
    }
}

/// The instant of a local `date` and `clock` in the zone `rule`, by the rule of **that day**.
/// A date without a time is the start of the day (00:00 local).
///
/// A time inside a spring-forward gap is moved forward by the gap (02:30 where the clock jumps from
/// 02:00 to 03:00 becomes 03:30); inside a fall-back overlap it is the earlier of the two instants.
pub fn to_utc(date: CivilDate, clock: Option<Clock>, rule: &TzRule) -> UnixSecs {
    to_utc_in(date, clock, &mut OffsetCache::new(rule))
}

/// [`to_utc`] for many dates of one zone: `zone` keeps the transitions of the year it saw last.
pub fn to_utc_in(date: CivilDate, clock: Option<Clock>, zone: &mut OffsetCache<'_>) -> UnixSecs {
    let wall = date.days() * SECS_PER_DAY + clock.map_or(0, Clock::secs_of_day);
    if let Some(east) = zone.steady_east(wall) {
        return UnixSecs::new(wall - east);
    }
    // A transition is months from the next one, so a day either side of the wall time gives the
    // offsets in force just before and just after the one that may be near it.
    let mut east_at = |t: i64| i64::from(zone.offset_at(UnixSecs::new(t)).east_secs);
    let before = east_at(wall - SECS_PER_DAY);
    let after = east_at(wall + SECS_PER_DAY);
    let mut holds = |east: i64| east_at(wall - east) == east;
    let instant = match (holds(before), holds(after)) {
        (true, true) => (wall - before).min(wall - after),
        (false, true) => wall - after,
        _ => wall - before,
    };
    UnixSecs::new(instant)
}

/// The local date and time of day (to the minute) at the instant `t`; `None` outside 1970 … 9999 local.
pub fn local_date_time(t: UnixSecs, rule: &TzRule) -> Option<LocalDateTime> {
    rule.local_from_utc(t).and_then(LocalDateTime::from_local)
}

/// The local date at the instant `t`; `None` outside 1970 … 9999 local.
pub fn local_date(t: UnixSecs, rule: &TzRule) -> Option<CivilDate> {
    local_date_time(t, rule).map(|l| l.date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tz::{self, unix_from_civil};

    fn d(year: u16, month: u8, day: u8) -> CivilDate {
        CivilDate::new(year, month, day).unwrap()
    }

    fn c(hour: u8, minute: u8) -> Clock {
        Clock::new(hour, minute).unwrap()
    }

    fn utc(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> UnixSecs {
        unix_from_civil(&LocalTime::new(year, month, day, hour, minute, 0).unwrap())
    }

    fn zone(name: &str) -> TzRule {
        tz::parse(crate::tzdb::rule_text(name).unwrap()).unwrap()
    }

    fn at(date: CivilDate, hour: u8, minute: u8, rule: &TzRule) -> UnixSecs {
        to_utc(date, Some(c(hour, minute)), rule)
    }

    fn lord_howe() -> TzRule {
        tz::parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap()
    }

    #[test]
    fn day_counts_and_weekdays_are_known() {
        assert_eq!(CivilDate::from_days(0), Some(d(1970, 1, 1)));
        assert_eq!(d(1970, 1, 1).days(), 0);
        assert_eq!(d(2024, 2, 29).days(), 19_782);
        assert_eq!(d(1970, 1, 1).weekday(), Weekday::Thu);
        assert_eq!(d(2024, 2, 29).weekday(), Weekday::Thu);
        assert_eq!(d(2026, 10, 22).weekday(), Weekday::Thu);
        assert_eq!(d(2026, 10, 23).weekday(), Weekday::Fri);
        assert_eq!(d(2026, 10, 24).weekday(), Weekday::Sat);
        assert_eq!(d(2026, 10, 25).weekday(), Weekday::Sun);
        assert_eq!(d(2026, 10, 26).weekday(), Weekday::Mon);
    }

    #[test]
    fn day_counts_round_trip_and_the_range_ends_are_closed() {
        for days in 0..=47_482 {
            let date = CivilDate::from_days(days).unwrap();
            assert_eq!(date.days(), days, "{date}");
        }
        let last = d(9999, 12, 31);
        assert_eq!(CivilDate::from_days(last.days()), Some(last));
        assert_eq!(CivilDate::from_days(last.days() + 1), None);
        assert_eq!(CivilDate::from_days(-1), None);
        assert_eq!(CivilDate::new(1969, 12, 31), None);
        assert_eq!(CivilDate::new(10_000, 1, 1), None);
    }

    #[test]
    fn dates_that_do_not_exist_cannot_be_built() {
        for (y, m, day) in [
            (2026, 2, 29),
            (2026, 2, 30),
            (2026, 4, 31),
            (2026, 0, 10),
            (2026, 13, 10),
            (2026, 10, 0),
            (2026, 10, 32),
            (2100, 2, 29),
        ] {
            assert_eq!(CivilDate::new(y, m, day), None, "{y}-{m}-{day}");
        }
        assert!(CivilDate::new(2024, 2, 29).is_some());
        assert!(CivilDate::new(2000, 2, 29).is_some());
    }

    #[test]
    fn add_days_crosses_months_years_and_leap_days() {
        assert_eq!(d(2026, 12, 31).add_days(1), Some(d(2027, 1, 1)));
        assert_eq!(d(2024, 2, 28).add_days(1), Some(d(2024, 2, 29)));
        assert_eq!(d(2023, 2, 28).add_days(1), Some(d(2023, 3, 1)));
        assert_eq!(d(2026, 3, 1).add_days(-1), Some(d(2026, 2, 28)));
        assert_eq!(d(2026, 10, 24).add_days(0), Some(d(2026, 10, 24)));
        assert_eq!(d(2026, 10, 24).add_days(365), Some(d(2027, 10, 24)));
        assert_eq!(d(2026, 10, 24).add_days(-7), Some(d(2026, 10, 17)));
        assert_eq!(d(1970, 1, 1).add_days(-1), None);
        assert_eq!(d(9999, 12, 31).add_days(1), None);
        assert_eq!(d(2026, 10, 24).add_days(i64::MAX), None);
        assert_eq!(d(2026, 10, 24).add_days(i64::MIN), None);
    }

    #[test]
    fn the_last_of_a_month_follows_the_leap_rule() {
        assert_eq!(d(2024, 2, 10).last_of_month(), d(2024, 2, 29));
        assert_eq!(d(2023, 2, 10).last_of_month(), d(2023, 2, 28));
        assert_eq!(d(2100, 2, 1).last_of_month(), d(2100, 2, 28));
        assert_eq!(d(2000, 2, 1).last_of_month(), d(2000, 2, 29));
        assert_eq!(d(2026, 4, 1).last_of_month(), d(2026, 4, 30));
        assert_eq!(d(2026, 12, 5).last_of_month(), d(2026, 12, 31));
        assert_eq!(d(2026, 10, 31).last_of_month(), d(2026, 10, 31));
    }

    #[test]
    fn dates_are_ordered_chronologically() {
        assert!(d(2026, 10, 24) < d(2026, 10, 25));
        assert!(d(2026, 12, 31) < d(2027, 1, 1));
        assert!(d(2026, 2, 28) < d(2026, 3, 1));
    }

    #[test]
    fn a_date_parses_and_prints_as_iso() {
        assert_eq!(CivilDate::parse("2026-10-22"), Some(d(2026, 10, 22)));
        assert_eq!(CivilDate::parse("1970-01-01"), Some(d(1970, 1, 1)));
        assert_eq!(CivilDate::parse("2024-02-29"), Some(d(2024, 2, 29)));
        assert_eq!(d(2026, 10, 22).to_string(), "2026-10-22");
        assert_eq!(d(1970, 1, 5).to_string(), "1970-01-05");
        for date in [
            d(1970, 1, 1),
            d(2024, 2, 29),
            d(2026, 12, 31),
            d(9999, 1, 9),
        ] {
            assert_eq!(CivilDate::parse(&date.to_string()), Some(date));
        }
    }

    #[test]
    fn a_date_that_does_not_exist_or_is_not_iso_is_rejected() {
        for text in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-10-00",
            "2026-10-32",
            "2026-2-3",
            "2026-10-2",
            "20261022",
            "2026/10/22",
            " 2026-10-22",
            "2026-10-22 ",
            "2026-10-22T09:00",
            "+026-10-22",
            "2026-1a-22",
            "１０２６-10-22",
            "1969-12-31",
            "0000-01-01",
            "",
        ] {
            assert_eq!(CivilDate::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_clock_parses_and_prints_as_hh_mm() {
        assert_eq!(Clock::parse("00:00"), Some(c(0, 0)));
        assert_eq!(Clock::parse("09:05"), Some(c(9, 5)));
        assert_eq!(Clock::parse("23:59"), Some(c(23, 59)));
        assert_eq!(c(9, 5).to_string(), "09:05");
        assert_eq!(c(23, 59).secs_of_day(), 86_340);
        assert_eq!(Clock::new(24, 0), None);
        assert_eq!(Clock::new(12, 60), None);
        for text in [
            "24:00", "12:60", "9:05", "09:5", "0905", "09-05", "09:05:00", "ab:cd", " 9:05", "",
        ] {
            assert_eq!(Clock::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn each_day_uses_its_own_offset() {
        let berlin = zone("Europe/Berlin");
        assert_eq!(at(d(2026, 1, 15), 9, 0, &berlin), utc(2026, 1, 15, 8, 0));
        assert_eq!(at(d(2026, 7, 15), 9, 0, &berlin), utc(2026, 7, 15, 7, 0));
        assert_eq!(at(d(2026, 7, 15), 0, 0, &berlin), utc(2026, 7, 14, 22, 0));
        assert_eq!(
            at(d(2026, 7, 15), 23, 59, &berlin),
            utc(2026, 7, 15, 21, 59)
        );
        let tokyo = zone("Asia/Tokyo");
        assert_eq!(at(d(2026, 6, 1), 9, 0, &tokyo), utc(2026, 6, 1, 0, 0));
        assert_eq!(at(d(1970, 1, 1), 0, 0, &tokyo), UnixSecs::new(-9 * 3600));
        assert_eq!(at(d(2026, 6, 1), 12, 0, &tz::UTC), utc(2026, 6, 1, 12, 0));
    }

    #[test]
    fn tomorrow_at_nine_is_winter_time_on_the_target_day() {
        let berlin = zone("Europe/Berlin");
        let recorded = d(2026, 10, 24);
        assert_eq!(recorded.weekday(), Weekday::Sat);
        let target = recorded.add_days(1).unwrap();
        assert_eq!(target, d(2026, 10, 25));
        let instant = at(target, 9, 0, &berlin);
        assert_eq!(instant, utc(2026, 10, 25, 8, 0));
        // The control: with the recording day's summer offset the answer would be an hour early.
        assert_ne!(instant, utc(2026, 10, 25, 7, 0));
        assert_eq!(
            berlin.local_from_utc(instant),
            LocalTime::new(2026, 10, 25, 9, 0, 0)
        );
    }

    #[test]
    fn a_date_without_a_time_is_the_start_of_the_local_day() {
        let berlin = zone("Europe/Berlin");
        assert_eq!(
            to_utc(d(2026, 10, 25), None, &berlin),
            utc(2026, 10, 24, 22, 0)
        );
        assert_eq!(
            to_utc(d(2026, 3, 29), None, &berlin),
            utc(2026, 3, 28, 23, 0)
        );
        assert_eq!(
            to_utc(d(2026, 3, 29), None, &berlin),
            at(d(2026, 3, 29), 0, 0, &berlin)
        );
    }

    #[test]
    fn a_time_in_a_spring_forward_gap_moves_forward_by_the_gap() {
        let berlin = zone("Europe/Berlin");
        let day = d(2026, 3, 29);
        assert_eq!(at(day, 1, 59, &berlin), utc(2026, 3, 29, 0, 59));
        assert_eq!(at(day, 2, 0, &berlin), utc(2026, 3, 29, 1, 0));
        assert_eq!(at(day, 2, 30, &berlin), utc(2026, 3, 29, 1, 30));
        assert_eq!(at(day, 2, 59, &berlin), utc(2026, 3, 29, 1, 59));
        assert_eq!(at(day, 3, 0, &berlin), utc(2026, 3, 29, 1, 0));
        assert_eq!(at(day, 4, 0, &berlin), utc(2026, 3, 29, 2, 0));
        assert_eq!(
            berlin.local_from_utc(at(day, 2, 30, &berlin)),
            LocalTime::new(2026, 3, 29, 3, 30, 0)
        );
    }

    #[test]
    fn a_time_in_a_fall_back_overlap_is_the_earlier_instant() {
        let berlin = zone("Europe/Berlin");
        let day = d(2026, 10, 25);
        assert_eq!(at(day, 1, 59, &berlin), utc(2026, 10, 24, 23, 59));
        assert_eq!(at(day, 2, 0, &berlin), utc(2026, 10, 25, 0, 0));
        assert_eq!(at(day, 2, 30, &berlin), utc(2026, 10, 25, 0, 30));
        assert_eq!(at(day, 2, 59, &berlin), utc(2026, 10, 25, 0, 59));
        assert_eq!(at(day, 3, 0, &berlin), utc(2026, 10, 25, 2, 0));
        assert!(berlin.offset_at(at(day, 2, 30, &berlin)).is_dst);
        let later = utc(2026, 10, 25, 1, 30);
        assert_eq!(
            berlin.local_from_utc(later),
            LocalTime::new(2026, 10, 25, 2, 30, 0),
            "the same wall time exists an hour later too"
        );
    }

    #[test]
    fn gaps_and_overlaps_hold_west_of_greenwich_and_in_the_south() {
        let new_york = zone("America/New_York");
        assert_eq!(
            at(d(2026, 3, 8), 2, 30, &new_york),
            utc(2026, 3, 8, 7, 30),
            "03:30 EDT"
        );
        assert_eq!(
            at(d(2026, 11, 1), 1, 30, &new_york),
            utc(2026, 11, 1, 5, 30),
            "the EDT 01:30"
        );
        assert_eq!(
            at(d(2026, 11, 1), 2, 30, &new_york),
            utc(2026, 11, 1, 7, 30)
        );
        let sydney = zone("Australia/Sydney");
        assert_eq!(
            at(d(2026, 10, 4), 2, 30, &sydney),
            utc(2026, 10, 3, 16, 30),
            "03:30 AEDT"
        );
        assert_eq!(
            at(d(2026, 4, 5), 2, 30, &sydney),
            utc(2026, 4, 4, 15, 30),
            "the AEDT 02:30"
        );
        assert_eq!(at(d(2026, 4, 5), 3, 30, &sydney), utc(2026, 4, 4, 17, 30));
    }

    #[test]
    fn a_half_hour_gap_and_overlap_move_by_half_an_hour() {
        let zone = lord_howe();
        assert_eq!(
            at(d(2026, 10, 4), 2, 10, &zone),
            utc(2026, 10, 3, 15, 40),
            "02:40 local, +11"
        );
        assert_eq!(
            zone.local_from_utc(at(d(2026, 10, 4), 2, 10, &zone)),
            LocalTime::new(2026, 10, 4, 2, 40, 0)
        );
        assert_eq!(
            at(d(2026, 4, 5), 1, 45, &zone),
            utc(2026, 4, 4, 14, 45),
            "the +11 side of 01:45"
        );
    }

    #[test]
    fn every_local_minute_around_a_change_maps_back_to_itself_except_the_gap() {
        let berlin = zone("Europe/Berlin");
        let mut moved = 0;
        for (month, first) in [(3, 28), (10, 24)] {
            for day in first..first + 3 {
                for minute_of_day in 0..1440u16 {
                    let clock = c((minute_of_day / 60) as u8, (minute_of_day % 60) as u8);
                    let date = d(2026, month, day);
                    let local = berlin.local_from_utc(to_utc(date, Some(clock), &berlin));
                    let wanted = LocalTime::new(2026, month, day, clock.hour(), clock.minute(), 0);
                    if local != wanted {
                        moved += 1;
                        assert_eq!((month, day, clock.hour()), (3, 29, 2), "{date} {clock}");
                        let lt = local.unwrap();
                        assert_eq!((lt.hour(), lt.minute()), (clock.hour() + 1, clock.minute()));
                    }
                }
            }
        }
        assert_eq!(moved, 60, "exactly the skipped hour");
    }

    #[test]
    fn every_half_hour_of_a_year_maps_back_to_itself_but_the_two_slots_of_the_gap() {
        for zone_name in ["Europe/Berlin", "America/New_York", "Australia/Sydney"] {
            let rule = zone(zone_name);
            let mut moved = 0;
            for days in d(2026, 1, 1).days()..d(2027, 1, 1).days() {
                let date = CivilDate::from_days(days).unwrap();
                for half_hours in 0..48u8 {
                    let clock = c(half_hours / 2, half_hours % 2 * 30);
                    let instant = to_utc(date, Some(clock), &rule);
                    let local = rule.local_from_utc(instant).unwrap();
                    let wanted = LocalTime::new(
                        date.year(),
                        date.month(),
                        date.day(),
                        clock.hour(),
                        clock.minute(),
                        0,
                    )
                    .unwrap();
                    if local != wanted {
                        moved += 1;
                        let skipped =
                            unix_from_civil(&local).get() - unix_from_civil(&wanted).get();
                        assert_eq!(skipped, 3600, "{zone_name} {date} {clock}");
                    }
                }
            }
            assert_eq!(moved, 2, "{zone_name}: 02:00 and 02:30 of the one gap day");
        }
    }

    #[test]
    fn the_recording_time_decides_not_the_organising_time() {
        let berlin = zone("Europe/Berlin");
        let organised = utc(2026, 10, 24, 10, 0);
        let today = local_date(organised, &berlin).unwrap();
        assert_eq!(today.weekday(), Weekday::Sat);

        // Thursday 23:50: "tomorrow at three" is Friday 15:00, not the Sunday after "today".
        let thursday = at(d(2026, 10, 22), 23, 50, &berlin);
        let recorded = local_date_time(thursday, &berlin).unwrap();
        assert_eq!(
            (recorded.date, recorded.clock),
            (d(2026, 10, 22), c(23, 50))
        );
        assert_eq!(recorded.weekday(), Weekday::Thu);
        let due = recorded.date.add_days(1).unwrap();
        assert_eq!((due, due.weekday()), (d(2026, 10, 23), Weekday::Fri));
        assert_eq!(at(due, 15, 0, &berlin), utc(2026, 10, 23, 13, 0));
        assert_ne!(due, today.add_days(1).unwrap());

        // Friday 00:10 is still Thursday in UTC: the local date, not the UTC date, is the base.
        let friday = at(d(2026, 10, 23), 0, 10, &berlin);
        assert_eq!(friday, utc(2026, 10, 22, 22, 10));
        let recorded = local_date_time(friday, &berlin).unwrap();
        assert_eq!(
            (recorded.date, recorded.weekday()),
            (d(2026, 10, 23), Weekday::Fri)
        );
        let due = recorded.date.add_days(1).unwrap();
        assert_eq!((due, due.weekday()), (d(2026, 10, 24), Weekday::Sat));
        assert_eq!(at(due, 15, 0, &berlin), utc(2026, 10, 24, 13, 0));
    }

    #[test]
    fn the_local_date_follows_the_zone_and_stays_in_range() {
        let berlin = zone("Europe/Berlin");
        assert_eq!(
            local_date(utc(2026, 10, 24, 22, 30), &berlin),
            Some(d(2026, 10, 25)),
            "00:30 CEST is already Sunday"
        );
        assert_eq!(
            local_date(utc(2026, 10, 24, 21, 30), &berlin),
            Some(d(2026, 10, 24))
        );
        let recorded = local_date_time(utc(2026, 10, 24, 21, 30), &berlin).unwrap();
        assert_eq!(
            (recorded.clock, recorded.weekday()),
            (c(23, 30), Weekday::Sat)
        );
        assert_eq!(local_date(UnixSecs::new(0), &berlin), Some(d(1970, 1, 1)));
        assert_eq!(local_date(UnixSecs::new(0), &tz::UTC), Some(d(1970, 1, 1)));
        assert_eq!(
            local_date(UnixSecs::new(0), &zone("America/New_York")),
            None
        );
        assert_eq!(local_date(UnixSecs::new(-1), &tz::UTC), None);
    }
}
