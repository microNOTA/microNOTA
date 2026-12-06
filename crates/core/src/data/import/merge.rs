// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The plan of an import: what a checked data file does to the agenda. [`plan_merge`] reads the agenda and the
//! file and changes nothing: it returns a [`MergePlan`], a value the page keeps while the user
//! looks at the preview and the application then sends as the one `import` record.
//!
//! **Restore** (the agenda holds no task, event, project, tag or question): every item is added
//! with the id it had, the counters follow it, and a waiting question comes back where the file
//! holds enough of it and its memo is on the card. **Merge** (anything else):
//!
//! * an item is matched by its id when the file is from this device, else by its external
//!   reference (a reference two items of the list share matches nothing, and the item is left
//!   out); of a matched pair the later `changed` wins, the list's own on a tie;
//! * an unmatched task that the duplicate key finds on the list is left out: an open task of the
//!   same title key and due date (or both without), and a done one only for a done task;
//! * every other unmatched item is added with a new id; projects and tags are matched by name
//!   key and added when missing; nothing is deleted;
//! * a series is merged whole or not at all: instances that match one series of the list join it
//!   (the others are added to it, an instance of another series or of none, or a series that would
//!   pass `P_REPEAT_MAX`, leaves the whole series out); a series with no match is added whole
//!   with a new series id, or left out whole when every instance is on the list already;
//! * questions are never added.
//!
//! The words of the file are the user's: nothing here prints one in a `Debug`.
//!
//! Settings from a file go through `import_settings` (apply, then `PersistSettings` with no ticket)
//! and never through `settings_written`.

//!
//! **Memory:** nothing here grows with the number of items in small blocks. The
//! checked file and the plan's rows are [`Packed`] (one record is made again, used and dropped
//! at a time), and what the plan looks up in the file or the list it keeps as numbers (the hash
//! of a title key or of a reference, a verdict, an index), not as a `String` per item.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use super::rows::{event_row, question_row, rule_of, source_row, task_row, Place};
use super::{Checked, CheckedTask, Counts, ImportSettings};
use crate::agenda::journal::{
    rule_row, EventRow, Op, ProjectRow, QuestionRow, RuleRow, SeriesRow, SourceRow, TagRow, TaskRow,
};
use crate::agenda::model::{Agenda, EventId, Kind, NextIds, ProjectId, TaskId};
use crate::date::CivilDate;
use crate::normalise;
use crate::outlet::wire::text::parse_utc;
use crate::outlet::wire::EventRecord;
use crate::packed::{Packed, Unpackable};
use crate::params::{P_CAPACITY, P_REPEAT_MAX};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// What the import is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Onto an empty agenda: ids kept.
    Restore,
    /// Onto a used one.
    Merge,
}

/// What the plan needs of the device.
#[derive(Clone, Copy)]
pub struct MergeEnv<'a> {
    /// This device's name (`App::export_device`): a file with the same `device` keeps its ids.
    pub device: &'a str,
    /// The stamp of the projects and tags the import adds (the file has none for them).
    pub now: UnixSecs,
    /// The agenda's journal `seq` the plan is made at; the application applies it only to the same.
    pub seq: u64,
    /// Whether a recording is on the card.
    pub on_card: &'a dyn Fn(RecordingId) -> bool,
}

/// The kind of an item left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Which {
    Task,
    Event,
}

/// Why an item is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// It is on the list already (the duplicate key).
    Listed,
    /// Its match on the list is as new or newer, or another item of the file took that match.
    Kept,
    /// Its series does not fit the list's (another series, a plain task, too long).
    Series,
    /// Its reference belongs to several items of the list.
    Reference,
}

/// An item of the file the merge leaves out (the preview names them).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub which: Which,
    pub title: String,
    pub why: Why,
}

impl fmt::Debug for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Skipped({:?}, {:?})", self.which, self.why)
    }
}

/// Why no plan was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeError {
    /// The list would hold more of this kind than `P_CAPACITY` allows.
    Full(Kind),
    /// A checked file that does not convert: a fault of the caller.
    Invalid,
}

