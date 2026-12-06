// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The iCalendar writer: [`Ours`] is what the device owns of one event or task and [`create`] writes it as a
//! new object. Lines fold at 75 octets on a character boundary ([`fold`]), values are escaped as the page's `.ics` export escapes them (`data::ics::text`), the break style is the caller's.
//!
//! **Only §6.9's fields are ever written** (title, notes, place, start, end or length, due, priority, tags, done and when, the device's own reminders): there is no field for people, so an
//! `ATTENDEE` or `ORGANIZER` cannot be produced from here. A reminder is a `VALARM` that carries the marker property `X-NOTA`, which is how a later splice tells it from the other side's.
//! `Debug` of [`Ours`] prints sizes, never text.

use std::fmt;

use super::value::{self, When};
use super::{Comp, Property};
use crate::connect::apply::fold::caldav_priority_to;
use crate::data::ics::{self, Zone};
use crate::date::{CivilDate, Clock};
use crate::time::UnixSecs;

/// The longest content line, without its line break (RFC 5545 §3.1).
const LINE_MAX: usize = 75;
/// The break the writer uses when the object it writes into has none to copy.
pub const CRLF: &str = "\r\n";
/// The property that marks a `VALARM` as the device's own.
pub const MARKER: &str = "X-NOTA";
/// The description of an alarm of an item without a title (`DISPLAY` needs one).
const ALARM_TEXT: &str = "Reminder";

/// `content` as one logical line folded at 75 octets without splitting a character, every physical line ended by `eol` (a continuation starts with a space, which counts).
pub fn fold(out: &mut String, content: &str, eol: &str) {
    let mut room = LINE_MAX;
    for c in content.chars() {
        if c.len_utf8() > room {
            out.push_str(eol);
            out.push(' ');
            room = LINE_MAX - 1;
        }
        out.push(c);
        room -= c.len_utf8();
    }
    out.push_str(eol);
}

/// [`fold`] without the break after the last physical line.
pub(super) fn folded(content: &str, eol: &str) -> String {
    let mut out = String::with_capacity(content.len() + content.len() / LINE_MAX * 3 + 2);
    fold(&mut out, content, eol);
    out.truncate(out.len() - eol.len());
    out
}

/// What the object is: an event (`VEVENT`) or a task (`VTODO`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Event,
    Todo,
}

impl Kind {
    pub(super) fn comp(self) -> Comp {
        match self {
            Kind::Event => Comp::Event,
            Kind::Todo => Comp::Todo,
        }
    }

    pub(super) fn word(self) -> &'static str {
        match self {
            Kind::Event => "VEVENT",
            Kind::Todo => "VTODO",
        }
    }
}

/// A day, or a time of day in a zone (`Zone::Utc` is told as `...Z`, a named zone with `TZID` and a `VTIMEZONE` the splice adds when the object has none). Without a `clock` the zone does not matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    pub date: CivilDate,
    pub clock: Option<Clock>,
    pub zone: Zone,
}

impl Time {
    pub fn day(date: CivilDate) -> Time {
        Time {
            date,
            clock: None,
            zone: Zone::Utc,
        }
    }

    pub fn at(date: CivilDate, clock: Clock, zone: Zone) -> Time {
        Time {
            date,
            clock: Some(clock),
            zone,
        }
    }

    /// The instant, `None` for a day.
    pub(super) fn instant(&self) -> Option<UnixSecs> {
        self.clock?;
        Some(crate::date::to_utc(
            self.date,
            self.clock,
            &self.zone.rule(),
        ))
    }

    /// `NAME[;VALUE=DATE|;TZID=zone]:value`, the form `DTSTART`, `DUE`, `EXDATE` and `RECURRENCE-ID` take.
    pub(super) fn line(&self, name: &str) -> String {
        match (self.clock, self.zone) {
            (None, _) => format!("{name};VALUE=DATE:{}", ics::day_stamp(self.date)),
            (Some(_), Zone::Utc) => {
                format!("{name}:{}Z", ics::local_stamp(self.date, self.clock))
            }
            (Some(_), Zone::Named(zone)) => {
                format!(
                    "{name};TZID={zone}:{}",
                    ics::local_stamp(self.date, self.clock)
                )
            }
        }
    }

    /// Whether `when` (a stored time) is this one: a day equals the same day; a time equals the same instant, whatever its zone is called (a floating time is nobody's: it never equals).
    pub(super) fn equals(&self, when: &When<'_>, zones: &super::Zones) -> bool {
        match (self.clock, when) {
            (None, When::Date(l)) => l.date() == Some(self.date),
            (Some(_), _) => {
                let ours = self.instant();
                ours.is_some()
                    && ours == when.instant(zones, &crate::tz::UTC)
                    && !matches!(when, When::Floating(_))
            }
            _ => false,
        }
    }
}

