// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One To Do task, both ways: [`RawTask`] is what Graph sent (strings borrowed from the page's buffer; checklist items,
//! attachments and everything else never read), [`map`] turns it into the device's terms, [`body`] writes the device's fields
//! as the JSON of a create or a `PATCH`, [`canon`] puts the two sides' fields where they can be compared.
//!
//! **Reading.** The link is the task's id, its version (the `@odata.etag` without its quotes, else `lastModifiedDateTime`) and
//! the list it was read from in `href`. `importance` becomes the device's priority by the fold (low 1, normal 0, high 5), the
//! due date is the date as written (To Do keeps no time; the keep rule leaves the device's), the one reminder is an absolute
//! moment, `status: completed` is done with `completedDateTime` as the moment, `categories` are the tags, a `recurrence`
//! marks the task as the current instance of a series. The create key is the `externalId` of a linked resource that parses as
//! this connection's key.
//!
//! **Writing.** Our fields only: `title`, `body` (text), `importance`, `status`, `categories`, `dueDateTime` (the date at
//! midnight UTC, `null` clears it on a `PATCH`), `isReminderOn` with `reminderDateTime` (To Do holds the first reminder; a
//! relative one needs the due time to become a moment, else it is not sent), `completedDateTime` when done. A create adds one
//! linked resource whose `externalId` is the key.

use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::wire::{fit, instant, iso, text_of, RawBody, Stamp, Text, Wall};
use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When};
use crate::connect::push::parse_key;
use crate::connect::{apply::fold, Epoch, Reason, ID_MAX};
use crate::date::to_utc;
use crate::time::UnixSecs;
use crate::tz::TzRule;
use crate::tzdb;

/// To Do's longest title.
pub const TITLE_MAX: usize = 255;

/// The name the linked resource of a task made here goes by.
const APP: &str = "microNOTA";

#[derive(Deserialize)]
struct RawLinked<'a> {
    #[serde(rename = "externalId", borrow, default)]
    external: Option<Text<'a>>,
}

/// A task as Graph's page or answer holds it.
#[derive(Deserialize)]
pub struct RawTask<'a> {
    #[serde(borrow, default)]
    pub id: Text<'a>,
    #[serde(rename = "@odata.etag", borrow, default)]
    etag: Option<Text<'a>>,
    /// Present for an entry of a delta that went (deleted, or moved to another list).
    #[serde(rename = "@removed", default)]
    removed: Option<IgnoredAny>,
    #[serde(borrow, default)]
    title: Option<Text<'a>>,
    #[serde(borrow, default)]
    body: Option<RawBody<'a>>,
    #[serde(borrow, default)]
    importance: Option<Text<'a>>,
    #[serde(borrow, default)]
    status: Option<Text<'a>>,
    #[serde(rename = "isReminderOn", default)]
    reminder_on: Option<bool>,
    #[serde(rename = "reminderDateTime", borrow, default)]
    reminder: Option<Stamp<'a>>,
    #[serde(rename = "dueDateTime", borrow, default)]
    due: Option<Stamp<'a>>,
    #[serde(rename = "completedDateTime", borrow, default)]
    completed: Option<Stamp<'a>>,
    #[serde(borrow, default)]
    categories: Vec<Text<'a>>,
    #[serde(default)]
    recurrence: Option<IgnoredAny>,
    #[serde(rename = "lastModifiedDateTime", borrow, default)]
    modified: Option<Text<'a>>,
    #[serde(rename = "linkedResources", borrow, default)]
    linked: Vec<RawLinked<'a>>,
}

/// What an entry comes to.
#[derive(Debug)]
pub enum Mapped {
    Item(Box<RemoteItem>),
    /// An entry with nothing to read.
    Skip,
    /// Refused as that item's problem; the id is what the state can keep.
    Refuse(Option<String>, Reason),
}

