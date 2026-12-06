// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CalDAV splice: [`update`] reads a stored object, replaces only the properties the
//! device owns (`write::order`) and its own marked `VALARM`s, and copies every other byte of the object as it was, then rewrites `DTSTAMP` and `LAST-MODIFIED` and adds one to `SEQUENCE`.
//!
//! The reader (`Reader`) gives every line's byte range; the splice plans a list of edits (a deletion, a replacement of a line's own range, an insertion at the component's `END`) and applies them
//! to the stored text, so a line it does not touch is not re-serialised: folds, parameters, case and its own break survive. New lines use the break the object uses (CRLF or LF, from its first break).
//! An owned property whose stored value already means what the device holds is left as it is too (a text equal after unescaping, the same instant in whatever zone name, the priority that folds to
//! the same level, the same tags), so a sync that changed one field leaves the others' lines alone. People are not a field: an `ATTENDEE` or `ORGANIZER` is never written, changed or removed.
//!
//! Series: [`Target::Occurrence`] changes (or makes) the override `VEVENT` of one occurrence and leaves the master alone; [`exclude`] adds an `EXDATE` to the master (and drops that
//! occurrence's override). The one allocation per kept property is its value, the object is bounded by `K_CONN_ITEM_MAX`.

use std::ops::Range;

use super::value::{self, When};
use super::write::{
    self, alarm_lines, alarm_of, fold, lines_of, order, priority_wire, timezone_block, zone_years,
    Alarm, Error, Kind, Name, Ours, Time,
};
use super::{Comp, Event, Reader, Reject, Zones};
use crate::connect::apply::fold::{caldav_priority_from, caldav_priority_to};
use crate::data::ics;
use crate::params::K_CONN_ITEM_MAX;
use crate::time::UnixSecs;

/// How much of the object is fed at once; the thread yields between pieces.
const PIECE: usize = 4096;

/// Which component of the stored object to change.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    /// The event or task that is not an override of a series.
    Master,
    /// The override of this occurrence (its `RECURRENCE-ID`); made, copying the master's `UID`, when the object has none.
    Occurrence(&'a Time),
}

/// A stored property line of a component: its place and what the splice compares.
struct Line {
    name: Name,
    raw: Range<usize>,
    value: String,
    value_param: Option<String>,
    tzid: Option<String>,
}

impl Line {
    fn when(&self) -> Option<When<'_>> {
        When::parse(
            &self.value,
            self.value_param.as_deref(),
            self.tzid.as_deref(),
        )
    }
}

struct StoredAlarm {
    block: Range<usize>,
    marked: bool,
    trigger: Option<(String, Option<String>, Option<String>)>,
    description: String,
}

struct Component {
    kind: Comp,
    begin: Range<usize>,
    end: Range<usize>,
    props: Vec<Line>,
    alarms: Vec<StoredAlarm>,
}

impl Component {
    fn lines(&self, name: Name) -> Vec<&Line> {
        self.props.iter().filter(|l| l.name == name).collect()
    }

    fn recurrence(&self) -> Option<&Line> {
        self.props.iter().find(|l| l.name == Name::RecurrenceId)
    }
}

/// The structure of the stored object the splice needs.
#[derive(Default)]
struct Scan {
    comps: Vec<Component>,
    tzids: Vec<String>,
    calendar_end: Option<Range<usize>>,
    depth: usize,
    open: bool,
    alarm: Option<StoredAlarm>,
}

