// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The zones of one object : a `TZID` that names an IANA zone of `tzdb` maps to it; another is read from the object's `VTIMEZONE`.
//!
//! A `VTIMEZONE` is turned into a POSIX rule (`tz::parse`): the latest `STANDARD` and `DAYLIGHT` that repeat yearly without an end (`RRULE` of `BYMONTH` with one
//! `BYDAY` such as `-1SU` or `2SU`, or `BYDAY` and `BYSETPOS`) give the two transitions and the two offsets; a zone without such a pair is the fixed offset of its latest
//! observance (a country that dropped daylight saving keeps its old rules with `UNTIL`). A rule the reader cannot express (`BYMONTHDAY`, an `RDATE` list, an interval) falls back to
//! that fixed offset too: the offsets are right for the observance in force when the object was written, which is a deliberate limit, not a guess at the rule.
//! At most [`MAX_ZONES`] zones of at most [`MAX_TZID`] bytes are kept, the first ones; a later `TZID` is unknown to [`Zones::resolve`].

use super::value::{parse_local, parse_offset, Form, Local};
use super::{Comp, Property};
use crate::tz::{self, TzRule};
use crate::tzdb;

/// Zones kept from one object's `VTIMEZONE`s.
pub const MAX_ZONES: usize = 8;
/// Longest `TZID` kept.
pub const MAX_TZID: usize = 128;

/// The zones an object defines, beside the table of `tzdb`.
#[derive(Debug, Default, Clone)]
pub struct Zones {
    defined: Vec<(String, TzRule)>,
}

impl Zones {
    pub fn len(&self) -> usize {
        self.defined.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defined.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.defined.clear();
    }

    /// The rule of a `TZID`: first `tzdb` (a zone or alias name, or the globally unique form `/prefix/Europe/Berlin` with its prefix cut), then the `VTIMEZONE` the object defines
    /// (names compared without regard to case). `None` when neither knows it.
    pub fn resolve(&self, tzid: &str) -> Option<TzRule> {
        if let Some(rule) = known(tzid) {
            return Some(rule);
        }
        self.defined
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(tzid))
            .map(|(_, rule)| *rule)
    }

    fn add(&mut self, tzid: &str, rule: TzRule) {
        let room = self.defined.len() < MAX_ZONES;
        if room
            && !self
                .defined
                .iter()
                .any(|(id, _)| id.eq_ignore_ascii_case(tzid))
        {
            self.defined.push((tzid.to_owned(), rule));
        }
    }
}

fn known(tzid: &str) -> Option<TzRule> {
    if let Some(rule) = tzdb::lookup(tzid) {
        return Some(rule);
    }
    // RFC 5545 §3.2.19: a globally unique name starts with `/`, e.g. `/mozilla.org/20050126_1/Europe/Berlin`; the zone is the tail
    let mut rest = tzid.strip_prefix('/')?;
    while let Some((_, tail)) = rest.split_once('/') {
        if let Some(rule) = tzdb::lookup(tail) {
            return Some(rule);
        }
        rest = tail;
    }
    None
}

