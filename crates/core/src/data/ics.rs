// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An event as iCalendar:
//! `VCALENDAR` with `VEVENT`s and the `VTIMEZONE` of the zone they are told in.
//!
//! The parts are separate functions so that the week's or month's file writes one
//! [`begin`], a [`timezone`] for each zone its events use, an [`event`] for each and one
//! [`finish`]; [`file`] is the single event. Every value is TEXT-escaped (`\\`, `\;`, `\,`, a
//! line break as `\n`, other control characters dropped) and every line is folded at 75 octets
//! on a character boundary. An event has no series (only a task repeats), so there
//! is never an `RRULE` in a `VEVENT`: the page exports exactly the event it shows.
//!
//! **Zones.** A time is told in the zone the event was meant in (`EventRow::zone`), else the
//! device's zone, else UTC (`...Z`). The `VTIMEZONE` is built from the zone's POSIX rule in
//! `tzdb.rs`: one `STANDARD` and one `DAYLIGHT` with a yearly `RRULE`, or one `STANDARD` for a
//! fixed offset. A transition whose time is not inside its day (`M3.5.0/-1`, `M10.5.4/24`, `/50`)
//! has no yearly rule of its own, so its onsets are listed (`RDATE`) for the years asked for.
//!
//! `Item` with `Item::of_row`, `Zone`, `zone_of`, `years`, and the parts `begin`, `timezone` (a `VTIMEZONE`
//! from the zone's POSIX rule: `RRULE`, or `RDATE` for a transition outside its day), `event` (one `VEVENT`,
//! `VALARM`s), `finish` and `file` (one event); `text` is the TEXT escape, lines fold at 75 octets.

use std::ops::RangeInclusive;

use crate::agenda::journal::{EndRow, EventRow, ReminderRow, ReminderSpecRow};
use crate::date::{to_utc, CivilDate, Clock};
use crate::settings::ZoneName;
use crate::text::ical::write::fold;
use crate::time::UnixSecs;
use crate::tz::{Transition, TzRule, UTC};
use crate::tzdb;

#[cfg(test)]
mod tests;

const EOL: &str = "\r\n";
const DAY: i64 = 86_400;
/// A whole day in the seconds of a transition time.
const DAY_SECS: i32 = 86_400;
const WEEKDAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

/// What an event file says of one event; borrowed from a row or from the page's form.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    pub id: u32,
    /// When the event was made: with the id it keeps the `UID` unique over a reset.
    pub created: i64,
    /// When it last changed: the `DTSTAMP`, so a re-imported file is newer than the old one.
    pub changed: i64,
    pub title: &'a str,
    pub start_date: Option<&'a str>,
    pub start_time: Option<&'a str>,
    pub zone: Option<&'a str>,
    pub end: &'a EndRow,
    pub place: &'a str,
    pub people: &'a [String],
    pub notes: &'a str,
    pub reminders: &'a [ReminderRow],
}

impl<'a> Item<'a> {
    pub fn of_row(row: &'a EventRow) -> Item<'a> {
        Item {
            id: row.id,
            created: row.created,
            changed: row.changed,
            title: &row.title,
            start_date: row.start_date.as_deref(),
            start_time: row.start_time.as_deref(),
            zone: row.zone.as_deref(),
            end: &row.end,
            place: &row.place,
            people: &row.people,
            notes: &row.notes,
            reminders: &row.reminders,
        }
    }

    /// The start; `None` for an undated event (it has no place in a calendar) or an unreadable one.
    fn start(&self) -> Option<(CivilDate, Option<Clock>)> {
        let date = CivilDate::parse(self.start_date?)?;
        let clock = match self.start_time {
            Some(time) => Some(Clock::parse(time)?),
            None => None,
        };
        Some((date, clock))
    }

    /// A dated event: the only kind a file can hold.
    pub fn dated(&self) -> bool {
        self.start().is_some()
    }

    /// A dated event with a time of day: the only kind that needs its zone told.
    pub fn timed(&self) -> bool {
        self.start().is_some_and(|(_, clock)| clock.is_some())
    }
}

/// Where the times of an event are told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// `...Z`, no `VTIMEZONE`.
    Utc,
    /// A canonical name of `tzdb.rs`, a `TZID` with its `VTIMEZONE`.
    Named(&'static str),
}

impl Zone {
    pub(crate) fn named(name: &str) -> Option<Zone> {
        if name == "UTC" {
            return Some(Zone::Utc);
        }
        tzdb::canonical(name).map(Zone::Named)
    }

