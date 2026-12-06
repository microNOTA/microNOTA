// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A calendar read as a [`Conversation`]: what changed in one calendar since the last read, as the items the device maps.
//!
//! **The delta.** `calendarView/delta` over the window and [`K_CONN_SLACK`] beyond it. The first request names the window; every
//! later one is a link Graph gave (it carries the window and the preferences' state, but not the `Prefer` header, which is sent
//! again). `nextLink` pages go on within one read, the `deltaLink` of the last page is the cursor of the next read. An event is
//! told as it is, in pages of at most `K_CONN_PAGE`, each held whole and read with borrowed strings.
//!
//! **The window and the margin.** An event that ends before the window or starts within it is handed on. One that starts
//! after the window but within the slack is not applied: its id and day go to the [`Margin`], and the read that finds the
//! window has reached its day fetches it by id. One that starts beyond the slack is handed on (a linked event is followed
//! where it went, a new one is passed by). A delta that has run [`K_CONN_REBASE`] days of sliding past the day it started
//! from, one that Graph no longer knows (`410`, `syncStateNotFound`), and one whose margin could not keep everything start
//! again from the window: the events match by link, so nothing doubles.
//!
//! **Removed.** Graph tells an event that left the range as removed too, deleted or not: the read asks for it before it
//! says it is gone (a `404` is gone, anything else is an event like the rest), at most `K_CONN_BATCH` times; the rest are told
//! as deleted.
//!
//! **The cursor.** [`Read::cursor`] is the `deltaLink` once the read ended whole, with the day its window ended when it
//! started in `since` (the rebase counts from it); none when the link is longer than the state keeps (the next read starts
//! again). While a read runs, [`Read::resume`] is the link of the page whose items were just handed on, so a cut read goes on
//! from that page. A read that was resumed knows nothing of the margin of the pages before, so its cursor makes the next one
//! start again. The read never says it listed everything: a window read cannot tell a deleted event from one outside it.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{iso, segment, Api, Page, Special};
use super::event::{self, Mapped, RawEvent};
use super::margin::Margin;
use crate::connect::conv::{
    Answer, Batcher, Class, Conversation, Ctx, Failure, Flow, Head, Op, Probe, Refusal, RemoteItem,
    Request, RequestError, Step,
};
use crate::connect::{Epoch, Kind, Problem, ReadCursor, Reason, Window, CURSOR_MAX};
use crate::date::to_utc;
use crate::params::{K_CONN_BATCH, K_CONN_REBASE, K_CONN_SLACK};
use crate::pause;
use crate::tz::TzRule;

const DAY_MS: u64 = 86_400_000;

/// What a read is made from.
pub struct ReadSpec {
    pub api: Api,
    pub calendar: String,
    /// Where the last read ended, or where this one can go on.
    pub cursor: Option<ReadCursor>,
    pub epoch: Epoch,
    /// The device's zone: the window's days start at its midnight.
    pub zone: TzRule,
    /// The days of this read.
    pub window: Window,
    /// The margin the card holds ([`Margin::lines`]).
    pub margin: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// A delta said it was removed.
    Removed,
    /// The window reached its day.
    Margin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Delta,
    Fetch(Why),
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

/// What the answer being dealt with hands on, staged until the answer is whole.
#[derive(Default)]
struct Out {
    steps: Vec<Step>,
    batcher: Batcher,
}

impl Out {
    fn item(&mut self, item: &RemoteItem) {
        match self.batcher.push(item) {
            Ok(Some(batch)) => self.steps.push(Step::Items(batch)),
            Ok(None) => {}
            Err(_) => self.refuse(super::super::wire::fit(&item.link.id, 256), Reason::TooLong),
        }
    }

    fn refuse(&mut self, id: Option<String>, reason: Reason) {
        let Some(id) = id else { return };
        self.flush();
        self.steps.push(Step::Refused(Refusal { id, reason }));
    }

    fn flush(&mut self) {
        if let Some(batch) = std::mem::take(&mut self.batcher).finish() {
            self.steps.push(Step::Items(batch));
        }
    }
}

/// A read of one calendar.
pub struct Read {
    api: Api,
    calendar: String,
    epoch: Epoch,
    window: Window,
    /// The last day an event can start on and still be in the delta's reach.
    reach: crate::date::CivilDate,
    margin: Margin,
    /// The `deltaLink` the read began from.
    start: Option<String>,
    /// The day the delta's window ended when it started.
    since: Option<i64>,
    /// The link of the delta request in flight, when it is a page of this read.
    link: Option<String>,
    /// The request in flight was made from a link (the stored one or a page).
    on_link: bool,
    resumed: bool,
    restarted: bool,
    stage: Stage,
    /// Entries of the delta that need a look, and the margin's due ids.
    fetch: VecDeque<(String, Why)>,
    /// How many removed entries were looked at.
    looked: usize,
    delta: Option<String>,
    run: Run,
    end: Option<End>,
    reported: bool,
    current: Option<Request>,
    ready: VecDeque<(Step, Option<ReadCursor>)>,
    delivered: Option<ReadCursor>,
    out: Out,
    body: Vec<u8>,
    probe: Probe,
    head: Option<Head>,
    hook: Special,
    zone: TzRule,
}

impl fmt::Debug for Read {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Read({:?}, margin {})", self.stage, self.margin.len())
    }
}