/// How an event ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// A point: no `DTEND` and no `DURATION`.
    None,
    At(Time),
    /// This many minutes after the start (`DURATION`); the other side's zone for an end the device cannot state in the start's.
    Length(u32),
}

/// A reminder of the device's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alarm {
    /// This many minutes before the start (or the due time).
    Before(u32),
    At(UnixSecs),
}

/// The fields of one event or task the device owns. An empty text and `None` mean "none": the splice removes the property.
#[derive(Clone)]
pub struct Ours<'a> {
    pub kind: Kind,
    pub title: &'a str,
    pub notes: &'a str,
    /// Events.
    pub place: &'a str,
    /// Events: required.
    pub start: Option<Time>,
    /// Events.
    pub end: End,
    /// Tasks.
    pub due: Option<Time>,
    /// The device's 0 to 5, mapped by the CalDAV table (tasks).
    pub priority: u8,
    pub tags: &'a [String],
    /// The device's own reminders only (the other side's stay as they are).
    pub alarms: &'a [Alarm],
    /// Tasks.
    pub done: bool,
    /// Tasks: when it was done, where the other side keeps the time.
    pub done_at: Option<UnixSecs>,
}

impl fmt::Debug for Ours<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Ours({:?}, {} B, {} tags, {} alarms)",
            self.kind,
            self.title.len() + self.notes.len() + self.place.len(),
            self.tags.len(),
            self.alarms.len()
        )
    }
}

/// Why nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The stored object is not a readable object.
    Read(super::Error),
    /// The object has no component of that kind (or occurrence) to change.
    NoTarget,
    /// An event without a start.
    NoStart,
    /// A time that cannot be told (outside 1970 to 9999), or an object that would pass `K_CONN_ITEM_MAX`.
    Unwritable,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Read(_) => "the stored object cannot be read",
            Error::NoTarget => "the stored object has nothing of that kind to change",
            Error::NoStart => "an event needs a start",
            Error::Unwritable => "the object cannot be written",
        })
    }
}

impl std::error::Error for Error {}

/// The properties the device writes, which are the ones the splice may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Name {
    Summary,
    Description,
    Location,
    DtStart,
    DtEnd,
    Duration,
    Due,
    Priority,
    Categories,
    Status,
    Completed,
    Percent,
    Sequence,
    DtStamp,
    LastModified,
    RecurrenceId,
    Uid,
    Trigger,
    ExDate,
    Marker,
    Other,
}

impl Name {
    pub(super) fn of(prop: &Property<'_>) -> Name {
        const NAMES: [(&str, Name); 19] = [
            ("SUMMARY", Name::Summary),
            ("DESCRIPTION", Name::Description),
            ("LOCATION", Name::Location),
            ("DTSTART", Name::DtStart),
            ("DTEND", Name::DtEnd),
            ("DURATION", Name::Duration),
            ("DUE", Name::Due),
            ("PRIORITY", Name::Priority),
            ("CATEGORIES", Name::Categories),
            ("STATUS", Name::Status),
            ("COMPLETED", Name::Completed),
            ("PERCENT-COMPLETE", Name::Percent),
            ("SEQUENCE", Name::Sequence),
            ("DTSTAMP", Name::DtStamp),
            ("LAST-MODIFIED", Name::LastModified),
            ("RECURRENCE-ID", Name::RecurrenceId),
            ("UID", Name::Uid),
            ("TRIGGER", Name::Trigger),
            ("EXDATE", Name::ExDate),
        ];
        if prop.is(MARKER) {
            return Name::Marker;
        }
        NAMES
            .iter()
            .find(|(n, _)| prop.is(n))
            .map_or(Name::Other, |(_, n)| *n)
    }

    pub(super) fn word(self) -> &'static str {
        match self {
            Name::Summary => "SUMMARY",
            Name::Description => "DESCRIPTION",
            Name::Location => "LOCATION",
            Name::DtStart => "DTSTART",
            Name::DtEnd => "DTEND",
            Name::Duration => "DURATION",
            Name::Due => "DUE",
            Name::Priority => "PRIORITY",
            Name::Categories => "CATEGORIES",
            Name::Status => "STATUS",
            Name::Completed => "COMPLETED",
            Name::Percent => "PERCENT-COMPLETE",
            Name::Sequence => "SEQUENCE",
            Name::DtStamp => "DTSTAMP",
            Name::LastModified => "LAST-MODIFIED",
            Name::RecurrenceId => "RECURRENCE-ID",
            Name::Uid => "UID",
            Name::Trigger => "TRIGGER",
            Name::ExDate => "EXDATE",
            Name::Marker => MARKER,
            Name::Other => "",
        }
    }
}

