// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The expander of a repeating event: [`expand`] turns one series of the other side (`DTSTART`, `RRULE`, `EXDATE`, `RDATE` and the
//! overrides found by `RECURRENCE-ID`) into its [`Occurrence`]s inside [`Bounds`], sorted, as many as [`MAX_OCCURRENCES`] at most. Servers' own expansion is not trusted, so CalDAV series are computed here.
//!
//! * **The subset:** `FREQ` daily, weekly, monthly or yearly; `INTERVAL`, `COUNT`, `UNTIL`, `BYDAY` (with ordinals in monthly and yearly rules), `BYMONTHDAY` (negative too), `BYMONTH`, `BYSETPOS` of one value,
//!   `WKST`. Anything else (below a day, `BYHOUR`, `BYWEEKNO`, `BYYEARDAY`, a list of `BYSETPOS`, an override with `RANGE=THISANDFUTURE`, a date list in a zone nobody knows, a value that does not parse) is
//!   [`Repeat::Outside`]: the occurrences are the first instance only (when the bounds hold it) and the caller marks the series *not synced: repeat rule*.
//! * **`DTSTART` is the first instance** (RFC 5545 §3.3.10) and counts toward `COUNT` whether or not the rule gives that day; `EXDATE` takes an instance out after it was counted; `RDATE` adds instances and
//!   is never counted. An instance is excluded or overridden by its instant (a date-valued `EXDATE` or `RECURRENCE-ID` by its day).
//! * **Zones across DST:** the instants of a `TZID` series come from the zone's rule on the day of each instance, so a 09:00 meeting stays at 09:00 wall time across the change; a time in a spring-forward gap moves
//!   forward, one in a fall-back overlap takes the earlier instant (the rule of [`crate::date::to_utc`]). A `Z` series repeats in UTC and a floating one in the device's zone. An instance's [`Occurrence::start`] is
//!   the wall time the rule gives, in the series' own form; the end is the instant plus the exact length in that zone.
//! * **Overrides** replace the instance they name (found by its instant) with their own start and length; a cancelled one removes it; an override that names no instance still stands, for its own span. An
//!   override moved out of the bounds is gone, one moved into them comes (the originals are only generated inside the bounds).
//! * **Bounds:** the work is limited by the end of the bounds (the periods before them are skipped unless `COUNT` needs them), by [`MAX_PERIODS`] periods looked at and by [`MAX_OCCURRENCES`] occurrences kept;
//!   reaching either cap is [`Repeat::Cut`]. A long pass calls `pause::point`; no input panics.
//!
//! Dates of an event are those it has in its own zone (the window's rule); `Occurrence::id` is the text of the original start in the series' form, which is what a `RECURRENCE-ID` of that
//! occurrence has to say (`20261119T090000` with the series' `TZID`, `20261119T080000Z`, `20261119`).

use super::ical::{Local, When, Zones};
use crate::date::{to_utc, CivilDate, Clock};
use crate::params::K_CONN_SLACK;
use crate::pause;
use crate::time::{LocalTime, UnixSecs};
use crate::tz::{days_from_civil, TzRule, UTC};

mod days;
mod parse;
mod series;
#[cfg(test)]
mod tests;

pub use parse::Outside;
use parse::Rule;
pub use series::{Fields, Series, MAX_DATES, MAX_PARTS, MAX_TEXT};

/// Most occurrences one series gives (the window is about 100 days: a daily event is a hundred).
pub const MAX_OCCURRENCES: usize = 512;
/// Most periods (days, weeks, months or years of the rule) looked at for one series.
pub const MAX_PERIODS: usize = 60_000;
/// Periods between two `pause::point`s.
const PAUSE_EVERY: usize = 256;
const DAY: i64 = 86_400;
/// A length is cut to ten years, so no sum overflows.
const MAX_LENGTH: i64 = 3_660 * DAY;

/// The days that count, first to last, inclusive (the window of a read, with the slack the caller wants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub from: CivilDate,
    pub to: CivilDate,
}

