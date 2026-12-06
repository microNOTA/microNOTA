// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Graph event, both ways: [`RawEvent`] is what Graph sent (strings borrowed from the page's buffer, attendees and every
//! property the device has no use for never read), [`map`] turns it into the device's terms, and [`body`] writes the device's
//! fields as the JSON of a create or a `PATCH`.
//!
//! **Reading.** The link is the event's id and its `changeKey`; an occurrence is an event of its own with its own id (a
//! series' master is skipped and never changed from the device). Times come in UTC (the request asks for it) and are told in
//! the zone the event was made in, by the Windows-to-IANA table (`zones`); a zone the table does not know is told in UTC, the
//! same instant. A whole-day event has the date alone, its end the exclusive day after. The reminder is the one
//! `reminderMinutesBeforeStart` when `isReminderOn`; a body that came as HTML is cut to its text. `transactionId` is the
//! create key when it is this device's.
//!
//! **Writing.** Our fields only: `subject`, `body` (text), `start`, `end`, `isAllDay`, `location.displayName` and the
//! reminder; a create adds `transactionId`. A timed event is written in its own zone by Windows name where the table has one,
//! else as the UTC instant. Attendees, categories, importance and the series are never sent.

use serde::de::IgnoredAny;
use serde::Deserialize;

use super::super::wire::{fit, instant, iso, text_of, wall_secs, RawBody, Stamp, Text, Wall};
use super::super::zones;
use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When};
use crate::connect::push::parse_key;
use crate::connect::window::Span;
use crate::connect::{Epoch, Reason, ID_MAX};
use crate::date::{local_date_time, to_utc, CivilDate};
use crate::time::UnixSecs;
use crate::tz::{TzRule, UTC};
use crate::tzdb;

/// Graph's longest subject.
const SUBJECT_MAX: usize = 255;

#[derive(Deserialize)]
struct RawPlace<'a> {
    #[serde(rename = "displayName", borrow, default)]
    name: Option<Text<'a>>,
}

/// An event as Graph's page or answer holds it.
#[derive(Deserialize)]
pub struct RawEvent<'a> {
    #[serde(borrow, default)]
    pub id: Text<'a>,
    /// Present for an entry of a delta that went (deleted, or outside the window).
    #[serde(rename = "@removed", default)]
    removed: Option<IgnoredAny>,
    #[serde(rename = "changeKey", borrow, default)]
    change_key: Option<Text<'a>>,
    #[serde(borrow, default)]
    subject: Option<Text<'a>>,
    #[serde(borrow, default)]
    body: Option<RawBody<'a>>,
    #[serde(borrow, default)]
    start: Option<Stamp<'a>>,
    #[serde(borrow, default)]
    end: Option<Stamp<'a>>,
    #[serde(rename = "isAllDay", default)]
    all_day: Option<bool>,
    #[serde(rename = "originalStartTimeZone", borrow, default)]
    start_zone: Option<Text<'a>>,
    #[serde(rename = "originalEndTimeZone", borrow, default)]
    end_zone: Option<Text<'a>>,
    #[serde(borrow, default)]
    location: Option<RawPlace<'a>>,
    #[serde(rename = "isReminderOn", default)]
    reminder_on: Option<bool>,
    #[serde(rename = "reminderMinutesBeforeStart", default)]
    reminder_minutes: Option<i64>,
    #[serde(rename = "transactionId", borrow, default)]
    transaction: Option<Text<'a>>,
    #[serde(rename = "lastModifiedDateTime", borrow, default)]
    modified: Option<Text<'a>>,
    #[serde(rename = "isCancelled", default)]
    cancelled: Option<bool>,
    #[serde(rename = "type", borrow, default)]
    kind: Option<Text<'a>>,
}

/// What an entry comes to.
#[derive(Debug)]
pub enum Mapped {
    Item(Box<RemoteItem>),
    /// A delta says it went: the read asks for it before it says so (an event outside the window is told as removed too).
    Removed(String),
    /// A series' master, or an entry with nothing to read.
    Skip,
    /// Refused as that item's problem; the id is what the state can keep.
    Refuse(Option<String>, Reason),
}

/// The zone an event is told in: the one it was made in, else UTC.
fn told_in(original: Option<&Text<'_>>) -> (&'static str, TzRule) {
    original
        .and_then(|z| zones::iana(z.as_str()))
        .and_then(|name| Some((name, tzdb::lookup(name)?)))
        .unwrap_or(("Etc/UTC", UTC))
}

fn timed(at: UnixSecs, original: Option<&Text<'_>>) -> Result<When, Reason> {
    let (name, rule) = told_in(original);
    let t = local_date_time(at, &rule).ok_or(Reason::Malformed)?;
    Ok(When {
        date: t.date,
        time: Some(t.clock),
        zone: Some(name.to_owned()),
    })
}

