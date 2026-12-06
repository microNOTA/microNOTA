// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Home: under the shell, one LABEL line
//! with the memo count and the clock, the date big in two DISPLAY lines (or `Clock` / `not
//! set`), the idle band (the dot raster with today's timeline on it), and the stat strip at
//! the bottom: `TASKS` and `EVENTS` as plain
//! real numbers and `BAT` as the real percent. The strip: `TASKS` starts at the padded column's left
//! edge, `BAT` ends at its right edge, with or without the two before it, and `EVENTS` stands
//! at the x it has when both counts show `99+`; a count over 99 is `99` with a raised `+`. Everything else is left-aligned
//! on the content column; the date lines may run past the column's padding to the content box's
//! edge (`30 May` is 142 px, the padded column 139). **The band**: today's timed events as small blocks over the hours of `P_CAL_DAY` widened to them, no
//! text, no tick, past events drawn; Standby draws the same timeline as outlines and has no now
//! mark. Home draws a **now mark** over the band: a caret at the time
//! of the draw, no timer. The strip's `EVENTS` stands at a fixed place and a zero count is left
//! out with its caption.

use nota_core::agenda::screens::hours_of_spans;
use nota_core::battery::shown;
use nota_core::format::{date_lines, fmt_clock, fmt_count, fmt_counted};
use nota_core::nav::{self, LabelState, Screen};
use nota_core::params::P_TIMELINE_MIN;
use nota_core::refresh::Tone;
use nota_core::view::{HomeView, MemoCount, Span};

use crate::components::{self, CHIP_PAD, TODO_CHIP_MARGIN};
use crate::font::{self, Face};
use crate::scene::{Align, Dir, Item, Paint, Scene};
use crate::shell::{self, HeaderRight};
use crate::strings::Strings;

/// The LABEL line with the memo count and the clock sits at the top of the column.
const TOP_Y: i32 = 24;
/// Space between the zone mark and the clock it stands left of.
const ZONE_MARK_GAP: i32 = 8;
/// Top of the first DISPLAY line (the line box is 57 px tall; the digits start 12 px down).
const DATE_Y: i32 = 36;
/// Pitch of the two DISPLAY lines: tighter than the line height, the weekday line has no
/// descenders and the first line's descender (`p` of `Sep`) ends 5 px above its capitals.
const DATE_PITCH: i32 = 46;
/// The idle band: three rows of the dot pattern between the date and the strip.
const BAND_Y: i32 = 137;
const BAND_H: i32 = 12;
/// The now mark: a caret 7 px wide and 4 px high, 1 px above the band.
const NOW_W: i32 = 7;
const NOW_H: i32 = 4;
const NOW_GAP: i32 = 1;
/// Lanes of overlapping events at most; a fourth overlapping event shares the last lane.
const LANES_MAX: usize = 3;
/// Top of the stat chips; the captions sit under them and end on the column's bottom edge.
const STRIP_Y: i32 = 158;
/// A stat shows two digits at most; more is `99` and a raised `+`.
const STAT_MAX: u32 = 99;
/// Space between the NUMBER value and its LABEL caption.
const CAPTION_GAP: i32 = 2;
/// Space between a stat's number and its unit (`%`, `+`).
const UNIT_GAP: i32 = 2;
/// How far the low-battery box reaches around the percent and its unit.
const LOW_PAD: i32 = 3;

/// The labels follow the shortcuts the view carries.
fn label_state(view: &HomeView) -> LabelState {
    LabelState {
        shortcuts: view.shortcuts,
        ..LabelState::default()
    }
}

pub fn home(view: &HomeView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let labels = nav::labels(&Screen::Home, &label_state(view));
    let right = HeaderRight {
        icon: view.web.map(shell::web_icon),
        battery: shell::battery_step(&view.battery),
        glyph: view.glyph,
        update: view.update,
        ..HeaderRight::default()
    };
    scene.extend(shell::frame(&labels, view.rail, &right, strings));
    let content = shell::content_box(view.rail);
    let inner = shell::content_inner(view.rail);

    let memos = match view.memos {
        MemoCount::Count(n) => Some(fmt_counted(n, strings.section_memos)),
        MemoCount::NoCard => Some(strings.home_no_card.to_string()),
        MemoCount::Loading => None,
    };
    if let Some(memos) = memos {
        scene.push(Item::line(
            inner.x,
            TOP_Y,
            inner.w,
            Align::Left,
            Face::Label,
            &memos,
            false,
        ));
    }
    if let Some(now) = &view.now {
        let clock = fmt_clock(now);
        scene.push(Item::line(
            inner.x,
            TOP_Y,
            inner.w,
            Align::Right,
            Face::Label,
            &clock,
            false,
        ));
        let mark = if view.plain_card {
            Some(strings.home_plain_card)
        } else {
            view.zone_missing.then_some(strings.home_no_zone)
        };
        if let Some(mark) = mark {
            // the mark sits left of the clock, inverted
            let w = font::measure(Face::Label, mark);
            let right = inner.right() - font::measure(Face::Label, &clock) - ZONE_MARK_GAP;
            scene.push(Item::line(
                right - w,
                TOP_Y,
                w,
                Align::Right,
                Face::Label,
                mark,
                true,
            ));
        }
    }

    let (day, weekday) = date_lines(view.now.as_ref());
    let date_w = content.right() - inner.x;
    for (i, text) in [day, weekday].iter().enumerate() {
        scene.push(Item::line(
            inner.x,
            DATE_Y + i as i32 * DATE_PITCH,
            date_w,
            Align::Left,
            Face::Display,
            text,
            false,
        ));
    }

    let area = shell::Rect {
        y: BAND_Y,
        h: BAND_H,
        ..inner
    };
    scene.extend(band(area, &view.timeline, Blocks::Solid));
    if let Some(now) = &view.now {
        let minute = u16::from(now.hour()) * 60 + u16::from(now.minute());
        scene.push(now_mark(area, &view.timeline, minute));
    }

    scene.extend(strip(inner, view, strings));
    scene
}

