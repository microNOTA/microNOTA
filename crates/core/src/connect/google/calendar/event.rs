// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Google event, both ways: [`RawEvent`] is what Google sent (strings borrowed from the page's buffer; attendees and
//! every property the device has no use for are neither asked for nor read), [`map`] turns it into the device's terms, and
//! [`body`] writes the device's fields as the JSON of an `insert` or a `PATCH`.
//!
//! **Reading.** The link is the event's `id` and its `etag` (the version; `If-Match` takes it as it is). A recurring event
//! comes expanded (`singleEvents`): each instance is an event of its own with its own id, the series itself never comes.
//! A `cancelled` event is a deletion (a cancelled instance is the deletion of that instance). An event of a type other than
//! `default` (working location, out of office, focus time, birthday) is passed by. A timed event is told in the zone it
//! names, else in the device's zone, always the same instant; a whole-day event has the date alone and the exclusive end
//! day. The reminder is the first override (a popup before any other); an event that uses the calendar's defaults has none
//! of its own. The description may be HTML (Google's own apps write it): it is cut to its text. The event's `id` is the
//! create key when it is this device's.
//!
//! **Writing.** Our fields only: `summary`, `description`, `location`, `start`, `end` and the reminder; an `insert` adds the
//! `id`. A timed event is written in its own zone by IANA name; a `PATCH` names the other kind's field as `null` so an event
//! can turn from timed into whole-day and back. Attendees, conference data, recurrence and colours are never sent.

use serde::Deserialize;

use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When};
use crate::connect::push::parse_key;
use crate::connect::{Epoch, Reason, ID_MAX};
use crate::date::{local_date_time, to_utc, CivilDate};
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::tzdb;

use super::super::wire::{fit, iso, wall_secs, Text, Wall};

/// The most minutes before an event a reminder may be set (four weeks).
const REMINDER_MAX: i64 = 40_320;

/// What `fields=` asks of every event it reads: the properties of this module and nothing else.
pub const FIELDS: &str =
    "id,etag,status,updated,summary,description,location,start,end,reminders,eventType";

#[derive(Deserialize)]
pub struct RawTime<'a> {
    #[serde(borrow, default)]
    date: Option<Text<'a>>,
    #[serde(rename = "dateTime", borrow, default)]
    date_time: Option<Text<'a>>,
    #[serde(rename = "timeZone", borrow, default)]
    time_zone: Option<Text<'a>>,
}

#[derive(Deserialize)]
struct RawOverride<'a> {
    #[serde(borrow, default)]
    method: Option<Text<'a>>,
    #[serde(default)]
    minutes: Option<i64>,
}

#[derive(Deserialize)]
struct RawReminders<'a> {
    #[serde(rename = "useDefault", default)]
    use_default: Option<bool>,
    #[serde(borrow, default)]
    overrides: Vec<RawOverride<'a>>,
}

/// An event as Google's page or answer holds it.
#[derive(Deserialize)]
pub struct RawEvent<'a> {
    #[serde(borrow, default)]
    pub id: Text<'a>,
    #[serde(borrow, default)]
    etag: Option<Text<'a>>,
    #[serde(borrow, default)]
    status: Option<Text<'a>>,
    #[serde(borrow, default)]
    updated: Option<Text<'a>>,
    #[serde(borrow, default)]
    summary: Option<Text<'a>>,
    #[serde(borrow, default)]
    description: Option<Text<'a>>,
    #[serde(borrow, default)]
    location: Option<Text<'a>>,
    #[serde(borrow, default)]
    start: Option<RawTime<'a>>,
    #[serde(borrow, default)]
    end: Option<RawTime<'a>>,
    #[serde(borrow, default)]
    reminders: Option<RawReminders<'a>>,
    #[serde(rename = "eventType", borrow, default)]
    kind: Option<Text<'a>>,
}

/// The device's zone: the name Google is told and the rule that reads a time without a zone of its own.
#[derive(Clone, Copy)]
pub struct Home<'a> {
    pub name: &'a str,
    pub rule: &'a TzRule,
}

/// What an entry comes to.
#[derive(Debug)]
pub enum Mapped {
    Item(Box<RemoteItem>),
    /// Nothing to read: an event of another type, or an entry with no id.
    Skip,
    /// Refused as that item's problem; the id is what the state can keep.
    Refuse(Option<String>, Reason),
}

/// The zone an event is told in: the one it names when the device's table knows it, else the device's.
fn told_in<'a>(named: Option<&Text<'_>>, home: Home<'a>) -> (&'a str, TzRule) {
    named
        .and_then(|z| tzdb::canonical(z.as_str()))
        .and_then(|name| Some((name, tzdb::lookup(name)?)))
        .unwrap_or((home.name, *home.rule))
}

