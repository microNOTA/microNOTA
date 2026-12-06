// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The [`Agenda`]: the master copy in RAM, its tables, arena and pools, and the rules that keep it
//! consistent. A project has aliases
//! and, one level deep, a parent: archiving a parent archives its sub-projects, deleting it lifts them.
//!
//! Every table is a `Vec` sorted by id, so lookups are a binary search and a stored item costs no
//! allocation of its own. An insertion beyond `P_CAPACITY` is refused with [`Error::Full`]; nothing
//! old is ever dropped to make room.

use std::fmt;
use std::mem::size_of;

use super::{
    ChangeId, ChangeRecord, Event, EventId, Fields, ItemRef, Kept, KeptItem, Leg, MemoRecord, Part,
    Project, ProjectId, Question, QuestionId, Reminder, SeriesId, Sym, Tag, TagId, Task, TaskId,
};
use crate::agenda::arena::{Arena, Id, List, Pool, TextRef, TooLong};
use crate::connect::{Gone, Pending as CreatePending};
use crate::normalise;
use crate::params::{P_ALIASES_MAX, P_CAPACITY, P_EDIT_CANDIDATES};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// The kinds `P_CAPACITY` limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Memo,
    Task,
    Event,
    Project,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// `P_CAPACITY` is reached for this kind: refuse, never drop old items.
    Full(Kind),
    /// The id, the recording or the name is taken.
    Exists,
    Missing,
    /// A text or a list does not fit a reference.
    TooLong,
    /// `Inbox` cannot be deleted, renamed or archived.
    Inbox,
    /// The name or alias is that project's already: the page names it.
    Held(ProjectId),
    /// An alias with no letters in it.
    Empty,
    /// A project cannot go under that one: `Inbox`, itself, a sub-project, or it has sub-projects.
    Parent,
}

impl From<TooLong> for Error {
    fn from(_: TooLong) -> Error {
        Error::TooLong
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Full(kind) => write!(f, "the agenda is full ({kind:?})"),
            Error::Exists => f.write_str("already exists"),
            Error::Missing => f.write_str("not found"),
            Error::TooLong => f.write_str("too long to store"),
            Error::Inbox => f.write_str("Inbox cannot be changed that way"),
            Error::Held(_) => f.write_str("the name belongs to another project"),
            Error::Empty => f.write_str("the alias is empty"),
            Error::Parent => f.write_str("a project can go one level deep under another"),
        }
    }
}

impl std::error::Error for Error {}

/// The next id of each kind. Persisted with the snapshot so an id is never reused, even after the
/// item that had it is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextIds {
    pub task: u32,
    pub event: u32,
    pub project: u32,
    pub tag: u32,
    pub question: u32,
    pub change: u32,
    pub series: u32,
}

impl Default for NextIds {
    fn default() -> Self {
        NextIds {
            task: 1,
            event: 1,
            project: 1,
            tag: 1,
            question: 1,
            change: 1,
            series: 1,
        }
    }
}

/// How many more of each kind `P_CAPACITY` allows (what `CheckCtx` needs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots {
    pub memos: usize,
    pub tasks: usize,
    pub events: usize,
    pub projects: usize,
    pub tags: usize,
}

/// What the agenda holds in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footprint {
    /// Separate heap blocks (arena, pools, tables, name tables); a handful, never one per item.
    pub blocks: usize,
    /// Bytes in use.
    pub used: usize,
    /// Bytes reserved from the allocator.
    pub reserved: usize,
}

pub(super) trait Keyed {
    type Key: Ord + Copy;
    fn key(&self) -> Self::Key;
}

macro_rules! keyed {
    ($($row:ty => $key:ty: $field:ident),+ $(,)?) => {$(
        impl Keyed for $row {
            type Key = $key;
            fn key(&self) -> $key {
                self.$field
            }
        }
    )+};
}

keyed! {
    Task => TaskId: id,
    Event => EventId: id,
    Project => ProjectId: id,
    Tag => TagId: id,
    Question => QuestionId: id,
    ChangeRecord => ChangeId: id,
    MemoRecord => RecordingId: memo,
}

impl Keyed for Kept {
    type Key = (ChangeId, u8);
    fn key(&self) -> (ChangeId, u8) {
        (self.change, self.index)
    }
}

impl Keyed for Part {
    type Key = (ChangeId, u8);
    fn key(&self) -> (ChangeId, u8) {
        (self.change, self.index)
    }
}

/// Rows sorted by key.
#[derive(Debug)]
pub(super) struct Table<T> {
    pub(super) rows: Vec<T>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Table { rows: Vec::new() }
    }
}

