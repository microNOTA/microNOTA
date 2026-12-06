// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One To Do list read as a [`Conversation`]: what changed in a list since the last read, as the items the device maps.
//!
//! **The delta.** `todo/lists/{id}/tasks/delta` with `$expand=linkedResources` (the key of a task the device made is its
//! linked resource's `externalId`). The first request names the expansion; every later one is a link Graph gave, which
//! carries it. `nextLink` pages go on within one read, the `deltaLink` of the last page is the cursor of the next read. A
//! task is told as it is, in pages of at most `K_CONN_PAGE`, each held whole and read with borrowed strings. A task that was
//! deleted, or moved to another list (which To Do tells as a delete here and a new task there), is an `@removed` entry: a
//! deletion of that id.
//!
//! **The cursor.** [`Read::cursor`] is the `deltaLink` once the read ended whole (none when it is longer than the state
//! keeps: the next read lists the list again). While a read runs, [`Read::resume`] is the link of the page whose items were
//! just handed on, so a cut read goes on from that page. A `410` (`syncStateNotFound`) on a link starts the list again once;
//! the tasks match by link, so nothing doubles. The read never says it listed everything: a deletion is told by the delta.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{segment, Api, Page, Special};
use super::io::{Inbox, Staged};
use super::task::{self, Mapped, RawTask};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Request, RequestError, Step,
};
use crate::connect::{Epoch, Kind, Problem, ReadCursor, CURSOR_MAX};

/// What a read is made from.
pub struct ReadSpec {
    pub api: Api,
    /// The list's id.
    pub list: String,
    /// Where the last read ended, or where this one can go on.
    pub cursor: Option<ReadCursor>,
    pub epoch: Epoch,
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

/// A read of one list.
pub struct Read {
    api: Api,
    list: String,
    epoch: Epoch,
    /// The `deltaLink` the read began from.
    start: Option<String>,
    /// The link of the page in flight, when it is one of this read's.
    link: Option<String>,
    /// The request in flight was made from a link (the stored one or a page).
    on_link: bool,
    restarted: bool,
    delta: Option<String>,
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
        write!(f, "Read(list of {} B)", self.list.len())
    }
}

impl Read {
    pub fn new(spec: ReadSpec) -> Result<Read, RequestError> {
        let mut read = Read {
            api: spec.api,
            list: spec.list,
            epoch: spec.epoch,
            start: None,
            link: None,
            on_link: false,
            restarted: false,
            delta: None,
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

    /// The request the read starts with: the page it was cut at, else the stored link, else the list from the start.
    fn first(&mut self, cursor: Option<&ReadCursor>) -> Result<Request, RequestError> {
        if let Some(page) = cursor.and_then(|c| c.page.as_deref()) {
            if let Ok(request) = self.api.link(page) {
                self.on_link = true;
                self.start = cursor.and_then(|c| c.token.clone());
                self.link = Some(page.to_owned());
                return Ok(request);
            }
        }
        if let Some(token) = cursor.and_then(|c| c.token.as_deref()) {
            if let Ok(request) = self.api.link(token) {
                self.on_link = true;
                self.start = Some(token.to_owned());
                return Ok(request);
            }
        }
        self.begin()
    }

    /// The delta starts from the list: every task in it is told.
    fn begin(&mut self) -> Result<Request, RequestError> {
        self.start = None;
        self.link = None;
        self.on_link = false;
        self.api.get(&format!(
            "/todo/lists/{}/tasks/delta?$expand=linkedResources",
            segment(&self.list)
        ))
    }

    /// Where the next read starts, once this one ended whole.
    pub fn cursor(&self) -> Option<ReadCursor> {
        let link = self.delta.as_ref().filter(|l| l.len() <= CURSOR_MAX)?;
        matches!(self.end, Some(End::Done)).then(|| ReadCursor {
            token: Some(link.clone()),
            page: None,
            since: None,
        })
    }

    /// Where a read that is cut after the step just handed on goes on from.
    pub fn resume(&self) -> Option<ReadCursor> {
        self.delivered.clone()
    }

    /// Whether the read named every live task: it never does, a deletion comes as an entry of the delta.
    pub fn full(&self) -> bool {
        false
    }

    fn resume_now(&self) -> Option<ReadCursor> {
        let link = self.link.as_ref().filter(|l| l.len() <= CURSOR_MAX)?;
        Some(ReadCursor {
            token: self.start.clone(),
            page: Some(link.clone()),
            since: None,
        })
    }

    fn fail(&mut self, class: Class) {
        self.end = Some(End::Failed(class));
        self.run = Run::Over;
    }

    /// What the staged output of the answer becomes: committed, each step with the place a cut read goes on from.
    fn commit(&mut self) {
        self.out.flush();
        let mark = self.resume_now();
        let steps = std::mem::take(&mut self.out.steps);
        self.ready
            .extend(steps.into_iter().map(|step| (step, mark.clone())));
    }

    /// The stored link is not Graph's any more: the list is read from its start.
    fn restart(&mut self) {
        self.restarted = true;
        self.out = Staged::default();
        match self.begin() {
            Ok(request) => self.run = Run::Send(request),
            Err(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    fn page(&mut self) {
        let body = self.inbox.take();
        let Ok(page) = serde_json::from_slice::<Page<'_, RawTask<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.value {
            match task::map(raw, &self.list, self.epoch) {
                Mapped::Item(item) => self.out.item(&item),
                Mapped::Skip => {}
                Mapped::Refuse(id, reason) => self.out.refuse(id, reason),
            }
        }
        self.commit();
        match (page.next, page.delta) {
            (Some(next), _) => {
                let next = next.as_str().to_owned();
                let built = self.api.link(&next);
                self.link = Some(next);
                self.on_link = true;
                match built {
                    Ok(request) => self.run = Run::Send(request),
                    Err(_) => self.fail(Class::Problem(Problem::Server)),
                }
            }
            (None, Some(delta)) => {
                self.delta = Some(delta.as_str().to_owned());
                self.link = None;
                self.end = Some(End::Done);
                self.run = Run::Over;
            }
            (None, None) => self.fail(Class::Problem(Problem::Server)),
        }
    }
}

impl Answer for Read {
    fn head(&mut self, head: &Head) -> Flow {
        self.inbox.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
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
            kind: Kind::Microsoft,
            op: Op::Read,
        };
        let class = self.inbox.class(ctx, &self.hook);
        let expired = status == 410 || self.hook.expired();
        if self.on_link && !self.restarted && expired {
            return self.restart();
        }
        if expired {
            // nothing to start over from: the list itself is not there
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