    pub(crate) fn rule(self) -> TzRule {
        match self {
            Zone::Utc => UTC,
            Zone::Named(name) => tzdb::lookup(name).unwrap_or(UTC),
        }
    }
}

/// The zone an event is told in: its own, else the device's, else UTC.
pub fn zone_of(item: &Item<'_>, device: Option<ZoneName>) -> Zone {
    item.zone
        .and_then(Zone::named)
        .or_else(|| device.map(|zone| Zone::Named(zone.as_str())))
        .unwrap_or(Zone::Utc)
}

/// The years a `VTIMEZONE` must be right for to serve this event: its start's, and one each side.
pub fn years(item: &Item<'_>) -> RangeInclusive<i64> {
    let year = item
        .start()
        .map_or(1970, |(date, _)| i64::from(date.year()));
    year - 1..=year + 1
}

/// The whole file of one event; `None` for an undated one.
pub fn file(item: &Item<'_>, host: &str, device: Option<ZoneName>) -> Option<String> {
    if !item.dated() {
        return None;
    }
    let zone = zone_of(item, device);
    let mut out = String::new();
    begin(&mut out);
    if item.timed() {
        timezone(&mut out, zone, years(item));
    }
    if !event(&mut out, item, host, zone) {
        return None;
    }
    finish(&mut out);
    Some(out)
}

/// The opening of a calendar.
pub fn begin(out: &mut String) {
    line(out, "BEGIN:VCALENDAR");
    line(out, "VERSION:2.0");
    line(out, "PRODID:-//microNOTA//NOTA//EN");
    line(out, "CALSCALE:GREGORIAN");
}

/// The end of a calendar.
pub fn finish(out: &mut String) {
    line(out, "END:VCALENDAR");
}

/// One `VEVENT`; `false` (and nothing written) for an undated event.
pub fn event(out: &mut String, item: &Item<'_>, host: &str, zone: Zone) -> bool {
    let Some((date, clock)) = item.start() else {
        return false;
    };
    line(out, "BEGIN:VEVENT");
    prop(
        out,
        "UID",
        &format!("{:x}-e{}@{host}", item.created.max(0), item.id),
    );
    line(
        out,
        &format!(
            "DTSTAMP:{}",
            utc_stamp(UnixSecs::new(item.changed)).unwrap_or_default()
        ),
    );
    let tell = Tell {
        zone,
        clock: clock.is_some(),
    };
    line(out, &format!("DTSTART{}", tell.value((date, clock))));
    if let Some(end) = end_of(item, date, clock) {
        line(out, &format!("DTEND{}", tell.value(end)));
    }
    prop(out, "SUMMARY", item.title);
    if !item.place.is_empty() {
        prop(out, "LOCATION", item.place);
    }
    let description = description_of(item);
    if !description.is_empty() {
        prop(out, "DESCRIPTION", &description);
    }
    for reminder in item.reminders {
        alarm(out, item.title, reminder, zone);
    }
    line(out, "END:VEVENT");
    true
}

/// The `VTIMEZONE` of a named zone, right for `years` (nothing for UTC).
pub fn timezone(out: &mut String, zone: Zone, years: RangeInclusive<i64>) {
    let Zone::Named(name) = zone else {
        return;
    };
    let rule = zone.rule();
    line(out, "BEGIN:VTIMEZONE");
    line(out, &format!("TZID:{name}"));
    match rule.daylight() {
        None => {
            let east = rule.std_east_secs();
            observance(out, "STANDARD", (east, east), None, &years);
        }
        Some(dst) => {
            let std = rule.std_east_secs();
            observance(
                out,
                "STANDARD",
                (dst.east_secs, std),
                Some(&dst.end),
                &years,
            );
            observance(
                out,
                "DAYLIGHT",
                (std, dst.east_secs),
                Some(&dst.start),
                &years,
            );
        }
    }
    line(out, "END:VTIMEZONE");
}

/// One `STANDARD` or `DAYLIGHT`: from the offset in force before `onset` to the one after it.
fn observance(
    out: &mut String,
    kind: &str,
    (from, to): (i32, i32),
    onset: Option<&Transition>,
    years: &RangeInclusive<i64>,
) {
    line(out, &format!("BEGIN:{kind}"));
    let mut rest = Vec::new();
    let first = match onset {
        None => wall_stamp(0),
        Some(t) if (0..DAY_SECS).contains(&t.time_secs()) => wall_stamp(t.wall_secs(1970)),
        Some(t) => {
            let mut stamps = years
                .clone()
                .filter(|year| *year >= 1970)
                .map(|year| wall_stamp(t.wall_secs(year)));
            let first = stamps.next().unwrap_or_default();
            rest.extend(stamps);
            first
        }
    };
    line(out, &format!("DTSTART:{first}"));
    line(out, &format!("TZOFFSETFROM:{}", offset_text(from)));
    line(out, &format!("TZOFFSETTO:{}", offset_text(to)));
    if let Some(t) = onset.filter(|t| (0..DAY_SECS).contains(&t.time_secs())) {
        let nth = if t.week() == 5 {
            -1
        } else {
            i32::from(t.week())
        };
        line(
            out,
            &format!(
                "RRULE:FREQ=YEARLY;BYMONTH={};BYDAY={nth}{}",
                t.month(),
                WEEKDAYS[usize::from(t.weekday()) % 7]
            ),
        );
    }
    if !rest.is_empty() {
        line(out, &format!("RDATE:{}", rest.join(",")));
    }
    line(out, &format!("END:{kind}"));
}

/// `+0100`, or `+053000` when the offset has seconds.
fn offset_text(east_secs: i32) -> String {
    let sign = if east_secs < 0 { '-' } else { '+' };
    let secs = east_secs.unsigned_abs();
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if s == 0 {
        format!("{sign}{h:02}{m:02}")
    } else {
        format!("{sign}{h:02}{m:02}{s:02}")
    }
}

/// How a start or end is told: `;TZID=…:wall`, `;VALUE=DATE:day` or `:wallZ`.
struct Tell {
    zone: Zone,
    clock: bool,
}

impl Tell {
    fn value(&self, (date, clock): (CivilDate, Option<Clock>)) -> String {
        match (self.clock, self.zone) {
            (false, _) => format!(";VALUE=DATE:{}", day_stamp(date)),
            (true, Zone::Utc) => format!(":{}Z", local_stamp(date, clock)),
            (true, Zone::Named(name)) => format!(";TZID={name}:{}", local_stamp(date, clock)),
        }
    }
}

type Wall = (CivilDate, Option<Clock>);

/// The end, told like the start. A point has none (an end must be after the start); an all-day
/// event ends on the morning after its last day; a timed one with a date only ends at the day's
/// end, as the calendar draws it.
fn end_of(item: &Item<'_>, date: CivilDate, clock: Option<Clock>) -> Option<Wall> {
    let Some(clock) = clock else {
        let last = match item.end {
            EndRow::Until { date: until, .. } => CivilDate::parse(until).filter(|u| *u > date),
            _ => None,
        };
        return Some((last.unwrap_or(date).add_days(1)?, None));
    };
    match item.end {
        EndRow::Point => None,
        EndRow::Length(minutes) => {
            let total = date.days() * DAY + clock.secs_of_day() + i64::from(*minutes) * 60;
            let day = CivilDate::from_days(total.div_euclid(DAY))?;
            let secs = u32::try_from(total.rem_euclid(DAY)).ok()?;
            let clock = Clock::new(
                u8::try_from(secs / 3600).ok()?,
                u8::try_from(secs % 3600 / 60).ok()?,
            )?;
            Some((day, Some(clock)))
        }
        EndRow::Until { date: until, time } => {
            let until = CivilDate::parse(until)?;
            match time.as_deref().map(Clock::parse) {
                Some(time) => Some((until, Some(time?))),
                None => Some((until.add_days(1)?, Clock::new(0, 0))),
            }
        }
    }
}

/// The notes, then the people on a line of their own.
fn description_of(item: &Item<'_>) -> String {
    let mut text = item.notes.to_owned();
    if !item.people.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("People: ");
        text.push_str(&item.people.join(", "));
    }
    text
}