/// A TEXT property: `NAME:` and the escaped value; no line when the text is empty.
fn text_line(name: Name, value: &str) -> Vec<String> {
    let escaped = ics::text(value);
    if escaped.is_empty() {
        return Vec::new();
    }
    vec![format!("{}:{escaped}", name.word())]
}

/// The lines the device writes for `name` of `ours` (each a whole logical line without its break, not yet folded); an empty list is "none".
pub(super) fn lines_of(ours: &Ours<'_>, name: Name) -> Vec<String> {
    match name {
        Name::Summary => vec![format!("SUMMARY:{}", ics::text(ours.title))],
        Name::Description => text_line(name, ours.notes),
        Name::Location if ours.kind == Kind::Event => text_line(name, ours.place),
        Name::DtStart => ours.start.iter().map(|t| t.line("DTSTART")).collect(),
        Name::DtEnd => match ours.end {
            End::At(t) => vec![t.line("DTEND")],
            _ => Vec::new(),
        },
        Name::Duration => match ours.end {
            End::Length(m) => vec![format!("DURATION:{}", duration(m, ours.start))],
            _ => Vec::new(),
        },
        Name::Due => ours.due.iter().map(|t| t.line("DUE")).collect(),
        Name::Priority => caldav_priority_to(ours.priority)
            .map(|p| format!("PRIORITY:{p}"))
            .into_iter()
            .collect(),
        Name::Categories => {
            let tags: Vec<String> = ours
                .tags
                .iter()
                .map(|t| ics::text(t))
                .filter(|t| !t.is_empty())
                .collect();
            if tags.is_empty() {
                Vec::new()
            } else {
                vec![format!("CATEGORIES:{}", tags.join(","))]
            }
        }
        Name::Status => vec![format!(
            "STATUS:{}",
            if ours.done {
                "COMPLETED"
            } else {
                "NEEDS-ACTION"
            }
        )],
        Name::Completed => match (ours.done, ours.done_at) {
            (true, Some(at)) => ics::utc_stamp(at)
                .map(|s| format!("COMPLETED:{s}"))
                .into_iter()
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// `P2D` for whole days from a day, else `PT90M`.
fn duration(minutes: u32, start: Option<Time>) -> String {
    let from_day = start.is_some_and(|s| s.clock.is_none());
    if from_day && minutes % 1440 == 0 {
        format!("P{}D", minutes / 1440)
    } else {
        format!("PT{minutes}M")
    }
}

/// What a `TRIGGER` says: the same text as a stored trigger reads back to.
pub(super) fn trigger(alarm: Alarm) -> Option<String> {
    Some(match alarm {
        Alarm::Before(0) => "TRIGGER:PT0M".to_owned(),
        Alarm::Before(m) => format!("TRIGGER:-PT{m}M"),
        Alarm::At(at) => format!("TRIGGER;VALUE=DATE-TIME:{}", ics::utc_stamp(at)?),
    })
}

/// The lines of one `VALARM` of the device (`DISPLAY`, marked), each without its break.
pub(super) fn alarm_lines(alarm: Alarm, title: &str) -> Option<Vec<String>> {
    let text = ics::text(title);
    let text = if text.is_empty() {
        ALARM_TEXT.to_owned()
    } else {
        text
    };
    Some(vec![
        "BEGIN:VALARM".to_owned(),
        trigger(alarm)?,
        "ACTION:DISPLAY".to_owned(),
        format!("DESCRIPTION:{text}"),
        format!("{MARKER}:1"),
        "END:VALARM".to_owned(),
    ])
}

/// The names the device writes for `kind`, in the order of a new object.
pub(super) fn order(kind: Kind) -> &'static [Name] {
    match kind {
        Kind::Event => &[
            Name::Summary,
            Name::DtStart,
            Name::DtEnd,
            Name::Duration,
            Name::Location,
            Name::Description,
            Name::Categories,
        ],
        Kind::Todo => &[
            Name::Summary,
            Name::Due,
            Name::Priority,
            Name::Status,
            Name::Completed,
            Name::Description,
            Name::Categories,
        ],
    }
}

/// Everything the device writes into the component of `ours`, folded, one logical line after the other, each ended by `eol`: the owned properties then the alarms.
pub(super) fn body(out: &mut String, ours: &Ours<'_>, eol: &str) -> Result<(), Error> {
    if ours.kind == Kind::Event && ours.start.is_none() {
        return Err(Error::NoStart);
    }
    for name in order(ours.kind) {
        for line in lines_of(ours, *name) {
            fold(out, &line, eol);
        }
    }
    for alarm in ours.alarms {
        for line in alarm_lines(*alarm, ours.title).ok_or(Error::Unwritable)? {
            fold(out, &line, eol);
        }
    }
    Ok(())
}

/// The years a `VTIMEZONE` must serve for a time: its own and one each side.
pub(super) fn zone_years(time: &Time) -> std::ops::RangeInclusive<i64> {
    let year = i64::from(time.date.year());
    year - 1..=year + 1
}

/// The `VTIMEZONE`s the times of `ours` need (one per distinct named zone with a time of day), each right for the years of every time in it.
pub(super) fn zones_needed(ours: &Ours<'_>) -> Vec<(&'static str, std::ops::RangeInclusive<i64>)> {
    let ends = match ours.end {
        End::At(t) => Some(t),
        _ => None,
    };
    let mut found: Vec<(&'static str, std::ops::RangeInclusive<i64>)> = Vec::new();
    for time in [ours.start, ours.due, ends].into_iter().flatten() {
        let (Some(_), Zone::Named(name)) = (time.clock, time.zone) else {
            continue;
        };
        let years = zone_years(&time);
        match found.iter_mut().find(|(n, _)| *n == name) {
            Some((_, have)) => {
                *have = (*have.start()).min(*years.start())..=(*have.end()).max(*years.end());
            }
            None => found.push((name, years)),
        }
    }
    found
}

/// The block of a `VTIMEZONE` for `name`, with the object's break style.
pub(super) fn timezone_block(
    name: &'static str,
    years: std::ops::RangeInclusive<i64>,
    eol: &str,
) -> String {
    let mut block = String::new();
    ics::timezone(&mut block, Zone::Named(name), years);
    if eol == CRLF {
        block
    } else {
        block.replace(CRLF, eol)
    }
}

/// A new object holding `ours`, with `uid` (the create key), `now` as its stamp and `SEQUENCE:0`, every line ended by CRLF.
pub fn create(ours: &Ours<'_>, uid: &str, now: UnixSecs) -> Result<String, Error> {
    let stamp = ics::utc_stamp(now).ok_or(Error::Unwritable)?;
    let mut out = String::new();
    ics::begin(&mut out);
    for (name, years) in zones_needed(ours) {
        out.push_str(&timezone_block(name, years, CRLF));
    }
    fold(&mut out, &format!("BEGIN:{}", ours.kind.word()), CRLF);
    fold(&mut out, &format!("UID:{}", ics::text(uid)), CRLF);
    fold(&mut out, &format!("DTSTAMP:{stamp}"), CRLF);
    fold(&mut out, &format!("LAST-MODIFIED:{stamp}"), CRLF);
    fold(&mut out, "SEQUENCE:0", CRLF);
    body(&mut out, ours, CRLF)?;
    fold(&mut out, &format!("END:{}", ours.kind.word()), CRLF);
    ics::finish(&mut out);
    if out.len() > crate::params::K_CONN_ITEM_MAX {
        return Err(Error::Unwritable);
    }
    Ok(out)
}

/// A priority read from a stored `PRIORITY` value.
pub(super) fn priority_wire(value: &str) -> Option<u8> {
    value.trim().parse().ok()
}

/// The alarm a stored trigger stands for (`None` when it is not one the device writes: relative to the end, after the start, not a whole minute, a local time).
pub(super) fn alarm_of(
    value: &str,
    value_param: Option<&str>,
    related: Option<&str>,
    zones: &super::Zones,
) -> Option<Alarm> {
    if related.is_some_and(|r| !r.eq_ignore_ascii_case("START")) {
        return None;
    }
    match value_param.map(str::to_ascii_uppercase).as_deref() {
        None | Some("DURATION") => {
            let secs = value::parse_duration(value)?;
            if secs > 0 || secs % 60 != 0 {
                return None;
            }
            u32::try_from(-secs / 60).ok().map(Alarm::Before)
        }
        Some("DATE-TIME") => match When::parse(value, Some("DATE-TIME"), None)? {
            w @ When::Utc(_) => w.instant(zones, &crate::tz::UTC).map(Alarm::At),
            _ => None,
        },
        _ => None,
    }
}