/// The now mark: a caret over the band at the time the screen is
/// drawn, on the band's hours; a time outside them stands at the nearest edge. Drawn with the
/// screen and never redrawn on its own.
fn now_mark(area: shell::Rect, spans: &[Span], minute: u16) -> Item {
    let (h0, h1) = hours_of_spans(spans);
    let first = i32::from(h0) * 60;
    let range = (i32::from(h1) - i32::from(h0)) * 60;
    let at = i32::from(minute).clamp(first, first + range);
    let x = (area.x + (at - first) * area.w / range).min(area.right() - 1);
    Item::Triangle {
        x: x - NOW_W / 2,
        y: area.y - NOW_GAP - NOW_H,
        w: NOW_W,
        h: NOW_H,
        dir: Dir::Down,
        invert: false,
    }
}

/// The lane of each block and the lane count of its group of overlapping blocks: within a group
/// a block takes the lowest lane whose last block ends left of its start. `blocks` are the
/// blocks' `(x, width)` by ascending x.
fn lanes(blocks: &[(i32, i32)]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(blocks.len());
    let mut group_start = 0;
    let mut group_end = i32::MIN;
    let mut ends: Vec<i32> = Vec::new();
    for (i, &(x, w)) in blocks.iter().enumerate() {
        if x >= group_end {
            let count = ends.len().max(1);
            for entry in &mut out[group_start..] {
                entry.1 = count;
            }
            group_start = i;
            ends.clear();
        }
        let lane = ends
            .iter()
            .position(|&end| end <= x)
            .unwrap_or(ends.len())
            .min(LANES_MAX - 1);
        if lane == ends.len() {
            ends.push(x + w);
        } else {
            ends[lane] = ends[lane].max(x + w);
        }
        group_end = group_end.max(x + w);
        out.push((lane, 0));
    }
    let count = ends.len().max(1);
    for entry in &mut out[group_start..] {
        entry.1 = count;
    }
    out
}

/// How a block is drawn: Home's solid ink with a 1 px paper ring, Standby's 1 px outline filled
/// with paper so the dots do not show through.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Blocks {
    Solid,
    Outlined,
}

/// The timeline band at `area`: the dot raster and today's timed
/// events as blocks by their time over the hours of `P_CAL_DAY` widened to them. A block is at
/// least `P_TIMELINE_MIN` wide and stays inside the area; overlapping blocks share the height in
/// lanes. `spans` come ordered by start (`Index::timeline`); none is the plain raster.
pub(crate) fn band(area: shell::Rect, spans: &[Span], blocks_as: Blocks) -> Vec<Item> {
    let mut items = vec![Item::Rect {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
        paint: Paint::Dots,
        outline: false,
    }];
    if spans.is_empty() {
        return items;
    }
    let (h0, h1) = hours_of_spans(spans);
    let range = (i32::from(h1) - i32::from(h0)) * 60;
    let x_of = |minute: u16| area.x + (i32::from(minute) - i32::from(h0) * 60) * area.w / range;
    let min_w = i32::from(P_TIMELINE_MIN);
    let blocks: Vec<(i32, i32)> = spans
        .iter()
        .map(|s| {
            let x = x_of(s.start).min(area.right() - min_w);
            (x, (x_of(s.end) - x).max(min_w))
        })
        .collect();
    for (&(x, w), (lane, count)) in blocks.iter().zip(lanes(&blocks)) {
        let lane_h = (area.h + 1) / count as i32 - 1;
        let y = area.y + lane as i32 * (lane_h + 1);
        let rect = |x, w, paint, outline| Item::Rect {
            x,
            y,
            w,
            h: lane_h,
            paint,
            outline,
        };
        match blocks_as {
            Blocks::Solid => {
                items.push(rect(x - 1, w + 2, Paint::Paper, false));
                items.push(rect(x, w, Paint::Ink, false));
            }
            Blocks::Outlined => items.push(rect(x, w, Paint::Paper, true)),
        }
    }
    items
}

/// Height of a stat chip: the NUMBER's digits on a paper chip inside a hatched box.
fn chip_h() -> i32 {
    components::chip_height(Face::Number) + 2 * TODO_CHIP_MARGIN
}

/// The line top of a LABEL caption under a chip at `y`.
fn caption_y(y: i32) -> i32 {
    y + chip_h() + CAPTION_GAP
}

/// One stat of the strip: the NUMBER value (empty without a battery reading), a LABEL unit
/// (`%` on the digits' baseline, `+` raised to their top) and the LABEL caption.
struct Stat<'a> {
    value: String,
    unit: Option<(&'a str, bool)>,
    caption: &'a str,
    /// The battery at or below `P_BAT_WARN`: the value is drawn inverted.
    low: bool,
}

