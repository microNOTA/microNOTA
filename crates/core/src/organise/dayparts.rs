// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device's reading of vague times: the next occurrence of a time said without a day, the parts of
//! the day, "the weekend" and the defaults they and the event length use.
//!
//! Everything is calendar arithmetic on the recording's local date and time ([`LocalDateTime`], the
//! recording's zone); the instant comes later, once, from `date::to_utc` by the target
//! day's rule, so a day with a clock change needs nothing special here.
//!
//! `Defaults` and the rest are pure date arithmetic.

use crate::date::{CivilDate, Clock, LocalDateTime};
use crate::params::{P_AFTERNOON, P_EVENING, P_EVT_LEN, P_MIDDAY, P_MORNING, P_WEEKEND_DAY};
use crate::time::{Millis, Weekday};

/// The two settings the rules read when a round is checked: a later change affects only
/// the memos checked after it, never an item already stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Defaults {
    /// The length of a timed event the memo gave no end for (`EVENT LENGTH`, `P_EVT_LEN`).
    pub event_len: Millis,
    /// "Morning", a reminder's day without a time, and the weekend's cut-off (`MORNING`, `P_MORNING`).
    pub morning: Clock,
}

impl Default for Defaults {
    fn default() -> Defaults {
        Defaults {
            event_len: P_EVT_LEN,
            morning: P_MORNING,
        }
    }
}

/// A part of the day the memo named instead of a time: "noon" and "Mittag" are
/// `Midday`, "tonight" and "Abend" are `Evening`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DayPart {
    Morning,
    Midday,
    Afternoon,
    Evening,
}

impl DayPart {
    pub const ALL: [DayPart; 4] = [
        DayPart::Morning,
        DayPart::Midday,
        DayPart::Afternoon,
        DayPart::Evening,
    ];
}

/// The date of the next `time` after the recording: the recording's own day when the
/// time is later than the recording's local time, else the next day. A time equal to the recording's
/// minute is already past, so it is tomorrow's. `None` only past the last date the calendar holds.
pub fn next_occurrence(time: Clock, recorded: LocalDateTime) -> Option<CivilDate> {
    if time > recorded.clock {
        Some(recorded.date)
    } else {
        recorded.date.add_days(1)
    }
}

/// The time of day a part of the day stands for: the setting for the morning, the fixed
/// `P_MIDDAY`, `P_AFTERNOON` and `P_EVENING` for the others.
pub fn day_part_time(part: DayPart, defaults: &Defaults) -> Clock {
    match part {
        DayPart::Morning => defaults.morning,
        DayPart::Midday => P_MIDDAY,
        DayPart::Afternoon => P_AFTERNOON,
        DayPart::Evening => P_EVENING,
    }
}

/// The date "the weekend" means from the recording: the coming `P_WEEKEND_DAY` when said
/// on another day, the same day when said on it before the morning default, else the next week's.
/// `None` only past the last date the calendar holds.
pub fn weekend(recorded: LocalDateTime, defaults: &Defaults) -> Option<CivilDate> {
    let ahead = days_until(recorded.date.weekday(), P_WEEKEND_DAY);
    let on_the_day_itself = ahead == 0;
    if on_the_day_itself && recorded.clock >= defaults.morning {
        return recorded.date.add_days(7);
    }
    recorded.date.add_days(ahead)
}

/// Days from `from` to the next `to`, 0 when they are the same weekday.
fn days_until(from: Weekday, to: Weekday) -> i64 {
    ((to.index() + 7 - from.index()) % 7) as i64
}