impl Bounds {
    pub fn new(from: CivilDate, to: CivilDate) -> Bounds {
        Bounds {
            from,
            to: to.max(from),
        }
    }

    /// The same days with `K_CONN_SLACK` added at the far end, so a window that slides by a few days finds its occurrences already computed.
    pub fn with_slack(self) -> Bounds {
        let days = i64::try_from(K_CONN_SLACK.get() / 86_400_000).unwrap_or(0);
        let to = self.to.add_days(days).unwrap_or(self.to);
        Bounds {
            from: self.from,
            to,
        }
    }
}

/// How long an instance lasts: seconds for a timed event, days for an all-day one (`DTEND` is the day after the last one, as in the object).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Length {
    Secs(i64),
    Days(u32),
}

impl Length {
    /// From `DTSTART` to `DTEND`: days between two days, exact seconds between two times (zero when the end is not after the start); `None` for a day and a time together or a zone nobody knows.
    pub fn between(start: &When, end: &When, zones: &Zones, device: &TzRule) -> Option<Length> {
        match (start, end) {
            (When::Date(a), When::Date(b)) => {
                let days = day_of(b) - day_of(a);
                Some(Length::Days(u32::try_from(days.max(0)).unwrap_or(u32::MAX)))
            }
            (When::Date(_), _) | (_, When::Date(_)) => None,
            _ => {
                let (a, b) = (start.instant(zones, device)?, end.instant(zones, device)?);
                Some(Length::Secs((b.get() - a.get()).max(0)))
            }
        }
    }

    /// From a `DURATION` in seconds: whole days (at least one) for an all-day start, the seconds otherwise.
    pub fn of_duration(secs: i64, all_day: bool) -> Length {
        if all_day {
            Length::Days(u32::try_from((secs.max(0) + DAY - 1) / DAY).unwrap_or(u32::MAX))
        } else {
            Length::Secs(secs.max(0))
        }
    }

    fn secs(self) -> i64 {
        match self {
            Length::Secs(s) => s.clamp(0, MAX_LENGTH),
            Length::Days(d) => i64::from(d).min(3_660) * DAY,
        }
    }

    fn days(self) -> i64 {
        match self {
            Length::Days(d) => i64::from(d).clamp(1, 3_660),
            Length::Secs(s) => ((s.clamp(0, MAX_LENGTH) + DAY - 1) / DAY).max(1),
        }
    }
}

/// A series: what its master `VEVENT` says about when it happens. The caller reads the properties (`ical::list` for the date lists, `Property::when` for each date) and makes this.
#[derive(Debug, Clone)]
pub struct Master<'a> {
    pub start: When<'a>,
    pub length: Length,
    /// The `RRULE` value (without the name). No rule: `start` and the `rdates` only.
    pub rule: Option<&'a str>,
    pub exdates: Vec<When<'a>>,
    pub rdates: Vec<When<'a>>,
    /// The caller met something it could not read (an `RDATE` period, a second `RRULE`, a date that did not parse): the series is [`Outside::Syntax`].
    pub unreadable: bool,
}

/// An override `VEVENT` (one with a `RECURRENCE-ID`) of the same `UID`.
#[derive(Debug, Clone)]
pub struct Override<'a> {
    pub id: When<'a>,
    pub start: When<'a>,
    pub length: Length,
    /// `STATUS:CANCELLED`: the instance is gone.
    pub cancelled: bool,
    /// `RECURRENCE-ID;RANGE=THISANDFUTURE`: not computed ([`Outside::Range`]).
    pub future: bool,
}

/// Where an occurrence comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The rule (or the master alone).
    Rule,
    /// An `RDATE`.
    Date,
    /// The override at this index of the list given to [`expand`]; its other fields are the caller's to read.
    Override(usize),
}

/// One event of the series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence<'a> {
    /// The original start in the series' form: the text of the occurrence's `RECURRENCE-ID`, and the device's key for the occurrence (`Link.occ`).
    pub id: String,
    pub start: When<'a>,
    /// The end as `DTEND` would say it (the day after the last one for an all-day event), in the zone of `start`.
    pub end: When<'a>,
    /// The start as an instant (midnight in the device's zone for a day).
    pub at: UnixSecs,
    pub source: Source,
}

