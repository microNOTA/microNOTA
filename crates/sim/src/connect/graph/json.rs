// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON of the fake Graph: events, tasks, lists and calendars as Graph writes them, and the reading of a create or a `PATCH`
//! body with the checks Graph makes (a title over the limit, an all-day event that does not start at midnight, a status that is
//! no status). Shapes follow Microsoft's reference pages for `event`, `calendar`, `todoTask`, `todoTaskList` and `linkedResource`.

use serde_json::{json, Value};

use super::store::{Cal, Event, Linked, ListMeta, Slot, Task};
use super::wire::{parse_wall, plain, stamp, strip_html, zone_to_utc, zulu};
use super::{api::change_key, gerr, Out};

/// How a request wants answers written (its `Prefer` and `$select` / `$expand`).
#[derive(Debug, Clone, Default)]
pub(super) struct View {
    /// `Prefer: IdType="ImmutableId"`.
    pub immutable: bool,
    /// `Prefer: outlook.body-content-type="text"`.
    pub text: bool,
    pub select: Option<Vec<String>>,
    pub linked: bool,
}

impl View {
    pub fn event_id(&self, id: &str) -> String {
        if self.immutable {
            id.to_owned()
        } else {
            mutable_id(id)
        }
    }

    /// Keeps the properties `$select` names, with `id` and the `@` annotations.
    pub fn pick(&self, mut value: Value) -> Value {
        if let (Some(list), Value::Object(map)) = (&self.select, &mut value) {
            map.retain(|k, _| k == "id" || k.starts_with('@') || list.iter().any(|s| s == k));
        }
        value
    }
}

/// The mutable form of an event id (`AAMk…`); the immutable form starts `AAkA`.
pub(super) fn mutable_id(id: &str) -> String {
    id.strip_prefix("AAkA")
        .map_or_else(|| id.to_owned(), |rest| format!("AAMk{rest}"))
}

/// Either form of an event id as the immutable one.
pub(super) fn immutable_id(id: &str) -> String {
    id.strip_prefix("AAMk")
        .map_or_else(|| id.to_owned(), |rest| format!("AAkA{rest}"))
}