fn days(span: crate::time::Millis) -> i64 {
    i64::try_from(span.get() / DAY_MS).unwrap_or(i64::MAX)
}

impl Read {
    pub fn new(spec: ReadSpec) -> Result<Read, RequestError> {
        let slack = days(K_CONN_SLACK);
        let reach = spec.window.to.add_days(slack).ok_or(RequestError::Path)?;
        let mut read = Read {
            api: spec.api,
            calendar: spec.calendar,
            epoch: spec.epoch,
            window: spec.window,
            reach,
            margin: Margin::default(),
            start: None,
            since: None,
            link: None,
            on_link: false,
            resumed: false,
            restarted: false,
            stage: Stage::Delta,
            fetch: VecDeque::new(),
            looked: 0,
            delta: None,
            run: Run::Waiting,
            end: None,
            reported: false,
            current: None,
            ready: VecDeque::new(),
            delivered: None,
            out: Out::default(),
            body: Vec::new(),
            probe: Probe::new(),
            head: None,
            hook: Special::default(),
            zone: spec.zone,
        };
        let first = read.first(spec.cursor.as_ref(), &spec.margin)?;
        read.run = Run::Send(first);
        Ok(read)
    }

    /// The request the read starts with, and what it knows of its place.
    fn first(
        &mut self,
        cursor: Option<&ReadCursor>,
        margin: &[String],
    ) -> Result<Request, RequestError> {
        let rebase = days(K_CONN_REBASE);
        if let Some(page) = cursor.and_then(|c| c.page.as_deref()) {
            if let Ok(request) = self.api.link(page) {
                self.resumed = true;
                self.on_link = true;
                self.start = cursor.and_then(|c| c.token.clone());
                self.since = cursor.and_then(|c| c.since);
                self.link = Some(page.to_owned());
                self.margin = Margin::load(margin);
                return Ok(request);
            }
        }
        let held = cursor.and_then(|c| Some((c.token.as_deref()?, c.since?)));
        if let Some((token, since)) = held {
            let slid = self.window.to.days() - since;
            if slid < rebase {
                if let Ok(request) = self.api.link(token) {
                    self.on_link = true;
                    self.start = Some(token.to_owned());
                    self.since = Some(since);
                    self.margin = Margin::load(margin);
                    return Ok(request);
                }
            }
        }
        self.begin()
    }

    /// The delta starts from the window: everything in reach is listed.
    fn begin(&mut self) -> Result<Request, RequestError> {
        let from = to_utc(self.window.from, None, &self.zone).get();
        let after = self.reach.add_days(1).ok_or(RequestError::Path)?;
        let until = to_utc(after, None, &self.zone).get();
        let (Some(from), Some(until)) = (iso(from), iso(until)) else {
            return Err(RequestError::Path);
        };
        self.start = None;
        self.since = Some(self.window.to.days());
        self.link = None;
        self.on_link = false;
        self.margin = Margin::default();
        self.fetch.clear();
        self.looked = 0;
        self.api.get(&format!(
            "/calendars/{}/calendarView/delta?startDateTime={from}Z&endDateTime={until}Z",
            segment(&self.calendar)
        ))
    }

