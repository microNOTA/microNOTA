// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's week view. The header names the week by its form (`19-25 Oct`); seven columns Mon to
//! Sun under a weekday letter and the date; the cursor's date is inverted, today has a 2 px bar
//! along the top of its cell, a short ink bar under the date marks an all-day event; the timed
//! events are ink blocks by their time over the view's hours (an hour label and a dotted rule
//! every two hours), overlapping ones side by side in the column. The status line is the
//! cursor's date and its count. No title is drawn, so the view holds none and `P_CAPACITY` does
//! not enter the draw.

use nota_core::format::{fmt_count, fmt_entry_number, fmt_week};
use nota_core::nav::Rail;
use nota_core::params::P_TIMELINE_MIN;
use nota_core::view::{DateCell, WeekBlock, WeekView};

use super::cal::{frame, letter, status, text, today_bar, TODAY_H};
use crate::components;
use crate::font::Face;
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

/// The hour labels' column.
const HOURS_W: i32 = 14;
/// The weekday letter and the date above the columns.
const LETTER_Y: i32 = ROWS_TOP + 4;
const DATE_Y: i32 = ROWS_TOP + 13;
const HEAD_H: i32 = 24;
/// The all-day mark under the date.
const ALL_DAY_Y: i32 = ROWS_TOP + HEAD_H + 2;
const ALL_DAY_H: i32 = 2;
/// The grid ends above the status line.
const GRID_TOP: i32 = ROWS_TOP + HEAD_H + 8;
const GRID_BOTTOM: i32 = STATUS_Y - 4;

/// The columns of the week: the box, the left edge of the first date and a date's width.
fn columns(rail: Rail) -> (shell::Rect, i32, i32) {
    let inner = shell::content_inner(rail);
    let col = (inner.w - HOURS_W) / 7;
    (inner, inner.right() - 7 * col, col)
}

pub fn week(view: &WeekView, strings: &Strings) -> Scene {
    let rail = view.chrome.rail;
    let context = fmt_week(view.monday(), view.days[6].date);
    let mut scene = frame(&view.label_state(), &view.chrome, &context, strings);
    let (inner, left, col) = columns(rail);
    let (h0, h1) = view.hours;
    let span = (i32::from(h1) - i32::from(h0)).max(1) * 60;
    let y_of =
        |m: u16| GRID_TOP + (i32::from(m) - i32::from(h0) * 60) * (GRID_BOTTOM - GRID_TOP) / span;
    for hour in (h0..=h1).filter(|h| h % 2 == 0) {
        let y = y_of(u16::from(hour) * 60);
        scene.push(Item::Rule {
            x: left,
            y,
            w: 7 * col,
            thickness: 1,
            dotted: true,
        });
        let (top, cap) = components::cap_box(Face::Label);
        scene.push(text(
            inner.x,
            (y - cap / 2 - top).min(GRID_BOTTOM - cap - top),
            HOURS_W,
            Align::Left,
            &fmt_entry_number(u32::from(hour)),
        ));
    }
    let mut cursor_cell = None;
    for (i, cell) in view.days.iter().enumerate() {
        let x = left + i as i32 * col;
        day_cell(&mut scene, cell, x, col, &y_of);
        if view.today == Some(i) {
            scene.push(today_bar(x, ROWS_TOP, col));
        }
        if view.cursor == i {
            cursor_cell = Some(Item::Invert {
                x: x + 1,
                y: ROWS_TOP + TODAY_H + 1,
                w: col - 2,
                h: HEAD_H - TODAY_H - 2,
            });
        }
    }
    scene.extend(cursor_cell);
    scene.push(status(rail, &view.days[view.cursor], strings));
    scene
}

/// One date's column: its letter, the date, the all-day bar and the blocks.
fn day_cell(scene: &mut Scene, cell: &DateCell, x: i32, col: i32, y_of: &impl Fn(u16) -> i32) {
    scene.push(text(
        x,
        LETTER_Y,
        col,
        Align::Center,
        &letter(cell.date.weekday()),
    ));
    scene.push(text(
        x,
        DATE_Y,
        col,
        Align::Center,
        &fmt_count(u32::from(cell.date.day())),
    ));
    if cell.all_day {
        scene.push(Item::Rect {
            x: x + 3,
            y: ALL_DAY_Y,
            w: col - 6,
            h: ALL_DAY_H,
            paint: Paint::Ink,
            outline: false,
        });
    }
    let lanes = overlap_lanes(&cell.blocks);
    let count = lanes.iter().max().map_or(1, |m| m + 1) as i32;
    let lane_w = (col - 3) / count;
    for (block, lane) in cell.blocks.iter().zip(lanes) {
        let y = y_of(block.start_min);
        scene.push(Item::Rect {
            x: x + 2 + lane as i32 * lane_w,
            y,
            w: lane_w - 1,
            h: (y_of(block.end_min) - y).max(i32::from(P_TIMELINE_MIN)),
            paint: Paint::Ink,
            outline: false,
        });
    }
}

