// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's `render_us` of Questions, a question and the Reminder next to the memo detail:
//! the time of `Renderer::render_into` for a built scene, which is what the board's `trace` line `render_us` measures on the `ui` thread. The
//! three screens draw at most five rows (the list), a paragraph and three candidate rows (a
//! question) or a few lines (the Reminder), so the list's size does not enter the draw. The control
//! is MemoDetail, whose 42 ms on the board misses the render budget.
//! Run `cargo test -p nota-ui-snapshots --test render_us_questions -- --nocapture` for the table.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use nota_core::{Frame, Theme};
use nota_ui::draw::Renderer;
use nota_ui::scene::Scene;
use nota_ui_snapshots::fixtures;

const RUNS: usize = 301;
const CONTROL: &str = "memo_playing";
/// Far above any honest host time (the board is about 400 times slower than this machine).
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

#[test]
fn the_render_time_of_questions_a_question_and_the_reminder_is_recorded_against_the_memo_detail() {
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
    let names = [
        "ag_questions",
        "ag_questions_scrolled",
        "ag_questions_empty",
        "ag_question",
        "ag_question_many_candidates",
        "ag_question_yes",
        "ag_question_inverted",
        "ag_reminder",
        "ag_reminder_event_2of2",
        "ag_reminder_inverted",
    ];
    for name in names {
        let fixture = all
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("fixture {name}"));
        let spent = median_render(&fixture.scene, fixture.theme);
        let ratio = spent.as_secs_f64() / control_time.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {name} {} ({ratio:.2} x {CONTROL})",
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{name} took {spent:?}");
    }
}