impl From<Unpackable> for MergeError {
    fn from(_: Unpackable) -> MergeError {
        MergeError::Invalid
    }
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, max) = match self {
            MergeError::Full(Kind::Task) => ("tasks", P_CAPACITY.tasks),
            MergeError::Full(Kind::Event) => ("events", P_CAPACITY.events),
            MergeError::Full(Kind::Project) => ("projects", P_CAPACITY.projects),
            MergeError::Full(Kind::Tag) => ("tags", P_CAPACITY.tags),
            MergeError::Full(Kind::Memo) | MergeError::Invalid => {
                return f.write_str("The file could not be merged.");
            }
        };
        write!(
            f,
            "Not imported: the device would hold more {what} than it can (at most {max})."
        )
    }
}

impl std::error::Error for MergeError {}

/// What an import will do, made against the agenda at `seq`. Plain data: the page
/// keeps it, the application applies it with [`MergePlan::into_op`] and the settings when asked.
#[derive(Clone)]
pub struct MergePlan {
    mode: Mode,
    seq: u64,
    added: Counts,
    updated: Counts,
    skipped: Packed<Skipped>,
    questions_left_out: usize,
    settings: ImportSettings,
    op: Op,
}

impl fmt::Debug for MergePlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MergePlan({:?}, seq {})", self.mode, self.seq)
    }
}

impl MergePlan {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The agenda's `seq` the plan was made at.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// What the import adds; projects and tags count.
    pub fn added(&self) -> Counts {
        self.added
    }

    /// What it replaces by the file's newer version (`tasks` and `events`).
    pub fn updated(&self) -> Counts {
        self.updated
    }

    /// The items it leaves out, in the file's order, tasks then events: each is made again as it
    /// is asked for (the plan keeps them [`Packed`]). A list this plan wrote reads back whole.
    pub fn skipped(&self) -> impl Iterator<Item = Skipped> + '_ {
        self.skipped.iter().flatten()
    }

    /// How many items it leaves out.
    pub fn skipped_len(&self) -> usize {
        self.skipped.len()
    }

    /// Questions of the file that are not brought: a merge never adds any; a restore leaves out
    /// those whose memo is not on the card or that the file does not hold enough of.
    pub fn questions_left_out(&self) -> usize {
        self.questions_left_out
    }

    /// The settings of the file, to apply when the user ticks them.
    pub fn settings(&self) -> &ImportSettings {
        &self.settings
    }

    /// Whether the agenda changes at all.
    pub fn changes_agenda(&self) -> bool {
        self.added.total() + self.updated.total() > 0
    }

    /// The `import` operation, rows and ids resolved.
    pub fn op(&self) -> &Op {
        &self.op
    }

    pub fn into_op(self) -> Op {
        self.op
    }
}

/// What a file task or event finds on the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target<T> {
    Nothing,
    One(T),
    /// A reference that several items of the list carry.
    Many,
}

/// What the merge does with a task of the file. A series is a place in `Planner::series_rows`.
#[derive(Clone, Copy)]
enum Verdict {
    Add(Option<usize>),
    Update(TaskId),
    Keep(Why),
}

/// An agenda holding nothing a user made: restore (the Inbox and memo results do not count).
fn is_empty(a: &Agenda) -> bool {
    a.tasks().len() == 0
        && a.events().len() == 0
        && a.projects().len() <= 1
        && a.tags().len() == 0
        && a.questions().len() == 0
}

fn take(next: &mut u32) -> u32 {
    let id = *next;
    *next = next.saturating_add(1);
    id
}

#[derive(Default, Clone, Copy)]
struct Listed {
    open: bool,
    done: bool,
}

/// The number a text is looked up by: of an external reference. Two different references that
/// share a number are told apart by comparing the texts where a match would be used.
fn text_number(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Who holds a reference: one item or several.
#[derive(Clone, Copy)]
enum Holders<T> {
    One(T),
    Many,
}

fn hold<T>(held: &mut HashMap<u64, Holders<T>>, reference: &str, id: T) {
    held.entry(text_number(reference))
        .and_modify(|h| *h = Holders::Many)
        .or_insert(Holders::One(id));
}

/// The agenda looked up by what a file item is matched by, in numbers: no `String` per item.
struct Index<'a> {
    a: &'a Agenda,
    task_refs: HashMap<u64, Holders<TaskId>>,
    event_refs: HashMap<u64, Holders<EventId>>,
    listed: HashMap<(u64, Option<CivilDate>), Listed>,
    series_len: HashMap<u32, usize>,
}