/// One `VALARM`: a relative trigger before the start, or an absolute one in UTC. A reminder that
/// cannot be told (no clock, a date that does not exist) is left out.
fn alarm(out: &mut String, title: &str, reminder: &ReminderRow, zone: Zone) {
    let trigger = match &reminder.spec {
        ReminderSpecRow::Before(0) => "TRIGGER:PT0M".to_owned(),
        ReminderSpecRow::Before(minutes) => format!("TRIGGER:-PT{minutes}M"),
        ReminderSpecRow::At(when) => {
            let (Some(date), Some(Ok(clock))) = (
                CivilDate::parse(&when.date),
                when.time.as_deref().map(|t| Clock::parse(t).ok_or(())),
            ) else {
                return;
            };
            let rule = Zone::named(&when.zone).unwrap_or(zone).rule();
            let Some(stamp) = utc_stamp(to_utc(date, Some(clock), &rule)) else {
                return;
            };
            format!("TRIGGER;VALUE=DATE-TIME:{stamp}")
        }
    };
    line(out, "BEGIN:VALARM");
    line(out, &trigger);
    line(out, "ACTION:DISPLAY");
    prop(out, "DESCRIPTION", title);
    line(out, "END:VALARM");
}

pub(crate) fn day_stamp(date: CivilDate) -> String {
    format!("{:04}{:02}{:02}", date.year(), date.month(), date.day())
}

