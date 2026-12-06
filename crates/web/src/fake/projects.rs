// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's projects and tags: the catalogue the task form offers, the
//! cards and chips with their counts, and the edits with the journal's rules (`Inbox` stays, a
//! name matching another by `normalise::key` is refused, a merge moves what carries the name).
//! A test puts them in with [`FakeBackend::add_project`] and [`FakeBackend::add_tag`]; the rules
//! are the application's (`journal::validate` and `apply`), kept small.
//!
//! Also `touch_project`, `touch_tag`, `set_project_edits_fail`; rename, merge and delete follow the
//! tasks' and the memos' results.

use nota_core::agenda::model::{ProjectId, TagId};
use nota_core::normalise;
use nota_core::params::{K_NAME_MAX, K_TEXT_MAX, P_ALIASES_MAX};
use nota_core::settings::Invalid;
use nota_core::time::UnixSecs;

use super::{FakeBackend, State};
use crate::backend::{Choice, EditOutcome, MemoFilter, ProjectCard, ProjectEdit, TagChip, TagEdit};

#[derive(Debug, Clone)]
struct FakeProject {
    id: u32,
    title: String,
    description: String,
    aliases: Vec<String>,
    parent: Option<u32>,
    archived: bool,
    changed: UnixSecs,
}

#[derive(Debug, Clone)]
struct FakeTag {
    id: u32,
    title: String,
    changed: UnixSecs,
}

/// What a fake device knows of the projects and tags; the tasks and the memos' results refer to
/// them by id and by name.
#[derive(Debug)]
pub(super) struct ProjectFake {
    projects: Vec<FakeProject>,
    tags: Vec<FakeTag>,
    next_project: u32,
    next_tag: u32,
    /// Edits that reached the device, accepted or not.
    writes: u32,
    /// The device takes no edit: every one answers a bare failure.
    fail: bool,
}

impl Default for ProjectFake {
    fn default() -> ProjectFake {
        ProjectFake {
            projects: vec![FakeProject {
                id: ProjectId::INBOX.get(),
                title: "Inbox".to_string(),
                description: String::new(),
                aliases: Vec::new(),
                parent: None,
                archived: false,
                changed: UnixSecs::new(0),
            }],
            tags: Vec::new(),
            next_project: ProjectId::INBOX.get() + 1,
            next_tag: 1,
            writes: 0,
            fail: false,
        }
    }
}

impl ProjectFake {
    pub(super) fn project_title(&self, id: u32) -> &str {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .map_or("", |project| project.title.as_str())
    }

    pub(super) fn tag_title(&self, id: u32) -> &str {
        self.tags
            .iter()
            .find(|tag| tag.id == id)
            .map_or("", |tag| tag.title.as_str())
    }

    pub(super) fn knows_project(&self, id: u32) -> bool {
        self.projects.iter().any(|project| project.id == id)
    }

    pub(super) fn knows_tag(&self, id: u32) -> bool {
        self.tags.iter().any(|tag| tag.id == id)
    }

    /// What the task form's selects offer, `Inbox` first.
    pub(super) fn projects_offered(&self) -> Vec<Choice> {
        self.projects
            .iter()
            .map(|project| Choice {
                id: project.id,
                title: project.title.clone(),
                archived: project.archived,
            })
            .collect()
    }

    pub(super) fn tags_offered(&self) -> Vec<Choice> {
        self.tags
            .iter()
            .map(|tag| Choice {
                id: tag.id,
                title: tag.title.clone(),
                archived: false,
            })
            .collect()
    }

    /// The project whose name, or else whose alias, is `key` (the journal's one namespace).
    fn project_with_key(&self, key: &str) -> Option<u32> {
        let named = |project: &&FakeProject| normalise::key(&project.title) == key;
        let aliased = |project: &&FakeProject| {
            project
                .aliases
                .iter()
                .any(|alias| normalise::key(alias) == key)
        };
        let found = self.projects.iter().find(named);
        found
            .or_else(|| self.projects.iter().find(aliased))
            .map(|project| project.id)
    }

