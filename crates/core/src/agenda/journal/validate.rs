// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a record can be applied to this agenda, decided before anything is written to the card
//! or changed in memory.
//!
//! The caller validates, appends the record to the card, and only then applies it: the apply of a
//! record that validated cannot fail, so the card and the memory never differ.

use std::borrow::Cow;
use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde::Serialize;

use super::import::{
    change_id, event_id, item, link_text_fits, project_id, question_id, recording, slot, tag_id,
    task_id,
};
use super::rule_row;
use super::wire::{
    ChangeKindRow, ChangeRow, EventRow, FieldsRow, ItemRow, Op, Outcome, PendingRow, ProjectRow,
    QuestionRow, Record, RuleRow, SeriesRow, TagRow, TaskRow, WholeRow,
};
use super::Error;
use crate::agenda::model::{
    Agenda, ChangeRecord, Error as Model, Fields, ItemRef, KeptItem, Kind, Pending, ProjectId,
    REMINDERS_MAX,
};
use crate::connect::Slot;
use crate::normalise;
use crate::packed::Packed;
use crate::params::{P_EXT_REF_MAX, P_QST_MAX};

type R<T> = Result<T, Error>;

fn full(kind: Kind) -> Error {
    Error::Agenda(Model::Full(kind))
}

fn missing() -> Error {
    Error::Agenda(Model::Missing)
}

fn exists() -> Error {
    Error::Agenda(Model::Exists)
}

/// The external reference of a task or event is at most `P_EXT_REF_MAX` bytes.
fn reference_ok(reference: &str) -> R<()> {
    if reference.len() > P_EXT_REF_MAX {
        return Err(Error::Bad);
    }
    Ok(())
}