/// How well the series was expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// Every occurrence inside the bounds is here.
    Whole,
    /// A cap was reached ([`MAX_OCCURRENCES`] or [`MAX_PERIODS`]): the earlier occurrences are right, later ones may be missing.
    Cut,
    /// The series is outside the subset: the first instance only; the series is *not synced: repeat rule*.
    Outside(Outside),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded<'a> {
    /// Sorted by start, then by id.
    pub occurrences: Vec<Occurrence<'a>>,
    pub repeat: Repeat,
}

/// Why nothing can be said about the series at all (the master itself is unusable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// `DTSTART` before 1970 (no date the device holds), missing or not a date.
    Start,
    /// The object holds overrides and no master ([`Series`] only).
    NoMaster,
    /// `DTSTART`'s `TZID` is in no table and no `VTIMEZONE`.
    Zone,
}

/// One instance: the wall time in the series' zone and the instant.
#[derive(Debug, Clone, Copy)]
struct Inst {
    local: Local,
    at: UnixSecs,
    /// From an `RDATE`.
    extra: bool,
}

fn day_of(local: &Local) -> i64 {
    days_from_civil(i64::from(local.year), local.month, local.day)
}

fn local_at(day: i64, secs: u32) -> Option<Local> {
    let date = CivilDate::from_days(day)?;
    Some(Local {
        year: date.year(),
        month: date.month(),
        day: date.day(),
        hour: u8::try_from(secs / 3600).ok()?,
        minute: u8::try_from(secs / 60 % 60).ok()?,
        second: u8::try_from(secs % 60).ok()?,
    })
}

fn local_of(time: LocalTime) -> Local {
    Local {
        year: time.year(),
        month: time.month(),
        day: time.day(),
        hour: time.hour(),
        minute: time.minute(),
        second: time.second(),
    }
}

/// An instant of a date or time, whatever its form: a day is midnight in the device's zone.
fn instant_of(when: &When, zones: &Zones, device: &TzRule) -> Option<UnixSecs> {
    match when {
        When::Date(l) => Some(to_utc(l.date()?, None, device)),
        other => other.instant(zones, device),
    }
}

/// What an `EXDATE` or `RECURRENCE-ID` names: a day, or an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Day(i64),
    At(i64),
}

fn key_of(when: &When, zones: &Zones, device: &TzRule) -> Option<Key> {
    match when {
        When::Date(l) => Some(Key::Day(day_of(l))),
        other => other.instant(zones, device).map(|t| Key::At(t.get())),
    }
}

/// The series' own frame: its form, its zone and its start.
struct Frame<'a> {
    start: When<'a>,
    zone: TzRule,
    device: TzRule,
}

impl<'a> Frame<'a> {
    fn new(start: When<'a>, zones: &Zones, device: &TzRule) -> Result<Frame<'a>, Error> {
        start.local().date().ok_or(Error::Start)?;
        let zone = match start {
            When::Date(_) | When::Floating(_) => *device,
            When::Utc(_) => UTC,
            When::Zoned(_, id) => zones.resolve(id).ok_or(Error::Zone)?,
        };
        Ok(Frame {
            start,
            zone,
            device: *device,
        })
    }

    fn all_day(&self) -> bool {
        self.start.is_date()
    }

    fn day0(&self) -> i64 {
        day_of(self.start.local())
    }

    fn when(&self, local: Local) -> When<'a> {
        match self.start {
            When::Date(_) => When::Date(Local {
                hour: 0,
                minute: 0,
                second: 0,
                ..local
            }),
            When::Floating(_) => When::Floating(local),
            When::Utc(_) => When::Utc(local),
            When::Zoned(_, id) => When::Zoned(local, id),
        }
    }