impl<T: Keyed> Table<T> {
    fn find(&self, key: T::Key) -> Result<usize, usize> {
        self.rows.binary_search_by(|row| row.key().cmp(&key))
    }

    fn get(&self, key: T::Key) -> Option<&T> {
        self.find(key).ok().and_then(|at| self.rows.get(at))
    }

    fn get_mut(&mut self, key: T::Key) -> Option<&mut T> {
        let at = self.find(key).ok()?;
        self.rows.get_mut(at)
    }

    fn insert(&mut self, row: T) -> Result<(), Error> {
        match self.find(row.key()) {
            Ok(_) => Err(Error::Exists),
            Err(at) => {
                self.rows.insert(at, row);
                Ok(())
            }
        }
    }

    fn remove(&mut self, key: T::Key) -> Option<T> {
        let at = self.find(key).ok()?;
        Some(self.rows.remove(at))
    }
}

/// The agenda: tasks, events, projects, tags, memo results, questions and change records.
#[derive(Debug)]
pub struct Agenda {
    pub(super) text: Arena,
    pub(super) zones: Vec<TextRef>,
    pub(super) models: Vec<TextRef>,
    pub(super) ids: Pool<u32>,
    pub(super) texts: Pool<TextRef>,
    pub(super) items: Pool<ItemRef>,
    pub(super) reminders: Pool<Reminder>,
    pub(super) tasks: Table<Task>,
    pub(super) events: Table<Event>,
    pub(super) projects: Table<Project>,
    pub(super) tags: Table<Tag>,
    pub(super) memos: Table<MemoRecord>,
    pub(super) questions: Table<Question>,
    pub(super) changes: Table<ChangeRecord>,
    pub(super) kept: Table<Kept>,
    pub(super) parts: Table<Part>,
    /// Deletes of linked items the other side has not confirmed.
    pub(super) gone: Vec<Gone>,
    /// Creates recorded before their request.
    pub(super) pending: Vec<CreatePending>,
    next: NextIds,
}

impl Default for Agenda {
    fn default() -> Self {
        Agenda::new()
    }
}

macro_rules! read_api {
    ($($get:ident, $get_mut:ident, $iter:ident: $field:ident => $row:ty, $key:ty;)+) => {$(
        pub fn $get(&self, key: $key) -> Option<&$row> {
            self.$field.get(key)
        }

        pub fn $get_mut(&mut self, key: $key) -> Option<&mut $row> {
            self.$field.get_mut(key)
        }

        /// In key order.
        pub fn $iter(&self) -> impl ExactSizeIterator<Item = &$row> + '_ {
            self.$field.rows.iter()
        }
    )+};
}

macro_rules! remove_api {
    ($($remove:ident: $field:ident => $row:ty, $key:ty;)+) => {$(
        /// The removed row. Nothing that pointed at it is touched: readers skip what is gone.
        pub fn $remove(&mut self, key: $key) -> Option<$row> {
            self.$field.remove(key)
        }
    )+};
}

impl Agenda {
    /// An agenda with `Inbox` and nothing else.
    pub fn new() -> Agenda {
        let mut agenda = Agenda {
            text: Arena::new(),
            zones: Vec::new(),
            models: Vec::new(),
            ids: Pool::new(),
            texts: Pool::new(),
            items: Pool::new(),
            reminders: Pool::new(),
            tasks: Table::default(),
            events: Table::default(),
            projects: Table::default(),
            tags: Table::default(),
            memos: Table::default(),
            questions: Table::default(),
            changes: Table::default(),
            kept: Table::default(),
            parts: Table::default(),
            gone: Vec::new(),
            pending: Vec::new(),
            next: NextIds::default(),
        };
        // Two short pushes into an empty arena cannot fail.
        let title = agenda.text.push("Inbox").unwrap_or_default();
        let key = agenda.text.push("inbox").unwrap_or_default();
        agenda.projects.rows.push(Project {
            id: ProjectId::INBOX,
            title,
            key,
            description: TextRef::EMPTY,
            aliases: List::EMPTY,
            archived: false,
            order: 0,
            changed: UnixSecs::new(0),
            parent: None,
            link: None,
        });
        agenda.next.project = ProjectId::INBOX.get() + 1;
        agenda
    }

    // --- text, names and lists -------------------------------------------------------------

    /// The text, or `""` for a reference that is not from this agenda.
    pub fn text(&self, r: TextRef) -> &str {
        self.text.get(r)
    }

    pub fn add_text(&mut self, s: &str) -> Result<TextRef, Error> {
        Ok(self.text.push(s)?)
    }