    fn tag_with_key(&self, key: &str) -> Option<u32> {
        self.tags
            .iter()
            .find(|tag| normalise::key(&tag.title) == key)
            .map(|tag| tag.id)
    }
}

/// The application's check of a name: not empty, at most `K_NAME_MAX` characters (the trimmed
/// name is what is kept).
fn checked_name(title: &str) -> Result<String, Invalid> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Invalid::TitleEmpty);
    }
    let chars = title.chars().count();
    if chars > K_NAME_MAX {
        return Err(Invalid::TextLong {
            chars,
            max: K_NAME_MAX,
        });
    }
    Ok(title.to_string())
}

fn checked_description(text: &str) -> Result<(), Invalid> {
    let chars = text.chars().count();
    if chars > K_TEXT_MAX {
        return Err(Invalid::TextLong {
            chars,
            max: K_TEXT_MAX,
        });
    }
    Ok(())
}

impl State {
    fn project_card(&self, project: &FakeProject) -> ProjectCard {
        let (open, done) = self.tasks_in_project(project.id);
        let memos = self.filtered(&MemoFilter {
            project: Some(project.title.clone()),
            ..MemoFilter::default()
        });
        ProjectCard {
            id: ProjectId::new(project.id).unwrap_or(ProjectId::INBOX),
            title: project.title.clone(),
            description: project.description.clone(),
            aliases: project.aliases.clone(),
            parent: project.parent.and_then(ProjectId::new),
            archived: project.archived,
            open,
            done,
            memos: u32::try_from(memos.len()).unwrap_or(u32::MAX),
            changed: project.changed,
        }
    }

    fn tag_chip(&self, tag: &FakeTag) -> Option<TagChip> {
        let memos = self.filtered(&MemoFilter {
            tag: Some(tag.title.clone()),
            ..MemoFilter::default()
        });
        Some(TagChip {
            id: TagId::new(tag.id)?,
            title: tag.title.clone(),
            memos: u32::try_from(memos.len()).unwrap_or(u32::MAX),
            tasks: self.tasks_with_tag(tag.id),
            changed: tag.changed,
        })
    }

    pub(super) fn projects(&self) -> Vec<ProjectCard> {
        self.projects
            .projects
            .iter()
            .map(|project| self.project_card(project))
            .collect()
    }

    pub(super) fn project(&self, id: ProjectId) -> Option<ProjectCard> {
        let project = self.projects.projects.iter().find(|p| p.id == id.get())?;
        Some(self.project_card(project))
    }

    pub(super) fn tags(&self) -> Vec<TagChip> {
        let mut chips: Vec<TagChip> = self
            .projects
            .tags
            .iter()
            .filter_map(|tag| self.tag_chip(tag))
            .collect();
        chips.sort_by_key(TagChip::key);
        chips
    }

    pub(super) fn tag(&self, name: &str) -> Option<TagChip> {
        let id = self.projects.tag_with_key(&normalise::key(name))?;
        let tag = self.projects.tags.iter().find(|tag| tag.id == id)?;
        self.tag_chip(tag)
    }

    // --- projects --------------------------------------------------------------------------

    pub(super) fn edit_project(&mut self, edit: ProjectEdit) -> EditOutcome {
        self.projects.writes += 1;
        if self.projects.fail {
            return EditOutcome::Failed;
        }
        match edit {
            ProjectEdit::New { title, description } => self.new_project(&title, &description),
            ProjectEdit::Rename {
                id,
                seen,
                title,
                description,
            } => self.rename_project(id, seen, &title, &description),
            ProjectEdit::Archive { id, seen, archived } => self.archive_project(id, seen, archived),
            ProjectEdit::Merge {
                id,
                seen,
                into,
                alias,
            } => self.merge_project(id, seen, into, alias),
            ProjectEdit::AddAlias { id, seen, alias } => self.add_alias(id, seen, &alias),
            ProjectEdit::RemoveAlias { id, seen, alias } => self.remove_alias(id, seen, &alias),
            ProjectEdit::SetParent { id, seen, parent } => self.set_parent(id, seen, parent),
            ProjectEdit::Delete { id, seen } => self.delete_project(id, seen),
        }
    }