pub(crate) fn local_stamp(date: CivilDate, clock: Option<Clock>) -> String {
    let (hour, minute) = clock.map_or((0, 0), |c| (c.hour(), c.minute()));
    format!("{}T{hour:02}{minute:02}00", day_stamp(date))
}

/// `YYYYMMDDTHHMMSS` of wall-clock seconds read as if UTC.
fn wall_stamp(wall: i64) -> String {
    let Some(date) = CivilDate::from_days(wall.div_euclid(DAY)) else {
        return "19700101T000000".to_owned();
    };
    let secs = wall.rem_euclid(DAY);
    format!(
        "{}T{:02}{:02}{:02}",
        day_stamp(date),
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// `YYYYMMDDTHHMMSSZ`; `None` outside 1970 … 9999.
pub(crate) fn utc_stamp(at: UnixSecs) -> Option<String> {
    let t = UTC.local_from_utc(at)?;
    Some(format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    ))
}

/// A TEXT value (RFC 5545 §3.3.11): backslash, semicolon and comma escaped, a line break as `\n`,
/// every other control character but the tab dropped.
pub fn text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// `NAME:` and an escaped value, folded.
fn prop(out: &mut String, name: &str, value: &str) {
    line(out, &format!("{name}:{}", text(value)));
}

/// One content line: folded at 75 octets without splitting a character, ended by CRLF. A
/// continuation line starts with a space, which counts.
fn line(out: &mut String, content: &str) {
    fold(out, content, EOL);
}
