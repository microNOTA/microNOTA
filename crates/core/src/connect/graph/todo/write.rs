// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! To Do writes as a [`Conversation`]: the device's pushes ([`Put`]s) as requests to Graph and its answers as [`Pushed`] and
//! [`Refusal`] steps.
//!
//! * **A create** is `POST todo/lists/{id}/tasks` with one linked resource whose `externalId` is the key (a read that meets
//!   the key links the task). A server that leaves the resource out is told it with `POST …/linkedResources`. The answer's id
//!   and version, with the list in `href`, are the link. To Do does not know the same create twice, so a create whose outcome
//!   is unknown first looks for the key in the list ([`Look`]) and is sent again only when it is not there. The driver ends
//!   an order at a failed request and the phase sends what is unconfirmed in a new push, so **a push whose first change is a
//!   create looks first** (only the first change of a push can be one that was cut); later creates are sent at once.
//! * **An update** is `PATCH` of the task in the list its link names, `If-Match` the version the device linked. A `412` reads
//!   the task: when it already says what the device holds (an earlier try got through) it is linked at its version, else the
//!   item is refused as a conflict and the read that follows decides. `404` is a conflict too.
//! * **A move** (the update's list is not the link's) is a copy made in the new list and then the original deleted, since the
//!   id changes: the copy carries a marker made from the original's id, found again by the look if the push was cut between
//!   the two; the delete is unconditional (the move was the device's decision). The copy has the device's fields only (the
//!   checklist, attachments and recurrence of the original do not move).
//! * **A delete** is `DELETE` in the list the link names, `If-Match` the linked version; `404` is done, `412` a conflict.
//! * **A list** is `POST todo/lists` (looked for by its name first when the outcome is unknown) and is renamed by `PATCH`; a
//!   list's version in its link is `1`.
//!
//! Every request is `Auth::Bearer` to the one API host. `Debug` prints sizes only.

use std::collections::VecDeque;
use std::fmt;

use serde::Deserialize;
use serde_json::json;

use super::super::wire::{segment, Api, Text};
use super::io::Inbox;
use super::look::{Look, Seen, Target};
use super::task::{self, RawTask, TITLE_MAX};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, NoHook, Op, Pushed, Refusal,
    RemoteFields, RemoteRef, Request, RequestError, Step, Verb,
};
use crate::connect::phase::{Put, Puts};
use crate::connect::{Kind, Problem, Reason};
use crate::tz::TzRule;
use crate::tzdb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    /// The linked resource of a task the server made without it.
    Link,
    Update,
    /// The task read after a `412`.
    Verify,
    Delete,
    /// The original of a move.
    MoveDelete,
    /// Looking for what a create may have made.
    Look,
    MakeList,
    RenameList,
}

impl Stage {
    fn op(self) -> Op {
        match self {
            Stage::Create | Stage::Link | Stage::MakeList => Op::Create,
            Stage::Update | Stage::RenameList => Op::Update,
            Stage::Verify | Stage::Look => Op::Read,
            Stage::Delete | Stage::MoveDelete => Op::Delete,
        }
    }
}

/// The change in flight.
struct Job {
    /// What the `Pushed` or `Refusal` names it by.
    key: String,
    stage: Stage,
    /// The list the task is made in or lives in (a move: the new one).
    list: String,
    /// The task's id (a create has none until Graph answers; a move: the original's).
    id: String,
    /// A move's original list.
    from: Option<String>,
    marker: Option<String>,
    fields: Option<RemoteFields>,
    /// The new task, once it exists.
    made: Option<RemoteRef>,
    /// The outcome of the create just sent is not known.
    unsure: bool,
    /// The create to send when the look finds nothing.
    resend: Option<Request>,
}

enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again (or, for a create of unknown
    /// outcome, the look first).
    Retry(Class),
    Over,
}

/// The writes of one push.
pub struct Write {
    api: Api,
    rule: TzRule,
    puts: Puts,
    next: usize,
    job: Option<Job>,
    look: Option<Look>,
    out: VecDeque<Step>,
    run: Run,
    current: Option<Request>,
    inbox: Inbox,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Write({} of {} puts)", self.next, self.puts.len())
    }
}