/// The yearly transition of an observance, `Mm.w.d` (week 5 is the last one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Yearly {
    month: u8,
    week: u8,
    weekday: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repeat {
    /// No `RRULE`: one onset.
    Once,
    /// Yearly, forever, in a form the rule table has.
    Forever(Yearly),
    /// Ends (`UNTIL`, `COUNT`) or is a form the reader does not express.
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Observance {
    start: Local,
    to: i32,
    repeat: Repeat,
}

/// The `VTIMEZONE` being read; nothing is kept of its other properties.
#[derive(Debug, Default)]
pub(super) struct Builder {
    in_zone: bool,
    tzid: String,
    tzid_ok: bool,
    parts: Part,
    standard: Option<Observance>,
    daylight: Option<Observance>,
    latest: Option<Observance>,
}

#[derive(Debug, Default)]
struct Part {
    open: Option<Comp>,
    start: Option<Local>,
    to: Option<i32>,
    from_seen: bool,
    repeat: Option<Repeat>,
}

impl Builder {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn begin(&mut self, comp: Comp) {
        match comp {
            Comp::Timezone => {
                self.reset();
                self.in_zone = true;
                self.tzid_ok = true;
            }
            Comp::Standard | Comp::Daylight if self.in_zone => {
                self.parts = Part {
                    open: Some(comp),
                    ..Part::default()
                };
            }
            _ => {}
        }
    }

    pub(super) fn property(&mut self, prop: &Property<'_>) {
        if !self.in_zone {
            return;
        }
        if prop.parent() == Comp::Timezone && prop.is("TZID") {
            if prop.value().len() > MAX_TZID || prop.value().is_empty() {
                self.tzid_ok = false;
            } else {
                prop.value().clone_into(&mut self.tzid);
            }
        } else if self.parts.open == Some(prop.parent()) {
            self.observance_property(prop);
        }
    }

    fn observance_property(&mut self, prop: &Property<'_>) {
        let part = &mut self.parts;
        if prop.is("DTSTART") {
            part.start = parse_local(prop.value())
                .filter(|(_, f)| *f == Form::Floating)
                .map(|(l, _)| l);
        } else if prop.is("TZOFFSETTO") {
            part.to = parse_offset(prop.value());
        } else if prop.is("TZOFFSETFROM") {
            part.from_seen = parse_offset(prop.value()).is_some();
        } else if prop.is("RRULE") {
            part.repeat = Some(parse_rule(prop.value()));
        } else if prop.is("RDATE") && part.repeat.is_none() {
            part.repeat = Some(Repeat::Other);
        }
    }

    pub(super) fn end(&mut self, comp: Comp, zones: &mut Zones) {
        match comp {
            Comp::Standard | Comp::Daylight if self.in_zone && self.parts.open == Some(comp) => {
                self.close_observance(comp);
            }
            Comp::Timezone if self.in_zone => {
                if self.tzid_ok && !self.tzid.is_empty() {
                    if let Some(rule) = self.rule() {
                        zones.add(&self.tzid, rule);
                    }
                }
                self.reset();
            }
            _ => {}
        }
    }

    fn close_observance(&mut self, comp: Comp) {
        let part = std::mem::take(&mut self.parts);
        let (Some(start), Some(to), true) = (part.start, part.to, part.from_seen) else {
            return;
        };
        let repeat = part.repeat.unwrap_or(Repeat::Once);
        let obs = Observance { start, to, repeat };
        let later = |a: &Option<Observance>| a.as_ref().is_none_or(|old| old.start <= start);
        if later(&self.latest) {
            self.latest = Some(obs);
        }
        let slot = if comp == Comp::Standard {
            &mut self.standard
        } else {
            &mut self.daylight
        };
        if matches!(repeat, Repeat::Forever(_)) && later(slot) {
            *slot = Some(obs);
        }
    }

    fn rule(&self) -> Option<TzRule> {
        let text = match (&self.standard, &self.daylight) {
            (Some(std), Some(dst)) => posix_pair(std, dst)?,
            _ => {
                let latest = self.latest.as_ref()?;
                format!("<{}>{}", name(latest.to), posix_offset(latest.to)?)
            }
        };
        tz::parse(&text).ok()
    }
}

/// `RRULE` of a `STANDARD` or `DAYLIGHT`: forever and yearly, in the forms the rule table has, else [`Repeat::Other`].
fn parse_rule(value: &str) -> Repeat {
    let (mut yearly, mut month, mut byday, mut setpos) = (false, None, None, None);
    for part in value.split(';') {
        let Some((key, val)) = part.split_once('=') else {
            return Repeat::Other;
        };
        match key.to_ascii_uppercase().as_str() {
            "FREQ" => yearly = val.eq_ignore_ascii_case("YEARLY"),
            "INTERVAL" if val != "1" => return Repeat::Other,
            "BYMONTH" => month = val.parse::<u8>().ok().filter(|m| (1..=12).contains(m)),
            "BYDAY" => byday = parse_byday(val),
            "BYSETPOS" => setpos = val.parse::<i8>().ok(),
            "INTERVAL" | "WKST" => {}
            _ => return Repeat::Other, // UNTIL, COUNT, BYMONTHDAY, ...
        }
    }
    let (Some(month), Some((ordinal, weekday)), true) = (month, byday, yearly) else {
        return Repeat::Other;
    };
    let ordinal = match (ordinal, setpos) {
        (Some(n), None) | (None, Some(n)) => n,
        _ => return Repeat::Other,
    };
    let week = match ordinal {
        1..=4 => ordinal as u8, // in range by the match
        -1 => 5,
        _ => return Repeat::Other,
    };
    Repeat::Forever(Yearly {
        month,
        week,
        weekday,
    })
}

/// One `BYDAY` day with its optional ordinal (`-1SU`, `2SU`, `SU`); a list is not one.
fn parse_byday(val: &str) -> Option<(Option<i8>, u8)> {
    let at = val.len().checked_sub(2)?;
    let (num, day) = (val.get(..at)?, val.get(at..)?);
    let weekday = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"]
        .iter()
        .position(|d| d.eq_ignore_ascii_case(day))? as u8; // under 7
    if num.is_empty() {
        return Some((None, weekday));
    }
    num.parse::<i8>().ok().map(|n| (Some(n), weekday))
}

fn name(east: i32) -> String {
    let (sign, abs) = if east < 0 { ('-', -east) } else { ('+', east) };
    let (h, m, s) = (abs / 3600, abs % 3600 / 60, abs % 60);
    if s == 0 {
        format!("{sign}{h:02}{m:02}")
    } else {
        format!("{sign}{h:02}{m:02}{s:02}")
    }
}

/// A POSIX offset (west of UTC is positive); `None` over 24 hours.
fn posix_offset(east: i32) -> Option<String> {
    if east.abs() > 24 * 3600 {
        return None;
    }
    let west = -east;
    let abs = west.abs();
    let sign = if west < 0 { "-" } else { "" };
    Some(format!(
        "{sign}{}:{:02}:{:02}",
        abs / 3600,
        abs % 3600 / 60,
        abs % 60
    ))
}

fn transition(obs: &Observance, at: &Yearly) -> String {
    let secs = obs.start.secs_of_day();
    format!(
        "M{}.{}.{}/{}:{:02}:{:02}",
        at.month,
        at.week,
        at.weekday,
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn posix_pair(std: &Observance, dst: &Observance) -> Option<String> {
    let (Repeat::Forever(into_std), Repeat::Forever(into_dst)) = (std.repeat, dst.repeat) else {
        return None;
    };
    Some(format!(
        "<{}>{}<{}>{},{},{}",
        name(std.to),
        posix_offset(std.to)?,
        name(dst.to),
        posix_offset(dst.to)?,
        transition(dst, &into_dst),
        transition(std, &into_std),
    ))
}