pub fn validate(a: &Agenda, rec: &Record) -> R<()> {
    match &rec.op {
        Op::Commit { memo, outcome } => {
            memo.check()?;
            let memo_id = recording(memo.memo)?;
            if a.memo(memo_id).is_none() && a.slots().memos == 0 {
                return Err(full(Kind::Memo));
            }
            outcome_ok(a, outcome)?;
            if outcome.reminders.is_empty() {
                Ok(())
            } else {
                Err(Error::Bad)
            }
        }
        Op::TaskSet { task } => {
            task.check()?;
            reference_ok(&task.remote_id)?;
            let tid = task_id(task.id)?;
            if a.task(tid).is_none() && a.slots().tasks == 0 {
                return Err(full(Kind::Task));
            }
            body_ok(a, &task.body, &Known::none())
        }
        Op::TaskDone { id, .. } => has(a.task(task_id(*id)?).is_some()),
        Op::TaskDelete { id } => has(a.task(task_id(*id)?).is_some()),
        Op::SeriesSet { tasks, delete } => series_ok(a, tasks, delete),
        Op::EventSet { event } => {
            event.check()?;
            reference_ok(&event.remote_id)?;
            let eid = event_id(event.id)?;
            if a.event(eid).is_none() && a.slots().events == 0 {
                return Err(full(Kind::Event));
            }
            Ok(())
        }
        Op::EventDelete { id } => has(a.event(event_id(*id)?).is_some()),
        Op::ProjectSet { project } => {
            project.check()?;
            let pid = project_id(project.id)?;
            let key = normalise::key(&project.title);
            if pid == ProjectId::INBOX {
                return if key == "inbox" && !project.archived {
                    Ok(())
                } else {
                    Err(Error::Agenda(Model::Inbox))
                };
            }
            if a.project_by_key(&key).is_some_and(|other| other != pid) {
                return Err(exists());
            }
            for alias in &project.aliases {
                if a.project_by_key(&normalise::key(alias))
                    .is_some_and(|other| other != pid)
                {
                    return Err(exists());
                }
            }
            if a.project(pid).is_none() && a.slots().projects == 0 {
                return Err(full(Kind::Project));
            }
            parent_ok(a, pid, project.parent)
        }
        Op::ProjectMerge { from, into, .. } => {
            let (from, into) = (project_id(*from)?, project_id(*into)?);
            if from == ProjectId::INBOX {
                return Err(Error::Agenda(Model::Inbox));
            }
            same_not(from == into)?;
            has(a.project(from).is_some() && a.project(into).is_some())
        }
        Op::ProjectDelete { id } => {
            let id = project_id(*id)?;
            if id == ProjectId::INBOX {
                return Err(Error::Agenda(Model::Inbox));
            }
            has(a.project(id).is_some())
        }
        Op::TagSet { tag } => {
            tag.check()?;
            let tid = tag_id(tag.id)?;
            if a.tag_by_name(&tag.title).is_some_and(|other| other != tid) {
                return Err(exists());
            }
            if a.tag(tid).is_none() && a.slots().tags == 0 {
                return Err(full(Kind::Tag));
            }
            Ok(())
        }
        Op::TagMerge { from, into } => {
            let (from, into) = (tag_id(*from)?, tag_id(*into)?);
            same_not(from == into)?;
            has(a.tag(from).is_some() && a.tag(into).is_some())
        }
        Op::TagDelete { id } => has(a.tag(tag_id(*id)?).is_some()),
        Op::QuestionDrop { id, note } => {
            super::import::text_fits(note)?;
            has(a.question(question_id(*id)?).is_some())
        }
        Op::QuestionTie { id, answer } => {
            let (question, recording) = (question_id(*id)?, recording(*answer)?);
            has(a.question(question).is_some())?;
            // a memo's own recording is no answer; one recording answers one question
            let taken = a.memo(recording).is_some()
                || a.questions()
                    .any(|q| q.id != question && q.answer == Some(recording));
            if taken {
                return Err(Error::Bad);
            }
            Ok(())
        }
        Op::QuestionAnswer { id, outcome } => {
            has(a.question(question_id(*id)?).is_some())?;
            outcome_ok(a, outcome)?;
            reminders_ok(a, outcome)
        }
        Op::QuestionYes { id, outcome } => {
            has(a.question(question_id(*id)?).is_some())?;
            outcome_ok(a, outcome)?;
            if outcome.reminders.is_empty() {
                Ok(())
            } else {
                Err(Error::Bad)
            }
        }
        Op::QuestionPick { id, n, outcome } => {
            let day = a
                .question(question_id(*id)?)
                .is_some_and(|q| matches!(q.pending, Pending::Day { .. }));
            // 1 keeps the day that has begun and moves nothing; 2 moves with one change, or with
            // none and a note where no candidate could move
            let moves = match n {
                1 => outcome.changes.is_empty(),
                2 => outcome.changes.len() <= 1,
                _ => false,
            };
            let plain = outcome.projects.is_empty()
                && outcome.tags.is_empty()
                && outcome.tasks.is_empty()
                && outcome.events.is_empty()
                && outcome.questions.is_empty()
                && outcome.reminders.is_empty();
            if !(day && moves && plain) {
                return Err(if day { Error::Bad } else { missing() });
            }
            outcome_ok(a, outcome)
        }
        Op::ChangeUndo { id } => match a.change(change_id(*id)?) {
            Some(change) if !change.undone => restorable(a, change),
            Some(_) => Err(Error::Bad),
            None => Err(missing()),
        },
        Op::Reminder { item: i, index, .. } => {
            let list = match item(*i)? {
                crate::agenda::model::ItemRef::Task(id) => a.task(id).map(|t| t.body.reminders),
                crate::agenda::model::ItemRef::Event(id) => a.event(id).map(|e| e.reminders),
            };
            match list {
                Some(list) if usize::from(*index) < list.len() => Ok(()),
                _ => Err(missing()),
            }
        }
        Op::MemoDelete { memo, .. } => has(a.memo(recording(*memo)?).is_some()),
        Op::ZoneReread { id, zone, items } => super::zone::validate(a, *id, Some(zone), items),
        Op::ZoneUndo { id, items } => super::zone::validate(a, *id, None, items),
        Op::Import {
            projects,
            tags,
            tasks,
            events,
            questions,
            ..
        } => import_ok(a, projects, tags, tasks, events, questions),
        Op::LinkSet { c, rows, .. } => {
            slot(*c)?;
            bounded(rows.len())?;
            rows.iter().try_for_each(|row| row.check(*c))
        }
        Op::LinkDrop { c, list, .. } => {
            slot(*c)?;
            list.as_deref()
                .map_or(Ok(()), |list| link_text_fits(list, ["", "", ""]))
        }
        Op::LinkGone { c, ids, occ, renew } => {
            slot(*c)?;
            bounded(ids.len())?;
            bounded(occ.len())?;
            bounded(renew.len())?;
            ids.iter()
                .try_for_each(|id| link_text_fits(id, ["", "", ""]))?;
            occ.iter()
                .try_for_each(|r| link_text_fits(&r.id, [&r.o, "", ""]))?;
            renew
                .iter()
                .try_for_each(|r| link_text_fits(&r.id, [&r.v, &r.o, ""]))
        }
        Op::ConnPending { c, task, .. } => {
            let (slot, task) = (slot(*c)?, task_id(*task)?);
            has(a.task(task).is_some())?;
            if !a.pending_room(slot, task) {
                return Err(full(Kind::Task));
            }
            Ok(())
        }
        Op::ConnTrim { c, events } => {
            if slot(*c)? != Slot::Cal {
                return Err(Error::Bad);
            }
            bounded(events.len())?;
            events.iter().try_for_each(|id| event_id(*id).map(drop))
        }
    }
}

