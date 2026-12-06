// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The other side's fields on a device row: `task` and `event` lay a
//! [`RemoteItem`]'s fields over the device's row (or a new one), field by field, keeping what the other side cannot hold
//! (`fold`), and say whether anything differs. Nothing here stamps or links the row.

use super::fold;
use super::{Env, Made, Merged, Row};
use crate::agenda::journal::{
    BodyRow, EndRow, EventRow, OriginRow, ReminderRow, ReminderSpecRow, ReminderStateRow,
    SourceRow, TaskRow, WhenRow,
};
use crate::agenda::model::REMINDERS_MAX;
use crate::connect::conv::{RemoteItem, RemoteReminder, When as RemoteWhen};
use crate::connect::{Kind, Reason};
use crate::date::{self, CivilDate, Clock};
use crate::normalise;
use crate::time::UnixSecs;
use crate::tzdb;

/// `Project::INBOX`'s number: where a task goes that no list maps to.
const INBOX: u32 = 1;

/// A local date with an optional time of day and the zone it was meant in; a date alone is a whole day.
#[derive(Clone, PartialEq, Eq)]
struct Moment {
    date: CivilDate,
    time: Option<Clock>,
    zone: String,
}

impl Moment {
    fn instant(&self) -> Result<UnixSecs, Reason> {
        let rule = tzdb::lookup(&self.zone).ok_or(Reason::Malformed)?;
        Ok(date::to_utc(self.date, self.time, &rule))
    }

    /// The same day (whole days) or the same instant (timed): a zone that names the same moment differently is the same.
    fn same(&self, other: &Moment) -> Result<bool, Reason> {
        match (self.time, other.time) {
            (None, None) => Ok(self.date == other.date),
            (Some(_), Some(_)) => Ok(self.instant()? == other.instant()?),
            _ => Ok(false),
        }
    }
}

fn zone_of(name: Option<&str>, env: &Env) -> Result<String, Reason> {
    tzdb::canonical(name.unwrap_or(env.zone))
        .map(str::to_owned)
        .ok_or(Reason::Malformed)
}

/// A floating time takes the device's zone; a zone the table does not know is the item's refusal.
fn remote_moment(w: &RemoteWhen, env: &Env) -> Result<Moment, Reason> {
    Ok(Moment {
        date: w.date,
        time: w.time,
        zone: zone_of(w.zone.as_deref(), env)?,
    })
}

fn device_moment(
    date: &Option<String>,
    time: &Option<String>,
    zone: &Option<String>,
    env: &Env,
) -> Result<Option<Moment>, Reason> {
    let Some(date) = date else { return Ok(None) };
    let time = match time {
        Some(t) => Some(Clock::parse(t).ok_or(Reason::Malformed)?),
        None => None,
    };
    Ok(Some(Moment {
        date: CivilDate::parse(date).ok_or(Reason::Malformed)?,
        time,
        zone: zone_of(zone.as_deref(), env)?,
    }))
}

/// Whether the device's event starts at the moment the other side says: the same instant for a timed start (to the minute),
/// the same day for a whole day. A start that does not read is no match.
pub(super) fn same_start(row: &EventRow, remote: &RemoteWhen, env: &Env) -> bool {
    let was = device_moment(&row.start_date, &row.start_time, &row.zone, env);
    match (was, remote_moment(remote, env)) {
        (Ok(Some(was)), Ok(start)) => was.same(&start).unwrap_or(false),
        _ => false,
    }
}

// --- reminders ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Before(u32),
    /// The minute, since the epoch.
    At(i64),
}

fn device_key(r: &ReminderRow, env: &Env) -> Result<Key, Reason> {
    match &r.spec {
        ReminderSpecRow::Before(m) => Ok(Key::Before(*m)),
        ReminderSpecRow::At(w) => {
            let at = device_moment(&Some(w.date.clone()), &w.time, &Some(w.zone.clone()), env)?
                .filter(|m| m.time.is_some())
                .ok_or(Reason::Malformed)?;
            Ok(Key::At(at.instant()?.get() / 60))
        }
    }
}

