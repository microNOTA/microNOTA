// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON of the fake Google: events, calendar list entries, tasks and task lists as the Calendar and Tasks APIs write them
//! (empty strings and false flags are left out, as Google leaves them out), and the reading of a create or a `PATCH` body with
//! the checks Google makes (a time zone for a local time, an end before the start, a name the resource does not have, a title
//! over its limit). Shapes follow Google's reference pages for `Events`, `CalendarList`, `Tasks` and `Tasklists`.

use serde_json::{json, Map, Value};

use super::store::{Cal, Event, Series, Slot, Task, TaskList};
use super::wire::{date, in_zone, parse_wall, stamp_ms, valid_event_id, zone_known, zone_to_utc};
use super::{gerr, invalid, required, Out};

pub(super) fn etag(seq: u64, updated: i64) -> String {
    format!("\"{updated}{seq:04}\"")
}

/// A time object: `{date}` for a whole day, else `{dateTime, timeZone}` written in the zone asked for.
fn time_json(t: i64, all_day: bool, zone: &str) -> Value {
    if all_day {
        return json!({"date": date(t)});
    }
    let shown = in_zone(t, zone)
        .map(|text| (text, zone))
        .or_else(|| in_zone(t, "UTC").map(|text| (text, "UTC")));
    match shown {
        Some((text, zone)) => json!({"dateTime": text, "timeZone": zone}),
        None => json!({"dateTime": "invalid"}),
    }
}

/// An event as `events.list` and `events.get` write it. `zone` is the `timeZone` parameter, else each end keeps the zone it was
/// made in. A cancelled event is the short form: id, etag, status and, for an instance, where it was in its series.
pub(super) fn event_json(slot: &Slot<Event>, cal: &Cal, zone: Option<&str>) -> Value {
    let e = &slot.value;
    let mut v = Map::new();
    v.insert("kind".into(), json!("calendar#event"));
    v.insert("etag".into(), json!(etag(slot.seq, e.updated)));
    v.insert("id".into(), json!(e.id));
    if slot.gone {
        v.insert("status".into(), json!("cancelled"));
        if let Some(series) = &e.series {
            instance_json(&mut v, series, e, zone);
        }
        return Value::Object(v);
    }
    v.insert("status".into(), json!(e.status));
    v.insert(
        "htmlLink".into(),
        json!(format!(
            "https://www.google.com/calendar/event?eid={}",
            e.id
        )),
    );
    v.insert("created".into(), json!(stamp_ms(e.created)));
    v.insert("updated".into(), json!(stamp_ms(e.updated)));
    for (name, text) in [
        ("summary", &e.summary),
        ("description", &e.description),
        ("location", &e.location),
    ] {
        if !text.is_empty() {
            v.insert(name.into(), json!(text));
        }
    }
    let own = e.creator == "ada@example.com";
    v.insert("creator".into(), json!({"email": e.creator, "self": own}));
    v.insert(
        "organizer".into(),
        json!({"email": cal.id, "displayName": cal.summary, "self": cal.primary}),
    );
    v.insert(
        "start".into(),
        time_json(e.start, e.all_day, zone.unwrap_or(&e.zone)),
    );
    v.insert(
        "end".into(),
        time_json(e.end, e.all_day, zone.unwrap_or(&e.zone_end)),
    );
    if let Some(series) = &e.series {
        instance_json(&mut v, series, e, zone);
    }
    v.insert("iCalUID".into(), json!(format!("{}@google.com", e.id)));
    v.insert("sequence".into(), json!(0));
    if !e.attendees.is_empty() {
        let list: Vec<Value> = e
            .attendees
            .iter()
            .map(|a| json!({"email": a, "responseStatus": "needsAction"}))
            .collect();
        v.insert("attendees".into(), Value::Array(list));
    }
    v.insert("reminders".into(), reminders_json(e));
    v.insert("eventType".into(), json!("default"));
    Value::Object(v)
}

fn instance_json(v: &mut Map<String, Value>, series: &Series, e: &Event, zone: Option<&str>) {
    v.insert("recurringEventId".into(), json!(series.master));
    v.insert(
        "originalStartTime".into(),
        time_json(series.original, e.all_day, zone.unwrap_or(&e.zone)),
    );
}

