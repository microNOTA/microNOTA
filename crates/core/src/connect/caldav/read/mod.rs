// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A CalDAV read as a [`Conversation`]: what changed in one collection since the last read, as the items the device maps.
//!
//! **The listing.** `REPORT sync-collection` from the stored token (none: everything), asked without a limit; a server
//! that cuts a report by itself (status `507` on the collection) hands a token that continues it. A `403`/`409` answer that names
//! `valid-sync-token` starts the listing again from nothing (the items match by link, so nothing doubles). A server that does not
//! know the report (`403` naming `supported-report`, `405`, `415`, `501`) is listed by a depth-1 `PROPFIND` of the `ETag`s instead and remembered in the cursor
//! ([`LISTING_ONLY`]); such a listing, like one from nothing, is *full*. A row whose `ETag` is the one of the link the device holds
//! is not fetched; a deleted member (`404` in a report) is a deletion of the links at its address.
//!
//! A listing's answer is bounded by `K_CONN_REPORT_MAX` (it is scanned in pieces and never held), a multiget's by `K_CONN_BODY_MAX`.
//!
//! **The fetch.** The changed addresses of a page go to `REPORT calendar-multiget` in groups of `K_CONN_BATCH`, each answer scanned in
//! pieces (`text::xml` into `text::ical`), mapped (`map`) and handed on as [`Step::Items`] of at most `K_CONN_BATCH`. An answer that
//! made [`ITEMS_MAX`] items is cut and asked again for the rest; one the scanner cannot finish is asked again one object at a time, and
//! an object that still fails is refused (`TooLong` if it is over its bound).
//!
//! **The window.** For events, a series is expanded inside the read's window only. When the window gained days since the last read
//! (`entered`), a `calendar-query` for those days lists the objects that touch them; those the device does not hold, and the series it
//! holds, are fetched again, so events and occurrences that enter the window come with the read.
//!
//! **The cursor.** The new token is the cursor of the read, kept by the caller only when the read ended ([`Read::cursor`]); while a
//! paged listing runs, [`Read::resume`] says where to go on. [`Read::full`] says whether the listing named every live object (a
//! read that goes on from a page does not: the pages before it were listed by an earlier session, and a link missing from this
//! part of the listing is no sign of a delete), and [`Read::take_listed`] hands over its lines (address and `ETag`) for the card,
//! after each step.
//!
//! No password, token or address is logged or printed here (`Debug` of the types shows sizes only).

mod fetch;
mod known;
mod map;
mod object;
mod out;
mod requests;
mod rows;

#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::VecDeque;

use self::fetch::FetchScan;
use self::map::Env;
use self::out::{name, Out};
use self::rows::ListScan;
pub use known::{Known, KnownLink, NoLinks, Table, Versions};

use super::Want;
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Hook, Host, Op, Probe, Request,
    RequestError, Step,
};
use crate::connect::{Epoch, Kind, Problem, ReadCursor, Reason, Seen, Window};
use crate::params::{
    K_CONN_BATCH, K_CONN_BODY_MAX, K_CONN_ITEM_MAX, K_CONN_LINK_MAX, K_CONN_REPORT_MAX,
};
use crate::pause;
use crate::text::pct;
use crate::text::xml::{self, Scanner};
use crate::tz::TzRule;

/// What a cursor's `since` holds when the server has no `sync-collection`: the next read lists by `PROPFIND` at once.
pub const LISTING_ONLY: i64 = 0;

/// What a read is made from.
pub struct ReadSpec {
    pub host: Host,
    /// The collection's address, a path ending in `/`.
    pub collection: String,
    pub want: Want,
    /// Where the last read ended (and, for a read that was cut, where it can go on).
    pub cursor: Option<ReadCursor>,
    /// Marks the items that carry this connection's create key.
    pub epoch: Epoch,
    /// The device's zone: a floating time takes it.
    pub zone: TzRule,
    /// The days of this read (events); series are expanded inside it.
    pub window: Option<Window>,
    /// The days the window gained since the last read: the objects that touch them are looked up again.
    pub entered: Option<Window>,
    pub known: Box<dyn Known>,
}

/// What the request in flight is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Report,
    Fetch,
    Slice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sync,
    Listing,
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

/// What a special answer said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Said {
    #[default]
    Nothing,
    /// `valid-sync-token`: the token is not the server's any more.
    Expired,
    /// `supported-report`: the server has no `sync-collection`.
    Unsupported,
}

/// Notes the two conditions CalDAV answers a report with (`403`, `409`, sometimes `400` or `412`).
#[derive(Default)]
struct Special(Cell<Said>);

