// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The series of one object, collected from the reader's events: [`Series`] keeps the few properties of each `VEVENT` the expander needs (`DTSTART`, `DTEND`, `DURATION`, `RRULE`, `EXDATE`,
//! `RDATE`, `RECURRENCE-ID`, `STATUS`) as owned text, because an event of the reader lives only for the sink call, and [`Series::expand`] makes the master and the overrides out of them. Everything held is
//! bounded: [`MAX_PARTS`] events, [`MAX_DATES`] dates per event, [`MAX_TEXT`] bytes per value; what exceeds a bound makes the series [`Outside::Syntax`] (never a partial guess).

use super::super::ical::{list, parse_duration, Comp, Event, Property, When, Zones};
use super::{expand, Bounds, Error, Expanded, Length, Master, Override, Source};
use crate::tz::TzRule;

/// `VEVENT`s kept of one object (the master and its overrides).
pub const MAX_PARTS: usize = 512;
/// Dates kept in the `EXDATE` and `RDATE` lines of one `VEVENT`.
pub const MAX_DATES: usize = 2_000;
/// Longest value kept (a date, a rule, a zone name).
pub const MAX_TEXT: usize = 512;

/// A date or date-time property as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Raw {
    value: String,
    value_param: Option<String>,
    tzid: Option<String>,
}

impl Raw {
    fn of(value: &str, p: &Property<'_>) -> Option<Raw> {
        let (tzid, kind) = (p.param("TZID"), p.param("VALUE"));
        let fits = |t: Option<&str>| t.is_none_or(|t| t.len() <= MAX_TEXT);
        (value.len() <= MAX_TEXT && fits(tzid) && fits(kind)).then(|| Raw {
            value: value.to_owned(),
            value_param: kind.map(str::to_owned),
            tzid: tzid.map(str::to_owned),
        })
    }

    fn when(&self) -> Option<When<'_>> {
        When::parse(
            &self.value,
            self.value_param.as_deref(),
            self.tzid.as_deref(),
        )
    }
}

#[derive(Debug, Default, Clone)]
struct Part {
    start: Option<Raw>,
    end: Option<Raw>,
    duration: Option<i64>,
    rule: Option<String>,
    exdates: Vec<Raw>,
    rdates: Vec<Raw>,
    id: Option<Raw>,
    future: bool,
    cancelled: bool,
    summary: Option<String>,
    location: Option<String>,
    description: Option<String>,
    /// A property that was there twice, did not parse or did not fit.
    unreadable: bool,
}

impl Part {
    fn take(&mut self, p: &Property<'_>) {
        let mut dup = false;
        match p.name().to_ascii_uppercase().as_str() {
            "DTSTART" => dup = replace(&mut self.start, Raw::of(p.value(), p)),
            "DTEND" => dup = replace(&mut self.end, Raw::of(p.value(), p)),
            "DURATION" => {
                dup = self.duration.is_some();
                self.duration = parse_duration(p.value());
                self.unreadable |= self.duration.is_none();
            }
            "RRULE" => {
                dup = self.rule.is_some();
                if p.value().len() <= MAX_TEXT {
                    self.rule = Some(p.value().to_owned());
                } else {
                    self.unreadable = true;
                }
            }
            "EXDATE" => self.dates(p, true),
            "RDATE" => self.dates(p, false),
            "RECURRENCE-ID" => {
                dup = replace(&mut self.id, Raw::of(p.value(), p));
                self.future = p
                    .param("RANGE")
                    .is_some_and(|r| r.eq_ignore_ascii_case("THISANDFUTURE"));
            }
            "STATUS" => self.cancelled = p.value().eq_ignore_ascii_case("CANCELLED"),
            "SUMMARY" => keep(&mut self.summary, p.value()),
            "LOCATION" => keep(&mut self.location, p.value()),
            "DESCRIPTION" => keep(&mut self.description, p.value()),
            _ => {}
        }
        self.unreadable |= dup;
    }

    fn dates(&mut self, p: &Property<'_>, ex: bool) {
        for item in list(p.value()) {
            let raw = Raw::of(item, p).filter(|r| r.when().is_some());
            let target = if ex {
                &mut self.exdates
            } else {
                &mut self.rdates
            };
            match raw {
                Some(raw) if target.len() < MAX_DATES => target.push(raw),
                _ => self.unreadable = true,
            }
        }
    }

    /// From `DTSTART` to the end: `DTEND`, else `DURATION`, else a day for an all-day start and nothing for a timed one (RFC 5545 §3.6.1).
    fn length(&self, start: &When, zones: &Zones, device: &TzRule) -> Option<Length> {
        if let Some(end) = &self.end {
            return Length::between(start, &end.when()?, zones, device);
        }
        match self.duration {
            Some(secs) => Some(Length::of_duration(secs, start.is_date())),
            None if start.is_date() => Some(Length::Days(1)),
            None => Some(Length::Secs(0)),
        }
    }
}