fn remote_key(r: &RemoteReminder) -> Key {
    match r {
        RemoteReminder::Before(m) => Key::Before(*m),
        RemoteReminder::At(t) => Key::At(t.get() / 60),
    }
}

/// A reminder of the other side as a device row: marked `o`, pending.
fn remote_row(r: &RemoteReminder, env: &Env) -> Result<ReminderRow, Reason> {
    let spec = match r {
        RemoteReminder::Before(m) => ReminderSpecRow::Before(*m),
        RemoteReminder::At(t) => {
            let zone = zone_of(None, env)?;
            let rule = tzdb::lookup(&zone).ok_or(Reason::Malformed)?;
            let local = date::local_date_time(*t, &rule).ok_or(Reason::Malformed)?;
            ReminderSpecRow::At(WhenRow {
                date: local.date.to_string(),
                time: Some(local.clock.to_string()),
                zone,
            })
        }
    };
    Ok(ReminderRow {
        spec,
        state: ReminderStateRow::Pending,
        o: true,
    })
}

/// The reminders after a read. The ones the other side holds (`fold::reminders_held`) are compared with what it says;
/// when they agree nothing changes (states and the `o` marks stay), else the other side's list replaces them (a reminder
/// both have keeps its row) and the ones it cannot hold stay behind.
fn reminders(
    kind: Kind,
    event: bool,
    device: &[ReminderRow],
    remote: &[RemoteReminder],
    env: &Env,
) -> Result<Vec<ReminderRow>, Reason> {
    let (held, rest) = device.split_at(fold::reminders_held(kind, event, device.len()));
    let mut have = held
        .iter()
        .map(|r| device_key(r, env))
        .collect::<Result<Vec<_>, _>>()?;
    let mut said: Vec<Key> = remote.iter().map(remote_key).collect();
    crate::sorted::ordered(&mut have);
    crate::sorted::ordered(&mut said);
    if (kind == Kind::Google && !event) || have == said {
        return Ok(device.to_vec());
    }
    let mut out = Vec::new();
    for r in remote {
        let key = remote_key(r);
        let own = held
            .iter()
            .find(|row| device_key(row, env).is_ok_and(|k| k == key));
        out.push(match own {
            Some(row) => row.clone(),
            None => remote_row(r, env)?,
        });
    }
    out.extend(rest.iter().cloned());
    out.truncate(REMINDERS_MAX);
    Ok(out)
}

// --- tasks ----------------------------------------------------------------------------------

