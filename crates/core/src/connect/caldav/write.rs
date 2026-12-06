// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! CalDAV writes as a [`Conversation`]: the device's pushes ([`Put`]s) as requests to the server and its answers as
//! [`Pushed`] and [`Refusal`] steps.
//!
//! * **A create** is `PUT <collection><key>.ics` with `If-None-Match: *` and `UID:<key>`. A `412` means the object is there
//!   (an earlier try was cut before the device recorded it): it is read and linked when it already says what the device
//!   holds, else changed like an update.
//! * **An update** reads the stored object (`GET`, its `ETag`), splices the device's fields into it and sends it with
//!   `If-Match`, so everything the splice does not own survives. An object whose `ETag` is not the one the device linked
//!   (the other side changed it since the last read, and not by this push) is not written over: the item is refused as a
//!   conflict and the read that follows decides which version wins. A `412` reads it again: linked when it now says what
//!   the device holds, else the item is refused as a conflict and the next read decides. An object that already says it is
//!   linked without a write.
//! * **An occurrence** (`Put.occ`) is the same splice on its override `VEVENT`; its delete is an `EXDATE` on the master and
//!   the series is changed no further. A floating series or a zone the tz table does not know is refused as a repeat.
//! * **A delete** is `DELETE` with `If-Match`: `404` and `410` are done, a `412` is a conflict.
//! * **A task moved to another list** is written into the new collection under the same `UID` (the object read from the old
//!   one, spliced) and then deleted from the old: the new copy exists before the old one goes, so a cut loses nothing and
//!   the next try finds both.
//! * **A list** is an extended `MKCOL` (a `VTODO` collection, named in the same request), renamed by `PROPPATCH` of
//!   `displayname`. A server that refuses the extended `MKCOL` refuses that list only; an address that already exists
//!   (a cut try) is only named.
//!
//! A `PUT` answered without an `ETag` is followed by a `GET` for it. The link's version is the `ETag`; a list's is `1`.
//! Every request is `Auth::Basic` to the connection's host. `Debug` prints sizes only.

mod ours;
mod series;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fmt;

use self::ours::{alike, same, Mine};
use crate::connect::conv::{
    Answer, Auth, Body, Class, Conversation, Ctx, Failure, Flow, Head, HeaderName, Hook, Host, Op,
    Probe, Pushed, Refusal, RemoteFields, RemoteRef, Request, RequestError, Step, Verb,
};
use crate::connect::phase::{Put, Puts};
use crate::connect::{Kind, Problem, Reason};
use crate::data::ics::Zone;
use crate::params::K_CONN_ITEM_MAX;
use crate::text::ical::splice::{self, Target};
use crate::text::ical::write;
use crate::text::pct;
use crate::text::xml::{Event, Scanner};
use crate::time::UnixSecs;

const ICS: &str = "text/calendar; charset=utf-8";
const XML: &str = "application/xml; charset=utf-8";
/// A list's version in its link: a collection has no `ETag` that means anything to the device.
const LIST_VERSION: &str = "1";

/// Where the connection's items live.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// The Calendar row's collection (ends in `/`): where events go.
    pub events: Option<String>,
    /// The calendar home (ends in `/`): where a list is made. [`Layout::home_of`] gives it from a known collection.
    pub home: Option<String>,
}

impl Layout {
    /// The parent of a collection id (`/user/work/` is in `/user/`).
    pub fn home_of(collection: &str) -> Option<String> {
        let (parent, _) = collection.strip_suffix('/')?.rsplit_once('/')?;
        Some(format!("{parent}/"))
    }
}

impl fmt::Debug for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Layout({} B, {} B)",
            self.events.as_deref().map_or(0, str::len),
            self.home.as_deref().map_or(0, str::len)
        )
    }
}

/// The precondition of an object's `PUT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cond {
    /// `If-None-Match: *`: there must be no object.
    New,
    /// `If-Match` with the `ETag` that was read.
    Match,
}

/// Why an object is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// To splice into it.
    Change,
    /// A create found the object there (`412`): linked if it is ours already, else spliced.
    Exists,
    /// A change found it changed meanwhile (`412`): linked if it says what the device holds, else a conflict.
    Verify,
    /// The `PUT` did not tell the new `ETag`.
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Get(Why),
    Put(Cond),
    Delete,
    /// The delete of a moved task's old copy.
    DropOld,
    Make,
    Rename,
}

