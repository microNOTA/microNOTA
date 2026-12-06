// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The contact sheet of the review's changes: the pictures the screens were built to, composed from the real drawers' scenes and
//! changed here where the screen does not draw them yet. `home` has Home's strip and timeline,
//! `calendar` the week and month views; this file has the workbench's pills, the Menu's
//! emphasised question count, the toast's hatched step, the slim rail of a screen without a B
//! gesture and the frames of the sideways scroll.

mod calendar;
mod home;

use nota_core::marquee::Plan;
use nota_core::nav::Rail;
use nota_core::view::{
    Bench, CalendarView, MemoCount, MenuCounts, MenuView, Panel, Pill, PlayState, Stop,
    TasksFilter, TasksScope, TasksView, ToastKind, ToastView, ViewModel, Window,
};
use nota_core::Theme;
use nota_ui::screens::{day::day, menu::menu, task_list::task_list, workbench::workbench};
use nota_ui::{Scene, EN};

use super::{chrome, lists, workbench as bench, Fallible};
use crate::Fixture;

// --- the workbench's pills ---------------------------------------------------------------------

/// The workbench with `pills` (a memo makes at most 10 tasks and 10 events, so two
/// digits are the most a count shows), drawn by the real drawer: equal gaps from two pills on,
/// `EDITS` without its number when the gap would be too small, a lone pill at the column's left
/// edge under the title (the user's choice).
fn pills_sheet(pills: Vec<(Pill, u32)>, rail: Rail) -> Fallible<Scene> {
    let mut view = bench::organised(Stop::Play, PlayState::Stopped)?;
    view.pills = pills;
    view.chrome.rail = rail;
    Ok(workbench(&view, &EN))
}

// --- the Menu's question count -----------------------------------------------------------------

fn menu_view(cursor: usize, questions: u32, rail: Rail) -> MenuView {
    let mut view = MenuView::new(MemoCount::Count(47), cursor, chrome().battery, rail);
    view.counts = Some(MenuCounts {
        tasks: 5,
        events: 4,
        projects: 3,
        questions,
    });
    view
}

/// The Menu with the `05 Clarify` count in a dotted frame when it is over 0 (the user's choice),
/// drawn by the real drawer.
fn menu_sheet(cursor: usize, questions: u32, rail: Rail) -> Scene {
    menu(&menu_view(cursor, questions, rail), &EN)
}

// --- the toast's countdown ---------------------------------------------------------------------

/// The toast over Tasks after `steps` fifths of the toast's time, drawn by the real `toast::over`: the
/// full segments from the left, the last full one of the step before hatched, the rest empty. The
/// hatch is drawn plain inside the panel, whose inside is inverted, so it comes out as ink with
/// paper lines on the light theme and as paper with ink lines on the inverted one.
fn toast_sheet(steps: u8) -> Fallible<Scene> {
    let under = ViewModel::TaskList(lists::tasks_view(0, 1, TasksScope::View(TasksFilter::All))?);
    let model = ViewModel::Toast {
        under: Box::new(under),
        toast: ToastView {
            kind: ToastKind::Done,
            countdown: Some(ToastView::FULL - steps),
        },
    };
    Ok(nota_ui::view(&model))
}

// --- the slim rail of a screen without a B gesture ----------------------------------------------

fn empty_tasks(rail: Rail) -> TasksView {
    let mut chrome = chrome();
    chrome.rail = rail;
    TasksView {
        scope: TasksScope::View(TasksFilter::All),
        rows: Vec::new(),
        window: Window {
            first: 0,
            total: 0,
            cursor: None,
        },
        open: 0,
        chrome,
    }
}

fn no_clock_calendar(rail: Rail) -> CalendarView {
    let mut chrome = chrome();
    chrome.rail = rail;
    CalendarView {
        day: None,
        is_today: false,
        events: Vec::new(),
        cursor: None,
        hours: (8, 18),
        now_min: None,
        due: 0,
        still: true,
        alone: false,
        chord: None,
        chrome,
    }
}

// --- the sideways scroll -----------------------------------------------------------------------

/// Where one frame of the scroll stands.
#[derive(Clone, Copy)]
enum Frame {
    /// At rest or before the delay: the row as today, cut with an ellipsis.
    Rest,
    /// After `n` steps.
    Step(u32),
    /// At the end, held.
    End,
}

/// Tasks with the cursor on the long first row, its title scrolled to `frame`, drawn by the real
/// path: `nota_ui::cut` measures the row, `nota_core::marquee::Plan` gives the step, and the
/// application's `ViewModel::Scrolled` is what the drawer scrolls.
fn scroll_sheet(frame: Frame, rail: Rail) -> Fallible<Scene> {
    let mut view = lists::tasks_view(0, 0, TasksScope::View(TasksFilter::All))?;
    view.chrome.rail = rail;
    let under = ViewModel::TaskList(view);
    let offset = match frame {
        Frame::Rest => return Ok(nota_ui::view(&under)),
        Frame::Step(n) => scroll_plan(&under)?.offset(n),
        Frame::End => scroll_plan(&under)?.offset(u32::MAX),
    };
    Ok(nota_ui::view(&ViewModel::Scrolled {
        under: Box::new(under),
        offset,
    }))
}

