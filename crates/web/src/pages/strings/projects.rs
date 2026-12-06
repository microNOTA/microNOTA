// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the projects and tags pages: the
//! cards and chips, the detail, the forms, the merge picker, the delete confirmations and the
//! messages after a redirect. Part of [`super`] (re-exported there): the literal test of
//! `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

use nota_core::format::fmt_counted;
use nota_core::params::P_ALIASES_MAX;

use super::{SEP, WORD_MEMOS, WORD_OPEN, WORD_TASKS};
use crate::backend::TaskFilter;
use crate::http::percent_encode;

/// The names of the forms' fields beside the task form's (`F_TITLE`, `F_DESCRIPTION`,
/// `F_CHANGED`): the page writes them, the route reads them.
pub const F_INTO: &str = "into";
pub const F_ARCHIVE: &str = "archive";
/// The alias to add or remove, and the merge's offer to keep the name as an alias.
pub const F_ALIAS: &str = "alias";
/// The parent to put a project under (empty: out again).
pub const F_PARENT: &str = "parent";

/// The projects list.
pub const NEW_PROJECT: &str = "New project";
pub const CREATE_PROJECT: &str = "Create project";
pub const PROJECT_CREATE_HINT: &str =
    "A name that matches a project already (case, spaces and accents do not count) is that project.";
pub const GROUP_ARCHIVED: &str = "ARCHIVED";
pub const PROJECT_ARCHIVED_MARK: &str = "ARCHIVED";

/// The detail.
pub const BLOCK_PROJECT_TASKS: &str = "TASKS";
pub const BLOCK_PROJECT_MEMOS: &str = "MEMOS";
pub const NO_PROJECT_TASKS: &str = "No task is in this project.";
pub const NO_PROJECT_MEMOS: &str = "No memo names this project.";
pub const ALL_TASKS_OF_PROJECT: &str = "All its tasks";
pub const ALL_MEMOS_OF_PROJECT: &str = "All its memos";
pub const PROJECT_ARCHIVED_NOTE: &str =
    "Archived: the device's list leaves it out and the task form does not offer it. Its tasks stay.";
pub const PROJECT_INBOX_NOTE: &str =
    "Inbox holds every task without another project. It stays: it cannot be archived, merged away or deleted.";
pub const SAVE_PROJECT: &str = "Save";
pub const ARCHIVE: &str = "Archive";
pub const RESTORE: &str = "Bring back";
pub const MERGE_INTO_OTHER: &str = "Merge into another";
pub const PROJECT_NOT_FOUND: &str = "This project is not in the list.";

/// `Changed since`: the project changed after the form was opened.
pub const PROJECT_CHANGED_SINCE_TEXT: &str = "This project changed after you opened it, by a voice change, the device or another tab. Nothing was saved. The current values are below; check them and try again.";

/// Why the page refused before it asked the device.
const NAME_MERGE: &str = " To make them one, merge this project into it.";
pub const PROJECT_INBOX_FIXED: &str =
    "Inbox cannot be archived, merged away or deleted, and keeps its name.";
pub const PROJECT_PICK_TARGET: &str = "Pick the project to merge into from the list.";

/// The edit card's aliases.
pub const ALIASES_TITLE: &str = "Other names";
pub const ALIASES_EMPTY: &str = "No other name yet.";
pub const ALIAS_FIELD: &str = "Add another name";
pub const ALIAS_ADD: &str = "Add";
pub const ALIAS_REMOVE: &str = "Remove";
pub const ALIAS_OWN: &str = "This project has that name already.";

/// The edit card's parent and the sub-projects block.
pub const PARENT_TITLE: &str = "Sub-project of";
pub const PARENT_NONE: &str = "No parent: a project of its own";
pub const PARENT_FIELD: &str = "Parent project";
pub const PARENT_SAVE: &str = "Save parent";
pub const PARENT_NOTE: &str = "A project can sit under one other project, one level deep. Inbox is neither a parent nor a sub-project.";
pub const PARENT_NONE_OFFERED: &str = "There is no other project it could go under.";
pub const BLOCK_SUB_PROJECTS: &str = "SUB-PROJECTS";
pub const SUB_PROJECTS_NOTE: &str = "Archiving this project archives them too. Deleting or merging it makes them projects of their own again; their tasks stay with them.";
pub const PARENT_PICK: &str = "Pick the parent from the list.";
pub const PARENT_SELF: &str = "A project cannot be its own parent.";
pub const PARENT_INBOX: &str = "Inbox cannot hold sub-projects.";

/// The merge picker.
pub const PROJECT_MERGE_TITLE: &str = "Merge project";
pub const MERGE_INTO: &str = "Merge into";
pub const MERGE: &str = "Merge";
pub const NO_MERGE_PROJECT: &str = "There is no other project to merge into.";