/// A connector record names at most as many items as the device can hold.
fn bounded(n: usize) -> R<()> {
    let c = crate::params::P_CAPACITY;
    if n > (c.tasks + c.events + c.projects) as usize {
        return Err(Error::Bad);
    }
    Ok(())
}

/// An import: the names are new, a task or event with an id that is there
/// replaces it (a task keeps the series it has, the rule of a series is one), every other row is
/// new, every row names a project, tag, task or event that is there or comes with the record, and
/// every limit holds (all or none).
fn import_ok(
    a: &Agenda,
    projects: &Packed<ProjectRow>,
    tags: &Packed<TagRow>,
    tasks: &Packed<TaskRow>,
    events: &Packed<EventRow>,
    questions: &Packed<QuestionRow>,
) -> R<()> {
    let slots = a.slots();
    let mut known = Known::none();
    names_ok(a, unpacked(projects), unpacked(tags), &mut known)?;
    let mut rules = SeriesRules::of(a, tasks)?;
    let mut fresh = 0;
    for t in tasks.iter() {
        let t = t?;
        t.check()?;
        reference_ok(&t.remote_id)?;
        if !known.tasks.insert(t.id) {
            return Err(Error::Bad);
        }
        match a.task(task_id(t.id)?) {
            Some(held) => {
                let held = held.series.map(|s| (s.id.get(), rule_row(s.rule)));
                if held != t.series.as_ref().map(|s| (s.id, s.rule.clone())) {
                    return Err(Error::Bad);
                }
            }
            None => fresh += 1,
        }
        rules.accept(t.series.as_ref())?;
    }
    for t in tasks.iter() {
        body_ok(a, &t?.body, &known)?;
    }
    let mut fresh_events = 0;
    for e in events.iter() {
        let e = e?;
        e.check()?;
        reference_ok(&e.remote_id)?;
        if !known.events.insert(e.id) {
            return Err(Error::Bad);
        }
        if event_id(e.id).is_ok_and(|id| a.event(id).is_none()) {
            fresh_events += 1;
        }
    }
    limit(projects.len(), slots.projects, Kind::Project)?;
    limit(tags.len(), slots.tags, Kind::Tag)?;
    limit(fresh, slots.tasks, Kind::Task)?;
    limit(fresh_events, slots.events, Kind::Event)?;
    import_questions(a, questions, &known)
}

