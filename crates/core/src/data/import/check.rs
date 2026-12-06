// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The check of a parsed data file: shapes, the organiser's limits,
//! dates, unique ids, whole series, project and tag references, a project's other names and parent,
//! the external reference's limit.
//! One pass over what was read; the first fault ends it, and nothing is changed anywhere.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::settings::{self, ImportSettings};
use super::{At, DataFile, Fault, ImportError, ProjectIn};
use crate::agenda::model::{EventId, QuestionId, SeriesId, TaskId, REMINDERS_MAX};
use crate::data::export::KIND;
use crate::date::{CivilDate, Clock};
use crate::normalise;
use crate::outlet::wire::text::parse_utc;
use crate::outlet::wire::{
    EventRecord, ItemKind, ItemRef, ItemSource, QuestionRecord, Reminder, ReminderState, Rule,
    TaskRecord, When,
};
use crate::packed::{Packed, Unpackable};
use crate::params::{
    K_NAME_MAX, K_OUT_FORMAT, K_TEXT_MAX, P_ALIASES_MAX, P_CAPACITY, P_EXT_REF_MAX, P_QST_MAX,
    P_REPEAT_MAX,
};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

type Check<T> = Result<T, Fault>;

/// A task that passed, with where its project and tags are in the file's lists (the plan turns the
/// indices into ids). The record is as read, its title trimmed and an empty reference gone.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedTask {
    pub record: TaskRecord,
    /// The task's project in [`Checked::projects`]; `None` is the Inbox.
    pub project: Option<usize>,
    /// Its tags in [`Checked::tags`], in the order the file names them, each once.
    pub tags: Vec<usize>,
}

/// What the file holds, or what a plan adds or replaces, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub tasks: usize,
    pub events: usize,
    pub projects: usize,
    pub tags: usize,
    pub questions: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.tasks + self.events + self.projects + self.tags + self.questions
    }
}

/// A data file that passed [`check`]: everything in it can be merged or restored.
///
/// Every list is [`Packed`]: the records are kept as text in one buffer each and made again
/// one at a time (`get`, `iter`), so the file's size in small blocks of the internal heap is the same
/// for ten tasks and for two thousand.
#[derive(Clone, PartialEq)]
pub struct Checked {
    /// The exporting device's name (the merge compares it with this device's).
    pub device: String,
    pub exported: Option<UnixSecs>,
    pub settings: ImportSettings,
    /// In the file's order, names trimmed; never the Inbox.
    pub projects: Packed<ProjectIn>,
    /// In the file's order, names trimmed.
    pub tags: Packed<String>,
    pub tasks: Packed<CheckedTask>,
    pub events: Packed<EventRecord>,
    /// The waiting questions of the file; the memos they ask about are not in the file.
    pub questions: Packed<QuestionRecord>,
}

impl fmt::Debug for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Checked")
    }
}

impl Checked {
    pub fn counts(&self) -> Counts {
        Counts {
            tasks: self.tasks.len(),
            events: self.events.len(),
            projects: self.projects.len(),
            tags: self.tags.len(),
            questions: self.questions.len(),
        }
    }
}

fn item(at: At) -> impl Fn(Fault) -> ImportError {
    move |fault| ImportError::Item { at, fault }
}

fn text_ok(text: &str, max: usize) -> Check<()> {
    if text.chars().count() > max {
        return Err(Fault::TextLong { max });
    }
    Ok(())
}

fn title_ok(title: &str) -> Check<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Fault::TitleEmpty);
    }
    text_ok(title, K_TEXT_MAX)?;
    Ok(title.to_owned())
}

fn name_ok(name: &str) -> Check<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Fault::TitleEmpty);
    }
    text_ok(name, K_NAME_MAX)?;
    Ok(name.to_owned())
}

fn instant_ok(text: &str) -> Check<UnixSecs> {
    parse_utc(text).ok_or(Fault::Instant)
}

