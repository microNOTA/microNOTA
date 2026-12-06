// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the statistics page and `GET /api/v1/usage` show: per local month and in total, the usage
//! the device counted (kept in `STATS.JSN`, so a deleted memo leaves its money), and the memos
//! made, the seconds recorded, the tasks created and done **counted from what is on the device when
//! the page opens** (a deleted memo or task drops out of its month). The money is worked out here
//! from the counts and the prices in force, never stored.
//!
//! Counts are numbers; no title, no name and no word of the user's is in a [`Statistics`].
//!
//! `backend::Statistics::{build, read}` is pure: the usage months of `STATS.JSN`, the memos from
//! the list and `WebBackend::stats_tasks` → `device::stats::task_dates` in the zone's local months;
//! `Stat` rows, `earlier`, `undated`, `total`; `TaskDate` and `Done`; money is `usage::cost` at
//! request time.

use std::collections::BTreeMap;

use nota_core::format::is_plausible_time;
use nota_core::params::P_COST_MONTHS;
use nota_core::recording::Meta;
use nota_core::time::UnixSecs;
use nota_core::tz::TzRule;
use nota_core::usage::{cost, Cost, Month, Months, Prices, Usage};

use super::export::memos_of;
use super::WebBackend;

/// When a task was made and whether, and when, it was done: the dates the device holds, read by
/// the `app` thread in one pass (`device::stats::task_dates`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskDate {
    pub created: UnixSecs,
    pub done: Done,
}

/// The state of a task's completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    Open,
    /// Done at that instant.
    At(UnixSecs),
    /// Done while the clock was not set: no instant, so no month.
    Undated,
}

/// One row of the statistics: a month, the earlier ones together, the undated ones or the total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stat {
    pub usage: Usage,
    /// Memos on the device (answer recordings are none).
    pub memos: u32,
    /// Seconds of audio on the device.
    pub recorded_s: u64,
    pub created: u32,
    pub done: u32,
}

impl Stat {
    /// The money of this row at `prices`.
    pub fn cost(&self, prices: &Prices) -> Cost {
        cost(&self.usage, prices)
    }

    fn add(&mut self, other: &Stat) {
        self.usage.add(&other.usage);
        self.memos = self.memos.saturating_add(other.memos);
        self.recorded_s = self.recorded_s.saturating_add(other.recorded_s);
        self.created = self.created.saturating_add(other.created);
        self.done = self.done.saturating_add(other.done);
    }

    fn has_counts(&self) -> bool {
        self.memos > 0 || self.recorded_s > 0 || self.created > 0 || self.done > 0
    }
}

/// The statistics view of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statistics {
    pub prices: Prices,
    /// The newest [`P_COST_MONTHS`] months that have anything, newest first.
    pub months: Vec<(Month, Stat)>,
    /// Every month before those (and the usage `STATS.JSN` folded): one row.
    pub earlier: Stat,
    /// What has no month: a memo or task from before the clock was set, a task done without one.
    pub undated: Stat,
    /// Everything: the months, the earlier ones and the undated.
    pub total: Stat,
}

impl Statistics {
    /// Builds the statistics from the usage months of the card, the dates of the tasks, the
    /// memos on the card and the zone rule the months are read in.
    pub fn build(
        usage: &Months,
        tasks: &[TaskDate],
        memos: &[Meta],
        rule: &TzRule,
        prices: Prices,
    ) -> Statistics {
        let mut by_month: BTreeMap<Month, Stat> = BTreeMap::new();
        let mut undated = Stat::default();
        for kept in usage.months() {
            by_month.entry(kept.m).or_default().usage = kept.usage;
        }
        let mut earlier = Stat {
            usage: *usage.older(),
            ..Stat::default()
        };
        for meta in memos {
            let stat = place(&mut by_month, &mut undated, meta.recorded_at(), rule);
            stat.memos += 1;
            stat.recorded_s = stat.recorded_s.saturating_add(meta.length_secs());
        }
        for task in tasks {
            place(&mut by_month, &mut undated, Some(task.created), rule).created += 1;
            match task.done {
                Done::Open => {}
                Done::At(at) => place(&mut by_month, &mut undated, Some(at), rule).done += 1,
                Done::Undated => undated.done += 1,
            }
        }
        let mut months: Vec<(Month, Stat)> = by_month.into_iter().rev().collect();
        for (_, stat) in months.split_off(months.len().min(P_COST_MONTHS as usize)) {
            earlier.add(&stat);
        }
        let mut total = earlier;
        total.add(&undated);
        for (_, stat) in &months {
            total.add(stat);
        }
        Statistics {
            prices,
            months,
            earlier,
            undated,
            total,
        }
    }

    /// Whether the device has counted nothing at all.
    pub fn is_empty(&self) -> bool {
        self.total.usage.is_zero() && !self.total.has_counts()
    }

    /// Whether the undated row has anything to show.
    pub fn has_undated(&self) -> bool {
        self.undated.has_counts()
    }

    /// Whether the earlier row has anything to show.
    pub fn has_earlier(&self) -> bool {
        self.earlier.has_counts() || !self.earlier.usage.is_zero()
    }
}

/// The row of the month `at` falls in, or the undated one for an instant that cannot be a real
/// date (the clock was not set).
fn place<'a>(
    months: &'a mut BTreeMap<Month, Stat>,
    undated: &'a mut Stat,
    at: Option<UnixSecs>,
    rule: &TzRule,
) -> &'a mut Stat {
    match at.filter(|&t| is_plausible_time(t)) {
        Some(t) => months.entry(Month::of(t, rule)).or_default(),
        None => undated,
    }
}

impl Statistics {
    /// Reads the statistics of the device: `None` when the card's usage, the agenda or the list
    /// of the memos is not there or does not answer in time (a 503, never a page of zeros that
    /// looks true).
    pub fn read(backend: &dyn WebBackend) -> Option<Statistics> {
        let usage = backend.export_usage()?;
        let tasks = backend.stats_tasks()?;
        let memos = memos_of(backend)?;
        Some(Statistics::build(
            &usage,
            &tasks,
            &memos,
            &backend.settings().tz(),
            backend.prices(),
        ))
    }
}

#[cfg(test)]
mod tests;
