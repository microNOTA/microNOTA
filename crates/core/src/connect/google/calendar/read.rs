// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A calendar read as a [`Conversation`]: what changed in one calendar since the last read, as the items the device maps.
//!
//! **No sync token.** Google's `syncToken` cannot be combined with a window (`timeMin`, `timeMax`) and a window is what the
//! device reads, so a read is `events.list` over the window with `singleEvents` (a series comes as its instances) and the
//! time of the last read as `updatedMin`: every event that changed since, deleted ones included (`showDeleted`). The time is
//! taken five minutes early (what changed while the last read ran, and clocks that differ a little) and the items match by
//! link, so the overlap costs requests and never doubles anything.
//!
//! **The days that entered the window.** An event that did not change but now lies in the window (the window slid) is not
//! in a read by `updatedMin`. The cursor remembers the last day of the window the last read covered; when the window now
//! reaches farther, a second list without `updatedMin` reads those days only (the *slice*). A read without a cursor, or one
//! whose cursor does not read, lists the whole window without `updatedMin` and without deleted events; so does the read
//! that starts again after Google said the `updatedMin` is too old (`410`, `updatedMinTooLongAgo`, once per read; a second
//! one is the problem *Gone*). A continuation that Google refuses (`400` or `410` on a `pageToken`) is the same query sent
//! again without the token, once per read.
//!
//! **The cursor.** [`Read::cursor`] is the last day the window covered (`token`, `YYYY-MM-DD`) and the time the read began
//! (`since`, seconds), once the read ended whole. While a read runs, [`Read::resume`] holds in `page` the place of the
//! page whose items were just handed on (phase, the days of a slice still to read, the page token and the query, which holds
//! the window and `updatedMin` as they were), and in `token` and `since` what the cursor will carry at the end: a read that
//! goes on later asks the same questions, whatever the day. A place longer than `CURSOR_MAX` is no place (the next read starts
//! over). The read never says it listed everything: a window read cannot tell a deleted event from one outside it.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{escape, iso, Api, Inbox, Page, Special, Staged, CALENDAR};
use super::event::{self, Home, Mapped, RawEvent, FIELDS};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Request, RequestError, Step,
};
use crate::connect::{Epoch, Kind, Problem, ReadCursor, Window, CURSOR_MAX};
use crate::date::{to_utc, CivilDate};
use crate::params::K_CONN_PAGE;
use crate::pause;
use crate::time::UnixSecs;
use crate::tz::TzRule;

/// How long before the last read `updatedMin` reaches.
const OVERLAP_SECS: i64 = 300;

/// What a read is made from.
pub struct ReadSpec {
    pub api: Api,
    pub calendar: String,
    /// Where the last read ended, or where this one can go on.
    pub cursor: Option<ReadCursor>,
    pub epoch: Epoch,
    pub zone_name: String,
    /// The device's zone: the window's days start at its midnight.
    pub zone: TzRule,
    /// The days of this read.
    pub window: Window,
    /// The time the read begins: what the next read's `updatedMin` is made from.
    pub now: UnixSecs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The changes since the last read, or the whole window.
    Main,
    /// The days that entered the window.
    Slice,
}

/// Where a read stands, as the text of a cursor's `page`: `<m|s> <slice start or -> <token or -> <query>`.
struct Place {
    phase: Phase,
    slice: Option<CivilDate>,
    token: Option<String>,
    base: String,
}

impl Place {
    fn text(&self) -> String {
        format!(
            "{} {} {} {}",
            if self.phase == Phase::Main { 'm' } else { 's' },
            self.slice.map_or_else(|| "-".to_owned(), |d| d.to_string()),
            self.token.as_deref().unwrap_or("-"),
            self.base
        )
    }

    fn parse(text: &str) -> Option<Place> {
        let mut parts = text.splitn(4, ' ');
        let phase = match parts.next()? {
            "m" => Phase::Main,
            "s" => Phase::Slice,
            _ => return None,
        };
        let slice = match parts.next()? {
            "-" => None,
            day => Some(CivilDate::parse(day)?),
        };
        let token = match parts.next()? {
            "-" => None,
            token => Some(token.to_owned()),
        };
        let base = parts.next().filter(|b| !b.is_empty())?.to_owned();
        Some(Place {
            phase,
            slice,
            token,
            base,
        })
    }
}

enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again.
    Retry(Class),
    Over,
}

enum End {
    Done,
    Failed(Class),
}