/// The lane of each block of a date, by start: the lowest lane free at its start.
fn overlap_lanes(blocks: &[WeekBlock]) -> Vec<usize> {
    let mut ends: Vec<u16> = Vec::with_capacity(WeekView::BLOCKS_MAX);
    blocks
        .iter()
        .map(|block| {
            let end = block.end_min.max(block.start_min + 1);
            let lane = ends
                .iter()
                .position(|&e| e <= block.start_min)
                .unwrap_or(ends.len());
            if lane == ends.len() {
                ends.push(end);
            } else {
                ends[lane] = end;
            }
            lane
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use nota_core::date::CivilDate;
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::Chrome;
    use nota_core::BatteryReading;

    use super::*;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid};

    fn chrome(rail: Rail) -> Chrome {
        Chrome {
            battery: BatteryReading::new(3900, 80).expect("reading"),
            web: None,
            rail,
            glyph: Glyph::ABSENT,
        }
    }

    fn block(start_min: u16, end_min: u16) -> WeekBlock {
        WeekBlock {
            start_min,
            end_min,
            point: start_min == end_min,
        }
    }

    /// The week of Mon 19 to Sun 25 Oct 2026 with `blocks` and `count` on every date.
    fn view(blocks: &[WeekBlock], count: u32, hours: (u8, u8)) -> WeekView {
        let monday = CivilDate::new(2026, 10, 19).expect("date");
        WeekView {
            days: std::array::from_fn(|i| DateCell {
                date: monday.add_days(i as i64).expect("date"),
                count,
                all_day: false,
                blocks: blocks.to_vec(),
            }),
            cursor: 3,
            today: Some(3),
            hours,
            chrome: chrome(Rail::Expanded),
        }
    }

    fn check(view: &WeekView) -> Scene {
        let scene = week(view, &EN);
        assert_valid(&scene);
        let context = fmt_week(view.monday(), view.days[6].date);
        let state = view.label_state();
        let labels = nota_core::nav::labels(&nota_core::nav::Screen::Calendar, &state);
        let right = shell::HeaderRight {
            context: &context,
            icon: None,
            battery: shell::battery_step(&view.chrome.battery),
            todo: false,
            glyph: view.chrome.glyph,
            update: false,
        };
        let chrome = shell::frame(&labels, view.chrome.rail, &right, &EN);
        assert_shell_rule(&scene, &chrome, view.chrome.rail);
        scene
    }

    fn words(scene: &Scene) -> Vec<String> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Text { text, .. } | Item::VText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The ink bars of `h` px at the row `y`, as (x, y, w).
    fn bars(scene: &Scene, y: i32, h: i32) -> Vec<(i32, i32, i32)> {
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Rect {
                    x,
                    y: ry,
                    w,
                    h: rh,
                    paint: Paint::Ink,
                    ..
                } if *rh == h && *ry == y && *x >= 49 => Some((*x, *ry, *w)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_look_of_the_week_draws_inside_the_content_box_and_every_text_fits() {
        let day = [block(8 * 60, 9 * 60), block(8 * 60 + 30, 10 * 60)];
        let busy: Vec<WeekBlock> = (0..WeekView::BLOCKS_MAX as u16)
            .map(|i| block(i * 20, i * 20 + 90))
            .collect();
        let late = [block(22 * 60, 1440), block(0, 30), block(12 * 60, 12 * 60)];
        let looks = [
            view(&[], 0, (8, 18)),
            view(&day, 2, (8, 18)),
            view(&busy, 999, (0, 24)),
            view(&late, 1_000_000, (0, 24)),
        ];
        for rail in [Rail::Expanded, Rail::Slim] {
            for mut shown in looks.clone() {
                shown.chrome.rail = rail;
                for cursor in 0..7 {
                    shown.cursor = cursor;
                    shown.today = (cursor % 2 == 0).then_some(cursor);
                    check(&shown);
                }
            }
        }
    }

    #[test]
    fn the_header_the_status_line_and_the_chord_word_name_the_view() {
        let mut shown = view(&[block(9 * 60, 10 * 60)], 3, (8, 18));
        let scene = check(&shown);
        let shown_words = words(&scene);
        for word in [
            "19-25 Oct",
            "Thu 22 Oct  3 EVENTS",
            "MONTH",
            "UP",
            "DOWN",
            "OPEN",
        ] {
            assert!(
                shown_words.contains(&word.to_string()),
                "{word}: {shown_words:?}"
            );
        }
        shown.days[3].count = 1;
        assert!(words(&check(&shown)).contains(&"Thu 22 Oct  1 EVENT".to_string()));
        shown.days[3].count = 0;
        assert!(words(&check(&shown)).contains(&"Thu 22 Oct  NO EVENTS".to_string()));
        shown.cursor = 6;
        shown.days[6].count = 2;
        assert!(words(&check(&shown)).contains(&"Sun 25 Oct  2 EVENTS".to_string()));
    }

    #[test]
    fn a_week_across_two_months_names_both() {
        let mut shown = view(&[], 0, (8, 18));
        let monday = CivilDate::new(2026, 9, 28).expect("date");
        for (i, cell) in shown.days.iter_mut().enumerate() {
            cell.date = monday.add_days(i as i64).expect("date");
        }
        assert!(words(&check(&shown)).contains(&"28 Sep-4 Oct".to_string()));
    }

    #[test]
    fn the_cursors_date_is_inverted_and_today_has_the_bar_along_its_top() {
        let mut shown = view(&[], 0, (8, 18));
        let content = shell::content_box(Rail::Expanded);
        let inversions = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Invert { x, .. } if *x >= content.x))
                .count()
        };
        let scene = check(&shown);
        assert_eq!(inversions(&scene), 1);
        assert_eq!(bars(&scene, ROWS_TOP, TODAY_H).len(), 1);
        shown.today = None;
        assert!(
            bars(&check(&shown), ROWS_TOP, TODAY_H).is_empty(),
            "no clock, no bar"
        );
    }

    #[test]
    fn an_all_day_event_is_a_short_bar_under_its_date() {
        let mut shown = view(&[], 1, (8, 18));
        assert!(bars(&check(&shown), ALL_DAY_Y, ALL_DAY_H).is_empty());
        shown.days[1].all_day = true;
        shown.days[5].all_day = true;
        let scene = check(&shown);
        assert_eq!(bars(&scene, ALL_DAY_Y, ALL_DAY_H).len(), 2);
    }

    #[test]
    fn overlapping_blocks_stand_side_by_side_and_the_others_share_the_columns_width() {
        let blocks = |scene: &Scene| {
            let mut found: Vec<(i32, i32, i32)> = scene
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Rect {
                        x,
                        y,
                        w,
                        paint: Paint::Ink,
                        outline: false,
                        ..
                    } if *y >= GRID_TOP - 1 && *x >= 49 => Some((*x, *y, *w)),
                    _ => None,
                })
                .collect();
            found.sort_unstable();
            found
        };
        let mut shown = view(&[], 2, (8, 18));
        shown.days[0].blocks = vec![block(9 * 60, 10 * 60), block(13 * 60, 14 * 60)];
        shown.days[1].blocks = vec![block(10 * 60, 11 * 60 + 30), block(11 * 60, 12 * 60)];
        let found = blocks(&check(&shown));
        let (_, _, col) = columns(Rail::Expanded);
        let (_, left, _) = columns(Rail::Expanded);
        let first: Vec<_> = found.iter().filter(|b| b.0 < left + col).collect();
        let second: Vec<_> = found.iter().filter(|b| b.0 >= left + col).collect();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].0, first[1].0, "no overlap: one lane");
        assert_eq!(
            first[0].2,
            col - 4,
            "the lane is the column less its margins"
        );
        assert_eq!(second.len(), 2);
        assert_ne!(second[0].0, second[1].0, "overlap: two lanes");
        assert_eq!(second[0].2, (col - 3) / 2 - 1);
    }

    #[test]
    fn a_point_is_at_least_p_timeline_min_tall() {
        let mut shown = view(&[], 1, (8, 18));
        shown.days[0].blocks = vec![block(12 * 60, 12 * 60)];
        let scene = check(&shown);
        let tall = scene.items.iter().any(|item| {
            matches!(item, Item::Rect { h, outline: false, paint: Paint::Ink, y, .. }
                if *h == i32::from(P_TIMELINE_MIN) && *y >= GRID_TOP)
        });
        assert!(tall);
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let shown = view(&[block(9 * 60, 10 * 60)], 1, (8, 18));
        assert_eq!(week(&shown, &EN), week(&shown, &EN));
    }
}
