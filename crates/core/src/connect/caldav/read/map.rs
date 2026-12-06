// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! From one object to the device's items: events as one item per occurrence, tasks as one item, and the deletions the object implies.
//!
//! **Events.** The expander ([`Series`]) gives the occurrences inside the read's window; an event that repeats not at all is always
//! delivered, wherever it lies (the device follows a linked one that moved out of the window and passes an unlinked one). Each item is
//! linked by the `UID`, the `ETag`, the object's address and, for a series, the occurrence's id. A series the expander cannot follow
//! brings its first instance and the refusal *repeat rule*. An occurrence the device holds and the object no longer yields (an
//! `EXDATE`, a changed rule, a cancelled override) comes back as a deletion, but only for the days the expansion covered and only when
//! it ran whole.
//!
//! **Tasks.** One item for the first `VTODO`; `STATUS:CANCELLED` is a deletion, a due date without a zone the device does not know and a
//! `VTIMEZONE` does not define is the item's refusal. A task that repeats is delivered as its current instance with `repeats` set.
//!
//! **Times.** A `Z` time is UTC, a floating one takes the device's zone later (`zone: None`), a `TZID` of the zone table keeps its name,
//! and one only the object's `VTIMEZONE` defines is told as the same instant in UTC. A `TZID` nobody defines is the item's refusal:
//! guessing a zone would move the event.
//!
//! **Alarms.** A relative trigger before the start (for a task, before the due time) is a reminder *before*; one after the start is
//! left out, an alarm related to the end is converted by the event's length, and an absolute one is kept for an event that does not
//! repeat. The device's own alarms (the splice's marker) are not read back.

use super::known::{Known, KnownLink};
use super::object::{Object, Part, Trigger};
use super::out::{name, Out};
use crate::connect::apply::fold::caldav_priority_from;
use crate::connect::caldav::Want;
use crate::connect::conv::{RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When};
use crate::connect::push::parse_key;
use crate::connect::{Epoch, Reason, Window};
use crate::date::{local_date_time, to_utc, CivilDate, Clock};
use crate::text::ical::{parse_local, unescape, When as Ical, Zones};
use crate::text::rrule::{Bounds, Occurrence, Repeat, Source};
use crate::time::UnixSecs;
use crate::tz::{TzRule, UTC};
use crate::tzdb;

/// What the mapping needs to know about the read.
pub(super) struct Env<'a> {
    pub want: Want,
    pub collection: &'a str,
    pub epoch: Epoch,
    pub zone: &'a TzRule,
    pub window: Option<Window>,
    pub known: &'a dyn Known,
}

/// The items of one object that answered with `etag`, and what they imply, into `out`.
pub(super) fn object(
    obj: &Object,
    zones: &Zones,
    env: &Env<'_>,
    href: &str,
    etag: &str,
    out: &mut Out,
) {
    match env.want {
        Want::Events => events(obj, zones, env, (href, etag), out),
        Want::Tasks => task(obj, zones, env, (href, etag), out),
    }
}

/// The object is gone (a `404`, a cancelled master): every link the device holds there is deleted.
pub(super) fn gone(env: &Env<'_>, href: &str, out: &mut Out) {
    for link in env.known.links(href) {
        out.item(&deletion(href, &link));
    }
}

fn deletion(href: &str, link: &KnownLink) -> RemoteItem {
    RemoteItem::gone(RemoteRef {
        id: link.id.clone(),
        version: link.version.clone(),
        href: Some(href.to_owned()),
        occ: link.occ.clone(),
    })
}

fn day_time(local: &crate::text::ical::Local) -> Option<(CivilDate, Option<Clock>)> {
    Some((local.date()?, Clock::new(local.hour, local.minute)))
}

fn utc_when(at: UnixSecs) -> Result<When, Reason> {
    let t = local_date_time(at, &UTC).ok_or(Reason::Malformed)?;
    Ok(When {
        date: t.date,
        time: Some(t.clock),
        zone: tzdb::canonical("UTC").map(str::to_owned),
    })
}

fn when_of(w: &Ical<'_>, zones: &Zones, zone: &TzRule) -> Result<When, Reason> {
    let (date, time) = day_time(w.local()).ok_or(Reason::Malformed)?;
    match w {
        Ical::Date(_) => Ok(When::day(date)),
        Ical::Floating(_) => Ok(When {
            date,
            time,
            zone: None,
        }),
        Ical::Utc(_) => Ok(When {
            date,
            time,
            zone: tzdb::canonical("UTC").map(str::to_owned),
        }),
        Ical::Zoned(_, id) => match tzdb::canonical(id) {
            Some(name) => Ok(When {
                date,
                time,
                zone: Some(name.to_owned()),
            }),
            None => utc_when(w.instant(zones, zone).ok_or(Reason::Malformed)?),
        },
    }
}