    /// A zone name (`Europe/Berlin`) kept once for every date that uses it.
    pub fn intern_zone(&mut self, name: &str) -> Result<Sym, Error> {
        intern(&mut self.zones, &mut self.text, name)
    }

    pub fn zone(&self, zone: Sym) -> &str {
        name_of(&self.zones, &self.text, zone)
    }

    /// A model id, kept once for every result that names it.
    pub fn intern_model(&mut self, id: &str) -> Result<Sym, Error> {
        intern(&mut self.models, &mut self.text, id)
    }

    pub fn model(&self, model: Sym) -> &str {
        name_of(&self.models, &self.text, model)
    }

    pub fn add_ids<T: Id>(&mut self, ids: &[T]) -> Result<List<T>, Error> {
        let span = self.ids.push_iter(ids.iter().map(|id| id.raw()))?;
        Ok(List::new(span))
    }

    /// The ids of a list; one that has since been deleted is still listed (check with `get`).
    pub fn ids<T: Id>(&self, list: List<T>) -> impl ExactSizeIterator<Item = T> + '_ {
        self.ids.get(list.span).iter().map(|raw| T::from_raw(*raw))
    }

    pub fn add_texts(&mut self, texts: &[&str]) -> Result<List<TextRef>, Error> {
        let refs = texts
            .iter()
            .map(|s| self.text.push(s))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(List::new(self.texts.push_list(&refs)?))
    }

    pub fn texts(&self, list: List<TextRef>) -> impl ExactSizeIterator<Item = &str> + '_ {
        self.texts.get(list.span).iter().map(|r| self.text.get(*r))
    }

    pub fn add_items(&mut self, items: &[ItemRef]) -> Result<List<ItemRef>, Error> {
        Ok(List::new(self.items.push_list(items)?))
    }

    pub fn items(&self, list: List<ItemRef>) -> &[ItemRef] {
        self.items.get(list.span)
    }

    /// A reminder list belongs to one item: its states change in place, so a series pushes one
    /// list per instance.
    pub fn add_reminders(&mut self, reminders: &[Reminder]) -> Result<List<Reminder>, Error> {
        Ok(List::new(self.reminders.push_list(reminders)?))
    }

    pub fn reminders(&self, list: List<Reminder>) -> &[Reminder] {
        self.reminders.get(list.span)
    }

    pub fn reminders_mut(&mut self, list: List<Reminder>) -> &mut [Reminder] {
        self.reminders.get_mut(list.span)
    }

    // --- ids and capacity ------------------------------------------------------------------

    pub fn next_ids(&self) -> NextIds {
        self.next
    }

    /// Restores the counters of a snapshot; a counter never goes down, so no id is reused.
    pub fn set_next_ids(&mut self, next: NextIds) {
        let n = &mut self.next;
        n.task = n.task.max(next.task);
        n.event = n.event.max(next.event);
        n.project = n.project.max(next.project);
        n.tag = n.tag.max(next.tag);
        n.question = n.question.max(next.question);
        n.change = n.change.max(next.change);
        n.series = n.series.max(next.series);
    }

    /// A new series id.
    pub fn new_series_id(&mut self) -> Result<SeriesId, Error> {
        let id = take_id(&mut self.next.series, None)?;
        Ok(SeriesId::from_raw(id))
    }

    /// What `P_CAPACITY` still allows. `Inbox` is not counted: the limit is for the user's own.
    pub fn slots(&self) -> Slots {
        let left = |kind| limit(kind).saturating_sub(self.used(kind));
        Slots {
            memos: left(Kind::Memo),
            tasks: left(Kind::Task),
            events: left(Kind::Event),
            projects: left(Kind::Project),
            tags: left(Kind::Tag),
        }
    }

    fn used(&self, kind: Kind) -> usize {
        match kind {
            Kind::Memo => self.memos.rows.len(),
            Kind::Task => self.tasks.rows.len(),
            Kind::Event => self.events.rows.len(),
            Kind::Project => self.projects.rows.len().saturating_sub(1),
            Kind::Tag => self.tags.rows.len(),
        }
    }

    fn room(&self, kind: Kind) -> Result<(), Error> {
        if self.used(kind) >= limit(kind) {
            Err(Error::Full(kind))
        } else {
            Ok(())
        }
    }

    // --- tasks, events, memos, questions, changes ------------------------------------------

    read_api! {
        task, task_mut, tasks: tasks => Task, TaskId;
        event, event_mut, events: events => Event, EventId;
        project, project_mut, projects: projects => Project, ProjectId;
        tag, tag_mut, tags: tags => Tag, TagId;
        memo, memo_mut, memos: memos => MemoRecord, RecordingId;
        question, question_mut, questions: questions => Question, QuestionId;
        change, change_mut, changes: changes => ChangeRecord, ChangeId;
    }

    remove_api! {
        remove_task: tasks => Task, TaskId;
        remove_event: events => Event, EventId;
        remove_memo: memos => MemoRecord, RecordingId;
        remove_question: questions => Question, QuestionId;
    }

    /// Every task, for edits that touch many (a project merge, a memo's deletion).
    pub fn tasks_mut(&mut self) -> impl Iterator<Item = &mut Task> + '_ {
        self.tasks.rows.iter_mut()
    }

    pub fn events_mut(&mut self) -> impl Iterator<Item = &mut Event> + '_ {
        self.events.rows.iter_mut()
    }

    /// Adds a task: `make` gets its new id and builds it from texts and lists already pushed.
    pub fn add_task(&mut self, make: impl FnOnce(TaskId) -> Task) -> Result<TaskId, Error> {
        self.room(Kind::Task)?;
        let id = TaskId::from_raw(take_id(&mut self.next.task, Some(Kind::Task))?);
        self.tasks.insert(Task { id, ..make(id) })?;
        Ok(id)
    }

    /// Adds a task with the id it had (loading a snapshot or replaying the journal).
    pub fn restore_task(&mut self, task: Task) -> Result<(), Error> {
        self.room(Kind::Task)?;
        self.tasks.insert(task)?;
        keep_above(&mut self.next.task, task.id.get());
        Ok(())
    }

    pub fn add_event(&mut self, make: impl FnOnce(EventId) -> Event) -> Result<EventId, Error> {
        self.room(Kind::Event)?;
        let id = EventId::from_raw(take_id(&mut self.next.event, Some(Kind::Event))?);
        self.events.insert(Event { id, ..make(id) })?;
        Ok(id)
    }

    pub fn restore_event(&mut self, event: Event) -> Result<(), Error> {
        self.room(Kind::Event)?;
        self.events.insert(event)?;
        keep_above(&mut self.next.event, event.id.get());
        Ok(())
    }

    /// Adds a memo's result; one result per recording.
    pub fn add_memo(&mut self, record: MemoRecord) -> Result<(), Error> {
        self.room(Kind::Memo)?;
        self.memos.insert(record)
    }

    pub fn add_question(
        &mut self,
        make: impl FnOnce(QuestionId) -> Question,
    ) -> Result<QuestionId, Error> {
        let id = QuestionId::from_raw(take_id(&mut self.next.question, None)?);
        self.questions.insert(Question { id, ..make(id) })?;
        Ok(id)
    }

    pub fn restore_question(&mut self, question: Question) -> Result<(), Error> {
        self.questions.insert(question)?;
        keep_above(&mut self.next.question, question.id.get());
        Ok(())
    }

    pub fn add_change(
        &mut self,
        make: impl FnOnce(ChangeId) -> ChangeRecord,
    ) -> Result<ChangeId, Error> {
        let id = ChangeId::from_raw(take_id(&mut self.next.change, None)?);
        self.changes.insert(ChangeRecord { id, ..make(id) })?;
        Ok(id)
    }

    /// Adds a change record with the id it had. A delete's record comes with the item it took out.
    pub fn restore_change(
        &mut self,
        change: ChangeRecord,
        kept: Option<KeptItem>,
    ) -> Result<(), Error> {
        if (change.before == Fields::Whole) != kept.is_some() {
            return Err(Error::Missing);
        }
        self.changes.insert(change)?;
        if let Some(item) = kept {
            self.kept.insert(Kept {
                change: change.id,
                index: 0,
                item,
            })?;
        }
        keep_above(&mut self.next.change, change.id.get());
        Ok(())
    }

    /// Adds a further item of a change restored with [`Agenda::restore_change`]; a delete's part
    /// comes with the item it took out.
    pub fn restore_part(&mut self, part: Part, kept: Option<KeptItem>) -> Result<(), Error> {
        if (part.before == Fields::Whole) != kept.is_some()
            || part.index == 0
            || usize::from(part.index) >= LEGS_MAX
            || self.changes.get(part.change).is_none()
        {
            return Err(Error::Missing);
        }
        self.parts.insert(part)?;
        if let Some(item) = kept {
            self.kept.insert(Kept {
                change: part.change,
                index: part.index,
                item,
            })?;
        }
        Ok(())
    }

    /// The item a delete took out, under the id of its change record (the record's own item).
    pub fn kept(&self, change: ChangeId) -> Option<&Kept> {
        self.kept.get((change, 0))
    }

    /// The item the delete took out as leg `index` of its change (0: the record's own).
    pub fn kept_leg(&self, change: ChangeId, index: u8) -> Option<&Kept> {
        self.kept.get((change, index))
    }

    /// The further items of a change, by index.
    pub fn parts(&self, change: ChangeId) -> &[Part] {
        let rows = &self.parts.rows;
        let from = rows.partition_point(|p| p.change < change);
        let to = rows.partition_point(|p| p.change <= change);
        &rows[from..to]
    }

    /// Every item of a change, its own first: what an undo, a check and the wire go through.
    pub fn legs<'a>(&'a self, change: &ChangeRecord) -> impl Iterator<Item = Leg> + 'a {
        let own = Leg {
            index: 0,
            item: change.item,
            before: change.before,
            after: change.after,
            stamp: change.stamp,
        };
        std::iter::once(own).chain(self.parts(change.id).iter().map(|p| Leg {
            index: p.index,
            item: p.item,
            before: p.before,
            after: p.after,
            stamp: p.stamp,
        }))
    }

    /// The items deletes took out, for an edit that touches every item (a memo's deletion).
    pub fn kept_items_mut(&mut self) -> impl Iterator<Item = &mut KeptItem> + '_ {
        self.kept.rows.iter_mut().map(|k| &mut k.item)
    }

    /// Stores the item of a delete whose record was just added with [`Agenda::add_change`], as leg
    /// `index` of it.
    pub fn keep(&mut self, change: ChangeId, index: u8, item: KeptItem) -> Result<(), Error> {
        self.kept.insert(Kept {
            change,
            index,
            item,
        })
    }

    /// Adds a further item to a change just added with [`Agenda::add_change`].
    pub fn add_part(&mut self, part: Part) -> Result<(), Error> {
        if part.index == 0 || usize::from(part.index) >= LEGS_MAX {
            return Err(Error::TooLong);
        }
        self.parts.insert(part)
    }

    /// Removes a change record, its further items and the items it kept.
    pub fn remove_change(&mut self, key: ChangeId) -> Option<ChangeRecord> {
        self.kept.rows.retain(|k| k.change != key);
        self.parts.rows.retain(|p| p.change != key);
        self.changes.remove(key)
    }

    // --- projects --------------------------------------------------------------------------

    /// The project a spoken or typed name means: `key` is
    /// `normalise::key` of it, matched against every project's name and then every alias.
    pub fn project_by_key(&self, key: &str) -> Option<ProjectId> {
        let by_name = self
            .projects
            .rows
            .iter()
            .find(|p| self.text.get(p.key) == key);
        by_name
            .or_else(|| {
                self.projects.rows.iter().find(|p| {
                    self.texts(p.aliases)
                        .any(|alias| normalise::key(alias) == key)
                })
            })
            .map(|p| p.id)
    }

    /// The project's aliases, in the order they were set.
    pub fn aliases(&self, id: ProjectId) -> impl Iterator<Item = &str> + '_ {
        self.projects
            .get(id)
            .into_iter()
            .flat_map(|p| self.texts(p.aliases))
    }

    /// Sets the project's aliases: at most `P_ALIASES_MAX`, none empty, none the project's own name
    /// or repeated, none another project's name or alias ([`Error::Held`] names that project).
    /// The stamp is the caller's.
    pub fn set_aliases(&mut self, id: ProjectId, aliases: &[&str]) -> Result<(), Error> {
        if aliases.len() > P_ALIASES_MAX {
            return Err(Error::TooLong);
        }
        let own = self.projects.get(id).ok_or(Error::Missing)?;
        let mut taken = vec![self.text.get(own.key).to_owned()];
        for alias in aliases {
            let key = normalise::key(alias);
            if key.is_empty() {
                return Err(Error::Empty);
            }
            let holder = match self.project_by_key(&key) {
                Some(other) if other != id => Some(other),
                _ if taken.contains(&key) => Some(id),
                _ => None,
            };
            if let Some(holder) = holder {
                return Err(Error::Held(holder));
            }
            taken.push(key);
        }
        let list = self.add_texts(aliases)?;
        self.projects.get_mut(id).ok_or(Error::Missing)?.aliases = list;
        Ok(())
    }

    pub fn project_by_name(&self, name: &str) -> Option<ProjectId> {
        self.project_by_key(&normalise::key(name))
    }

    /// A new project. A name that is an existing project's apart from case, spaces and accents is
    /// [`Error::Exists`]: look it up first.
    pub fn add_project(
        &mut self,
        title: &str,
        description: &str,
        now: UnixSecs,
    ) -> Result<ProjectId, Error> {
        self.room(Kind::Project)?;
        let key = normalise::key(title);
        if let Some(holder) = self.project_by_key(&key) {
            return Err(Error::Held(holder));
        }
        let order = self
            .projects
            .rows
            .iter()
            .map(|p| p.order)
            .max()
            .unwrap_or(0);
        let id = ProjectId::from_raw(take_id(&mut self.next.project, Some(Kind::Project))?);
        let project = self.project_row(id, title, description, order.saturating_add(1), now)?;
        self.projects.insert(project)?;
        Ok(project.id)
    }

    /// A project as a snapshot or the journal has it. `Inbox` is already there: its description,
    /// order and stamp are taken, its title and flag stay.
    pub fn restore_project(
        &mut self,
        id: ProjectId,
        title: &str,
        description: &str,
        archived: bool,
        order: u32,
        changed: UnixSecs,
    ) -> Result<(), Error> {
        if id == ProjectId::INBOX {
            let description = self.text.push(description)?;
            if let Some(inbox) = self.projects.get_mut(id) {
                inbox.description = description;
                inbox.order = order;
                inbox.changed = changed;
            }
            return Ok(());
        }
        self.room(Kind::Project)?;
        let key = normalise::key(title);
        if let Some(holder) = self.project_by_key(&key) {
            return Err(Error::Held(holder));
        }
        let project = Project {
            archived,
            ..self.project_row(id, title, description, order, changed)?
        };
        self.projects.insert(project)?;
        keep_above(&mut self.next.project, id.get());
        Ok(())
    }

    fn project_row(
        &mut self,
        id: ProjectId,
        title: &str,
        description: &str,
        order: u32,
        changed: UnixSecs,
    ) -> Result<Project, Error> {
        Ok(Project {
            id,
            title: self.text.push(title)?,
            key: self.text.push(&normalise::key(title))?,
            description: self.text.push(description)?,
            aliases: List::EMPTY,
            archived: false,
            order,
            changed,
            parent: None,
            link: None,
        })
    }

    pub fn rename_project(
        &mut self,
        id: ProjectId,
        title: &str,
        now: UnixSecs,
    ) -> Result<(), Error> {
        if id == ProjectId::INBOX {
            return Err(Error::Inbox);
        }
        let key = normalise::key(title);
        if let Some(holder) = self.project_by_key(&key).filter(|other| *other != id) {
            return Err(Error::Held(holder));
        }
        // The new name takes the place of an alias of the same key: a project never lists its own name.
        let all: Vec<String> = self.aliases(id).map(str::to_owned).collect();
        let kept: Vec<&str> = all
            .iter()
            .map(String::as_str)
            .filter(|alias| normalise::key(alias) != key)
            .collect();
        let aliases = (kept.len() < all.len())
            .then(|| self.add_texts(&kept))
            .transpose()?;
        let (title, key) = (self.text.push(title)?, self.text.push(&key)?);
        let project = self.projects.get_mut(id).ok_or(Error::Missing)?;
        (project.title, project.key, project.changed) = (title, key, now);
        if let Some(aliases) = aliases {
            project.aliases = aliases;
        }
        Ok(())
    }

    pub fn archive_project(
        &mut self,
        id: ProjectId,
        archived: bool,
        now: UnixSecs,
    ) -> Result<(), Error> {
        if id == ProjectId::INBOX {
            return Err(Error::Inbox);
        }
        let project = self.projects.get_mut(id).ok_or(Error::Missing)?;
        let newly = archived && !project.archived;
        (project.archived, project.changed) = (archived, now);
        if newly {
            // Archiving a parent archives its sub-projects; restoring it restores none.
            for child in self
                .projects
                .rows
                .iter_mut()
                .filter(|p| p.parent == Some(id))
            {
                (child.archived, child.changed) = (true, now);
            }
        }
        Ok(())
    }

    /// The project's parent, if it is a sub-project.
    pub fn parent_of(&self, id: ProjectId) -> Option<ProjectId> {
        self.projects.get(id).and_then(|p| p.parent)
    }

    /// The sub-projects of `id`, in the projects' order.
    pub fn children_of(&self, id: ProjectId) -> impl Iterator<Item = &Project> + '_ {
        self.projects
            .rows
            .iter()
            .filter(move |p| p.parent == Some(id))
    }

    /// Whether `id` may go under `parent` (`P_SUBPROJECT_DEPTH`): `parent` is a top-level project
    /// that is not `Inbox` or `id` itself, and `id` has no sub-projects of its own.
    pub fn check_parent(&self, id: ProjectId, parent: ProjectId) -> Result<(), Error> {
        let top = self
            .projects
            .get(parent)
            .ok_or(Error::Missing)?
            .parent
            .is_none();
        if parent == id
            || parent == ProjectId::INBOX
            || !top
            || self.children_of(id).next().is_some()
        {
            return Err(Error::Parent);
        }
        Ok(())
    }

    /// Puts `id` under `parent`, or takes it out (`None`): one level (`P_SUBPROJECT_DEPTH`), so the
    /// parent is a top-level project and `id` has no sub-projects; `Inbox` is neither. The stamp is
    /// the caller's.
    pub fn set_parent(&mut self, id: ProjectId, parent: Option<ProjectId>) -> Result<(), Error> {
        if id == ProjectId::INBOX {
            return Err(Error::Inbox);
        }
        self.projects.get(id).ok_or(Error::Missing)?;
        if let Some(parent) = parent {
            self.check_parent(id, parent)?;
        }
        self.projects.get_mut(id).ok_or(Error::Missing)?.parent = parent;
        Ok(())
    }

    /// Deletes a project; its tasks go to `Inbox` and its sub-projects become top-level projects. `Inbox` itself stays.
    pub fn remove_project(&mut self, id: ProjectId, now: UnixSecs) -> Result<Project, Error> {
        if id == ProjectId::INBOX {
            return Err(Error::Inbox);
        }
        let removed = self.projects.remove(id).ok_or(Error::Missing)?;
        for child in self
            .projects
            .rows
            .iter_mut()
            .filter(|p| p.parent == Some(id))
        {
            (child.parent, child.changed) = (None, now);
        }
        for task in self.tasks.rows.iter_mut().filter(|t| t.body.project == id) {
            task.body.project = ProjectId::INBOX;
            task.changed = now;
        }
        Ok(removed)
    }

    pub fn tasks_in(&self, project: ProjectId) -> impl Iterator<Item = &Task> + '_ {
        self.tasks
            .rows
            .iter()
            .filter(move |t| t.body.project == project)
    }

    // --- tags ------------------------------------------------------------------------------

    pub fn tag_by_key(&self, key: &str) -> Option<TagId> {
        self.tags
            .rows
            .iter()
            .find(|t| self.text.get(t.key) == key)
            .map(|t| t.id)
    }

    pub fn tag_by_name(&self, name: &str) -> Option<TagId> {
        self.tag_by_key(&normalise::key(name))
    }

    /// A new tag; an existing tag's name apart from case, spaces and accents is [`Error::Exists`].
    pub fn add_tag(&mut self, name: &str, now: UnixSecs) -> Result<TagId, Error> {
        self.room(Kind::Tag)?;
        let key = normalise::key(name);
        if self.tag_by_key(&key).is_some() {
            return Err(Error::Exists);
        }
        let id = TagId::from_raw(take_id(&mut self.next.tag, Some(Kind::Tag))?);
        let tag = self.tag_row(id, name, &key, now)?;
        self.tags.insert(tag)?;
        Ok(id)
    }

    pub fn restore_tag(&mut self, id: TagId, name: &str, changed: UnixSecs) -> Result<(), Error> {
        self.room(Kind::Tag)?;
        let key = normalise::key(name);
        if self.tag_by_key(&key).is_some() {
            return Err(Error::Exists);
        }
        let tag = self.tag_row(id, name, &key, changed)?;
        self.tags.insert(tag)?;
        keep_above(&mut self.next.tag, id.get());
        Ok(())
    }

    fn tag_row(
        &mut self,
        id: TagId,
        name: &str,
        key: &str,
        changed: UnixSecs,
    ) -> Result<Tag, Error> {
        Ok(Tag {
            id,
            name: self.text.push(name)?,
            key: self.text.push(key)?,
            changed,
        })
    }

    pub fn rename_tag(&mut self, id: TagId, name: &str, now: UnixSecs) -> Result<(), Error> {
        let key = normalise::key(name);
        if self.tag_by_key(&key).is_some_and(|other| other != id) {
            return Err(Error::Exists);
        }
        let (name, key) = (self.text.push(name)?, self.text.push(&key)?);
        let tag = self.tags.get_mut(id).ok_or(Error::Missing)?;
        (tag.name, tag.key, tag.changed) = (name, key, now);
        Ok(())
    }

    /// Deletes a tag and takes it off the tasks that had it (their lists are replaced, not edited,
    /// because a series' instances share one).
    pub fn remove_tag(&mut self, id: TagId, now: UnixSecs) -> Result<Tag, Error> {
        let removed = self.tags.remove(id).ok_or(Error::Missing)?;
        let tagged: Vec<TaskId> = self.tasks_tagged(id).map(|t| t.id).collect();
        for task_id in tagged {
            let Some(task) = self.tasks.get(task_id).copied() else {
                continue;
            };
            let rest: Vec<TagId> = self.ids(task.body.tags).filter(|t| *t != id).collect();
            let list = self.add_ids(&rest)?;
            if let Some(task) = self.tasks.get_mut(task_id) {
                task.body.tags = list;
                task.changed = now;
            }
        }
        Ok(removed)
    }

    pub fn tasks_tagged(&self, tag: TagId) -> impl Iterator<Item = &Task> + '_ {
        self.tasks
            .rows
            .iter()
            .filter(move |t| self.ids.get(t.body.tags.span).contains(&tag.get()))
    }

    // --- memory ----------------------------------------------------------------------------

    /// `(elements in use, elements reserved, element size)` of each heap block.
    fn blocks(&self) -> [(usize, usize, usize); BLOCKS] {
        fn of<T>(v: &Vec<T>) -> (usize, usize, usize) {
            (v.len(), v.capacity(), size_of::<T>())
        }
        [
            (self.text.len(), self.text.capacity(), 1),
            of(&self.zones),
            of(&self.models),
            (self.ids.len(), self.ids.capacity(), size_of::<u32>()),
            (
                self.texts.len(),
                self.texts.capacity(),
                size_of::<TextRef>(),
            ),
            (
                self.items.len(),
                self.items.capacity(),
                size_of::<ItemRef>(),
            ),
            (
                self.reminders.len(),
                self.reminders.capacity(),
                size_of::<Reminder>(),
            ),
            of(&self.tasks.rows),
            of(&self.events.rows),
            of(&self.projects.rows),
            of(&self.tags.rows),
            of(&self.memos.rows),
            of(&self.questions.rows),
            of(&self.changes.rows),
            of(&self.kept.rows),
            of(&self.parts.rows),
            of(&self.gone),
            of(&self.pending),
        ]
    }

    /// The capacity of each heap block, in elements: it changes exactly when the agenda allocates
    /// (a `Vec` allocates only to grow), which is how a test counts allocations.
    pub fn capacities(&self) -> [usize; BLOCKS] {
        self.blocks().map(|(_, capacity, _)| capacity)
    }

    pub fn footprint(&self) -> Footprint {
        let blocks = self.blocks();
        Footprint {
            blocks: blocks.iter().filter(|b| b.1 > 0).count(),
            used: blocks.iter().map(|(len, _, size)| len * size).sum(),
            reserved: blocks.iter().map(|(_, cap, size)| cap * size).sum(),
        }
    }
}

