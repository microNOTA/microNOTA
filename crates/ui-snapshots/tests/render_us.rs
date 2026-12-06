// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's `render_us` of the workbench next to the memo detail it replaces: the time of
//! `Renderer::render_into` for a built scene, which is what the board's `trace` line `render_us` measures on the `ui` thread (`firmware/src/ui.rs`).
//!
//! A workbench draws only the rows it shows (a window of five), so the list's size does not enter
//! the draw; the view build at the largest size is timed in `nota-core` (`agenda::screens` tests).
//! The host's numbers say how the workbench compares with MemoDetail, whose 42 ms on the board
//! misses the render budget; the board's own figure comes from a `trace`
//! build (`render_us`). Run `cargo test -p nota-ui-snapshots --test render_us -- --nocapture`
//! to see the table.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use nota_core::Frame;
use nota_ui::draw::Renderer;
use nota_ui_snapshots::{fixtures, Fixture};

const RUNS: usize = 301;
/// The control: the memo detail with a summary, playing (the slowest screen on the board).
const CONTROL: &str = "memo_playing";
/// The workbench in its heaviest looks: the summary, a full window with the scroll indicator, the
/// edits, and the inverted theme.
const WORKBENCH: [&str; 5] = [
    "ag_workbench",
    "ag_workbench_tasks_scrolled",
    "ag_workbench_changes",
    "ag_workbench_longest_title",
    "ag_workbench_task_item_inverted",
];
/// Far above any honest host time (the board is about 400 times slower than this machine): a
/// bound that only a quadratic mistake would break.
const HOST_LIMIT: Duration = Duration::from_millis(5);

fn median_render(fixture: &Fixture) -> Duration {
    let renderer = Renderer::new(fixture.theme);
    let mut frame = Frame::white();
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            renderer
                .render_into(&fixture.scene, &mut frame)
                .expect("renders");
            started.elapsed()
        })
        .collect();
    times.sort();
    times[RUNS / 2]
}

#[test]
fn the_render_time_of_the_workbench_is_recorded_against_the_memo_detail() {
    let all = fixtures().expect("fixtures");
    let find = |name: &str| {
        all.iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("fixture {name}"))
    };
    let control = median_render(find(CONTROL));
    eprintln!(
        "render_us (host, median of {RUNS}): {CONTROL} {}",
        control.as_micros()
    );
    for name in WORKBENCH {
        let spent = median_render(find(name));
        let ratio = spent.as_secs_f64() / control.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {name} {} ({ratio:.2} x {CONTROL})",
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{name} took {spent:?}");
    }
}

/// The Calendar's day, the event detail and the undated list: the day in
/// its heaviest looks (the usual day, the crowded one, the widened one, the band of many), the
/// event with place, people, notes and two reminders, and the scrolled undated list. A day draws
/// its events, the undated list only its window, so the list's size does not enter the draw.
const CALENDAR: [&str; 8] = [
    "ag_calendar",
    "ag_calendar_crowded",
    "ag_calendar_widened",
    "ag_calendar_all_day_many",
    "ag_calendar_inverted",
    "ag_event",
    "ag_event_undated",
    "ag_calendar_undated_scrolled",
];

#[test]
fn the_render_time_of_the_calendar_and_the_event_detail_is_recorded_against_the_memo_detail() {
    let all = fixtures().expect("fixtures");
    let find = |name: &str| {
        all.iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("fixture {name}"))
    };
    let control = median_render(find(CONTROL));
    eprintln!(
        "render_us (host, median of {RUNS}): {CONTROL} {}",
        control.as_micros()
    );
    for name in CALENDAR {
        let spent = median_render(find(name));
        let ratio = spent.as_secs_f64() / control.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {name} {} ({ratio:.2} x {CONTROL})",
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{name} took {spent:?}");
    }
}