fn instant(w: &Ical<'_>, zones: &Zones, zone: &TzRule) -> Option<UnixSecs> {
    match w {
        Ical::Date(l) => Some(to_utc(l.date()?, None, zone)),
        other => other.instant(zones, zone),
    }
}

fn text(value: Option<&str>) -> String {
    value.map(|v| unescape(v).into_owned()).unwrap_or_default()
}

fn modified(parts: [&Part; 2], zones: &Zones, zone: &TzRule) -> Option<UnixSecs> {
    let raw = parts[0].modified.as_ref().or(parts[1].modified.as_ref())?;
    instant(&raw.when()?, zones, zone)
}

/// The reminders of `alarms`. `start` is the instant they count from and `length` the seconds from it to the end (events).
fn reminders(
    alarms: &[Trigger],
    start: Option<UnixSecs>,
    length: Option<i64>,
    repeats: bool,
    zones: &Zones,
    zone: &TzRule,
) -> Vec<RemoteReminder> {
    let minutes = |secs: i64| u32::try_from(secs / 60).ok().map(RemoteReminder::Before);
    let mut out: Vec<RemoteReminder> = Vec::new();
    for alarm in alarms {
        let made = match alarm {
            Trigger::Before { secs, end: false } if start.is_some() => minutes(*secs),
            Trigger::Before { secs, end: true } => length.and_then(|l| minutes(*secs - l)),
            Trigger::Before { .. } => None,
            Trigger::At(raw) if !repeats => raw
                .when()
                .and_then(|w| instant(&w, zones, zone))
                .map(RemoteReminder::At),
            Trigger::At(_) => None,
        };
        if let Some(r) = made.filter(|r| !out.contains(r)) {
            out.push(r);
        }
    }
    out
}

fn bounds(env: &Env<'_>, repeats: bool) -> Option<Bounds> {
    match env.window.filter(|_| repeats) {
        Some(w) => Some(Bounds::new(w.from, w.to)),
        None => Some(Bounds::new(
            CivilDate::new(1970, 1, 1)?,
            CivilDate::new(2100, 12, 31)?,
        )),
    }
}

/// A deletion for every link of the object that the new items do not replace.
fn vanished(env: &Env<'_>, known: &[KnownLink], href: &str, items: &[RemoteItem], out: &mut Out) {
    for link in known {
        let replaced = items
            .iter()
            .any(|item| item.link.occ.as_deref() == link.occ.as_deref());
        let covered = link.occ.as_deref().is_none_or(|id| {
            let day = parse_local(id).and_then(|(l, _)| l.date());
            match (env.window, day) {
                (Some(w), Some(day)) => w.from <= day && day <= w.to,
                (Some(_), None) => false,
                (None, _) => true,
            }
        });
        if !replaced && covered {
            out.item(&deletion(href, link));
        }
    }
}

fn refuse_all(who: Option<String>, reason: Reason, out: &mut Out) {
    out.refuse(who, reason);
}

fn events(obj: &Object, zones: &Zones, env: &Env<'_>, at: (&str, &str), out: &mut Out) {
    let (href, etag) = at;
    let parts: Vec<&Part> = obj.parts.iter().filter(|p| !p.todo).collect();
    let master = parts.iter().copied().find(|p| !p.has_id);
    let uid = master
        .or(parts.first().copied())
        .and_then(|p| p.uid.as_deref());
    let who = name(uid, href);
    let Some(master) = master else {
        if parts.is_empty() {
            return gone(env, href, out);
        }
        return refuse_all(who, Reason::Malformed, out);
    };
    let Some(uid) = master.uid.as_deref() else {
        return refuse_all(who, Reason::Malformed, out);
    };
    if master.cancelled {
        return gone(env, href, out);
    }
    let repeats = obj.series.repeats();
    let expanded = bounds(env, repeats).ok_or(Reason::Malformed).and_then(|b| {
        obj.series
            .expand(zones, env.zone, b)
            .map_err(|_| Reason::Malformed)
    });
    let expanded = match expanded {
        Ok(expanded) => expanded,
        Err(reason) => return refuse_all(who, reason, out),
    };
    let overrides: Vec<&Part> = parts.iter().copied().filter(|p| p.has_id).collect();
    let mut items = Vec::with_capacity(expanded.occurrences.len());
    for occ in &expanded.occurrences {
        let part = match occ.source {
            Source::Override(i) => overrides.get(i).copied().unwrap_or(master),
            _ => master,
        };
        let made = event_item(
            obj,
            occ,
            [part, master],
            repeats,
            (uid, href, etag),
            zones,
            env,
        );
        match made {
            Ok(item) => items.push(item),
            Err(reason) => return refuse_all(who, reason, out),
        }
    }
    if let Some(reason) = items.iter().find_map(|i| i.check().err()) {
        return refuse_all(who, reason, out);
    }
    for item in &items {
        out.item(item);
    }
    match expanded.repeat {
        Repeat::Whole => vanished(env, &env.known.links(href), href, &items, out),
        Repeat::Cut => {}
        Repeat::Outside(_) => out.refuse(who, Reason::Repeat),
    }
}

