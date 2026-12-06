// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lists that fill the screen Projects and
//! Questions in 27 px rows, six to a page, and Tasks with one, three and five groups, each with
//! the cursor on the first, a middle and the last row, at both rail widths where the width
//! matters. They call the real drawers over windows built as the app builds them
//! (`nota_core::agenda::screens::window_of` with `K_WINDOW.rows`); the memo list's own
//! fixtures (`memos_first`, `memos_middle`, `memos_last`) show its six rows.

use nota_core::agenda::model::{ProjectId, QuestionId, TaskId};
use nota_core::agenda::screens::window_of;
use nota_core::nav::Rail;
use nota_core::params::K_WINDOW;
use nota_core::view::{
    DueLabel, ProjectLine, ProjectsView, QuestionLine, QuestionsView, TaskGroup, TaskLine,
    TasksFilter, TasksScope, TasksView,
};
use nota_core::Theme;
use nota_ui::screens::{
    project_list::project_list, question_list::question_list, task_list::task_list,
};
use nota_ui::{Scene, EN};

use super::{chrome, date, Fallible};
use crate::{need, Fixture};

const ROWS: usize = K_WINDOW.rows as usize;

const TITLES: [&str; 12] = [
    "Send the invoice to Berger",
    "Call the dentist",
    "Pick up the parcel",
    "Prepare the sprint review",
    "Read the battery paper",
    "Order oat milk",
    "Book the train to Hamburg",
    "Water the plants",
    "Renew the library card",
    "Write to the landlord",
    "Back up the photos",
    "Plan the weekend",
];

fn chrome_at(rail: Rail) -> nota_core::view::Chrome {
    nota_core::view::Chrome { rail, ..chrome() }
}

/// `n` tasks of each `(group, n)`, in order, the due label that fits the group.
fn task_lines(groups: &[(TaskGroup, usize)]) -> Fallible<Vec<TaskLine>> {
    let mut lines = Vec::new();
    for &(group, n) in groups {
        for _ in 0..n {
            let at = lines.len();
            let due = match group {
                TaskGroup::Overdue => DueLabel::Date(date(10, 20 + (at % 5) as u8)?),
                TaskGroup::Today => DueLabel::Time((9 + at as u16 % 8) * 60),
                TaskGroup::Upcoming => DueLabel::Date(date(11, 2 + (at % 20) as u8)?),
                TaskGroup::NoDate | TaskGroup::Done => DueLabel::None,
            };
            lines.push(TaskLine {
                id: need(TaskId::new(at as u32 + 1), "task id")?,
                title: TITLES[at % TITLES.len()].to_string(),
                done: group == TaskGroup::Done,
                group,
                starts_group: false,
                under: None,
                due,
                priority: if at % 4 == 0 { 3 } else { 0 },
                bell: at % 3 == 1,
                missed: false,
            });
        }
    }
    Ok(lines)
}

/// The window of Tasks the builder makes around `cursor`: `starts_group` is the whole list's.
fn tasks_view(all: &[TaskLine], cursor: usize, rail: Rail) -> TasksView {
    let (first, end, window) = window_of(all.len(), cursor, ROWS);
    let rows = (first..end)
        .map(|at| TaskLine {
            starts_group: at == 0 || all[at - 1].group != all[at].group,
            ..all[at].clone()
        })
        .collect();
    TasksView {
        scope: TasksScope::View(TasksFilter::All),
        rows,
        window,
        open: all.iter().filter(|t| !t.done).count() as u32,
        chrome: chrome_at(rail),
    }
}