fn names(body: &[u8], word: &str) -> bool {
    body.windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

impl Hook for Special {
    fn special(&self, ctx: &Ctx, head: &Head, body: &[u8]) -> Option<Class> {
        if ctx.op != Op::Read || !matches!(head.status, 400 | 403 | 409 | 412) {
            return None;
        }
        let said = if names(body, "valid-sync-token") {
            Said::Expired
        } else if names(body, "supported-report") {
            Said::Unsupported
        } else {
            return None;
        };
        self.0.set(said);
        Some(Class::TRY_AGAIN)
    }
}

/// A read of one collection.
pub struct Read {
    host: Host,
    collection: String,
    collection_text: String,
    want: Want,
    epoch: Epoch,
    zone: TzRule,
    window: Option<Window>,
    entered: Option<Window>,
    known: Box<dyn Known>,
    mode: Mode,
    /// The token the read began from.
    start: Option<String>,
    /// The token of the page being read.
    page: Option<String>,
    /// Where the next page goes on, when the report was cut.
    more: Option<String>,
    /// The token a report that ended whole gave.
    token: Option<String>,
    full: bool,
    restarted: bool,
    /// The look-up for the days that entered the window is still to do.
    slice: bool,
    /// Addresses fetched in this read, kept only while that look-up is to come.
    fetched: Vec<String>,
    stage: Stage,
    queue: VecDeque<String>,
    asked: Vec<String>,
    single: bool,
    run: Run,
    end: Option<End>,
    reported: bool,
    current: Option<Request>,
    /// Steps committed, each with the position a read that is cut after it goes on from.
    ready: VecDeque<(Step, Option<ReadCursor>)>,
    delivered: Option<ReadCursor>,
    listed: Vec<Seen>,
    out: Out,
    scanner: Scanner,
    list: ListScan,
    fetch: FetchScan,
    probe: Probe,
    head: Option<Head>,
    broken: Option<xml::Error>,
    cut: bool,
    hook: Special,
}

impl Read {
    pub fn new(spec: ReadSpec) -> Result<Read, RequestError> {
        let cursor = spec.cursor.as_ref();
        let mode = if cursor.is_some_and(|c| c.since.is_some()) {
            Mode::Listing
        } else {
            Mode::Sync
        };
        let start = cursor.and_then(|c| c.token.clone());
        let page = cursor.and_then(|c| c.page.clone()).or(start.clone());
        let first = match mode {
            Mode::Sync => requests::sync(&spec.host, &spec.collection, page.as_deref())?,
            Mode::Listing => requests::listing(&spec.host, &spec.collection)?,
        };
        let collection_text =
            pct::decode(&spec.collection, usize::MAX).map_err(|_| RequestError::Path)?;
        Ok(Read {
            slice: spec.want == Want::Events && spec.window.is_some() && spec.entered.is_some(),
            full: mode == Mode::Listing
                || (start.is_none() && cursor.is_none_or(|c| c.page.is_none())),
            host: spec.host,
            collection: spec.collection,
            collection_text,
            want: spec.want,
            epoch: spec.epoch,
            zone: spec.zone,
            window: spec.window,
            entered: spec.entered,
            known: spec.known,
            mode,
            page: (mode == Mode::Sync).then_some(page).flatten(),
            start,
            more: None,
            token: None,
            restarted: false,
            fetched: Vec::new(),
            stage: Stage::Report,
            queue: VecDeque::new(),
            asked: Vec::new(),
            single: false,
            run: Run::Send(first),
            end: None,
            reported: false,
            current: None,
            ready: VecDeque::new(),
            delivered: None,
            listed: Vec::new(),
            out: Out::default(),
            scanner: Scanner::new(K_CONN_ITEM_MAX),
            list: ListScan::default(),
            fetch: FetchScan::new(),
            probe: Probe::new(),
            head: None,
            broken: None,
            cut: false,
            hook: Special::default(),
        })
    }

    /// Where the next read starts, once the read ended whole (none before, so a token never outruns the items): the token the last report gave (none: the server gave none, or it
    /// has no `sync-collection`), and the mark of a server that has not.
    pub fn cursor(&self) -> Option<ReadCursor> {
        let since = (self.mode == Mode::Listing).then_some(LISTING_ONLY);
        let ended = matches!(self.end, Some(End::Done));
        (ended && (self.token.is_some() || since.is_some())).then(|| ReadCursor {
            token: self.token.clone(),
            page: None,
            since,
        })
    }

    /// Where a read that is cut after the step just handed on can go on, for a listing of several pages.
    pub fn resume(&self) -> Option<ReadCursor> {
        self.delivered.clone()
    }

    fn resume_now(&self) -> Option<ReadCursor> {
        let page = self
            .page
            .as_ref()
            .filter(|p| Some(*p) != self.start.as_ref())?;
        (self.mode == Mode::Sync).then(|| ReadCursor {
            token: self.start.clone(),
            page: Some(page.clone()),
            since: None,
        })
    }

    /// The listing named every live object of the collection (so a link that is not in it may be concluded deleted).
    pub fn full(&self) -> bool {
        self.full
    }

    /// The lines of a full listing that came since the last call: the address as sent and its `ETag`.
    pub fn take_listed(&mut self) -> Vec<Seen> {
        std::mem::take(&mut self.listed)
    }

    fn fail(&mut self, class: Class) {
        self.end = Some(End::Failed(class));
        self.run = Run::Over;
    }

    fn send(&mut self, stage: Stage, built: Result<Request, RequestError>) {
        match built {
            Ok(request) => {
                self.stage = stage;
                self.run = Run::Send(request);
            }
            Err(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    /// What the staged output of the answer becomes: committed, for the caller.
    fn commit(&mut self) {
        self.out.flush();
        let mark = self.resume_now();
        let steps = std::mem::take(&mut self.out.steps);
        self.ready
            .extend(steps.into_iter().map(|step| (step, mark.clone())));
        self.listed.extend(std::mem::take(&mut self.out.listed));
        self.out.items = 0;
    }

    /// The next request, after the answer to the last one was dealt with.
    fn next(&mut self) {
        if !self.queue.is_empty() {
            return self.fetch_next();
        }
        if let Some(token) = self.more.take() {
            self.page = Some(token.clone());
            let built = requests::sync(&self.host, &self.collection, Some(&token));
            return self.send(Stage::Report, built);
        }
        if let (true, Some(days)) = (self.slice, self.entered) {
            self.slice = false;
            let built = requests::query(&self.host, &self.collection, days.from, days.to);
            return self.send(Stage::Slice, built);
        }
        self.end = Some(End::Done);
        self.run = Run::Over;
    }

    fn fetch_next(&mut self) {
        let n = if self.single { 1 } else { K_CONN_BATCH };
        self.asked = (0..n).filter_map(|_| self.queue.pop_front()).collect();
        let built = requests::multiget(&self.host, &self.collection, &self.asked);
        self.send(Stage::Fetch, built);
    }

    /// The path of `href` if it names a member of the collection.
    fn member(&self, href: &str) -> Option<String> {
        let path = if href.starts_with('/') {
            if href.starts_with("//") {
                return None;
            }
            href.to_owned()
        } else {
            let (host, path) = Host::split_url(href)?;
            if host != self.host {
                return None;
            }
            path
        };
        let decoded = pct::decode(&path, usize::MAX).ok()?;
        (decoded.len() > self.collection_text.len() && decoded.starts_with(&self.collection_text))
            .then_some(path)
    }

    /// Whether the object at `href` has to be fetched: the device holds no link there, or one at another version, or (`refresh`) a
    /// series that the window may have outgrown.
    fn wanted(&self, href: &str, etag: &str, refresh: bool) -> bool {
        let known = self.known.links(href);
        known.is_empty()
            || known.iter().any(|k| k.version != etag)
            || (refresh && known.iter().any(|k| k.occ.is_some()))
    }

    fn rows(&mut self, refresh: bool) {
        let scan = std::mem::take(&mut self.list);
        if self.mode == Mode::Sync && self.stage == Stage::Report {
            if scan.truncated {
                self.more = scan.token.clone();
            } else {
                self.token = scan.token.clone();
            }
        }
        for row in scan.rows {
            let Some(href) = self.member(&row.href).filter(|_| !row.collection) else {
                continue;
            };
            if row.status == Some(404) {
                let env = Env {
                    want: self.want,
                    collection: &self.collection,
                    epoch: self.epoch,
                    zone: &self.zone,
                    window: self.window,
                    known: &*self.known,
                };
                map::gone(&env, &href, &mut self.out);
                continue;
            }
            let Some(etag) = row.etag else { continue };
            if self.full && self.stage == Stage::Report {
                self.out.list(&href, &etag);
            }
            if !self.wanted(&href, &etag, refresh) || self.queue.contains(&href) {
                continue;
            }
            if refresh && self.fetched.iter().any(|h| pct::eq_decoded(h, &href)) {
                continue;
            }
            match pct::decode(&href, K_CONN_LINK_MAX) {
                Ok(_) => self.queue.push_back(href),
                Err(pct::Error::TooLong) => self.out.refuse(name(None, &href), Reason::TooLong),
                Err(_) => self.out.refuse(name(None, &href), Reason::Malformed),
            }
        }
        self.commit();
        self.next();
    }

    /// The addresses of the request that were not answered go back to the front of the queue.
    fn requeue(&mut self) -> usize {
        let asked = std::mem::take(&mut self.asked);
        let completed = std::mem::take(&mut self.fetch.completed);
        if self.slice {
            self.fetched.extend(completed.iter().cloned());
        }
        let mut back = 0;
        for href in asked.into_iter().rev() {
            if !completed.iter().any(|c| pct::eq_decoded(c, &href)) {
                self.queue.push_front(href);
                back += 1;
            }
        }
        back
    }

    /// The answer stopped before its end, by the cap or by a scan that failed: what was complete stands, the rest is asked again.
    fn resume_fetch(&mut self, error: Option<xml::Error>) {
        let asked = self.asked.len();
        self.commit();
        let back = self.requeue();
        if back >= asked && (asked <= 1 || error.is_none()) {
            return self.give_up(error);
        }
        if error.is_some() {
            self.single = true;
        }
        self.next();
    }

    /// One object that no request gets through: refused when it is over its bound, else the read fails.
    fn give_up(&mut self, error: Option<xml::Error>) {
        let Some(href) = self.queue.pop_front() else {
            return self.fail(Class::Problem(Problem::Server));
        };
        match error {
            Some(xml::Error::DataTooLong | xml::Error::TooLong) | None => {
                self.out.refuse(name(None, &href), Reason::TooLong);
                self.commit();
                self.next();
            }
            Some(_) => self.fail(Class::Problem(Problem::Server)),
        }
    }

    fn fetched(&mut self) {
        let completed = std::mem::take(&mut self.fetch.completed);
        if self.slice {
            self.fetched.extend(completed);
        }
        self.asked.clear();
        self.commit();
        self.next();
    }

    /// The listing is read again from nothing: the stored token is not the server's any more.
    fn restart(&mut self) {
        self.restarted = true;
        self.start = None;
        self.page = None;
        self.more = None;
        self.full = true;
        let built = requests::sync(&self.host, &self.collection, None);
        self.send(Stage::Report, built);
    }

    /// The server has no `sync-collection`: list it by `PROPFIND`, now and in the reads to come.
    fn fall_back_to_listing(&mut self) {
        self.mode = Mode::Listing;
        self.start = None;
        self.page = None;
        self.more = None;
        self.full = true;
        let built = requests::listing(&self.host, &self.collection);
        self.send(Stage::Report, built);
    }

    fn accepted(&mut self) {
        let sound = self.broken.is_none() && (self.cut || self.scanner.finish().is_ok());
        match (self.stage, sound) {
            (Stage::Fetch, true) if self.cut => self.resume_fetch(None),
            (Stage::Fetch, true) => self.fetched(),
            (Stage::Fetch, false) => {
                let error = self.broken.take().or(Some(xml::Error::Truncated));
                self.resume_fetch(error);
            }
            (Stage::Report, true) => self.rows(false),
            (Stage::Slice, true) => self.rows(true),
            (Stage::Report | Stage::Slice, false) => self.fail(Class::Problem(Problem::Server)),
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
        if !ok || flow == Flow::Stop || self.broken.is_some() {
            return flow;
        }
        if self.cut {
            return Flow::Stop;
        }
        let scanner = &mut self.scanner;
        let fed = match self.stage {
            Stage::Report | Stage::Slice => {
                let list = &mut self.list;
                scanner.feed(bytes, &mut |event| list.event(event))
            }
            Stage::Fetch => {
                let env = Env {
                    want: self.want,
                    collection: &self.collection,
                    epoch: self.epoch,
                    zone: &self.zone,
                    window: self.window,
                    known: &*self.known,
                };
                let (fetch, out) = (&mut self.fetch, &mut self.out);
                scanner.feed(bytes, &mut |event| fetch.event(event, &env, out))
            }
        };
        match fed {
            Err(error) => {
                self.broken = Some(error);
                Flow::Stop
            }
            Ok(()) if self.stage == Stage::Fetch && FetchScan::is_full(&self.out) => {
                self.cut = true;
                Flow::Stop
            }
            Ok(()) => flow,
        }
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
                self.probe = Probe::bounded(match self.stage {
                    Stage::Report | Stage::Slice => K_CONN_REPORT_MAX,
                    Stage::Fetch => K_CONN_BODY_MAX,
                });
                self.scanner.reset();
                self.list = ListScan::default();
                self.fetch.reset();
                self.out = Out::default();
                self.head = None;
                self.broken = None;
                self.cut = false;
                self.hook.0.set(Said::Nothing);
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
        let ctx = Ctx {
            kind: Kind::CalDav,
            op: Op::Read,
        };
        let class = self.probe.class(ctx, &self.hook);
        if self.stage == Stage::Report && self.mode == Mode::Sync {
            let said = self.hook.0.get();
            if said == Said::Expired && self.page.is_some() && !self.restarted {
                return self.restart();
            }
            if said == Said::Unsupported || matches!(head.status, 405 | 415 | 501) {
                return self.fall_back_to_listing();
            }
        }
        match class {
            Class::Ok if (200..300).contains(&head.status) => self.accepted(),
            Class::TryAgain { retry_after } => {
                self.run = Run::Retry(Class::TryAgain { retry_after })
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