    /// The instance on `day`: the start's time of day on it.
    fn inst(&self, day: i64) -> Option<Inst> {
        let secs = if self.all_day() {
            0
        } else {
            self.start.local().secs_of_day()
        };
        let local = Local {
            second: if self.all_day() {
                0
            } else {
                self.start.local().second
            },
            ..local_at(day, secs)?
        };
        let date = CivilDate::from_days(day)?;
        let at = if self.all_day() {
            to_utc(date, None, &self.device)
        } else {
            let clock = Clock::new(local.hour, local.minute)?;
            UnixSecs::new(
                to_utc(date, Some(clock), &self.zone).get() + i64::from(local.second.min(59)),
            )
        };
        Some(Inst {
            local,
            at,
            extra: false,
        })
    }

    /// An instance from an `RDATE`; `None` for a day on a timed series (and the other way) or a zone nobody knows.
    fn extra(&self, when: &When, zones: &Zones) -> Option<Inst> {
        if when.is_date() != self.all_day() {
            return None;
        }
        if self.all_day() {
            return self.inst(day_of(when.local()));
        }
        let at = when.instant(zones, &self.device)?;
        let local = local_of(self.zone.local_from_utc(at)?);
        Some(Inst {
            local,
            at,
            extra: true,
        })
    }

    /// The local time at the instant `at` in the series' zone.
    fn local_of(&self, at: UnixSecs) -> Option<Local> {
        self.zone.local_from_utc(at).map(local_of)
    }

    /// The end of an instance, as a date or time of the series' form, and the days it covers.
    fn end(&self, inst: &Inst, length: Length) -> Option<(When<'a>, CivilDate, CivilDate)> {
        let first = inst.local.date()?;
        if self.all_day() {
            let days = length.days();
            let end = first.add_days(days).unwrap_or(first);
            let last = first.add_days(days - 1).unwrap_or(first);
            let local = Local {
                year: end.year(),
                month: end.month(),
                day: end.day(),
                ..inst.local
            };
            return Some((self.when(local), first, last));
        }
        let at = UnixSecs::new(inst.at.get() + length.secs());
        let local = self.local_of(at).unwrap_or(inst.local);
        let mut last = local.date().unwrap_or(first);
        let midnight = local.secs_of_day() == 0 && local.second == 0;
        if length.secs() > 0 && midnight && last > first {
            last = last.add_days(-1).unwrap_or(last);
        }
        Some((self.when(local), first, last.max(first)))
    }

    /// `UNTIL` against an instance, in the form `UNTIL` has (RFC 5545 §3.3.10).
    fn until_ok(&self, rule: &Rule, inst: &Inst) -> bool {
        use super::ical::Form;
        let Some(until) = rule.until else {
            return true;
        };
        let day = day_of(&inst.local);
        match (until.form, self.all_day()) {
            (Form::Utc, false) => {
                inst.at.get() <= until.days() * DAY + i64::from(until.local.secs_of_day())
            }
            (Form::Floating, false) => {
                day * DAY + i64::from(inst.local.secs_of_day())
                    <= until.days() * DAY + i64::from(until.local.secs_of_day())
            }
            _ => day <= until.days(),
        }
    }

    /// The text of the original start in this form (`RECURRENCE-ID`).
    fn text(&self, local: &Local) -> String {
        let date = format!("{:04}{:02}{:02}", local.year, local.month, local.day);
        let time = format!("{:02}{:02}{:02}", local.hour, local.minute, local.second);
        match self.start {
            When::Date(_) => date,
            When::Utc(_) => format!("{date}T{time}Z"),
            _ => format!("{date}T{time}"),
        }
    }

    /// The `RECURRENCE-ID` of an override in this series' form.
    fn id_text(&self, id: &When, zones: &Zones) -> Option<String> {
        if self.all_day() {
            let day = match id {
                When::Date(l) => day_of(l),
                other => {
                    let at = other.instant(zones, &self.device)?;
                    day_of(&local_of(self.device.local_from_utc(at)?))
                }
            };
            return Some(self.text(&local_at(day, 0)?));
        }
        if let When::Date(l) = id {
            return Some(self.text(&self.inst(day_of(l))?.local));
        }
        let at = id.instant(zones, &self.device)?;
        Some(self.text(&self.local_of(at)?))
    }
}