fn reminders_json(e: &Event) -> Value {
    if e.default_reminders {
        return json!({"useDefault": true});
    }
    let overrides: Vec<Value> = e
        .reminders
        .iter()
        .map(|(method, minutes)| json!({"method": method, "minutes": minutes}))
        .collect();
    json!({"useDefault": false, "overrides": overrides})
}

/// A `calendarList` entry.
pub(super) fn calendar_json(c: &Cal) -> Value {
    let mut v = json!({
        "kind": "calendar#calendarListEntry",
        "etag": format!("\"{}\"", super::wire::fnv(&c.id) % 1_000_000_000_000),
        "id": c.id,
        "summary": c.summary,
        "timeZone": c.zone,
        "colorId": "14",
        "backgroundColor": "#9fe1e7",
        "foregroundColor": "#000000",
        "selected": true,
        "accessRole": c.role.name(),
        "defaultReminders": [{"method": "popup", "minutes": 10}],
        "conferenceProperties": {"allowedConferenceSolutionTypes": ["hangoutsMeet"]},
    });
    if c.primary {
        v["primary"] = json!(true);
    }
    if c.hidden {
        v["hidden"] = json!(true);
    }
    if c.deleted {
        v["deleted"] = json!(true);
    }
    v
}

pub(super) fn task_json(slot: &Slot<Task>, list: &str) -> Value {
    let t = &slot.value;
    let mut v = Map::new();
    v.insert("kind".into(), json!("tasks#task"));
    v.insert("id".into(), json!(t.id));
    v.insert("etag".into(), json!(etag(slot.seq, t.updated)));
    v.insert("title".into(), json!(t.title));
    v.insert("updated".into(), json!(stamp_ms(t.updated)));
    v.insert(
        "selfLink".into(),
        json!(format!(
            "https://www.googleapis.com/tasks/v1/lists/{list}/tasks/{}",
            t.id
        )),
    );
    if let Some(parent) = &t.parent {
        v.insert("parent".into(), json!(parent));
    }
    v.insert("position".into(), json!(t.position));
    if !t.notes.is_empty() {
        v.insert("notes".into(), json!(t.notes));
    }
    v.insert("status".into(), json!(t.status));
    if let Some(day) = &t.due {
        v.insert("due".into(), json!(format!("{day}T00:00:00.000Z")));
    }
    if let Some(at) = t.completed {
        v.insert("completed".into(), json!(stamp_ms(at)));
    }
    if slot.gone {
        v.insert("deleted".into(), json!(true));
    }
    if t.hidden {
        v.insert("hidden".into(), json!(true));
    }
    v.insert("links".into(), json!([]));
    v.insert(
        "webViewLink".into(),
        json!(format!("https://tasks.google.com/task/{}?sa=6", t.id)),
    );
    Value::Object(v)
}

pub(super) fn list_json(l: &TaskList, seq: u64) -> Value {
    json!({
        "kind": "tasks#taskList",
        "id": l.id,
        "etag": etag(seq, l.updated),
        "title": l.title,
        "updated": stamp_ms(l.updated),
        "selfLink": format!("https://www.googleapis.com/tasks/v1/users/@me/lists/{}", l.id),
    })
}

/// A field that may be text, or `null` to clear it in a `PATCH`.
fn text_field(value: &Value, name: &str) -> Result<String, Out> {
    match value {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        _ => Err(invalid(&format!("Invalid value for: {name}"))),
    }
}

/// `start` or `end` of a body: the instant, whether it is a date, and the zone it is written in.
fn time_field(value: &Value, name: &str, cal_zone: &str) -> Result<(i64, bool, String), Out> {
    let Value::Object(map) = value else {
        return Err(invalid(&format!("Invalid value for: {name} time")));
    };
    let day = map.get("date").filter(|v| !v.is_null());
    let time = map.get("dateTime").filter(|v| !v.is_null());
    let zone = map.get("timeZone").and_then(Value::as_str);
    match (day, time) {
        (Some(Value::String(day)), None) => match parse_wall(day) {
            Some(w) if !w.timed => Ok((w.secs, true, cal_zone.to_owned())),
            _ => Err(invalid(&format!("Invalid {name} time."))),
        },
        (None, Some(Value::String(text))) => {
            let Some(wall) = parse_wall(text).filter(|w| w.timed) else {
                return Err(invalid(&format!("Invalid {name} time.")));
            };
            if zone.is_some_and(|z| !zone_known(z)) {
                return Err(invalid(&format!(
                    "Invalid time zone definition for {name} time."
                )));
            }
            match wall.offset {
                Some(offset) => Ok((
                    wall.secs - offset,
                    false,
                    zone.unwrap_or(cal_zone).to_owned(),
                )),
                None => {
                    let zone = zone.ok_or_else(|| {
                        required(&format!("Missing time zone definition for {name} time."))
                    })?;
                    let at = zone_to_utc(wall.secs, zone).ok_or_else(|| {
                        invalid(&format!("Invalid time zone definition for {name} time."))
                    })?;
                    Ok((at, false, zone.to_owned()))
                }
            }
        }
        (None, None) => Err(required(&format!("Missing {name} time."))),
        _ => Err(invalid(&format!("Invalid {name} time."))),
    }
}