fn when(raw: &RawTime<'_>, home: Home<'_>) -> Result<When, Reason> {
    if let Some(date) = &raw.date {
        return CivilDate::parse(date.as_str())
            .map(When::day)
            .ok_or(Reason::Malformed);
    }
    let text = raw.date_time.as_ref().ok_or(Reason::Malformed)?;
    let wall = Wall::parse(text.as_str()).ok_or(Reason::Malformed)?;
    let (name, rule) = told_in(raw.time_zone.as_ref(), home);
    let at = match wall.offset {
        Some(offset) => UnixSecs::new(wall.secs - offset),
        None => {
            let clock = crate::date::Clock::new(
                u8::try_from(wall.time() / 3600).map_err(|_| Reason::Malformed)?,
                u8::try_from(wall.time() % 3600 / 60).map_err(|_| Reason::Malformed)?,
            )
            .ok_or(Reason::Malformed)?;
            to_utc(wall.date().ok_or(Reason::Malformed)?, Some(clock), &rule)
        }
    };
    let local = local_date_time(at, &rule).ok_or(Reason::Malformed)?;
    Ok(When {
        date: local.date,
        time: Some(local.clock),
        zone: Some(name.to_owned()),
    })
}

/// Whether `text` holds a tag (`<br>`, `</p>`, `<a href=…>`): a lone `<` of plain text is not one.
fn has_tag(text: &str) -> bool {
    text.match_indices('<').any(|(at, _)| {
        let after = text[at + 1..].trim_start_matches('/');
        after.starts_with(|c: char| c.is_ascii_alphabetic()) && text[at..].contains('>')
    })
}

/// The text of an HTML description: tags gone, line ends where a paragraph or a break was, the usual entities read.
pub fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let tag = rest[open + 1..open + close].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        rest = &rest[open + close + 1..];
        if matches!(name, "br" | "p" | "div" | "li" | "tr") && !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

fn notes(raw: &RawEvent<'_>) -> String {
    let text = raw.description.as_ref().map_or("", Text::as_str);
    if has_tag(text) {
        strip_html(text)
    } else {
        text.trim().to_owned()
    }
}

fn reminder(raw: &RawEvent<'_>) -> Vec<RemoteReminder> {
    let Some(set) = raw
        .reminders
        .as_ref()
        .filter(|r| r.use_default != Some(true))
    else {
        return Vec::new();
    };
    let popup = |o: &&RawOverride<'_>| {
        o.method
            .as_ref()
            .is_some_and(|m| m.as_str().eq_ignore_ascii_case("popup"))
    };
    let pick = set
        .overrides
        .iter()
        .find(popup)
        .or_else(|| set.overrides.first());
    pick.and_then(|o| o.minutes)
        .and_then(|m| u32::try_from(m).ok())
        .map(RemoteReminder::Before)
        .into_iter()
        .collect()
}

/// The fields of an event, in the device's terms.
pub fn fields(raw: &RawEvent<'_>, home: Home<'_>) -> Result<RemoteFields, Reason> {
    let (Some(start), Some(end)) = (&raw.start, &raw.end) else {
        return Err(Reason::Malformed);
    };
    let text = |t: &Option<Text<'_>>| {
        t.as_ref()
            .map_or_else(String::new, |t| t.as_str().trim().to_owned())
    };
    Ok(RemoteFields {
        title: text(&raw.summary),
        notes: notes(raw),
        place: text(&raw.location),
        start: Some(when(start, home)?),
        end: Some(when(end, home)?),
        reminders: reminder(raw),
        ..RemoteFields::default()
    })
}

/// The deletion of an event that is not there any more.
pub fn gone(id: &str) -> RemoteItem {
    RemoteItem::gone(RemoteRef::new(id, "removed"))
}

/// Whether Google says the event is deleted (or, for an instance, cancelled).
pub fn cancelled(raw: &RawEvent<'_>) -> bool {
    raw.status
        .as_ref()
        .is_some_and(|s| s.as_str() == "cancelled")
}

/// What one event of an answer is for the device.
pub fn map(raw: &RawEvent<'_>, epoch: Epoch, home: Home<'_>) -> Mapped {
    let id = raw.id.as_str();
    if id.is_empty() {
        return Mapped::Skip;
    }
    if raw
        .status
        .as_ref()
        .is_some_and(|s| s.as_str() == "cancelled")
    {
        return Mapped::Item(Box::new(gone(id)));
    }
    if raw.kind.as_ref().is_some_and(|k| k.as_str() != "default") {
        return Mapped::Skip;
    }
    let who = fit(id, ID_MAX);
    let fields = match fields(raw, home) {
        Ok(fields) => fields,
        Err(reason) => return Mapped::Refuse(who, reason),
    };
    let version = raw.etag.as_ref().map_or("", Text::as_str);
    let mut item = RemoteItem::new(RemoteRef::new(id, version), fields);
    item.modified = raw
        .updated
        .as_ref()
        .and_then(|m| Wall::parse(m.as_str()))
        .map(|w| UnixSecs::new(w.secs - w.offset.unwrap_or(0)));
    item.key = parse_key(epoch, id).map(|_| id.to_owned());
    match item.check() {
        Ok(()) => Mapped::Item(Box::new(item)),
        Err(reason) => Mapped::Refuse(who, reason),
    }
}