/// The bounds as days, and the longest an instance reaches back.
struct Win {
    from: i64,
    to: i64,
    reach: i64,
}

impl Win {
    fn holds(&self, first: CivilDate, last: CivilDate) -> bool {
        last.days() >= self.from && first.days() <= self.to
    }
}

/// The series' keys: sorted `EXDATE`s and overrides by `RECURRENCE-ID`.
struct Keys {
    exdates: Vec<Key>,
    overrides: Vec<(Key, usize)>,
}

impl Keys {
    fn excluded(&self, inst: &Inst) -> bool {
        let day = Key::Day(day_of(&inst.local));
        let at = Key::At(inst.at.get());
        self.exdates.binary_search(&day).is_ok() || self.exdates.binary_search(&at).is_ok()
    }

    fn replaced(&self, inst: &Inst) -> bool {
        let day = Key::Day(day_of(&inst.local));
        let at = Key::At(inst.at.get());
        [day, at].iter().any(|key| {
            self.overrides
                .binary_search_by_key(key, |(k, _)| *k)
                .is_ok()
        })
    }
}

fn keys(
    master: &Master,
    overrides: &[Override],
    zones: &Zones,
    device: &TzRule,
) -> Result<Keys, Outside> {
    let mut exdates = Vec::new();
    for when in &master.exdates {
        exdates.push(key_of(when, zones, device).ok_or(Outside::Dates)?);
    }
    crate::sorted::ordered(&mut exdates);
    let mut by_id = Vec::new();
    for (i, o) in overrides.iter().enumerate() {
        by_id.push((key_of(&o.id, zones, device).ok_or(Outside::Dates)?, i));
        instant_of(&o.start, zones, device).ok_or(Outside::Dates)?;
    }
    crate::sorted::ordered(&mut by_id);
    Ok(Keys {
        exdates,
        overrides: by_id,
    })
}

/// Expands one series inside `bounds`. `Err` only when the master itself cannot be placed; a series the subset does not cover is `Ok` with [`Repeat::Outside`].
pub fn expand<'a>(
    master: &Master<'a>,
    overrides: &[Override<'a>],
    zones: &Zones,
    device: &TzRule,
    bounds: Bounds,
) -> Result<Expanded<'a>, Error> {
    let frame = Frame::new(master.start, zones, device)?;
    let win = Win {
        from: bounds.from.days(),
        to: bounds.to.days(),
        reach: master.length.days() + 1,
    };
    let plan = plan(master, overrides, zones, &frame);
    let (rule, keys) = match plan {
        Ok(found) => found,
        Err(why) => return Ok(first_only(&frame, master.length, &win, why)),
    };
    let mut cut = false;
    let mut found = Vec::new();
    match &rule {
        Some(rule) => cut |= generate(rule, &frame, master.length, &win, &mut found),
        None => push_if_held(
            &frame,
            master.length,
            &win,
            frame.inst(frame.day0()),
            &mut found,
        ),
    }
    for when in &master.rdates {
        let inst = frame.extra(when, zones);
        push_if_held(&frame, master.length, &win, inst, &mut found);
    }
    crate::sorted::by_key(&mut found, |i| (i.at, i.extra));
    found.dedup_by_key(|i| i.at);
    let mut out = Vec::new();
    for inst in found {
        if keys.excluded(&inst) || keys.replaced(&inst) {
            continue;
        }
        if let Some(occ) = occurrence(&frame, master.length, &inst) {
            out.push(occ);
        }
    }
    for (i, o) in overrides.iter().enumerate() {
        if o.cancelled {
            continue;
        }
        if let Some(occ) = moved(&frame, o, i, zones, &win) {
            out.push(occ);
        }
    }
    crate::sorted::by(&mut out, |a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
    if out.len() > MAX_OCCURRENCES {
        out.truncate(MAX_OCCURRENCES);
        cut = true;
    }
    Ok(Expanded {
        occurrences: out,
        repeat: if cut { Repeat::Cut } else { Repeat::Whole },
    })
}

