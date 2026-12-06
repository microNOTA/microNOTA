// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calendar writes as a [`Conversation`]: the device's pushes ([`Put`]s) as requests to Google and its answers as [`Pushed`]
//! and [`Refusal`] steps.
//!
//! * **A create** is `POST calendars/{id}/events` with `id` = the create key (lower-case letters up to `v` and digits, which
//!   the key is). A `409` says the id exists: the event is read, and linked at its `etag` when it already says what the device
//!   holds (an earlier try got through), else the item is refused as a conflict and the read that finds the key decides. The
//!   answer's `id` and `etag` are the link.
//! * **An update** is `PATCH calendars/{id}/events/{event}` with our fields only and `If-Match` the `etag` the device linked.
//!   A `412` reads the event, like a `409` does.
//! * **A delete** is `DELETE` with `If-Match`; a `404` or `410` (already deleted) is done, a `412` a conflict. An occurrence
//!   is an event of its own with its own id, so it goes the same way; the series is never touched.
//! * Lists are the Tasks row's: a list put here is refused.
//!
//! Every request is `Auth::Bearer` to the one API host, asks only for the `id` and `etag` back (a read for the event's
//! fields), and sends no notification of its own (`sendUpdates` stays at Google's default, none). `Debug` prints sizes only.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{escape, Api, Inbox, Special, CALENDAR};
use super::event::{self, Home, RawEvent, FIELDS};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Pushed, Refusal, RemoteFields,
    RemoteRef, Request, RequestError, Step, Verb,
};
use crate::connect::graph::calendar::canon;
use crate::connect::phase::{Put, Puts};
use crate::connect::{Kind, Problem, Reason};
use crate::tz::TzRule;
use crate::tzdb;

/// What an `insert` and a `PATCH` send back.
const ANSWER: &str = "fields=id,etag";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    Update,
    /// The event read after a `409` or a `412`.
    Verify,
    Delete,
}

/// The change in flight.
struct Job {
    /// What the `Pushed` or `Refusal` names it by.
    key: String,
    /// The event's id (a create's is its key).
    id: String,
    occ: Option<String>,
    fields: Option<RemoteFields>,
    stage: Stage,
}

enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again.
    Retry(Class),
    Over,
}

/// The writes of one push to one calendar.
pub struct Write {
    api: Api,
    calendar: Option<String>,
    zone_name: String,
    zone: TzRule,
    puts: Puts,
    next: usize,
    job: Option<Job>,
    out: VecDeque<Step>,
    run: Run,
    current: Option<Request>,
    op: Op,
    inbox: Inbox,
    hook: Special,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Write({} of {} puts)", self.next, self.puts.len())
    }
}

impl Write {
    /// The writes for `puts` into `calendar` (none: nothing is chosen, a create is refused). `zone` is the device's, which
    /// a time without a zone is written in.
    pub fn new(api: Api, calendar: Option<String>, puts: Puts, zone: &str) -> Option<Write> {
        let zone_name = tzdb::canonical(zone)?.to_owned();
        let rule = tzdb::lookup(&zone_name)?;
        Some(Write {
            api,
            calendar,
            zone_name,
            zone: rule,
            puts,
            next: 0,
            job: None,
            out: VecDeque::new(),
            run: Run::Waiting,
            current: None,
            op: Op::Update,
            inbox: Inbox::new(),
            hook: Special::default(),
        })
    }

    fn go(&mut self, stage: Stage, op: Op, request: Result<Request, RequestError>) {
        match request {
            Ok(request) => {
                if let Some(job) = self.job.as_mut() {
                    job.stage = stage;
                }
                self.op = op;
                self.run = Run::Send(request);
            }
            Err(RequestError::Body) => self.refuse(Reason::TooLong),
            Err(_) => self.refuse(Reason::Malformed),
        }
    }

    fn stop(&mut self, class: Class) {
        self.out.push_back(Step::Failed(class));
        self.job = None;
        self.run = Run::Over;
    }

    /// The item is refused; the push goes on with the next.
    fn refuse(&mut self, reason: Reason) {
        if let Some(job) = self.job.take() {
            self.out.push_back(Step::Refused(Refusal {
                id: job.key,
                reason,
            }));
        }
        self.run = Run::Waiting;
    }