impl RawTask<'_> {
    /// Whether a linked resource carries `marker` as its `externalId`.
    pub fn has_marker(&self, marker: &str) -> bool {
        self.linked
            .iter()
            .any(|l| l.external.as_ref().is_some_and(|e| e.as_str() == marker))
    }

    fn version(&self) -> Option<String> {
        let tag = self.etag.as_ref().map(|e| {
            let tag = e.as_str().trim();
            tag.strip_prefix("W/").unwrap_or(tag).trim_matches('"')
        });
        tag.filter(|t| !t.is_empty())
            .or_else(|| self.modified.as_ref().map(Text::as_str))
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    }
}

/// The fold of a priority to what To Do can say.
fn folded(priority: u8) -> u8 {
    fold::importance_from(fold::importance_to(priority))
}

fn priority_of(raw: &RawTask<'_>) -> Option<u8> {
    let word = raw.importance.as_ref()?.as_str();
    let importance = match word.to_ascii_lowercase().as_str() {
        "low" => fold::Importance::Low,
        "normal" => fold::Importance::Normal,
        "high" => fold::Importance::High,
        _ => return None,
    };
    Some(fold::importance_from(importance))
}

fn moment(stamp: &Stamp<'_>) -> Option<UnixSecs> {
    instant(stamp).map(|(at, _)| at)
}

/// The fields of a task of `list`, in the device's terms.
pub fn fields(raw: &RawTask<'_>, list: &str) -> Result<RemoteFields, Reason> {
    let done = raw
        .status
        .as_ref()
        .is_some_and(|s| s.as_str().eq_ignore_ascii_case("completed"));
    let due = match &raw.due {
        Some(stamp) => {
            let wall = Wall::parse(stamp.date_time.as_str()).ok_or(Reason::Malformed)?;
            Some(When::day(wall.date().ok_or(Reason::Malformed)?))
        }
        None => None,
    };
    let reminders = match (raw.reminder_on, &raw.reminder) {
        (Some(true), Some(stamp)) => moment(stamp).map(RemoteReminder::At).into_iter().collect(),
        _ => Vec::new(),
    };
    Ok(RemoteFields {
        list: Some(list.to_owned()),
        title: raw
            .title
            .as_ref()
            .map_or_else(String::new, |t| t.as_str().trim().to_owned()),
        notes: raw.body.as_ref().map(text_of).unwrap_or_default(),
        due,
        priority: priority_of(raw),
        tags: raw
            .categories
            .iter()
            .map(|c| c.as_str().to_owned())
            .filter(|c| !c.is_empty())
            .collect(),
        reminders,
        done,
        done_at: raw.completed.as_ref().filter(|_| done).and_then(moment),
        repeats: raw.recurrence.is_some(),
        ..RemoteFields::default()
    })
}

/// The id and version of a task of `list`, as the link an answer confirms.
pub fn link_of(raw: &RawTask<'_>, list: &str) -> Option<RemoteRef> {
    let mut link = RemoteRef::new(raw.id.as_str(), &raw.version()?);
    link.href = Some(list.to_owned());
    link.check().ok().map(|()| link)
}

/// The deletion of a task that is not there any more.
pub fn gone(id: &str, list: &str) -> RemoteItem {
    let mut link = RemoteRef::new(id, "removed");
    link.href = Some(list.to_owned());
    RemoteItem::gone(link)
}

