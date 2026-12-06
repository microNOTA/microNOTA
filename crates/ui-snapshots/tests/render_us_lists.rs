// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's `render_us` of Tasks and Projects next to the memo detail: the time of
//! `Renderer::render_into` for a built scene, which is what the board's `trace` line `render_us` measures on the `ui` thread (`firmware/src/ui.rs`).
//!
//! Both screens draw only the window of five rows the builder gives them, so the list's size enters
//! the draw only through the scroll indicator's thumb: the views here are the windows of a list of
//! 2 000 tasks and of 100 projects (their ends and their middle) as `agenda::screens` builds them;
//! the view build at the largest size is timed in `nota-core` (`agenda::screens` tests). The control
//! is MemoDetail, whose 42 ms on the board misses the render budget.
//! Run `cargo test -p nota-ui-snapshots --test render_us_lists -- --nocapture` to see the table.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use nota_core::agenda::model::{ProjectId, TaskId};
use nota_core::nav::Rail;
use nota_core::params::P_CAPACITY;
use nota_core::transcribe::session::Glyph;
use nota_core::view::{
    Chrome, DueLabel, ProjectLine, ProjectsView, TaskGroup, TaskLine, TasksFilter, TasksScope,
    TasksView, Window,
};
use nota_core::{BatteryReading, Frame, Theme};
use nota_ui::draw::Renderer;
use nota_ui::scene::Scene;
use nota_ui::screens::{project_list::project_list, task_list::task_list};
use nota_ui::EN;
use nota_ui_snapshots::fixtures;

const RUNS: usize = 301;
const CONTROL: &str = "memo_playing";
/// Far above any honest host time (the board is about 400 times slower than this machine): a
/// bound that only a quadratic mistake would break.
const HOST_LIMIT: Duration = Duration::from_millis(5);

fn median_render(scene: &Scene, theme: Theme) -> Duration {
    let renderer = Renderer::new(theme);
    let mut frame = Frame::white();
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            renderer.render_into(scene, &mut frame).expect("renders");
            started.elapsed()
        })
        .collect();
    times.sort();
    times[RUNS / 2]
}

fn chrome() -> Chrome {
    Chrome {
        battery: BatteryReading::new(3900, 80).expect("reading"),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

/// Five rows of the middle of a list of the largest number of tasks, a heading above the first.
fn tasks_at_capacity() -> TasksView {
    let total = P_CAPACITY.tasks as usize;
    let rows = (0..5)
        .map(|k| TaskLine {
            id: TaskId::new(k + 1).expect("id"),
            title: format!("Prepare the quarterly sprint review number {k}"),
            done: k == 4,
            group: if k == 4 {
                TaskGroup::Done
            } else {
                TaskGroup::Upcoming
            },
            starts_group: k == 0 || k == 4,
            under: None,
            due: DueLabel::Time(14 * 60),
            priority: 4,
            bell: true,
            missed: k == 2,
        })
        .collect();
    TasksView {
        scope: TasksScope::View(TasksFilter::All),
        rows,
        window: Window {
            first: total / 2,
            total,
            cursor: Some(total / 2 + 2),
        },
        open: 1_999,
        chrome: chrome(),
    }
}

fn projects_at_capacity() -> ProjectsView {
    let total = P_CAPACITY.projects as usize + 1;
    let rows = (0..5)
        .map(|k| ProjectLine {
            id: ProjectId::new(k + 1).expect("id"),
            title: format!("Project number {k}"),
            done: 7,
            total: 12,
            open: 5,
            segments: 5,
            child: false,
        })
        .collect();
    ProjectsView {
        rows,
        window: Window {
            first: total / 2,
            total,
            cursor: Some(total / 2 + 2),
        },
        chrome: chrome(),
    }
}

#[test]
fn the_render_time_of_tasks_and_projects_is_recorded_against_the_memo_detail() {
    let all = fixtures().expect("fixtures");
    let control = all
        .iter()
        .find(|f| f.name == CONTROL)
        .unwrap_or_else(|| panic!("fixture {CONTROL}"));
    let control_time = median_render(&control.scene, control.theme);
    eprintln!(
        "render_us (host, median of {RUNS}): {CONTROL} {}",
        control_time.as_micros()
    );
    let mut scenes: Vec<(String, Scene, Theme)> = [
        "ag_tasks",
        "ag_tasks_done",
        "ag_tasks_project",
        "ag_tasks_empty",
        "ag_tasks_inverted",
        "ag_projects",
    ]
    .into_iter()
    .map(|name| {
        let fixture = all
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("fixture {name}"));
        (name.to_string(), fixture.scene.clone(), fixture.theme)
    })
    .collect();
    scenes.push((
        "tasks at the largest size".to_string(),
        task_list(&tasks_at_capacity(), &EN),
        Theme::NORMAL,
    ));
    scenes.push((
        "projects at the largest size".to_string(),
        project_list(&projects_at_capacity(), &EN),
        Theme::NORMAL,
    ));
    for (name, scene, theme) in scenes {
        let spent = median_render(&scene, theme);
        let ratio = spent.as_secs_f64() / control_time.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {name} {} ({ratio:.2} x {CONTROL})",
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{name} took {spent:?}");
    }
}

/// The same two windows under the host's ceiling on drawing work: the
/// ceiling of the other lists in `tests/render_cost.rs`, since a window draws the same rows
/// whatever the list's length.
#[test]
fn tasks_and_projects_at_the_largest_size_draw_within_the_ceiling_of_the_lists() {
    let mut frame = Frame::white();
    for (name, scene) in [
        ("tasks", task_list(&tasks_at_capacity(), &EN)),
        ("projects", project_list(&projects_at_capacity(), &EN)),
    ] {
        let cost = Renderer::new(Theme::NORMAL)
            .render_counted(&scene, &mut frame)
            .expect("renders");
        eprintln!("cost {name} at the largest size: {cost:?}");
        assert!(
            cost.bit_tests <= 6_300
                && cost.blits <= 270
                && cost.spans <= 3_100
                && cost.span_pixels <= 16_500,
            "{name}: {cost:?}"
        );
    }
}
