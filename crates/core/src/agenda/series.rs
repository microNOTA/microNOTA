// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Repeat rules and the dates of a series.
//!
//! A series is expanded to local calendar dates; the time of day stays a wall-clock [`Clock`], so
//! converting each date with [`crate::date::to_utc`] keeps the local time across a daylight-saving
//! change. A series that is too long or reaches too far is never cut: [`expand`]
//! reports it as a [`Cap`] and the caller asks the user.
//!
//! A rule is `Rule::{Days, Weeks{n, weekdays}, MonthDay}`; `expand(rule, first, until) ->
//! Result<Vec<CivilDate>, Cap>` gives the dates.

use crate::date::CivilDate;
use crate::params::{P_REPEAT_HORIZON_YEARS, P_REPEAT_MAX};
use crate::time::{days_in_month, Weekday};

/// A set of weekdays, one bit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct WeekdaySet(u8);

impl WeekdaySet {
    pub const EMPTY: WeekdaySet = WeekdaySet(0);

    pub fn of(days: &[Weekday]) -> WeekdaySet {
        days.iter().fold(WeekdaySet::EMPTY, |set, d| set.with(*d))
    }

    pub const fn with(self, day: Weekday) -> WeekdaySet {
        WeekdaySet(self.0 | 1 << day.index())
    }

    pub const fn contains(self, day: Weekday) -> bool {
        self.0 & (1 << day.index()) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The seven bits, Monday first (the image stores them).
    pub(crate) const fn bits(self) -> u8 {
        self.0
    }

    /// `None` where a bit beyond the seven weekdays is set.
    pub(crate) const fn from_bits(bits: u8) -> Option<WeekdaySet> {
        if bits >> 7 == 0 {
            Some(WeekdaySet(bits))
        } else {
            None
        }
    }
}

/// How a task repeats: fixed intervals of days or weeks, given weekdays, or a day of
/// the month. An interval of 0 counts as 1; a month day outside 1…31 is clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Every `n` days from the first instance.
    Days(u16),
    /// Every `n` weeks (Monday-first weeks, counted from the week of the first instance) on the
    /// given weekdays; no weekday means the weekday of the first instance.
    Weeks { n: u16, weekdays: WeekdaySet },
    /// Every month on this day; a month without it uses its last day.
    MonthDay(u8),
}

/// A rule with the end date a form asked for: what a new series is made from, and what a changed
/// series becomes for its open instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesRule {
    pub rule: Rule,
    pub until: CivilDate,
}

/// The series cannot be created as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cap {
    /// How many instances the rule makes up to the end date or the horizon, whichever is first;
    /// counting stops at `P_REPEAT_MAX + 1`.
    pub count: usize,
    /// The end date that was asked for.
    pub end: CivilDate,
    /// More than `P_REPEAT_MAX` instances.
    pub too_many: bool,
    /// The end lies later than `P_REPEAT_HORIZON_YEARS` after the first instance.
    pub too_far: bool,
}

/// The latest end of a series that starts at `first` (`P_REPEAT_HORIZON_YEARS` later, February 29 falls
/// on the 28th); `None` only at the end of the calendar.
pub fn horizon(first: CivilDate) -> Option<CivilDate> {
    let year = first
        .year()
        .checked_add(u16::from(P_REPEAT_HORIZON_YEARS))?;
    let last = days_in_month(year, first.month())?;
    CivilDate::new(year, first.month(), first.day().min(last))
}

/// Every date of the series from `first` to `until`, both included, in order. An `until` before
/// `first` gives no dates. The first instance is `first` for `Days`; for `Weeks` and `MonthDay`
/// it is the first matching date on or after `first`.
pub fn expand(rule: Rule, first: CivilDate, until: CivilDate) -> Result<Vec<CivilDate>, Cap> {
    let limit = horizon(first);
    let too_far = limit.is_none_or(|limit| until > limit);
    let stop = limit.map_or(until, |limit| until.min(limit));
    let mut dates = Vec::new();
    let mut walk = Walk::new(rule, first);
    while let Some(date) = walk.next_date() {
        if date > stop || dates.len() > P_REPEAT_MAX {
            break;
        }
        dates.push(date);
    }
    let too_many = dates.len() > P_REPEAT_MAX;
    if too_many || too_far {
        return Err(Cap {
            count: dates.len(),
            end: until,
            too_many,
            too_far,
        });
    }
    Ok(dates)
}

