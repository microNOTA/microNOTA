// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's edits of projects and tags as records: the stamp check,
//! `Inbox`, a name or alias that exists by key, the capacity and `K_NAME_MAX`, an alias added or
//! removed and a merge that keeps the name, answered with the journal's own `project.set|merge|delete` and
//! `tag.set|merge|delete` ops (no new op; `project.merge` gains the optional `alias`).
//!
//! A rename, a merge and a delete change what the open copies of memos show (a project's or tag's
//! name, the tasks a memo made), so the plan lists the memos to write again.

use std::fmt;

use super::{first_stamp, planned, secs, text_ok, Env, Planned, Rejected, R};
use crate::agenda::change::stamp_after;
use crate::agenda::journal::{Op, ProjectRow, TagRow};
use crate::agenda::model::{Agenda, Error, Kind, ProjectId, Source, TagId};
use crate::normalise;
use crate::params::{K_NAME_MAX, K_TEXT_MAX, P_ALIASES_MAX};
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::UnixSecs;

/// The page's edit of a project; `seen` is the project's `changed` stamp the page showed.
#[derive(Clone, PartialEq, Eq)]
pub enum ProjectEdit {
    New {
        title: String,
        description: String,
    },
    Rename {
        id: ProjectId,
        seen: UnixSecs,
        title: String,
        description: String,
    },
    Archive {
        id: ProjectId,
        seen: UnixSecs,
        archived: bool,
    },
    /// The tasks and the memos' mention move to `into`, the project goes; with `alias` its name
    /// (and its aliases, as far as `P_ALIASES_MAX` leaves room) stay as aliases of `into`.
    Merge {
        id: ProjectId,
        seen: UnixSecs,
        into: ProjectId,
        alias: bool,
    },
    /// One more name for the project.
    AddAlias {
        id: ProjectId,
        seen: UnixSecs,
        alias: String,
    },
    /// An alias goes; one the project does not hold is no change.
    RemoveAlias {
        id: ProjectId,
        seen: UnixSecs,
        alias: String,
    },
    /// The project goes under `parent`, or out again (`None`): one level, `Inbox` neither side.
    SetParent {
        id: ProjectId,
        seen: UnixSecs,
        parent: Option<ProjectId>,
    },
    /// The tasks go to `Inbox`.
    Delete {
        id: ProjectId,
        seen: UnixSecs,
    },
}

/// The page's edit of a tag; tags are made by organising, not by the page.
#[derive(Clone, PartialEq, Eq)]
pub enum TagEdit {
    Rename {
        id: TagId,
        seen: UnixSecs,
        title: String,
    },
    Merge {
        id: TagId,
        seen: UnixSecs,
        into: TagId,
    },
    Delete {
        id: TagId,
        seen: UnixSecs,
    },
}

impl fmt::Debug for ProjectEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectEdit::New { .. } => f.write_str("NewProject"),
            ProjectEdit::Rename { id, .. } => write!(f, "RenameProject({})", id.get()),
            ProjectEdit::Archive { id, archived, .. } => {
                write!(f, "ArchiveProject({}, {archived})", id.get())
            }
            ProjectEdit::Merge { id, into, .. } => {
                write!(f, "MergeProject({}, {})", id.get(), into.get())
            }
            ProjectEdit::AddAlias { id, .. } => write!(f, "AddAlias({})", id.get()),
            ProjectEdit::RemoveAlias { id, .. } => write!(f, "RemoveAlias({})", id.get()),
            ProjectEdit::SetParent { id, parent, .. } => {
                write!(
                    f,
                    "SetParent({}, {:?})",
                    id.get(),
                    parent.map(ProjectId::get)
                )
            }
            ProjectEdit::Delete { id, .. } => write!(f, "DeleteProject({})", id.get()),
        }
    }
}

impl fmt::Debug for TagEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TagEdit::Rename { id, .. } => write!(f, "RenameTag({})", id.get()),
            TagEdit::Merge { id, into, .. } => write!(f, "MergeTag({}, {})", id.get(), into.get()),
            TagEdit::Delete { id, .. } => write!(f, "DeleteTag({})", id.get()),
        }
    }
}

/// A name: not empty, at most `K_NAME_MAX` characters; the trimmed name is what is kept.
fn name_ok(title: &str) -> R<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Invalid::TitleEmpty.into());
    }
    let chars = title.chars().count();
    if chars > K_NAME_MAX {
        return Err(Invalid::TextLong {
            chars,
            max: K_NAME_MAX,
        }
        .into());
    }
    Ok(title.to_owned())
}

fn project_seen(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
) -> R<&crate::agenda::model::Project> {
    let project = agenda.project(id).ok_or(Rejected::Gone)?;
    if project.changed != seen {
        return Err(Rejected::ChangedSince);
    }
    Ok(project)
}

fn tag_seen(agenda: &Agenda, id: TagId, seen: UnixSecs) -> R<&crate::agenda::model::Tag> {
    let tag = agenda.tag(id).ok_or(Rejected::Gone)?;
    if tag.changed != seen {
        return Err(Rejected::ChangedSince);
    }
    Ok(tag)
}