fn reminders_field(e: &mut Event, value: &Value) -> Result<(), Out> {
    let bad = || invalid("Invalid reminders.");
    let Value::Object(map) = value else {
        return Err(bad());
    };
    let use_default = map
        .get("useDefault")
        .map(|v| v.as_bool().ok_or_else(bad))
        .transpose()?
        .unwrap_or(false);
    let mut list = Vec::new();
    if let Some(over) = map.get("overrides").filter(|v| !v.is_null()) {
        let items = over.as_array().ok_or_else(bad)?;
        if items.len() > 5 {
            return Err(gerr(
                400,
                "cannotUseDefaultRemindersAndSpecifyOverride",
                "Too many reminder overrides.",
            ));
        }
        for item in items {
            let method = item.get("method").and_then(Value::as_str).ok_or_else(bad)?;
            let minutes = item
                .get("minutes")
                .and_then(Value::as_u64)
                .filter(|m| *m <= 40_320)
                .ok_or_else(bad)?;
            if !matches!(method, "popup" | "email") {
                return Err(bad());
            }
            list.push((
                method.to_owned(),
                u32::try_from(minutes).map_err(|_| bad())?,
            ));
        }
        if use_default && !list.is_empty() {
            return Err(gerr(
                400,
                "cannotUseDefaultRemindersAndSpecifyOverride",
                "Cannot specify both default reminders and overrides at the same time.",
            ));
        }
    }
    e.default_reminders = use_default;
    e.reminders = list;
    Ok(())
}

const IGNORED_EVENT: [&str; 22] = [
    "kind",
    "etag",
    "htmlLink",
    "created",
    "updated",
    "creator",
    "organizer",
    "iCalUID",
    "sequence",
    "eventType",
    "originalStartTime",
    "recurringEventId",
    "transparency",
    "visibility",
    "colorId",
    "guestsCanModify",
    "guestsCanInviteOthers",
    "guestsCanSeeOtherGuests",
    "anyoneCanAddSelf",
    "locked",
    "source",
    "hangoutLink",
];

/// Reads a create (`create`) or a `PATCH` body into an event: a field that is there replaces, `null` clears, the rest stays.
pub(super) fn apply_event(
    event: &mut Event,
    body: &Value,
    create: bool,
    cal_zone: &str,
) -> Result<(), Out> {
    let Value::Object(map) = body else {
        return Err(invalid("Invalid JSON payload received."));
    };
    let mut start = None;
    let mut end = None;
    for (name, value) in map {
        match name.as_str() {
            "id" => {
                let id = value.as_str().unwrap_or_default();
                if create {
                    if !valid_event_id(id) {
                        return Err(invalid("Invalid resource id value."));
                    }
                    event.id = id.to_owned();
                } else if id != event.id {
                    return Err(invalid("The id of an event cannot be changed."));
                }
            }
            "summary" => event.summary = text_field(value, name)?,
            "description" => event.description = text_field(value, name)?,
            "location" => event.location = text_field(value, name)?,
            "start" => start = Some(time_field(value, "start", cal_zone)?),
            "end" => end = Some(time_field(value, "end", cal_zone)?),
            "reminders" => reminders_field(event, value)?,
            "status" => match value.as_str() {
                Some(s @ ("confirmed" | "tentative")) => event.status = s.to_owned(),
                _ => return Err(invalid("Invalid value for: status")),
            },
            "attendees" => {
                let list = value
                    .as_array()
                    .ok_or_else(|| invalid("Invalid value for: attendees"))?;
                event.attendees = list
                    .iter()
                    .filter_map(|a| a.get("email").and_then(Value::as_str).map(str::to_owned))
                    .collect();
            }
            "recurrence" => return Err(invalid("Recurring events are not modelled by the fake.")),
            other if IGNORED_EVENT.contains(&other) => {}
            other => {
                return Err(invalid(&format!(
                    "Invalid JSON payload received. Unknown name \"{other}\": Cannot find field."
                )))
            }
        }
    }
    if create && (start.is_none() || end.is_none()) {
        return Err(required(if start.is_none() {
            "Missing start time."
        } else {
            "Missing end time."
        }));
    }
    let was_all_day = event.all_day;
    if let Some((at, all_day, zone)) = start {
        event.start = at;
        event.all_day = all_day;
        event.zone = zone;
    }
    let mixed = || invalid("The start and end times must both be dates or both be times.");
    match end {
        Some((at, all_day, zone)) => {
            if all_day != event.all_day {
                return Err(mixed());
            }
            event.end = at;
            event.zone_end = zone;
        }
        None if event.all_day != was_all_day => return Err(mixed()),
        None => {}
    }
    let empty = if event.all_day {
        event.end <= event.start
    } else {
        event.end < event.start
    };
    if empty {
        return Err(gerr(
            400,
            "timeRangeEmpty",
            "The specified time range is empty.",
        ));
    }
    Ok(())
}