fn event_item(
    obj: &Object,
    occ: &Occurrence<'_>,
    parts: [&Part; 2],
    repeats: bool,
    ids: (&str, &str, &str),
    zones: &Zones,
    env: &Env<'_>,
) -> Result<RemoteItem, Reason> {
    let (uid, href, etag) = ids;
    let [part, master] = parts;
    let fields = obj.series.fields(occ.source);
    let start = when_of(&occ.start, zones, env.zone)?;
    let end = when_of(&occ.end, zones, env.zone)?;
    let length = match (&occ.start, &occ.end) {
        (Ical::Date(_), _) | (_, Ical::Date(_)) => None,
        (s, e) => instant(s, zones, env.zone)
            .zip(instant(e, zones, env.zone))
            .map(|(s, e)| e.get() - s.get()),
    };
    let alarms = if part.alarms.is_empty() {
        &master.alarms
    } else {
        &part.alarms
    };
    let fields = RemoteFields {
        title: text(fields.summary),
        notes: text(fields.description),
        place: text(fields.location),
        start: Some(start),
        end: Some(end),
        reminders: reminders(alarms, Some(occ.at), length, repeats, zones, env.zone),
        ..RemoteFields::default()
    };
    let link = RemoteRef {
        id: uid.to_owned(),
        version: etag.to_owned(),
        href: Some(href.to_owned()),
        occ: repeats.then(|| occ.id.clone()),
    };
    let mut item = RemoteItem::new(link, fields);
    item.modified = modified([part, master], zones, env.zone);
    item.key = (!repeats && parse_key(env.epoch, uid).is_some()).then(|| uid.to_owned());
    Ok(item)
}

fn task(obj: &Object, zones: &Zones, env: &Env<'_>, at: (&str, &str), out: &mut Out) {
    let (href, etag) = at;
    let Some(todo) = obj.parts.iter().find(|p| p.todo && !p.has_id) else {
        return gone(env, href, out);
    };
    let who = name(todo.uid.as_deref(), href);
    let Some(uid) = todo.uid.as_deref() else {
        return refuse_all(who, Reason::Malformed, out);
    };
    if todo.cancelled {
        return gone(env, href, out);
    }
    let made = task_item(todo, (uid, href, etag), zones, env);
    let item = match made {
        Ok(item) => item,
        Err(reason) => return refuse_all(who, reason, out),
    };
    if let Err(reason) = item.check() {
        return refuse_all(who, reason, out);
    }
    out.item(&item);
    vanished(env, &env.known.links(href), href, &[item], out);
}

fn task_item(
    todo: &Part,
    ids: (&str, &str, &str),
    zones: &Zones,
    env: &Env<'_>,
) -> Result<RemoteItem, Reason> {
    let (uid, href, etag) = ids;
    let due = match todo.due.as_ref() {
        Some(raw) => Some(raw.when().ok_or(Reason::Malformed)?),
        None => None,
    };
    let due_at = due.as_ref().and_then(|w| instant(w, zones, env.zone));
    let done_at = todo
        .done_at
        .as_ref()
        .and_then(|raw| raw.when())
        .and_then(|w| instant(&w, zones, env.zone));
    let done = todo.completed || todo.done_at.is_some() || todo.percent.is_some_and(|p| p >= 100);
    let fields = RemoteFields {
        list: Some(env.collection.to_owned()),
        title: text(todo.summary.as_deref()),
        notes: text(todo.description.as_deref()),
        due: due
            .as_ref()
            .map(|w| when_of(w, zones, env.zone))
            .transpose()?,
        priority: todo.priority.map(|p| caldav_priority_from(Some(p))),
        tags: todo.tags.clone(),
        reminders: reminders(&todo.alarms, due_at, None, todo.rule, zones, env.zone),
        done,
        done_at: done_at.filter(|_| done),
        repeats: todo.rule,
        ..RemoteFields::default()
    };
    let link = RemoteRef {
        id: uid.to_owned(),
        version: etag.to_owned(),
        href: Some(href.to_owned()),
        occ: None,
    };
    let mut item = RemoteItem::new(link, fields);
    item.modified = modified([todo, todo], zones, env.zone);
    item.key = parse_key(env.epoch, uid).is_some().then(|| uid.to_owned());
    Ok(item)
}
