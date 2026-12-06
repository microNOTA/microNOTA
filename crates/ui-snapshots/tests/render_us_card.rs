// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's time of the memo screen's cards: the `render_us` of a
//! transcript page and a summary page next to the memo detail, and the first-open page build
//! of the biggest transcript, the transcript view's cap (128 KiB) cut into pages with the drawer's
//! measure (`nota_core::paging::pages`, what `App::card_tables` runs once per opening and again
//! when the rail changes). The board is about 400 times slower than this machine: the build is
//! the one number to take on the board.
//! Run `cargo test -p nota-ui-snapshots --test render_us_card -- --nocapture` for the table.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use nota_core::nav::Rail;
use nota_core::paging::{page_lines, pages};
use nota_core::params::K_TRANSCRIPT_VIEW_MAX;
use nota_core::{Frame, Theme};
use nota_ui::draw::Renderer;
use nota_ui::pager;
use nota_ui_snapshots::fixtures;

const RUNS: usize = 301;
const CONTROL: &str = "memo_playing";
/// Far above any honest host time.
const HOST_LIMIT: Duration = Duration::from_millis(5);
/// The page build of 128 KiB: tens of milliseconds on this machine, far under a second.
const BUILD_LIMIT: Duration = Duration::from_millis(500);

fn median_render(scene: &nota_ui::scene::Scene, theme: Theme) -> Duration {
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
fn the_render_time_of_the_cards_is_recorded_against_the_memo_detail() {
    let all = fixtures().expect("fixtures");
    let control = all.iter().find(|f| f.name == CONTROL).expect("control");
    let control_time = median_render(&control.scene, control.theme);
    eprintln!(
        "render_us (host, median of {RUNS}): {CONTROL} {}",
        control_time.as_micros()
    );
    for name in [
        "views_memo",
        "views_text_1",
        "views_text_slim_1",
        "views_summary_1",
        "views_summary_slim_1",
        "views_text_not_transcribed",
    ] {
        let fixture = all.iter().find(|f| f.name == name).expect(name);
        let spent = median_render(&fixture.scene, fixture.theme);
        let ratio = spent.as_secs_f64() / control_time.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {name} {} ({ratio:.2} x {CONTROL})",
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{name} took {spent:?}");
    }
}

/// A 128 KiB transcript of ordinary words, cut at the cap as the `store` thread hands it over.
fn biggest_transcript() -> String {
    let words = [
        "so",
        "the",
        "demo",
        "build",
        "on",
        "the",
        "board",
        "by",
        "noon",
        "and",
        "Ana",
        "takes",
        "the",
        "slides,",
        "I",
        "will",
        "write",
        "up",
        "the",
        "open",
        "questions",
        "about",
        "battery.",
        "Müller's",
        "appointment",
        "moves",
        "to",
        "Thursday",
    ];
    let cap = usize::try_from(K_TRANSCRIPT_VIEW_MAX.get()).expect("fits");
    let mut text = String::with_capacity(cap);
    let mut n = 0;
    while text.len() + 16 < cap {
        text.push_str(words[n % words.len()]);
        text.push(' ');
        n += 1;
    }
    text
}

#[test]
fn the_first_open_page_build_of_a_128_kib_transcript_is_recorded() {
    let text = biggest_transcript();
    assert!(text.len() > 127 * 1024, "{}", text.len());
    let pager = pager();
    for rail in [Rail::Expanded, Rail::Slim] {
        let room = (pager.text)(rail);
        let mut times: Vec<Duration> = (0..7)
            .map(|_| {
                let started = Instant::now();
                let starts = pages(&text, room.lines, room.width, pager.measure);
                let spent = started.elapsed();
                assert!(starts.len() > 100, "{} pages", starts.len());
                spent
            })
            .collect();
        times.sort();
        let starts = pages(&text, room.lines, room.width, pager.measure);
        let started = Instant::now();
        let shown = page_lines(
            &text,
            &starts,
            starts.len() / 2,
            room.lines,
            room.width,
            pager.measure,
        );
        let page = started.elapsed();
        eprintln!(
            "page build (host, median of 7): {} KiB, {rail:?}, {} pages: {} us; one page's lines: {} us ({} lines)",
            text.len() / 1024,
            starts.len(),
            times[3].as_micros(),
            page.as_micros(),
            shown.len()
        );
        assert!(times[3] < BUILD_LIMIT, "{rail:?}: {:?}", times[3]);
    }
}