const IGNORED_TASK: [&str; 10] = [
    "kind",
    "id",
    "etag",
    "updated",
    "selfLink",
    "position",
    "parent",
    "links",
    "webViewLink",
    "assignmentInfo",
];

/// Reads a create or a `PATCH` body into a task. `now` (ms) is the completion time when a task becomes completed.
pub(super) fn apply_task(
    task: &mut Task,
    body: &Value,
    now: i64,
    title_max: usize,
    notes_max: usize,
) -> Result<(), Out> {
    let Value::Object(map) = body else {
        return Err(invalid("Invalid JSON payload received."));
    };
    let mut completed = None;
    for (name, value) in map {
        match name.as_str() {
            "title" => {
                task.title = text_field(value, name)?;
                if task.title.chars().count() > title_max {
                    return Err(invalid("Invalid value for: title is too long."));
                }
            }
            "notes" => {
                task.notes = text_field(value, name)?;
                if task.notes.chars().count() > notes_max {
                    return Err(invalid("Invalid value for: notes is too long."));
                }
            }
            "status" => match value.as_str() {
                Some("needsAction") => {
                    task.status = "needsAction".to_owned();
                    task.completed = None;
                    task.hidden = false;
                }
                Some("completed") => {
                    if task.status != "completed" {
                        task.completed = Some(now);
                    }
                    task.status = "completed".to_owned();
                }
                _ => return Err(invalid("Invalid value for: status")),
            },
            "due" => match value {
                Value::Null => task.due = None,
                Value::String(text) => match parse_wall(text).filter(|w| w.timed) {
                    Some(_) => task.due = Some(text[..10].to_owned()),
                    None => {
                        return Err(invalid(&format!(
                            "Invalid value for: Invalid format: \"{text}\" is malformed"
                        )))
                    }
                },
                _ => return Err(invalid("Invalid value for: due")),
            },
            "completed" => match value {
                Value::Null => completed = Some(None),
                Value::String(text) => {
                    let wall = parse_wall(text).filter(|w| w.timed && w.offset.is_some());
                    let ms = wall.map(|w| (w.secs - w.offset.unwrap_or(0)) * 1_000);
                    completed = Some(Some(
                        ms.ok_or_else(|| invalid("Invalid value for: completed"))?,
                    ));
                }
                _ => return Err(invalid("Invalid value for: completed")),
            },
            "hidden" => task.hidden = value.as_bool().unwrap_or(task.hidden),
            "deleted" => {
                if value.as_bool() == Some(true) {
                    return Err(invalid("A task is deleted with a DELETE request."));
                }
            }
            other if IGNORED_TASK.contains(&other) => {}
            other => {
                return Err(invalid(&format!(
                    "Invalid JSON payload received. Unknown name \"{other}\": Cannot find field."
                )))
            }
        }
    }
    if let Some(at) = completed {
        task.completed = at;
    }
    if task.status == "completed" && task.completed.is_none() {
        task.completed = Some(now);
    }
    Ok(())
}
