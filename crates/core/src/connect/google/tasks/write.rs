// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Task writes as a [`Conversation`]: the device's pushes ([`Put`]s) as requests to Google and its answers as [`Pushed`] and
//! [`Refusal`] steps.
//!
//! * **A create** is `POST lists/{list}/tasks`. Google takes no id of ours, so the answer's `id` and `etag` are the link, and an
//!   answer that does not come leaves nothing to tell the task by: the create is **not sent again** in this conversation
//!   (only after a limit, which certainly changed nothing) and ends it, and the device finds the task by its list and title in
//!   the next read (the pending row, written before the request).
//! * **An update** is `PATCH lists/{list}/tasks/{task}` with our fields only and `If-Match` the `etag` the device linked. A
//!   `412` reads the task: linked at its `etag` when it already says what the device holds, else a conflict.
//! * **A move** (the task's list is not the one its link names) is a create in the new list and a delete in the old one, the
//!   id changes: the link is confirmed as soon as the create is answered, the delete follows without a precondition (the
//!   device moved it) and a delete that fails leaves the old copy where it was, for the next read to bring in.
//! * **A delete** is `DELETE` with `If-Match`; a `404` or `410` (already deleted) is done, a `412` a conflict.
//! * **A list** is made by `POST users/@me/lists` (no id of ours either, so it is not sent again after an unanswered try) and
//!   renamed by `PATCH` of its title.
//!
//! Every request is `Auth::Bearer` to the API host and asks only for the `id` and `etag` back (a read for the task's fields).
//! `Debug` prints sizes only.

use std::collections::VecDeque;
use std::fmt;

use serde::Deserialize;
use serde_json::json;

use super::super::wire::{escape, Api, Inbox, Special, Text, TASKS};
use super::task::{self, RawTask, FIELDS};
use crate::connect::conv::{
    Answer, Class, Conversation, Ctx, Failure, Flow, Head, Op, Pushed, Refusal, RemoteFields,
    RemoteRef, Request, RequestError, Step, Verb,
};
use crate::connect::phase::{Put, Puts};
use crate::connect::{Kind, Problem, Reason};

/// What an `insert` and a `PATCH` send back.
const ANSWER: &str = "fields=id,etag";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    Update,
    /// The task read after a `412`.
    Verify,
    Delete,
    /// The delete of the old copy of a moved task.
    Leave,
    MakeList,
    RenameList,
}

/// The change in flight.
struct Job {
    /// What the `Pushed` or `Refusal` names it by.
    key: String,
    /// The list the task is in (the new one for a create or a move).
    list: String,
    /// The task's id, for a change of an existing task.
    id: String,
    fields: Option<RemoteFields>,
    /// A move: the old list and the old task, deleted after the create.
    from: Option<(String, String)>,
    stage: Stage,
}

enum Run {
    Send(Request),
    Waiting,
    /// The last request may clear by itself: reported once as `Failed`, then sent again.
    Retry(Class),
    Over,
}

/// A list as Google answers an `insert` or a `PATCH` of one.
#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow, default)]
    id: Text<'a>,
    #[serde(borrow, default)]
    etag: Option<Text<'a>>,
}

/// The writes of one push to the Tasks API.
pub struct Write {
    api: Api,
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
        write!(f, "TasksWrite({} of {} puts)", self.next, self.puts.len())
    }
}

/// Whether the task is not in the list the device now names for it.
fn moves(held: Option<&str>, fields: &RemoteFields) -> bool {
    matches!((held, fields.list.as_deref()), (Some(from), Some(to)) if from != to)
}

fn task_path(list: &str, id: Option<&str>, query: &str) -> String {
    let tail = id.map_or_else(String::new, |id| format!("/{}", escape(id)));
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    format!("{TASKS}/lists/{}/tasks{tail}{query}", escape(list))
}

