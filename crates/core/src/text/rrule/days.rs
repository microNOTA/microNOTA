// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The dates one period of a rule holds (RFC 5545 §3.3.10's expand and limit table for the subset): a day, a week, a month or a year, counted from the period of `DTSTART` in steps of the
//! interval. A date is a day count since 1970-01-01; every function is total and a period past the year 9999 is `None`.

use super::parse::{ByDay, Freq, Rule};
use crate::time::days_in_month;
use crate::tz::{civil_from_days, days_from_civil};

/// The last day a date can have (9999-12-31).
pub(super) const LAST_DAY: i64 = days_from_civil(9999, 12, 31);

/// 0 = Monday … 6 = Sunday.
pub(super) const fn weekday(days: i64) -> u8 {
    (days + 3).rem_euclid(7) as u8
}

/// The rule laid on the date it starts at.
pub(super) struct Cursor<'r> {
    rule: &'r Rule,
    /// `DTSTART` as a day.
    start: i64,
    year: i64,
    month: u8,
    day: u8,
    /// The first day of `DTSTART`'s week.
    week: i64,
}

impl<'r> Cursor<'r> {
    pub fn new(rule: &'r Rule, start: i64) -> Cursor<'r> {
        let (year, month, day) = civil_from_days(start);
        let back = i64::from(weekday(start) + 7 - rule.wkst) % 7;
        Cursor {
            rule,
            start,
            year,
            month,
            day,
            week: start - back,
        }
    }

    fn month_index(&self) -> i64 {
        self.year * 12 + i64::from(self.month) - 1
    }

    /// The first day of period `k` (`None` past the last date).
    pub fn first_day(&self, k: i64) -> Option<i64> {
        let step = k.checked_mul(self.rule.interval)?;
        let first = match self.rule.freq {
            Freq::Daily => self.start.checked_add(step)?,
            Freq::Weekly => self.week.checked_add(step.checked_mul(7)?)?,
            Freq::Monthly => month_start(self.month_index().checked_add(step)?)?,
            Freq::Yearly => days_from_civil(self.year.checked_add(step)?, 1, 1),
        };
        (first <= LAST_DAY).then_some(first)
    }

    /// The period to start at when everything before the day `target` is of no interest: one period earlier than the one that holds it.
    pub fn period_of(&self, target: i64) -> i64 {
        let interval = self.rule.interval;
        let steps = match self.rule.freq {
            Freq::Daily => target - self.start,
            Freq::Weekly => (target - self.week).div_euclid(7),
            Freq::Monthly => {
                let (year, month, _) = civil_from_days(target);
                year * 12 + i64::from(month) - 1 - self.month_index()
            }
            Freq::Yearly => civil_from_days(target).0 - self.year,
        };
        (steps.div_euclid(interval) - 1).max(0)
    }

    /// The dates of period `k` in ascending order (`BYSETPOS` applied, dates before `DTSTART` left out) into `out`; `DTSTART` itself is in period 0 whether or not the rule gives it.
    pub fn period(&self, k: i64, out: &mut Vec<i64>) {
        out.clear();
        let Some(first) = self.first_day(k) else {
            return;
        };
        match self.rule.freq {
            Freq::Daily => self.daily(first, out),
            Freq::Weekly => self.weekly(first, out),
            Freq::Monthly => {
                let (year, month, _) = civil_from_days(first);
                self.monthly(year, month, out);
            }
            Freq::Yearly => self.yearly(civil_from_days(first).0, out),
        }
        crate::sorted::ordered(out);
        out.dedup();
        if let Some(pos) = self.rule.set_pos {
            let at = if pos > 0 {
                usize::try_from(pos - 1).ok()
            } else {
                out.len().checked_sub(usize::from(pos.unsigned_abs()))
            };
            let kept = at.and_then(|i| out.get(i).copied());
            out.clear();
            out.extend(kept);
        }
        out.retain(|d| *d >= self.start && *d <= LAST_DAY);
        if k == 0 && out.first() != Some(&self.start) {
            out.insert(0, self.start);
        }
    }

    fn month_ok(&self, month: u8) -> bool {
        self.rule.by_month.is_empty() || self.rule.by_month.contains(&month)
    }

    fn weekday_ok(&self, day: i64) -> bool {
        self.rule.by_day.is_empty() || self.rule.by_day.iter().any(|d| d.day == weekday(day))
    }

    fn month_day_ok(&self, day: i64) -> bool {
        if self.rule.by_month_day.is_empty() {
            return true;
        }
        let (year, month, of_month) = civil_from_days(day);
        let length = i16::from(month_length(year, month));
        self.rule.by_month_day.iter().any(|d| {
            let d = i16::from(*d);
            d == i16::from(of_month) || d + length + 1 == i16::from(of_month)
        })
    }

    fn daily(&self, day: i64, out: &mut Vec<i64>) {
        let month = civil_from_days(day).1;
        if self.month_ok(month) && self.month_day_ok(day) && self.weekday_ok(day) {
            out.push(day);
        }
    }

    fn weekly(&self, first: i64, out: &mut Vec<i64>) {
        for day in first..first + 7 {
            let on_day = if self.rule.by_day.is_empty() {
                weekday(day) == weekday(self.start)
            } else {
                self.weekday_ok(day)
            };
            if on_day && self.month_ok(civil_from_days(day).1) {
                out.push(day);
            }
        }
    }

    fn monthly(&self, year: i64, month: u8, out: &mut Vec<i64>) {
        if self.month_ok(month) {
            self.in_month(year, month, out);
        }
    }

    /// The dates of one month by `BYMONTHDAY`, else `BYDAY`, else `DTSTART`'s day of the month.
    fn in_month(&self, year: i64, month: u8, out: &mut Vec<i64>) {
        let length = month_length(year, month);
        let first = days_from_civil(year, month, 1);
        if !self.rule.by_month_day.is_empty() {
            for d in &self.rule.by_month_day {
                let day = if *d > 0 {
                    i16::from(*d)
                } else {
                    i16::from(length) + 1 + i16::from(*d)
                };
                if (1..=i16::from(length)).contains(&day)
                    && self.weekday_ok(first + i64::from(day) - 1)
                {
                    out.push(first + i64::from(day) - 1);
                }
            }
        } else if !self.rule.by_day.is_empty() {
            for entry in &self.rule.by_day {
                nth_weekday(first, i64::from(length), *entry, out);
            }
        } else if self.day <= length {
            out.push(first + i64::from(self.day) - 1);
        }
    }

    fn yearly(&self, year: i64, out: &mut Vec<i64>) {
        if !self.rule.by_month.is_empty() {
            let mut months = self.rule.by_month.clone();
            crate::sorted::ordered(&mut months);
            for month in months {
                self.in_month(year, month, out);
            }
        } else if !self.rule.by_month_day.is_empty() {
            for month in 1..=12 {
                self.in_month(year, month, out);
            }
        } else if !self.rule.by_day.is_empty() {
            let first = days_from_civil(year, 1, 1);
            let length = days_from_civil(year + 1, 1, 1) - first;
            for entry in &self.rule.by_day {
                nth_weekday(first, length, *entry, out);
            }
        } else if self.day <= month_length(year, self.month) {
            out.push(days_from_civil(year, self.month, self.day));
        }
    }
}

fn month_length(year: i64, month: u8) -> u8 {
    u16::try_from(year)
        .ok()
        .and_then(|y| days_in_month(y, month))
        .unwrap_or(31)
}

fn month_start(index: i64) -> Option<i64> {
    let year = index.div_euclid(12);
    let month = u8::try_from(index.rem_euclid(12)).ok()? + 1;
    (year <= 9999).then(|| days_from_civil(year, month, 1))
}

/// The days of the span `first .. first + length` that `entry` names: every such weekday, or the n-th from the start (`2`) or the end (`-1`).
fn nth_weekday(first: i64, length: i64, entry: ByDay, out: &mut Vec<i64>) {
    let ahead = (i64::from(entry.day) - i64::from(weekday(first))).rem_euclid(7);
    let mut all = (first + ahead..first + length).step_by(7);
    match entry.ord {
        0 => out.extend(all),
        n if n > 0 => out.extend(all.skip(usize::from(n.unsigned_abs()) - 1).take(1)),
        n => {
            let count = (first + ahead..first + length).step_by(7).count();
            let from_start = count.checked_sub(usize::from(n.unsigned_abs()));
            out.extend(from_start.and_then(|skip| all.nth(skip)));
        }
    }
}
