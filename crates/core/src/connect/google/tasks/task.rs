// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Google task, both ways: [`RawTask`] is what Google sent (strings borrowed from the page's buffer), [`map`] turns it into
//! the device's terms, [`body`] writes the device's fields as the JSON of an `insert` or a `PATCH`.
//!
//! **Reading.** The link is the task's `id`, its `etag` (the version; `If-Match` takes it as it is) and, as the link's
//! address, the id of the list it is in. A task has a title, notes, a status and a completion time, and a `due` that is a date
//! only (Google keeps no time and no zone for it): the device's own time of day is kept by the keep rule, not here. A task
//! with `deleted` set is a deletion. Google has no priority, tags or reminders, and none is read or sent.
//!
//! **Writing.** Our fields only: `title`, `notes`, `due`, `status` and `completed`. `due` is sent as the date at midnight UTC
//! (`YYYY-MM-DDT00:00:00.000Z`, the one form Google takes: the time part is dropped there). A `PATCH` names a field the device
//! has no value for as `null` so a cleared note, due date or completion is cleared there too.

use serde::Deserialize;

use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, When};
use crate::connect::{Reason, ID_MAX};
use crate::date::CivilDate;
use crate::time::UnixSecs;

use super::super::wire::{fit, iso, wall_secs, Text, Wall};

/// What `fields=` asks of every task it reads: the properties of this module and nothing else.
pub const FIELDS: &str = "id,etag,title,updated,status,due,completed,notes,deleted";

/// The longest title and notes Google takes, in characters.
const TITLE_MAX: usize = 1024;
const NOTES_MAX: usize = 8192;

/// A task as Google's page or answer holds it.
#[derive(Deserialize)]
pub struct RawTask<'a> {
    #[serde(borrow, default)]
    pub id: Text<'a>,
    #[serde(borrow, default)]
    etag: Option<Text<'a>>,
    #[serde(borrow, default)]
    title: Option<Text<'a>>,
    #[serde(borrow, default)]
    updated: Option<Text<'a>>,
    #[serde(borrow, default)]
    status: Option<Text<'a>>,
    #[serde(borrow, default)]
    due: Option<Text<'a>>,
    #[serde(borrow, default)]
    completed: Option<Text<'a>>,
    #[serde(borrow, default)]
    notes: Option<Text<'a>>,
    #[serde(default)]
    deleted: Option<bool>,
}

/// What an entry comes to.
#[derive(Debug)]
pub enum Mapped {
    Item(Box<RemoteItem>),
    /// Nothing to read: an entry with no id.
    Skip,
    /// Refused as that item's problem; the id is what the state can keep.
    Refuse(Option<String>, Reason),
}

fn instant(text: &Option<Text<'_>>) -> Option<UnixSecs> {
    let wall = Wall::parse(text.as_ref()?.as_str())?;
    Some(UnixSecs::new(wall.secs - wall.offset.unwrap_or(0)))
}

fn text(t: &Option<Text<'_>>) -> String {
    t.as_ref()
        .map_or_else(String::new, |t| t.as_str().trim().to_owned())
}

/// The date of a `due` (its time part is Google's midnight, not ours).
fn day(due: &Text<'_>) -> Option<CivilDate> {
    CivilDate::parse(due.as_str().get(..10)?)
}

/// The fields of a task, in the device's terms; `list` is the list it was read from.
pub fn fields(raw: &RawTask<'_>, list: &str) -> Result<RemoteFields, Reason> {
    let due = match &raw.due {
        Some(due) => Some(When::day(day(due).ok_or(Reason::Malformed)?)),
        None => None,
    };
    let done = raw
        .status
        .as_ref()
        .is_some_and(|s| s.as_str() == "completed");
    Ok(RemoteFields {
        list: Some(list.to_owned()),
        title: text(&raw.title),
        notes: text(&raw.notes),
        due,
        done,
        done_at: instant(&raw.completed).filter(|_| done),
        ..RemoteFields::default()
    })
}

/// Whether Google says the task is deleted.
pub fn deleted(raw: &RawTask<'_>) -> bool {
    raw.deleted == Some(true)
}

/// The deletion of a task that is not there any more (no address: it is not about a list's task that left).
pub fn gone(id: &str, version: &str) -> RemoteItem {
    RemoteItem::gone(RemoteRef::new(
        id,
        if version.is_empty() {
            "removed"
        } else {
            version
        },
    ))
}

/// What one task of an answer is for the device.
pub fn map(raw: &RawTask<'_>, list: &str) -> Mapped {
    let id = raw.id.as_str();
    if id.is_empty() {
        return Mapped::Skip;
    }
    let version = raw.etag.as_ref().map_or("", |e| e.as_str());
    if deleted(raw) {
        return Mapped::Item(Box::new(gone(id, version)));
    }
    let who = fit(id, ID_MAX);
    let fields = match fields(raw, list) {
        Ok(fields) => fields,
        Err(reason) => return Mapped::Refuse(who, reason),
    };
    let mut link = RemoteRef::new(id, version);
    link.href = Some(list.to_owned());
    let mut item = RemoteItem::new(link, fields);
    item.modified = instant(&raw.updated);
    match item.check() {
        Ok(()) => Mapped::Item(Box::new(item)),
        Err(reason) => Mapped::Refuse(who, reason),
    }
}