impl Scan {
    fn event(&mut self, ev: Event<'_>) -> Result<(), Reject> {
        match ev {
            Event::Begin { comp, raw } => {
                self.depth += 1;
                match comp {
                    Comp::Event | Comp::Todo if self.depth == 2 => {
                        self.open = true;
                        self.comps.push(Component {
                            kind: comp,
                            begin: raw.clone(),
                            end: raw,
                            props: Vec::new(),
                            alarms: Vec::new(),
                        });
                    }
                    Comp::Alarm if self.open && self.depth == 3 => {
                        self.alarm = Some(StoredAlarm {
                            block: raw.start..raw.end,
                            marked: false,
                            trigger: None,
                            description: String::new(),
                        });
                    }
                    _ => {}
                }
            }
            Event::End { comp, raw } => {
                self.depth = self.depth.saturating_sub(1);
                match comp {
                    Comp::Event | Comp::Todo if self.depth == 1 && self.open => {
                        self.open = false;
                        if let Some(c) = self.comps.last_mut() {
                            c.end = raw;
                        }
                    }
                    Comp::Alarm if self.depth == 2 => {
                        if let (Some(mut alarm), Some(c)) =
                            (self.alarm.take(), self.comps.last_mut())
                        {
                            alarm.block.end = raw.end;
                            c.alarms.push(alarm);
                        }
                    }
                    Comp::Calendar => self.calendar_end = Some(raw),
                    _ => {}
                }
            }
            Event::Property(p) => self.property(&p),
        }
        Ok(())
    }