/// What a move's copy is told by: a short digest of the original's id, so the same move is found again.
fn move_marker(id: &str) -> String {
    let digest = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("nm{digest:016x}")
}

#[derive(Deserialize)]
struct RawName<'a> {
    #[serde(borrow, default)]
    id: Text<'a>,
}

impl Write {
    /// The writes for `puts`. `zone` is the device's, which a relative reminder counts back in.
    pub fn new(api: Api, puts: Puts, zone: &str) -> Option<Write> {
        let rule = tzdb::lookup(tzdb::canonical(zone)?)?;
        Some(Write {
            api,
            rule,
            puts,
            next: 0,
            job: None,
            look: None,
            out: VecDeque::new(),
            run: Run::Waiting,
            current: None,
            inbox: Inbox::new(),
        })
    }

    fn stage(&self) -> Option<Stage> {
        self.job.as_ref().map(|j| j.stage)
    }

    fn go(&mut self, stage: Stage, request: Result<Request, RequestError>) {
        match request {
            Ok(request) => {
                if let Some(job) = self.job.as_mut() {
                    job.stage = stage;
                }
                self.run = Run::Send(request);
            }
            Err(RequestError::Body) => self.refuse(Reason::TooLong),
            Err(_) => self.refuse(Reason::Malformed),
        }
    }

    fn stop(&mut self, class: Class) {
        self.out.push_back(Step::Failed(class));
        self.job = None;
        self.look = None;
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
        self.look = None;
        self.run = Run::Waiting;
    }