/// The id and `etag` of the task an answer to an `insert` or a `PATCH` holds, linked in `list`.
pub fn link_of(raw: &RawTask<'_>, list: &str) -> Option<RemoteRef> {
    let mut link = RemoteRef::new(raw.id.as_str(), raw.etag.as_ref()?.as_str());
    link.href = Some(list.to_owned());
    link.check().ok().map(|()| link)
}

/// Whether two sets of fields say the same to Google: the title, the notes, the due date and whether it is done.
pub fn same(ours: &RemoteFields, theirs: &RemoteFields) -> bool {
    ours.title.trim() == theirs.title.trim()
        && ours.notes.trim() == theirs.notes.trim()
        && ours.due.as_ref().map(|d| d.date) == theirs.due.as_ref().map(|d| d.date)
        && ours.done == theirs.done
}

/// A time as Google writes it.
fn stamp(at: UnixSecs) -> Option<String> {
    iso(at.get()).map(|t| format!("{t}Z"))
}

/// The date at midnight UTC, which is how Google is told a due date.
fn due_text(date: CivilDate) -> Option<String> {
    iso(wall_secs(date, 0)).map(|t| format!("{t}.000Z"))
}

/// The JSON of an `insert` (`create`) or a `PATCH`: our fields only.
pub fn body(fields: &RemoteFields, create: bool) -> Result<String, Reason> {
    if fields.title.chars().count() > TITLE_MAX || fields.notes.chars().count() > NOTES_MAX {
        return Err(Reason::TooLong);
    }
    let mut json = serde_json::Map::new();
    json.insert("title".to_owned(), fields.title.clone().into());
    let clear = serde_json::Value::Null;
    match (fields.notes.is_empty(), create) {
        (false, _) => json.insert("notes".to_owned(), fields.notes.clone().into()),
        (true, false) => json.insert("notes".to_owned(), clear.clone()),
        (true, true) => None,
    };
    match (&fields.due, create) {
        (Some(due), _) => {
            let text = due_text(due.date).ok_or(Reason::Malformed)?;
            json.insert("due".to_owned(), text.into())
        }
        (None, false) => json.insert("due".to_owned(), clear.clone()),
        (None, true) => None,
    };
    let status = if fields.done {
        "completed"
    } else {
        "needsAction"
    };
    json.insert("status".to_owned(), status.into());
    match (fields.done, fields.done_at.and_then(stamp)) {
        (true, Some(at)) => json.insert("completed".to_owned(), at.into()),
        (false, _) if !create => json.insert("completed".to_owned(), clear),
        _ => None,
    };
    serde_json::to_string(&serde_json::Value::Object(json)).map_err(|_| Reason::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(json: &str) -> RawTask<'_> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_due_date_keeps_its_day_and_loses_google_midnight() {
        let task = raw(r#"{"id":"a","etag":"\"1\"","title":"T","due":"2026-11-24T00:00:00.000Z"}"#);
        let fields = fields(&task, "L").unwrap();
        let due = fields.due.unwrap();
        assert_eq!(due.date.to_string(), "2026-11-24");
        assert_eq!((due.time, due.zone), (None, None));
    }

    #[test]
    fn a_task_that_is_deleted_is_a_deletion_with_no_address() {
        let task = raw(r#"{"id":"a","etag":"\"1\"","deleted":true,"title":"T"}"#);
        let Mapped::Item(item) = map(&task, "L") else {
            panic!("an item")
        };
        assert!(item.deleted && item.link.href.is_none());
    }

    #[test]
    fn an_insert_leaves_out_what_is_empty_and_a_patch_clears_it() {
        let ours = RemoteFields {
            title: "Buy milk".to_owned(),
            ..RemoteFields::default()
        };
        let create: serde_json::Value = serde_json::from_str(&body(&ours, true).unwrap()).unwrap();
        assert_eq!(
            create,
            serde_json::json!({"title": "Buy milk", "status": "needsAction"})
        );
        let patch: serde_json::Value = serde_json::from_str(&body(&ours, false).unwrap()).unwrap();
        assert_eq!(
            patch,
            serde_json::json!({
                "title": "Buy milk", "notes": null, "due": null,
                "status": "needsAction", "completed": null,
            })
        );
    }

    #[test]
    fn a_due_date_is_told_as_midnight_utc_whatever_time_the_device_holds() {
        let ours = RemoteFields {
            title: "T".to_owned(),
            due: Some(When {
                date: CivilDate::new(2026, 11, 24).unwrap(),
                time: crate::date::Clock::new(18, 30),
                zone: Some("Europe/Berlin".to_owned()),
            }),
            ..RemoteFields::default()
        };
        let json: serde_json::Value = serde_json::from_str(&body(&ours, true).unwrap()).unwrap();
        assert_eq!(json["due"], "2026-11-24T00:00:00.000Z");
    }

    #[test]
    fn a_title_or_notes_over_google_limit_is_too_long() {
        let long = RemoteFields {
            title: "x".repeat(TITLE_MAX + 1),
            ..RemoteFields::default()
        };
        assert_eq!(body(&long, true), Err(Reason::TooLong));
        let long = RemoteFields {
            title: "x".to_owned(),
            notes: "y".repeat(NOTES_MAX + 1),
            ..RemoteFields::default()
        };
        assert_eq!(body(&long, false), Err(Reason::TooLong));
    }
}