/// How many heap blocks the agenda has (see [`Agenda::capacities`]).
pub const BLOCKS: usize = 18;

/// Most items one change record holds, its own and its parts (a follow-up lists at most
/// `P_EDIT_CANDIDATES` candidates); a part's index is a `u8`.
pub const LEGS_MAX: usize = P_EDIT_CANDIDATES;
const _: () = assert!(LEGS_MAX <= u8::MAX as usize);

fn limit(kind: Kind) -> usize {
    let c = P_CAPACITY;
    (match kind {
        Kind::Memo => c.memos,
        Kind::Task => c.tasks,
        Kind::Event => c.events,
        Kind::Project => c.projects,
        Kind::Tag => c.tags,
    }) as usize
}

/// Takes the next id of a counter; the counter only goes up, so an id is never reused.
fn take_id(counter: &mut u32, kind: Option<Kind>) -> Result<u32, Error> {
    let id = *counter;
    *counter = id.checked_add(1).ok_or(match kind {
        Some(kind) => Error::Full(kind),
        None => Error::TooLong,
    })?;
    Ok(id)
}

fn keep_above(counter: &mut u32, id: u32) {
    *counter = (*counter).max(id.saturating_add(1));
}

fn intern(table: &mut Vec<TextRef>, arena: &mut Arena, name: &str) -> Result<Sym, Error> {
    if let Some(at) = table.iter().position(|r| arena.get(*r) == name) {
        return u16::try_from(at).map(Sym).map_err(|_| Error::TooLong);
    }
    let at = u16::try_from(table.len()).map_err(|_| Error::TooLong)?;
    table.push(arena.push(name)?);
    Ok(Sym(at))
}

fn name_of<'a>(table: &[TextRef], arena: &'a Arena, sym: Sym) -> &'a str {
    table
        .get(usize::from(sym.0))
        .map(|r| arena.get(*r))
        .unwrap_or_default()
}