/// The old copy of a moved task.
struct Old {
    path: String,
    etag: String,
}

/// The change in flight.
struct Job {
    /// What the `Pushed` or `Refusal` names it by.
    key: String,
    /// The `UID` (or a list's address).
    id: String,
    occ: Option<String>,
    mine: Option<Mine>,
    name: String,
    /// The object now worked on.
    path: String,
    /// Where a moved task goes, until it is read.
    to: Option<String>,
    from: Option<Old>,
    /// The version the object has now (or the delete's precondition).
    etag: String,
    /// The version the device linked: an update finding another one meets a change of the other side.
    seen: String,
    /// The change ends with the item gone (a delete or an occurrence's).
    removes: bool,
    stage: Stage,
}

impl Job {
    fn new(key: String, id: String, path: String, stage: Stage) -> Job {
        Job {
            key,
            id,
            occ: None,
            mine: None,
            name: String::new(),
            path,
            to: None,
            from: None,
            etag: String::new(),
            seen: String::new(),
            removes: false,
            stage,
        }
    }
}

/// The next step of the conversation.
enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again.
    Retry(Class),
    Over,
}

/// The hook of the table: a server that cannot make the list refuses that list, not the connection.
struct Dav {
    collection: bool,
}

impl Hook for Dav {
    fn special(&self, ctx: &Ctx, head: &Head, _: &[u8]) -> Option<Class> {
        let refused = matches!(head.status, 403 | 409 | 415 | 422 | 501);
        (self.collection && ctx.op == Op::Create && refused)
            .then_some(Class::ItemRefused(Reason::Rejected))
    }
}

/// The writes of one push to one CalDAV connection.
pub struct Write {
    host: Host,
    layout: Layout,
    zone: Zone,
    now: UnixSecs,
    puts: Puts,
    next: usize,
    /// The versions this push wrote: an object at one of them was changed by the push itself.
    wrote: Vec<String>,
    job: Option<Job>,
    out: VecDeque<Step>,
    run: Run,
    current: Option<Request>,
    op: Op,
    probe: Probe,
    head: Option<Head>,
    /// An object being read.
    body: Vec<u8>,
    big: bool,
    scanner: Scanner,
    declined: bool,
    broken: bool,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Write({} of {} puts)", self.next, self.puts.len())
    }
}

impl Write {
    /// The writes for `puts` on `host`. `zone` is the device's: the zone of a time it holds without one. `now` stamps the
    /// objects.
    pub fn new(host: Host, layout: Layout, puts: Puts, zone: &str, now: UnixSecs) -> Write {
        Write {
            host,
            layout,
            zone: Zone::named(zone).unwrap_or(Zone::Utc),
            now,
            puts,
            next: 0,
            wrote: Vec::new(),
            job: None,
            out: VecDeque::new(),
            run: Run::Waiting,
            current: None,
            op: Op::Update,
            probe: Probe::new(),
            head: None,
            body: Vec::new(),
            big: false,
            scanner: Scanner::new(0),
            declined: false,
            broken: false,
        }
    }

    fn build(
        &self,
        verb: Verb,
        path: &str,
        headers: &[(HeaderName, &str)],
        body: Option<String>,
    ) -> Result<Request, Reason> {
        let wrong = |_: RequestError| Reason::Malformed;
        let mut request = Request::new(verb, self.host.clone(), path)
            .map_err(wrong)?
            .with_auth(Auth::Basic);
        for (name, value) in headers {
            request = request.with_header(*name, value).map_err(wrong)?;
        }
        match body {
            Some(text) => request.with_body(Body::text(text)).map_err(|e| match e {
                RequestError::Body => Reason::TooLong,
                _ => Reason::Malformed,
            }),
            None => Ok(request),
        }
    }

    fn get(&self, path: &str) -> Result<Request, Reason> {
        self.build(Verb::Get, path, &[], None)
    }

    fn put(&self, path: &str, body: String, cond: Cond, etag: &str) -> Result<Request, Reason> {
        let condition = match cond {
            Cond::New => (HeaderName::IfNoneMatch, "*"),
            Cond::Match => (HeaderName::IfMatch, etag),
        };
        let headers = [(HeaderName::ContentType, ICS), condition];
        self.build(Verb::Put, path, &headers, Some(body))
    }

