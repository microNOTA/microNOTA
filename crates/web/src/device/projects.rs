// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects and tags on the page, built from the agenda: the cards with their counts and the chips.

use std::collections::BTreeMap;

use nota_core::agenda::model::{Agenda, Project, ProjectId, TagId};
use nota_core::normalise;

use super::Read;
use crate::backend::{ProjectCard, TagChip};

/// `Inbox` first, then the projects in their order, archived ones included.
pub fn ordered(agenda: &Agenda) -> impl Iterator<Item = &Project> + '_ {
    let mut all: Vec<&Project> = agenda.projects().collect();
    nota_core::sorted::by_cached_key(&mut all, |p| (p.id != ProjectId::INBOX, p.order, p.id));
    all.into_iter()
}

/// Open and done tasks per project, memos per project: one pass over each table.
struct Counts {
    open: BTreeMap<ProjectId, u32>,
    done: BTreeMap<ProjectId, u32>,
    memos: BTreeMap<ProjectId, u32>,
}

fn counts(r: &Read) -> Counts {
    let a = r.agenda;
    let mut c = Counts {
        open: BTreeMap::new(),
        done: BTreeMap::new(),
        memos: BTreeMap::new(),
    };
    for task in a.tasks() {
        let side = if task.done { &mut c.done } else { &mut c.open };
        *side.entry(task.body.project).or_default() += 1;
    }
    for memo in a.memos().filter(|m| !r.is_answer(m.memo)) {
        let mut seen: Vec<ProjectId> = a.ids(memo.projects).collect();
        seen.sort_unstable();
        seen.dedup();
        for project in seen {
            *c.memos.entry(project).or_default() += 1;
        }
    }
    c
}

fn card(r: &Read, project: &Project, counts: &Counts) -> ProjectCard {
    let get = |map: &BTreeMap<ProjectId, u32>| map.get(&project.id).copied().unwrap_or(0);
    ProjectCard {
        id: project.id,
        title: r.agenda.text(project.title).to_string(),
        description: r.agenda.text(project.description).to_string(),
        aliases: r.agenda.aliases(project.id).map(str::to_owned).collect(),
        parent: project.parent,
        archived: project.archived,
        open: get(&counts.open),
        done: get(&counts.done),
        memos: get(&counts.memos),
        changed: project.changed,
    }
}

/// Every project with its counts.
pub fn cards(r: &Read) -> Vec<ProjectCard> {
    let counts = counts(r);
    ordered(r.agenda).map(|p| card(r, p, &counts)).collect()
}

/// One project; `None` = not there.
pub fn project(r: &Read, id: ProjectId) -> Option<ProjectCard> {
    let project = r.agenda.project(id)?;
    Some(card(r, project, &counts(r)))
}

/// Memos and tasks per tag: one pass over each table.
struct TagCounts {
    memos: BTreeMap<TagId, u32>,
    tasks: BTreeMap<TagId, u32>,
}

fn tag_counts(r: &Read) -> TagCounts {
    let a = r.agenda;
    let mut c = TagCounts {
        memos: BTreeMap::new(),
        tasks: BTreeMap::new(),
    };
    for memo in a.memos().filter(|m| !r.is_answer(m.memo)) {
        let mut seen: Vec<TagId> = a.ids(memo.tags).collect();
        nota_core::sorted::ordered(&mut seen);
        seen.dedup();
        for tag in seen {
            *c.memos.entry(tag).or_default() += 1;
        }
    }
    for task in a.tasks() {
        for tag in a.ids(task.body.tags) {
            *c.tasks.entry(tag).or_default() += 1;
        }
    }
    c
}

fn chip(r: &Read, id: TagId, counts: &TagCounts) -> Option<TagChip> {
    let tag = r.agenda.tag(id)?;
    let get = |map: &BTreeMap<TagId, u32>| map.get(&id).copied().unwrap_or(0);
    Some(TagChip {
        id,
        title: r.agenda.text(tag.name).to_string(),
        memos: get(&counts.memos),
        tasks: get(&counts.tasks),
        changed: tag.changed,
    })
}

/// Every tag with its counts, by name.
pub fn chips(r: &Read) -> Vec<TagChip> {
    let counts = tag_counts(r);
    let mut chips: Vec<TagChip> = r
        .agenda
        .tags()
        .filter_map(|t| chip(r, t.id, &counts))
        .collect();
    nota_core::sorted::by_cached_key(&mut chips, TagChip::key);
    chips
}

/// The tag a name matches by `normalise::key`; `None` = not there.
pub fn tag(r: &Read, name: &str) -> Option<TagChip> {
    chip(
        r,
        r.agenda.tag_by_key(&normalise::key(name))?,
        &tag_counts(r),
    )
}