/// The id and `etag` of the event an answer to an `insert` or a `PATCH` holds.
pub fn link_of(raw: &RawEvent<'_>) -> Option<RemoteRef> {
    let link = RemoteRef::new(raw.id.as_str(), raw.etag.as_ref()?.as_str());
    link.check().ok().map(|()| link)
}

/// Whether `id` can be the id of an event we make: lower-case letters `a` to `v` and digits, 5 to 1 024 of them.
pub fn id_ok(id: &str) -> bool {
    (5..=1024).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'v'))
}

// ---- writing

/// A start or end as Google takes it: the date alone for a whole day, else the wall clock and its zone.
fn stamp(w: &When, home: &str, patch: bool) -> Result<serde_json::Value, Reason> {
    let Some(clock) = w.time else {
        let mut json = serde_json::json!({"date": w.date.to_string()});
        if patch {
            json["dateTime"] = serde_json::Value::Null;
            json["timeZone"] = serde_json::Value::Null;
        }
        return Ok(json);
    };
    let zone = w.zone.as_deref().and_then(tzdb::canonical).unwrap_or(home);
    let text = iso(wall_secs(w.date, clock.secs_of_day())).ok_or(Reason::Malformed)?;
    let mut json = serde_json::json!({"dateTime": text, "timeZone": zone});
    if patch {
        json["date"] = serde_json::Value::Null;
    }
    Ok(json)
}

/// The instant of a moment, in its own zone or the device's.
fn moment(w: &When, rule: &TzRule) -> Option<UnixSecs> {
    let own = w.zone.as_deref().map(tzdb::lookup);
    let rule = match own {
        Some(found) => found?,
        None => *rule,
    };
    Some(to_utc(w.date, w.time, &rule))
}

/// The first reminder as minutes before the start; `None` for none, one that cannot be told so, or one Google refuses.
fn minutes_before(fields: &RemoteFields, rule: &TzRule) -> Option<i64> {
    let start = fields.start.as_ref().filter(|s| s.time.is_some())?;
    let minutes = match fields.reminders.first()? {
        RemoteReminder::Before(m) => i64::from(*m),
        RemoteReminder::At(t) => (moment(start, rule)?.get() - t.get()) / 60,
    };
    (0..=REMINDER_MAX).contains(&minutes).then_some(minutes)
}

/// The exclusive last day of a whole-day event: at least the day after the first.
fn end_day(fields: &RemoteFields, first: CivilDate) -> Option<CivilDate> {
    let after = first.add_days(1)?;
    Some(fields.end.as_ref().map_or(after, |e| e.date.max(after)))
}

/// The JSON of an `insert` (`create` is the key, the event's `id`) or a `PATCH` (none): our fields only. `home` names the
/// device's zone, which a time without a zone is written in.
pub fn body(
    fields: &RemoteFields,
    home: &str,
    rule: &TzRule,
    create: Option<&str>,
) -> Result<String, Reason> {
    let start = fields.start.as_ref().ok_or(Reason::Malformed)?;
    let patch = create.is_none();
    let (start_json, end_json) = if start.time.is_none() {
        let end = end_day(fields, start.date).ok_or(Reason::Malformed)?;
        (
            stamp(start, home, patch)?,
            stamp(&When::day(end), home, patch)?,
        )
    } else {
        let zoned = |w: &When| When {
            zone: w.zone.clone().or_else(|| Some(home.to_owned())),
            ..w.clone()
        };
        let end = fields.end.as_ref().filter(|e| e.time.is_some());
        (
            stamp(&zoned(start), home, patch)?,
            stamp(&zoned(end.unwrap_or(start)), home, patch)?,
        )
    };
    let mut json = serde_json::json!({
        "summary": fields.title,
        "description": fields.notes,
        "location": fields.place,
        "start": start_json,
        "end": end_json,
    });
    if let Some(minutes) = minutes_before(fields, rule) {
        json["reminders"] = serde_json::json!({
            "useDefault": false,
            "overrides": [{"method": "popup", "minutes": minutes}],
        });
    }
    if let Some(key) = create {
        json["id"] = serde_json::json!(key);
    }
    serde_json::to_string(&json).map_err(|_| Reason::Malformed)
}