/// The questions an import restores: new, within `P_QST_MAX`, about items that are there.
fn import_questions(a: &Agenda, questions: &Packed<QuestionRow>, known: &Known) -> R<()> {
    if a.questions().len() + questions.len() > P_QST_MAX {
        return Err(Error::Bad);
    }
    let there = |at: ItemRow| match at {
        ItemRow::Task(id) => {
            known.tasks.contains(&id) || task_id(id).is_ok_and(|t| a.task(t).is_some())
        }
        ItemRow::Event(id) => {
            known.events.contains(&id) || event_id(id).is_ok_and(|e| a.event(e).is_some())
        }
    };
    let mut ids = HashSet::new();
    for q in questions.iter() {
        let q = q?;
        q.check()?;
        if a.question(question_id(q.id)?).is_some() || !ids.insert(q.id) {
            return Err(exists());
        }
        let about = match &q.pending {
            PendingRow::Reminder { item, .. } => Some(*item),
            _ => None,
        };
        if !q.candidates.iter().copied().chain(about).all(there) {
            return Err(missing());
        }
    }
    Ok(())
}

/// The rule of each series a record names: the one the agenda holds for it, else the first row's;
/// every other row of it agrees. A rule is kept as a number (its `RuleRow` hashed): a weekly rule
/// owns a list, and a series for each of two thousand tasks would be that many small blocks.
struct SeriesRules(std::collections::HashMap<u32, u64>);

fn rule_number(rule: &RuleRow) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match rule {
        RuleRow::Days(n) => (0u8, *n).hash(&mut hasher),
        RuleRow::Weeks { n, weekdays } => (1u8, *n, weekdays).hash(&mut hasher),
        RuleRow::MonthDay(day) => (2u8, *day).hash(&mut hasher),
    }
    hasher.finish()
}

impl SeriesRules {
    fn of(a: &Agenda, rows: &Packed<TaskRow>) -> R<SeriesRules> {
        let mut named: HashSet<u32> = HashSet::new();
        for row in rows.iter() {
            named.extend(row?.series.as_ref().map(|s| s.id));
        }
        let mut rules = std::collections::HashMap::new();
        if !named.is_empty() {
            for t in a.tasks() {
                if let Some(s) = t.series.filter(|s| named.remove(&s.id.get())) {
                    rules.insert(s.id.get(), rule_number(&rule_row(s.rule)));
                }
            }
        }
        Ok(SeriesRules(rules))
    }

    fn accept(&mut self, series: Option<&SeriesRow>) -> R<()> {
        let Some(series) = series else { return Ok(()) };
        let rule = rule_number(&series.rule);
        match self.0.get(&series.id) {
            Some(held) if *held != rule => Err(Error::Bad),
            Some(_) => Ok(()),
            None => {
                self.0.insert(series.id, rule);
                Ok(())
            }
        }
    }
}

/// An undo of a delete finds what the delete kept (for every item of the change) and has room to
/// put it all back.
fn restorable(a: &Agenda, change: &ChangeRecord) -> R<()> {
    if change.before != Fields::Whole {
        return Ok(());
    }
    let (mut tasks, mut events) = (0, 0);
    for leg in a.legs(change) {
        match a.kept_leg(change.id, leg.index).map(|k| k.item) {
            None => return Err(missing()),
            Some(KeptItem::Task(_)) => tasks += 1,
            Some(KeptItem::Event(_)) => events += 1,
        }
    }
    let slots = a.slots();
    limit(tasks, slots.tasks, Kind::Task)?;
    limit(events, slots.events, Kind::Event)
}