fn moment_ok(date: &str, time: Option<&str>) -> Check<(CivilDate, Option<Clock>)> {
    let date = CivilDate::parse(date).ok_or(Fault::Date)?;
    let clock = time
        .map(|t| Clock::parse(t).ok_or(Fault::Time))
        .transpose()?;
    Ok((date, clock))
}

fn when_ok(when: &When) -> Check<(CivilDate, Option<Clock>)> {
    if when.zone.is_empty() {
        return Err(Fault::Date);
    }
    text_ok(&when.zone, K_NAME_MAX)?;
    moment_ok(&when.date, when.time.as_deref())
}

fn reminders_ok(reminders: &[Reminder]) -> Check<()> {
    if reminders.len() > REMINDERS_MAX {
        return Err(Fault::Reminder);
    }
    for reminder in reminders {
        match (&reminder.at, reminder.before) {
            (Some(at), None) => {
                let (_, clock) = when_ok(at)?;
                if clock.is_none() {
                    return Err(Fault::Reminder);
                }
            }
            (None, Some(_)) => {}
            _ => return Err(Fault::Reminder),
        }
        let snoozed = reminder.state == ReminderState::Snoozed;
        match (&reminder.until, snoozed) {
            (Some(until), true) => drop(instant_ok(until)?),
            (None, false) => {}
            _ => return Err(Fault::Reminder),
        }
    }
    Ok(())
}

fn reference_ok(reference: &mut Option<String>) -> Check<()> {
    if reference.as_deref() == Some("") {
        *reference = None;
    }
    match reference {
        Some(r) if r.len() > P_EXT_REF_MAX => Err(Fault::Reference { max: P_EXT_REF_MAX }),
        _ => Ok(()),
    }
}

fn source_ok(source: &ItemSource) -> Check<()> {
    match source {
        ItemSource::Memo { memo } if *memo == 0 || RecordingId::new(*memo).is_none() => {
            Err(Fault::Link)
        }
        _ => Ok(()),
    }
}

fn rule_ok(rule: &Rule) -> Check<()> {
    let fine = match rule {
        Rule::Days { n } | Rule::Weeks { n, .. } => *n >= 1,
        Rule::MonthDay { day } => (1..=31).contains(day),
    };
    if fine {
        Ok(())
    } else {
        Err(Fault::SeriesRule)
    }
}

/// What the names of the file resolve to: the name key (as `normalise::key_hash`) to the index.
/// The lists are asked once more on a hit, so that two keys that shared a number could never
/// send a task to the wrong project or tag.
struct Names<'a> {
    projects: HashMap<u64, usize>,
    tags: HashMap<u64, usize>,
    project_list: &'a Packed<ProjectIn>,
    tag_list: &'a Packed<String>,
}

impl Names<'_> {
    fn project(&self, name: &str) -> Check<Option<usize>> {
        let key = normalise::key(name);
        if key == "inbox" {
            return Ok(None);
        }
        let at = *self
            .projects
            .get(&normalise::key_hash(name))
            .ok_or(Fault::UnknownProject)?;
        match self.project_list.get(at) {
            Ok(held) if normalise::key(&held.name) == key => Ok(Some(at)),
            _ => Err(Fault::UnknownProject),
        }
    }

    fn tags(&self, names: &[String]) -> Check<Vec<usize>> {
        let mut found = Vec::new();
        for name in names {
            let at = *self
                .tags
                .get(&normalise::key_hash(name))
                .ok_or(Fault::UnknownTag)?;
            match self.tag_list.get(at) {
                Ok(held) if normalise::key(&held) == normalise::key(name) => {}
                _ => return Err(Fault::UnknownTag),
            }
            if !found.contains(&at) {
                found.push(at);
            }
        }
        Ok(found)
    }
}