impl<'a> Index<'a> {
    fn of(a: &'a Agenda) -> Index<'a> {
        let mut index = Index {
            a,
            task_refs: HashMap::new(),
            event_refs: HashMap::new(),
            listed: HashMap::new(),
            series_len: HashMap::new(),
        };
        for t in a.tasks() {
            let reference = a.text(t.remote_id);
            if !reference.is_empty() {
                hold(&mut index.task_refs, reference, t.id);
            }
            let key = (
                normalise::key_hash(a.text(t.body.title)),
                t.body.due.map(|w| w.date),
            );
            let entry = index.listed.entry(key).or_default();
            if t.done {
                entry.done = true;
            } else {
                entry.open = true;
            }
            if let Some(series) = t.series {
                *index.series_len.entry(series.id.get()).or_default() += 1;
            }
        }
        for e in a.events() {
            let reference = a.text(e.remote_id);
            if !reference.is_empty() {
                hold(&mut index.event_refs, reference, e.id);
            }
        }
        index
    }

    /// The duplicate key: an open task of this title key and due date; a done one blocks only a
    /// done task, so that merging a file twice adds nothing the second time.
    fn lists(&self, t: &CheckedTask) -> bool {
        let date = t
            .record
            .due
            .as_ref()
            .and_then(|w| CivilDate::parse(&w.date));
        let key = (normalise::key_hash(&t.record.title), date);
        self.listed
            .get(&key)
            .is_some_and(|l| l.open || (t.record.done && l.done))
    }

    /// The task of the list that carries `reference`: one, several, or none.
    fn task_holder(&self, reference: &str) -> Target<TaskId> {
        match self.task_refs.get(&text_number(reference)) {
            Some(Holders::One(held))
                if self
                    .a
                    .task(*held)
                    .is_some_and(|t| self.a.text(t.remote_id) == reference) =>
            {
                Target::One(*held)
            }
            Some(Holders::Many) => Target::Many,
            _ => Target::Nothing,
        }
    }

    fn event_holder(&self, reference: &str) -> Target<EventId> {
        match self.event_refs.get(&text_number(reference)) {
            Some(Holders::One(held))
                if self
                    .a
                    .event(*held)
                    .is_some_and(|e| self.a.text(e.remote_id) == reference) =>
            {
                Target::One(*held)
            }
            Some(Holders::Many) => Target::Many,
            _ => Target::Nothing,
        }
    }
}

fn newer(file_changed: &str, held: UnixSecs) -> bool {
    parse_utc(file_changed).is_some_and(|file| file.get() > held.get())
}

/// What the plan learned of one task of the file in the pass that reads them all: enough to decide
/// without reading the file again.
#[derive(Clone, Copy)]
struct Fact {
    target: Target<TaskId>,
    /// The duplicate key finds it on the list.
    listed: bool,
    /// The file's version is newer than the list's match.
    newer: bool,
    /// The place of its series in `Groups`, when it has one.
    group: Option<usize>,
}

/// The series of the file in the order they first appear, and their members.
#[derive(Default)]
struct Groups {
    /// The series id of the file and the rule of its first task.
    series: Vec<(u32, RuleRow)>,
    /// `(group, task)` of every task that belongs to a series, in file order.
    members: Vec<(u32, u32)>,
}

impl Groups {
    fn rule(&self, group: usize) -> Option<&RuleRow> {
        self.series.get(group).map(|(_, rule)| rule)
    }