impl<'a> Stat<'a> {
    fn count(n: u32, caption: &'a str, strings: &'a Strings) -> Stat<'a> {
        Stat {
            value: fmt_count(n.min(STAT_MAX)),
            unit: (n > STAT_MAX).then_some((strings.unit_more, true)),
            caption,
            low: false,
        }
    }

    fn battery(percent: Option<u8>, saver: bool, strings: &'a Strings) -> Stat<'a> {
        Stat {
            value: percent.map_or_else(String::new, |p| fmt_count(u32::from(p))),
            unit: percent.map(|_| (strings.unit_percent, false)),
            caption: if saver {
                strings.caption_saver
            } else {
                strings.caption_bat
            },
            low: percent.is_some_and(shown::low),
        }
    }

    fn value_w(&self) -> i32 {
        let unit = self
            .unit
            .map_or(0, |(unit, _)| UNIT_GAP + font::measure(Face::Label, unit));
        font::measure(Face::Number, &self.value) + unit
    }

    fn width(&self) -> i32 {
        self.value_w().max(font::measure(Face::Label, self.caption))
    }

    /// The stat with its left edge at `x`: the digits stand on one top across the strip.
    fn items(&self, x: i32, y: i32) -> Vec<Item> {
        let (top, cap) = components::cap_box(Face::Number);
        let digits_top = y + TODO_CHIP_MARGIN + CHIP_PAD;
        let mut items = Vec::new();
        if !self.value.is_empty() {
            let value_w = font::measure(Face::Number, &self.value);
            items.push(Item::line(
                x,
                digits_top - top,
                value_w,
                Align::Left,
                Face::Number,
                &self.value,
                false,
            ));
            if let Some((unit, raised)) = self.unit {
                let (unit_top, unit_cap) = components::cap_box(Face::Label);
                let unit_y = if raised {
                    digits_top - unit_top
                } else {
                    digits_top + cap - unit_cap - unit_top
                };
                items.push(Item::line(
                    x + value_w + UNIT_GAP,
                    unit_y,
                    font::measure(Face::Label, unit),
                    Align::Left,
                    Face::Label,
                    unit,
                    false,
                ));
            }
        }
        items.push(Item::line(
            x,
            caption_y(y),
            self.width(),
            Align::Left,
            Face::Label,
            self.caption,
            false,
        ));
        items
    }

    /// The low mark: the value and its unit inverted in a box 3 px out.
    fn low_mark(&self, x: i32, y: i32) -> Option<Item> {
        let (_, cap) = components::cap_box(Face::Number);
        (self.low && !self.value.is_empty()).then(|| Item::Invert {
            x: x - LOW_PAD,
            y: y + TODO_CHIP_MARGIN + CHIP_PAD - LOW_PAD,
            w: self.value_w() + 2 * LOW_PAD,
            h: cap + 2 * LOW_PAD,
        })
    }
}

/// The left edge of `EVENTS`: where it stands when both counts are at their widest (`99+`) and
/// the battery shows two digits, so it never moves with the counts or the battery.
fn events_x(inner: shell::Rect, strings: &Strings) -> i32 {
    let widest = |caption| Stat::count(STAT_MAX + 1, caption, strings).width();
    let tasks = widest(strings.section_tasks);
    let events = widest(strings.caption_events);
    let bat = Stat::battery(Some(80), false, strings).width();
    inner.x + tasks + (inner.w - tasks - events - bat) / 2
}