    /// Where the next read starts, once this one ended whole.
    pub fn cursor(&self) -> Option<ReadCursor> {
        let link = self.delta.as_ref().filter(|l| l.len() <= CURSOR_MAX)?;
        matches!(self.end, Some(End::Done)).then(|| ReadCursor {
            token: Some(link.clone()),
            page: None,
            since: self.since.filter(|_| !self.resumed && !self.margin.lossy()),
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

    /// The margin as it stands: the lines for the card, to replace the ones the read was given.
    pub fn margin(&self) -> Vec<String> {
        self.margin.lines()
    }

    fn resume_now(&self) -> Option<ReadCursor> {
        let link = self.link.as_ref().filter(|l| l.len() <= CURSOR_MAX)?;
        (self.stage == Stage::Delta).then(|| ReadCursor {
            token: self.start.clone(),
            page: Some(link.clone()),
            since: self.since,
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
        self.out.flush();
        let mark = self.resume_now();
        let steps = std::mem::take(&mut self.out.steps);
        self.ready
            .extend(steps.into_iter().map(|step| (step, mark.clone())));
    }

    /// The delta starts over: the stored link is not Graph's any more, or the window slid too far.
    fn restart(&mut self) {
        self.restarted = true;
        self.out = Out::default();
        let first = self.begin();
        self.send(first);
    }

    fn place(&mut self, item: RemoteItem) {
        if item.deleted {
            self.margin.drop_id(&item.link.id);
            return self.out.item(&item);
        }
        match event::first_day(&item.fields) {
            Some(day) if day > self.window.to && day <= self.reach => {
                self.margin.keep(day, &item.link.id);
            }
            _ => {
                self.margin.drop_id(&item.link.id);
                self.out.item(&item);
            }
        }
    }

    fn take(&mut self, mapped: Mapped) {
        match mapped {
            Mapped::Item(item) => self.place(*item),
            Mapped::Removed(id) => {
                self.margin.drop_id(&id);
                if self.looked < K_CONN_BATCH {
                    self.looked += 1;
                    self.fetch.push_back((id, Why::Removed));
                } else {
                    self.out.item(&event::gone(&id));
                }
            }
            Mapped::Skip => {}
            Mapped::Refuse(id, reason) => self.out.refuse(id, reason),
        }
    }

    fn delta_page(&mut self) {
        let body = std::mem::take(&mut self.body);
        let Ok(page) = serde_json::from_slice::<Page<'_, RawEvent<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.value {
            let mapped = event::map(raw, self.epoch);
            self.take(mapped);
        }
        self.commit();
        match (page.next, page.delta) {
            (Some(next), _) => {
                let next = next.as_str().to_owned();
                let built = self.api.link(&next);
                self.link = Some(next);
                self.on_link = true;
                self.send(built);
            }
            (None, Some(delta)) => {
                self.delta = Some(delta.as_str().to_owned());
                self.link = None;
                self.after_delta();
            }
            (None, None) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    /// The delta ended: the removed entries and the margin's due ids are looked at, one request each.
    fn after_delta(&mut self) {
        for id in self.margin.due(self.window.to, K_CONN_BATCH) {
            if !self.fetch.iter().any(|(held, _)| *held == id) {
                self.fetch.push_back((id, Why::Margin));
            }
        }
        self.next();
    }

    fn next(&mut self) {
        match self.fetch.front() {
            Some((id, why)) => {
                self.stage = Stage::Fetch(*why);
                self.on_link = false;
                let built = self.api.get(&format!("/events/{}", segment(id)));
                self.send(built);
            }
            None => {
                self.end = Some(End::Done);
                self.run = Run::Over;
            }
        }
    }

    /// The event asked for is not there: it is gone.
    fn vanished(&mut self) {
        if let Some((id, _)) = self.fetch.pop_front() {
            self.margin.drop_id(&id);
            self.out.item(&event::gone(&id));
        }
        self.commit();
        self.next();
    }

    fn event_answer(&mut self) {
        let body = std::mem::take(&mut self.body);
        let Ok(raw) = serde_json::from_slice::<RawEvent<'_>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        let Some((id, _)) = self.fetch.pop_front() else {
            return self.fail(Class::Problem(Problem::Server));
        };
        match event::map(&raw, self.epoch) {
            Mapped::Removed(_) => {
                self.margin.drop_id(&id);
                self.out.item(&event::gone(&id));
            }
            other => self.take(other),
        }
        self.commit();
        self.next();
    }

    fn accepted(&mut self) {
        match self.stage {
            Stage::Delta => self.delta_page(),
            Stage::Fetch(_) => self.event_answer(),
        }
    }
}

impl Answer for Read {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        self.probe.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        pause::point();
        let flow = self.probe.piece(bytes);
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if ok && flow == Flow::Read {
            self.body.extend_from_slice(bytes);
        }
        flow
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
                self.probe = Probe::new();
                self.head = None;
                self.body.clear();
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
        let Some(head) = self.head.clone() else {
            return self.failed(Failure::Malformed);
        };
        if self.probe.exceeded() {
            return self.fail(Class::Problem(Problem::Server));
        }
        let fetch = matches!(self.stage, Stage::Fetch(_));
        if fetch && head.status == 404 {
            return self.vanished();
        }
        let ctx = Ctx {
            kind: Kind::Microsoft,
            op: Op::Read,
        };
        let class = self.probe.class(ctx, &self.hook);
        let expired = head.status == 410 || self.hook.expired();
        if !fetch && self.on_link && !self.restarted && expired {
            return self.restart();
        }
        if expired {
            // nothing to start over from: the calendar itself is not there
            return self.fail(Class::Problem(Problem::Gone));
        }
        match class {
            Class::Ok if (200..300).contains(&head.status) => self.accepted(),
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