/// Reads the rule and the keys, or says what is outside the subset.
fn plan(
    master: &Master,
    overrides: &[Override],
    zones: &Zones,
    frame: &Frame,
) -> Result<(Option<Rule>, Keys), Outside> {
    if master.unreadable {
        return Err(Outside::Syntax);
    }
    if overrides.iter().any(|o| o.future) {
        return Err(Outside::Range);
    }
    let rule = master.rule.map(parse::parse).transpose()?;
    if master.rdates.iter().any(|d| d.is_date() != frame.all_day()) {
        return Err(Outside::Dates);
    }
    let keys = keys(master, overrides, zones, &frame.device)?;
    if master
        .rdates
        .iter()
        .any(|d| frame.extra(d, zones).is_none())
    {
        return Err(Outside::Dates);
    }
    Ok((rule, keys))
}

/// The first instance alone, for a series outside the subset.
fn first_only<'a>(frame: &Frame<'a>, length: Length, win: &Win, why: Outside) -> Expanded<'a> {
    let mut found = Vec::new();
    push_if_held(frame, length, win, frame.inst(frame.day0()), &mut found);
    Expanded {
        occurrences: found
            .iter()
            .filter_map(|inst| occurrence(frame, length, inst))
            .collect(),
        repeat: Repeat::Outside(why),
    }
}

fn push_if_held(frame: &Frame, length: Length, win: &Win, inst: Option<Inst>, out: &mut Vec<Inst>) {
    let Some(inst) = inst else {
        return;
    };
    if let Some((_, first, last)) = frame.end(&inst, length) {
        if win.holds(first, last) {
            out.push(inst);
        }
    }
}

fn occurrence<'a>(frame: &Frame<'a>, length: Length, inst: &Inst) -> Option<Occurrence<'a>> {
    Some(Occurrence {
        id: frame.text(&inst.local),
        start: frame.when(inst.local),
        end: frame.end(inst, length)?.0,
        at: inst.at,
        source: if inst.extra {
            Source::Date
        } else {
            Source::Rule
        },
    })
}

/// An override as the occurrence it stands for, when its own days are inside the bounds.
fn moved<'a>(
    frame: &Frame<'a>,
    o: &Override<'a>,
    index: usize,
    zones: &Zones,
    win: &Win,
) -> Option<Occurrence<'a>> {
    let own = Frame::new(o.start, zones, &frame.device).ok()?;
    let inst = own.inst(own.day0())?;
    let (end, first, last) = own.end(&inst, o.length)?;
    if !win.holds(first, last) {
        return None;
    }
    Some(Occurrence {
        id: frame.id_text(&o.id, zones)?,
        start: o.start,
        end,
        at: inst.at,
        source: Source::Override(index),
    })
}

/// The instances of the rule that touch the window, ascending, into `out`; `true` when a cap stopped it.
fn generate(rule: &Rule, frame: &Frame, length: Length, win: &Win, out: &mut Vec<Inst>) -> bool {
    let cursor = days::Cursor::new(rule, frame.day0());
    let mut k = match rule.count {
        Some(_) => 0,
        None => cursor.period_of(win.from - win.reach - 1),
    };
    let (mut counted, mut periods) = (0, 0);
    let mut buf = Vec::new();
    loop {
        match cursor.first_day(k) {
            Some(first) if first <= win.to => {}
            _ => return false,
        }
        if periods >= MAX_PERIODS {
            return true;
        }
        periods += 1;
        if periods % PAUSE_EVERY == 0 {
            pause::point();
        }
        cursor.period(k, &mut buf);
        for &day in &buf {
            let Some(inst) = frame.inst(day) else {
                return false;
            };
            if !frame.until_ok(rule, &inst) || day > win.to {
                return false;
            }
            counted += 1;
            if rule.count.is_some_and(|count| counted > count) {
                return false;
            }
            let Some((_, first, last)) = frame.end(&inst, length) else {
                return false;
            };
            if win.holds(first, last) {
                if out.len() >= MAX_OCCURRENCES {
                    return true;
                }
                out.push(inst);
            }
        }
        k += 1;
    }
}