    /// The runs of `members` that belong to one group, in the order the groups first appear.
    fn runs(&mut self) -> Vec<std::ops::Range<usize>> {
        crate::sorted::ordered(&mut self.members);
        let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
        for (at, (group, _)) in self.members.iter().enumerate() {
            match runs.last_mut() {
                Some(run) if self.members[run.start].0 == *group => run.end = at + 1,
                _ => runs.push(at..at + 1),
            }
        }
        runs
    }
}

struct Planner<'a> {
    a: &'a Agenda,
    file: &'a Checked,
    env: &'a MergeEnv<'a>,
    mode: Mode,
    same: bool,
    next: NextIds,
    project_ids: Vec<u32>,
    tag_ids: Vec<u32>,
    /// The series the added tasks belong to (a verdict names one by its place here).
    series_rows: Vec<SeriesRow>,
    projects: Packed<ProjectRow>,
    tags: Packed<TagRow>,
    tasks: Packed<TaskRow>,
    events: Packed<EventRow>,
    questions: Packed<QuestionRow>,
    added: Counts,
    updated: Counts,
    skipped: Packed<Skipped>,
    questions_left_out: usize,
}

/// Plans the import of `file` into `a` (see the module). Nothing is changed.
pub fn plan_merge(a: &Agenda, file: &Checked, env: &MergeEnv<'_>) -> Result<MergePlan, MergeError> {
    let mode = if is_empty(a) {
        Mode::Restore
    } else {
        Mode::Merge
    };
    let mut p = Planner {
        a,
        file,
        env,
        mode,
        same: !file.device.is_empty() && file.device == env.device,
        next: a.next_ids(),
        project_ids: Vec::new(),
        tag_ids: Vec::new(),
        series_rows: Vec::new(),
        projects: Packed::new(),
        tags: Packed::new(),
        tasks: Packed::new(),
        events: Packed::new(),
        questions: Packed::new(),
        added: Counts::default(),
        updated: Counts::default(),
        skipped: Packed::new(),
        questions_left_out: 0,
    };
    p.names()?;
    p.plan_tasks()?;
    p.plan_events()?;
    p.plan_questions()?;
    p.finish()
}

