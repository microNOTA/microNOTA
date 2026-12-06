// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's ceiling on drawing work (against the render-time budgets):
//! a host clock says nothing about the board (about 400 times slower, and a cold first frame
//! 55 ms where the same Home draws in 6 ms a moment later), but the work a
//! render does does not change with the machine. [`Renderer::render_counted`] counts the glyph
//! and icon blits and the bits they examine, and the pixel rows the fills paint and their pixels;
//! each class of screen (Home, Question, Workbench, Settings, the dialogs, the
//! toasts, MemoDetail, the lists) has a ceiling at 25 % over what it draws today, so a change that
//! makes a screen draw more than that fails here and not in the field.
//!
//! A fixture of no class is held to the largest ceiling of all, so a new screen heavier than
//! every old one is caught too. To see the numbers (and set a ceiling for a screen that really
//! needs more, with its reason beside it): `cargo test -p nota-ui-snapshots --test
//! render_cost -- --nocapture`.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use nota_core::nav::{LabelState, Rail};
use nota_core::params::P_CAPACITY;
use nota_core::view::{HomeView, MemoCount, Span};
use nota_core::{BatteryReading, Frame, Theme};
use nota_ui::draw::{RenderCost, Renderer};
use nota_ui::screens::home::home;
use nota_ui::EN;
use nota_ui_snapshots::fixtures;

/// What a class of screens may draw at most.
struct Ceiling {
    class: &'static str,
    in_class: fn(&str) -> bool,
    bit_tests: u32,
    blits: u32,
    spans: u32,
    span_pixels: u32,
}

fn starts(name: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| name.starts_with(prefix))
}

const CEILINGS: [Ceiling; 13] = [
    Ceiling {
        class: "Home",
        in_class: |n| starts(n, &["home", "ag_home", "rv_home"]),
        bit_tests: 9_500,
        blits: 80,
        spans: 800,
        span_pixels: 9_500,
    },
    Ceiling {
        class: "Question",
        in_class: |n| starts(n, &["ag_question"]) && !starts(n, &["ag_questions"]),
        bit_tests: 5_700,
        blits: 210,
        spans: 1_500,
        span_pixels: 6_500,
    },
    Ceiling {
        class: "Workbench",
        in_class: |n| starts(n, &["ag_workbench"]),
        bit_tests: 5_800,
        blits: 210,
        spans: 2_500,
        span_pixels: 13_000,
    },
    Ceiling {
        class: "Settings",
        in_class: |n| starts(n, &["settings"]),
        bit_tests: 2_500,
        blits: 140,
        spans: 3_400,
        span_pixels: 24_000,
    },
    Ceiling {
        class: "Dialog",
        in_class: |n| n.contains("dialog"),
        bit_tests: 4_800,
        blits: 200,
        spans: 4_500,
        span_pixels: 106_000,
    },
    Ceiling {
        class: "Toast",
        in_class: |n| n.contains("toast"),
        bit_tests: 10_000,
        blits: 210,
        spans: 2_200,
        span_pixels: 113_000,
    },
    Ceiling {
        class: "MemoDetail",
        in_class: |n| starts(n, &["memo_"]),
        bit_tests: 6_000,
        blits: 190,
        spans: 1_500,
        span_pixels: 14_000,
    },
    // the memo screen's transcript and summary cards, 25 % over the heaviest
    // (`views_text_slim_1`: 238 blits, 6 575 bit tests, 1 604 spans, 37 033 span pixels); the `UPDATE` card and
    // `ABOUT ›` draw into the same big card (`about_keys`: 91 blits, 1 735 bit tests, 1 626 spans, 36 995 span pixels)
    Ceiling {
        class: "MemoCard",
        in_class: |n| {
            starts(
                n,
                &[
                    "views_text",
                    "views_summary",
                    "about",
                    "update_offer",
                    "update_looked",
                ],
            )
        },
        bit_tests: 8_300,
        blits: 300,
        spans: 2_050,
        span_pixels: 46_500,
    },
    Ceiling {
        class: "Lists",
        in_class: |n| {
            starts(
                n,
                &["memos", "ag_tasks", "ag_projects", "ag_questions", "fl_"],
            )
        },
        bit_tests: 6_300,
        blits: 270,
        spans: 3_100,
        span_pixels: 16_500,
    },
    Ceiling {
        class: "Reminder",
        in_class: |n| starts(n, &["ag_reminder"]),
        bit_tests: 4_000,
        blits: 120,
        spans: 600,
        span_pixels: 55_500,
    },
    Ceiling {
        class: "Standby",
        in_class: |n| n.contains("standby"),
        bit_tests: 14_700,
        blits: 70,
        spans: 900,
        span_pixels: 55_500,
    },
    // The combination lock's four wheels are pictures of 42 × 124 px, so every pixel of them is a bit
    // test; 25 % over the heaviest candidate (a wait screen: 32 blits, 21 529 bit tests, 627 spans, 29 046 span
    // pixels; the PIN entry 864 spans).
    Ceiling {
        class: "Lock",
        in_class: |n| starts(n, &["lock_pin", "lock_setup_pin"]),
        bit_tests: 26_900,
        blits: 50,
        spans: 1_080,
        span_pixels: 36_300,
    },
    Ceiling {
        class: "Web",
        in_class: |n| starts(n, &["web", "hotspot", "setup"]),
        bit_tests: 5_300,
        blits: 140,
        spans: 3_700,
        span_pixels: 93_000,
    },
];