    /// The other side holds the change now.
    fn pushed(&mut self, remote: Option<RemoteRef>) {
        let Some(job) = self.job.take() else { return };
        self.out.push_back(Step::Pushed(Pushed {
            key: job.key,
            remote,
            occ: None,
        }));
        self.look = None;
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
                href,
                fields,
                ..
            } => self.update(id, version, href, fields),
            Put::Delete {
                id, version, href, ..
            } => self.remove(id, version, href),
            Put::MakeList { key, name } => self.make_list(key, &name),
            Put::RenameList { id, name } => self.rename_list(id, &name),
        };
        if let Err(reason) = started {
            self.job = None;
            self.out
                .push_back(Step::Refused(Refusal { id: key, reason }));
        }
        true
    }

    fn job(&mut self, key: String, stage: Stage, list: String, id: String) {
        self.job = Some(Job {
            key,
            stage,
            list,
            id,
            from: None,
            marker: None,
            fields: None,
            made: None,
            unsure: false,
            resend: None,
        });
    }

    fn tasks_path(list: &str) -> String {
        format!("/todo/lists/{}/tasks", segment(list))
    }

    fn task_path(list: &str, id: &str) -> String {
        format!("{}/{}", Write::tasks_path(list), segment(id))
    }

    fn create(&mut self, key: String, fields: RemoteFields) -> Result<(), Reason> {
        let list = fields.list.clone().ok_or(Reason::Rejected)?;
        let body = task::body(&fields, &self.rule, Some(&key))?;
        let request = self
            .api
            .write(Verb::Post, &Write::tasks_path(&list), Some(body), None);
        self.job(key.clone(), Stage::Create, list.clone(), String::new());
        if let Some(job) = self.job.as_mut() {
            job.marker = Some(key.clone());
        }
        if self.first() {
            return self.look_first(request, Target::Task { list, marker: key });
        }
        self.go(Stage::Create, request);
        Ok(())
    }

    /// Whether the change just begun is the push's first: the only one a push cut earlier can have left half done (the
    /// driver ends an order at a failed request and the phase sends the unconfirmed changes again in a new push).
    fn first(&self) -> bool {
        self.next == 1
    }

    /// The first change is a create: it is looked for before it is sent, since the push may be the second try of one the
    /// server already made.
    fn look_first(
        &mut self,
        request: Result<Request, RequestError>,
        target: Target,
    ) -> Result<(), Reason> {
        let request = request.map_err(|_| Reason::TooLong)?;
        if let Some(job) = self.job.as_mut() {
            job.resend = Some(request);
        }
        self.look_for(target);
        Ok(())
    }

    fn update(
        &mut self,
        id: String,
        version: Option<String>,
        href: Option<String>,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let target = fields.list.clone().or_else(|| href.clone());
        let here = href.clone().or_else(|| target.clone());
        let (Some(target), Some(here)) = (target, here) else {
            return Err(Reason::Malformed);
        };
        if target != here {
            return self.relocate(id, &here, target, fields);
        }
        let body = task::body(&fields, &self.rule, None)?;
        let request = self.api.write(
            Verb::Patch,
            &Write::task_path(&here, &id),
            Some(body),
            version.as_deref(),
        );
        self.job(id.clone(), Stage::Update, here, id);
        if let Some(job) = self.job.as_mut() {
            job.fields = Some(fields);
        }
        self.go(Stage::Update, request);
        Ok(())
    }

    fn remove(
        &mut self,
        id: String,
        version: Option<String>,
        href: Option<String>,
    ) -> Result<(), Reason> {
        let list = href.filter(|h| !h.is_empty()).ok_or(Reason::Malformed)?;
        let request = self.api.write(
            Verb::Delete,
            &Write::task_path(&list, &id),
            None,
            version.as_deref(),
        );
        self.job(id.clone(), Stage::Delete, list, id);
        self.go(Stage::Delete, request);
        Ok(())
    }

    /// A move: the copy in the new list is looked for (a push cut between the copy and the delete made it), else made.
    fn relocate(
        &mut self,
        id: String,
        from: &str,
        to: String,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let marker = move_marker(&id);
        let body = task::body(&fields, &self.rule, Some(&marker))?;
        let request = self
            .api
            .write(Verb::Post, &Write::tasks_path(&to), Some(body), None)
            .map_err(|_| Reason::TooLong)?;
        self.job(id.clone(), Stage::Look, to.clone(), id);
        if let Some(job) = self.job.as_mut() {
            job.from = Some(from.to_owned());
            job.marker = Some(marker.clone());
            job.fields = Some(fields);
            job.resend = Some(request);
        }
        self.look_for(Target::Task { list: to, marker });
        Ok(())
    }

    /// Sends the first request of a look.
    fn look_for(&mut self, target: Target) {
        let look = Look::new(target);
        let first = look.first(&self.api);
        self.look = Some(look);
        self.go(Stage::Look, first);
    }

    fn make_list(&mut self, key: String, name: &str) -> Result<(), Reason> {
        if name.trim().is_empty() {
            return Err(Reason::Malformed);
        }
        if name.chars().count() > TITLE_MAX {
            return Err(Reason::TooLong);
        }
        let body = json!({"displayName": name}).to_string();
        let request = self.api.write(Verb::Post, "/todo/lists", Some(body), None);
        self.job(key, Stage::MakeList, String::new(), String::new());
        if let Some(job) = self.job.as_mut() {
            job.marker = Some(name.to_owned());
        }
        if self.first() {
            let name = name.to_owned();
            return self.look_first(request, Target::List { name });
        }
        self.go(Stage::MakeList, request);
        Ok(())
    }

    fn rename_list(&mut self, id: String, name: &str) -> Result<(), Reason> {
        if name.trim().is_empty() {
            return Err(Reason::Malformed);
        }
        if name.chars().count() > TITLE_MAX {
            return Err(Reason::TooLong);
        }
        let body = json!({"displayName": name}).to_string();
        let path = format!("/todo/lists/{}", segment(&id));
        let request = self.api.write(Verb::Patch, &path, Some(body), None);
        self.job(id.clone(), Stage::RenameList, id, String::new());
        self.go(Stage::RenameList, request);
        Ok(())
    }

    /// The task an answer holds, as the link a push confirms.
    fn linked(&mut self) -> Option<RemoteRef> {
        let body = self.inbox.take();
        let list = self.job.as_ref()?.list.clone();
        let raw = serde_json::from_slice::<RawTask<'_>>(&body).ok()?;
        task::link_of(&raw, &list)
    }

    /// The copy exists; a move now removes the original.
    fn made(&mut self, link: RemoteRef) {
        let Some(job) = self.job.as_mut() else { return };
        let Some(from) = job.from.clone() else {
            return self.pushed(Some(link));
        };
        let path = Write::task_path(&from, &job.id);
        job.made = Some(link);
        let request = self.api.write(Verb::Delete, &path, None, None);
        self.go(Stage::MoveDelete, request);
    }

    /// A `2xx` to a create (of a task).
    fn created(&mut self) {
        let body = self.inbox.take();
        let (Some(job), Some(list)) =
            (self.job.as_ref(), self.job.as_ref().map(|j| j.list.clone()))
        else {
            return;
        };
        let marker = job.marker.clone().unwrap_or_default();
        let link = serde_json::from_slice::<RawTask<'_>>(&body)
            .ok()
            .and_then(|raw| task::link_of(&raw, &list).map(|l| (l, raw.has_marker(&marker))));
        match link {
            Some((link, true)) => self.made(link),
            Some((link, false)) => {
                let path = format!("{}/linkedResources", Write::task_path(&list, &link.id));
                let request = self.api.write(
                    Verb::Post,
                    &path,
                    Some(task::linked(&marker).to_string()),
                    None,
                );
                if let Some(job) = self.job.as_mut() {
                    job.made = Some(link);
                }
                self.go(Stage::Link, request);
            }
            None => self.unsure(),
        }
    }

    /// The outcome of the create just sent is not known: the look comes before it is sent again.
    fn unsure(&mut self) {
        if let Some(job) = self.job.as_mut() {
            job.unsure = true;
        }
        self.run = Run::Retry(Class::TRY_AGAIN);
    }

    /// `412` on a change: the task is read, and linked if it already says what the device holds.
    fn precondition(&mut self) {
        let Some(job) = self.job.as_ref() else { return };
        let request = self.api.get(&Write::task_path(&job.list, &job.id));
        self.go(Stage::Verify, request);
    }

    /// The task read after a `412`.
    fn verified(&mut self) {
        let body = self.inbox.take();
        let Some(job) = self.job.as_ref() else { return };
        let Ok(raw) = serde_json::from_slice::<RawTask<'_>>(&body) else {
            return self.refuse(Reason::Conflict);
        };
        let ours = job.fields.as_ref().map(|f| task::canon(f, &self.rule));
        let theirs = task::fields(&raw, &job.list)
            .ok()
            .map(|f| task::canon(&f, &self.rule));
        match (ours.zip(theirs), task::link_of(&raw, &job.list)) {
            (Some((a, b)), Some(link)) if a == b => self.pushed(Some(link)),
            _ => self.refuse(Reason::Conflict),
        }
    }

    /// A page of the look.
    fn looked(&mut self) {
        let body = self.inbox.take();
        let Some(mut look) = self.look.take() else {
            return;
        };
        match look.page(&self.api, &body) {
            Ok(Seen::Found(link)) => self.found(link),
            Ok(Seen::Next(request)) => {
                self.look = Some(look);
                self.go(Stage::Look, Ok(request));
            }
            Ok(Seen::Nothing) => self.not_found(),
            Err(()) => self.stop(Class::Problem(Problem::Server)),
        }
    }

    /// The look found what the create made.
    fn found(&mut self, link: RemoteRef) {
        if self.job.as_ref().is_some_and(|j| j.list.is_empty()) {
            self.pushed(Some(link));
        } else {
            self.made(link);
        }
    }

    /// The look found nothing: the create is sent.
    fn not_found(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let stage = if job.list.is_empty() {
            Stage::MakeList
        } else {
            Stage::Create
        };
        match job.resend.take() {
            Some(request) => {
                job.stage = stage;
                self.run = Run::Send(request);
            }
            None => self.refuse(Reason::Rejected),
        }
    }

    /// The request to send after a `Failed` step: the same again, or the look for a create of unknown outcome.
    fn again(&mut self) -> Run {
        let Some(job) = self.job.as_mut() else {
            return self.current.clone().map_or(Run::Over, Run::Send);
        };
        if !std::mem::take(&mut job.unsure) {
            return self.current.clone().map_or(Run::Over, Run::Send);
        }
        job.resend = self.current.clone();
        let target = match (job.list.is_empty(), job.marker.clone()) {
            (true, Some(name)) => Target::List { name },
            (false, Some(marker)) => Target::Task {
                list: job.list.clone(),
                marker,
            },
            _ => return self.current.clone().map_or(Run::Over, Run::Send),
        };
        let look = Look::new(target);
        let Ok(first) = look.first(&self.api) else {
            return Run::Over;
        };
        job.stage = Stage::Look;
        self.look = Some(look);
        Run::Send(first)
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
                    return Step::Send(request);
                }
                Run::Retry(class) => {
                    self.run = self.again();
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
        let Some(stage) = self.stage() else { return };
        if self.inbox.exceeded() {
            return match stage {
                Stage::Look | Stage::Verify => self.stop(Class::Problem(Problem::Server)),
                _ => self.refuse(Reason::TooLong),
            };
        }
        if status == 412 && matches!(stage, Stage::Update | Stage::Delete) {
            return if stage == Stage::Update {
                self.precondition()
            } else {
                self.refuse(Reason::Conflict)
            };
        }
        if stage == Stage::Verify && status == 404 {
            return self.refuse(Reason::Conflict);
        }
        let ctx = Ctx {
            kind: Kind::Microsoft,
            op: stage.op(),
        };
        match self.inbox.class(ctx, &NoHook) {
            Class::Ok => self.accepted(stage),
            Class::TryAgain { retry_after } => {
                let created = matches!(stage, Stage::Create | Stage::MakeList);
                if created && status != 429 {
                    if let Some(job) = self.job.as_mut() {
                        job.unsure = true;
                    }
                }
                self.run = Run::Retry(Class::TryAgain { retry_after });
            }
            class @ Class::Problem(_) => self.stop(class),
            Class::ItemRefused(reason) => self.refuse(reason),
        }
    }

    fn failed(&mut self, failure: Failure) {
        let Some(job) = self.job.as_mut() else { return };
        if matches!(job.stage, Stage::Create | Stage::MakeList) {
            job.unsure = true;
        }
        let op = job.stage.op();
        match failure.class(op) {
            class @ Class::TryAgain { .. } => self.run = Run::Retry(class),
            class => self.stop(class),
        }
    }
}

