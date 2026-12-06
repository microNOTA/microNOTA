// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tasks as the page sees them: the grouped list with its filters, one task with the stamp the
//! form carries back, the choices of the form's selects and the series a form can create or change.
//!
//! Everything here is owned text and plain ids: the device builds it from the agenda in memory
//! and hands it over the `K_WEB_REPLY` bridge. The words are the user's or the model's own; the
//! page shows them escaped and `Debug` of these types prints counts and ids, never the words.
//!
//! Types: `TaskFilter`, `TaskPage`/`TaskLine`, `TaskDetail`, `TaskChoices`, `SeriesInfo`,
//! `SeriesRule`; `TaskGroup` and `DueLabel` are core's. Heading of `WebBackend`: `tasks`, `task`,
//! `task_choices`, `new_series`, `change_series`; tasks are saved, done and deleted through `edit`.

use std::fmt;

use nota_core::agenda::edit::TaskForm;
use nota_core::agenda::model::TaskId;
use nota_core::agenda::series::Rule;
pub use nota_core::agenda::series::SeriesRule;
use nota_core::date::CivilDate;
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
pub use nota_core::view::{DueLabel, TaskGroup};

/// The most reminders one task or event holds (the agenda's own limit); the form offers one empty
/// slot more than the task has, up to this many.
pub const REMINDERS_MAX: usize = 5;

/// Which tasks the list shows by their done state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DoneFilter {
    /// As the device lists them: the open tasks in their groups, then the tasks done in the last
    /// `P_TASKS_DONE_DAYS`.
    #[default]
    Listed,
    /// Open tasks only.
    Open,
    /// Every done task, newest first, however long ago.
    Done,
}

/// The list narrowed by a project, a tag and the done state. The names are the ones
/// typed or linked; the device matches them by `normalise::key`, as the memos' filter does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskFilter {
    pub project: Option<String>,
    pub tag: Option<String>,
    pub done: DoneFilter,
}

impl TaskFilter {
    pub fn is_empty(&self) -> bool {
        self.project.is_none() && self.tag.is_none() && self.done == DoneFilter::Listed
    }
}

/// One row of the list.
#[derive(Clone, PartialEq, Eq)]
pub struct TaskLine {
    pub id: TaskId,
    pub title: String,
    pub done: bool,
    pub group: TaskGroup,
    pub due: DueLabel,
    /// 0 to 5; the page marks 3 and above.
    pub priority: u8,
    /// A reminder of the task is still to come.
    pub bell: bool,
    /// A reminder of the task was missed.
    pub missed: bool,
    pub project: String,
    pub tags: Vec<String>,
    /// The task belongs to a series.
    pub series: bool,
    /// The stamp the row's done toggle carries back.
    pub changed: UnixSecs,
}

impl fmt::Debug for TaskLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskLine")
            .field("id", &self.id)
            .field("done", &self.done)
            .field("group", &self.group)
            .finish_non_exhaustive()
    }
}

/// One page of the list: the rows in the order of the groups, `offset` of `total` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPage {
    /// Tasks the filter lists in all.
    pub total: usize,
    pub offset: usize,
    /// Open tasks in the scope of the project and tag filter: the heading's count.
    pub open: u32,
    pub rows: Vec<TaskLine>,
}

impl TaskPage {
    /// A device without the agenda lists nothing.
    pub fn empty(offset: usize) -> TaskPage {
        TaskPage {
            total: 0,
            offset,
            open: 0,
            rows: Vec::new(),
        }
    }
}

/// A project or a tag the form can pick.
#[derive(Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: u32,
    pub title: String,
    /// An archived project is offered only to the task that is in it already.
    pub archived: bool,
}

impl fmt::Debug for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Choice")
            .field("id", &self.id)
            .field("archived", &self.archived)
            .finish_non_exhaustive()
    }
}

/// What the form's selects offer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskChoices {
    /// `Inbox` first.
    pub projects: Vec<Choice>,
    pub tags: Vec<Choice>,
}

/// Where a task came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSource {
    Page,
    Memo(RecordingId),
    /// Made from a memo that was deleted while the task was kept.
    Deleted,
}

/// A series' rule and where it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesInfo {
    pub rule: Rule,
    /// The date of the first instance that is not done: a changed series starts its rule there
    /// (`None` when every instance is done).
    pub first_open: Option<CivilDate>,
    /// The date of the last instance, the series' end.
    pub last: CivilDate,
    pub open: u32,
    pub done: u32,
}

/// One task as the form shows it. `changed` is the stamp every change carries back.
#[derive(Clone, PartialEq, Eq)]
pub struct TaskDetail {
    pub id: TaskId,
    pub form: TaskForm,
    pub done_at: Option<UnixSecs>,
    pub changed: UnixSecs,
    pub source: TaskSource,
    pub series: Option<SeriesInfo>,
    /// The external reference n8n gave the task (`vk:42`), empty when it has none: shown read-only
    /// on the edit card, never part of the form.
    pub reference: String,
}

impl fmt::Debug for TaskDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskDetail")
            .field("id", &self.id)
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> TaskLine {
        TaskLine {
            id: TaskId::new(4).expect("id"),
            title: "Buy milk".to_string(),
            done: false,
            group: TaskGroup::Today,
            due: DueLabel::Today,
            priority: 3,
            bell: false,
            missed: false,
            project: "Household".to_string(),
            tags: vec!["home".to_string()],
            series: false,
            changed: UnixSecs::new(5),
        }
    }

    #[test]
    fn debug_never_prints_the_words() {
        let shown = format!(
            "{:?} {:?}",
            line(),
            Choice {
                id: 1,
                title: "Household".to_string(),
                archived: false,
            }
        );
        assert!(!shown.contains("milk") && !shown.contains("Household") && !shown.contains("home"));
        assert!(shown.contains("TaskLine") && shown.contains("Today"));
    }

    #[test]
    fn a_filter_is_empty_only_without_names_and_with_the_device_list() {
        assert!(TaskFilter::default().is_empty());
        for filter in [
            TaskFilter {
                project: Some("a".to_string()),
                ..TaskFilter::default()
            },
            TaskFilter {
                tag: Some("a".to_string()),
                ..TaskFilter::default()
            },
            TaskFilter {
                done: DoneFilter::Open,
                ..TaskFilter::default()
            },
        ] {
            assert!(!filter.is_empty());
        }
    }
}