/// A read of one calendar.
pub struct Read {
    api: Api,
    calendar: String,
    epoch: Epoch,
    zone_name: String,
    zone: TzRule,
    window: Window,
    /// What the cursor will carry at the end: the last day the read's window covers, and the time it began.
    new_to: CivilDate,
    new_since: i64,
    phase: Phase,
    /// The query of the request in flight, without its page token.
    base: String,
    /// The page token of the request in flight, escaped.
    token: Option<String>,
    /// The days still to read after the changes.
    slice: Option<Window>,
    restarted: bool,
    run: Run,
    end: Option<End>,
    reported: bool,
    current: Option<Request>,
    ready: VecDeque<(Step, Option<ReadCursor>)>,
    delivered: Option<ReadCursor>,
    out: Staged,
    inbox: Inbox,
    hook: Special,
}

impl fmt::Debug for Read {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Read({:?})", self.phase)
    }
}

impl Read {
    pub fn new(spec: ReadSpec) -> Result<Read, RequestError> {
        let mut read = Read {
            api: spec.api,
            calendar: spec.calendar,
            epoch: spec.epoch,
            zone_name: spec.zone_name,
            zone: spec.zone,
            new_to: spec.window.to,
            new_since: spec.now.get(),
            window: spec.window,
            phase: Phase::Main,
            base: String::new(),
            token: None,
            slice: None,
            restarted: false,
            run: Run::Waiting,
            end: None,
            reported: false,
            current: None,
            ready: VecDeque::new(),
            delivered: None,
            out: Staged::default(),
            inbox: Inbox::new(),
            hook: Special::default(),
        };
        let first = read.first(spec.cursor.as_ref())?;
        read.run = Run::Send(first);
        Ok(read)
    }

    /// The query for the events that start before `days` ends and end after it starts.
    fn range(&self, days: Window) -> Result<String, RequestError> {
        let after = days.to.add_days(1).ok_or(RequestError::Path)?;
        let from = iso(to_utc(days.from, None, &self.zone).get());
        let until = iso(to_utc(after, None, &self.zone).get());
        let (Some(from), Some(until)) = (from, until) else {
            return Err(RequestError::Path);
        };
        Ok(format!(
            "singleEvents=true&maxResults={K_CONN_PAGE}&timeMin={from}Z&timeMax={until}Z&fields=nextPageToken,items({FIELDS})"
        ))
    }

    /// The request in flight: the query and, past the first page, its token.
    fn request(&self) -> Result<Request, RequestError> {
        let token = self
            .token
            .as_deref()
            .map_or_else(String::new, |t| format!("&pageToken={t}"));
        self.api.get(&format!(
            "{CALENDAR}/calendars/{}/events?{}{token}",
            escape(&self.calendar),
            self.base
        ))
    }

    /// The request the read starts with, and what it knows of its place.
    fn first(&mut self, cursor: Option<&ReadCursor>) -> Result<Request, RequestError> {
        if let Some(cursor) = cursor {
            if self.resume_from(cursor) {
                return self.request();
            }
            let held = cursor.token.as_deref().and_then(CivilDate::parse);
            if let Some((old_to, since)) = held.zip(cursor.since) {
                self.slice = old_to
                    .add_days(1)
                    .map(|day| day.max(self.window.from))
                    .filter(|day| *day <= self.window.to)
                    .map(|from| Window {
                        from,
                        to: self.window.to,
                    });
                let changes = since.saturating_sub(OVERLAP_SECS);
                let Some(updated) = iso(changes) else {
                    return Err(RequestError::Path);
                };
                self.base = format!(
                    "{}&showDeleted=true&updatedMin={updated}Z",
                    self.range(self.window)?
                );
                return self.request();
            }
        }
        self.base = self.range(self.window)?;
        self.request()
    }

    /// Goes on from the place a cut read left, with what its cursor will carry at the end.
    fn resume_from(&mut self, cursor: &ReadCursor) -> bool {
        let day = cursor.token.as_deref().and_then(CivilDate::parse);
        let (Some(page), Some(to), Some(since)) = (cursor.page.as_deref(), day, cursor.since)
        else {
            return false;
        };
        let Some(place) = Place::parse(page) else {
            return false;
        };
        self.new_to = to;
        self.new_since = since;
        self.phase = place.phase;
        self.slice = place.slice.map(|from| Window { from, to });
        self.token = place.token;
        self.base = place.base;
        true
    }

    /// Where the next read starts, once this one ended whole.
    pub fn cursor(&self) -> Option<ReadCursor> {
        matches!(self.end, Some(End::Done)).then(|| ReadCursor {
            token: Some(self.new_to.to_string()),
            page: None,
            since: Some(self.new_since),
        })
    }

    /// Where a read that is cut after the step just handed on goes on from.
    pub fn resume(&self) -> Option<ReadCursor> {
        self.delivered.clone()
    }

    /// Whether the read named every live event: it never does (a window read cannot tell a deletion from a move out of it).
    pub fn full(&self) -> bool {
        false
    }