    /// The project at the stamp the request saw, or why not.
    fn seen_project(&self, id: ProjectId, seen: UnixSecs) -> Result<(), EditOutcome> {
        match self.projects.projects.iter().find(|p| p.id == id.get()) {
            None => Err(EditOutcome::Gone),
            Some(project) if project.changed != seen => Err(EditOutcome::ChangedSince),
            Some(_) => Ok(()),
        }
    }

    fn new_project(&mut self, title: &str, description: &str) -> EditOutcome {
        let title = match checked_name(title) {
            Ok(title) => title,
            Err(reason) => return EditOutcome::Invalid(reason),
        };
        if let Err(reason) = checked_description(description) {
            return EditOutcome::Invalid(reason);
        }
        if self
            .projects
            .project_with_key(&normalise::key(&title))
            .is_some()
        {
            return EditOutcome::Failed;
        }
        let id = self.projects.next_project;
        self.projects.next_project += 1;
        let changed = self.stamp(None);
        self.projects.projects.push(FakeProject {
            id,
            title,
            description: description.to_string(),
            aliases: Vec::new(),
            parent: None,
            archived: false,
            changed,
        });
        EditOutcome::Saved
    }

    fn rename_project(
        &mut self,
        id: ProjectId,
        seen: UnixSecs,
        title: &str,
        description: &str,
    ) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        let title = match checked_name(title) {
            Ok(title) => title,
            Err(reason) => return EditOutcome::Invalid(reason),
        };
        if let Err(reason) = checked_description(description) {
            return EditOutcome::Invalid(reason);
        }
        let key = normalise::key(&title);
        if id == ProjectId::INBOX && key != "inbox" {
            return EditOutcome::Failed;
        }
        if self
            .projects
            .project_with_key(&key)
            .is_some_and(|other| other != id.get())
        {
            return EditOutcome::Failed;
        }
        let stamp = self.stamp(Some(seen));
        let Some(at) = self.projects.projects.iter().position(|p| p.id == id.get()) else {
            return EditOutcome::Gone;
        };
        let old = std::mem::replace(&mut self.projects.projects[at].title, title.clone());
        self.org
            .rename_in_results(false, &normalise::key(&old), Some(&title));
        let project = &mut self.projects.projects[at];
        project.description = description.to_string();
        project.aliases.retain(|alias| normalise::key(alias) != key);
        project.changed = stamp;
        EditOutcome::Saved
    }

    fn archive_project(&mut self, id: ProjectId, seen: UnixSecs, archived: bool) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        if id == ProjectId::INBOX && archived {
            return EditOutcome::Failed;
        }
        let stamp = self.stamp(Some(seen));
        let cascade = archived
            && self
                .projects
                .projects
                .iter()
                .any(|p| p.id == id.get() && !p.archived);
        for project in self.projects.projects.iter_mut() {
            if project.id == id.get() {
                project.archived = archived;
                project.changed = stamp;
            } else if cascade && project.parent == Some(id.get()) && !project.archived {
                (project.archived, project.changed) = (true, stamp);
            }
        }
        EditOutcome::Saved
    }

    /// A project under a parent or out again: the application's rules (one level, `Inbox`
    /// neither side, a parent that is not archived), kept small.
    fn set_parent(
        &mut self,
        id: ProjectId,
        seen: UnixSecs,
        parent: Option<ProjectId>,
    ) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        let find = |n: u32| self.projects.projects.iter().find(|p| p.id == n);
        if id == ProjectId::INBOX
            || find(id.get()).is_some_and(|p| p.parent == parent.map(ProjectId::get))
        {
            return if id == ProjectId::INBOX {
                EditOutcome::Failed
            } else {
                EditOutcome::Saved
            };
        }
        if let Some(parent) = parent {
            let fine = find(parent.get()).is_some_and(|p| p.parent.is_none() && !p.archived)
                && parent != id
                && parent != ProjectId::INBOX
                && !self
                    .projects
                    .projects
                    .iter()
                    .any(|p| p.parent == Some(id.get()));
            if !fine {
                return EditOutcome::Failed;
            }
        }
        let stamp = self.stamp(Some(seen));
        if let Some(project) = self.projects.projects.iter_mut().find(|p| p.id == id.get()) {
            project.parent = parent.map(ProjectId::get);
            project.changed = stamp;
        }
        EditOutcome::Saved
    }

    fn merge_project(
        &mut self,
        id: ProjectId,
        seen: UnixSecs,
        into: ProjectId,
        alias: bool,
    ) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        if id == ProjectId::INBOX || id == into {
            return EditOutcome::Failed;
        }
        let Some(target) = self.projects.projects.iter().find(|p| p.id == into.get()) else {
            return EditOutcome::Gone;
        };
        if target.archived {
            return EditOutcome::Failed;
        }
        let target_title = target.title.clone();
        let old = self.projects.project_title(id.get()).to_string();
        self.move_tasks(id.get(), into.get());
        self.org
            .rename_in_results(false, &normalise::key(&old), Some(&target_title));
        let gone = self.projects.projects.iter().position(|p| p.id == id.get());
        let gone = gone.map(|at| self.projects.projects.remove(at));
        self.lift_children(id);
        let kept = gone
            .filter(|_| alias)
            .map(|p| [vec![p.title], p.aliases].concat());
        let stamp = self.stamp(None);
        if let Some(target) = self
            .projects
            .projects
            .iter_mut()
            .find(|p| p.id == into.get())
        {
            let room = P_ALIASES_MAX.saturating_sub(target.aliases.len());
            let names = kept.unwrap_or_default();
            if room > 0 && !names.is_empty() {
                target.aliases.extend(names.into_iter().take(room));
                target.changed = stamp;
            }
        }
        EditOutcome::Saved
    }

    fn add_alias(&mut self, id: ProjectId, seen: UnixSecs, alias: &str) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        let alias = match checked_name(alias) {
            Ok(alias) => alias,
            Err(reason) => return EditOutcome::Invalid(reason),
        };
        let full = self
            .projects
            .projects
            .iter()
            .any(|p| p.id == id.get() && p.aliases.len() >= P_ALIASES_MAX);
        let held = self.projects.project_with_key(&normalise::key(&alias));
        if id == ProjectId::INBOX || full || held.is_some() {
            return EditOutcome::Failed;
        }
        let stamp = self.stamp(Some(seen));
        if let Some(project) = self.projects.projects.iter_mut().find(|p| p.id == id.get()) {
            project.aliases.push(alias);
            project.changed = stamp;
        }
        EditOutcome::Saved
    }

    fn remove_alias(&mut self, id: ProjectId, seen: UnixSecs, alias: &str) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        let key = normalise::key(alias);
        let stamp = self.stamp(Some(seen));
        let Some(project) = self.projects.projects.iter_mut().find(|p| p.id == id.get()) else {
            return EditOutcome::Gone;
        };
        let held = project.aliases.len();
        project.aliases.retain(|each| normalise::key(each) != key);
        if project.aliases.len() != held {
            project.changed = stamp;
        }
        EditOutcome::Saved
    }

    fn delete_project(&mut self, id: ProjectId, seen: UnixSecs) -> EditOutcome {
        if let Err(outcome) = self.seen_project(id, seen) {
            return outcome;
        }
        if id == ProjectId::INBOX {
            return EditOutcome::Failed;
        }
        let old = self.projects.project_title(id.get()).to_string();
        self.move_tasks(id.get(), ProjectId::INBOX.get());
        self.org
            .rename_in_results(false, &normalise::key(&old), None);
        self.projects.projects.retain(|p| p.id != id.get());
        self.lift_children(id);
        EditOutcome::Saved
    }

    /// The sub-projects of a project that went are top-level projects now (stamped).
    fn lift_children(&mut self, gone: ProjectId) {
        let stamp = self.stamp(None);
        for project in self.projects.projects.iter_mut() {
            if project.parent == Some(gone.get()) {
                (project.parent, project.changed) = (None, stamp);
            }
        }
    }

    // --- tags ------------------------------------------------------------------------------

    pub(super) fn edit_tag(&mut self, edit: TagEdit) -> EditOutcome {
        self.projects.writes += 1;
        if self.projects.fail {
            return EditOutcome::Failed;
        }
        match edit {
            TagEdit::Rename { id, seen, title } => self.rename_tag(id, seen, &title),
            TagEdit::Merge { id, seen, into } => self.merge_tag(id, seen, into),
            TagEdit::Delete { id, seen } => self.delete_tag(id, seen),
        }
    }

    fn seen_tag(&self, id: TagId, seen: UnixSecs) -> Result<(), EditOutcome> {
        match self.projects.tags.iter().find(|t| t.id == id.get()) {
            None => Err(EditOutcome::Gone),
            Some(tag) if tag.changed != seen => Err(EditOutcome::ChangedSince),
            Some(_) => Ok(()),
        }
    }

    fn rename_tag(&mut self, id: TagId, seen: UnixSecs, title: &str) -> EditOutcome {
        if let Err(outcome) = self.seen_tag(id, seen) {
            return outcome;
        }
        let title = match checked_name(title) {
            Ok(title) => title,
            Err(reason) => return EditOutcome::Invalid(reason),
        };
        if self
            .projects
            .tag_with_key(&normalise::key(&title))
            .is_some_and(|other| other != id.get())
        {
            return EditOutcome::Failed;
        }
        let stamp = self.stamp(Some(seen));
        let Some(at) = self.projects.tags.iter().position(|t| t.id == id.get()) else {
            return EditOutcome::Gone;
        };
        let old = std::mem::replace(&mut self.projects.tags[at].title, title.clone());
        self.org
            .rename_in_results(true, &normalise::key(&old), Some(&title));
        self.projects.tags[at].changed = stamp;
        EditOutcome::Saved
    }

    fn merge_tag(&mut self, id: TagId, seen: UnixSecs, into: TagId) -> EditOutcome {
        if let Err(outcome) = self.seen_tag(id, seen) {
            return outcome;
        }
        if id == into {
            return EditOutcome::Failed;
        }
        if !self.projects.knows_tag(into.get()) {
            return EditOutcome::Gone;
        }
        let target = self.projects.tag_title(into.get()).to_string();
        let old = self.projects.tag_title(id.get()).to_string();
        self.retag_tasks(id.get(), Some(into.get()));
        self.org
            .rename_in_results(true, &normalise::key(&old), Some(&target));
        self.projects.tags.retain(|t| t.id != id.get());
        EditOutcome::Saved
    }

    fn delete_tag(&mut self, id: TagId, seen: UnixSecs) -> EditOutcome {
        if let Err(outcome) = self.seen_tag(id, seen) {
            return outcome;
        }
        let old = self.projects.tag_title(id.get()).to_string();
        self.retag_tasks(id.get(), None);
        self.org
            .rename_in_results(true, &normalise::key(&old), None);
        self.projects.tags.retain(|t| t.id != id.get());
        EditOutcome::Saved
    }

    // --- what carries a project or a tag ---------------------------------------------------

    /// Open and done tasks of a project.
    fn tasks_in_project(&self, project: u32) -> (u32, u32) {
        let (mut open, mut done) = (0, 0);
        for task in self
            .tasks
            .tasks
            .values()
            .filter(|t| t.form.project == project)
        {
            if task.form.done {
                done += 1;
            } else {
                open += 1;
            }
        }
        (open, done)
    }

    fn tasks_with_tag(&self, tag: u32) -> u32 {
        let count = self
            .tasks
            .tasks
            .values()
            .filter(|task| task.form.tags.contains(&tag))
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// Every task of `from` is in `into`; each stamps as an edit does.
    fn move_tasks(&mut self, from: u32, into: u32) {
        let ids: Vec<u32> = self
            .tasks
            .tasks
            .iter()
            .filter(|(_, task)| task.form.project == from)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let stamp = self.stamp(self.tasks.tasks.get(&id).map(|task| task.changed));
            if let Some(task) = self.tasks.tasks.get_mut(&id) {
                task.form.project = into;
                task.changed = stamp;
            }
        }
    }

    /// `tag` is replaced by `into` (no tag twice) on every task that carries it, or removed.
    fn retag_tasks(&mut self, tag: u32, into: Option<u32>) {
        let ids: Vec<u32> = self
            .tasks
            .tasks
            .iter()
            .filter(|(_, task)| task.form.tags.contains(&tag))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let stamp = self.stamp(self.tasks.tasks.get(&id).map(|task| task.changed));
            let Some(task) = self.tasks.tasks.get_mut(&id) else {
                continue;
            };
            let mut tags = Vec::new();
            for &carried in &task.form.tags {
                let carried = if carried == tag { into } else { Some(carried) };
                if let Some(carried) = carried.filter(|carried| !tags.contains(carried)) {
                    tags.push(carried);
                }
            }
            task.form.tags = tags;
            task.changed = stamp;
        }
    }
}

