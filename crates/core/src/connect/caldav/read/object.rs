// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One `.ics` object as the read keeps it: the few properties of each `VEVENT` and `VTODO` that the device maps, taken from the
//! reader's events while the object streams by (an event of the reader lives only for the sink call).
//!
//! The expander's [`Series`] takes the dates of the events; this keeps the rest (the `UID`, the change time, the status, the
//! task's own fields, the tags and the alarms). Everything is bounded: [`PARTS_MAX`] components, [`ALARMS_MAX`] alarms and
//! [`TAGS_MAX`] tags per component. A `VALARM` that carries the device's own marker is the device's echo and is left out.

use crate::text::ical::write::MARKER;
use crate::text::ical::{list, parse_duration, unescape, Comp, Event, Property, When};
use crate::text::rrule::{Series, MAX_PARTS, MAX_TEXT};

/// Components kept (the expander keeps as many events).
const PARTS_MAX: usize = MAX_PARTS;
/// Alarms kept per component.
const ALARMS_MAX: usize = 8;
/// Tags kept per component.
const TAGS_MAX: usize = 16;

/// A date or date-time property as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Raw {
    value: String,
    value_param: Option<String>,
    tzid: Option<String>,
}

impl Raw {
    fn of(p: &Property<'_>) -> Option<Raw> {
        let (tzid, kind) = (p.param("TZID"), p.param("VALUE"));
        let fits = |t: Option<&str>| t.is_none_or(|t| t.len() <= MAX_TEXT);
        (p.value().len() <= MAX_TEXT && fits(tzid) && fits(kind)).then(|| Raw {
            value: p.value().to_owned(),
            value_param: kind.map(str::to_owned),
            tzid: tzid.map(str::to_owned),
        })
    }

    pub fn when(&self) -> Option<When<'_>> {
        When::parse(
            &self.value,
            self.value_param.as_deref(),
            self.tzid.as_deref(),
        )
    }
}

/// When an alarm rings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trigger {
    /// This many seconds before the start (or, `end`, before the end; for a task, before the due time).
    Before {
        secs: i64,
        end: bool,
    },
    At(Raw),
}

/// One component the device maps.
#[derive(Debug, Default, Clone)]
pub(super) struct Part {
    pub todo: bool,
    pub uid: Option<String>,
    pub modified: Option<Raw>,
    /// `STATUS:CANCELLED`: the other side deleted it.
    pub cancelled: bool,
    /// `STATUS:COMPLETED`.
    pub completed: bool,
    /// Has a `RECURRENCE-ID`: an override of a series.
    pub has_id: bool,
    /// Has an `RRULE`.
    pub rule: bool,
    pub alarms: Vec<Trigger>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub due: Option<Raw>,
    pub done_at: Option<Raw>,
    pub priority: Option<u8>,
    pub percent: Option<u8>,
    pub tags: Vec<String>,
}

#[derive(Debug, Default)]
struct Alarm {
    trigger: Option<Trigger>,
    ours: bool,
}

/// The components of one object, in order, and the series the expander builds from its events.
#[derive(Debug, Default)]
pub(super) struct Object {
    pub series: Series,
    pub parts: Vec<Part>,
    open: Option<usize>,
    alarm: Option<Alarm>,
}

impl Object {
    pub fn reset(&mut self) {
        self.series.reset();
        self.parts.clear();
        self.open = None;
        self.alarm = None;
    }

    /// Takes one event of the reader (every event, in order).
    pub fn event(&mut self, event: &Event<'_>) {
        self.series.event(event);
        match event {
            Event::Begin {
                comp: comp @ (Comp::Event | Comp::Todo),
                ..
            } => {
                self.open = (self.parts.len() < PARTS_MAX).then(|| {
                    self.parts.push(Part {
                        todo: *comp == Comp::Todo,
                        ..Part::default()
                    });
                    self.parts.len() - 1
                });
            }
            Event::End {
                comp: Comp::Event | Comp::Todo,
                ..
            } => self.open = None,
            Event::Begin {
                comp: Comp::Alarm, ..
            } if self.open.is_some() => self.alarm = Some(Alarm::default()),
            Event::End {
                comp: Comp::Alarm, ..
            } => self.close_alarm(),
            Event::Property(p) => match p.parent() {
                Comp::Alarm => self.alarm_line(p),
                Comp::Event | Comp::Todo => self.part_line(p),
                _ => {}
            },
            _ => {}
        }
    }

    fn close_alarm(&mut self) {
        let (Some(alarm), Some(part)) = (self.alarm.take(), self.open) else {
            return;
        };
        let part = &mut self.parts[part];
        if let (Some(trigger), false) = (alarm.trigger, alarm.ours) {
            if part.alarms.len() < ALARMS_MAX && !part.alarms.contains(&trigger) {
                part.alarms.push(trigger);
            }
        }
    }

    fn alarm_line(&mut self, p: &Property<'_>) {
        let Some(alarm) = self.alarm.as_mut() else {
            return;
        };
        if p.is(MARKER) {
            alarm.ours = true;
        } else if p.is("TRIGGER") && alarm.trigger.is_none() {
            let absolute = p
                .param("VALUE")
                .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"));
            alarm.trigger = if absolute {
                Raw::of(p).map(Trigger::At)
            } else {
                parse_duration(p.value())
                    .filter(|secs| *secs <= 0)
                    .map(|secs| Trigger::Before {
                        secs: -secs,
                        end: p
                            .param("RELATED")
                            .is_some_and(|r| r.eq_ignore_ascii_case("END")),
                    })
            };
        }
    }

    fn part_line(&mut self, p: &Property<'_>) {
        let Some(part) = self.open.map(|i| &mut self.parts[i]) else {
            return;
        };
        let text = |slot: &mut Option<String>| {
            if slot.is_none() {
                *slot = Some(unescape(p.value()).into_owned());
            }
        };
        let name = p.name().to_ascii_uppercase();
        match name.as_str() {
            "UID" if part.uid.is_none() => part.uid = Some(p.value().to_owned()),
            "LAST-MODIFIED" => part.modified = Raw::of(p),
            "STATUS" => {
                part.cancelled |= p.value().eq_ignore_ascii_case("CANCELLED");
                part.completed |= p.value().eq_ignore_ascii_case("COMPLETED");
            }
            "RECURRENCE-ID" => part.has_id = Raw::of(p).is_some(),
            "RRULE" => part.rule = true,
            "SUMMARY" if part.todo => text(&mut part.summary),
            "DESCRIPTION" if part.todo => text(&mut part.description),
            "DUE" => part.due = Raw::of(p),
            "COMPLETED" => part.done_at = Raw::of(p),
            "PRIORITY" => part.priority = p.value().trim().parse().ok(),
            "PERCENT-COMPLETE" => part.percent = p.value().trim().parse().ok(),
            "CATEGORIES" if part.todo => {
                for tag in list(p.value()) {
                    let tag = unescape(tag).trim().to_owned();
                    if !tag.is_empty() && part.tags.len() < TAGS_MAX && !part.tags.contains(&tag) {
                        part.tags.push(tag);
                    }
                }
            }
            _ => {}
        }
    }
}
