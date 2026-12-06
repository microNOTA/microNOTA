// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The small hours (amends): a memo
//! recorded from local midnight up to `P_SMALL_HOURS_END` that places an item by "tomorrow" or "the day
//! after tomorrow" means the day that has just begun for the first of them. [`is_small_hours`] reads the
//! recording's clock (none: never); [`shift`] moves one item's day, an event's end and the reminders on
//! that day one day back, and nothing else. The check calls it for the items whose `date_origin` is a
//! word (`DateOrigin::is_word`); the question that asks which reading was meant is the check's
//! `Run::day_question`, its answer `agenda::edit::pick`.

use crate::date::{CivilDate, LocalDateTime};
use crate::organise::answer::check::{EventEnd, ReminderSpec};
use crate::params::P_SMALL_HOURS_END;

/// `true` when the memo was recorded from midnight up to (not including) `P_SMALL_HOURS_END`, local
/// time; a memo recorded without a clock is never in the small hours.
pub fn is_small_hours(recorded: Option<LocalDateTime>) -> bool {
    recorded.is_some_and(|at| at.clock < P_SMALL_HOURS_END)
}

/// Moves an item one day back: its `date`, an event's `Until` end and each `At` reminder on that
/// day. An item with no day (a task a reminder will give one) is moved by its earliest
/// `At` reminder's day, the one it will be placed on. `true` when anything moved.
pub fn shift(
    date: &mut Option<CivilDate>,
    end: Option<&mut EventEnd>,
    reminders: &mut [ReminderSpec],
) -> bool {
    let Some(from) = date.or_else(|| reminders.iter().filter_map(at_date).min()) else {
        return false;
    };
    let Some(back) = from.add_days(-1) else {
        return false;
    };
    if let Some(day) = date {
        *day = back;
    }
    if let Some(EventEnd::Until { date, .. }) = end {
        *date = date.add_days(-1).unwrap_or(*date);
    }
    for reminder in reminders {
        if let ReminderSpec::At { date, .. } = reminder {
            if *date == from {
                *date = back;
            }
        }
    }
    true
}

fn at_date(reminder: &ReminderSpec) -> Option<CivilDate> {
    match reminder {
        ReminderSpec::At { date, .. } => Some(*date),
        ReminderSpec::Before(_) => None,
    }
}