impl FakeBackend {
    /// A project the form offers; `Inbox` (1) is there from the start.
    pub fn add_project(&self, id: u32, title: &str, archived: bool) {
        let mut state = self.state();
        let changed = state.stamp(None);
        let fake = &mut state.projects;
        fake.projects.push(FakeProject {
            id,
            title: title.to_string(),
            description: String::new(),
            aliases: Vec::new(),
            parent: None,
            archived,
            changed,
        });
        fake.next_project = fake.next_project.max(id + 1);
    }

    /// The project is a sub-project of `parent` already (set up without the page; no stamp change).
    pub fn add_sub_project(&self, id: u32, parent: u32) {
        if let Some(project) = self
            .state()
            .projects
            .projects
            .iter_mut()
            .find(|p| p.id == id)
        {
            project.parent = Some(parent);
        }
    }

    /// The project already answers to `alias` (set up without the page; no stamp change).
    pub fn add_project_alias(&self, id: u32, alias: &str) {
        if let Some(project) = self
            .state()
            .projects
            .projects
            .iter_mut()
            .find(|p| p.id == id)
        {
            project.aliases.push(alias.to_string());
        }
    }

    pub fn add_tag(&self, id: u32, title: &str) {
        let mut state = self.state();
        let changed = state.stamp(None);
        let fake = &mut state.projects;
        fake.tags.push(FakeTag {
            id,
            title: title.to_string(),
            changed,
        });
        fake.next_tag = fake.next_tag.max(id + 1);
    }