/// The stat strip: `TASKS` from the padded column's left
/// edge, `BAT` to its right edge and `EVENTS` at a fixed place between them, all on one baseline.
/// A count of zero is not drawn with its caption and leaves its place empty; `BAT` stays at the
/// right when the two real stats are not shown.
fn strip(inner: shell::Rect, view: &HomeView, strings: &Strings) -> Vec<Item> {
    let bat = Stat::battery(view.battery.shown_percent(), view.saver, strings);
    let mut items = Vec::new();
    if let Some(stats) = view.stats {
        if stats.tasks > 0 {
            let tasks = Stat::count(stats.tasks, strings.section_tasks, strings);
            items.extend(tasks.items(inner.x, STRIP_Y));
        }
        if stats.events > 0 {
            let events = Stat::count(stats.events, strings.caption_events, strings);
            items.extend(events.items(events_x(inner, strings), STRIP_Y));
        }
    }
    let bat_x = inner.right() - bat.width();
    items.extend(bat.items(bat_x, STRIP_Y));
    items.extend(bat.low_mark(bat_x, STRIP_Y));
    items
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Rail;
    use nota_core::time::LocalTime;
    use nota_core::view::HomeStats;
    use nota_core::web::WebIcon;
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds};

    fn at(month: u8, day: u8, hour: u8, minute: u8) -> LocalTime {
        LocalTime::new(2026, month, day, hour, minute, 0).expect("valid time")
    }

    fn view(now: Option<LocalTime>, memos: MemoCount, rail: Rail) -> HomeView {
        HomeView {
            now,
            memos,
            stats: Some(HomeStats {
                tasks: 4,
                events: 3,
            }),
            battery: BatteryReading::new(3900, 82).expect("reading"),
            web: None,
            rail,
            shortcuts: LabelState::default().shortcuts,
            glyph: Default::default(),
            timeline: Vec::new(),
            zone_missing: false,
            plain_card: false,
            saver: false,
            update: false,
        }
    }

    fn normal() -> HomeView {
        view(
            Some(at(10, 22, 14, 32)),
            MemoCount::Count(47),
            Rail::Expanded,
        )
    }

    /// The texts of the content column (not the shell's), in drawing order.
    fn texts(scene: &Scene) -> Vec<(i32, i32, Face, String)> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text {
                    x, y, face, text, ..
                } if *y >= shell::HEADER_H && *x >= shell::content_inner(Rail::Slim).x => {
                    Some((*x, *y, *face, text.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn text_of(scene: &Scene, face: Face) -> Vec<String> {
        texts(scene)
            .into_iter()
            .filter(|t| t.2 == face)
            .map(|t| t.3)
            .collect()
    }

    fn check(view: &HomeView) -> Scene {
        let scene = home(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(&Screen::Home, &label_state(view));
        let right = HeaderRight {
            context: "",
            icon: view.web.map(shell::web_icon),
            battery: shell::battery_step(&view.battery),
            todo: false,
            glyph: view.glyph,
            update: view.update,
        };
        let chrome = shell::frame(&labels, view.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.rail);
        scene
    }

    /// The items drawn inside the band's rows (the dot raster and the blocks).
    fn band_items(scene: &Scene) -> Vec<&Item> {
        scene
            .items
            .iter()
            .filter(|item| {
                let (_, y, _, h) = bounds(item);
                matches!(item, Item::Rect { .. }) && y >= BAND_Y - 1 && y + h <= BAND_Y + BAND_H
            })
            .collect()
    }

    fn span(start_hm: (u16, u16), end_hm: (u16, u16)) -> Span {
        Span {
            start: start_hm.0 * 60 + start_hm.1,
            end: end_hm.0 * 60 + end_hm.1,
        }
    }

    fn with_timeline(spans: &[Span]) -> HomeView {
        HomeView {
            timeline: spans.to_vec(),
            zone_missing: false,
            plain_card: false,
            saver: false,
            ..normal()
        }
    }

    /// The `(x, w)` of the ink blocks of the band, by drawing order.
    fn ink_blocks(scene: &Scene) -> Vec<(i32, i32)> {
        band_items(scene)
            .into_iter()
            .filter_map(|item| match item {
                Item::Rect {
                    paint: Paint::Ink, ..
                } => Some((bounds(item).0, bounds(item).2)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_band_says_nothing_in_words_neither_questions_nor_a_missing_clock() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let mut shown = view(None, MemoCount::Count(47), rail);
            shown.stats = None;
            let scene = check(&shown);
            let words: Vec<_> = texts(&scene)
                .into_iter()
                .filter(|t| t.1 >= BAND_Y - 4 && t.1 < BAND_Y + BAND_H)
                .collect();
            assert!(words.is_empty(), "{rail:?}: {words:?}");
            let items = band_items(&scene);
            assert!(
                matches!(
                    items[..],
                    [Item::Rect {
                        paint: Paint::Dots,
                        ..
                    }]
                ),
                "{rail:?}: the plain raster and nothing else"
            );
        }
        let busy = check(&with_timeline(&[span((9, 0), (10, 0))]));
        assert!(text_of(&busy, Face::Label)
            .iter()
            .all(|t| !t.contains("QUESTION") && !t.contains("No clock")));
    }

    #[test]
    fn a_day_without_a_timed_event_is_the_plain_raster() {
        let scene = check(&normal());
        assert_eq!(band_items(&scene).len(), 1);
        assert!(ink_blocks(&scene).is_empty());
    }

    #[test]
    fn a_block_stands_where_its_time_is_on_the_hours_of_the_calendar_day() {
        let inner = shell::content_inner(Rail::Expanded);
        // 10:00 to 11:00 inside 08 to 18: minutes 120 to 180 of 600
        let scene = check(&with_timeline(&[span((10, 0), (11, 0))]));
        let x0 = inner.x + 120 * inner.w / 600;
        let x1 = inner.x + 180 * inner.w / 600;
        assert_eq!(ink_blocks(&scene), [(x0, x1 - x0)]);
        let items = band_items(&scene);
        let ring = items
            .iter()
            .find(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Paper,
                        ..
                    }
                )
            })
            .expect("the paper ring");
        assert_eq!(
            (bounds(ring).0, bounds(ring).2),
            (x0 - 1, x1 - x0 + 2),
            "1 px of paper on both sides"
        );
        assert_eq!(bounds(ring).1, BAND_Y, "a lone block has the whole height");
        assert_eq!(bounds(ring).3, BAND_H);
    }

    #[test]
    fn the_hours_widen_to_the_days_events_and_no_further() {
        let inner = shell::content_inner(Rail::Expanded);
        // 06:30 to 21:15 reaches 06 and 22: sixteen hours
        let scene = check(&with_timeline(&[span((6, 30), (21, 15))]));
        let x0 = inner.x + 30 * inner.w / 960;
        let x1 = inner.x + (21 * 60 + 15 - 6 * 60) * inner.w / 960;
        assert_eq!(ink_blocks(&scene), [(x0, x1 - x0)]);
        // an event inside 08 to 18 leaves the hours as they are
        let inside = check(&with_timeline(&[span((8, 0), (18, 0))]));
        assert_eq!(ink_blocks(&inside), [(inner.x, inner.w)]);
    }

    #[test]
    fn a_short_event_is_at_least_p_timeline_min_wide_and_stays_in_the_band() {
        let inner = shell::content_inner(Rail::Expanded);
        let min = i32::from(P_TIMELINE_MIN);
        // five minutes of 600 is under 1 px; a point at the day's last minute is at the edge
        let spans = [
            span((12, 0), (12, 1)),
            span((15, 0), (15, 5)),
            span((17, 59), (18, 0)),
        ];
        let blocks = ink_blocks(&check(&with_timeline(&spans)));
        assert_eq!(blocks.len(), 3);
        for &(x, w) in &blocks {
            assert!(w >= min, "{blocks:?}");
            assert!(x >= inner.x && x + w <= inner.right(), "{blocks:?}");
        }
        assert_eq!(blocks[2], (inner.right() - min, min));
    }

    #[test]
    fn an_event_over_midnight_ends_at_the_bands_edge() {
        let inner = shell::content_inner(Rail::Slim);
        let mut shown = with_timeline(&[span((9, 0), (10, 0)), span((22, 0), (24, 0))]);
        shown.rail = Rail::Slim;
        let blocks = ink_blocks(&check(&shown));
        let last = blocks.last().expect("the late block");
        assert_eq!(last.0 + last.1, inner.right());
    }

    #[test]
    fn overlapping_events_share_the_height_in_lanes_up_to_three() {
        // lanes: x and width by ascending x; a group is a run of overlapping blocks
        assert_eq!(lanes(&[]), []);
        assert_eq!(lanes(&[(0, 10)]), [(0, 1)]);
        assert_eq!(
            lanes(&[(0, 10), (10, 5)]),
            [(0, 1), (0, 1)],
            "touching is not overlapping"
        );
        assert_eq!(
            lanes(&[(0, 10), (5, 10), (8, 4), (40, 5)]),
            [(0, 3), (1, 3), (2, 3), (0, 1)]
        );
        assert_eq!(
            lanes(&[(0, 20), (1, 20), (2, 20), (3, 20)]),
            [(0, 3), (1, 3), (2, 3), (2, 3)],
            "a fourth shares the last lane"
        );
        assert_eq!(
            lanes(&[(0, 10), (2, 4), (7, 10)]),
            [(0, 2), (1, 2), (1, 2)],
            "a freed lane is taken again"
        );
        let shown = with_timeline(&[
            span((10, 0), (11, 30)),
            span((11, 0), (12, 0)),
            span((11, 15), (11, 45)),
        ]);
        let heights: Vec<i32> = band_items(&check(&shown))
            .into_iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Ink,
                        ..
                    }
                )
            })
            .map(|i| bounds(i).3)
            .collect();
        assert_eq!(heights, [3, 3, 3], "(12 + 1) / 3 - 1 px each");
        let ys: Vec<i32> = band_items(&check(&shown))
            .into_iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Ink,
                        ..
                    }
                )
            })
            .map(|i| bounds(i).1)
            .collect();
        assert_eq!(ys, [BAND_Y, BAND_Y + 4, BAND_Y + 8]);
    }

    #[test]
    fn a_full_day_of_events_stays_valid_and_inside_the_band() {
        let spans: Vec<Span> = (0..1000)
            .map(|n| Span {
                start: (n * 37 % 1440) as u16,
                end: ((n * 37 % 1440) + 15 + n % 90).min(1440) as u16,
            })
            .filter(|s| s.end > s.start)
            .collect();
        let mut sorted = spans;
        sorted.sort_unstable_by_key(|s| (s.start, s.end));
        for rail in [Rail::Expanded, Rail::Slim] {
            let mut shown = with_timeline(&sorted);
            shown.rail = rail;
            let scene = check(&shown);
            let inner = shell::content_inner(rail);
            for item in band_items(&scene) {
                let (x, y, w, h) = bounds(item);
                assert!(x >= inner.x - 1 && x + w <= inner.right() + 1, "{item:?}");
                assert!(y >= BAND_Y && y + h <= BAND_Y + BAND_H, "{item:?}");
            }
        }
    }

    #[test]
    fn the_date_pair_and_the_clock_come_from_format() {
        let scene = check(&normal());
        let now = at(10, 22, 14, 32);
        let (day, weekday) = date_lines(Some(&now));
        assert_eq!(text_of(&scene, Face::Display), [day, weekday]);
        assert_eq!(
            text_of(&scene, Face::Label)[..2],
            ["47 MEMOS".to_string(), fmt_clock(&now)]
        );
    }

    #[test]
    fn a_clock_that_is_not_set_shows_the_two_words_and_no_clock() {
        let scene = check(&view(None, MemoCount::Count(47), Rail::Expanded));
        assert_eq!(text_of(&scene, Face::Display), ["Clock", "not set"]);
        let labels = text_of(&scene, Face::Label);
        assert!(labels.iter().all(|t| !t.contains(':')), "{labels:?}");
    }

    /// The inverted mark stands between the count and the clock
    /// at both rails and with the widest count.
    #[test]
    fn the_zone_mark_stands_between_the_count_and_the_clock_and_only_when_asked() {
        let plain = check(&normal());
        assert!(!text_of(&plain, Face::Label).contains(&EN.home_no_zone.to_string()));
        for (rail, memos) in [(Rail::Expanded, 47), (Rail::Slim, 47), (Rail::Slim, 99_999)] {
            let view = HomeView {
                zone_missing: true,
                plain_card: false,
                ..view(Some(at(12, 28, 23, 59)), MemoCount::Count(memos), rail)
            };
            let scene = check(&view);
            // (left edge, right edge, text) of the LABEL line's texts
            let mut label: Vec<(i32, i32, String)> = scene
                .texts()
                .filter_map(|item| match item {
                    Item::Text {
                        x,
                        y,
                        w,
                        align,
                        face: Face::Label,
                        text,
                        ..
                    } if *y == TOP_Y => {
                        let width = font::measure(Face::Label, text);
                        let left = if *align == Align::Right {
                            x + w - width
                        } else {
                            *x
                        };
                        Some((left, left + width, text.clone()))
                    }
                    _ => None,
                })
                .collect();
            label.sort_by_key(|t| t.0);
            let [count, mark, clock] = &label[..] else {
                panic!("{label:?}");
            };
            assert_eq!(mark.2, EN.home_no_zone);
            assert!(scene.texts().any(|item| matches!(
                item,
                Item::Text { text, invert: true, .. } if text == EN.home_no_zone
            )));
            assert!(count.1 < mark.0, "{rail:?} {memos}: clear of the count");
            assert!(mark.1 < clock.0, "clear of the clock");
        }
    }

    #[test]
    fn without_a_card_the_count_line_says_so() {
        let scene = check(&view(
            Some(at(10, 22, 9, 5)),
            MemoCount::NoCard,
            Rail::Expanded,
        ));
        assert_eq!(text_of(&scene, Face::Label)[0], "NO CARD");
    }

    #[test]
    fn a_list_not_read_yet_leaves_the_count_out() {
        let scene = check(&view(
            Some(at(10, 22, 9, 5)),
            MemoCount::Loading,
            Rail::Expanded,
        ));
        let labels = text_of(&scene, Face::Label);
        assert!(labels.contains(&"09:05".to_string()), "{labels:?}");
        assert!(
            labels
                .iter()
                .all(|t| !t.contains("MEMOS") && t != "NO CARD"),
            "{labels:?}"
        );
    }

    #[test]
    fn counts_cap_at_the_compact_form_and_zero_is_zero() {
        let scene = check(&view(None, MemoCount::Count(0), Rail::Expanded));
        assert_eq!(text_of(&scene, Face::Label)[0], "0 MEMOS");
        let scene = check(&view(None, MemoCount::Count(1000), Rail::Expanded));
        assert_eq!(text_of(&scene, Face::Label)[0], "999+ MEMOS");
    }

    #[test]
    fn the_stat_strip_has_the_two_real_numbers_and_the_battery_all_plain() {
        let scene = check(&normal());
        let numbers = text_of(&scene, Face::Number);
        assert_eq!(numbers, ["4", "3", "80"], "82 % is shown as 80");
        let hatched = scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Hatch,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(hatched, 0, "the real numbers are not hatched");
        let captions: Vec<_> = text_of(&scene, Face::Label)
            .into_iter()
            .filter(|t| ["TASKS", "EVENTS", "BAT", "%"].contains(&t.as_str()))
            .collect();
        assert_eq!(captions, ["TASKS", "EVENTS", "%", "BAT"]);
    }

    #[test]
    fn the_battery_is_shown_in_steps_of_ten_whatever_the_estimate() {
        for (exact, shown) in [
            (0, "0"),
            (4, "0"),
            (5, "10"),
            (94, "90"),
            (95, "100"),
            (100, "100"),
        ] {
            let mut view = normal();
            view.battery = BatteryReading::new(3900, exact).expect("reading");
            let numbers = text_of(&check(&view), Face::Number);
            assert_eq!(numbers.last().map(String::as_str), Some(shown), "{exact}");
        }
        let mut view = normal();
        view.battery = BatteryReading::none();
        assert_eq!(text_of(&check(&view), Face::Number), ["4", "3"]);
    }

    #[test]
    fn the_battery_number_and_the_chip_digits_share_one_top() {
        let scene = check(&normal());
        let tops: Vec<i32> = texts(&scene)
            .into_iter()
            .filter(|t| t.2 == Face::Number)
            .map(|t| t.1)
            .collect();
        assert_eq!(tops.len(), 3);
        assert!(tops.iter().all(|&y| y == tops[0]), "{tops:?}");
    }

    /// The left edges of the strip's three captions and the right edge of `BAT`'s widest line.
    fn strip_edges(scene: &Scene) -> Vec<(String, i32, i32)> {
        let line = Face::Label.metrics().line_height;
        texts(scene)
            .into_iter()
            .filter(|t| t.1 + line > STRIP_Y + chip_h())
            .filter(|t| ["TASKS", "EVENTS", "BAT", "SAVER"].contains(&t.3.as_str()))
            .map(|t| (t.3.clone(), t.0, t.0 + font::measure(t.2, &t.3)))
            .collect()
    }

    /// The rightmost ink of the strip: where `BAT`'s digits and unit, or its caption, end.
    fn strip_right(scene: &Scene) -> i32 {
        texts(scene)
            .into_iter()
            .filter(|t| t.1 >= STRIP_Y - 10)
            .map(|t| t.0 + font::measure(t.2, &t.3))
            .max()
            .expect("strip")
    }

    /// A view with the two counts, the battery's exact percent and the saver.
    fn with_strip(rail: Rail, tasks: u32, events: u32, percent: u8, saver: bool) -> HomeView {
        HomeView {
            stats: Some(HomeStats { tasks, events }),
            battery: BatteryReading::new(3900, percent).expect("reading"),
            saver,
            ..view(None, MemoCount::Count(1), rail)
        }
    }

    /// `TASKS` at the left edge, `BAT` at the right one and `EVENTS` at
    /// the x it has when both counts show `99+`, whatever the counts, the battery and the saver
    /// caption; clear of `BAT` and of `TASKS` in every case.
    #[test]
    fn the_strip_keeps_tasks_events_and_bat_in_fixed_places() {
        for rail in [Rail::Expanded, Rail::Slim] {
            let inner = shell::content_inner(rail);
            let widest = strip_edges(&check(&with_strip(rail, 130, 130, 80, false)));
            let fixed = widest.iter().find(|e| e.0 == "EVENTS").expect("EVENTS").1;
            for tasks in [1, 9, 10, 99, 100, 130] {
                for events in [1, 9, 10, 99, 100, 130] {
                    for percent in [0, 10, 90, 100] {
                        for saver in [false, true] {
                            let view = with_strip(rail, tasks, events, percent, saver);
                            let scene = check(&view);
                            let case = format!("{rail:?} {tasks} {events} {percent} {saver}");
                            let edges = strip_edges(&scene);
                            let caption = if saver { "SAVER" } else { "BAT" };
                            let edge = |name: &str| {
                                edges.iter().find(|e| e.0 == name).unwrap_or_else(|| {
                                    panic!("{name}: {case}");
                                })
                            };
                            assert_eq!(edge("TASKS").1, inner.x, "{case}");
                            assert_eq!(edge("EVENTS").1, fixed, "{case}");
                            assert_eq!(strip_right(&scene), inner.right(), "{case}");
                            let bat = Stat::battery(view.battery.shown_percent(), saver, &EN);
                            assert_eq!(edge(caption).1, inner.right() - bat.width(), "{case}");
                            let tasks_w = Stat::count(tasks, EN.section_tasks, &EN).width();
                            let events_w = Stat::count(events, EN.caption_events, &EN).width();
                            assert!(edge("TASKS").1 + tasks_w + 3 <= fixed, "{case}");
                            assert!(fixed + events_w + 3 <= edge(caption).1, "{case}");
                        }
                    }
                }
            }
        }
    }

    /// A count of zero is not drawn, neither its caption; the others stay.
    #[test]
    fn a_count_of_zero_and_its_caption_are_left_out_and_the_others_stay() {
        let inner = shell::content_inner(Rail::Expanded);
        let fixed = |view: &HomeView| strip_edges(&check(view));
        let both = fixed(&with_strip(Rail::Expanded, 3, 2, 80, false));
        let at = |edges: &[(String, i32, i32)], name: &str| {
            edges.iter().find(|e| e.0 == name).map(|e| e.1)
        };
        let no_tasks = with_strip(Rail::Expanded, 0, 2, 80, false);
        let scene = check(&no_tasks);
        assert_eq!(text_of(&scene, Face::Number), ["2", "80"]);
        let edges = strip_edges(&scene);
        assert_eq!(at(&edges, "TASKS"), None);
        assert_eq!(at(&edges, "EVENTS"), at(&both, "EVENTS"));
        assert_eq!(at(&edges, "BAT"), at(&both, "BAT"));
        let no_events = with_strip(Rail::Expanded, 3, 0, 80, false);
        let scene = check(&no_events);
        assert_eq!(text_of(&scene, Face::Number), ["3", "80"]);
        let edges = strip_edges(&scene);
        assert_eq!(at(&edges, "EVENTS"), None);
        assert_eq!(at(&edges, "TASKS"), Some(inner.x));
        let neither = check(&with_strip(Rail::Expanded, 0, 0, 80, false));
        assert_eq!(text_of(&neither, Face::Number), ["80"]);
        let words = text_of(&neither, Face::Label);
        assert!(!words.iter().any(|t| t == "TASKS" || t == "EVENTS"));
        assert!(words.contains(&"BAT".to_string()));
    }

    /// The digits of every stat stand on one top, and a hidden count changes none.
    #[test]
    fn a_hidden_count_leaves_the_others_on_one_baseline() {
        let scene = check(&with_strip(Rail::Expanded, 0, 12, 80, false));
        let tops: Vec<i32> = texts(&scene)
            .into_iter()
            .filter(|t| t.2 == Face::Number)
            .map(|t| t.1)
            .collect();
        assert_eq!(tops.len(), 2);
        assert_eq!(tops[0], tops[1]);
    }

    /// The `Item::Triangle` of the now mark, if the scene has one.
    fn now_marks(scene: &Scene) -> Vec<(i32, i32, i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Triangle {
                    x,
                    y,
                    w,
                    h,
                    dir: Dir::Down,
                    invert: false,
                } if *y < BAND_Y => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .collect()
    }

    /// A 7 × 4 caret 1 px above the band at the drawn time's x on the
    /// band's hours.
    #[test]
    fn the_now_mark_is_a_caret_over_the_band_at_the_time_of_the_draw() {
        let inner = shell::content_inner(Rail::Expanded);
        // 14:32 inside 08 to 18: minute 392 of 600
        let scene = check(&normal());
        let centre = inner.x + 392 * inner.w / 600;
        assert_eq!(
            now_marks(&scene),
            [(centre - 3, BAND_Y - 1 - NOW_H, 7, 4)],
            "7 × 4, its foot 1 px above the band"
        );
        // the hours widen to the day's events: 06:30 to 21:15 is 06 to 22, 14:32 is minute 512 of 960
        let busy = check(&HomeView {
            now: Some(at(10, 22, 14, 32)),
            ..with_timeline(&[span((6, 30), (21, 15))])
        });
        let centre = inner.x + 512 * inner.w / 960;
        assert_eq!(now_marks(&busy)[0].0, centre - 3);
        // two draws a minute apart differ only by the mark
        let later = HomeView {
            now: Some(at(10, 22, 14, 33)),
            ..normal()
        };
        assert_ne!(now_marks(&check(&later)), now_marks(&scene));
    }

    #[test]
    fn the_now_mark_stays_on_the_band_before_its_first_hour_and_after_its_last() {
        let inner = shell::content_inner(Rail::Expanded);
        let early = check(&HomeView {
            now: Some(at(10, 22, 7, 40)),
            ..normal()
        });
        assert_eq!(now_marks(&early)[0].0 + 3, inner.x, "the left edge");
        let late = check(&HomeView {
            now: Some(at(10, 22, 23, 59)),
            ..normal()
        });
        assert_eq!(
            now_marks(&late)[0].0 + 3,
            inner.right() - 1,
            "the right edge"
        );
    }

    /// Standby's band is too coarse for a mark.
    #[test]
    fn standbys_band_has_no_now_mark() {
        let view = nota_core::view::StandbyView {
            battery_pct: Some(80),
            now: Some(at(10, 22, 14, 32)),
            next_event: None,
            to_transcribe: 0,
            saver: false,
            timeline: vec![span((10, 0), (11, 0)), span((12, 30), (13, 30))],
        };
        let scene = crate::screens::standby::standby(&view, &EN);
        let carets = scene
            .items
            .iter()
            .filter(|item| matches!(item, Item::Triangle { .. }))
            .count();
        assert_eq!(carets, 0);
    }

    #[test]
    fn without_a_clock_there_is_no_now_mark() {
        let shown = view(None, MemoCount::Count(47), Rail::Expanded);
        assert!(now_marks(&check(&shown)).is_empty());
    }

    #[test]
    fn a_count_over_99_is_99_with_a_raised_plus() {
        let mut view = normal();
        view.stats = Some(HomeStats {
            tasks: 100,
            events: 99,
        });
        let scene = check(&view);
        assert_eq!(text_of(&scene, Face::Number), ["99", "99", "80"]);
        let plus: Vec<_> = texts(&scene).into_iter().filter(|t| t.3 == "+").collect();
        assert_eq!(plus.len(), 1, "only the stat above 99 has the mark");
        let digits = texts(&scene)
            .into_iter()
            .find(|t| t.2 == Face::Number)
            .expect("digits");
        let (unit_top, _) = components::cap_box(Face::Label);
        let (top, _) = components::cap_box(Face::Number);
        assert_eq!(
            plus[0].1 + unit_top,
            digits.1 + top,
            "raised to the digits' top"
        );
    }

    #[test]
    fn without_the_stats_the_battery_keeps_the_right_edge() {
        let mut view = normal();
        view.stats = None;
        let scene = check(&view);
        assert_eq!(text_of(&scene, Face::Number), ["80"]);
        let captions = text_of(&scene, Face::Label);
        assert!(!captions.iter().any(|t| t == "TASKS" || t == "EVENTS"));
        let bat = Stat::battery(view.battery.shown_percent(), false, &EN);
        let with_stats = strip_edges(&check(&normal()));
        let alone = strip_edges(&scene);
        let at = |edges: &[(String, i32, i32)]| edges.iter().find(|e| e.0 == "BAT").expect("BAT").1;
        assert_eq!(at(&alone), at(&with_stats));
        assert_eq!(
            at(&alone),
            shell::content_inner(Rail::Expanded).right() - bat.width()
        );
    }

    #[test]
    fn the_percent_is_inverted_at_or_below_p_bat_warn_and_only_then() {
        let strip_box = |exact: u8, rail: Rail| {
            let mut view = view(Some(at(10, 22, 14, 32)), MemoCount::Count(47), rail);
            view.battery = BatteryReading::new(3600, exact).expect("reading");
            let scene = check(&view);
            match scene.items.last() {
                Some(item @ Item::Invert { y, .. }) if *y >= STRIP_Y - LOW_PAD => {
                    Some(item.clone())
                }
                _ => None,
            }
        };
        for rail in [Rail::Expanded, Rail::Slim] {
            for exact in [0, 4, 5, 14] {
                assert!(strip_box(exact, rail).is_some(), "{exact} %");
            }
            for exact in [15, 20, 100] {
                assert!(strip_box(exact, rail).is_none(), "{exact} %");
            }
        }
        // the box encloses the drawn digits and the `%` with 3 px around them
        let Some(Item::Invert { x, y, w, h }) = strip_box(10, Rail::Expanded) else {
            panic!("no box");
        };
        let scene = check(&{
            let mut v = normal();
            v.battery = BatteryReading::new(3600, 10).expect("reading");
            v
        });
        let (digits_x, digits_y) = scene
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                Item::Text {
                    x,
                    y,
                    face: Face::Number,
                    ..
                } => Some((*x, *y)),
                _ => None,
            })
            .expect("digits");
        let (top, cap) = components::cap_box(Face::Number);
        assert_eq!((x, y), (digits_x - 3, digits_y + top - 3));
        assert_eq!(h, cap + 6);
        assert!(w > 6 + font::measure(Face::Number, "10"));
    }

    #[test]
    fn without_a_reading_the_battery_keeps_its_caption_only() {
        let mut view = normal();
        view.battery = BatteryReading::none();
        let scene = check(&view);
        assert_eq!(text_of(&scene, Face::Number), ["4", "3"]);
        assert!(text_of(&scene, Face::Label).contains(&"BAT".to_string()));
        assert!(!text_of(&scene, Face::Label).contains(&"%".to_string()));
    }

    #[test]
    fn every_battery_percent_fits_and_every_date_fits_at_both_rail_widths() {
        for rail in [Rail::Expanded, Rail::Slim] {
            for percent in [0, 5, 9, 10, 50, 99, 100] {
                let mut view = view(None, MemoCount::Count(12), rail);
                view.battery = BatteryReading::new(3900, percent).expect("reading");
                check(&view);
            }
            for month in 1..=12 {
                for day in [1, 9, 10, 28, 30, 31] {
                    let Some(now) = LocalTime::new(2026, month, day, 23, 59, 0) else {
                        continue;
                    };
                    let scene = check(&view(Some(now), MemoCount::Count(999), rail));
                    let (expected, _) = date_lines(Some(&now));
                    assert_eq!(text_of(&scene, Face::Display)[0], expected, "never cut");
                }
            }
        }
    }

    #[test]
    fn the_strip_ends_on_the_column_bottom_and_the_band_lies_between() {
        let scene = check(&normal());
        let inner = shell::content_inner(Rail::Expanded);
        let bottom = texts(&scene)
            .into_iter()
            .filter(|t| t.2 == Face::Label)
            .map(|t| t.1 + Face::Label.metrics().line_height)
            .max()
            .expect("captions");
        assert_eq!(bottom, inner.bottom());
        let band = scene
            .items
            .iter()
            .find(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Dots,
                        ..
                    }
                )
            })
            .expect("band");
        let (_, y, _, h) = bounds(band);
        let date_bottom = DATE_Y + DATE_PITCH + Face::Display.metrics().line_height;
        assert!(y >= DATE_Y + DATE_PITCH + 44 && y + h < STRIP_Y, "{y} {h}");
        assert!(
            date_bottom > y,
            "the second line box overlaps the band's top, its ink does not"
        );
    }

    #[test]
    fn the_header_shows_the_battery_and_the_web_icon_and_no_context() {
        let mut view = normal();
        view.web = Some(WebIcon::Hotspot);
        let scene = check(&view);
        assert!(scene
            .items
            .iter()
            .any(|i| matches!(i, Item::Bitmap { icon, .. } if *icon == crate::Icon::Hotspot)));
        let header_texts: Vec<_> = scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { y, text, .. } if *y < shell::HEADER_H => Some(text.clone()),
                _ => None,
            })
            .collect();
        let shortcut = view.shortcuts[0].label().map(|l| EN.label(l).to_string());
        let expected: Vec<String> = shortcut.into_iter().chain(["REC".to_string()]).collect();
        assert_eq!(header_texts, expected, "only the A labels, no context");
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        assert_eq!(home(&normal(), &EN), home(&normal(), &EN));
    }
}