/// A series record: its rows are one series (the series of its first row, or of
/// its first deleted task when it only ends instances), an instance that is there already belongs
/// to it (a single task is never turned into one), every target of `delete` is one of its
/// instances, and the instances it adds fit the list once the deleted ones are gone.
fn series_ok(a: &Agenda, tasks: &[TaskRow], delete: &[u32]) -> R<()> {
    let of_task = |id: u32| {
        task_id(id)
            .ok()
            .and_then(|id| a.task(id))
            .map(|held| held.series.map(|s| s.id.get()))
    };
    let series = match tasks.first() {
        Some(row) => row.series.as_ref().ok_or(Error::Bad)?.id,
        None => delete
            .first()
            .and_then(|id| of_task(*id))
            .flatten()
            .ok_or(Error::Bad)?,
    };
    let mut ids = HashSet::new();
    let mut fresh = 0usize;
    for row in tasks {
        row.check()?;
        let same = row.series.as_ref().zip(tasks[0].series.as_ref());
        if same.is_none_or(|(a, b)| a != b) || !ids.insert(row.id) {
            return Err(Error::Bad);
        }
        match of_task(row.id) {
            Some(held) if held == Some(series) => {}
            Some(_) => return Err(Error::Bad),
            None => fresh += 1,
        }
        body_ok(a, &row.body, &Known::none())?;
    }
    let mut gone = HashSet::new();
    for id in delete {
        if ids.contains(id) || !gone.insert(*id) {
            return Err(Error::Bad);
        }
        match of_task(*id) {
            Some(held) if held == Some(series) => {}
            Some(_) => return Err(Error::Bad),
            None => return Err(missing()),
        }
    }
    limit(fresh, a.slots().tasks + delete.len(), Kind::Task)
}

fn has(found: bool) -> R<()> {
    if found {
        Ok(())
    } else {
        Err(missing())
    }
}

fn same_not(same: bool) -> R<()> {
    if same {
        Err(Error::Bad)
    } else {
        Ok(())
    }
}

/// Ids an outcome's own new rows add, so a task may name a project made in the same record.
struct Known {
    projects: HashSet<u32>,
    tags: HashSet<u32>,
    tasks: HashSet<u32>,
    events: HashSet<u32>,
}

impl Known {
    fn none() -> Known {
        Known {
            projects: HashSet::new(),
            tags: HashSet::new(),
            tasks: HashSet::new(),
            events: HashSet::new(),
        }
    }
}

fn body_ok(a: &Agenda, body: &super::wire::BodyRow, known: &Known) -> R<()> {
    let project = project_id(body.project_id)?;
    if a.project(project).is_none() && !known.projects.contains(&body.project_id) {
        return Err(missing());
    }
    for label in &body.labels {
        if a.tag(tag_id(*label)?).is_none() && !known.tags.contains(label) {
            return Err(missing());
        }
    }
    Ok(())
}

/// A project may go under a top-level project that is there (`Inbox` neither parent nor child),
/// and only if it has no sub-projects (`P_SUBPROJECT_DEPTH`).
fn parent_ok(a: &Agenda, id: ProjectId, parent: Option<u32>) -> R<()> {
    let Some(parent) = parent else {
        return Ok(());
    };
    let parent = project_id(parent)?;
    if parent == ProjectId::INBOX || a.children_of(id).next().is_some() {
        return Err(Error::Agenda(Model::Parent));
    }
    match a.parent_of(parent) {
        _ if a.project(parent).is_none() => Err(missing()),
        Some(_) => Err(Error::Agenda(Model::Parent)),
        None => Ok(()),
    }
}