    fn property(&mut self, p: &super::Property<'_>) {
        let name = Name::of(p);
        match p.parent() {
            Comp::Timezone if p.is("TZID") => {
                self.tzids.push(value::unescape(p.value()).into_owned())
            }
            Comp::Event | Comp::Todo if self.open => {
                let keep = name != Name::Other;
                if let Some(c) = self.comps.last_mut() {
                    c.props.push(Line {
                        name,
                        raw: p.raw(),
                        value: if keep {
                            p.value().to_owned()
                        } else {
                            String::new()
                        },
                        value_param: p.param("VALUE").map(str::to_owned),
                        tzid: p.param("TZID").map(str::to_owned),
                    });
                }
            }
            Comp::Alarm => {
                if let Some(alarm) = &mut self.alarm {
                    match name {
                        Name::Marker => alarm.marked = true,
                        Name::Trigger => {
                            alarm.trigger = Some((
                                p.value().to_owned(),
                                p.param("VALUE").map(str::to_owned),
                                p.param("RELATED").map(str::to_owned),
                            ));
                        }
                        Name::Description => {
                            alarm.description = value::unescape(p.value()).into_owned()
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// Reads `stored` in pieces and returns its structure and zones.
fn scan(stored: &str) -> Result<(Scan, Reader), Error> {
    let mut reader = Reader::new(K_CONN_ITEM_MAX);
    let mut found = Scan::default();
    {
        let mut sink = |ev: Event<'_>| found.event(ev);
        for piece in stored.as_bytes().chunks(PIECE) {
            reader.feed(piece, &mut sink).map_err(Error::Read)?;
            crate::pause::point();
        }
        reader.finish(&mut sink).map_err(Error::Read)?;
    }
    Ok((found, reader))
}

/// The break the object uses (from its first), CRLF when it has none.
fn eol_of(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if at > 0 && text.as_bytes()[at - 1] == b'\r' => "\r\n",
        Some(_) => "\n",
        None => "\r\n",
    }
}

struct Edit {
    range: Range<usize>,
    text: String,
}

struct Plan<'a> {
    text: &'a str,
    eol: &'static str,
    edits: Vec<Edit>,
    /// Properties of the target written anew, by name (for the zones they need).
    written: Vec<Name>,
}

impl<'a> Plan<'a> {
    fn new(text: &'a str) -> Plan<'a> {
        Plan {
            text,
            eol: eol_of(text),
            edits: Vec::new(),
            written: Vec::new(),
        }
    }

    /// The range of a line with the break that ends it (none at the end of the object).
    fn span(&self, raw: &Range<usize>) -> Range<usize> {
        let rest = &self.text.as_bytes()[raw.end..];
        let brk = if rest.starts_with(b"\r\n") {
            2
        } else {
            usize::from(rest.starts_with(b"\n"))
        };
        raw.start..raw.end + brk
    }

    fn delete(&mut self, raw: &Range<usize>) {
        let range = self.span(raw);
        self.edits.push(Edit {
            range,
            text: String::new(),
        });
    }

    fn insert(&mut self, at: usize, text: String) {
        if !text.is_empty() {
            self.edits.push(Edit {
                range: at..at,
                text,
            });
        }
    }

    /// Every logical line of `lines` folded and ended by the object's break.
    fn block(&self, lines: &[String]) -> String {
        let mut out = String::new();
        for line in lines {
            fold(&mut out, line, self.eol);
        }
        out
    }

    /// Makes the stored `lines` of one property say `desired` (each a whole logical line): the first stored line is replaced in place, the others go, and a property that was
    /// not there is returned (the caller inserts it at the component's end). `kept` leaves everything as it is.
    fn set(&mut self, lines: &[&Line], desired: &[String], kept: bool, name: Name) -> Vec<String> {
        if kept {
            return Vec::new();
        }
        self.written.push(name);
        let mut added = Vec::new();
        match lines.split_first() {
            None => added.extend_from_slice(desired),
            Some((first, rest)) => {
                if desired.is_empty() {
                    self.delete(&first.raw);
                } else {
                    let text = folded_join(desired, self.eol);
                    self.edits.push(Edit {
                        range: first.raw.clone(),
                        text,
                    });
                }
                for line in rest {
                    self.delete(&line.raw);
                }
            }
        }
        added
    }
}

/// The lines folded, joined by `eol`, without a break after the last.
fn folded_join(lines: &[String], eol: &str) -> String {
    lines
        .iter()
        .map(|l| write::folded(l, eol))
        .collect::<Vec<_>>()
        .join(eol)
}

/// Text equal after unescaping both; an empty text equals nothing stored (or only empty values).
fn same_text(stored: &[&Line], ours: &str) -> bool {
    let want = ics::text(ours);
    if want.is_empty() {
        return stored.iter().all(|l| l.value.is_empty());
    }
    stored.len() == 1 && value::unescape(&stored[0].value) == value::unescape(&want)
}

fn same_tags(stored: &[&Line], ours: &Ours<'_>) -> bool {
    let theirs = stored
        .iter()
        .flat_map(|l| value::list(&l.value))
        .map(|t| value::unescape(t).into_owned())
        .filter(|t| !t.is_empty());
    let mine = ours
        .tags
        .iter()
        .map(|t| value::unescape(&ics::text(t)).into_owned())
        .filter(|t| !t.is_empty());
    theirs.eq(mine)
}

fn same_time(stored: &[&Line], ours: Option<Time>, zones: &Zones) -> bool {
    match (stored, ours) {
        ([], None) => true,
        ([line], Some(time)) => line.when().is_some_and(|w| time.equals(&w, zones)),
        _ => false,
    }
}

/// Whether the stored lines of `name` already mean what `ours` holds.
fn kept(name: Name, stored: &[&Line], ours: &Ours<'_>, zones: &Zones) -> bool {
    match name {
        Name::Summary => same_text(stored, ours.title),
        Name::Description => same_text(stored, ours.notes),
        Name::Location => same_text(stored, ours.place),
        Name::Categories => same_tags(stored, ours),
        Name::DtStart => same_time(stored, ours.start, zones),
        Name::Due => same_time(stored, ours.due, zones),
        Name::DtEnd => same_time(
            stored,
            match ours.end {
                write::End::At(t) => Some(t),
                _ => None,
            },
            zones,
        ),
        Name::Duration => match (stored, ours.end) {
            ([], e) => !matches!(e, write::End::Length(_)),
            ([line], write::End::Length(m)) => {
                value::parse_duration(&line.value) == Some(i64::from(m) * 60)
            }
            _ => false,
        },
        Name::Priority => {
            let wanted = caldav_priority_from(caldav_priority_to(ours.priority));
            match stored {
                [] => wanted == 0,
                [line] => caldav_priority_from(priority_wire(&line.value)) == wanted,
                _ => false,
            }
        }
        Name::Status => match stored {
            [] => !ours.done,
            [line] => {
                let status = line.value.trim().to_ascii_uppercase();
                if ours.done {
                    status == "COMPLETED"
                } else {
                    status != "COMPLETED"
                }
            }
            _ => false,
        },
        Name::Completed => match (ours.done, ours.done_at) {
            (true, None) => true,
            (true, Some(at)) => match stored {
                [line] => completed_at(line, zones) == Some(at),
                _ => false,
            },
            (false, _) => stored.is_empty(),
        },
        _ => true,
    }
}

fn completed_at(line: &Line, zones: &Zones) -> Option<UnixSecs> {
    match line.when()? {
        w @ When::Utc(_) => w.instant(zones, &crate::tz::UTC),
        _ => None,
    }
}

impl Plan<'_> {
    /// `DTSTAMP`, `LAST-MODIFIED` and `SEQUENCE + 1` of a component, wherever they are.
    fn stamps(&mut self, comp: &Component, stamp: &str) -> Vec<String> {
        let mut added = Vec::new();
        let sequence = comp
            .lines(Name::Sequence)
            .first()
            .and_then(|l| l.value.trim().parse::<u32>().ok())
            .unwrap_or(0)
            .saturating_add(1);
        let wanted = [
            (Name::DtStamp, format!("DTSTAMP:{stamp}")),
            (Name::LastModified, format!("LAST-MODIFIED:{stamp}")),
            (Name::Sequence, format!("SEQUENCE:{sequence}")),
        ];
        for (name, line) in wanted {
            let stored = comp.lines(name);
            added.extend(self.set(&stored, &[line], false, name));
        }
        added
    }

    /// The owned properties of `ours` in the component: each replaced, removed or kept.
    fn owned(&mut self, comp: &Component, ours: &Ours<'_>, zones: &Zones) -> Vec<String> {
        let mut added = Vec::new();
        for name in order(ours.kind) {
            let stored = comp.lines(*name);
            let desired = lines_of(ours, *name);
            let keep = kept(*name, &stored, ours, zones);
            added.extend(self.set(&stored, &desired, keep, *name));
        }
        if ours.kind == Kind::Todo {
            added.extend(self.percent(comp, ours));
        }
        added
    }

    /// `PERCENT-COMPLETE` only follows a stored one: `100` when done, gone when it was `100` and the task is reopened.
    fn percent(&mut self, comp: &Component, ours: &Ours<'_>) -> Vec<String> {
        let stored = comp.lines(Name::Percent);
        if stored.is_empty() {
            return Vec::new();
        }
        let hundred = stored.iter().all(|l| l.value.trim() == "100");
        let (desired, keep) = if ours.done {
            (
                vec!["PERCENT-COMPLETE:100".to_owned()],
                stored.len() == 1 && hundred,
            )
        } else {
            (Vec::new(), !hundred)
        };
        self.set(&stored, &desired, keep, Name::Percent)
    }

    /// The device's own reminders: a stored marked `VALARM` that says the same stays, any other marked one goes, a new one is added.
    fn alarms(
        &mut self,
        comp: &Component,
        ours: &Ours<'_>,
        zones: &Zones,
    ) -> Result<Vec<String>, Error> {
        let mut wanted: Vec<Alarm> = ours.alarms.to_vec();
        let title = ics_title(ours.title);
        for stored in comp.alarms.iter().filter(|a| a.marked) {
            let found = stored
                .trigger
                .as_ref()
                .and_then(|(v, vp, rel)| alarm_of(v, vp.as_deref(), rel.as_deref(), zones));
            let same_words = stored.description == title;
            match found
                .filter(|_| same_words)
                .and_then(|a| wanted.iter().position(|w| *w == a))
            {
                Some(at) => {
                    wanted.remove(at);
                }
                None => self.edits.push(Edit {
                    range: self.span(&stored.block),
                    text: String::new(),
                }),
            }
        }
        let mut added = Vec::new();
        for alarm in wanted {
            added.extend(alarm_lines(alarm, ours.title).ok_or(Error::Unwritable)?);
        }
        Ok(added)
    }
}

/// The description an alarm of `title` carries, unescaped.
fn ics_title(title: &str) -> String {
    let lines = alarm_lines(Alarm::Before(0), title).unwrap_or_default();
    lines
        .iter()
        .find_map(|l| l.strip_prefix("DESCRIPTION:"))
        .map(|d| value::unescape(d).into_owned())
        .unwrap_or_default()
}

/// The zones a plan wrote times in that the object does not define: `VTIMEZONE` blocks to add.
fn missing_zones(plan: &Plan<'_>, scan: &Scan, times: &[Time]) -> String {
    let mut blocks = String::new();
    let mut seen: Vec<&'static str> = Vec::new();
    for time in times {
        let (Some(_), ics::Zone::Named(name)) = (time.clock, time.zone) else {
            continue;
        };
        if seen.contains(&name) || scan.tzids.iter().any(|t| t.eq_ignore_ascii_case(name)) {
            continue;
        }
        seen.push(name);
        let mut years = zone_years(time);
        for other in times {
            if other.zone == time.zone && other.clock.is_some() {
                let y = zone_years(other);
                years = (*years.start()).min(*y.start())..=(*years.end()).max(*y.end());
            }
        }
        blocks.push_str(&timezone_block(name, years, plan.eol));
    }
    blocks
}

/// The times of `ours` whose property the plan wrote.
fn written_times(plan: &Plan<'_>, ours: &Ours<'_>) -> Vec<Time> {
    let mut times = Vec::new();
    let end = match ours.end {
        write::End::At(t) => Some(t),
        _ => None,
    };
    for (name, time) in [
        (Name::DtStart, ours.start),
        (Name::DtEnd, end),
        (Name::Due, ours.due),
    ] {
        if let (true, Some(time)) = (plan.written.contains(&name), time) {
            times.push(time);
        }
    }
    times
}

fn apply(plan: Plan<'_>) -> Result<String, Error> {
    let Plan {
        text, mut edits, ..
    } = plan;
    crate::sorted::by_cached_key(&mut edits, |e| (e.range.start, e.range.end));
    let mut out = String::with_capacity(text.len() + 512);
    let mut at = 0;
    for edit in edits {
        if edit.range.start < at {
            return Err(Error::Unwritable);
        }
        out.push_str(&text[at..edit.range.start]);
        out.push_str(&edit.text);
        at = edit.range.end;
    }
    out.push_str(&text[at..]);
    if out.len() > K_CONN_ITEM_MAX {
        return Err(Error::Unwritable);
    }
    Ok(out)
}

fn text_of(stored: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(stored).map_err(|_| Error::Read(super::Error::BadUtf8))
}

fn find(scan: &Scan, kind: Kind, target: Target<'_>, zones: &Zones) -> Option<usize> {
    scan.comps.iter().position(|c| {
        c.kind == kind.comp()
            && match target {
                Target::Master => c.recurrence().is_none(),
                Target::Occurrence(time) => c
                    .recurrence()
                    .and_then(Line::when)
                    .is_some_and(|w| time.equals(&w, zones)),
            }
    })
}

/// The stored object with the device's `ours` spliced into the component `target` names. `now` is the new `DTSTAMP` and `LAST-MODIFIED`.
///
/// Errors: the object is not readable ([`Error::Read`]), has no such component ([`Error::NoTarget`]; an occurrence's override is made instead, from the master's `UID`, when the master exists),
/// an event has no start, a time cannot be told, or the result would pass `K_CONN_ITEM_MAX` ([`Error::Unwritable`]).
pub fn update(
    stored: &[u8],
    target: Target<'_>,
    ours: &Ours<'_>,
    now: UnixSecs,
) -> Result<String, Error> {
    let text = text_of(stored)?;
    let stamp = ics::utc_stamp(now).ok_or(Error::Unwritable)?;
    let (found, reader) = scan(text)?;
    let zones = reader.zones();
    let mut plan = Plan::new(text);
    let Some(at) = find(&found, ours.kind, target, zones) else {
        return make_override(plan, &found, ours, target, &stamp);
    };
    let comp = &found.comps[at];
    let mut added = plan.stamps(comp, &stamp);
    added.extend(plan.owned(comp, ours, zones));
    added.extend(plan.alarms(comp, ours, zones)?);
    let insert = plan.block(&added);
    plan.insert(comp.end.start, insert);
    let zone_blocks = missing_zones(&plan, &found, &written_times(&plan, ours));
    plan.insert(comp.begin.start, zone_blocks);
    apply(plan)
}

/// The override of an occurrence that the object does not have yet: a new `VEVENT` before the calendar's end.
fn make_override(
    mut plan: Plan<'_>,
    found: &Scan,
    ours: &Ours<'_>,
    target: Target<'_>,
    stamp: &str,
) -> Result<String, Error> {
    let Target::Occurrence(occurrence) = target else {
        return Err(Error::NoTarget);
    };
    let master = found
        .comps
        .iter()
        .find(|c| c.kind == ours.kind.comp() && c.recurrence().is_none())
        .ok_or(Error::NoTarget)?;
    let uid = master
        .lines(Name::Uid)
        .first()
        .map(|l| l.value.clone())
        .ok_or(Error::NoTarget)?;
    let at = found.calendar_end.as_ref().ok_or(Error::NoTarget)?.start;
    let eol = plan.eol;
    let mut body = String::new();
    for line in [
        format!("BEGIN:{}", ours.kind.word()),
        format!("UID:{uid}"),
        occurrence.line("RECURRENCE-ID"),
        format!("DTSTAMP:{stamp}"),
        format!("LAST-MODIFIED:{stamp}"),
        "SEQUENCE:0".to_owned(),
    ] {
        fold(&mut body, &line, eol);
    }
    write::body(&mut body, ours, eol)?;
    fold(&mut body, &format!("END:{}", ours.kind.word()), eol);
    let mut times = vec![*occurrence];
    times.extend(ours.start);
    times.extend(ours.due);
    if let write::End::At(t) = ours.end {
        times.push(t);
    }
    let zones = missing_zones(&plan, found, &times);
    plan.insert(at, zones + &body);
    apply(plan)
}

/// The stored object without one occurrence of its series: an `EXDATE` on the master (none if it has it), the occurrence's override dropped, the master's stamps and `SEQUENCE` rewritten.
pub fn exclude(stored: &[u8], occurrence: &Time, now: UnixSecs) -> Result<String, Error> {
    let text = text_of(stored)?;
    let stamp = ics::utc_stamp(now).ok_or(Error::Unwritable)?;
    let (found, reader) = scan(text)?;
    let zones = reader.zones();
    let at = find(&found, Kind::Event, Target::Master, zones).ok_or(Error::NoTarget)?;
    let master = &found.comps[at];
    let mut plan = Plan::new(text);
    let mut added = plan.stamps(master, &stamp);
    let has = master.lines(Name::ExDate).iter().any(|l| {
        value::list(&l.value).any(|item| {
            When::parse(item, l.value_param.as_deref(), l.tzid.as_deref())
                .is_some_and(|w| occurrence.equals(&w, zones))
        })
    });
    if !has {
        added.push(occurrence.line("EXDATE"));
    }
    let insert = plan.block(&added);
    plan.insert(master.end.start, insert);
    if let Some(over) = find(&found, Kind::Event, Target::Occurrence(occurrence), zones) {
        let comp = &found.comps[over];
        let block = comp.begin.start..comp.end.end;
        let range = plan.span(&block);
        plan.edits.push(Edit {
            range,
            text: String::new(),
        });
    }
    let times = if has { Vec::new() } else { vec![*occurrence] };
    let zone_blocks = missing_zones(&plan, &found, &times);
    plan.insert(master.begin.start, zone_blocks);
    apply(plan)
}
