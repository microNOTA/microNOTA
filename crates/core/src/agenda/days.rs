// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one rule that places an open task on days: its due day
//! and each day it has a pending `At` reminder, a day counted once.
//!
//! [`Why`] says what put the task on a day, so a view can ring the bell on a reminder's day. Used
//! by the device's `TODAY` and `WEEK` (`screens::classify`), the Calendar's `n DUE`, Home's count
//! (`index::task_counts`) and the page's groups and DUE band. **Overdue goes by the due date
//! alone** (`due < today`): a reminder's day never makes a task late. A task without a due date
//! has the days of its pending reminders; a list that shows it once puts it on [`first_day`].
//! `Before` reminders follow the due time, so they add no day.

use crate::agenda::model::{Agenda, ReminderSpec, ReminderState, Task};
use crate::date::CivilDate;

/// What puts a task on a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The due date alone.
    Due,
    /// A pending reminder alone (the bell).
    Reminder,
    /// The due date, with a pending reminder on the same day.
    Both,
}

/// The last day a [`CivilDate`] holds: the end of a range that has none.
pub const LAST_DAY: CivilDate = match CivilDate::new(9999, 12, 31) {
    Some(day) => day,
    None => panic!("9999-12-31 is a date"),
};

/// The first day a [`CivilDate`] holds: where a list without a clock starts looking.
pub const FIRST_DAY: CivilDate = match CivilDate::new(1970, 1, 1) {
    Some(day) => day,
    None => panic!("1970-01-01 is a date"),
};

/// The days of a task by its data, so that a page that holds no [`Agenda`] places tasks by the
/// same rule: `due` is the due date, `reminders` the dates of its pending `At` reminders.
/// Calls `each` once per day of `from..=to`, due day first, the reminders' days in their order.
pub fn visit_days(
    due: Option<CivilDate>,
    reminders: impl Iterator<Item = CivilDate> + Clone,
    from: CivilDate,
    to: CivilDate,
    mut each: impl FnMut(CivilDate, Why),
) {
    let inside = |day: CivilDate| from <= day && day <= to;
    if let Some(day) = due.filter(|&day| inside(day)) {
        let rings = reminders.clone().any(|d| d == day);
        each(day, if rings { Why::Both } else { Why::Due });
    }
    for (at, day) in reminders.clone().enumerate() {
        let again = reminders.clone().take(at).any(|d| d == day);
        if inside(day) && due != Some(day) && !again {
            each(day, Why::Reminder);
        }
    }
}

/// The dates of the pending (or snoozed) `At` reminders of a task.
fn rings<'a>(agenda: &'a Agenda, task: &Task) -> impl Iterator<Item = CivilDate> + Clone + 'a {
    agenda
        .reminders(task.body.reminders)
        .iter()
        .filter_map(|r| match (r.spec, r.state) {
            (ReminderSpec::At { date, .. }, ReminderState::Pending | ReminderState::Snoozed(_)) => {
                Some(date)
            }
            _ => None,
        })
}

/// Calls `each` once per day of an **open** task within `from..=to` (nothing for a done one).
pub fn visit_task_days(
    agenda: &Agenda,
    task: &Task,
    from: CivilDate,
    to: CivilDate,
    each: impl FnMut(CivilDate, Why),
) {
    if !task.done {
        visit_days(
            task.body.due.map(|when| when.date),
            rings(agenda, task),
            from,
            to,
            each,
        );
    }
}

/// The days of an open task within `from..=to`, ascending, each once.
pub fn task_days(
    agenda: &Agenda,
    task: &Task,
    from: CivilDate,
    to: CivilDate,
) -> Vec<(CivilDate, Why)> {
    let mut days = Vec::new();
    visit_task_days(agenda, task, from, to, |day, why| days.push((day, why)));
    crate::sorted::by_key(&mut days, |&(day, _)| day);
    days
}

/// The earliest day of an open task from `from` on: where a list that shows the task once puts
/// it (a task without a due date: its next pending reminder's day).
pub fn first_day(agenda: &Agenda, task: &Task, from: CivilDate) -> Option<(CivilDate, Why)> {
    if task.done {
        return None;
    }
    first_day_of(
        task.body.due.map(|when| when.date),
        rings(agenda, task),
        from,
    )
}

/// [`first_day`] over plain data (see [`visit_days`]), for an open task.
pub fn first_day_of(
    due: Option<CivilDate>,
    reminders: impl Iterator<Item = CivilDate> + Clone,
    from: CivilDate,
) -> Option<(CivilDate, Why)> {
    let mut first: Option<(CivilDate, Why)> = None;
    visit_days(due, reminders, from, LAST_DAY, |day, why| {
        if first.is_none_or(|(best, _)| day < best) {
            first = Some((day, why));
        }
    });
    first
}

#[cfg(test)]
mod tests;