/// The delete confirmation.
pub const PROJECT_DELETE_TITLE: &str = "Delete project";

/// The messages after a redirect.
pub const MSG_PROJECT_CREATED: &str = "project-created";
pub const MSG_PROJECT_SAVED: &str = "project-saved";
pub const MSG_PROJECT_ARCHIVED: &str = "project-archived";
pub const MSG_PROJECT_RESTORED: &str = "project-restored";
pub const MSG_PROJECT_MERGED: &str = "project-merged";
pub const MSG_PROJECT_DELETED: &str = "project-deleted";
pub const MSG_PROJECT_GONE: &str = "project-gone";
pub const MSG_ALIAS_ADDED: &str = "alias-added";
pub const MSG_ALIAS_REMOVED: &str = "alias-removed";
pub const MSG_PARENT_SAVED: &str = "parent-saved";
pub const NOTICE_PROJECT_CREATED: &str = "The project was created.";
pub const NOTICE_PROJECT_SAVED: &str = "The project was saved.";
pub const NOTICE_PROJECT_ARCHIVED: &str = "The project is archived.";
pub const NOTICE_PROJECT_RESTORED: &str = "The project is back on the list.";
pub const NOTICE_PROJECT_MERGED: &str = "The projects are one.";
pub const NOTICE_PROJECT_DELETED: &str = "The project was deleted; its tasks are in Inbox.";
pub const NOTICE_PROJECT_GONE: &str = "That project is gone.";
pub const NOTICE_ALIAS_ADDED: &str = "The name was added.";
pub const NOTICE_ALIAS_REMOVED: &str = "The name was removed.";
pub const NOTICE_PARENT_SAVED: &str = "The parent was saved.";

/// The tags.
pub const NO_TAGS: &str = "No tag yet. Organising adds them as memos name them.";
pub const EYEBROW_TAG: &str = "TAG";
pub const BLOCK_TAG_TASKS: &str = "TASKS";
pub const BLOCK_TAG_MEMOS: &str = "MEMOS";
pub const NO_TAG_TASKS: &str = "No task carries this tag.";
pub const NO_TAG_MEMOS: &str = "No memo carries this tag.";
pub const ALL_TASKS_OF_TAG: &str = "All its tasks";
pub const ALL_MEMOS_OF_TAG: &str = "All its memos";
pub const SAVE_TAG: &str = "Save";
pub const MERGE_INTO_OTHER_TAG: &str = "Merge into another";
pub const TAG_NOT_FOUND: &str = "This tag is not in the list.";
pub const TAG_CHANGED_SINCE_TEXT: &str = "This tag changed after you opened it, by a voice change, the device or another tab. Nothing was saved. The current values are below; check them and try again.";
pub const TAG_NAME_TAKEN: &str =
    "A tag with this name exists already; case, spaces and accents do not make a name another one.";
pub const TAG_NAME_TAKEN_MERGE: &str = "A tag with this name exists already; case, spaces and accents do not make a name another one. To make them one, merge this tag into it.";
pub const TAG_PICK_TARGET: &str = "Pick the tag to merge into from the list.";
pub const TAG_MERGE_TITLE: &str = "Merge tag";
pub const NO_MERGE_TAG: &str = "There is no other tag to merge into.";
pub const TAG_DELETE_TITLE: &str = "Delete tag";

pub const MSG_TAG_RENAMED: &str = "tag-renamed";
pub const MSG_TAG_MERGED: &str = "tag-merged";
pub const MSG_TAG_DELETED: &str = "tag-deleted";
pub const MSG_TAG_GONE: &str = "tag-gone";
pub const NOTICE_TAG_RENAMED: &str = "The tag was saved.";
pub const NOTICE_TAG_MERGED: &str = "The tags are one.";
pub const NOTICE_TAG_DELETED: &str = "The tag was deleted.";
pub const NOTICE_TAG_GONE: &str = "That tag is gone.";

/// `The project Household has this name already; …`: the refusal names the holder of a name or
/// alias; `merge` adds the way to make them one.
pub fn project_name_held(holder: &str, as_alias: bool, merge: bool) -> String {
    let how = if as_alias {
        "answers to this name"
    } else {
        "has this name"
    };
    let tail = if merge { NAME_MERGE } else { "" };
    format!("The project {holder} {how} already; case, spaces and accents do not make a name another one.{tail}")
}

/// What the aliases card says under its heading.
pub fn aliases_note() -> String {
    format!(
        "A memo that says one of these names means this project. A project has at most {P_ALIASES_MAX} other names, and none can be another project's name."
    )
}