fn cost_of(scene: &nota_ui::scene::Scene, theme: Theme) -> RenderCost {
    let mut frame = Frame::white();
    Renderer::new(theme)
        .render_counted(scene, &mut frame)
        .expect("renders")
}

fn over(cost: RenderCost, c: &Ceiling) -> Vec<String> {
    [
        ("bit tests", cost.bit_tests, c.bit_tests),
        ("blits", cost.blits, c.blits),
        ("spans", cost.spans, c.spans),
        ("span pixels", cost.span_pixels, c.span_pixels),
    ]
    .into_iter()
    .filter(|(_, got, max)| got > max)
    .map(|(what, got, max)| format!("{what} {got} > {max}"))
    .collect()
}

fn largest() -> Ceiling {
    let top = |f: fn(&Ceiling) -> u32| CEILINGS.iter().map(f).max().unwrap_or(0);
    Ceiling {
        class: "any screen",
        in_class: |_| true,
        bit_tests: top(|c| c.bit_tests),
        blits: top(|c| c.blits),
        spans: top(|c| c.spans),
        span_pixels: top(|c| c.span_pixels),
    }
}

#[test]
fn every_fixture_draws_within_the_ceiling_of_its_class() {
    let rest = largest();
    let mut seen = [0usize; CEILINGS.len()];
    let mut broken = Vec::new();
    for fixture in fixtures().expect("fixtures") {
        let cost = cost_of(&fixture.scene, fixture.theme);
        let class = CEILINGS.iter().position(|c| (c.in_class)(&fixture.name));
        let ceiling = class.map_or(&rest, |k| &CEILINGS[k]);
        if let Some(k) = class {
            seen[k] += 1;
        }
        eprintln!(
            "cost {:<12} {:<44} blits {:>3} bit tests {:>6} spans {:>5} span pixels {:>6}",
            ceiling.class, fixture.name, cost.blits, cost.bit_tests, cost.spans, cost.span_pixels
        );
        let what = over(cost, ceiling);
        if !what.is_empty() {
            broken.push(format!(
                "{} ({}): {}",
                fixture.name,
                ceiling.class,
                what.join(", ")
            ));
        }
    }
    assert!(
        broken.is_empty(),
        "drawing more than its ceiling:\n{}",
        broken.join("\n")
    );
    for (c, n) in CEILINGS.iter().zip(seen) {
        assert!(
            n > 0,
            "no fixture is in the class {}: a renamed fixture",
            c.class
        );
    }
}

/// Home with as many events today as the model holds: the band draws one block per event, so this is the
/// heaviest Home the models can hold (the fixtures draw a handful). It draws six times the rows of
/// the other Homes, about what the delete dialog's 3 500 rows took 23 ms for on the board (a
/// measured figure): the one screen that can pass the render budget by construction, with its own
/// ceiling. A day with a thousand events is not a day of use.
const HOME_AT_MOST_EVENTS: Ceiling = Ceiling {
    class: "Home at the most events today",
    in_class: |_| false,
    bit_tests: 7_600,
    blits: 48,
    spans: 8_000,
    span_pixels: 57_000,
};

#[test]
fn home_with_the_most_events_today_draws_within_its_own_ceiling() {
    let spans: Vec<Span> = {
        let mut all: Vec<Span> = (0..P_CAPACITY.events)
            .map(|i| {
                let start = (i * 37 % 1440) as u16;
                Span {
                    start,
                    end: (start + 15 + (i % 90) as u16).min(1440),
                }
            })
            .filter(|s| s.end > s.start)
            .collect();
        all.sort_unstable_by_key(|s| (s.start, s.end));
        all
    };
    let view = HomeView {
        now: None,
        memos: MemoCount::Count(P_CAPACITY.memos),
        stats: None,
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: spans,
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    };
    let cost = cost_of(&home(&view, &EN), Theme::NORMAL);
    eprintln!("cost Home at the most events: {cost:?}");
    assert!(over(cost, &HOME_AT_MOST_EVENTS).is_empty(), "{cost:?}");
}

/// The ceiling is only worth anything if it can fail: a screen drawn twice breaks it.
#[test]
fn a_screen_drawn_twice_breaks_the_ceiling() {
    let all = fixtures().expect("fixtures");
    let fixture = all.iter().find(|f| f.name == "home").expect("home");
    let once = cost_of(&fixture.scene, fixture.theme);
    let mut doubled = fixture.scene.clone();
    doubled.items.extend(fixture.scene.items.clone());
    let twice = cost_of(&doubled, fixture.theme);
    assert!(
        twice.bit_tests >= 2 * once.bit_tests - 8,
        "{once:?} {twice:?}"
    );
    assert!(
        !over(twice, &CEILINGS[0]).is_empty(),
        "twice the work stays under Home's ceiling: {twice:?}"
    );
}
