// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Calendar writes as a [`Conversation`]: the device's pushes ([`Put`]s) as requests to Graph and its answers as [`Pushed`]
//! and [`Refusal`] steps.
//!
//! * **A create** is `POST calendars/{id}/events` with `transactionId` = the key, so a create that was cut and sent again
//!   answers the event the first one made (and a read that meets the key links it). The answer's id and `changeKey` are the
//!   link.
//! * **An update** is `PATCH events/{id}` with our fields only and `If-Match` the version the device linked. A `412` reads the
//!   event: when it already says what the device holds (an earlier try got through) it is linked at its version, else the item
//!   is refused as a conflict and the read that follows decides.
//! * **A delete** is `DELETE events/{id}` with `If-Match`; a `404` is done, a `412` a conflict. An occurrence is its own event
//!   with its own id, so it goes the same way; the series is never touched.
//! * Lists are the Tasks row's: a list put here is refused.
//!
//! Every request is `Auth::Bearer` to the one API host. `Debug` prints sizes only.

use std::collections::VecDeque;
use std::fmt;

use super::super::wire::{segment, Api};
use super::event::{self, RawEvent};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Probe, Pushed, Refusal,
    RemoteFields, RemoteRef, Request, RequestError, Step, Verb,
};
use crate::connect::phase::{Put, Puts};
use crate::connect::{Kind, Problem, Reason};
use crate::pause;
use crate::tz::TzRule;
use crate::tzdb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    Update,
    /// The event read after a `412`.
    Verify,
    Delete,
}

/// The change in flight.
struct Job {
    /// What the `Pushed` or `Refusal` names it by.
    key: String,
    /// The event's id (a create has none until Graph answers).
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
    probe: Probe,
    head: Option<Head>,
    body: Vec<u8>,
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
            probe: Probe::new(),
            head: None,
            body: Vec::new(),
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
            Put::Create { key, fields } => self.create(key, &fields),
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

    fn create(&mut self, key: String, fields: &RemoteFields) -> Result<(), Reason> {
        let calendar = self.calendar.as_deref().ok_or(Reason::Rejected)?;
        let body = self.body_of(fields, Some(&key))?;
        let path = format!("/calendars/{}/events", segment(calendar));
        let request = self.api.write(Verb::Post, &path, Some(body), None);
        self.job = Some(Job {
            key,
            id: String::new(),
            occ: None,
            fields: None,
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
        let body = self.body_of(&fields, None)?;
        let path = format!("/events/{}", segment(&id));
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
        let path = format!("/events/{}", segment(&id));
        let request = self
            .api
            .write(Verb::Delete, &path, None, version.as_deref());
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
        let body = std::mem::take(&mut self.body);
        let raw = serde_json::from_slice::<RawEvent<'_>>(&body).ok()?;
        event::link_of(&raw)
    }

    /// A `2xx` to the stage's request.
    fn proceed(&mut self, stage: Stage) {
        match stage {
            Stage::Delete => self.pushed(None),
            Stage::Create | Stage::Update | Stage::Verify => match self.linked() {
                Some(link) => self.pushed(Some(link)),
                // the change went through but its answer cannot be read: sent again, a create finds its key
                None => self.run = Run::Retry(Class::TRY_AGAIN),
            },
        }
    }

    /// `412` on a change: the event is read, and linked if it already says what the device holds.
    fn precondition(&mut self) {
        let Some(job) = self.job.as_ref() else { return };
        let request = self.api.get(&format!("/events/{}", segment(&job.id)));
        self.go(Stage::Verify, Op::Read, request);
    }

    /// The event read after a `412`.
    fn verified(&mut self) {
        let body = std::mem::take(&mut self.body);
        let Some(job) = self.job.as_ref() else { return };
        let Ok(raw) = serde_json::from_slice::<RawEvent<'_>>(&body) else {
            return self.refuse(Reason::Conflict);
        };
        let ours = job
            .fields
            .as_ref()
            .and_then(|f| event::canon(f, &self.zone));
        let theirs = event::fields(&raw)
            .ok()
            .and_then(|f| event::canon(&f, &self.zone));
        match (ours.zip(theirs), event::link_of(&raw)) {
            (Some((a, b)), Some(link)) if a == b => self.pushed(Some(link)),
            _ => self.refuse(Reason::Conflict),
        }
    }
}

impl Answer for Write {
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

impl Conversation for Write {
    fn step(&mut self) -> Step {
        loop {
            if let Some(step) = self.out.pop_front() {
                return step;
            }
            match std::mem::replace(&mut self.run, Run::Waiting) {
                Run::Send(request) => {
                    self.current = Some(request.clone());
                    self.probe = Probe::new();
                    self.head = None;
                    self.body.clear();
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
        let Some(stage) = self.job.as_ref().map(|j| j.stage) else {
            return;
        };
        if self.probe.exceeded() {
            return self.refuse(Reason::TooLong);
        }
        if stage != Stage::Verify && head.status == 412 && stage != Stage::Create {
            return if stage == Stage::Update {
                self.precondition()
            } else {
                self.refuse(Reason::Conflict)
            };
        }
        if stage == Stage::Verify && head.status == 404 {
            return self.refuse(Reason::Conflict);
        }
        let ctx = Ctx {
            kind: Kind::Microsoft,
            op: self.op,
        };
        match self.probe.class(ctx, &crate::connect::conv::NoHook) {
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