pub(super) fn projects_view(total: usize, cursor: usize, rail: Rail) -> Fallible<ProjectsView> {
    const NAMES: [&str; 9] = [
        "Inbox",
        "microNOTA",
        "House",
        "Holiday in Portugal",
        "Taxes 2026",
        "Garden shed",
        "Reading list",
        "Bike repairs",
        "A project whose title is far too long for the line",
    ];
    let (first, end, window) = window_of(total, cursor, ROWS);
    let rows = (first..end)
        .map(|at| {
            let all = 3 + (at as u32 * 5) % 11;
            let done = (at as u32 * 7) % (all + 1);
            Ok(ProjectLine {
                id: need(ProjectId::new(at as u32 + 1), "project id")?,
                title: NAMES[at % NAMES.len()].to_string(),
                done,
                total: all,
                open: all - done,
                segments: (done * 10 / all) as u8,
                child: false,
            })
        })
        .collect::<Fallible<Vec<_>>>()?;
    Ok(ProjectsView {
        rows,
        window,
        chrome: chrome_at(rail),
    })
}

pub(super) fn questions_view(total: usize, cursor: usize, rail: Rail) -> Fallible<QuestionsView> {
    const TEXTS: [&str; 5] = [
        "Which dentist appointment?",
        "Repeat the review every week?",
        "Is it the 14th or the 15th?",
        "Which of the two Bergers did you mean?",
        "Should the reminder come the day before?",
    ];
    let (first, end, window) = window_of(total, cursor, ROWS);
    let rows = (first..end)
        .map(|at| {
            Ok(QuestionLine {
                id: need(QuestionId::new(at as u32 + 1), "question id")?,
                text: (at % 7 != 6).then(|| TEXTS[at % TEXTS.len()].to_string()),
                asked: Some(date(10, 14 + (at % 14) as u8)?),
                day: None,
            })
        })
        .collect::<Fallible<Vec<_>>>()?;
    Ok(QuestionsView {
        rows,
        window,
        chrome: chrome_at(rail),
    })
}

fn tasks_sheets(name: &str, groups: &[(TaskGroup, usize)], out: &mut Vec<Fixture>) -> Fallible<()> {
    let all = task_lines(groups)?;
    let last = all.len() - 1;
    for (at, cursor) in [("first", 0), ("mid", last / 2), ("last", last)] {
        let scene = task_list(&tasks_view(&all, cursor, Rail::Expanded), &EN);
        out.push(Fixture::themed(
            &format!("fl_tasks_{name}_{at}"),
            scene,
            Theme::NORMAL,
        ));
    }
    let slim = task_list(&tasks_view(&all, last / 2, Rail::Slim), &EN);
    out.push(Fixture::themed(
        &format!("fl_tasks_{name}_mid_slim"),
        slim,
        Theme::NORMAL,
    ));
    Ok(())
}

fn list_sheets(
    name: &str,
    total: usize,
    scene: impl Fn(usize, Rail) -> Fallible<Scene>,
    out: &mut Vec<Fixture>,
) -> Fallible<()> {
    let last = total - 1;
    for (at, cursor) in [("first", 0), ("mid", last / 2), ("last", last)] {
        let fixture = format!("fl_{name}_{at}");
        out.push(Fixture::themed(
            &fixture,
            scene(cursor, Rail::Expanded)?,
            Theme::NORMAL,
        ));
    }
    out.push(Fixture::themed(
        &format!("fl_{name}_mid_slim"),
        scene(last / 2, Rail::Slim)?,
        Theme::NORMAL,
    ));
    Ok(())
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut out = Vec::new();
    tasks_sheets("1g", &[(TaskGroup::NoDate, 9)], &mut out)?;
    tasks_sheets(
        "3g",
        &[
            (TaskGroup::Overdue, 2),
            (TaskGroup::Today, 4),
            (TaskGroup::Upcoming, 5),
        ],
        &mut out,
    )?;
    tasks_sheets(
        "5g",
        &[
            (TaskGroup::Overdue, 2),
            (TaskGroup::Today, 3),
            (TaskGroup::Upcoming, 3),
            (TaskGroup::NoDate, 3),
            (TaskGroup::Done, 3),
        ],
        &mut out,
    )?;
    list_sheets(
        "projects",
        9,
        |cursor, rail| Ok(project_list(&projects_view(9, cursor, rail)?, &EN)),
        &mut out,
    )?;
    list_sheets(
        "questions",
        9,
        |cursor, rail| Ok(question_list(&questions_view(9, cursor, rail)?, &EN)),
        &mut out,
    )?;
    Ok(out)
}