impl Write {
    pub fn new(api: Api, puts: Puts) -> Write {
        Write {
            api,
            puts,
            next: 0,
            job: None,
            out: VecDeque::new(),
            run: Run::Waiting,
            current: None,
            op: Op::Update,
            inbox: Inbox::new(),
            hook: Special::default(),
        }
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
                id, href, fields, ..
            } if moves(href.as_deref(), &fields) => self.relist(id, href, fields),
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
            Put::MakeList { key, name } => self.make(key, &name),
            Put::RenameList { id, name } => self.rename(id, &name),
        };
        if let Err(reason) = started {
            self.job = None;
            self.out
                .push_back(Step::Refused(Refusal { id: key, reason }));
        }
        true
    }

    fn begin_job(&mut self, key: &str, list: &str, id: &str, fields: Option<RemoteFields>) {
        self.job = Some(Job {
            key: key.to_owned(),
            list: list.to_owned(),
            id: id.to_owned(),
            fields,
            from: None,
            stage: Stage::Create,
        });
    }

    fn create(&mut self, key: String, fields: RemoteFields) -> Result<(), Reason> {
        let list = fields.list.clone().ok_or(Reason::Rejected)?;
        let body = task::body(&fields, true)?;
        let request = self.api.write(
            Verb::Post,
            &task_path(&list, None, ANSWER),
            Some(body),
            None,
        );
        self.begin_job(&key, &list, "", Some(fields));
        self.go(Stage::Create, Op::Create, request);
        Ok(())
    }

    /// A task into another list: created there, then deleted from the old one.
    fn relist(
        &mut self,
        id: String,
        from: Option<String>,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let (Some(list), Some(from)) = (fields.list.clone(), from) else {
            return Err(Reason::Malformed);
        };
        let body = task::body(&fields, true)?;
        let request = self.api.write(
            Verb::Post,
            &task_path(&list, None, ANSWER),
            Some(body),
            None,
        );
        self.begin_job(&id, &list, &id, Some(fields));
        if let Some(job) = self.job.as_mut() {
            job.from = Some((from, id));
        }
        self.go(Stage::Create, Op::Create, request);
        Ok(())
    }

    fn update(
        &mut self,
        id: String,
        version: Option<String>,
        href: Option<String>,
        fields: RemoteFields,
    ) -> Result<(), Reason> {
        let list = href
            .or_else(|| fields.list.clone())
            .ok_or(Reason::Malformed)?;
        let body = task::body(&fields, false)?;
        let request = self.api.write(
            Verb::Patch,
            &task_path(&list, Some(&id), ANSWER),
            Some(body),
            version.as_deref(),
        );
        self.begin_job(&id, &list, &id, Some(fields));
        self.go(Stage::Update, Op::Update, request);
        Ok(())
    }

    fn remove(
        &mut self,
        id: String,
        version: Option<String>,
        href: Option<String>,
    ) -> Result<(), Reason> {
        let list = href.ok_or(Reason::Malformed)?;
        let request = self.api.write(
            Verb::Delete,
            &task_path(&list, Some(&id), ""),
            None,
            version.as_deref(),
        );
        self.begin_job(&id, &list, &id, None);
        self.go(Stage::Delete, Op::Delete, request);
        Ok(())
    }

    fn make(&mut self, key: String, name: &str) -> Result<(), Reason> {
        let body = json!({ "title": name }).to_string();
        let path = format!("{TASKS}/users/@me/lists?{ANSWER}");
        let request = self.api.write(Verb::Post, &path, Some(body), None);
        self.begin_job(&key, "", "", None);
        self.go(Stage::MakeList, Op::Create, request);
        Ok(())
    }

    fn rename(&mut self, id: String, name: &str) -> Result<(), Reason> {
        let body = json!({ "title": name }).to_string();
        let path = format!("{TASKS}/users/@me/lists/{}?{ANSWER}", escape(&id));
        let request = self.api.write(Verb::Patch, &path, Some(body), None);
        self.begin_job(&id, "", &id, None);
        self.go(Stage::RenameList, Op::Update, request);
        Ok(())
    }

    /// The task an answer holds, as the link a push confirms.
    fn linked(&mut self) -> Option<RemoteRef> {
        let body = self.inbox.take();
        let list = self.job.as_ref()?.list.clone();
        let raw = serde_json::from_slice::<RawTask<'_>>(&body).ok()?;
        task::link_of(&raw, &list)
    }

    fn linked_list(&mut self) -> Option<RemoteRef> {
        let body = self.inbox.take();
        let raw = serde_json::from_slice::<RawList<'_>>(&body).ok()?;
        let link = RemoteRef::new(raw.id.as_str(), raw.etag.as_ref()?.as_str());
        link.check().ok().map(|()| link)
    }

    /// A `2xx` to the stage's request.
    fn proceed(&mut self, stage: Stage) {
        match stage {
            Stage::Delete => self.pushed(None),
            Stage::Leave => self.leave_stray(),
            Stage::Create | Stage::Update | Stage::Verify => match self.linked() {
                Some(link) if stage == Stage::Create => self.created(link),
                Some(link) => self.pushed(Some(link)),
                None => self.unreadable(stage),
            },
            Stage::MakeList | Stage::RenameList => match self.linked_list() {
                Some(link) => self.pushed(Some(link)),
                None => self.unreadable(stage),
            },
        }
    }

    /// The change went through but its answer cannot be read. A create is not sent again (it would be made twice): it ends
    /// the push and the next read finds the task; anything else is sent again, which only repeats the same change.
    fn unreadable(&mut self, stage: Stage) {
        if matches!(stage, Stage::Create | Stage::MakeList) {
            self.stop(Class::TRY_AGAIN);
        } else {
            self.run = Run::Retry(Class::TRY_AGAIN);
        }
    }

    /// The create is answered: its link is confirmed; a move goes on to delete the old copy.
    fn created(&mut self, link: RemoteRef) {
        let Some(job) = self.job.as_mut() else { return };
        let from = job.from.take();
        self.out.push_back(Step::Pushed(Pushed {
            key: job.key.clone(),
            remote: Some(link),
            occ: None,
        }));
        let Some((list, id)) = from else {
            self.job = None;
            self.run = Run::Waiting;
            return;
        };
        let request = self
            .api
            .write(Verb::Delete, &task_path(&list, Some(&id), ""), None, None);
        self.go(Stage::Leave, Op::Delete, request);
    }

    /// `412` on an update: the task is read, and linked if it already says what the device holds.
    fn look(&mut self) {
        let Some((list, id)) = self.job.as_ref().map(|j| (j.list.clone(), j.id.clone())) else {
            return;
        };
        let request = self
            .api
            .get(&task_path(&list, Some(&id), &format!("fields={FIELDS}")));
        self.go(Stage::Verify, Op::Read, request);
    }

    /// The task read after a `412`.
    fn verified(&mut self) {
        let body = self.inbox.take();
        let Some(job) = self.job.as_ref() else { return };
        let Ok(raw) = serde_json::from_slice::<RawTask<'_>>(&body) else {
            return self.refuse(Reason::Conflict);
        };
        let theirs = task::fields(&raw, &job.list).ok();
        let equal = match (&job.fields, &theirs) {
            (Some(ours), Some(theirs)) => !task::deleted(&raw) && task::same(ours, theirs),
            _ => false,
        };
        match task::link_of(&raw, &job.list) {
            Some(link) if equal => self.pushed(Some(link)),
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
            (Stage::Update, 412) => return self.look(),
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
            class @ Class::TryAgain { .. } => self.again(stage, status, class),
            class @ Class::Problem(_) => self.stop(class),
            Class::ItemRefused(_) if stage == Stage::Leave => self.leave_stray(),
            Class::ItemRefused(reason) => self.refuse(reason),
        }
    }

    fn failed(&mut self, failure: Failure) {
        let Some(stage) = self.job.as_ref().map(|j| j.stage) else {
            return;
        };
        match failure.class(self.op) {
            class @ Class::TryAgain { .. } => self.again(stage, 0, class),
            class => self.stop(class),
        }
    }
}

impl Write {
    /// A request that may clear by itself. A create that Google may have made is not made again; a limit certainly changed
    /// nothing, so it is sent again, as is everything that is not a create.
    fn again(&mut self, stage: Stage, status: u16, class: Class) {
        let creates = matches!(stage, Stage::Create | Stage::MakeList);
        if creates && !matches!(status, 403 | 429) {
            return self.stop(class);
        }
        self.run = Run::Retry(class);
    }

    /// The old copy of a moved task could not be deleted: the move stands, the copy is left for the next read.
    fn leave_stray(&mut self) {
        self.job = None;
        self.run = Run::Waiting;
    }
}
