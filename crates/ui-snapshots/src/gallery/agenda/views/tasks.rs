// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tasks' five views: `TODAY` (due today, then the
//! overdue), `WEEK` (due within the week's days, none overdue), `OVERDUE`, `INBOX` (the open tasks
//! of the Inbox project, any date) and `ALL` (the groups, overdue after `NO DATE`), drawn by the real `task_list` from the view the App gives:
//! the header names the view and its open count (`TODAY · 3`) and
//! the chord's entry the view it leads to, both from `TasksScope::View` and `label_state`.

use nota_core::agenda::model::TaskId;
use nota_core::time::Weekday;
use nota_core::view::{DueLabel, TaskGroup, TaskLine, TasksFilter, TasksScope, TasksView, Window};
use nota_core::Theme;
use nota_ui::screens::task_list::task_list;
use nota_ui::{Scene, EN};

use super::super::{chrome, date};
use super::Fallible;
use crate::{need, Fixture};

struct T {
    title: &'static str,
    group: TaskGroup,
    due: DueLabel,
    inbox: bool,
    week: bool,
    priority: u8,
    bell: bool,
}

fn sample() -> Fallible<Vec<T>> {
    let t = |title, group, due, inbox, week| T {
        title,
        group,
        due,
        inbox,
        week,
        priority: 0,
        bell: false,
    };
    Ok(vec![
        T {
            bell: true,
            ..t(
                "Call the dentist",
                TaskGroup::Today,
                DueLabel::Time(14 * 60),
                false,
                true,
            )
        },
        t(
            "Pick up the parcel",
            TaskGroup::Today,
            DueLabel::Today,
            true,
            true,
        ),
        T {
            priority: 3,
            ..t(
                "Prepare the sprint review",
                TaskGroup::Upcoming,
                DueLabel::Weekday(Weekday::Fri),
                false,
                true,
            )
        },
        t(
            "Book the train to Hamburg",
            TaskGroup::Upcoming,
            DueLabel::Weekday(Weekday::Mon),
            true,
            true,
        ),
        t(
            "Renew the passport",
            TaskGroup::Upcoming,
            DueLabel::Date(date(11, 12)?),
            false,
            false,
        ),
        t(
            "Read the battery paper",
            TaskGroup::NoDate,
            DueLabel::None,
            true,
            false,
        ),
        t(
            "Order a new case",
            TaskGroup::NoDate,
            DueLabel::None,
            true,
            false,
        ),
        T {
            priority: 4,
            ..t(
                "Send the invoice to Berger",
                TaskGroup::Overdue,
                DueLabel::Date(date(10, 21)?),
                false,
                false,
            )
        },
        t(
            "Return the library book",
            TaskGroup::Overdue,
            DueLabel::Date(date(10, 28)?),
            false,
            false,
        ),
    ])
}

fn shown(view: TasksFilter, t: &T) -> bool {
    match view {
        TasksFilter::Today => matches!(t.group, TaskGroup::Overdue | TaskGroup::Today),
        TasksFilter::Week => t.week,
        TasksFilter::Overdue => t.group == TaskGroup::Overdue,
        TasksFilter::Inbox => t.inbox,
        TasksFilter::All => true,
    }
}

fn tasks_view(view: TasksFilter) -> Fallible<TasksView> {
    let mut previous = None;
    let rows: Vec<TaskLine> = sample()?
        .iter()
        .filter(|t| shown(view, t))
        .enumerate()
        .map(|(i, t)| {
            let starts_group = previous != Some(t.group);
            previous = Some(t.group);
            Ok(TaskLine {
                id: need(TaskId::new(i as u32 + 1), "task id")?,
                title: t.title.to_string(),
                done: false,
                group: t.group,
                starts_group,
                under: None,
                due: t.due,
                priority: t.priority,
                bell: t.bell,
                missed: false,
            })
        })
        .collect::<Fallible<_>>()?;
    let open = rows.len() as u32;
    Ok(TasksView {
        scope: TasksScope::View(view),
        window: Window {
            first: 0,
            total: rows.len(),
            cursor: Some(0),
        },
        rows,
        open,
        chrome: chrome(),
    })
}

fn sheet(view: TasksFilter) -> Fallible<Scene> {
    Ok(task_list(&tasks_view(view)?, &EN))
}

/// The five views in the chord's order.
const ORDER: [TasksFilter; 5] = [
    TasksFilter::Today,
    TasksFilter::Week,
    TasksFilter::Overdue,
    TasksFilter::Inbox,
    TasksFilter::All,
];

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut out = Vec::new();
    for view in ORDER {
        let name = EN.label(view.label()).to_lowercase();
        out.push(Fixture::themed(
            &format!("views_tasks_{name}"),
            sheet(view)?,
            Theme::NORMAL,
        ));
    }
    out.push(Fixture::themed(
        "views_tasks_today_inverted",
        sheet(TasksFilter::Today)?,
        Theme::INVERTED,
    ));
    Ok(out)
}
