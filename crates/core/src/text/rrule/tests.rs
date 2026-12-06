// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The expander: RFC 5545's examples and a table from python-dateutil (`tests/fixtures/rrule/`), zones across the clock change, bounds
//! and caps, overrides, the rules outside the subset, the series of real objects, and properties against an independent day-by-day oracle.

use super::*;
use crate::text::ical::{parse_local, Zones};
use crate::tzdb;

mod dst;
mod fixtures;
mod outside;
mod overrides;
mod props;
mod series;

pub(super) fn zone(name: &str) -> TzRule {
    tzdb::lookup(name).unwrap()
}

pub(super) fn day(text: &str) -> CivilDate {
    parse_local(text).unwrap().0.date().unwrap()
}

/// One override of a [`Case`], in the case's zone.
pub(super) struct Ov {
    pub id: &'static str,
    pub start: &'static str,
    pub length: Length,
    pub cancelled: bool,
    pub future: bool,
}

impl Ov {
    pub fn moved(id: &'static str, start: &'static str, length: Length) -> Ov {
        Ov {
            id,
            start,
            length,
            cancelled: false,
            future: false,
        }
    }

    pub fn cancelled(id: &'static str) -> Ov {
        Ov {
            cancelled: true,
            ..Ov::moved(id, id, Length::Secs(0))
        }
    }
}

/// A series written the way a test reads it.
pub(super) struct Case {
    start: String,
    tzid: Option<&'static str>,
    rule: Option<String>,
    length: Length,
    ex: Vec<String>,
    rd: Vec<String>,
    over: Vec<Ov>,
}

impl Case {
    pub fn new(start: &str) -> Case {
        let all_day = !start.contains('T');
        Case {
            start: start.to_owned(),
            tzid: None,
            rule: None,
            length: if all_day {
                Length::Days(1)
            } else {
                Length::Secs(3600)
            },
            ex: Vec::new(),
            rd: Vec::new(),
            over: Vec::new(),
        }
    }

    pub fn tz(mut self, id: &'static str) -> Case {
        self.tzid = Some(id);
        self
    }

    pub fn rule(mut self, rule: &str) -> Case {
        self.rule = Some(rule.to_owned());
        self
    }

    pub fn len(mut self, length: Length) -> Case {
        self.length = length;
        self
    }

    pub fn ex(mut self, value: &str) -> Case {
        self.ex.push(value.to_owned());
        self
    }

    pub fn rd(mut self, value: &str) -> Case {
        self.rd.push(value.to_owned());
        self
    }

    pub fn over(mut self, o: Ov) -> Case {
        self.over.push(o);
        self
    }

    pub fn run(&self, from: &str, to: &str) -> Result<Expanded<'_>, Error> {
        self.run_in(&crate::tz::UTC, from, to)
    }

    pub fn run_in(&self, device: &TzRule, from: &str, to: &str) -> Result<Expanded<'_>, Error> {
        let tz = self.tzid;
        let master = Master {
            start: when(&self.start, tz),
            length: self.length,
            rule: self.rule.as_deref(),
            exdates: self.ex.iter().map(|v| when(v, tz)).collect(),
            rdates: self.rd.iter().map(|v| when(v, tz)).collect(),
            unreadable: false,
        };
        let overrides: Vec<Override> = self
            .over
            .iter()
            .map(|o| Override {
                id: when(o.id, tz),
                start: when(o.start, tz),
                length: o.length,
                cancelled: o.cancelled,
                future: o.future,
            })
            .collect();
        let bounds = Bounds::new(day(from), day(to));
        expand(&master, &overrides, &Zones::default(), device, bounds)
    }
}

/// A date or time of the case; a UTC time or a day takes no zone.
pub(super) fn when<'a>(value: &'a str, tzid: Option<&'a str>) -> When<'a> {
    let own = tzid.filter(|_| value.contains('T') && !value.ends_with('Z'));
    When::parse(value, None, own).unwrap()
}

/// The ids (the original starts) of the occurrences.
pub(super) fn ids<'a>(x: &'a Expanded) -> Vec<&'a str> {
    x.occurrences.iter().map(|o| o.id.as_str()).collect()
}

/// The dates of the ids, `YYYYMMDD`.
pub(super) fn dates(x: &Expanded) -> Vec<String> {
    x.occurrences.iter().map(|o| o.id[..8].to_owned()).collect()
}

/// An instant from UTC fields.
pub(super) fn utc(y: i64, m: u8, d: u8, h: i64, min: i64) -> UnixSecs {
    UnixSecs::new(days_from_civil(y, m, d) * DAY + h * 3600 + min * 60)
}

#[test]
fn the_bounds_with_slack_reach_a_week_further() {
    let b = Bounds::new(day("20261101"), day("20270130")).with_slack();
    assert_eq!((b.from, b.to), (day("20261101"), day("20270206")));
    let late = Bounds::new(day("99991201"), day("99991231")).with_slack();
    assert_eq!(late.to, day("99991231"), "no date past the last one");
}

#[test]
fn a_length_is_the_difference_of_the_ends() {
    let (zones, device) = (Zones::default(), crate::tz::UTC);
    let between = |a, b| Length::between(&when(a, None), &when(b, None), &zones, &device);
    assert_eq!(
        between("20261102", "20261105"),
        Some(Length::Days(3)),
        "days between two days"
    );
    assert_eq!(
        between("20261102T090000", "20261102T103000"),
        Some(Length::Secs(5400))
    );
    assert_eq!(
        between("20261102T090000", "20261102T080000"),
        Some(Length::Secs(0)),
        "an end before the start is nothing"
    );
    assert_eq!(between("20261102", "20261102T080000"), None);
    let ny = When::parse("20261102T090000", None, Some("America/New_York")).unwrap();
    let utc = When::parse("20261102T150000Z", None, None).unwrap();
    assert_eq!(
        Length::between(&ny, &utc, &zones, &device),
        Some(Length::Secs(3600)),
        "zones are compared as instants (EST is UTC-5)"
    );
    let unknown = When::parse("20261102T090000", None, Some("Mars/Olympus")).unwrap();
    assert_eq!(Length::between(&unknown, &utc, &zones, &device), None);
    assert_eq!(Length::of_duration(5400, false), Length::Secs(5400));
    assert_eq!(
        Length::of_duration(0, true),
        Length::Days(0),
        "no length is no length"
    );
    assert_eq!(Length::of_duration(90_000, true), Length::Days(2));
}