fn refused(error: Error) -> Rejected {
    Rejected::Refused(error)
}

/// Memos that name the project or made a task in it.
fn memos_of_project(agenda: &Agenda, id: ProjectId) -> Vec<RecordingId> {
    let mut memos: Vec<RecordingId> = agenda
        .memos()
        .filter(|m| agenda.ids(m.projects).any(|p| p == id))
        .map(|m| m.memo)
        .collect();
    memos.extend(agenda.tasks_in(id).filter_map(|t| source_memo(t.source)));
    sorted(memos)
}

/// Memos that name the tag or made a task that carries it.
fn memos_of_tag(agenda: &Agenda, id: TagId) -> Vec<RecordingId> {
    let mut memos: Vec<RecordingId> = agenda
        .memos()
        .filter(|m| agenda.ids(m.tags).any(|t| t == id))
        .map(|m| m.memo)
        .collect();
    memos.extend(
        agenda
            .tasks_tagged(id)
            .filter_map(|t| source_memo(t.source)),
    );
    sorted(memos)
}

fn source_memo(source: Source) -> Option<RecordingId> {
    match source {
        Source::Memo(memo) => Some(memo),
        Source::Page | Source::Deleted => None,
    }
}

fn sorted(mut memos: Vec<RecordingId>) -> Vec<RecordingId> {
    memos.sort_unstable();
    memos.dedup();
    memos
}

/// Plans an edit of a project.
pub fn plan_project(agenda: &Agenda, edit: &ProjectEdit, env: &Env) -> R<Planned> {
    match edit {
        ProjectEdit::New { title, description } => new_project(agenda, title, description, env),
        ProjectEdit::Rename {
            id,
            seen,
            title,
            description,
        } => rename_project(agenda, *id, *seen, title, description, env),
        ProjectEdit::Archive { id, seen, archived } => {
            archive_project(agenda, *id, *seen, *archived, env)
        }
        ProjectEdit::Merge {
            id,
            seen,
            into,
            alias,
        } => merge_project(agenda, *id, *seen, *into, *alias, env),
        ProjectEdit::AddAlias { id, seen, alias } => add_alias(agenda, *id, *seen, alias, env),
        ProjectEdit::RemoveAlias { id, seen, alias } => {
            remove_alias(agenda, *id, *seen, alias, env)
        }
        ProjectEdit::SetParent { id, seen, parent } => set_parent(agenda, *id, *seen, *parent, env),
        ProjectEdit::Delete { id, seen } => delete_project(agenda, *id, *seen, env),
    }
}

fn new_project(agenda: &Agenda, title: &str, description: &str, env: &Env) -> R<Planned> {
    let title = name_ok(title)?;
    text_ok(description, K_TEXT_MAX)?;
    if let Some(holder) = agenda.project_by_name(&title) {
        return Err(refused(Error::Held(holder)));
    }
    if agenda.slots().projects == 0 {
        return Err(refused(Error::Full(Kind::Project)));
    }
    let at = first_stamp(env);
    let order = agenda.projects().map(|p| p.order).max().unwrap_or(0);
    let row = ProjectRow {
        id: agenda.next_ids().project,
        title,
        description: description.to_owned(),
        aliases: Vec::new(),
        parent: None,
        archived: false,
        order: order.saturating_add(1),
        changed: secs(at),
        link: None,
    };
    Ok(planned(Op::ProjectSet { project: row }, at, Vec::new()))
}

fn rename_project(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
    title: &str,
    description: &str,
    env: &Env,
) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    let title = name_ok(title)?;
    text_ok(description, K_TEXT_MAX)?;
    let key = normalise::key(&title);
    if id == ProjectId::INBOX && key != "inbox" {
        return Err(refused(Error::Inbox));
    }
    if let Some(holder) = agenda.project_by_key(&key).filter(|other| *other != id) {
        return Err(refused(Error::Held(holder)));
    }
    let at = stamp_after(project.changed, env.now);
    let mut row = ProjectRow::of(agenda, project);
    (row.title, row.description, row.changed) = (title, description.to_owned(), secs(at));
    row.aliases.retain(|alias| normalise::key(alias) != key);
    Ok(planned(
        Op::ProjectSet { project: row },
        at,
        memos_of_project(agenda, id),
    ))
}

fn archive_project(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
    archived: bool,
    env: &Env,
) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    if id == ProjectId::INBOX && archived {
        return Err(refused(Error::Inbox));
    }
    let at = stamp_after(project.changed, env.now);
    let mut row = ProjectRow::of(agenda, project);
    (row.archived, row.changed) = (archived, secs(at));
    Ok(planned(Op::ProjectSet { project: row }, at, Vec::new()))
}

fn merge_project(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
    into: ProjectId,
    alias: bool,
    env: &Env,
) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    if id == ProjectId::INBOX {
        return Err(refused(Error::Inbox));
    }
    if id == into {
        return Err(refused(Error::Exists));
    }
    let target = agenda.project(into).ok_or(Rejected::Gone)?;
    if target.archived {
        return Err(refused(Error::Missing));
    }
    let at = stamp_after(project.changed, env.now);
    let op = Op::ProjectMerge {
        from: id.get(),
        into: into.get(),
        alias,
    };
    Ok(planned(op, at, memos_of_project(agenda, id)))
}