/// New projects and tags: every id free, every name free (by the name key) and used once, the
/// ids they take noted in `known` for the rows that name them.
fn names_ok<'p, 't>(
    a: &Agenda,
    projects: impl Iterator<Item = R<Cow<'p, ProjectRow>>>,
    tags: impl Iterator<Item = R<Cow<'t, TagRow>>>,
    known: &mut Known,
) -> R<()> {
    // The names used so far are kept as numbers (`normalise::key_hash`): a name each would be a
    // small block of the internal heap per project and tag of an import.
    let mut keys = HashSet::new();
    let mut parents = Vec::new();
    for p in projects {
        let p = p?;
        p.check()?;
        let id = project_id(p.id)?;
        parents.extend(p.parent.map(|parent| (p.id, parent)));
        if a.project(id).is_some()
            || !known.projects.insert(p.id)
            || a.project_by_key(&normalise::key(&p.title)).is_some()
            || !keys.insert(normalise::key_hash(&p.title))
        {
            return Err(exists());
        }
        for alias in &p.aliases {
            if a.project_by_key(&normalise::key(alias)).is_some()
                || !keys.insert(normalise::key_hash(alias))
            {
                return Err(exists());
            }
        }
    }
    sub_projects_ok(a, &parents, known)?;
    let mut keys = HashSet::new();
    for t in tags {
        let t = t?;
        t.check()?;
        let id = tag_id(t.id)?;
        if a.tag(id).is_some()
            || !known.tags.insert(t.id)
            || a.tag_by_key(&normalise::key(&t.title)).is_some()
            || !keys.insert(normalise::key_hash(&t.title))
        {
            return Err(exists());
        }
    }
    Ok(())
}

/// The new projects with a parent: the parent is there or comes with the record, and is top-level
/// (the parent of a new row has none of its own; one that is there is checked against the agenda).
fn sub_projects_ok(a: &Agenda, parents: &[(u32, u32)], known: &Known) -> R<()> {
    for &(_, parent) in parents {
        let ours = known.projects.contains(&parent);
        let there = a.project(project_id(parent)?).is_some();
        if !ours && !there {
            return Err(missing());
        }
        let deep = if ours {
            parents.iter().any(|&(id, _)| id == parent)
        } else {
            a.parent_of(project_id(parent)?).is_some()
        };
        if deep {
            return Err(Error::Agenda(Model::Parent));
        }
    }
    Ok(())
}

/// The rows of a list held in a record as the iterator the checks above take.
fn borrowed<T: Clone>(rows: &[T]) -> impl Iterator<Item = R<Cow<'_, T>>> {
    rows.iter().map(|r| Ok(Cow::Borrowed(r)))
}

/// The rows of a packed list, each made again as the check reaches it.
fn unpacked<T: Serialize + DeserializeOwned + Clone>(
    rows: &Packed<T>,
) -> impl Iterator<Item = R<Cow<'_, T>>> {
    rows.iter().map(|r| Ok(Cow::Owned(r?)))
}

/// Every row new, every name free, every target there, every limit kept: all or none.
fn outcome_ok(a: &Agenda, o: &Outcome) -> R<()> {
    let slots = a.slots();
    let mut known = Known::none();
    names_ok(a, borrowed(&o.projects), borrowed(&o.tags), &mut known)?;
    for t in &o.tasks {
        t.check()?;
        if a.task(task_id(t.id)?).is_some() || !known.tasks.insert(t.id) {
            return Err(exists());
        }
    }
    for e in &o.events {
        e.check()?;
        if a.event(event_id(e.id)?).is_some() || !known.events.insert(e.id) {
            return Err(exists());
        }
    }
    for t in &o.tasks {
        body_ok(a, &t.body, &known)?;
    }
    limit(o.projects.len(), slots.projects, Kind::Project)?;
    limit(o.tags.len(), slots.tags, Kind::Tag)?;
    limit(o.tasks.len(), slots.tasks, Kind::Task)?;
    limit(o.events.len(), slots.events, Kind::Event)?;
    let mut changes = HashSet::new();
    for c in &o.changes {
        c.check()?;
        if a.change(change_id(c.id)?).is_some() || !changes.insert(c.id) {
            return Err(exists());
        }
        change_ok(a, c, &known)?;
    }
    let mut questions = HashSet::new();
    for q in &o.questions {
        q.check()?;
        if a.question(question_id(q.id)?).is_some() || !questions.insert(q.id) {
            return Err(exists());
        }
    }
    o.notes.iter().try_for_each(|n| super::import::text_fits(n))
}