/// The dates of a rule one after another, from `first`; ends at the end of the calendar.
struct Walk {
    rule: Rule,
    first: CivilDate,
    /// The next step: days, weeks or months since the start, and the weekday slot in a week.
    step: u32,
    slot: u8,
}

impl Walk {
    fn new(rule: Rule, first: CivilDate) -> Walk {
        Walk {
            rule,
            first,
            step: 0,
            slot: 0,
        }
    }

    fn next_date(&mut self) -> Option<CivilDate> {
        loop {
            let candidate = match self.rule {
                Rule::Days(n) => {
                    let at = i64::from(self.step) * i64::from(n.max(1));
                    self.step += 1;
                    self.first.add_days(at)?
                }
                Rule::Weeks { n, weekdays } => self.week_date(n.max(1), weekdays)?,
                Rule::MonthDay(day) => self.month_date(day.clamp(1, 31))?,
            };
            if candidate >= self.first {
                return Some(candidate);
            }
        }
    }

    fn week_date(&mut self, n: u16, weekdays: WeekdaySet) -> Option<CivilDate> {
        let weekdays = if weekdays.is_empty() {
            WeekdaySet::EMPTY.with(self.first.weekday())
        } else {
            weekdays
        };
        loop {
            let slot = Weekday::ALL[usize::from(self.slot)];
            let week = i64::from(self.step) * i64::from(n);
            self.slot += 1;
            if self.slot == 7 {
                self.slot = 0;
                self.step += 1;
            }
            if weekdays.contains(slot) {
                let monday = self
                    .first
                    .add_days(-(self.first.weekday().index() as i64))?;
                return monday.add_days(week * 7 + slot.index() as i64);
            }
        }
    }