fn new_task(env: &Env) -> TaskRow {
    TaskRow {
        id: 0,
        body: BodyRow {
            title: String::new(),
            description: String::new(),
            project_id: env.project.unwrap_or(INBOX),
            labels: Vec::new(),
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: Vec::new(),
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Page,
        created: env.now.get(),
        changed: env.now.get(),
        remote_id: String::new(),
        link: None,
    }
}

/// The due date after a read: the other side's, unless it is the coarser form of the device's own (a Google date for a
/// date and time; To Do's date alone): then a moved date replaces the date and keeps the time.
fn due(
    kind: Kind,
    device: Option<Moment>,
    remote: Option<Moment>,
) -> Result<Option<Moment>, Reason> {
    let (Some(d), Some(r)) = (&device, &remote) else {
        return Ok(remote);
    };
    if kind != Kind::CalDav && r.time.is_none() && d.time.is_some() {
        return Ok(Some(Moment {
            date: r.date,
            time: d.time,
            zone: d.zone.clone(),
        }));
    }
    Ok(Some(if d.same(r)? { d.clone() } else { r.clone() }))
}

/// The priority after a read: the device's own while the other side's value is what it would say for it.
fn priority(kind: Kind, device: u8, remote: Option<u8>) -> u8 {
    match fold::priority(kind, device) {
        None => device,
        Some(said) if said == remote.unwrap_or(0) => device,
        Some(_) => remote.unwrap_or(0),
    }
}

/// The tags to set (`None`: the device's stay). Names match the way `normalise` matches them.
fn tags(kind: Kind, device: &[String], remote: &[String]) -> Option<Vec<String>> {
    if !fold::holds_tags(kind) {
        return None;
    }
    let mut seen = Vec::<String>::new();
    let mut names = Vec::<String>::new();
    for name in remote {
        let key = normalise::key(name);
        if !key.is_empty() && !seen.contains(&key) {
            seen.push(key);
            names.push(name.clone());
        }
    }
    let mut have: Vec<String> = device.iter().map(|n| normalise::key(n)).collect();
    crate::sorted::ordered(&mut have);
    have.dedup();
    crate::sorted::ordered(&mut seen);
    (have != seen).then_some(names)
}

/// A task over the device's `held` row and tag names, or a new one.
pub(super) fn task(
    held: Option<(&TaskRow, &[String])>,
    remote: &RemoteItem,
    env: &Env,
) -> Result<Merged, Reason> {
    let f = &remote.fields;
    let base = held.map_or_else(|| new_task(env), |(row, _)| row.clone());
    let mut row = base.clone();
    if !f.title.is_empty() {
        row.body.title = f.title.clone();
    } else if held.is_none() {
        return Err(Reason::Malformed);
    }
    row.body.description = f.notes.clone();
    if let (Some(project), true) = (env.project, held.is_some()) {
        row.body.project_id = project;
    }
    row.body.priority = priority(env.kind, base.body.priority, f.priority);

    let was = device_moment(
        &base.body.due_date,
        &base.body.due_time,
        &base.body.zone,
        env,
    )?;
    let wanted = f.due.as_ref().map(|w| remote_moment(w, env)).transpose()?;
    let now_due = due(env.kind, was.clone(), wanted)?;
    if now_due != was {
        row.body.due_date = now_due.as_ref().map(|m| m.date.to_string());
        row.body.due_time = now_due.as_ref().and_then(|m| m.time.map(|t| t.to_string()));
        row.body.zone = now_due.map(|m| m.zone);
        row.body.date_phrase.clear();
        row.body.date_origin = OriginRow::Unknown;
    }

    row.body.reminders = reminders(env.kind, false, &base.body.reminders, &f.reminders, env)?;
    set_done(&mut row, &base, remote, env);

    let names = held.map_or(&[][..], |(_, names)| names);
    let tags = tags(env.kind, names, &f.tags);
    let same = held.is_some() && row == base && tags.is_none();
    Ok(Merged {
        made: Made {
            row: Row::Task(row),
            tags,
        },
        same,
    })
}

/// Done and reopen with the time they happened: the other side's, else the one the device has, else the
/// time the other side says it changed, else now. A reopened task has no done time.
fn set_done(row: &mut TaskRow, base: &TaskRow, remote: &RemoteItem, env: &Env) {
    if !remote.fields.done {
        row.done = false;
        row.done_at = None;
        return;
    }
    row.done = true;
    row.done_at = remote
        .fields
        .done_at
        .map(UnixSecs::get)
        .or(base.done.then_some(base.done_at).flatten())
        .or(remote.modified.map(UnixSecs::get))
        .or(Some(env.now.get()));
}

// --- events ---------------------------------------------------------------------------------

fn new_event(env: &Env) -> EventRow {
    EventRow {
        id: 0,
        title: String::new(),
        start_date: None,
        start_time: None,
        zone: None,
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Page,
        created: env.now.get(),
        changed: env.now.get(),
        remote_id: String::new(),
        link: None,
    }
}

/// The end of a remote event in the device's terms: whole days end on their last day (the other side states
/// the day after), a timed end in the start's zone is kept as it is, anything else (another zone, a day against a time)
/// as the start and the length in minutes; an end that does not follow the start is none.
fn end_of(start: &Moment, end: Option<Moment>) -> Result<EndRow, Reason> {
    let Some(end) = end else {
        return Ok(EndRow::Point);
    };
    match (start.time, end.time) {
        (None, None) => Ok(match end.date.add_days(-1) {
            Some(last) if last > start.date => EndRow::Until {
                date: last.to_string(),
                time: None,
            },
            _ => EndRow::Point,
        }),
        (Some(s), Some(e)) if start.zone == end.zone => Ok(if (end.date, e) > (start.date, s) {
            EndRow::Until {
                date: end.date.to_string(),
                time: Some(e.to_string()),
            }
        } else {
            EndRow::Point
        }),
        _ => {
            let minutes = (end.instant()?.get() - start.instant()?.get()) / 60;
            Ok(match u32::try_from(minutes) {
                Ok(0) => EndRow::Point,
                Ok(m) => EndRow::Length(m),
                Err(_) if minutes > 0 => EndRow::Length(u32::MAX),
                Err(_) => EndRow::Point,
            })
        }
    }
}

#[derive(PartialEq, Eq)]
enum EndKey {
    Day(CivilDate),
    Instant(i64),
}

/// Where an event ends, for comparing two spellings of it: the last day of a whole-day event, the instant of a timed one.
fn end_key(start: &Moment, end: &EndRow) -> Result<EndKey, Reason> {
    let day = |text: &str| CivilDate::parse(text).ok_or(Reason::Malformed);
    if start.time.is_none() {
        return Ok(EndKey::Day(match end {
            EndRow::Point => start.date,
            EndRow::Until { date, .. } => day(date)?,
            EndRow::Length(m) => start
                .date
                .add_days(i64::from(*m / 1440))
                .ok_or(Reason::Malformed)?,
        }));
    }
    let from = start.instant()?.get();
    Ok(EndKey::Instant(match end {
        EndRow::Point => from,
        EndRow::Length(m) => from + i64::from(*m) * 60,
        EndRow::Until { date, time } => Moment {
            date: day(date)?,
            time: time
                .as_deref()
                .map(|t| Clock::parse(t).ok_or(Reason::Malformed))
                .transpose()?,
            zone: start.zone.clone(),
        }
        .instant()?
        .get(),
    }))
}

/// An event over the device's `held` row, or a new one. The people stay as they are: attendees are never read.
pub(super) fn event(
    held: Option<&EventRow>,
    remote: &RemoteItem,
    env: &Env,
) -> Result<Merged, Reason> {
    let f = &remote.fields;
    let base = held.map_or_else(|| new_event(env), EventRow::clone);
    let mut row = base.clone();
    if !f.title.is_empty() {
        row.title = f.title.clone();
    } else if held.is_none() {
        return Err(Reason::Malformed);
    }
    row.place = f.place.clone();
    row.notes = f.notes.clone();

    let start = f
        .start
        .as_ref()
        .map(|w| remote_moment(w, env))
        .transpose()?
        .ok_or(Reason::Malformed)?;
    let end = end_of(
        &start,
        f.end.as_ref().map(|w| remote_moment(w, env)).transpose()?,
    )?;
    let was = device_moment(&base.start_date, &base.start_time, &base.zone, env)?;
    let kept = match &was {
        Some(was) => was.same(&start)? && end_key(was, &base.end)? == end_key(&start, &end)?,
        None => false,
    };
    if !kept {
        row.start_date = Some(start.date.to_string());
        row.start_time = start.time.map(|t| t.to_string());
        row.zone = Some(start.zone);
        row.end = end;
        row.date_phrase.clear();
        row.date_origin = OriginRow::Unknown;
    }

    row.reminders = reminders(env.kind, true, &base.reminders, &f.reminders, env)?;
    let same = held.is_some() && row == base;
    Ok(Merged {
        made: Made {
            row: Row::Event(row),
            tags: None,
        },
        same,
    })
}
