// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the week page needs to let its events and tasks be dragged: per event its stamp, its own
//! start and how it ends (the day slices of a [`DayEvent`]
//! do not say), and the open tasks of the week's days for the DUE band. Built from the agenda
//! with the week (the firmware's and the fake's `week` share it); owned text and plain ids.
//!
//! Types: `EventDrag`, `DragEnd`, `DueTask`; `WeekView.drags` and `WeekView.due` are built by
//! `WeekView::build`.

use nota_core::agenda::days::{visit_task_days, Why};
use nota_core::agenda::model::{Agenda, End, Event, EventId, Task, TaskId};
use nota_core::date::{CivilDate, Clock};
use nota_core::params::K_NAME_MAX;
use nota_core::text::clip_words;
use nota_core::time::UnixSecs;
use nota_core::view::DayEvent;

use super::calendar::IsoWeek;

/// How a dragged event ends, as the move endpoint takes it (`end` or `length`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragEnd {
    /// No end: a point in the day; nothing to keep.
    Point,
    /// A length in minutes: a move keeps it, a resize changes it.
    Length(u32),
    /// An end date, with `THH:MM` when it has a time.
    Until(String),
}

/// One event of the week as a drag sees it.
#[derive(Clone, PartialEq, Eq)]
pub struct EventDrag {
    pub id: EventId,
    /// The event's last-changed time: the `seen` of its move.
    pub changed: UnixSecs,
    /// Its own start: `YYYY-MM-DD`, with `THH:MM` when it has a time.
    pub start: String,
    pub end: DragEnd,
    /// Its bottom edge can be dragged: it has a time and an end that is a length or a time.
    pub resizable: bool,
}

/// An open task placed on a day of the week, as a chip of its DUE band.
#[derive(Clone, PartialEq, Eq)]
pub struct DueTask {
    pub id: TaskId,
    pub title: String,
    /// The task's last-changed time: the `seen` of its move.
    pub changed: UnixSecs,
    /// A pending reminder puts the task on this day (the bell).
    pub bell: bool,
}

fn when_text(date: CivilDate, clock: Option<Clock>) -> String {
    match clock {
        Some(clock) => format!("{date}T{clock}"),
        None => date.to_string(),
    }
}

impl EventDrag {
    /// `None` for an undated event, which is on no week.
    fn of(event: &Event) -> Option<EventDrag> {
        let start = event.start?;
        let (end, closed) = match event.end {
            End::Point => (DragEnd::Point, false),
            End::Length(minutes) => (DragEnd::Length(minutes), true),
            End::Until { date, clock } => (DragEnd::Until(when_text(date, clock)), clock.is_some()),
        };
        Some(EventDrag {
            id: event.id,
            changed: event.changed,
            start: when_text(start.date, start.clock),
            end,
            resizable: start.clock.is_some() && closed,
        })
    }
}

/// The drag data of every event on the week's days, once each, by id.
pub(super) fn drags_of(agenda: &Agenda, days: &[Vec<DayEvent>]) -> Vec<EventDrag> {
    let mut ids: Vec<EventId> = days.iter().flatten().map(|event| event.id).collect();
    nota_core::sorted::by_key(&mut ids, |id| id.get());
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| EventDrag::of(agenda.event(id)?))
        .collect()
}

/// The open tasks on each day of `week`, at most `max` chips in all, by date, time and number.
/// **One day rule** (`days::visit_task_days`): a task is on its due day and on each
/// day of a pending reminder, and the bell rings on a reminder's day.
pub(super) fn due_of(agenda: &Agenda, week: IsoWeek, max: usize) -> [Vec<DueTask>; 7] {
    let mut found: Vec<(i64, Option<Clock>, &Task, usize, bool)> = Vec::new();
    if let (Some(first), Some(last)) = (week.day(0), week.day(6)) {
        for task in agenda.tasks() {
            visit_task_days(agenda, task, first, last, |day, why| {
                let Some(index) = (0..7).find(|&index| week.day(index) == Some(day)) else {
                    return;
                };
                let clock = task
                    .body
                    .due
                    .filter(|_| why != Why::Reminder)
                    .and_then(|due| due.clock);
                found.push((day.days(), clock, task, index, why != Why::Due));
            });
        }
    }
    nota_core::sorted::by_key(&mut found, |(day, clock, task, ..)| {
        (*day, *clock, task.id.get())
    });
    let mut days: [Vec<DueTask>; 7] = Default::default();
    for (_, _, task, index, bell) in found.into_iter().take(max) {
        days[index].push(DueTask {
            id: task.id,
            title: clip_words(agenda.text(task.body.title), K_NAME_MAX),
            changed: task.changed,
            bell,
        });
    }
    days
}