fn etag(seq: u64) -> String {
    format!("W/\"{}\"", change_key(seq))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn event_json(slot: &Slot<Event>, view: &View) -> Value {
    let e = &slot.value;
    let (content_type, content) = match (view.text, e.html) {
        (true, true) => ("text", strip_html(&e.notes)),
        (true, false) => ("text", e.notes.clone()),
        (false, true) => ("html", e.notes.clone()),
        (false, false) => (
            "html",
            format!(
                "<html>\r\n<head>\r\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\">\r\n</head>\r\n<body>{}</body>\r\n</html>\r\n",
                escape(&e.notes)
            ),
        ),
    };
    let preview: String = strip_html(&e.notes).chars().take(255).collect();
    let kind = match (&e.series, e.exception) {
        (None, _) => "singleInstance",
        (Some(_), false) => "occurrence",
        (Some(_), true) => "exception",
    };
    let attendees: Vec<Value> = e
        .attendees
        .iter()
        .map(|a| {
            json!({
                "type": "required",
                "status": {"response": "none", "time": "0001-01-01T00:00:00Z"},
                "emailAddress": {"name": a, "address": a},
            })
        })
        .collect();
    let mut v = json!({
        "@odata.etag": etag(slot.seq),
        "id": view.event_id(&e.id),
        "createdDateTime": zulu(e.created),
        "lastModifiedDateTime": zulu(e.modified),
        "changeKey": change_key(slot.seq),
        "categories": e.categories,
        "originalStartTimeZone": e.zone,
        "originalEndTimeZone": e.zone_end,
        "iCalUId": format!("040000008200E00074C5B7101A82E008{}", e.id),
        "reminderMinutesBeforeStart": e.reminder_minutes,
        "isReminderOn": e.reminder_on,
        "hasAttachments": false,
        "subject": e.subject,
        "bodyPreview": preview,
        "importance": e.importance,
        "sensitivity": "normal",
        "isAllDay": e.all_day,
        "isCancelled": false,
        "isOrganizer": true,
        "showAs": "busy",
        "type": kind,
        "body": {"contentType": content_type, "content": content},
        "start": {"dateTime": stamp(e.start), "timeZone": "UTC"},
        "end": {"dateTime": stamp(e.end), "timeZone": "UTC"},
        "location": {"displayName": e.place, "locationType": "default", "uniqueIdType": "unknown"},
        "locations": [],
        "recurrence": null,
        "attendees": attendees,
        "organizer": {"emailAddress": {"name": "Ada Lovelace", "address": "ada@example.com"}},
    });
    if let Some(txn) = &e.txn {
        v["transactionId"] = Value::String(txn.clone());
    }
    if let Some(master) = &e.series {
        v["seriesMasterId"] = Value::String(view.event_id(master));
    }
    view.pick(v)
}

pub(super) fn removed_json(id: &str, reason: &str) -> Value {
    json!({"id": id, "@removed": {"reason": reason}})
}

fn linked_json(l: &Linked) -> Value {
    json!({
        "@odata.etag": "W/\"link\"",
        "id": l.id,
        "webUrl": l.web_url,
        "applicationName": l.app,
        "displayName": l.display,
        "externalId": l.external_id,
    })
}

pub(super) fn linked_value(l: &Linked) -> Value {
    linked_json(l)
}

pub(super) fn task_json(slot: &Slot<Task>, view: &View) -> Value {
    let t = &slot.value;
    let mut v = json!({
        "@odata.etag": etag(slot.seq),
        "id": t.id,
        "title": t.title,
        "body": {"content": t.notes, "contentType": "text"},
        "importance": t.importance,
        "status": t.status,
        "isReminderOn": t.reminder.is_some(),
        "createdDateTime": zulu(t.created),
        "lastModifiedDateTime": zulu(t.modified),
        "bodyLastModifiedDateTime": zulu(t.modified),
        "hasAttachments": false,
        "categories": t.categories,
    });
    if let Some((date, zone)) = &t.due {
        v["dueDateTime"] =
            json!({"dateTime": format!("{date}T00:00:00.0000000"), "timeZone": zone});
    }
    if let Some((at, zone)) = &t.reminder {
        v["reminderDateTime"] = json!({"dateTime": at, "timeZone": zone});
    }
    if let Some((at, zone)) = &t.completed {
        v["completedDateTime"] = json!({"dateTime": at, "timeZone": zone});
    }
    if view.linked {
        v["linkedResources"] = Value::Array(t.linked.iter().map(linked_json).collect());
    }
    view.pick(v)
}

pub(super) fn list_json(id: &str, slot: &Slot<ListMeta>) -> Value {
    json!({
        "@odata.etag": etag(slot.seq),
        "id": id,
        "displayName": slot.value.name,
        "isOwner": true,
        "isShared": false,
        "wellknownListName": slot.value.wellknown,
    })
}

pub(super) fn calendar_json(c: &Cal) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "color": "auto",
        "hexColor": "",
        "isDefaultCalendar": c.default,
        "changeKey": "DwAAABYAAAA",
        "canShare": c.can_edit,
        "canViewPrivateItems": true,
        "canEdit": c.can_edit,
        "owner": {"name": "Ada Lovelace", "address": "ada@example.com"},
    })
}

// ---- reading a body

fn bad(text: &str) -> Out {
    gerr(400, "BadRequest", text)
}

/// A `dateTimeTimeZone`: its UTC instant, its wall clock as seconds and its zone name.
fn dtz(v: &Value) -> Result<(i64, i64, String), Out> {
    let text = v
        .get("dateTime")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("The dateTime of a dateTimeTimeZone is missing."))?;
    let zone = v.get("timeZone").and_then(Value::as_str).unwrap_or("UTC");
    let wall = parse_wall(text).ok_or_else(|| bad("The dateTime cannot be read."))?;
    let utc = match wall.offset {
        Some(offset) => wall.secs - offset,
        None => zone_to_utc(wall.secs, zone).ok_or_else(|| {
            gerr(
                400,
                "ErrorInvalidTimeZone",
                "The time zone is not supported.",
            )
        })?,
    };
    Ok((utc, wall.secs, zone.to_owned()))
}