impl Planner<'_> {
    /// Projects and tags by name key: the one the list has, else a new one. A new project keeps
    /// its other names and its parent, with the list's rules on top of the
    /// file's: **a name the list answers to already is dropped from the project, and a parent
    /// that is not a top-level project of the list (a project that is a sub-project there) is
    /// ignored, so the project goes in at the top level**; a matched project is not changed.
    fn names(&mut self) -> Result<(), MergeError> {
        let (a, file) = (self.a, self.file);
        let mut held = Vec::new();
        let mut at = HashMap::new();
        for (n, p) in file.projects.iter().enumerate() {
            let p = p?;
            let key = normalise::key(&p.name);
            let found = a.project_by_key(&key);
            held.push(found.is_some());
            self.project_ids
                .push(found.map_or_else(|| take(&mut self.next.project), ProjectId::get));
            at.insert(key, n);
        }
        let mut order = a.projects().map(|p| p.order).max().unwrap_or(0);
        for (n, p) in file.projects.iter().enumerate() {
            let p = p?;
            if held[n] {
                continue;
            }
            order = order.saturating_add(1);
            let parent = p.parent.as_deref().and_then(|name| {
                let at = *at.get(&normalise::key(name))?;
                let top = !held[at] || self.top_level(self.project_ids[at]);
                top.then_some(self.project_ids[at])
            });
            self.projects.push(&ProjectRow {
                id: self.project_ids[n],
                title: p.name,
                description: p.description,
                aliases: p
                    .aliases
                    .into_iter()
                    .filter(|alias| a.project_by_key(&normalise::key(alias)).is_none())
                    .collect(),
                parent,
                archived: p.archived,
                order,
                changed: self.env.now.get(),
                link: None,
            })?;
            self.added.projects += 1;
        }
        for name in file.tags.iter() {
            let name = name?;
            if let Some(held) = a.tag_by_key(&normalise::key(&name)) {
                self.tag_ids.push(held.get());
                continue;
            }
            let id = take(&mut self.next.tag);
            self.tags.push(&TagRow {
                id,
                title: name,
                changed: self.env.now.get(),
            })?;
            self.tag_ids.push(id);
            self.added.tags += 1;
        }
        Ok(())
    }

    /// Whether the list's project `id` can be a parent: a project of the top level, not `Inbox`.
    fn top_level(&self, id: u32) -> bool {
        ProjectId::new(id)
            .is_some_and(|id| id != ProjectId::INBOX && self.a.parent_of(id).is_none())
    }

    fn own_memo(&self, memo: u32) -> bool {
        self.same && RecordingId::new(memo).is_some_and(|recording| (self.env.on_card)(recording))
    }

    fn place(
        &self,
        t: &CheckedTask,
        id: u32,
        series: Option<SeriesRow>,
        source: Option<SourceRow>,
    ) -> Result<Place, MergeError> {
        let project = match t.project {
            Some(at) => *self.project_ids.get(at).ok_or(MergeError::Invalid)?,
            None => ProjectId::INBOX.get(),
        };
        let tags = t
            .tags
            .iter()
            .map(|at| self.tag_ids.get(*at).copied().ok_or(MergeError::Invalid))
            .collect::<Result<_, _>>()?;
        Ok(Place {
            id,
            project,
            tags,
            source: source
                .unwrap_or_else(|| source_row(t.record.source, |memo| self.own_memo(memo))),
            series,
        })
    }

    // --- tasks -------------------------------------------------------------------------------

    fn task_target(&self, index: &Index<'_>, t: &CheckedTask) -> Target<TaskId> {
        if self.same {
            return TaskId::new(t.record.id)
                .filter(|id| self.a.task(*id).is_some())
                .map_or(Target::Nothing, Target::One);
        }
        t.record
            .reference
            .as_deref()
            .map_or(Target::Nothing, |r| index.task_holder(r))
    }

    /// A match: replaced when the file's version is newer and nobody took the match before.
    fn pair(&self, held: TaskId, fact: &Fact, used: &mut HashSet<TaskId>) -> Verdict {
        match self.a.task(held) {
            Some(_) if used.insert(held) && fact.newer => Verdict::Update(held),
            _ => Verdict::Keep(Why::Kept),
        }
    }

    /// A place in `series_rows` for the series `row`.
    fn series_place(&mut self, row: SeriesRow) -> usize {
        self.series_rows.push(row);
        self.series_rows.len() - 1
    }

    /// One pass over the file's tasks: what each finds on the list, and its series.
    fn task_facts(&self, index: &Index<'_>) -> Result<(Vec<Fact>, Groups), MergeError> {
        let mut facts = Vec::with_capacity(self.file.tasks.len());
        let mut groups = Groups::default();
        let mut by_id: HashMap<u32, usize> = HashMap::new();
        for (at, t) in self.file.tasks.iter().enumerate() {
            let t = t?;
            let target = self.task_target(index, &t);
            let newer = match target {
                Target::One(held) => self
                    .a
                    .task(held)
                    .is_some_and(|h| newer(&t.record.changed, h.changed)),
                _ => false,
            };
            let group = t.record.series.as_ref().map(|s| {
                *by_id.entry(s.id).or_insert_with(|| {
                    groups.series.push((s.id, rule_of(&s.rule)));
                    groups.series.len() - 1
                })
            });
            if let Some(group) = group {
                groups.members.push((group as u32, at as u32));
            }
            facts.push(Fact {
                target,
                listed: index.lists(&t),
                newer,
                group,
            });
        }
        Ok((facts, groups))
    }

    fn task_verdicts(&mut self) -> Result<Vec<Verdict>, MergeError> {
        let file = self.file;
        if self.mode == Mode::Restore {
            let mut places: HashMap<u32, usize> = HashMap::new();
            let mut verdicts = Vec::with_capacity(file.tasks.len());
            for t in file.tasks.iter() {
                let t = t?;
                let series = t.record.series.as_ref().map(|s| match places.get(&s.id) {
                    Some(place) => *place,
                    None => {
                        let place = self.series_place(SeriesRow {
                            id: s.id,
                            rule: rule_of(&s.rule),
                        });
                        places.insert(s.id, place);
                        place
                    }
                });
                verdicts.push(Verdict::Add(series));
            }
            return Ok(verdicts);
        }
        let index = Index::of(self.a);
        let (facts, mut groups) = self.task_facts(&index)?;
        let mut used = HashSet::new();
        let mut verdicts: Vec<Option<Verdict>> = facts.iter().map(|_| None).collect();
        for (at, fact) in facts.iter().enumerate() {
            if fact.group.is_some() {
                continue;
            }
            verdicts[at] = Some(match fact.target {
                Target::One(held) => self.pair(held, fact, &mut used),
                Target::Many => Verdict::Keep(Why::Reference),
                Target::Nothing if fact.listed => Verdict::Keep(Why::Listed),
                Target::Nothing => Verdict::Add(None),
            });
        }
        for run in groups.runs() {
            let members = &groups.members[run];
            let rule = groups.rule(members[0].0 as usize).cloned();
            self.group(&index, members, rule, &facts, &mut used, &mut verdicts);
        }
        Ok(verdicts
            .into_iter()
            .map(|v| v.unwrap_or(Verdict::Keep(Why::Series)))
            .collect())
    }

    /// One series of the file: whole or not at all. `members` are `(group, task)` pairs and `rule`
    /// is the first task's.
    fn group(
        &mut self,
        index: &Index<'_>,
        members: &[(u32, u32)],
        rule: Option<RuleRow>,
        facts: &[Fact],
        used: &mut HashSet<TaskId>,
        verdicts: &mut [Option<Verdict>],
    ) {
        let fact = |m: &(u32, u32)| facts[m.1 as usize];
        let leave = |why: Why, verdicts: &mut [Option<Verdict>]| {
            for m in members {
                verdicts[m.1 as usize] = Some(Verdict::Keep(why));
            }
        };
        if members.iter().any(|m| fact(m).target == Target::Many) {
            return leave(Why::Reference, verdicts);
        }
        let hits: Vec<TaskId> = members
            .iter()
            .filter_map(|m| match fact(m).target {
                Target::One(held) => Some(held),
                _ => None,
            })
            .collect();
        if hits.is_empty() {
            if members.iter().all(|m| fact(m).listed) {
                return leave(Why::Listed, verdicts);
            }
            let id = take(&mut self.next.series);
            let Some(rule) = rule else {
                return leave(Why::Series, verdicts);
            };
            let place = self.series_place(SeriesRow { id, rule });
            for m in members {
                verdicts[m.1 as usize] = Some(Verdict::Add(Some(place)));
            }
            return;
        }
        let mut joined = None;
        for held in &hits {
            let series = self.a.task(*held).and_then(|t| t.series);
            match (series, joined) {
                (Some(found), None) => joined = Some(found),
                (Some(found), Some(first)) if found.id == first.id => {}
                _ => return leave(Why::Series, verdicts),
            }
        }
        let Some(series) = joined else {
            return leave(Why::Series, verdicts);
        };
        let fresh = members
            .iter()
            .filter(|m| fact(m).target == Target::Nothing)
            .count();
        let held_now = index.series_len.get(&series.id.get()).copied().unwrap_or(0);
        if held_now + fresh > P_REPEAT_MAX {
            return leave(Why::Series, verdicts);
        }
        let place = self.series_place(SeriesRow {
            id: series.id.get(),
            rule: rule_row(series.rule),
        });
        for m in members {
            verdicts[m.1 as usize] = Some(match fact(m).target {
                Target::One(held) => self.pair(held, &fact(m), used),
                _ => Verdict::Add(Some(place)),
            });
        }
    }

    fn plan_tasks(&mut self) -> Result<(), MergeError> {
        let file = self.file;
        let verdicts = self.task_verdicts()?;
        for (t, verdict) in file.tasks.iter().zip(verdicts) {
            let t = t?;
            match verdict {
                Verdict::Keep(why) => self.skipped.push(&Skipped {
                    which: Which::Task,
                    title: t.record.title,
                    why,
                })?,
                Verdict::Add(series) => {
                    let id = match self.mode {
                        Mode::Restore => t.record.id,
                        Mode::Merge => take(&mut self.next.task),
                    };
                    let series = series.map(|place| self.series_rows[place].clone());
                    let place = self.place(&t, id, series, None)?;
                    self.tasks.push(&task_row(&t, place, None)?)?;
                    self.added.tasks += 1;
                }
                Verdict::Update(held) => {
                    let current = self.a.task(held).ok_or(MergeError::Invalid)?;
                    let kept = TaskRow::of(self.a, current);
                    let place = self.place(&t, kept.id, kept.series, Some(kept.source))?;
                    let mut row = task_row(&t, place, Some(kept.created))?;
                    row.link = kept.link;
                    self.tasks.push(&row)?;
                    self.updated.tasks += 1;
                }
            }
        }
        Ok(())
    }

    // --- events ------------------------------------------------------------------------------

    fn event_target(&self, index: &Index<'_>, e: &EventRecord) -> Target<EventId> {
        if self.same {
            return EventId::new(e.id)
                .filter(|id| self.a.event(*id).is_some())
                .map_or(Target::Nothing, Target::One);
        }
        e.reference
            .as_deref()
            .map_or(Target::Nothing, |r| index.event_holder(r))
    }

    fn plan_events(&mut self) -> Result<(), MergeError> {
        let file = self.file;
        let index = Index::of(self.a);
        let mut used = HashSet::new();
        for e in file.events.iter() {
            let e = e?;
            let target = match self.mode {
                Mode::Restore => Target::Nothing,
                Mode::Merge => self.event_target(&index, &e),
            };
            let source = source_row(e.source, |memo| self.own_memo(memo));
            match target {
                Target::Many => self.skip_event(&e, Why::Reference)?,
                Target::One(held) => {
                    let current = self.a.event(held).ok_or(MergeError::Invalid)?;
                    if used.insert(held) && newer(&e.changed, current.changed) {
                        let kept = EventRow::of(self.a, current);
                        let mut row = event_row(&e, kept.id, kept.source, Some(kept.created))?;
                        row.link = kept.link;
                        self.events.push(&row)?;
                        self.updated.events += 1;
                    } else {
                        self.skip_event(&e, Why::Kept)?;
                    }
                }
                Target::Nothing => {
                    let id = match self.mode {
                        Mode::Restore => e.id,
                        Mode::Merge => take(&mut self.next.event),
                    };
                    self.events.push(&event_row(&e, id, source, None)?)?;
                    self.added.events += 1;
                }
            }
        }
        Ok(())
    }

    fn skip_event(&mut self, e: &EventRecord, why: Why) -> Result<(), MergeError> {
        self.skipped.push(&Skipped {
            which: Which::Event,
            title: e.title.clone(),
            why,
        })?;
        Ok(())
    }

    // --- questions ---------------------------------------------------------------------------

    fn plan_questions(&mut self) -> Result<(), MergeError> {
        let file = self.file;
        for q in file.questions.iter() {
            let q = q?;
            let on_card = RecordingId::new(q.memo).is_some_and(|m| (self.env.on_card)(m));
            let row = match self.mode {
                Mode::Restore if on_card => question_row(&q)?,
                _ => None,
            };
            match row {
                Some(row) => {
                    self.questions.push(&row)?;
                    self.added.questions += 1;
                }
                None => self.questions_left_out += 1,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<MergePlan, MergeError> {
        let slots = self.a.slots();
        for (added, left, kind) in [
            (self.added.tasks, slots.tasks, Kind::Task),
            (self.added.events, slots.events, Kind::Event),
            (self.added.projects, slots.projects, Kind::Project),
            (self.added.tags, slots.tags, Kind::Tag),
        ] {
            if added > left {
                return Err(MergeError::Full(kind));
            }
        }
        Ok(MergePlan {
            mode: self.mode,
            seq: self.env.seq,
            added: self.added,
            updated: self.updated,
            skipped: self.skipped,
            questions_left_out: self.questions_left_out,
            settings: self.file.settings.clone(),
            op: Op::Import {
                from: self.file.device.clone(),
                same: self.same,
                projects: self.projects,
                tags: self.tags,
                tasks: self.tasks,
                events: self.events,
                questions: self.questions,
            },
        })
    }
}

#[cfg(test)]
mod tests;