/// Home's and Standby's timeline band: the usual day and
/// a day with as many events as the model holds, so far more blocks than the band has pixels. The band draws one
/// block per event, at most two rectangles each, so the cost is linear in the events of today.
#[test]
fn the_render_time_of_the_timeline_band_at_the_most_events_today_is_recorded() {
    use nota_core::nav::{LabelState, Rail};
    use nota_core::view::{HomeView, MemoCount, Span, StandbyView};
    use nota_core::{BatteryReading, Theme};
    use nota_ui::screens::{home::home, standby::standby};
    use nota_ui::EN;

    let spans = |n: u32| -> Vec<Span> {
        let mut all: Vec<Span> = (0..n)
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
    let home_of = |timeline| HomeView {
        now: None,
        memos: MemoCount::Count(47),
        stats: None,
        battery: BatteryReading::none(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline,
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    };
    let standby_of = |timeline| StandbyView {
        battery_pct: Some(80),
        now: None,
        next_event: None,
        to_transcribe: 0,
        saver: false,
        timeline,
    };
    let fixture = |name: &str, scene, theme| Fixture::themed(name, scene, theme);
    let limit = Duration::from_millis(5);
    for (name, events) in [("none", 0), ("usual", 4), ("capacity", 1_000)] {
        let events = if events == 1_000 {
            nota_core::params::P_CAPACITY.events
        } else {
            events
        };
        let home = fixture(name, home(&home_of(spans(events)), &EN), Theme::NORMAL);
        let standby = fixture(
            name,
            standby(&standby_of(spans(events)), &EN),
            Theme::NORMAL,
        );
        for (screen, fixture) in [("home", &home), ("standby", &standby)] {
            let spent = median_render(fixture);
            eprintln!(
                "render_us (host, median of {RUNS}): {screen} with {events} events today {}",
                spent.as_micros()
            );
            assert!(spent < limit, "{screen} {name} took {spent:?}");
        }
    }
}

/// The Calendar's week and month: the approved sheets
/// and the heaviest views the models can hold, a week of seven dates with `WeekView::BLOCKS_MAX`
/// overlapping blocks each and a six-week month whose every date is over the `+`. The views hold
/// counts and at most 84 blocks, so the list's size does not enter the draw.
#[test]
fn the_render_time_of_the_week_and_the_month_is_recorded_against_the_memo_detail() {
    use nota_core::date::CivilDate;
    use nota_core::nav::{Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, DateCell, MonthView, WeekBlock, WeekView};
    use nota_core::{BatteryReading, Theme};
    use nota_ui::screens::{month::month, week::week};
    use nota_ui::EN;

    let all = fixtures().expect("fixtures");
    let find = |name: &str| {
        all.iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("fixture {name}"))
    };
    let chrome = |rail| Chrome {
        battery: BatteryReading::new(3900, 80).expect("reading"),
        web: None,
        rail,
        glyph: Glyph::ABSENT,
    };
    let date = |d: u8| {
        CivilDate::new(2026, 10, 1)
            .expect("date")
            .add_days(i64::from(d))
    };
    let cell = |d: u8, count: u32, blocks: Vec<WeekBlock>| DateCell {
        date: date(d).expect("date"),
        count,
        all_day: true,
        blocks,
    };
    let blocks = |n: u16| -> Vec<WeekBlock> {
        (0..n)
            .map(|i| WeekBlock {
                start_min: i * 20,
                end_min: i * 20 + 90,
                point: false,
            })
            .collect()
    };
    let busy_week = WeekView {
        days: std::array::from_fn(|i| cell(i as u8 + 5, 40, blocks(WeekView::BLOCKS_MAX as u16))),
        cursor: 3,
        today: Some(3),
        hours: (0, 24),
        chrome: chrome(Rail::Expanded),
    };
    let busy_month = MonthView {
        first: date(0).expect("date"),
        cells: (0..42).map(|d| cell(d, 40, Vec::new())).collect(),
        cursor: 10,
        today: Some(10),
        chord: Label::Today,
        chrome: chrome(Rail::Expanded),
    };
    let fixture = |name: &str, scene, theme| Fixture::themed(name, scene, theme);
    let heavy = [
        fixture("busy_week", week(&busy_week, &EN), Theme::NORMAL),
        fixture("busy_month", month(&busy_month, &EN), Theme::NORMAL),
    ];
    let control = median_render(find(CONTROL));
    eprintln!(
        "render_us (host, median of {RUNS}): {CONTROL} {}",
        control.as_micros()
    );
    let sheets = [
        "rv_week",
        "rv_week_slim",
        "rv_week_inverted",
        "rv_month",
        "rv_month_border",
    ];
    let named = sheets.iter().map(|name| find(name)).chain(heavy.iter());
    for fixture in named {
        let spent = median_render(fixture);
        let ratio = spent.as_secs_f64() / control.as_secs_f64();
        eprintln!(
            "render_us (host, median of {RUNS}): {} {} ({ratio:.2} x {CONTROL})",
            fixture.name,
            spent.as_micros()
        );
        assert!(spent < HOST_LIMIT, "{} took {spent:?}", fixture.name);
    }
}