fn text<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>, Out> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad(&format!("The property '{key}' must be a string."))),
    }
}

fn flag(v: &Value, key: &str) -> Result<Option<bool>, Out> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(bad(&format!("The property '{key}' must be a boolean."))),
    }
}

fn strings(v: &Value, key: &str) -> Result<Option<Vec<String>>, Out> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|i| {
                i.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| bad(&format!("The property '{key}' must hold strings.")))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(bad(&format!("The property '{key}' must be an array."))),
    }
}

fn body_of(v: &Value) -> Result<Option<(String, bool)>, Out> {
    match v.get("body") {
        None | Some(Value::Null) => Ok(None),
        Some(b @ Value::Object(_)) => {
            let content = text(b, "content")?.unwrap_or_default().to_owned();
            let html = match text(b, "contentType")? {
                None | Some("text" | "Text") => false,
                Some("html" | "HTML" | "Html") => true,
                Some(_) => return Err(bad("The contentType of a body is text or html.")),
            };
            Ok(Some((content, html)))
        }
        Some(_) => Err(bad("The property 'body' must be an object.")),
    }
}

fn title_check(title: &str, max: usize) -> Result<(), Out> {
    if title.chars().count() > max {
        return Err(gerr(
            400,
            "ErrorInvalidRequest",
            "The property is too long.",
        ));
    }
    Ok(())
}

/// What `create` and a `PATCH` of an event read: `event` is changed; `create` demands a start and an end.
pub(super) fn apply_event(
    event: &mut Event,
    v: &Value,
    create: bool,
    title_max: usize,
) -> Result<(), Out> {
    if !v.is_object() {
        return Err(bad("Unable to read JSON request payload."));
    }
    if let Some(subject) = text(v, "subject")? {
        title_check(subject, title_max)?;
        subject.clone_into(&mut event.subject);
    }
    if let Some((content, html)) = body_of(v)? {
        event.notes = content;
        event.html = html;
    }
    if let Some(on) = flag(v, "isAllDay")? {
        event.all_day = on;
    }
    if let Some(place) = v
        .get("location")
        .and_then(|l| text(l, "displayName").transpose())
    {
        event.place = place?.to_owned();
    }
    if let Some(on) = flag(v, "isReminderOn")? {
        event.reminder_on = on;
    }
    if let Some(minutes) = v.get("reminderMinutesBeforeStart").and_then(Value::as_u64) {
        event.reminder_minutes = u32::try_from(minutes).unwrap_or(u32::MAX);
    }
    if let Some(txn) = text(v, "transactionId")? {
        event.txn = Some(txn.to_owned());
    }
    if let Some(list) = strings(v, "categories")? {
        event.categories = list;
    }
    if let Some(importance) = text(v, "importance")? {
        if !matches!(importance, "low" | "normal" | "high") {
            return Err(bad("The importance is low, normal or high."));
        }
        importance.clone_into(&mut event.importance);
    }
    if let Some(Value::Array(list)) = v.get("attendees") {
        event.attendees = list
            .iter()
            .filter_map(|a| a.pointer("/emailAddress/address").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
    }
    times(event, v, create)
}

fn times(event: &mut Event, v: &Value, create: bool) -> Result<(), Out> {
    let start = v.get("start").map(dtz).transpose()?;
    let end = v.get("end").map(dtz).transpose()?;
    if create && (start.is_none() || end.is_none()) {
        return Err(bad("The start and the end of an event are required."));
    }
    for (slot, zone_slot, given) in [
        (&mut event.start, &mut event.zone, start),
        (&mut event.end, &mut event.zone_end, end),
    ] {
        if let Some((utc, wall, zone)) = given {
            if event.all_day {
                if wall.rem_euclid(86_400) != 0 {
                    return Err(bad(
                        "The start and the end of an all-day event must be at midnight.",
                    ));
                }
                *slot = wall;
            } else {
                *slot = utc;
            }
            *zone_slot = zone;
        }
    }
    if event.end < event.start {
        return Err(bad("The end of an event cannot be before its start."));
    }
    Ok(())
}

fn date_of(v: &Value, key: &str) -> Result<Option<Option<(String, String)>>, Out> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(d) => {
            let (_, wall, zone) = dtz(d)?;
            Ok(Some(Some((plain(wall)[..10].to_owned(), zone))))
        }
    }
}

