// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device's item as the splice states it: [`Mine`] (an item's [`RemoteFields`] in the writer's terms) and [`same`], whether
//! a stored object already says what the device holds.
//!
//! A time the device states without a zone, or in one the tz table does not know, is told in the device's zone; an end that
//! the writer cannot state in the start's zone (another zone, a day against a time) goes as the start's length in minutes.

use crate::connect::conv::{RemoteFields, RemoteReminder, When};
use crate::data::ics::Zone;
use crate::date::to_utc;
use crate::text::ical::splice::{self, Target};
use crate::text::ical::write::{Alarm, End, Kind, Ours, Time};
use crate::time::UnixSecs;

/// One item of the device, ready to hand to the writer.
pub(super) struct Mine {
    fields: RemoteFields,
    kind: Kind,
    start: Option<Time>,
    end: End,
    due: Option<Time>,
    alarms: Vec<Alarm>,
}

impl Mine {
    /// `None` for an event without a start.
    pub(super) fn of(fields: RemoteFields, device: Zone) -> Option<Mine> {
        let start = fields.start.as_ref().map(|w| time(w, device));
        let due = fields.due.as_ref().map(|w| time(w, device));
        let kind = if start.is_some() {
            Kind::Event
        } else {
            Kind::Todo
        };
        let end = match (start, fields.end.as_ref()) {
            (Some(start), Some(end)) => end_of(start, time(end, device), device),
            _ => End::None,
        };
        let alarms = fields
            .reminders
            .iter()
            .map(|r| match *r {
                RemoteReminder::Before(minutes) => Alarm::Before(minutes),
                RemoteReminder::At(at) => Alarm::At(at),
            })
            .collect();
        Some(Mine {
            fields,
            kind,
            start,
            end,
            due,
            alarms,
        })
    }

    pub(super) fn kind(&self) -> Kind {
        self.kind
    }

    /// The collection a task belongs in (an event's is the connection's calendar).
    pub(super) fn list(&self) -> Option<&str> {
        self.fields.list.as_deref()
    }

    pub(super) fn ours(&self) -> Ours<'_> {
        Ours {
            kind: self.kind,
            title: &self.fields.title,
            notes: &self.fields.notes,
            place: &self.fields.place,
            start: self.start,
            end: self.end,
            due: self.due,
            priority: self.fields.priority.unwrap_or(0).min(5),
            tags: &self.fields.tags,
            alarms: &self.alarms,
            done: self.fields.done,
            done_at: self.fields.done_at,
        }
    }
}

fn time(when: &When, device: Zone) -> Time {
    match when.time {
        None => Time::day(when.date),
        Some(clock) => {
            let zone = when.zone.as_deref().and_then(Zone::named);
            Time::at(when.date, clock, zone.unwrap_or(device))
        }
    }
}

fn end_of(start: Time, end: Time, device: Zone) -> End {
    match (start.clock, end.clock) {
        (None, None) => End::At(end),
        (Some(_), Some(_)) if start.zone == end.zone => End::At(end),
        _ => {
            let minutes = (instant(end, device) - instant(start, device)).max(0) / 60;
            End::Length(u32::try_from(minutes).unwrap_or(u32::MAX))
        }
    }
}

fn instant(t: Time, device: Zone) -> i64 {
    let zone = if t.clock.is_some() { t.zone } else { device };
    to_utc(t.date, t.clock, &zone.rule()).get()
}

/// Whether the stored object already says what `ours` holds of `target`: splicing it again would change nothing but the stamps
/// (`DTSTAMP`, `LAST-MODIFIED`, `SEQUENCE`). An owned property that already means what the device holds keeps its line, so a
/// line-by-line comparison without the stamps tells it.
pub(super) fn same(stored: &[u8], target: Target<'_>, ours: &Ours<'_>, now: UnixSecs) -> bool {
    splice::update(stored, target, ours, now).is_ok_and(|next| alike(stored, &next))
}

/// Whether `next` is `stored` but for the stamps.
pub(super) fn alike(stored: &[u8], next: &str) -> bool {
    std::str::from_utf8(stored).is_ok_and(|text| unstamped(text) == unstamped(next))
}

fn unstamped(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if !skipping {
                lines.push(line);
            }
            continue;
        }
        let name = line.split([';', ':']).next().unwrap_or("");
        skipping = ["DTSTAMP", "LAST-MODIFIED", "SEQUENCE"]
            .iter()
            .any(|stamp| name.eq_ignore_ascii_case(stamp));
        if !skipping {
            lines.push(line);
        }
    }
    lines
}
