// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects and lists: [`reconcile`] says
//! what the account's lists (a [`RemoteList`] each) and the chosen lists ([`ListChoice`]) ask of the agenda, as [`Step`]s.
//!
//! * a chosen list with no project becomes one: matched by the normalised name (`Match`), else made (`Make`); the
//!   default list is Inbox (`ListChoice::default` always means [`ProjectId::INBOX`]); a name that is taken (by Inbox, an
//!   archived project, or the project of another list) is a `Clash`: the list is not synced until a name changes;
//! * a rename goes both ways: the name the list had at the last sync (`ListChoice::name`) tells which side renamed; when
//!   both did (names differ by more than case, spaces and accents), the later change wins and an unknown time of the list leaves the device in front (the same rule as for items);
//!   Inbox is never renamed;
//! * a list gone from the account, or a linked project whose list is no longer chosen, is a `Drop`: `link.drop` with
//!   `list`, the tasks stay. Drops come first.
//!
//! The steps change the state through [`ConnState::list_synced`] and [`ConnState::list_dropped`]; a device project that
//! got a list (`Waiting::lists`, under `P_CONN_LISTS`) enters the same way. `moves` holds the task moves: a device move
//! ([`moves`]) and the remote move that To Do and Google make a delete and a create ([`recognise`]). No `Debug` prints a
//! name.

mod moves;

use std::collections::BTreeSet;
use std::fmt;

use super::{ConnSettings, ConnState, Link, ListChoice, Slot, NAME_MAX};
use crate::agenda::model::{Agenda, Project, ProjectId};
use crate::normalise;
use crate::params::P_CONN_LISTS;
use crate::pause;
use crate::time::UnixSecs;

pub use moves::{moves, recognise, Merge, Moved};

/// A list as the account lists it (the answer to the page's list request). `changed` is the time the other
/// side gives for the list, if any (none for CalDAV).
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteList {
    pub id: String,
    pub name: String,
    pub changed: Option<UnixSecs>,
}

impl fmt::Debug for RemoteList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteList({} B)", self.id.len() + self.name.len())
    }
}

/// One thing a list asks of the agenda or the other side; the App applies it as one record.
#[derive(Clone, PartialEq, Eq)]
pub enum Step {
    /// The list's project is `project` (an existing one found by name, or the default list's Inbox): set the project's
    /// link to the list and `list_synced`.
    Match {
        list: String,
        project: ProjectId,
        name: String,
    },
    /// No project has the list's name: make one titled `name`, link it, then `list_synced`.
    Make { list: String, name: String },
    /// The list cannot become a project (its name is held by Inbox, an archived project or another list's project) or
    /// its project cannot take the list's new name: *not synced*, nothing else changes.
    Clash { list: String },
    /// The list was renamed and wins: rename the project (a record with `src: connector`), then `list_synced`.
    RenameProject {
        project: ProjectId,
        list: String,
        name: String,
    },
    /// The project was renamed and wins: rename the list on the other side (the push), then `list_synced`.
    RenameList {
        project: ProjectId,
        list: String,
        name: String,
    },
    /// Both sides now have the same name: `list_synced` only.
    Remember {
        project: ProjectId,
        list: String,
        name: String,
    },
    /// `link.drop` with `list`, then `list_dropped`.
    Drop { list: String },
}

impl fmt::Debug for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Step::Match { .. } => "Match",
            Step::Make { .. } => "Make",
            Step::Clash { .. } => "Clash",
            Step::RenameProject { .. } => "RenameProject",
            Step::RenameList { .. } => "RenameList",
            Step::Remember { .. } => "Remember",
            Step::Drop { .. } => "Drop",
        })
    }
}

impl Step {
    /// The remote id of the list the step is about.
    pub fn list(&self) -> &str {
        match self {
            Step::Match { list, .. }
            | Step::Make { list, .. }
            | Step::Clash { list }
            | Step::RenameProject { list, .. }
            | Step::RenameList { list, .. }
            | Step::Remember { list, .. }
            | Step::Drop { list } => list,
        }
    }
}

