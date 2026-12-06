// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tasks and a project's tasks, Projects and the Questions list. They are drawn by the real screens
//! (`nota_ui::screens::{task_list, project_list, question_list}`) from the sample views below.

use nota_core::agenda::model::{ProjectId, QuestionId, TaskId};
use nota_core::time::Weekday;
use nota_core::view::{
    DueLabel, ProjectLine, ProjectsView, QuestionLine, QuestionsView, TaskGroup, TaskLine,
    TasksFilter, TasksScope, TasksView, Window,
};
use nota_core::Theme;
use nota_ui::screens::{
    project_list::project_list, question_list::question_list, task_list::task_list,
};
use nota_ui::EN;

use super::{chrome, date, slim_chrome, Fallible};
use crate::{need, Fixture};

// --- the sample agenda --------------------------------------------------------------------------

struct T {
    title: &'static str,
    done: bool,
    group: TaskGroup,
    due: DueLabel,
    priority: u8,
    bell: bool,
    missed: bool,
}

fn line(n: u32, t: &T, starts_group: bool) -> Fallible<TaskLine> {
    Ok(TaskLine {
        id: need(TaskId::new(n), "task id")?,
        title: t.title.to_string(),
        done: t.done,
        group: t.group,
        starts_group,
        under: None,
        due: t.due,
        priority: t.priority,
        bell: t.bell,
        missed: t.missed,
    })
}

fn all_tasks() -> Fallible<Vec<TaskLine>> {
    let sample = [
        T {
            title: "Send the invoice to Berger",
            done: false,
            group: TaskGroup::Overdue,
            due: DueLabel::Date(date(10, 21)?),
            priority: 4,
            bell: false,
            missed: false,
        },
        T {
            title: "Call the dentist",
            done: false,
            group: TaskGroup::Today,
            due: DueLabel::Time(14 * 60),
            priority: 0,
            bell: true,
            missed: false,
        },
        T {
            title: "Pick up the parcel",
            done: false,
            group: TaskGroup::Today,
            due: DueLabel::Today,
            priority: 0,
            bell: false,
            missed: true,
        },
        T {
            title: "Prepare the sprint review",
            done: false,
            group: TaskGroup::Upcoming,
            due: DueLabel::Weekday(Weekday::Fri),
            priority: 3,
            bell: true,
            missed: false,
        },
        T {
            title: "Read the battery paper",
            done: false,
            group: TaskGroup::NoDate,
            due: DueLabel::None,
            priority: 0,
            bell: false,
            missed: false,
        },
        T {
            title: "Order oat milk",
            done: true,
            group: TaskGroup::Done,
            due: DueLabel::None,
            priority: 0,
            bell: false,
            missed: false,
        },
        T {
            title: "Book the train to Hamburg",
            done: true,
            group: TaskGroup::Done,
            due: DueLabel::Date(date(10, 20)?),
            priority: 0,
            bell: false,
            missed: false,
        },
    ];
    let mut previous = None;
    sample
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let starts = previous != Some(t.group);
            previous = Some(t.group);
            line(i as u32 + 1, t, starts)
        })
        .collect()
}

/// The Tasks screen showing the rows `first..` of the sample, the cursor on `cursor`.
pub(super) fn tasks_view(first: usize, cursor: usize, scope: TasksScope) -> Fallible<TasksView> {
    let all = all_tasks()?;
    let total = all.len();
    let mut rows: Vec<TaskLine> = all.into_iter().skip(first).collect();
    if let Some(row) = rows.first_mut() {
        row.starts_group = true;
    }
    Ok(TasksView {
        scope,
        rows,
        window: Window {
            first,
            total,
            cursor: Some(cursor),
        },
        open: 5,
        chrome: chrome(),
    })
}

/// A window of Tasks as the builder gives it: `rows` from the whole list's row `first`, a heading
/// where the group changes (the first row of a window inside a group has none: the screen adds it).
fn window_of_tasks(
    rows: Vec<TaskLine>,
    first: usize,
    total: usize,
    cursor: usize,
    scope: TasksScope,
) -> TasksView {
    let mut previous = None;
    let rows: Vec<TaskLine> = rows
        .into_iter()
        .map(|mut row| {
            row.starts_group = previous != Some(row.group);
            previous = Some(row.group);
            row
        })
        .collect();
    TasksView {
        scope,
        open: rows.iter().filter(|t| !t.done).count() as u32,
        rows,
        window: Window {
            first,
            total,
            cursor: Some(cursor),
        },
        chrome: chrome(),
    }
}

/// One task of each group: the headings leave the fifth row no room unless a row above gives way.
fn five_groups() -> Fallible<Vec<TaskLine>> {
    let all = all_tasks()?;
    Ok([0, 1, 3, 4, 5]
        .into_iter()
        .map(|at| all[at].clone())
        .collect())
}

/// A long title with every mark and a date: the title gives way to the marks and the label.
fn crowded_task() -> Fallible<TaskLine> {
    line(
        20,
        &T {
            title: "Prepare the quarterly review of the whole battery programme",
            done: false,
            group: TaskGroup::Overdue,
            due: DueLabel::Date(date(10, 19)?),
            priority: 5,
            bell: true,
            missed: true,
        },
        true,
    )
}

