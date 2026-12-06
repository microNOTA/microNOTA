// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window, the clean-up and the capacity rule:
//! [`window`] is `[today − P_CONN_PAST, today + P_CONN_AHEAD]` in the device's
//! zone, [`Span`] the days an event covers, [`trim`] the `conn.trim` of linked, unchanged events that ended before it, and
//! [`room`] the place a nearer remote event takes when the device is full. Pure, on the agenda as it is now; the App turns
//! the answers into records (`app/connect.rs`).
//!
//! * a day is the event's own local date, compared with the device's window: an event in another zone is off by at most a
//!   day at the edge;
//! * an event made on the device goes out whatever its date (`scope::waiting` never looks at the window);
//! * an occurrence is an event of its own, linked by `o` (`apply::find` matches it), so it is trimmed, replaced and
//!   pushed on its own;
//! * **capacity**: an event is *farther* the more days lie between today and its nearest day; a remote event takes the
//!   place of the farthest linked, unchanged one only if that one is strictly farther; an open task takes the place of the
//!   done, linked, unchanged one done longest ago. Nothing the device changed is ever given up.

use crate::agenda::journal::{EndRow, EventRow, Op};
use crate::agenda::model::{Agenda, End, Event};
use crate::connect::conv::RemoteFields;
use crate::connect::{Epoch, Link, Slot, Window};
use crate::date::{self, CivilDate, Clock};
use crate::params::{P_CONN_AHEAD, P_CONN_PAST};
use crate::pause;
use crate::time::UnixSecs;
use crate::tzdb;

/// Items looked at between two [`pause::point`]s.
const PAUSE_EVERY: usize = 200;
const DAY_MS: u64 = 86_400_000;
const DAY_SECS: i64 = 86_400;

/// The days an event covers, first to last (inclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub first: CivilDate,
    pub last: CivilDate,
}

impl Span {
    pub fn new(first: CivilDate, last: CivilDate) -> Span {
        Span {
            first,
            last: last.max(first),
        }
    }

    fn of_start(first: CivilDate, clock: Option<Clock>, end: End) -> Span {
        let after = |days: i64| first.add_days(days).unwrap_or(first);
        let last = match end {
            End::Point => first,
            End::Until { date, .. } => date,
            End::Length(m) => match clock {
                None => after(i64::from(m) / 1440),
                Some(c) => after((c.secs_of_day() + i64::from(m) * 60) / DAY_SECS),
            },
        };
        Span::new(first, last)
    }

    /// An event of the agenda; `None` for an undated one.
    pub fn of_event(event: &Event) -> Option<Span> {
        let when = event.start.as_ref()?;
        Some(Span::of_start(when.date, when.clock, event.end))
    }

    /// The row of an event; `None` for an undated one or a row whose date does not read.
    pub fn of_row(row: &EventRow) -> Option<Span> {
        let first = CivilDate::parse(row.start_date.as_deref()?)?;
        let clock = row.start_time.as_deref().and_then(Clock::parse);
        let end = match &row.end {
            EndRow::Point => End::Point,
            EndRow::Length(m) => End::Length(*m),
            EndRow::Until { date, time } => End::Until {
                date: CivilDate::parse(date)?,
                clock: time.as_deref().and_then(Clock::parse),
            },
        };
        Some(Span::of_start(first, clock, end))
    }

    /// What the other side says an event covers: a whole-day end is the exclusive day after the last one.
    pub fn of_remote(fields: &RemoteFields) -> Option<Span> {
        let start = fields.start.as_ref()?;
        let last = match &fields.end {
            None => start.date,
            Some(end) if start.time.is_none() && end.time.is_none() => {
                end.date.add_days(-1).unwrap_or(end.date)
            }
            Some(end) => end.date,
        };
        Some(Span::new(start.date, last))
    }

    /// How far the event is from `today`: 0 when it covers it, else the days to its nearest day.
    pub fn distance(&self, today: CivilDate) -> u32 {
        let days = if today < self.first {
            self.first.days() - today.days()
        } else if today > self.last {
            today.days() - self.last.days()
        } else {
            0
        };
        u32::try_from(days).unwrap_or(u32::MAX)
    }
}

impl Window {
    /// The window around `today`.
    pub fn around(today: CivilDate) -> Option<Window> {
        let past = i64::try_from(P_CONN_PAST.get() / DAY_MS).ok()?;
        let ahead = i64::try_from(P_CONN_AHEAD.get() / DAY_MS).ok()?;
        Some(Window {
            from: today.add_days(-past)?,
            to: today.add_days(ahead)?,
        })
    }