/// What one task of an answer is for the device.
pub fn map(raw: &RawTask<'_>, list: &str, epoch: Epoch) -> Mapped {
    let id = raw.id.as_str();
    if id.is_empty() {
        return Mapped::Skip;
    }
    if raw.removed.is_some() {
        return Mapped::Item(Box::new(gone(id, list)));
    }
    let who = fit(id, ID_MAX);
    let Some(mut link) = raw.version().map(|v| RemoteRef::new(id, &v)) else {
        return Mapped::Refuse(who, Reason::Malformed);
    };
    link.href = Some(list.to_owned());
    let fields = match fields(raw, list) {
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
        .linked
        .iter()
        .filter_map(|l| l.external.as_ref())
        .map(Text::as_str)
        .find(|e| parse_key(epoch, e).is_some())
        .map(str::to_owned);
    match item.check() {
        Ok(()) => Mapped::Item(Box::new(item)),
        Err(reason) => Mapped::Refuse(who, reason),
    }
}

// ---- writing

/// The moment of the device's first reminder: an absolute one as it is, a relative one from the due time (a due date with
/// no time has no moment to count back from).
fn reminder_at(fields: &RemoteFields, device: &TzRule) -> Option<UnixSecs> {
    match fields.reminders.first()? {
        RemoteReminder::At(at) => Some(*at),
        RemoteReminder::Before(minutes) => {
            let due = fields.due.as_ref()?;
            let clock = due.time?;
            let rule = due
                .zone
                .as_deref()
                .map(tzdb::lookup)
                .unwrap_or(Some(*device))?;
            let at = to_utc(due.date, Some(clock), &rule).get();
            Some(UnixSecs::new(at - i64::from(*minutes) * 60))
        }
    }
}

/// What the device says a task is, in the terms the two sides compare: the text, the priority as To Do holds it, the due
/// date, the reminder's minute, done and the tags.
#[derive(Debug, PartialEq, Eq)]
pub struct Canon {
    title: String,
    notes: String,
    importance: u8,
    due: Option<i64>,
    reminder: Option<i64>,
    done: bool,
    tags: Vec<String>,
}

/// The fields in comparable form.
pub fn canon(fields: &RemoteFields, device: &TzRule) -> Canon {
    let mut tags = fields.tags.clone();
    crate::sorted::ordered(&mut tags);
    Canon {
        title: fields.title.trim().to_owned(),
        notes: fields.notes.trim().to_owned(),
        importance: folded(fields.priority.unwrap_or(0)),
        due: fields.due.as_ref().map(|d| d.date.days()),
        reminder: reminder_at(fields, device).map(|t| t.get().div_euclid(60)),
        done: fields.done,
        tags,
    }
}

fn importance_word(priority: u8) -> &'static str {
    match fold::importance_to(priority) {
        fold::Importance::Low => "low",
        fold::Importance::Normal => "normal",
        fold::Importance::High => "high",
    }
}

fn utc(at: UnixSecs) -> Result<Value, Reason> {
    let text = iso(at.get()).ok_or(Reason::Malformed)?;
    Ok(json!({"dateTime": text, "timeZone": "UTC"}))
}

/// The linked resource that carries a marker (a create key, or what a move is told by).
pub fn linked(marker: &str) -> Value {
    json!({"applicationName": APP, "displayName": APP, "externalId": marker})
}

/// The JSON of a create (`marker` is the key, made into a linked resource) or a `PATCH` (none; a missing due date is
/// cleared). `device` is the zone a relative reminder counts back in when the due date names none.
pub fn body(
    fields: &RemoteFields,
    device: &TzRule,
    marker: Option<&str>,
) -> Result<String, Reason> {
    if fields.title.chars().count() > TITLE_MAX {
        return Err(Reason::TooLong);
    }
    let reminder = reminder_at(fields, device);
    let mut json = json!({
        "title": fields.title,
        "body": {"contentType": "text", "content": fields.notes},
        "status": if fields.done { "completed" } else { "notStarted" },
        "categories": fields.tags,
        "isReminderOn": reminder.is_some(),
    });
    if let Some(priority) = fields.priority {
        json["importance"] = json!(importance_word(priority));
    }
    match &fields.due {
        Some(due) => {
            json["dueDateTime"] =
                json!({"dateTime": format!("{}T00:00:00", due.date), "timeZone": "UTC"});
        }
        None if marker.is_none() => json["dueDateTime"] = Value::Null,
        None => {}
    }
    if let Some(at) = reminder {
        json["reminderDateTime"] = utc(at)?;
    }
    if let Some(at) = fields.done_at.filter(|_| fields.done) {
        json["completedDateTime"] = utc(at)?;
    }
    if let Some(marker) = marker {
        json["linkedResources"] = json!([linked(marker)]);
    }
    serde_json::to_string(&json).map_err(|_| Reason::Malformed)
}