/// A whole day: the date at midnight as written; a time that is not midnight (an all-day event told in another zone) is the
/// day of the instant in the zone the event was made in.
fn whole_day(wall: Wall, at: UnixSecs, original: Option<&Text<'_>>) -> Result<When, Reason> {
    if wall.time() == 0 {
        return Ok(When::day(wall.date().ok_or(Reason::Malformed)?));
    }
    let (_, rule) = told_in(original);
    let t = local_date_time(at, &rule).ok_or(Reason::Malformed)?;
    Ok(When::day(t.date))
}

fn when(stamp: &Stamp<'_>, all_day: bool, original: Option<&Text<'_>>) -> Result<When, Reason> {
    let (at, wall) = instant(stamp).ok_or(Reason::Malformed)?;
    if all_day {
        whole_day(wall, at, original)
    } else {
        timed(at, original)
    }
}

fn reminder(raw: &RawEvent<'_>) -> Vec<RemoteReminder> {
    match (raw.reminder_on, raw.reminder_minutes) {
        (Some(true), Some(minutes)) => u32::try_from(minutes)
            .map(RemoteReminder::Before)
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// The fields of an event, in the device's terms.
pub fn fields(raw: &RawEvent<'_>) -> Result<RemoteFields, Reason> {
    let (Some(start), Some(end)) = (&raw.start, &raw.end) else {
        return Err(Reason::Malformed);
    };
    let all_day = raw.all_day == Some(true);
    let start = when(start, all_day, raw.start_zone.as_ref())?;
    let end = when(
        end,
        all_day,
        raw.end_zone.as_ref().or(raw.start_zone.as_ref()),
    )?;
    Ok(RemoteFields {
        title: raw
            .subject
            .as_ref()
            .map_or_else(String::new, |s| s.as_str().trim().to_owned()),
        notes: raw.body.as_ref().map(text_of).unwrap_or_default(),
        place: raw
            .location
            .as_ref()
            .and_then(|l| l.name.as_ref())
            .map_or_else(String::new, |n| n.as_str().trim().to_owned()),
        start: Some(start),
        end: Some(end),
        reminders: reminder(raw),
        ..RemoteFields::default()
    })
}

/// What one event of an answer is for the device.
pub fn map(raw: &RawEvent<'_>, epoch: Epoch) -> Mapped {
    let id = raw.id.as_str();
    if id.is_empty() {
        return Mapped::Skip;
    }
    if raw.removed.is_some() {
        return Mapped::Removed(id.to_owned());
    }
    let who = fit(id, ID_MAX);
    let version = |v: Option<&Text<'_>>| v.map_or("", Text::as_str).to_owned();
    let link = RemoteRef::new(id, &version(raw.change_key.as_ref()));
    if raw.cancelled == Some(true) {
        return Mapped::Item(Box::new(gone(id)));
    }
    if raw
        .kind
        .as_ref()
        .is_some_and(|k| k.as_str() == "seriesMaster")
    {
        return Mapped::Skip;
    }
    let fields = match fields(raw) {
        Ok(fields) => fields,
        Err(reason) => return Mapped::Refuse(who, reason),
    };
    let mut item = RemoteItem::new(link, fields);
    item.modified = raw
        .modified
        .as_ref()
        .and_then(|m| Wall::parse(m.as_str()))
        .map(|w| UnixSecs::new(w.secs - w.offset.unwrap_or(0)));
    item.key = raw
        .transaction
        .as_ref()
        .map(Text::as_str)
        .filter(|t| parse_key(epoch, t).is_some())
        .map(str::to_owned);
    match item.check() {
        Ok(()) => Mapped::Item(Box::new(item)),
        Err(reason) => Mapped::Refuse(who, reason),
    }
}

/// The deletion of an event that is not there any more.
pub fn gone(id: &str) -> RemoteItem {
    RemoteItem::gone(RemoteRef::new(id, "removed"))
}

/// The id and `changeKey` of the event an answer to a create or a `PATCH` holds.
pub fn link_of(raw: &RawEvent<'_>) -> Option<RemoteRef> {
    let key = raw.change_key.as_ref()?.as_str();
    let link = RemoteRef::new(raw.id.as_str(), key);
    link.check().ok().map(|()| link)
}

/// The days the event covers, as the other side told them.
pub fn span(fields: &RemoteFields) -> Option<Span> {
    Span::of_remote(fields)
}

// ---- writing

/// What the device says an event is, in the terms the two sides compare: the text, whether it is a whole day, the
/// instants (or the days) and the reminder in minutes.
#[derive(Debug, PartialEq, Eq)]
pub struct Canon {
    title: String,
    notes: String,
    place: String,
    all_day: bool,
    start: i64,
    end: i64,
    reminder: Option<i64>,
}

fn moment(w: &When, device: &TzRule) -> Option<UnixSecs> {
    let rule = w
        .zone
        .as_deref()
        .map(tzdb::lookup)
        .unwrap_or(Some(*device))?;
    Some(to_utc(w.date, w.time, &rule))
}

/// The fields in comparable form; `None` for an event that has no start or a zone the table does not know.
pub fn canon(fields: &RemoteFields, device: &TzRule) -> Option<Canon> {
    let start = fields.start.as_ref()?;
    let all_day = start.time.is_none();
    let (s, e) = if all_day {
        let first = start.date.days();
        let end = fields.end.as_ref().map_or(first + 1, |e| e.date.days());
        (first, end.max(first + 1))
    } else {
        let at = moment(start, device)?.get();
        let end = match fields.end.as_ref().filter(|e| e.time.is_some()) {
            Some(e) => moment(e, device)?.get(),
            None => at,
        };
        (at, end.max(at))
    };
    let minutes = fields.reminders.first().and_then(|r| match r {
        RemoteReminder::Before(m) => Some(i64::from(*m)),
        RemoteReminder::At(t) => Some((s - t.get()) / 60).filter(|m| !all_day && *m >= 0),
    });
    Some(Canon {
        title: fields.title.trim().to_owned(),
        notes: fields.notes.trim().to_owned(),
        place: fields.place.trim().to_owned(),
        all_day,
        start: s,
        end: e,
        reminder: minutes,
    })
}

/// A `dateTimeTimeZone` as Graph takes it.
fn stamp(wall: i64, zone: &str) -> Result<serde_json::Value, Reason> {
    let text = iso(wall).ok_or(Reason::Malformed)?;
    Ok(serde_json::json!({"dateTime": text, "timeZone": zone}))
}

/// A moment in its own zone by Windows name, else as the UTC instant.
fn timed_stamp(w: &When, device: &str, at: UnixSecs) -> Result<serde_json::Value, Reason> {
    let zone = w.zone.as_deref().unwrap_or(device);
    match (zones::windows(zone), w.time) {
        (Some(name), Some(clock)) => stamp(wall_secs(w.date, clock.secs_of_day()), name),
        _ => stamp(at.get(), "UTC"),
    }
}

/// The JSON of a create (`transaction` is the key) or a `PATCH` (none): our fields only. `device` names the device's zone,
/// which a time without a zone and a whole day are written in.
pub fn body(
    fields: &RemoteFields,
    device: &str,
    rule: &TzRule,
    transaction: Option<&str>,
) -> Result<String, Reason> {
    if fields.title.chars().count() > SUBJECT_MAX {
        return Err(Reason::TooLong);
    }
    let start = fields.start.as_ref().ok_or(Reason::Malformed)?;
    let all_day = start.time.is_none();
    let zone = zones::windows(device).unwrap_or("UTC");
    let canon = canon(fields, rule).ok_or(Reason::Malformed)?;
    let (start_json, end_json) = if all_day {
        (
            stamp(canon.start * 86_400, zone)?,
            stamp(canon.end * 86_400, zone)?,
        )
    } else {
        let default = When {
            zone: Some(device.to_owned()),
            ..start.clone()
        };
        let end = fields.end.as_ref().filter(|e| e.time.is_some());
        let end_when = end.map_or_else(
            || default.clone(),
            |e| When {
                zone: e.zone.clone().or_else(|| Some(device.to_owned())),
                ..e.clone()
            },
        );
        let start_when = When {
            zone: start.zone.clone().or_else(|| Some(device.to_owned())),
            ..start.clone()
        };
        (
            timed_stamp(&start_when, device, UnixSecs::new(canon.start))?,
            timed_stamp(&end_when, device, UnixSecs::new(canon.end))?,
        )
    };
    let mut json = serde_json::json!({
        "subject": fields.title,
        "body": {"contentType": "text", "content": fields.notes},
        "isAllDay": all_day,
        "start": start_json,
        "end": end_json,
        "location": {"displayName": fields.place},
        "isReminderOn": canon.reminder.is_some(),
    });
    if let Some(minutes) = canon.reminder {
        json["reminderMinutesBeforeStart"] = serde_json::json!(minutes);
    }
    if let Some(key) = transaction {
        json["transactionId"] = serde_json::json!(key);
    }
    serde_json::to_string(&json).map_err(|_| Reason::Malformed)
}

/// The first day an event covers, for the margin.
pub fn first_day(fields: &RemoteFields) -> Option<CivilDate> {
    span(fields).map(|s| s.first)
}