    /// Whether an event covering `span` belongs in it: it ends on or after the first day and starts on or before the last.
    pub fn holds(&self, span: Span) -> bool {
        span.last >= self.from && span.first <= self.to
    }

    /// The days `next` adds at the far end: events there enter the window and come with the next read.
    pub fn entered(&self, next: &Window) -> Option<Window> {
        if next.to <= self.to {
            return None;
        }
        Some(Window {
            from: self.to.add_days(1)?.max(next.from),
            to: next.to,
        })
    }
}

/// The window of a read made at `now` for a device in `zone`; `None` for a zone the table does not know.
pub fn window(now: UnixSecs, zone: &str) -> Option<Window> {
    Window::around(today(now, zone)?)
}

/// The local date at `now` in `zone`.
pub fn today(now: UnixSecs, zone: &str) -> Option<CivilDate> {
    date::local_date(now, &tzdb::lookup(zone)?)
}

/// The event or task is the connection's own and was not changed on the device since the last sync.
fn unchanged(link: Option<Link>, slot: Slot, epoch: Epoch, changed: UnixSecs) -> bool {
    link.is_some_and(|l| l.slot == slot && l.epoch == epoch && changed <= l.ds)
}

/// The `conn.trim` of the connection's linked events that were not changed on the device since the sync and ended before the
/// window: they stay on the other side and are not taken in again. `None` when there are none.
pub fn trim(agenda: &Agenda, epoch: Epoch, window: &Window) -> Option<Op> {
    let mut ids = Vec::new();
    for (n, event) in agenda.events().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        let ended = Span::of_event(event).is_some_and(|s| s.last < window.from);
        if ended && unchanged(event.link, Slot::Cal, epoch, event.changed) {
            ids.push(event.id.get());
        }
    }
    (!ids.is_empty()).then(|| Op::ConnTrim {
        c: Slot::Cal.number(),
        events: ids,
    })
}

/// A remote item the agenda had no room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incoming {
    Event(Span),
    Task { done: bool },
}

impl Incoming {
    /// What a create record adds: `None` for anything else.
    pub fn of_op(op: &Op) -> Option<Incoming> {
        match op {
            Op::EventSet { event } => Span::of_row(event).map(Incoming::Event),
            Op::TaskSet { task } => Some(Incoming::Task { done: task.done }),
            _ => None,
        }
    }
}

/// The record that gives up one place for `incoming`: for an event a `conn.trim` of the farthest linked,
/// unchanged event if it is strictly farther from `today` than the new one; for an open task the removal of the linked,
/// unchanged done task done longest ago. `None`: nothing may go, the new item is counted as *device full*. The removed
/// item stays on the other side; no tombstone is made (the record is the connector's).
pub fn room(agenda: &Agenda, epoch: Epoch, incoming: Incoming, today: CivilDate) -> Option<Op> {
    match incoming {
        Incoming::Event(span) => farthest_event(agenda, epoch, span.distance(today), today),
        Incoming::Task { done: false } => oldest_done(agenda, epoch),
        Incoming::Task { done: true } => None,
    }
}

fn farthest_event(agenda: &Agenda, epoch: Epoch, nearer_than: u32, today: CivilDate) -> Option<Op> {
    let mut far: Option<(u32, u32)> = None;
    for (n, event) in agenda.events().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        if !unchanged(event.link, Slot::Cal, epoch, event.changed) {
            continue;
        }
        let Some(span) = Span::of_event(event) else {
            continue;
        };
        let distance = span.distance(today);
        if distance > nearer_than && far.is_none_or(|(d, _)| distance > d) {
            far = Some((distance, event.id.get()));
        }
    }
    far.map(|(_, id)| Op::ConnTrim {
        c: Slot::Cal.number(),
        events: vec![id],
    })
}

fn oldest_done(agenda: &Agenda, epoch: Epoch) -> Option<Op> {
    let mut old: Option<(i64, u32)> = None;
    for (n, task) in agenda.tasks().enumerate() {
        if n % PAUSE_EVERY == 0 {
            pause::point();
        }
        if !task.done || !unchanged(task.link, Slot::Task, epoch, task.changed) {
            continue;
        }
        let at = task.done_at.unwrap_or(task.changed).get();
        if old.is_none_or(|(t, _)| at < t) {
            old = Some((at, task.id.get()));
        }
    }
    old.map(|(_, id)| Op::TaskDelete { id })
}