    pub fn set_project_description(&self, id: u32, text: &str) {
        if let Some(project) = self
            .state()
            .projects
            .projects
            .iter_mut()
            .find(|p| p.id == id)
        {
            project.description = text.to_string();
        }
    }

    /// The project changes behind the page's back: its stamp rises.
    pub fn touch_project(&self, id: u32) {
        let mut state = self.state();
        let old = state
            .projects
            .projects
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.changed);
        let stamp = state.stamp(old);
        if let Some(project) = state.projects.projects.iter_mut().find(|p| p.id == id) {
            project.changed = stamp;
        }
    }

    pub fn touch_tag(&self, id: u32) {
        let mut state = self.state();
        let old = state
            .projects
            .tags
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.changed);
        let stamp = state.stamp(old);
        if let Some(tag) = state.projects.tags.iter_mut().find(|t| t.id == id) {
            tag.changed = stamp;
        }
    }

    /// The names of the projects, in order, and of the tags, in the order they were added.
    pub fn project_names(&self) -> Vec<String> {
        let state = self.state();
        state
            .projects
            .projects
            .iter()
            .map(|p| p.title.clone())
            .collect()
    }

    pub fn tag_names(&self) -> Vec<String> {
        let state = self.state();
        state
            .projects
            .tags
            .iter()
            .map(|t| t.title.clone())
            .collect()
    }

    pub fn project_stamp(&self, id: u32) -> Option<UnixSecs> {
        let state = self.state();
        let project = state.projects.projects.iter().find(|p| p.id == id);
        project.map(|p| p.changed)
    }

    pub fn tag_stamp(&self, id: u32) -> Option<UnixSecs> {
        let state = self.state();
        state
            .projects
            .tags
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.changed)
    }

    /// The device takes no project or tag edit: each answers a bare failure.
    pub fn set_project_edits_fail(&self, fail: bool) {
        self.state().projects.fail = fail;
    }

    /// How many project and tag edits reached the device, accepted or not.
    pub fn project_writes(&self) -> u32 {
        self.state().projects.writes
    }
}