pub fn alias_full() -> String {
    format!("A project has at most {P_ALIASES_MAX} other names; remove one first.")
}

pub fn alias_remove_label(alias: &str) -> String {
    format!("{ALIAS_REMOVE} {alias}")
}

/// The merge's offer, checked by default.
pub fn alias_keep_label(title: &str) -> String {
    format!("Keep {title} as another name of the project it goes into")
}

pub fn alias_keep_hint() -> String {
    format!("Its own other names come along. A project keeps at most {P_ALIASES_MAX}; what does not fit is dropped.")
}

/// `Sub-project of Work`'s words before the link: the line under a sub-project's name.
pub const SUB_PROJECT_OF: &str = "Sub-project of ";

pub fn parent_is_sub(title: &str) -> String {
    format!("{title} is a sub-project already; a sub-project has no sub-projects of its own.")
}

pub fn parent_archived(title: &str) -> String {
    format!("{title} is archived; bring it back before something goes under it.")
}

pub fn parent_has_children(title: &str) -> String {
    format!("{title} has sub-projects of its own, so it cannot go under another project; take them out first.")
}

/// `Its 2 sub-projects become projects of their own; their tasks stay with them.`
pub fn sub_projects_lifted(n: usize) -> String {
    let n = u32::try_from(n).unwrap_or(u32::MAX);
    format!(
        "Its {} become projects of their own; their tasks stay with them.",
        counted(n, "sub-project", "sub-projects")
    )
}

/// `3 MEMOS`, `2 OPEN`: the counts under a card.
pub fn project_counts(memos: u32, open: u32) -> [String; 2] {
    [fmt_counted(memos, WORD_MEMOS), fmt_counted(open, WORD_OPEN)]
}

/// `3 MEMOS · 2 TASKS`.
pub fn tag_counts(memos: u32, tasks: u32) -> String {
    format!(
        "{}{SEP}{}",
        fmt_counted(memos, WORD_MEMOS),
        fmt_counted(tasks, WORD_TASKS)
    )
}

/// The chip's label for a reader: `Küche, 3 MEMOS · 2 TASKS`.
pub fn tag_chip_label(title: &str, memos: u32, tasks: u32) -> String {
    format!("{title}, {}", tag_counts(memos, tasks))
}

/// `Move the 4 tasks of Küche into the project picked below, and delete Küche?`
pub fn project_merge_question(title: &str, tasks: u32) -> String {
    format!(
        "Move the {} of {title} into the project picked below, and delete {title}? The memos that name it name the other project then. This cannot be undone.",
        counted(tasks, "task", "tasks")
    )
}

pub fn project_delete_question(title: &str) -> String {
    format!("Delete the project {title}? This cannot be undone.")
}

/// `Its 4 tasks move to Inbox.`
pub fn project_delete_tasks(tasks: u32) -> String {
    format!("Its {} move to Inbox.", counted(tasks, "task", "tasks"))
}

pub fn tag_merge_question(title: &str, memos: u32, tasks: u32) -> String {
    format!(
        "Give the tag picked below to the {} and the {} that carry {title}, and delete {title}? This cannot be undone.",
        counted(memos, "memo", "memos"),
        counted(tasks, "task", "tasks")
    )
}

pub fn tag_delete_question(title: &str, memos: u32, tasks: u32) -> String {
    format!(
        "Delete the tag {title}? It is removed from {} and {}. This cannot be undone.",
        counted(memos, "memo", "memos"),
        counted(tasks, "task", "tasks")
    )
}

/// `1 task`, `4 tasks`.
fn counted(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `/tag/k%C3%BCche`: the key of the name, percent-encoded (a key may hold a space or a `/`).
pub fn tag_link(key: &str) -> String {
    format!("/tag/{}", percent_encode(key))
}

/// `/tag/k%C3%BCche/merge`.
pub fn tag_action_link(key: &str, action: &str) -> String {
    format!("{}/{action}", tag_link(key))
}

/// The memos' list narrowed to a project: `/?project=Household`.
pub fn memos_of_project(title: &str) -> String {
    format!("/?project={}", percent_encode(title))
}

pub fn memos_of_tag(title: &str) -> String {
    format!("/?tag={}", percent_encode(title))
}

pub fn tasks_of_project(title: &str) -> String {
    super::tasks_link(
        1,
        &TaskFilter {
            project: Some(title.to_string()),
            ..TaskFilter::default()
        },
    )
}

pub fn tasks_of_tag(title: &str) -> String {
    super::tasks_link(
        1,
        &TaskFilter {
            tag: Some(title.to_string()),
            ..TaskFilter::default()
        },
    )
}