fn local_of(v: &Value, key: &str) -> Result<Option<Option<(String, String)>>, Out> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(d) => {
            let (_, wall, zone) = dtz(d)?;
            Ok(Some(Some((stamp(wall), zone))))
        }
    }
}

const STATUSES: [&str; 5] = [
    "notStarted",
    "inProgress",
    "completed",
    "waitingOnOthers",
    "deferred",
];

/// What a create and a `PATCH` of a task read. `now` is the server's time for `completedDateTime`; `inline_linked` is whether a
/// `linkedResources` array in a create is taken.
pub(super) fn apply_task(
    task: &mut Task,
    v: &Value,
    title_max: usize,
    now: i64,
    inline_linked: bool,
) -> Result<(), Out> {
    if !v.is_object() {
        return Err(bad("Unable to read JSON request payload."));
    }
    if let Some(title) = text(v, "title")? {
        title_check(title, title_max)?;
        title.clone_into(&mut task.title);
    }
    if let Some((content, _)) = body_of(v)? {
        task.notes = content;
    }
    if let Some(importance) = text(v, "importance")? {
        if !matches!(importance, "low" | "normal" | "high") {
            return Err(bad("The importance is low, normal or high."));
        }
        importance.clone_into(&mut task.importance);
    }
    if let Some(status) = text(v, "status")? {
        if !STATUSES.contains(&status) {
            return Err(bad("The status is not one of the task statuses."));
        }
        status.clone_into(&mut task.status);
    }
    if let Some(list) = strings(v, "categories")? {
        task.categories = list;
    }
    if let Some(due) = date_of(v, "dueDateTime")? {
        task.due = due;
    }
    let given = local_of(v, "reminderDateTime")?;
    let on = flag(v, "isReminderOn")?.unwrap_or(task.reminder.is_some());
    let at = given.unwrap_or_else(|| task.reminder.clone());
    if on && at.is_none() {
        return Err(bad("A reminder needs a reminderDateTime."));
    }
    task.reminder = if on { at } else { None };
    if let Some(done) = local_of(v, "completedDateTime")? {
        task.completed = done;
    }
    if task.status == "completed" {
        task.completed
            .get_or_insert_with(|| (stamp(now), "UTC".to_owned()));
    } else {
        task.completed = None;
    }
    if inline_linked {
        if let Some(Value::Array(list)) = v.get("linkedResources") {
            for item in list {
                task.linked.push(linked_of(item)?);
            }
        }
    }
    Ok(())
}

/// One `linkedResource` of a request.
pub(super) fn linked_of(v: &Value) -> Result<Linked, Out> {
    let get = |k: &str| text(v, k).map(|s| s.unwrap_or_default().to_owned());
    Ok(Linked {
        id: String::new(),
        web_url: get("webUrl")?,
        app: get("applicationName")?,
        display: get("displayName")?,
        external_id: get("externalId")?,
    })
}

/// The name of a list in a create or a `PATCH`.
pub(super) fn list_name(v: &Value, title_max: usize) -> Result<Option<String>, Out> {
    let name = text(v, "displayName")?;
    if let Some(n) = name {
        title_check(n, title_max)?;
    }
    Ok(name.map(str::to_owned))
}