/// The chosen list a project's tasks go to; Inbox goes to the default list unless a list is chosen for it.
pub fn list_for(state: &ConnState, project: ProjectId) -> Option<&ListChoice> {
    let lists = &state.lists;
    lists
        .iter()
        .find(|l| l.project == project.get())
        .or_else(|| {
            (project == ProjectId::INBOX)
                .then(|| lists.iter().find(|l| l.default))
                .flatten()
        })
}

/// The project of the chosen list `list`: what `Env.project` of a remote task in that list is. `None`: no such
/// list or no project for it yet.
pub fn project_for(state: &ConnState, list: &str) -> Option<ProjectId> {
    let choice = state.lists.iter().find(|l| l.id == list)?;
    if choice.default {
        return Some(ProjectId::INBOX);
    }
    ProjectId::new(choice.project)
}

/// What the account's lists ask of the agenda (module description). `remote` is the whole listing of the account's task
/// lists, read now: a failed list request gives no listing and no call. Pure; a state that is not the settings'
/// connection asks for nothing.
pub fn reconcile(
    agenda: &Agenda,
    state: &ConnState,
    settings: &ConnSettings,
    remote: &[RemoteList],
) -> Vec<Step> {
    if !state.belongs_to(settings) {
        return Vec::new();
    }
    let mut drops = unchosen(agenda, state, settings);
    let mut steps = Vec::new();
    let mut claimed = Claims::of(agenda, state);
    for choice in &state.lists {
        pause::point();
        let Some(list) = remote.iter().find(|r| r.id == choice.id) else {
            drops.insert(choice.id.clone());
            continue;
        };
        match own_project(agenda, choice) {
            None => steps.push(claimed.find_or_make(agenda, choice, list)),
            Some(project) => steps.extend(sync_one(agenda, settings, choice, list, project)),
        }
    }
    let mut out: Vec<Step> = drops.into_iter().map(|list| Step::Drop { list }).collect();
    out.extend(steps);
    out
}

/// The project a choice already has: Inbox for the default list, else the one it names if it is there.
fn own_project(agenda: &Agenda, choice: &ListChoice) -> Option<ProjectId> {
    if choice.default {
        return Some(ProjectId::INBOX);
    }
    ProjectId::new(choice.project).filter(|&id| agenda.project(id).is_some())
}

/// The link of a project to a list of this connection.
fn list_link(project: &Project, settings: &ConnSettings) -> Option<Link> {
    project
        .link
        .filter(|l| l.slot == Slot::Task && l.epoch == settings.epoch)
}

/// Lists of this connection that linked projects point at but the user no longer chose.
fn unchosen(agenda: &Agenda, state: &ConnState, settings: &ConnSettings) -> BTreeSet<String> {
    agenda
        .projects()
        .filter_map(|p| list_link(p, settings))
        .map(|l| agenda.text(l.id))
        .filter(|id| !state.lists.iter().any(|c| c.id == *id))
        .map(str::to_owned)
        .collect()
}

/// The projects and names spoken for while the choices are walked, so two lists never take one project or one name.
struct Claims {
    projects: BTreeSet<u32>,
    names: BTreeSet<String>,
}

impl Claims {
    fn of(agenda: &Agenda, state: &ConnState) -> Claims {
        let projects = state
            .lists
            .iter()
            .filter_map(|c| own_project(agenda, c))
            .map(ProjectId::get)
            .collect();
        Claims {
            projects,
            names: BTreeSet::new(),
        }
    }