    /// The other side holds the change now.
    fn pushed(&mut self, remote: Option<RemoteRef>) {
        let Some(job) = self.job.take() else { return };
        self.out.push_back(Step::Pushed(Pushed {
            key: job.key,
            remote,
            occ: job.occ,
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
                fields,
                ..
            } => self.update(id, version, occ, fields),
            Put::Delete {
                id, version, occ, ..
            } => self.remove(id, version, occ),
            Put::MakeList { .. } | Put::RenameList { .. } => Err(Reason::Rejected),
        };
        if let Err(reason) = started {
            self.job = None;
            self.out
                .push_back(Step::Refused(Refusal { id: key, reason }));
        }
        true
    }

    fn body_of(&self, fields: &RemoteFields, key: Option<&str>) -> Result<String, Reason> {
        event::body(fields, &self.zone_name, &self.zone, key)
    }

    /// The path of an event of the chosen calendar (`None`: no calendar is chosen).
    fn path(&self, id: Option<&str>, query: &str) -> Result<String, Reason> {
        let calendar = self.calendar.as_deref().ok_or(Reason::Rejected)?;
        let tail = id.map_or_else(String::new, |id| format!("/{}", escape(id)));
        let query = if query.is_empty() {
            String::new()
        } else {
            format!("?{query}")
        };
        Ok(format!(
            "{CALENDAR}/calendars/{}/events{tail}{query}",
            escape(calendar)
        ))
    }

    fn create(&mut self, key: String, fields: RemoteFields) -> Result<(), Reason> {
        if !event::id_ok(&key) {
            return Err(Reason::Malformed);
        }
        let path = self.path(None, ANSWER)?;
        let body = self.body_of(&fields, Some(&key))?;
        let request = self.api.write(Verb::Post, &path, Some(body), None);
        self.job = Some(Job {
            id: key.clone(),
            key,
            occ: None,
            fields: Some(fields),
            stage: Stage::Create,
        });
        self.go(Stage::Create, Op::Create, request);
        Ok(())
    }

    fn update(
        &mut self,
        id: String,
        version: Option<String>,
        occ: Option<String>,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let path = self.path(Some(&id), ANSWER)?;
        let body = self.body_of(&fields, None)?;
        let request = self
            .api
            .write(Verb::Patch, &path, Some(body), version.as_deref());
        self.job = Some(Job {
            key: id.clone(),
            id,
            occ,
            fields: Some(fields),
            stage: Stage::Update,
        });
        self.go(Stage::Update, Op::Update, request);
        Ok(())
    }

    fn remove(
        &mut self,
        id: String,
        version: Option<String>,
        occ: Option<String>,
    ) -> Result<(), Reason> {
        let path = self.path(Some(&id), "")?;
        let request = self.api.write(
            Verb::Delete,
            path.trim_end_matches('?'),
            None,
            version.as_deref(),
        );
        self.job = Some(Job {
            key: id.clone(),
            id,
            occ,
            fields: None,
            stage: Stage::Delete,
        });
        self.go(Stage::Delete, Op::Delete, request);
        Ok(())
    }

    /// The event an answer holds, as the link a push confirms.
    fn linked(&mut self) -> Option<RemoteRef> {
        let body = self.inbox.take();
        let raw = serde_json::from_slice::<RawEvent<'_>>(&body).ok()?;
        event::link_of(&raw)
    }

    /// A `2xx` to the stage's request.
    fn proceed(&mut self, stage: Stage) {
        match stage {
            Stage::Delete => self.pushed(None),
            Stage::Create | Stage::Update | Stage::Verify => match self.linked() {
                Some(link) => self.pushed(Some(link)),
                // the change went through but its answer cannot be read: sent again, a create finds its id taken
                None => self.run = Run::Retry(Class::TRY_AGAIN),
            },
        }
    }

    /// `409` on a create or `412` on an update: the event is read, and linked if it already says what the device holds.
    fn look(&mut self) {
        let Some(id) = self.job.as_ref().map(|j| j.id.clone()) else {
            return;
        };
        let request = self
            .path(Some(&id), &format!("fields={FIELDS}"))
            .map_err(|_| RequestError::Path)
            .and_then(|path| self.api.get(&path));
        self.go(Stage::Verify, Op::Read, request);
    }

    /// The event read after a `409` or a `412`.
    fn verified(&mut self) {
        let body = self.inbox.take();
        let Some(job) = self.job.as_ref() else { return };
        let Ok(raw) = serde_json::from_slice::<RawEvent<'_>>(&body) else {
            return self.refuse(Reason::Conflict);
        };
        let home = Home {
            name: &self.zone_name,
            rule: &self.zone,
        };
        let ours = job.fields.as_ref().and_then(|f| canon(f, &self.zone));
        let theirs = event::fields(&raw, home)
            .ok()
            .filter(|_| !event::cancelled(&raw))
            .and_then(|f| canon(&f, &self.zone));
        match (ours.zip(theirs), event::link_of(&raw)) {
            (Some((a, b)), Some(link)) if a == b => self.pushed(Some(link)),
            _ => self.refuse(Reason::Conflict),
        }
    }
}

impl Answer for Write {
    fn head(&mut self, head: &Head) -> Flow {
        self.inbox.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.inbox.piece(bytes)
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
                    self.current = Some(request.clone());
                    self.inbox.reset();
                    self.hook.reset();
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
        let Some(status) = self.inbox.status() else {
            return self.failed(Failure::Malformed);
        };
        let Some(stage) = self.job.as_ref().map(|j| j.stage) else {
            return;
        };
        if self.inbox.exceeded() {
            return self.refuse(Reason::TooLong);
        }
        match (stage, status) {
            (Stage::Create, 409) | (Stage::Update, 412) => return self.look(),
            (Stage::Delete, 412) => return self.refuse(Reason::Conflict),
            (Stage::Verify, 404 | 410) => return self.refuse(Reason::Conflict),
            _ => {}
        }
        let ctx = Ctx {
            kind: Kind::Google,
            op: self.op,
        };
        match self.inbox.class(ctx, &self.hook) {
            Class::Ok if stage == Stage::Verify => self.verified(),
            Class::Ok => self.proceed(stage),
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
