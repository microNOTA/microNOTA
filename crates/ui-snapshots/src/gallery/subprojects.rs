// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sub-projects on the device: the Projects screen with `Work` counting its own tasks and those of its sub-projects
//! `Alpha` and `Beta` (indented below it), and the Tasks screen of `Work` opened: its own tasks in their groups, then
//! `ALPHA` and `BETA` each as one section. Every picture is the real drawer's scene over the views the core builds
//! (`projects_view`, `TaskOrder::view`) from a real agenda.

use nota_core::agenda::index::Moment;
use nota_core::agenda::model::{Agenda, ProjectId, Source, Sym, Task, TaskBody, When};
use nota_core::agenda::screens::{projects_view, TaskOrder};
use nota_core::date::CivilDate;
use nota_core::nav::Rail;
use nota_core::params::K_WINDOW;
use nota_core::time::UnixSecs;
use nota_core::tz::{unix_from_civil, UTC};
use nota_core::view::{Chrome, TasksFilter};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::{project_list::project_list, task_list::task_list};
use nota_ui::EN;

use crate::{need, Fallible, Fixture};

const ROWS: usize = K_WINDOW.rows as usize;

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        web: None,
        rail: Rail::Expanded,
        glyph: Default::default(),
    }
}

/// Wednesday 4 Nov at noon, local = UTC.
fn wednesday() -> Fallible<Moment> {
    let local = need(
        nota_core::time::LocalTime::new(2026, 11, 4, 12, 0, 0),
        "now",
    )?;
    need(Moment::at(unix_from_civil(&local), &UTC), "moment")
}

struct Tree {
    agenda: Agenda,
    zone: Sym,
    work: ProjectId,
    alpha: ProjectId,
}

impl Tree {
    fn project(&mut self, title: &str) -> Fallible<ProjectId> {
        need(
            self.agenda.add_project(title, "", UnixSecs::new(1)).ok(),
            "project",
        )
    }

    fn task(
        &mut self,
        project: ProjectId,
        title: &str,
        due: Option<(u8, u8)>,
        done: bool,
    ) -> Fallible<()> {
        let title = need(self.agenda.add_text(title).ok(), "title")?;
        let mut body = TaskBody::new(title, project);
        if let Some((month, day)) = due {
            body.due = Some(When {
                date: need(CivilDate::new(2026, month, day), "date")?,
                clock: None,
                zone: self.zone,
            });
        }
        need(
            self.agenda
                .add_task(|id| {
                    let mut task = Task::new(id, body, Source::Page, UnixSecs::new(1));
                    task.done = done;
                    task.done_at = done.then(|| UnixSecs::new(1_793_700_000));
                    task
                })
                .ok(),
            "task",
        )?;
        Ok(())
    }
}

/// `Inbox`, `Work` (two own tasks, one done) with `Alpha` (three) and `Beta` (two, one done), `Home`.
fn tree() -> Fallible<Tree> {
    let mut agenda = Agenda::new();
    let zone = need(agenda.intern_zone("UTC").ok(), "zone")?;
    let mut t = Tree {
        agenda,
        zone,
        work: ProjectId::INBOX,
        alpha: ProjectId::INBOX,
    };
    t.work = t.project("Work")?;
    t.alpha = t.project("Alpha")?;
    let beta = t.project("Beta")?;
    let home = t.project("Home")?;
    for child in [t.alpha, beta] {
        need(t.agenda.set_parent(child, Some(t.work)).ok(), "parent")?;
    }
    t.task(ProjectId::INBOX, "Pay the energy bill", None, false)?;
    t.task(t.work, "Book the offsite", Some((11, 12)), false)?;
    t.task(t.work, "Send the invoice", None, true)?;
    t.task(t.alpha, "Write the demo script", Some((11, 5)), false)?;
    t.task(t.alpha, "Fix the build", Some((11, 4)), false)?;
    t.task(t.alpha, "Ask Ana for slides", None, false)?;
    t.task(beta, "Plan the sprint", Some((11, 9)), false)?;
    t.task(beta, "Retro notes", None, true)?;
    t.task(home, "Paint the door", None, false)?;
    Ok(t)
}

pub(crate) fn fixtures() -> Fallible<Vec<Fixture>> {
    let t = tree()?;
    let now = wednesday()?;
    let projects = |cursor| project_list(&projects_view(&t.agenda, cursor, ROWS, chrome()), &EN);
    let tasks = |project, cursor| {
        let order = TaskOrder::build(&t.agenda, Some(project), TasksFilter::All, Some(&now));
        task_list(
            &order.view(&t.agenda, Some(project), Some(&now), cursor, ROWS, chrome()),
            &EN,
        )
    };
    Ok(vec![
        Fixture::themed("subprojects_projects", projects(1), Theme::NORMAL),
        Fixture::themed("subprojects_projects_child", projects(2), Theme::NORMAL),
        Fixture::themed(
            "subprojects_projects_inverted",
            projects(1),
            Theme::INVERTED,
        ),
        Fixture::themed("subprojects_tasks_parent", tasks(t.work, 0), Theme::NORMAL),
        Fixture::themed("subprojects_tasks_section", tasks(t.work, 4), Theme::NORMAL),
        Fixture::themed("subprojects_tasks_child", tasks(t.alpha, 0), Theme::NORMAL),
    ])
}