    fn delete(&self, path: &str, etag: &str) -> Result<Request, Reason> {
        let headers: &[(HeaderName, &str)] = if etag.is_empty() {
            &[]
        } else {
            &[(HeaderName::IfMatch, etag)]
        };
        self.build(Verb::Delete, path, headers, None)
    }

    /// The next request of the change in flight, or its end.
    fn go(&mut self, stage: Stage, op: Op, request: Result<Request, Reason>) {
        match request {
            Ok(request) => {
                if let Some(job) = self.job.as_mut() {
                    job.stage = stage;
                }
                self.op = op;
                self.run = Run::Send(request);
            }
            Err(reason) => self.refuse(reason),
        }
    }

    fn arm(&mut self, request: &Request) {
        self.current = Some(request.clone());
        self.probe = Probe::new();
        self.head = None;
        self.body.clear();
        self.big = false;
        self.scanner.reset();
        self.declined = false;
        self.broken = false;
    }

    fn stop(&mut self, class: Class) {
        self.out.push_back(Step::Failed(class));
        self.job = None;
        self.run = Run::Over;
    }

    /// The item is refused; the push goes on with the next.
    fn refuse(&mut self, reason: Reason) {
        if let Some(job) = self.job.take() {
            self.out
                .push_back(Step::Refused(crate::connect::conv::Refusal {
                    id: job.key,
                    reason,
                }));
        }
        self.run = Run::Waiting;
    }

    /// The other side holds the change now.
    fn pushed(&mut self) {
        let Some(job) = self.job.take() else { return };
        let remote = (!job.removes).then(|| RemoteRef {
            id: job.id,
            version: job.etag,
            href: Some(job.path),
            occ: job.occ.clone(),
        });
        self.out.push_back(Step::Pushed(Pushed {
            key: job.key,
            remote,
            occ: job.occ,
        }));
        self.run = Run::Waiting;
    }

    /// A list is made or named.
    fn listed(&mut self) {
        let Some(job) = self.job.take() else { return };
        self.out.push_back(Step::Pushed(Pushed {
            key: job.key,
            remote: Some(RemoteRef::new(&job.path, LIST_VERSION)),
            occ: None,
        }));
        self.run = Run::Waiting;
    }

    /// Starts the next change; `false` when there is none.
    fn begin(&mut self) -> bool {
        if self.next >= self.puts.len() {
            return false;
        }
        let at = self.next;
        self.next += 1;
        let Ok(put) = self.puts.get(at) else {
            self.stop(Class::Problem(Problem::Server));
            return true;
        };
        let key = put.key().to_owned();
        let started = match put {
            Put::Create { key, fields } => self.create(key, fields),
            Put::Update {
                id,
                version,
                occ,
                href,
                fields,
            } => self.update(id, version, occ, href, fields),
            Put::Delete {
                id,
                version,
                occ,
                href,
            } => self.remove(id, version, occ, href),
            Put::MakeList { key, name } => self.make(key, name),
            Put::RenameList { id, name } => self.rename(id, name),
        };
        if let Err(reason) = started {
            self.job = None;
            self.out
                .push_back(Step::Refused(Refusal { id: key, reason }));
        }
        true
    }

    fn mine(&self, fields: RemoteFields) -> Result<Mine, Reason> {
        Mine::of(fields, self.zone).ok_or(Reason::Malformed)
    }

    fn create(&mut self, key: String, fields: RemoteFields) -> Result<(), Reason> {
        let mine = self.mine(fields)?;
        let collection = match mine.kind() {
            write::Kind::Todo => mine.list(),
            write::Kind::Event => self.layout.events.as_deref(),
        }
        .ok_or(Reason::Rejected)?;
        let path = format!("{collection}{key}.ics");
        let body = write::create(&mine.ours(), &key, self.now).map_err(reason_of)?;
        let request = self.put(&path, body, Cond::New, "")?;
        let mut job = Job::new(key.clone(), key, path, Stage::Put(Cond::New));
        job.mine = Some(mine);
        self.job = Some(job);
        self.go(Stage::Put(Cond::New), Op::Create, Ok(request));
        Ok(())
    }

    fn update(
        &mut self,
        id: String,
        version: Option<String>,
        occ: Option<String>,
        href: Option<String>,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let href = href.ok_or(Reason::Malformed)?;
        let mine = self.mine(fields)?;
        let request = self.get(&href)?;
        let mut job = Job::new(
            id.clone(),
            id.clone(),
            href.clone(),
            Stage::Get(Why::Change),
        );
        if let Some(to) = mine.list().filter(|to| occ.is_none() && !within(&href, to)) {
            job.to = Some(format!("{to}{}", file_of(&href, &id)));
        }
        job.occ = occ;
        job.mine = Some(mine);
        job.seen = version.unwrap_or_default();
        self.job = Some(job);
        self.go(Stage::Get(Why::Change), Op::Update, Ok(request));
        Ok(())
    }