/// A number for a repeat rule, so that the series seen can be kept as `(number, count)`: a weekly
/// rule owns a list, and a series for each of two thousand tasks would be that many small blocks.
/// The weekdays count in the order the file gives them (the rule `==` compares them so).
fn rule_number(rule: &Rule) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match rule {
        Rule::Days { n } => (0u8, *n).hash(&mut hasher),
        Rule::Weeks { n, weekdays } => {
            (1u8, *n).hash(&mut hasher);
            weekdays.iter().for_each(|d| (*d as u8).hash(&mut hasher));
        }
        Rule::MonthDay { day } => (2u8, *day).hash(&mut hasher),
    }
    hasher.finish()
}

/// The series seen so far: the rule of each and how many tasks hold it.
#[derive(Default)]
struct SeriesSeen(HashMap<u32, (u64, usize)>);

impl SeriesSeen {
    fn add(&mut self, task: &TaskRecord) -> Check<()> {
        let Some(series) = &task.series else {
            return Ok(());
        };
        if SeriesId::new(series.id).is_none() {
            return Err(Fault::Id);
        }
        rule_ok(&series.rule)?;
        let number = rule_number(&series.rule);
        let (rule, count) = self.0.entry(series.id).or_insert((number, 0));
        if *rule != number {
            return Err(Fault::SeriesMismatch);
        }
        *count += 1;
        if *count > P_REPEAT_MAX {
            return Err(Fault::SeriesLong { max: P_REPEAT_MAX });
        }
        Ok(())
    }
}

/// The task as judged: its project and tags in the file's lists. The record is tidied in place.
fn task_ok(task: &mut TaskRecord, names: &Names<'_>) -> Check<(Option<usize>, Vec<usize>)> {
    TaskId::new(task.id).ok_or(Fault::Id)?;
    task.title = title_ok(&task.title)?;
    text_ok(&task.description, K_TEXT_MAX)?;
    text_ok(&task.date_phrase, K_TEXT_MAX)?;
    if task.priority > 5 {
        return Err(Fault::Priority);
    }
    if let Some(due) = &task.due {
        when_ok(due)?;
    }
    for stamp in [
        Some(&task.created),
        Some(&task.changed),
        task.done_at.as_ref(),
    ] {
        stamp.map(|s| instant_ok(s)).transpose()?;
    }
    reminders_ok(&task.reminders)?;
    reference_ok(&mut task.reference)?;
    source_ok(&task.source)?;
    Ok((names.project(&task.project)?, names.tags(&task.tags)?))
}

/// An end is after the start; no end needs no start.
fn end_ok(event: &EventRecord) -> Check<()> {
    use crate::outlet::wire::End;
    let start = event.start.as_ref().map(when_ok).transpose()?;
    let key =
        |date: CivilDate, clock: Option<Clock>| (date.days(), clock.map_or(0, Clock::secs_of_day));
    match (&event.end, start) {
        (None, _) => Ok(()),
        (Some(_), None) => Err(Fault::End),
        (Some(End::Minutes(minutes)), Some(_)) => (*minutes > 0).then_some(()).ok_or(Fault::End),
        (Some(End::Until { date, time }), Some((from, clock))) => {
            let (until, at) = moment_ok(date, time.as_deref())?;
            if key(until, at) <= key(from, clock) {
                return Err(Fault::End);
            }
            Ok(())
        }
    }
}

fn event_ok(event: &mut EventRecord) -> Check<()> {
    EventId::new(event.id).ok_or(Fault::Id)?;
    event.title = title_ok(&event.title)?;
    text_ok(&event.place, K_TEXT_MAX)?;
    text_ok(&event.notes, K_TEXT_MAX)?;
    text_ok(&event.date_phrase, K_TEXT_MAX)?;
    for person in &event.people {
        text_ok(person, K_NAME_MAX)?;
    }
    end_ok(event)?;
    for stamp in [&event.created, &event.changed] {
        instant_ok(stamp)?;
    }
    reminders_ok(&event.reminders)?;
    reference_ok(&mut event.reference)?;
    source_ok(&event.source)
}

