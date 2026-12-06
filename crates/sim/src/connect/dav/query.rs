// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `calendar-query` report of `FakeDav`: the objects whose events touch a time range. A real server expands a series; this
//! one approximates it: a series with no end touches every range after its start, one with `UNTIL` or `COUNT` up to its last
//! start (a month is 30 days, a year 365), an override or a single event by its own start and end. A floating time is UTC.

use nota_core::date::{self, CivilDate, Clock};
use nota_core::tz::{TzRule, UTC};
use nota_core::tzdb;

use super::store::unfold;

/// The time range of a filter, in UTC seconds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Range {
    pub start: i64,
    pub end: i64,
}

/// `YYYYMMDDTHHMMSSZ` (or a date) of the range's attributes.
pub(super) fn instant(text: &str) -> Option<i64> {
    value(text, &UTC).map(|(at, _)| at)
}

/// A property value as seconds since the epoch, and whether it is a date alone.
fn value(text: &str, rule: &TzRule) -> Option<(i64, bool)> {
    let text = text.trim().trim_end_matches('Z');
    let (day, time) = match text.split_once('T') {
        Some((day, time)) => (day, Some(time)),
        None => (text, None),
    };
    let date = CivilDate::new(
        day.get(0..4)?.parse().ok()?,
        day.get(4..6)?.parse().ok()?,
        day.get(6..8)?.parse().ok()?,
    )?;
    let clock = match time {
        Some(time) => Some(Clock::new(
            time.get(0..2)?.parse().ok()?,
            time.get(2..4)?.parse().ok()?,
        )?),
        None => None,
    };
    Some((date::to_utc(date, clock, rule).get(), time.is_none()))
}

#[derive(Default)]
struct Event {
    start: Option<(i64, bool)>,
    end: Option<i64>,
    rule: Option<String>,
}

/// Whether any event of the object touches the range.
pub(super) fn touches(data: &str, range: Range) -> bool {
    let mut event: Option<Event> = None;
    for line in unfold(data) {
        let upper = line.to_ascii_uppercase();
        if upper == "BEGIN:VEVENT" {
            event = Some(Event::default());
        } else if upper == "END:VEVENT" {
            if event.take().is_some_and(|e| e.touches(range)) {
                return true;
            }
        } else if let (Some(e), Some((head, text))) = (event.as_mut(), line.split_once(':')) {
            let mut parts = head.split(';');
            let name = parts.next().unwrap_or_default().to_ascii_uppercase();
            let zone = parts
                .find_map(|p| p.strip_prefix("TZID="))
                .and_then(tzdb::lookup)
                .unwrap_or(UTC);
            match name.as_str() {
                "DTSTART" => e.start = value(text, &zone),
                "DTEND" => e.end = value(text, &zone).map(|(at, _)| at),
                "RRULE" => e.rule = Some(text.to_owned()),
                _ => {}
            }
        }
    }
    false
}

impl Event {
    fn touches(&self, range: Range) -> bool {
        let Some((start, day)) = self.start else {
            return false;
        };
        let length = self
            .end
            .map_or(if day { 86_400 } else { 0 }, |end| (end - start).max(0));
        let last = match &self.rule {
            None => start,
            Some(rule) => match last_start(rule, start) {
                Some(last) => last,
                None => return start < range.end,
            },
        };
        start < range.end && (last + length > range.start || last >= range.start)
    }
}

/// The start of the last instance of a series that ends, `None` for one that does not.
fn last_start(rule: &str, start: i64) -> Option<i64> {
    let part = |key: &str| {
        rule.split(';')
            .find_map(|p| p.strip_prefix(key).and_then(|p| p.strip_prefix('=')))
    };
    if let Some(until) = part("UNTIL") {
        return value(until, &UTC).map(|(at, _)| at);
    }
    let count: i64 = part("COUNT")?.parse().ok()?;
    let every: i64 = part("INTERVAL").and_then(|n| n.parse().ok()).unwrap_or(1);
    let step = match part("FREQ")? {
        "DAILY" => 86_400,
        "WEEKLY" => 7 * 86_400,
        "MONTHLY" => 30 * 86_400,
        _ => 365 * 86_400,
    };
    Some(start + (count - 1).max(0) * every * step)
}