impl Write {
    /// A `2xx` to the stage's request.
    fn accepted(&mut self, stage: Stage) {
        match stage {
            Stage::Create => self.created(),
            Stage::Link => {
                let made = self.job.as_mut().and_then(|j| j.made.take());
                self.inbox.take();
                match made {
                    Some(link) => self.made(link),
                    None => self.refuse(Reason::Malformed),
                }
            }
            Stage::Update => match self.linked() {
                Some(link) => self.pushed(Some(link)),
                // the change went through but its answer cannot be read: sent again, it is the same change
                None => self.run = Run::Retry(Class::TRY_AGAIN),
            },
            Stage::Verify => self.verified(),
            Stage::Delete => self.pushed(None),
            Stage::MoveDelete => {
                let made = self.job.as_mut().and_then(|j| j.made.take());
                self.pushed(made);
            }
            Stage::Look => self.looked(),
            Stage::MakeList => self.listed(),
            Stage::RenameList => {
                let id = self
                    .job
                    .as_ref()
                    .map(|j| j.list.clone())
                    .unwrap_or_default();
                self.pushed(Some(RemoteRef::new(&id, "1")));
            }
        }
    }

    /// A `2xx` to a list's create.
    fn listed(&mut self) {
        let body = self.inbox.take();
        match serde_json::from_slice::<RawName<'_>>(&body) {
            Ok(raw) if !raw.id.as_str().is_empty() => {
                self.pushed(Some(RemoteRef::new(raw.id.as_str(), "1")));
            }
            _ => self.unsure(),
        }
    }
}