    fn find_or_make(&mut self, agenda: &Agenda, choice: &ListChoice, list: &RemoteList) -> Step {
        let (id, name) = (choice.id.clone(), list.name.clone());
        let key = normalise::key(&name);
        if key.is_empty() || self.names.contains(&key) {
            return Step::Clash { list: id };
        }
        match agenda.project_by_key(&key) {
            None => {
                self.names.insert(key);
                Step::Make { list: id, name }
            }
            Some(p) if self.usable(agenda, p) => {
                self.projects.insert(p.get());
                self.names.insert(key);
                Step::Match {
                    list: id,
                    project: p,
                    name,
                }
            }
            Some(_) => Step::Clash { list: id },
        }
    }

    fn usable(&self, agenda: &Agenda, project: ProjectId) -> bool {
        project != ProjectId::INBOX
            && !self.projects.contains(&project.get())
            && agenda.project(project).is_some_and(|p| !p.archived)
    }
}

/// A choice with its project: link it when it is not linked to this list yet, else compare the names.
fn sync_one(
    agenda: &Agenda,
    settings: &ConnSettings,
    choice: &ListChoice,
    list: &RemoteList,
    project: ProjectId,
) -> Option<Step> {
    let row = agenda.project(project)?;
    let (id, name) = (choice.id.clone(), list.name.clone());
    if list_link(row, settings).is_none_or(|l| agenda.text(l.id) != choice.id) {
        return Some(Step::Match {
            list: id,
            project,
            name,
        });
    }
    let title = agenda.text(row.title);
    // Inbox keeps its own name; the list's is only remembered
    let device_renamed = project != ProjectId::INBOX && !same_name(title, &choice.name);
    let list_renamed = !same_name(&name, &choice.name);
    let remembered = Step::Remember {
        project,
        list: id.clone(),
        name: name.clone(),
    };
    match (device_renamed, list_renamed) {
        (false, false) => None,
        (false, true) if project == ProjectId::INBOX => Some(remembered),
        (_, true) if same_name(title, &name) => Some(remembered),
        (true, false) => Some(Step::RenameList {
            project,
            list: id,
            name: title.to_owned(),
        }),
        (false, true) => Some(rename_project(agenda, project, id, name)),
        (true, true) => Some(if list.changed.is_some_and(|at| at > row.changed) {
            rename_project(agenda, project, id, name)
        } else {
            Step::RenameList {
                project,
                list: id,
                name: title.to_owned(),
            }
        }),
    }
}

/// Two names are the same when `normalise` would match them (case, spaces and accents do not make a rename).
pub(super) fn same_name(a: &str, b: &str) -> bool {
    a == b || normalise::key(a) == normalise::key(b)
}

fn rename_project(agenda: &Agenda, project: ProjectId, list: String, name: String) -> Step {
    let holder = agenda.project_by_name(&name);
    if holder.is_some_and(|h| h != project) {
        return Step::Clash { list };
    }
    Step::RenameProject {
        project,
        list,
        name,
    }
}

impl ConnState {
    /// The list is synced with `project` under `name` (after a `Match`, `Make`, a rename or a list made for a device
    /// project): updates the choice, or adds one while there is room. `false`: no room (`P_CONN_LISTS`), or a name
    /// over `NAME_MAX`.
    pub fn list_synced(&mut self, list: &str, project: ProjectId, name: &str) -> bool {
        if name.len() > NAME_MAX {
            return false;
        }
        if let Some(choice) = self.lists.iter_mut().find(|c| c.id == list) {
            choice.project = project.get();
            choice.name = name.to_owned();
            return true;
        }
        if self.lists.len() >= P_CONN_LISTS {
            return false;
        }
        self.lists.push(ListChoice {
            id: list.to_owned(),
            name: name.to_owned(),
            project: project.get(),
            default: false,
            cursor: None,
        });
        true
    }

    /// The list is no longer chosen (after a `Drop`): `false` if it was not.
    pub fn list_dropped(&mut self, list: &str) -> bool {
        let before = self.lists.len();
        self.lists.retain(|c| c.id != list);
        self.lists.len() < before
    }
}