fn question_ok(
    question: &QuestionRecord,
    tasks: &HashSet<u32>,
    events: &HashSet<u32>,
) -> Check<()> {
    QuestionId::new(question.id).ok_or(Fault::Id)?;
    if question.memo == 0 || RecordingId::new(question.memo).is_none() {
        return Err(Fault::Link);
    }
    text_ok(&question.text, K_TEXT_MAX)?;
    text_ok(&question.pending.phrase, K_TEXT_MAX)?;
    instant_ok(&question.asked)?;
    question.moment.as_deref().map(instant_ok).transpose()?;
    let exists = |at: &ItemRef| match at.kind {
        ItemKind::Task => tasks.contains(&at.id),
        ItemKind::Event => events.contains(&at.id),
    };
    let mut linked = question.candidates.iter().chain(&question.pending.item);
    if linked.all(exists) {
        Ok(())
    } else {
        Err(Fault::Link)
    }
}

/// Fails on a number of items above what the device holds.
fn room(count: usize, what: &'static str, max: usize) -> Result<(), ImportError> {
    if count > max {
        return Err(ImportError::TooMany { what, max });
    }
    Ok(())
}

/// Takes the unique names of a list in order, trimmed, with their name keys as numbers
/// (`normalise::key_hash`: a map of the keys themselves would be a small block of memory per name).
fn names_of(
    items: impl Iterator<Item = Result<String, Unpackable>>,
    at: fn(usize) -> At,
    inbox_is_fault: bool,
) -> Result<(Packed<String>, HashMap<u64, usize>), ImportError> {
    let (mut names, mut keys) = (Packed::new(), HashMap::new());
    for (n, name) in items.enumerate() {
        let here = item(at(n + 1));
        let name = name_ok(&name?).map_err(&here)?;
        if inbox_is_fault && normalise::key(&name) == "inbox" {
            return Err(here(Fault::Inbox));
        }
        if keys.insert(normalise::key_hash(&name), n).is_some() {
            return Err(here(Fault::DuplicateName));
        }
        names.push(&name)?;
    }
    Ok((names, keys))
}

/// A project's other names and parent as the file gives them, tidied: trimmed, none empty, none
/// repeated, at most `P_ALIASES_MAX`. What needs the other
/// projects of the file is [`links_ok`].
fn project_ok(p: &mut ProjectIn) -> Check<()> {
    if p.aliases.len() > P_ALIASES_MAX {
        return Err(Fault::Aliases);
    }
    let mut keys = HashSet::new();
    for alias in &mut p.aliases {
        *alias = name_ok(alias)?;
        if !keys.insert(normalise::key(alias)) {
            return Err(Fault::Aliases);
        }
    }
    if let Some(parent) = &mut p.parent {
        *parent = name_ok(parent).map_err(|_| Fault::Parent)?;
    }
    Ok(())
}

/// The projects against each other: an alias is no project's name and no other alias, `Inbox`
/// included, and a parent is a project of the file at the top level, not the project itself
/// (one level, `P_SUBPROJECT_DEPTH`). Names go by the name key, as a task's project does.
fn links_ok(list: &Packed<ProjectIn>) -> Result<(), ImportError> {
    let mut taken = HashSet::new();
    let mut parents = Vec::new();
    let mut at = HashMap::new();
    for (n, p) in list.iter().enumerate() {
        let key = normalise::key(&p?.name);
        taken.insert(key.clone());
        at.insert(key, n);
    }
    for (n, p) in list.iter().enumerate() {
        let (p, here) = (p?, item(At::Project(n + 1)));
        for alias in &p.aliases {
            let key = normalise::key(alias);
            if key == "inbox" || !taken.insert(key) {
                return Err(here(Fault::Aliases));
            }
        }
        let parent = p.parent.as_ref().map(|name| {
            let found = at.get(&normalise::key(name)).copied();
            found.filter(|found| *found != n).ok_or(Fault::Parent)
        });
        parents.push(parent.transpose().map_err(&here)?);
    }
    for (n, parent) in parents.iter().enumerate() {
        let deep = parent.is_some_and(|parent| parents[parent].is_some());
        if deep {
            return Err(item(At::Project(n + 1))(Fault::Parent));
        }
    }
    Ok(())
}