    fn remove(
        &mut self,
        id: String,
        version: Option<String>,
        occ: Option<String>,
        href: Option<String>,
    ) -> Result<(), Reason> {
        let href = href.ok_or(Reason::Malformed)?;
        let (stage, request) = match occ {
            None => (
                Stage::Delete,
                self.delete(&href, version.as_deref().unwrap_or(""))?,
            ),
            Some(_) => (Stage::Get(Why::Change), self.get(&href)?),
        };
        let mut job = Job::new(id.clone(), id, href, stage);
        job.removes = true;
        job.occ = occ;
        self.job = Some(job);
        self.go(stage, Op::Delete, Ok(request));
        Ok(())
    }

    fn make(&mut self, key: String, name: String) -> Result<(), Reason> {
        let home = self.layout.home.as_deref().ok_or(Reason::Rejected)?;
        let path = format!("{home}{key}/");
        let body = format!(
            "{XML_HEAD}<d:mkcol xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:set><d:prop>\
             <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
             <d:displayname>{}</d:displayname>\
             <c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set>\
             </d:prop></d:set></d:mkcol>",
            escape(&name)
        );
        let request = self.build(
            Verb::Mkcol,
            &path,
            &[(HeaderName::ContentType, XML)],
            Some(body),
        )?;
        let mut job = Job::new(key.clone(), key, path, Stage::Make);
        job.name = name;
        self.job = Some(job);
        self.go(Stage::Make, Op::Create, Ok(request));
        Ok(())
    }

    fn rename(&mut self, id: String, name: String) -> Result<(), Reason> {
        let mut job = Job::new(id.clone(), id.clone(), id, Stage::Rename);
        job.name = name;
        self.job = Some(job);
        self.name_it()
    }

    /// `PROPPATCH` of the list's `displayname`.
    fn name_it(&mut self) -> Result<(), Reason> {
        let Some(job) = self.job.as_ref() else {
            return Ok(());
        };
        let body = format!(
            "{XML_HEAD}<d:propertyupdate xmlns:d=\"DAV:\"><d:set><d:prop><d:displayname>{}</d:displayname></d:prop></d:set></d:propertyupdate>",
            escape(&job.name)
        );
        let request = self.build(
            Verb::Proppatch,
            &job.path,
            &[(HeaderName::ContentType, XML)],
            Some(body),
        )?;
        self.go(Stage::Rename, Op::Update, Ok(request));
        Ok(())
    }

    /// The answer's status decided something other than the table does.
    fn precondition(&mut self, stage: Stage) {
        let Some(job) = self.job.as_ref() else { return };
        let why = if stage == Stage::Put(Cond::New) {
            Why::Exists
        } else {
            Why::Verify
        };
        let request = self.get(&job.path);
        self.go(Stage::Get(why), Op::Update, request);
    }

    /// An object read: what the splice makes of it.
    fn read(&mut self, why: Why, etag: String, stored: Vec<u8>) {
        let Some(job) = self.job.as_mut() else { return };
        if why == Why::Tag {
            self.wrote.push(etag.clone());
            job.etag = etag;
            return self.after_write();
        }
        if job.removes {
            return self.exclude(why, etag, &stored);
        }
        if why == Why::Change && job.to.is_some() {
            return self.moving(etag, &stored);
        }
        self.change(why, etag, &stored);
    }

    /// An occurrence's delete.
    fn exclude(&mut self, why: Why, etag: String, stored: &[u8]) {
        let Some(job) = self.job.as_ref() else { return };
        let Some(id) = job.occ.as_deref() else {
            return self.refuse(Reason::Malformed);
        };
        let time = match series::occurrence(stored, id) {
            Ok(time) => time,
            Err(reason) => return self.refuse(reason),
        };
        let body = match splice::exclude(stored, &time, self.now) {
            Ok(body) => body,
            Err(e) => return self.refuse(reason_of(e)),
        };
        if why == Why::Verify {
            return if alike(stored, &body) {
                self.pushed()
            } else {
                self.refuse(Reason::Conflict)
            };
        }
        self.store(etag, body);
    }