fn lone_project() -> Fallible<ProjectsView> {
    let mut view = projects_view(0)?;
    view.rows.truncate(1);
    view.window = Window {
        first: 0,
        total: 1,
        cursor: Some(0),
    };
    Ok(view)
}

/// Five of a hundred projects, the window in the middle of the list.
fn scrolled_projects() -> Fallible<ProjectsView> {
    let mut view = projects_view(2)?;
    view.rows.push(ProjectLine {
        id: need(ProjectId::new(5), "project id")?,
        title: "A project whose title is far too long for the line".to_string(),
        done: 3,
        total: 10,
        open: 7,
        segments: 3,
        child: false,
    });
    view.window = Window {
        first: 40,
        total: 101,
        cursor: Some(42),
    };
    Ok(view)
}

fn empty_tasks() -> TasksView {
    TasksView {
        scope: TasksScope::View(TasksFilter::All),
        rows: Vec::new(),
        window: Window {
            first: 0,
            total: 0,
            cursor: None,
        },
        open: 0,
        chrome: slim_chrome(),
    }
}

pub(super) fn projects_view(cursor: usize) -> Fallible<ProjectsView> {
    let rows = [
        ("Inbox", 2, 5),
        ("microNOTA", 7, 12),
        ("House", 0, 3),
        ("Holiday in Portugal", 4, 4),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (title, done, total))| {
        Ok(ProjectLine {
            id: need(ProjectId::new(i as u32 + 1), "project id")?,
            title: title.to_string(),
            done,
            total,
            open: total - done,
            segments: (done * 10).checked_div(total).map_or(0, |s| s as u8),
            child: false,
        })
    })
    .collect::<Fallible<Vec<_>>>()?;
    Ok(ProjectsView {
        window: Window {
            first: 0,
            total: rows.len(),
            cursor: Some(cursor),
        },
        rows,
        chrome: chrome(),
    })
}

pub(super) fn questions_view(cursor: usize) -> Fallible<QuestionsView> {
    let rows = [
        (Some("Which dentist appointment?"), Some(date(10, 20)?)),
        (Some("Repeat the review every week?"), Some(date(10, 22)?)),
        (None, None),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (text, asked))| {
        Ok(QuestionLine {
            id: need(QuestionId::new(i as u32 + 1), "question id")?,
            text: text.map(str::to_string),
            asked,
            day: None,
        })
    })
    .collect::<Fallible<Vec<_>>>()?;
    Ok(QuestionsView {
        window: Window {
            first: 0,
            total: rows.len(),
            cursor: Some(cursor),
        },
        rows,
        chrome: chrome(),
    })
}

/// One question alone: no shorts, B long opens it.
fn one_question() -> Fallible<QuestionsView> {
    let mut view = questions_view(0)?;
    view.rows.truncate(1);
    view.window.total = 1;
    Ok(view)
}

/// The window in the middle of 40 questions.
fn scrolled_questions() -> Fallible<QuestionsView> {
    let rows = (0..5)
        .map(|i| {
            Ok(QuestionLine {
                id: need(QuestionId::new(i + 11), "question id")?,
                text: Some(format!("Which of the {} did you mean?", i + 11)),
                asked: Some(date(10, 10 + i as u8)?),
                day: None,
            })
        })
        .collect::<Fallible<Vec<_>>>()?;
    Ok(QuestionsView {
        window: Window {
            first: 10,
            total: 40,
            cursor: Some(12),
        },
        rows,
        chrome: chrome(),
    })
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let empty_questions = QuestionsView {
        rows: Vec::new(),
        window: Window {
            first: 0,
            total: 0,
            cursor: None,
        },
        chrome: slim_chrome(),
    };
    let sheets = vec![
        (
            "ag_tasks",
            task_list(&tasks_view(0, 1, TasksScope::View(TasksFilter::All))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_done",
            task_list(&tasks_view(3, 6, TasksScope::View(TasksFilter::All))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_project",
            task_list(
                &tasks_view(0, 0, TasksScope::Project("microNOTA".to_string()))?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_empty",
            task_list(&empty_tasks(), &EN),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_project_empty",
            task_list(
                &TasksView {
                    scope: TasksScope::Project("House".to_string()),
                    ..empty_tasks()
                },
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_five_groups",
            task_list(
                &window_of_tasks(five_groups()?, 0, 5, 4, TasksScope::View(TasksFilter::All)),
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_mid_group",
            task_list(
                &window_of_tasks(
                    all_tasks()?.into_iter().skip(2).take(3).collect(),
                    2,
                    7,
                    3,
                    TasksScope::View(TasksFilter::All),
                ),
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_crowded",
            task_list(
                &window_of_tasks(
                    vec![crowded_task()?],
                    0,
                    1,
                    0,
                    TasksScope::View(TasksFilter::All),
                ),
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_projects_alone",
            project_list(&lone_project()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_projects_scrolled",
            project_list(&scrolled_projects()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_tasks_inverted",
            task_list(&tasks_view(0, 1, TasksScope::View(TasksFilter::All))?, &EN),
            Theme::INVERTED,
        ),
        (
            "ag_projects",
            project_list(&projects_view(1)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_questions",
            question_list(&questions_view(0)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_questions_alone",
            question_list(&one_question()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_questions_scrolled",
            question_list(&scrolled_questions()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_questions_empty",
            question_list(&empty_questions, &EN),
            Theme::NORMAL,
        ),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}