/// `under` with the cursor row's title scrolled `n` steps, by the same path as `scroll_sheet`.
fn scrolled(under: ViewModel, steps: u32) -> Fallible<Scene> {
    let offset = scroll_plan(&under)?.offset(steps);
    Ok(nota_ui::view(&ViewModel::Scrolled {
        under: Box::new(under),
        offset,
    }))
}

/// The other lists whose cursor row scrolls: Projects, Questions and the
/// workbench's item rows, each with a title that does not fit, four steps in.
fn scroll_lists() -> Fallible<Vec<(&'static str, Scene)>> {
    let mut projects = lists::projects_view(1)?;
    projects.rows[1].title = "Quarterly review of the battery plan".to_string();
    let mut questions = lists::questions_view(0)?;
    questions.rows[0].text = Some(
        "Which of the two dentist appointments did you mean, Tuesday or Thursday?".to_string(),
    );
    let mut bench_view = bench::organised(Bench::List(Pill::Tasks, 0), PlayState::Stopped)?;
    if let Panel::Tasks(tasks) = &mut bench_view.panel {
        tasks[0].title = "Prepare the quarterly battery review".to_string();
    }
    Ok(vec![
        (
            "rv_scroll_projects",
            scrolled(ViewModel::ProjectList(projects), 4)?,
        ),
        (
            "rv_scroll_questions",
            scrolled(ViewModel::QuestionList(questions), 4)?,
        ),
        (
            "rv_scroll_workbench",
            scrolled(ViewModel::Workbench(bench_view), 4)?,
        ),
    ])
}

fn scroll_plan(under: &ViewModel) -> Fallible<Plan> {
    let cut = nota_ui::cut(under).ok_or("the sheet's first row is not cut")?;
    Plan::of(cut).ok_or_else(|| "the sheet's first row fits".into())
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut all = home::fixtures()?;
    all.extend(calendar::fixtures()?);
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: String, scene: Scene, theme: Theme| sheets.push((name, scene, theme));

    for (rail, suffix) in [(Rail::Expanded, ""), (Rail::Slim, "_slim")] {
        let p = |t, e, c| vec![(Pill::Tasks, t), (Pill::Events, e), (Pill::Changes, c)];
        for (t, e, c) in [(3, 2, 3), (1, 1, 1), (10, 10, 3), (10, 10, 15)] {
            let name = format!("rv_pills_{t}_{e}_{c}{suffix}");
            add(name, pills_sheet(p(t, e, c), rail)?, Theme::NORMAL);
        }
    }
    for (name, pills) in [
        ("rv_pills_one", vec![(Pill::Tasks, 1)]),
        ("rv_pills_two", vec![(Pill::Tasks, 2), (Pill::Events, 1)]),
        (
            "rv_pills_edits_alone",
            vec![(Pill::Events, 1), (Pill::Changes, 1)],
        ),
    ] {
        add(
            name.into(),
            pills_sheet(pills, Rail::Expanded)?,
            Theme::NORMAL,
        );
    }

    for (name, cursor, questions, rail, theme) in [
        ("rv_menu", 0, 3, Rail::Expanded, Theme::NORMAL),
        ("rv_menu_cursor", 4, 3, Rail::Expanded, Theme::NORMAL),
        ("rv_menu_12", 0, 12, Rail::Expanded, Theme::NORMAL),
        ("rv_menu_slim", 4, 3, Rail::Slim, Theme::NORMAL),
        ("rv_menu_inverted", 0, 3, Rail::Expanded, Theme::INVERTED),
        (
            "rv_menu_cursor_inverted",
            4,
            3,
            Rail::Expanded,
            Theme::INVERTED,
        ),
        ("rv_menu_none", 0, 0, Rail::Expanded, Theme::NORMAL),
        ("rv_menu_none_cursor", 4, 0, Rail::Expanded, Theme::NORMAL),
    ] {
        add(name.into(), menu_sheet(cursor, questions, rail), theme);
    }

    for steps in 0..5 {
        add(
            format!("rv_toast_{steps}"),
            toast_sheet(steps)?,
            Theme::NORMAL,
        );
        add(
            format!("rv_toast_{steps}_inverted"),
            toast_sheet(steps)?,
            Theme::INVERTED,
        );
    }

    let slim_tasks = task_list(&empty_tasks(Rail::Slim), &EN);
    add("rv_slim_tasks_empty".into(), slim_tasks, Theme::NORMAL);
    for (name, theme) in [
        ("rv_slim_calendar_no_clock", Theme::NORMAL),
        ("rv_slim_calendar_no_clock_inverted", Theme::INVERTED),
    ] {
        add(name.into(), day(&no_clock_calendar(Rail::Slim), &EN), theme);
    }

    for (rail, suffix) in [(Rail::Expanded, ""), (Rail::Slim, "_slim")] {
        for (frame, tag) in [
            (Frame::Rest, "0_rest"),
            (Frame::Step(1), "1_step"),
            (Frame::Step(4), "2_middle"),
            (Frame::End, "3_end"),
        ] {
            let name = format!("rv_scroll_{tag}{suffix}");
            add(name, scroll_sheet(frame, rail)?, Theme::NORMAL);
        }
    }

    for (name, scene) in scroll_lists()? {
        add(name.into(), scene, Theme::NORMAL);
    }

    all.extend(
        sheets
            .into_iter()
            .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme)),
    );
    Ok(all)
}