/// Judges a parsed file. The order is the message's: format and kind first (a newer file's shapes
/// are not ours), then the limits, then each item.
pub fn check(file: DataFile) -> Result<Checked, ImportError> {
    if file.format > u64::from(K_OUT_FORMAT) {
        return Err(ImportError::Newer(file.format));
    }
    if file.format == 0 || file.kind != KIND {
        return Err(ImportError::NotData);
    }
    let agenda = file.agenda.ok_or(ImportError::Missing("agenda"))?;
    let (Some(tasks), Some(events), Some(projects), Some(tags)) =
        (agenda.tasks, agenda.events, agenda.projects, agenda.tags)
    else {
        return Err(ImportError::Missing("agenda"));
    };
    let (tasks, events) = (tasks.0, events.0);
    let questions = agenda.questions.map_or_else(Packed::new, |q| q.0);
    room(tasks.len(), "tasks", P_CAPACITY.tasks as usize)?;
    room(events.len(), "events", P_CAPACITY.events as usize)?;
    room(projects.0.len(), "projects", P_CAPACITY.projects as usize)?;
    room(tags.0.len(), "tags", P_CAPACITY.tags as usize)?;
    room(questions.len(), "questions", P_QST_MAX)?;
    let settings = file
        .settings
        .map_or_else(|| Ok(ImportSettings::default()), settings::check)?;

    let (project_names, project_keys) = names_of(
        projects.0.iter().map(|p| p.map(|p| p.name)),
        At::Project,
        true,
    )?;
    let (tag_names, tag_keys) = names_of(tags.0.iter().map(|t| t.map(|t| t.name)), At::Tag, false)?;
    let mut checked_projects = Packed::new();
    for (n, (p, name)) in projects.0.iter().zip(project_names.iter()).enumerate() {
        let mut p: ProjectIn = p?;
        let here = item(At::Project(n + 1));
        text_ok(&p.description, K_TEXT_MAX).map_err(&here)?;
        project_ok(&mut p).map_err(here)?;
        checked_projects.push(&ProjectIn { name: name?, ..p })?;
    }
    links_ok(&checked_projects)?;
    let names = Names {
        projects: project_keys,
        tags: tag_keys,
        project_list: &checked_projects,
        tag_list: &tag_names,
    };

    let (mut task_ids, mut series) = (HashSet::new(), SeriesSeen::default());
    let mut checked_tasks = Packed::new();
    for task in tasks.iter() {
        let mut task = task?;
        let here = item(At::Task(task.id));
        if !task_ids.insert(task.id) {
            return Err(here(Fault::DuplicateId));
        }
        let (project, tags) = task_ok(&mut task, &names).map_err(&here)?;
        series.add(&task).map_err(here)?;
        checked_tasks.push(&CheckedTask {
            record: task,
            project,
            tags,
        })?;
    }
    let mut event_ids = HashSet::new();
    let mut checked_events = Packed::new();
    for event in events.iter() {
        let mut event = event?;
        let here = item(At::Event(event.id));
        if !event_ids.insert(event.id) {
            return Err(here(Fault::DuplicateId));
        }
        event_ok(&mut event).map_err(here)?;
        checked_events.push(&event)?;
    }
    let mut question_ids = HashSet::new();
    for question in questions.iter() {
        let question = question?;
        let here = item(At::Question(question.id));
        if !question_ids.insert(question.id) {
            return Err(here(Fault::DuplicateId));
        }
        question_ok(&question, &task_ids, &event_ids).map_err(here)?;
    }
    Ok(Checked {
        device: file.device,
        exported: file.exported.as_deref().and_then(parse_utc),
        settings,
        projects: checked_projects,
        tags: tag_names,
        tasks: checked_tasks,
        events: checked_events,
        questions,
    })
}