    fn resume_now(&self) -> Option<ReadCursor> {
        let place = Place {
            phase: self.phase,
            slice: self.slice.map(|w| w.from),
            token: self.token.clone(),
            base: self.base.clone(),
        }
        .text();
        (place.len() <= CURSOR_MAX).then(|| ReadCursor {
            token: Some(self.new_to.to_string()),
            page: Some(place),
            since: Some(self.new_since),
        })
    }

    fn fail(&mut self, class: Class) {
        self.end = Some(End::Failed(class));
        self.run = Run::Over;
    }

    fn send(&mut self, built: Result<Request, RequestError>) {
        match built {
            Ok(request) => self.run = Run::Send(request),
            Err(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    /// What the staged output of the answer becomes: committed, each step with the place a cut read goes on from.
    fn commit(&mut self) {
        let mark = self.resume_now();
        let steps = self.out.take();
        self.ready
            .extend(steps.into_iter().map(|step| (step, mark.clone())));
    }

    fn page(&mut self) {
        let body = self.inbox.take();
        let Ok(page) = serde_json::from_slice::<Page<'_, RawEvent<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        let home = Home {
            name: &self.zone_name,
            rule: &self.zone,
        };
        for raw in &page.items {
            match event::map(raw, self.epoch, home) {
                Mapped::Item(item) => self.out.item(&item),
                Mapped::Skip => {}
                Mapped::Refuse(id, reason) => self.out.refuse(id, reason),
            }
        }
        self.commit();
        match page.next {
            Some(next) => {
                self.token = Some(escape(next.as_str()));
                let built = self.request();
                self.send(built);
            }
            None => self.after_changes(),
        }
    }

    /// The last page of the changes: the days that entered the window are read next, else the read is whole.
    fn after_changes(&mut self) {
        self.token = None;
        if let (Phase::Main, Some(days)) = (self.phase, self.slice.take()) {
            self.phase = Phase::Slice;
            return match self.range(days) {
                Ok(base) => {
                    self.base = base;
                    let built = self.request();
                    self.send(built);
                }
                Err(_) => self.fail(Class::Problem(Problem::Server)),
            };
        }
        self.end = Some(End::Done);
        self.run = Run::Over;
    }

    /// Starts again: the whole window when Google no longer takes the `updatedMin`, else the same query from its first page.
    fn restart(&mut self, whole: bool) {
        self.restarted = true;
        self.token = None;
        self.out.clear();
        if whole {
            self.phase = Phase::Main;
            self.slice = None;
            match self.range(self.window) {
                Ok(base) => self.base = base,
                Err(_) => return self.fail(Class::Problem(Problem::Server)),
            }
        }
        let built = self.request();
        self.send(built);
    }
}

impl Answer for Read {
    fn head(&mut self, head: &Head) -> Flow {
        self.inbox.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        pause::point();
        self.inbox.piece(bytes)
    }
}

impl Conversation for Read {
    fn step(&mut self) -> Step {
        if let Some((step, mark)) = self.ready.pop_front() {
            self.delivered = mark;
            return step;
        }
        match std::mem::replace(&mut self.run, Run::Waiting) {
            Run::Send(request) => {
                self.current = Some(request.clone());
                self.inbox.reset();
                self.hook.reset();
                Step::Send(request)
            }
            Run::Retry(class) => {
                self.run = self.current.clone().map_or(Run::Over, Run::Send);
                Step::Failed(class)
            }
            Run::Waiting | Run::Over => {
                self.run = Run::Over;
                match (&self.end, self.reported) {
                    (Some(End::Failed(class)), false) => {
                        self.reported = true;
                        Step::Failed(*class)
                    }
                    _ => Step::Done,
                }
            }
        }
    }

    fn end(&mut self) {
        let Some(status) = self.inbox.status() else {
            return self.failed(Failure::Malformed);
        };
        if self.inbox.exceeded() {
            return self.fail(Class::Problem(Problem::Server));
        }
        let ctx = Ctx {
            kind: Kind::Google,
            op: Op::Read,
        };
        let class = self.inbox.class(ctx, &self.hook);
        let stale = self.hook.expired();
        let continued = self.token.is_some() && matches!(status, 400 | 410);
        if !self.restarted && (stale || continued) {
            return self.restart(stale);
        }
        if stale {
            // nothing to start over from: the calendar itself is not there
            return self.fail(Class::Problem(Problem::Gone));
        }
        match class {
            Class::Ok if (200..300).contains(&status) => self.page(),
            Class::TryAgain { retry_after } => {
                self.run = Run::Retry(Class::TryAgain { retry_after });
            }
            Class::Problem(problem) => self.fail(Class::Problem(problem)),
            Class::Ok | Class::ItemRefused(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    fn failed(&mut self, failure: Failure) {
        match failure.class(Op::Read) {
            Class::TryAgain { .. } if matches!(failure, Failure::TooLarge | Failure::Malformed) => {
                self.fail(Class::Problem(Problem::Server));
            }
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class => self.fail(class),
        }
    }
}