    /// An update, or the second look at a create or a change that found the object changed.
    fn change(&mut self, why: Why, etag: String, stored: &[u8]) {
        let stale = self.changed_meanwhile(why, &etag);
        let Some(job) = self.job.as_mut() else { return };
        let Some(mine) = job.mine.as_ref() else {
            return self.refuse(Reason::Malformed);
        };
        let time = match job.occ.as_deref() {
            Some(id) => match series::occurrence(stored, id) {
                Ok(time) => Some(time),
                Err(reason) => return self.refuse(reason),
            },
            None => None,
        };
        let target = time.as_ref().map_or(Target::Master, Target::Occurrence);
        let ours = mine.ours();
        if same(stored, target, &ours, self.now) {
            job.etag = etag;
            return self.after_write();
        }
        if why == Why::Verify || stale {
            return self.refuse(Reason::Conflict);
        }
        match splice::update(stored, target, &ours, self.now) {
            Ok(body) => self.store(etag, body),
            Err(e) => self.refuse(reason_of(e)),
        }
    }

    /// The object is not at the version the device linked, and this push did not make it so.
    fn changed_meanwhile(&self, why: Why, etag: &str) -> bool {
        let Some(job) = self.job.as_ref() else {
            return false;
        };
        why == Why::Change
            && !job.seen.is_empty()
            && job.seen != etag
            && !self.wrote.iter().any(|w| w == etag)
    }

    /// A moved task: the old object spliced, to be written new.
    fn moving(&mut self, etag: String, stored: &[u8]) {
        if self.changed_meanwhile(Why::Change, &etag) {
            return self.refuse(Reason::Conflict);
        }
        let Some(job) = self.job.as_mut() else { return };
        let (Some(mine), Some(to)) = (job.mine.as_ref(), job.to.take()) else {
            return self.refuse(Reason::Malformed);
        };
        let body = match splice::update(stored, Target::Master, &mine.ours(), self.now) {
            Ok(body) => body,
            Err(e) => return self.refuse(reason_of(e)),
        };
        let from = std::mem::replace(&mut job.path, to);
        job.from = Some(Old { path: from, etag });
        let request = self.put(&self.path_of_job(), body, Cond::New, "");
        self.go(Stage::Put(Cond::New), Op::Create, request);
    }

    fn path_of_job(&self) -> String {
        self.job
            .as_ref()
            .map(|j| j.path.clone())
            .unwrap_or_default()
    }

    fn store(&mut self, etag: String, body: String) {
        let request = self.put(&self.path_of_job(), body, Cond::Match, &etag);
        let op = if self.job.as_ref().is_some_and(|j| j.removes) {
            Op::Delete
        } else {
            Op::Update
        };
        self.go(Stage::Put(Cond::Match), op, request);
    }

    /// The new object is in place: the old copy of a moved task goes, then the change is done.
    fn after_write(&mut self) {
        let Some(job) = self.job.as_ref() else { return };
        match job.from.as_ref() {
            Some(old) => {
                let request = self.delete(&old.path, &old.etag);
                self.go(Stage::DropOld, Op::Delete, request);
            }
            None => self.pushed(),
        }
    }

    /// A `2xx` to the stage's request.
    fn proceed(&mut self, stage: Stage, head: &Head) {
        match stage {
            Stage::Get(why) => {
                let Some(etag) = head.etag.clone().filter(|e| !e.is_empty()) else {
                    return self.stop(Class::Problem(Problem::Server));
                };
                let stored = std::mem::take(&mut self.body);
                self.read(why, etag, stored);
            }
            Stage::Put(_) => self.written(head),
            Stage::Delete | Stage::DropOld => self.pushed(),
            Stage::Make => self.listed(),
            Stage::Rename => self.renamed(),
        }
    }

    fn written(&mut self, head: &Head) {
        let Some(job) = self.job.as_mut() else { return };
        if job.removes {
            return self.pushed();
        }
        match head.etag.clone().filter(|e| !e.is_empty()) {
            Some(etag) => {
                self.wrote.push(etag.clone());
                job.etag = etag;
                self.after_write();
            }
            None => {
                let request = self.get(&self.path_of_job());
                self.go(Stage::Get(Why::Tag), Op::Update, request);
            }
        }
    }