    fn month_date(&mut self, day: u8) -> Option<CivilDate> {
        let months =
            u32::from(self.first.year()) * 12 + u32::from(self.first.month()) - 1 + self.step;
        self.step += 1;
        let year = u16::try_from(months / 12).ok()?;
        let month = (months % 12) as u8 + 1;
        let this = CivilDate::new(year, month, 1)?.last_of_month();
        CivilDate::new(year, month, day.min(this.day()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::{local_date_time, to_utc, Clock};
    use crate::tz::{self, TzRule};

    fn d(year: u16, month: u8, day: u8) -> CivilDate {
        CivilDate::new(year, month, day).unwrap()
    }

    fn weeks(n: u16, days: &[Weekday]) -> Rule {
        Rule::Weeks {
            n,
            weekdays: WeekdaySet::of(days),
        }
    }

    fn berlin() -> TzRule {
        tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
    }

    #[test]
    fn every_monday_until_christmas_ends_on_the_21st_of_december() {
        let dates = expand(weeks(1, &[Weekday::Mon]), d(2026, 10, 26), d(2026, 12, 25)).unwrap();
        assert_eq!(dates.len(), 9);
        assert_eq!(dates.first(), Some(&d(2026, 10, 26)));
        assert_eq!(dates.last(), Some(&d(2026, 12, 21)));
        assert!(dates.iter().all(|date| date.weekday() == Weekday::Mon));
        assert!(dates.windows(2).all(|w| w[1].days() - w[0].days() == 7));
    }

    #[test]
    fn a_first_date_off_the_weekday_starts_at_the_next_one() {
        let dates = expand(weeks(1, &[Weekday::Mon]), d(2026, 10, 24), d(2026, 11, 10)).unwrap();
        assert_eq!(dates, vec![d(2026, 10, 26), d(2026, 11, 2), d(2026, 11, 9)]);
    }

    #[test]
    fn no_weekday_means_the_weekday_of_the_first_date() {
        let dates = expand(weeks(1, &[]), d(2026, 10, 22), d(2026, 11, 12)).unwrap();
        assert_eq!(
            dates,
            vec![
                d(2026, 10, 22),
                d(2026, 10, 29),
                d(2026, 11, 5),
                d(2026, 11, 12)
            ]
        );
    }

    #[test]
    fn every_two_weeks_on_two_weekdays_skips_the_week_between() {
        let rule = weeks(2, &[Weekday::Tue, Weekday::Fri]);
        let dates = expand(rule, d(2026, 10, 27), d(2026, 11, 30)).unwrap();
        assert_eq!(
            dates,
            vec![
                d(2026, 10, 27),
                d(2026, 10, 30),
                d(2026, 11, 10),
                d(2026, 11, 13),
                d(2026, 11, 24),
                d(2026, 11, 27)
            ]
        );
    }

    #[test]
    fn a_week_with_the_first_date_late_in_it_keeps_the_earlier_weekdays_out() {
        let rule = weeks(1, &[Weekday::Mon, Weekday::Wed, Weekday::Sun]);
        let dates = expand(rule, d(2026, 10, 22), d(2026, 10, 29)).unwrap();
        assert_eq!(
            dates,
            vec![d(2026, 10, 25), d(2026, 10, 26), d(2026, 10, 28)]
        );
    }

    #[test]
    fn days_step_from_the_first_date() {
        let dates = expand(Rule::Days(3), d(2026, 10, 30), d(2026, 11, 12)).unwrap();
        assert_eq!(
            dates,
            vec![
                d(2026, 10, 30),
                d(2026, 11, 2),
                d(2026, 11, 5),
                d(2026, 11, 8),
                d(2026, 11, 11)
            ]
        );
        assert_eq!(
            expand(Rule::Days(1), d(2026, 2, 27), d(2026, 3, 2))
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            expand(Rule::Days(1), d(2028, 2, 28), d(2028, 3, 1)).unwrap(),
            vec![d(2028, 2, 28), d(2028, 2, 29), d(2028, 3, 1)]
        );
    }

    #[test]
    fn an_interval_of_zero_counts_as_one() {
        assert_eq!(
            expand(Rule::Days(0), d(2026, 10, 22), d(2026, 10, 24))
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            expand(weeks(0, &[Weekday::Thu]), d(2026, 10, 22), d(2026, 10, 29))
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn the_31st_falls_on_the_last_day_of_shorter_months() {
        let dates = expand(Rule::MonthDay(31), d(2026, 1, 31), d(2026, 6, 30)).unwrap();
        assert_eq!(
            dates,
            vec![
                d(2026, 1, 31),
                d(2026, 2, 28),
                d(2026, 3, 31),
                d(2026, 4, 30),
                d(2026, 5, 31),
                d(2026, 6, 30)
            ]
        );
    }

    #[test]
    fn the_29th_and_30th_follow_february_and_leap_years() {
        let leap = expand(Rule::MonthDay(29), d(2028, 1, 29), d(2028, 3, 29)).unwrap();
        assert_eq!(leap, vec![d(2028, 1, 29), d(2028, 2, 29), d(2028, 3, 29)]);
        let plain = expand(Rule::MonthDay(30), d(2027, 1, 30), d(2027, 3, 30)).unwrap();
        assert_eq!(plain, vec![d(2027, 1, 30), d(2027, 2, 28), d(2027, 3, 30)]);
    }

    #[test]
    fn a_monthly_rule_starts_with_the_first_matching_day_on_or_after_the_first_date() {
        let dates = expand(Rule::MonthDay(1), d(2026, 10, 22), d(2027, 1, 31)).unwrap();
        assert_eq!(dates, vec![d(2026, 11, 1), d(2026, 12, 1), d(2027, 1, 1)]);
        let same = expand(Rule::MonthDay(22), d(2026, 10, 22), d(2026, 11, 30)).unwrap();
        assert_eq!(same, vec![d(2026, 10, 22), d(2026, 11, 22)]);
    }

    #[test]
    fn a_monthly_rule_crosses_the_year() {
        let dates = expand(Rule::MonthDay(15), d(2026, 11, 15), d(2027, 2, 15)).unwrap();
        assert_eq!(
            dates,
            vec![
                d(2026, 11, 15),
                d(2026, 12, 15),
                d(2027, 1, 15),
                d(2027, 2, 15)
            ]
        );
    }

    #[test]
    fn an_end_before_the_first_date_gives_no_instance() {
        assert_eq!(
            expand(Rule::Days(1), d(2026, 10, 22), d(2026, 10, 21)),
            Ok(vec![])
        );
        assert_eq!(
            expand(weeks(1, &[Weekday::Mon]), d(2026, 10, 22), d(2026, 10, 25)),
            Ok(vec![])
        );
    }

    #[test]
    fn the_end_date_itself_is_included() {
        let dates = expand(Rule::Days(7), d(2026, 10, 22), d(2026, 11, 5)).unwrap();
        assert_eq!(dates.last(), Some(&d(2026, 11, 5)));
    }

    #[test]
    fn an_end_in_2030_is_a_cap_that_names_the_horizon() {
        let cap = expand(weeks(1, &[Weekday::Mon]), d(2026, 10, 26), d(2030, 12, 31)).unwrap_err();
        assert!(cap.too_far);
        assert!(cap.too_many, "105 Mondays fit in two years: {cap:?}");
        assert_eq!(cap.end, d(2030, 12, 31));
        let cap = expand(Rule::MonthDay(1), d(2026, 11, 1), d(2030, 12, 31)).unwrap_err();
        assert!(cap.too_far && !cap.too_many, "{cap:?}");
        assert_eq!(cap.count, 25);
    }

    #[test]
    fn exactly_two_years_is_allowed_and_one_day_more_is_not() {
        let first = d(2026, 10, 22);
        let last = d(2028, 10, 22);
        assert_eq!(horizon(first), Some(last));
        assert!(expand(Rule::MonthDay(22), first, last).is_ok());
        let cap = expand(Rule::MonthDay(22), first, d(2028, 10, 23)).unwrap_err();
        assert!(cap.too_far && !cap.too_many);
        assert_eq!(cap.count, 25);
    }

    #[test]
    fn the_horizon_of_a_leap_day_is_the_28th() {
        assert_eq!(horizon(d(2028, 2, 29)), Some(d(2030, 2, 28)));
        assert_eq!(horizon(d(2026, 2, 28)), Some(d(2028, 2, 28)));
        assert_eq!(horizon(d(9999, 1, 1)), None);
    }

    #[test]
    fn more_than_a_hundred_instances_is_a_cap_even_inside_the_horizon() {
        let first = d(2026, 10, 22);
        let hundred = expand(Rule::Days(1), first, first.add_days(99).unwrap()).unwrap();
        assert_eq!(hundred.len(), 100);
        let cap = expand(Rule::Days(1), first, first.add_days(100).unwrap()).unwrap_err();
        assert!(cap.too_many && !cap.too_far);
        assert_eq!(cap.count, 101);
    }

    #[test]
    fn a_huge_range_is_reported_without_building_it() {
        let cap = expand(Rule::Days(1), d(2026, 10, 22), d(9999, 12, 31)).unwrap_err();
        assert!(cap.too_many && cap.too_far);
        assert_eq!(cap.count, P_REPEAT_MAX + 1);
        let cap = expand(Rule::MonthDay(31), d(9999, 12, 1), d(9999, 12, 31)).unwrap_err();
        assert!(
            cap.too_far,
            "no horizon at the end of the calendar: {cap:?}"
        );
    }

    #[test]
    fn a_weekly_series_keeps_its_local_time_across_the_change_to_winter_time() {
        let rule = berlin();
        let nine = Clock::new(9, 0).unwrap();
        let dates = expand(weeks(1, &[Weekday::Sat]), d(2026, 10, 17), d(2026, 11, 7)).unwrap();
        assert_eq!(dates.len(), 4);
        let mut gaps = Vec::new();
        for pair in dates.windows(2) {
            let a = to_utc(pair[0], Some(nine), &rule);
            let b = to_utc(pair[1], Some(nine), &rule);
            gaps.push(b.get() - a.get());
        }
        assert_eq!(gaps, vec![7 * 86_400, 7 * 86_400 + 3_600, 7 * 86_400]);
        for date in dates {
            let instant = to_utc(date, Some(nine), &rule);
            let local = local_date_time(instant, &rule).unwrap();
            assert_eq!((local.date, local.clock), (date, nine), "{date}");
        }
    }

    #[test]
    fn a_daily_series_keeps_its_local_time_across_the_change_to_summer_time() {
        let rule = berlin();
        let eight = Clock::new(8, 0).unwrap();
        let dates = expand(Rule::Days(1), d(2026, 3, 27), d(2026, 4, 1)).unwrap();
        for date in dates {
            let local = local_date_time(to_utc(date, Some(eight), &rule), &rule).unwrap();
            assert_eq!(local.clock, eight, "{date}");
            assert_eq!(local.date, date);
        }
    }

    #[test]
    fn every_rule_gives_ordered_unique_dates_not_before_the_first() {
        let first = d(2026, 10, 22);
        let rules = [
            Rule::Days(1),
            Rule::Days(9),
            weeks(1, &[]),
            weeks(3, &[Weekday::Sun, Weekday::Mon]),
            weeks(
                1,
                &[
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                ],
            ),
            Rule::MonthDay(1),
            Rule::MonthDay(31),
        ];
        for rule in rules {
            let until = first.add_days(60).unwrap();
            let dates = expand(rule, first, until).unwrap_or_else(|_| vec![]);
            assert!(dates.windows(2).all(|w| w[0] < w[1]), "{rule:?}");
            assert!(
                dates.iter().all(|date| *date >= first && *date <= until),
                "{rule:?}"
            );
        }
    }
}
