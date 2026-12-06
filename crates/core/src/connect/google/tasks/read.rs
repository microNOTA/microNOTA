// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A task list read as a [`Conversation`]: what changed in one list since the last read, as the items the device maps.
//!
//! **By the time of the last read.** `tasks.list` with `updatedMin` = the time the last read began less five minutes (what
//! changed while it ran, and clocks that differ a little) and `showDeleted`, so a task deleted since comes as a deletion; the
//! items match by link, so the overlap costs requests and never doubles anything. `showCompleted` and `showHidden` are always
//! on: a task completed in one of Google's own apps is hidden and would otherwise look deleted. A read without a cursor, or
//! one whose cursor does not read, lists every live task without `updatedMin` and `showDeleted`: a listing of everything
//! ([`Read::full`]), from which the device concludes the deletes of the linked tasks it lacks. So does the read that starts
//! again after Google said the `updatedMin` is too old (`410`, once per read; a second one is the problem *Gone*). A
//! continuation that Google refuses (`400` or `410` on a `pageToken`) is the same query sent again without the token, once per
//! read.
//!
//! **The cursor.** [`Read::cursor`] is the time the read began (`since`), once the read ended whole. While a read runs,
//! [`Read::resume`] holds in `page` the place of the page whose items were just handed on (the page token and the query, which
//! holds `updatedMin` as it was) and in `since` what the cursor will carry at the end: a read that goes on later asks the same
//! question, whatever the time. A place longer than `CURSOR_MAX` is no place (the next read starts over). A cursor with a `page`
//! is an unfinished read, never a finished one.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{escape, iso, Api, Inbox, Page, Special, Staged, TASKS};
use super::task::{self, Mapped, RawTask, FIELDS};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Request, RequestError, Step,
};
use crate::connect::{Kind, Problem, ReadCursor, CURSOR_MAX};
use crate::params::K_CONN_PAGE;
use crate::pause;
use crate::time::UnixSecs;

/// How long before the last read `updatedMin` reaches.
const OVERLAP_SECS: i64 = 300;
/// The most tasks Google gives a page.
const PAGE_MAX: usize = 100;

/// What a read is made from.
pub struct ReadSpec {
    pub api: Api,
    /// The id of the list.
    pub list: String,
    /// Where the last read ended, or where this one can go on.
    pub cursor: Option<ReadCursor>,
    /// The time the read begins: what the next read's `updatedMin` is made from.
    pub now: UnixSecs,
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

/// A read of one task list.
pub struct Read {
    api: Api,
    list: String,
    /// What the cursor will carry at the end: the time the read began.
    new_since: i64,
    /// The query of the request in flight, without its page token.
    base: String,
    /// The page token of the request in flight, escaped.
    token: Option<String>,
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
        write!(
            f,
            "TasksRead({})",
            if self.full() { "full" } else { "changes" }
        )
    }
}

/// `since` and `token` and `base`, as the text of a cursor's `page`: `<token or -> <query>`.
fn place(token: Option<&str>, base: &str) -> String {
    format!("{} {base}", token.unwrap_or("-"))
}

fn parse_place(text: &str) -> Option<(Option<String>, String)> {
    let (token, base) = text.split_once(' ')?;
    let token = (token != "-").then(|| token.to_owned());
    (!base.is_empty()).then(|| (token, base.to_owned()))
}

fn page_size() -> usize {
    K_CONN_PAGE.min(PAGE_MAX)
}

impl Read {
    pub fn new(spec: ReadSpec) -> Result<Read, RequestError> {
        let mut read = Read {
            api: spec.api,
            list: spec.list,
            new_since: spec.now.get(),
            base: String::new(),
            token: None,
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

    /// The query of a listing of everything, or of the changes since `since`.
    fn query(since: Option<i64>) -> Result<String, RequestError> {
        let head = format!(
            "maxResults={}&showCompleted=true&showHidden=true",
            page_size()
        );
        let fields = format!("fields=nextPageToken,items({FIELDS})");
        match since {
            None => Ok(format!("{head}&{fields}")),
            Some(since) => {
                let updated = iso(since.saturating_sub(OVERLAP_SECS)).ok_or(RequestError::Path)?;
                Ok(format!(
                    "{head}&showDeleted=true&updatedMin={updated}Z&{fields}"
                ))
            }
        }
    }

    /// The request in flight: the query and, past the first page, its token.
    fn request(&self) -> Result<Request, RequestError> {
        let token = self
            .token
            .as_deref()
            .map_or_else(String::new, |t| format!("&pageToken={t}"));
        self.api.get(&format!(
            "{TASKS}/lists/{}/tasks?{}{token}",
            escape(&self.list),
            self.base
        ))
    }

    /// The request the read starts with, and what it knows of its place.
    fn first(&mut self, cursor: Option<&ReadCursor>) -> Result<Request, RequestError> {
        if let Some(cursor) = cursor {
            if let Some((token, base)) = cursor.page.as_deref().and_then(parse_place) {
                if let Some(since) = cursor.since {
                    self.new_since = since;
                    self.token = token;
                    self.base = base;
                    return self.request();
                }
            }
            if let (None, Some(since)) = (cursor.page.as_deref(), cursor.since) {
                self.base = Read::query(Some(since))?;
                return self.request();
            }
        }
        self.base = Read::query(None)?;
        self.request()
    }

    /// Where the next read starts, once this one ended whole.
    pub fn cursor(&self) -> Option<ReadCursor> {
        matches!(self.end, Some(End::Done)).then(|| ReadCursor {
            token: None,
            page: None,
            since: Some(self.new_since),
        })
    }

    /// Where a read that is cut after the step just handed on goes on from.
    pub fn resume(&self) -> Option<ReadCursor> {
        self.delivered.clone()
    }

    /// Whether the read named every live task of the list: it did when it had no `updatedMin`.
    pub fn full(&self) -> bool {
        !self.base.contains("updatedMin=")
    }

    fn resume_now(&self) -> Option<ReadCursor> {
        let place = place(self.token.as_deref(), &self.base);
        (place.len() <= CURSOR_MAX).then_some(ReadCursor {
            token: None,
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
        let Ok(page) = serde_json::from_slice::<Page<'_, RawTask<'_>>>(&body) else {
            return self.fail(Class::Problem(Problem::Server));
        };
        for raw in &page.items {
            match task::map(raw, &self.list) {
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
            None => {
                self.token = None;
                self.end = Some(End::Done);
                self.run = Run::Over;
            }
        }
    }

    /// Starts again: the whole list when Google no longer takes the `updatedMin`, else the same query from its first page.
    fn restart(&mut self, whole: bool) {
        self.restarted = true;
        self.token = None;
        self.out.clear();
        if whole {
            match Read::query(None) {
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