    fn renamed(&mut self) {
        let sound = self.probe.seen() == 0 || (!self.broken && self.scanner.finish().is_ok());
        if sound && !self.declined {
            self.listed();
        } else {
            self.refuse(Reason::Rejected);
        }
    }

    /// The `MKCOL` found the address taken: an earlier try made it, so it only needs its name.
    fn exists(&mut self) {
        if let Err(reason) = self.name_it() {
            self.refuse(reason);
        }
    }
}

impl Answer for Write {
    fn head(&mut self, head: &Head) -> Flow {
        self.head = Some(head.clone());
        self.probe.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        crate::pause::point();
        let flow = self.probe.piece(bytes);
        let ok = self
            .head
            .as_ref()
            .is_some_and(|h| (200..300).contains(&h.status));
        if !ok || flow == Flow::Stop || self.broken {
            return flow;
        }
        match self.job.as_ref().map(|j| j.stage) {
            Some(Stage::Get(_)) => {
                if self.body.len() + bytes.len() > K_CONN_ITEM_MAX {
                    self.big = true;
                    return Flow::Stop;
                }
                self.body.extend_from_slice(bytes);
            }
            Some(Stage::Rename) => {
                let declined = &mut self.declined;
                let fed = self.scanner.feed(bytes, &mut |event| {
                    if let Event::PropstatStatus(code) | Event::ResponseStatus(code) = event {
                        *declined |= code >= 300;
                    }
                    Ok(())
                });
                if fed.is_err() {
                    self.broken = true;
                    return Flow::Stop;
                }
            }
            _ => {}
        }
        flow
    }
}

impl Conversation for Write {
    fn step(&mut self) -> Step {
        loop {
            if let Some(step) = self.out.pop_front() {
                return step;
            }
            match std::mem::replace(&mut self.run, Run::Waiting) {
                Run::Send(request) => {
                    self.arm(&request);
                    return Step::Send(request);
                }
                Run::Retry(class) => {
                    self.run = self.current.clone().map_or(Run::Over, Run::Send);
                    return Step::Failed(class);
                }
                Run::Over => {
                    self.run = Run::Over;
                    return Step::Done;
                }
                Run::Waiting if self.job.is_none() && self.begin() => {}
                Run::Waiting => {
                    self.run = Run::Over;
                    return Step::Done;
                }
            }
        }
    }

    fn end(&mut self) {
        let Some(head) = self.head.clone() else {
            return self.failed(Failure::Malformed);
        };
        let Some(job) = self.job.as_ref() else { return };
        let stage = job.stage;
        if self.big {
            return self.refuse(Reason::TooLong);
        }
        match (stage, head.status) {
            (Stage::Put(_), 412) => return self.precondition(stage),
            (Stage::Make, 405) => return self.exists(),
            (Stage::Get(_), 404 | 410) if job.removes => return self.pushed(),
            _ => {}
        }
        let ctx = Ctx {
            kind: Kind::CalDav,
            op: self.op,
        };
        let hook = Dav {
            collection: stage == Stage::Make,
        };
        match self.probe.class(ctx, &hook) {
            Class::Ok => self.proceed(stage, &head),
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class @ Class::Problem(_) => self.stop(class),
            Class::ItemRefused(reason) => self.refuse(reason),
        }
    }

    fn failed(&mut self, failure: Failure) {
        if self.job.is_none() {
            return;
        }
        match failure.class(self.op) {
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class => self.stop(class),
        }
    }
}

fn reason_of(error: write::Error) -> Reason {
    match error {
        write::Error::Unwritable => Reason::TooLong,
        write::Error::NoTarget => Reason::Conflict,
        write::Error::Read(_) | write::Error::NoStart => Reason::Malformed,
    }
}

/// Whether the object at `href` is in the collection `collection`.
fn within(href: &str, collection: &str) -> bool {
    let plain =
        |s: &str| pct::decode(s, crate::connect::conv::PATH_MAX).unwrap_or_else(|_| s.to_owned());
    plain(href).starts_with(&plain(collection))
}

/// The file name a moved object keeps (its `UID` when the address has none).
fn file_of(href: &str, uid: &str) -> String {
    match href.rsplit('/').next().filter(|name| !name.is_empty()) {
        Some(name) => name.to_owned(),
        None => {
            let mut name = String::new();
            pct::encode_segment(uid, &mut name);
            name + ".ics"
        }
    }
}

const XML_HEAD: &str = r#"<?xml version="1.0" encoding="utf-8"?>"#;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !c.is_control()) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}