/// The first value of a text property stays (the object is bounded as a whole, so no text needs a bound of its own).
fn keep(slot: &mut Option<String>, value: &str) {
    if slot.is_none() {
        *slot = Some(value.to_owned());
    }
}

fn replace(slot: &mut Option<Raw>, value: Option<Raw>) -> bool {
    let dup = slot.is_some();
    *slot = value;
    dup
}

/// The texts of one event as sent (still escaped: [`unescape`](super::super::ical::unescape) them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fields<'a> {
    pub summary: Option<&'a str>,
    pub location: Option<&'a str>,
    pub description: Option<&'a str>,
}

/// The `VEVENT`s of one object.
#[derive(Debug, Default, Clone)]
pub struct Series {
    parts: Vec<Part>,
    open: bool,
    overflow: bool,
}

impl Series {
    pub fn new() -> Series {
        Series::default()
    }

    pub fn reset(&mut self) {
        self.parts.clear();
        self.open = false;
        self.overflow = false;
    }

    /// Takes one event of the reader (every event, in order): a `VEVENT` starts a part, its own properties (not an alarm's) go into it.
    pub fn event(&mut self, event: &Event<'_>) {
        match event {
            Event::Begin {
                comp: Comp::Event, ..
            } => {
                self.open = self.parts.len() < MAX_PARTS;
                self.overflow |= !self.open;
                if self.open {
                    self.parts.push(Part::default());
                }
            }
            Event::End {
                comp: Comp::Event, ..
            } => self.open = false,
            Event::Property(p) if self.open && p.parent() == Comp::Event => {
                if let Some(part) = self.parts.last_mut() {
                    part.take(p);
                }
            }
            _ => {}
        }
    }

    fn master(&self) -> Option<&Part> {
        self.parts.iter().find(|p| p.id.is_none())
    }

    /// The texts of the event an occurrence came from: the master's for [`Source::Rule`] and [`Source::Date`], the override's own for [`Source::Override`], each one the master's when the override has none.
    pub fn fields(&self, source: Source) -> Fields<'_> {
        let master = self.master();
        let part = match source {
            Source::Override(i) => self.parts.iter().filter(|p| p.id.is_some()).nth(i),
            _ => master,
        };
        let pick = |get: fn(&Part) -> &Option<String>| {
            part.and_then(|p| get(p).as_deref())
                .or_else(|| master.and_then(|m| get(m).as_deref()))
        };
        Fields {
            summary: pick(|p| &p.summary),
            location: pick(|p| &p.location),
            description: pick(|p| &p.description),
        }
    }

    /// Whether the object holds a series: a rule, dates, or overrides beside a master.
    pub fn repeats(&self) -> bool {
        self.master()
            .is_some_and(|m| m.rule.is_some() || !m.rdates.is_empty())
            || self.parts.iter().any(|p| p.id.is_some())
    }

    /// Expands the series of the object inside `bounds`. [`Error::NoMaster`] for an object with overrides only, [`Error::Start`] for a master without a readable `DTSTART`.
    pub fn expand<'s>(
        &'s self,
        zones: &Zones,
        device: &TzRule,
        bounds: Bounds,
    ) -> Result<Expanded<'s>, Error> {
        let part = self.master().ok_or(Error::NoMaster)?;
        let start = part
            .start
            .as_ref()
            .and_then(Raw::when)
            .ok_or(Error::Start)?;
        let mut unreadable = part.unreadable || self.overflow;
        let length = part.length(&start, zones, device).unwrap_or_else(|| {
            unreadable = true;
            Length::Secs(0)
        });
        let master = Master {
            start,
            length,
            rule: part.rule.as_deref(),
            exdates: part.exdates.iter().filter_map(Raw::when).collect(),
            rdates: part.rdates.iter().filter_map(Raw::when).collect(),
            unreadable,
        };
        let (mut overrides, mut skipped) = (Vec::new(), false);
        for part in self.parts.iter().filter(|p| p.id.is_some()) {
            let id = part.id.as_ref().and_then(Raw::when);
            let start = part.start.as_ref().map(Raw::when);
            let (Some(id), Some(Some(start))) = (id, start) else {
                skipped = true;
                continue;
            };
            overrides.push(Override {
                id,
                start,
                length: part.length(&start, zones, device).unwrap_or(length),
                cancelled: part.cancelled,
                future: part.future,
            });
        }
        let mut out = expand(&master, &overrides, zones, device, bounds)?;
        if skipped {
            out.repeat = super::Repeat::Outside(super::Outside::Syntax);
        }
        Ok(out)
    }
}