/// A new alias: not empty, `K_NAME_MAX`, room under `P_ALIASES_MAX`, and no project's name or
/// alias (this one's too) by key; the holder is named in the refusal.
fn add_alias(agenda: &Agenda, id: ProjectId, seen: UnixSecs, alias: &str, env: &Env) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    if id == ProjectId::INBOX {
        return Err(refused(Error::Inbox));
    }
    let alias = name_ok(alias)?;
    let key = normalise::key(&alias);
    if key.is_empty() {
        return Err(Invalid::TitleEmpty.into());
    }
    if let Some(holder) = agenda.project_by_key(&key) {
        return Err(refused(Error::Held(holder)));
    }
    let mut row = ProjectRow::of(agenda, project);
    if row.aliases.len() >= P_ALIASES_MAX {
        return Err(refused(Error::TooLong));
    }
    let at = stamp_after(project.changed, env.now);
    row.aliases.push(alias);
    row.changed = secs(at);
    Ok(planned(Op::ProjectSet { project: row }, at, Vec::new()))
}

fn remove_alias(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
    alias: &str,
    env: &Env,
) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    let key = normalise::key(alias);
    let mut row = ProjectRow::of(agenda, project);
    let held = row.aliases.len();
    row.aliases.retain(|each| normalise::key(each) != key);
    if row.aliases.len() == held {
        return Err(Rejected::Unchanged);
    }
    let at = stamp_after(project.changed, env.now);
    row.changed = secs(at);
    Ok(planned(Op::ProjectSet { project: row }, at, Vec::new()))
}

/// A project under a parent or out again: the rules of `Agenda::set_parent`, and a
/// parent that is archived is refused too (its sub-projects would not stand under it). The
/// parent's own stamp is not touched; the project's is, and no memo copy is rewritten.
fn set_parent(
    agenda: &Agenda,
    id: ProjectId,
    seen: UnixSecs,
    parent: Option<ProjectId>,
    env: &Env,
) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    if id == ProjectId::INBOX {
        return Err(refused(Error::Inbox));
    }
    if project.parent == parent {
        return Err(Rejected::Unchanged);
    }
    if let Some(parent) = parent {
        agenda.check_parent(id, parent).map_err(refused)?;
        if agenda.project(parent).is_some_and(|p| p.archived) {
            return Err(refused(Error::Parent));
        }
    }
    let at = stamp_after(project.changed, env.now);
    let mut row = ProjectRow::of(agenda, project);
    (row.parent, row.changed) = (parent.map(ProjectId::get), secs(at));
    Ok(planned(Op::ProjectSet { project: row }, at, Vec::new()))
}

fn delete_project(agenda: &Agenda, id: ProjectId, seen: UnixSecs, env: &Env) -> R<Planned> {
    let project = project_seen(agenda, id, seen)?;
    if id == ProjectId::INBOX {
        return Err(refused(Error::Inbox));
    }
    let at = stamp_after(project.changed, env.now);
    Ok(planned(
        Op::ProjectDelete { id: id.get() },
        at,
        memos_of_project(agenda, id),
    ))
}

/// Plans an edit of a tag.
pub fn plan_tag(agenda: &Agenda, edit: &TagEdit, env: &Env) -> R<Planned> {
    match edit {
        TagEdit::Rename { id, seen, title } => rename_tag(agenda, *id, *seen, title, env),
        TagEdit::Merge { id, seen, into } => merge_tag(agenda, *id, *seen, *into, env),
        TagEdit::Delete { id, seen } => {
            let tag = tag_seen(agenda, *id, *seen)?;
            let at = stamp_after(tag.changed, env.now);
            Ok(planned(
                Op::TagDelete { id: id.get() },
                at,
                memos_of_tag(agenda, *id),
            ))
        }
    }
}

fn rename_tag(agenda: &Agenda, id: TagId, seen: UnixSecs, title: &str, env: &Env) -> R<Planned> {
    let tag = tag_seen(agenda, id, seen)?;
    let title = name_ok(title)?;
    if agenda.tag_by_name(&title).is_some_and(|other| other != id) {
        return Err(refused(Error::Exists));
    }
    let at = stamp_after(tag.changed, env.now);
    let mut row = TagRow::of(agenda, tag);
    (row.title, row.changed) = (title, secs(at));
    Ok(planned(
        Op::TagSet { tag: row },
        at,
        memos_of_tag(agenda, id),
    ))
}

fn merge_tag(agenda: &Agenda, id: TagId, seen: UnixSecs, into: TagId, env: &Env) -> R<Planned> {
    let tag = tag_seen(agenda, id, seen)?;
    if id == into {
        return Err(refused(Error::Exists));
    }
    agenda.tag(into).ok_or(Rejected::Gone)?;
    let at = stamp_after(tag.changed, env.now);
    let op = Op::TagMerge {
        from: id.get(),
        into: into.get(),
    };
    Ok(planned(op, at, memos_of_tag(agenda, id)))
}