/// An answer's reminders go to items that exist, each item's list within `REMINDERS_MAX`, the
/// way the check of a round-1 answer holds them.
fn reminders_ok(a: &Agenda, o: &Outcome) -> R<()> {
    let mut added: Vec<ItemRef> = Vec::new();
    for add in &o.reminders {
        add.check()?;
        let target = item(add.item)?;
        let held = match target {
            ItemRef::Task(id) => a.task(id).map(|t| t.body.reminders.len()),
            ItemRef::Event(id) => a.event(id).map(|e| e.reminders.len()),
        };
        let held = held.ok_or_else(missing)?;
        added.push(target);
        let after = held + added.iter().filter(|i| **i == target).count();
        if after > REMINDERS_MAX {
            return Err(Error::Bad);
        }
    }
    Ok(())
}

fn limit(new: usize, left: usize, kind: Kind) -> R<()> {
    if new > left {
        Err(full(kind))
    } else {
        Ok(())
    }
}

/// The change targets items that are there, with fields of the kind it says, each item once (its
/// own and the `more` rows). A delete's `before` is the whole item it names; the item must be there
/// already, not made by the same record.
fn change_ok(a: &Agenda, c: &ChangeRow, known: &Known) -> R<()> {
    leg_ok(a, c.kind, c.item, &c.before, &c.after, known)?;
    let mut seen = vec![c.item];
    for more in &c.more {
        if seen.contains(&more.item) {
            return Err(Error::Bad);
        }
        seen.push(more.item);
        // a reschedule of a task and an event is one change: a further leg
        // takes the kind of the item it moves
        let kind = match (c.kind, more.item) {
            (ChangeKindRow::RescheduleTask | ChangeKindRow::RescheduleEvent, ItemRow::Task(_)) => {
                ChangeKindRow::RescheduleTask
            }
            (ChangeKindRow::RescheduleTask | ChangeKindRow::RescheduleEvent, ItemRow::Event(_)) => {
                ChangeKindRow::RescheduleEvent
            }
            (kind, _) => kind,
        };
        leg_ok(a, kind, more.item, &more.before, &more.after, known)?;
    }
    Ok(())
}

fn leg_ok(
    a: &Agenda,
    kind: ChangeKindRow,
    target: ItemRow,
    before: &FieldsRow,
    after: &FieldsRow,
    known: &Known,
) -> R<()> {
    let live = match target {
        ItemRow::Task(raw) => a.task(task_id(raw)?).is_some(),
        ItemRow::Event(raw) => a.event(event_id(raw)?).is_some(),
    };
    let made_here = match target {
        ItemRow::Task(raw) => known.tasks.contains(&raw),
        ItemRow::Event(raw) => known.events.contains(&raw),
    };
    has(live || (made_here && kind != ChangeKindRow::Delete))?;
    let fitting = match (kind, target, before, after) {
        (
            ChangeKindRow::Done | ChangeKindRow::Reopen,
            ItemRow::Task(_),
            FieldsRow::Done { .. },
            FieldsRow::Done { .. },
        )
        | (ChangeKindRow::RescheduleTask, ItemRow::Task(_), FieldsRow::Due(_), FieldsRow::Due(_))
        | (
            ChangeKindRow::RescheduleEvent,
            ItemRow::Event(_),
            FieldsRow::Span { .. },
            FieldsRow::Span { .. },
        ) => true,
        (ChangeKindRow::Delete, item, FieldsRow::Whole(whole), FieldsRow::Gone(true)) => {
            match (item, &**whole) {
                (ItemRow::Task(raw), WholeRow::Task(t)) => t.id == raw,
                (ItemRow::Event(raw), WholeRow::Event(e)) => e.id == raw,
                _ => false,
            }
        }
        _ => false,
    };
    if fitting {
        Ok(())
    } else {
        Err(Error::Bad)
    }
}
