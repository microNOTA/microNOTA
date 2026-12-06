// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's month view. The header names the month by its form (`Oct 2026`); the weeks are rows
//! under the weekday letters; a date shows its number and a square per event up to three, a `+`
//! beyond; the neighbouring months' days lie on the dot raster (their number on a paper chip, no
//! squares); the cursor's date is inverted, today has the bar along its top. The status line is
//! the cursor's date and its count. The view holds counts only.

use nota_core::format::{fmt_count, fmt_month_year};
use nota_core::time::Weekday;
use nota_core::view::MonthView;

use super::cal::{frame, letter, status, text, today_bar, TODAY_H};
use crate::components;
use crate::font::{self, Face};
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

/// The month's rows start under the weekday letters.
const MONTH_TOP: i32 = ROWS_TOP + 10;
const MONTH_BOTTOM: i32 = STATUS_Y - 3;
/// A row is at most this tall (a five-week month fills the column, a four-week one does not).
const ROW_MAX: i32 = 30;
/// The side of an event's square.
const MARK: i32 = 3;
/// A neighbouring month's dot cell stands this far in from its column on each side and ends this
/// far above the next row's first dot row: two such cells are 4 px apart
/// sideways and from one row to the next, so a six-week month's patterned days never run
/// together.
const OUTSIDE_INSET: i32 = 2;
/// How many squares a date shows before the `+`.
const MARKS_MAX: u32 = 3;

pub fn month(view: &MonthView, strings: &Strings) -> Scene {
    let rail = view.chrome.rail;
    let mut scene = frame(
        &view.label_state(),
        &view.chrome,
        &fmt_month_year(view.first),
        strings,
    );
    let inner = shell::content_inner(rail);
    let col = inner.w / 7;
    let left = inner.x + (inner.w - 7 * col) / 2;
    let weeks = view.weeks().max(1);
    let row_h = ((MONTH_BOTTOM - MONTH_TOP) / weeks as i32).min(ROW_MAX);
    for (i, day) in Weekday::ALL.iter().enumerate() {
        scene.push(text(
            left + i as i32 * col,
            ROWS_TOP,
            col,
            Align::Center,
            &letter(*day),
        ));
    }
    let mut cursor_cell = None;
    for week in 0..weeks {
        let y = MONTH_TOP + week as i32 * row_h;
        scene.push(Item::Rule {
            x: left,
            y,
            w: 7 * col,
            thickness: 1,
            dotted: true,
        });
        for d in 0..7 {
            let index = week * 7 + d;
            let x = left + d as i32 * col;
            date_cell(&mut scene, view, index, (x, y), (col, row_h), strings);
            if view.today == Some(index) {
                scene.push(today_bar(x, y + 2, col));
            }
            if view.cursor == index {
                cursor_cell = Some(Item::Invert {
                    x: x + 1,
                    y: y + TODAY_H + 3,
                    w: col - 2,
                    h: row_h - TODAY_H - 4,
                });
            }
        }
    }
    scene.push(Item::Rule {
        x: left,
        y: MONTH_TOP + weeks as i32 * row_h,
        w: 7 * col,
        thickness: 1,
        dotted: true,
    });
    scene.extend(cursor_cell);
    scene.push(status(rail, &view.cells[view.cursor], strings));
    scene
}

/// One date of the grid at `(x, y)` in a cell of `(col, row_h)`: its number and its squares, or
/// the dimmed form of a neighbouring month's day.
fn date_cell(
    scene: &mut Scene,
    view: &MonthView,
    index: usize,
    (x, y): (i32, i32),
    (col, row_h): (i32, i32),
    strings: &Strings,
) {
    let Some(cell) = view.cells.get(index) else {
        return;
    };
    let (label_top, cap) = components::cap_box(Face::Label);
    let number = fmt_count(u32::from(cell.date.day()));
    if view.in_month(index) {
        scene.push(text(
            x,
            y + TODAY_H + 4 - label_top,
            col,
            Align::Center,
            &number,
        ));
    } else {
        scene.push(Item::Rect {
            x: x + OUTSIDE_INSET,
            y: y + 2,
            w: col - 2 * OUTSIDE_INSET,
            h: row_h - 2 * OUTSIDE_INSET,
            paint: Paint::Dots,
            outline: false,
        });
        let w = font::measure(Face::Label, &number);
        scene.extend(components::paper_chip(
            x + (col - w) / 2 - 1,
            y + 2,
            Face::Label,
            &number,
        ));
        return;
    }
    let marks = cell.count.min(MARKS_MAX) as i32;
    let plus = cell.count > MARKS_MAX;
    let plus_w = font::measure(Face::Label, strings.unit_more);
    let marks_w = marks * (MARK + 1) - 1 + if plus { plus_w } else { 0 };
    let mut mx = x + (col - marks_w) / 2;
    let my = y + TODAY_H + 4 + cap + 3;
    for _ in 0..marks {
        scene.push(Item::Rect {
            x: mx,
            y: my,
            w: MARK,
            h: MARK,
            paint: Paint::Ink,
            outline: false,
        });
        mx += MARK + 1;
    }
    if plus {
        scene.push(text(
            mx,
            my + MARK - cap - label_top,
            plus_w,
            Align::Left,
            strings.unit_more,
        ));
    }
}

#[cfg(test)]
mod tests {
    use nota_core::date::CivilDate;
    use nota_core::nav::{Label, Rail};
    use nota_core::transcribe::session::Glyph;
    use nota_core::view::{Chrome, DateCell};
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

    /// The grid of the month of `year`/`month`, Monday first, `count` events on every date.
    fn view(year: u16, month: u8, count: u32) -> MonthView {
        let first = CivilDate::new(year, month, 1).expect("date");
        let start = first
            .add_days(-(first.weekday().index() as i64))
            .expect("date");
        let weeks = (first.last_of_month().days() - start.days()) / 7 + 1;
        MonthView {
            first,
            cells: (0..weeks * 7)
                .map(|i| DateCell {
                    date: start.add_days(i).expect("date"),
                    count,
                    all_day: false,
                    blocks: Vec::new(),
                })
                .collect(),
            cursor: 0,
            today: None,
            chord: Label::Today,
            chrome: chrome(Rail::Expanded),
        }
        .with_cursor_on(first)
    }

    trait WithCursor {
        fn with_cursor_on(self, date: CivilDate) -> Self;
    }

    impl WithCursor for MonthView {
        fn with_cursor_on(mut self, date: CivilDate) -> Self {
            self.cursor = self
                .cells
                .iter()
                .position(|c| c.date == date)
                .expect("the date is in the grid");
            self
        }
    }

    fn check(view: &MonthView) -> Scene {
        let scene = month(view, &EN);
        assert_valid(&scene);
        let labels = nota_core::nav::labels(&nota_core::nav::Screen::Calendar, &view.label_state());
        let context = fmt_month_year(view.first);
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

    fn squares(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|i| {
                matches!(i, Item::Rect { w, h, paint: Paint::Ink, y, x, .. }
                    if *w == MARK && *h == MARK && *y >= ROWS_TOP && *x >= 49)
            })
            .count()
    }

    #[test]
    fn four_five_and_six_week_months_fit_at_both_rails_with_every_count() {
        // Feb 2027 has four weeks, Oct 2026 five, Nov 2026 six (the 1st is a Sunday)
        for (year, month, weeks) in [(2027, 2, 4), (2026, 10, 5), (2026, 11, 6)] {
            for count in [0, 1, 3, 4, 999, 1_000_000] {
                for rail in [Rail::Expanded, Rail::Slim] {
                    let mut shown = view(year, month, count);
                    assert_eq!(shown.weeks(), weeks);
                    shown.chrome.rail = rail;
                    let inside: Vec<usize> = (0..shown.cells.len())
                        .filter(|i| shown.in_month(*i))
                        .collect();
                    for cursor in inside {
                        shown.cursor = cursor;
                        shown.today = Some(cursor);
                        check(&shown);
                    }
                }
            }
        }
    }

    #[test]
    fn the_header_the_status_line_and_the_chord_word_name_the_view() {
        let mut shown = view(2026, 10, 2);
        shown.cursor = 3 + 21;
        shown.today = Some(shown.cursor);
        let shown_words = words(&check(&shown));
        for word in [
            "Oct 2026",
            "Thu 22 Oct  2 EVENTS",
            "TODAY",
            "M",
            "T",
            "W",
            "F",
            "S",
        ] {
            assert!(
                shown_words.contains(&word.to_string()),
                "{word}: {shown_words:?}"
            );
        }
        shown.cells[shown.cursor].count = 0;
        assert!(words(&check(&shown)).contains(&"Thu 22 Oct  NO EVENTS".to_string()));
    }

    #[test]
    fn a_date_shows_a_square_per_event_up_to_three_and_a_plus_beyond() {
        let squares_of = |count| {
            let mut shown = view(2026, 10, 0);
            let at = shown.cursor;
            shown.cells[at].count = count;
            let scene = check(&shown);
            (squares(&scene), words(&scene).contains(&"+".to_string()))
        };
        assert_eq!(squares_of(0), (0, false));
        assert_eq!(squares_of(1), (1, false));
        assert_eq!(squares_of(3), (3, false));
        assert_eq!(squares_of(4), (3, true));
        assert_eq!(squares_of(500), (3, true));
    }

    #[test]
    fn the_neighbouring_months_days_lie_on_the_dots_and_carry_no_squares() {
        let mut shown = view(2026, 10, 2);
        shown.cursor = 10;
        let scene = check(&shown);
        let outside = (0..shown.cells.len())
            .filter(|i| !shown.in_month(*i))
            .count();
        let dots = scene
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Dots,
                        ..
                    }
                )
            })
            .count();
        assert!(outside > 0);
        assert_eq!(dots, outside);
        let inside = shown.cells.len() - outside;
        assert_eq!(
            squares(&scene),
            2 * inside,
            "two squares on each date of the month"
        );
    }

    #[test]
    fn the_neighbouring_months_dot_cells_keep_four_pixels_between_them() {
        // August 2026 has six weeks: five days of July in the first, six of September in the last
        for rail in [Rail::Expanded, Rail::Slim] {
            let mut shown = view(2026, 8, 1);
            shown.chrome.rail = rail;
            assert_eq!(shown.weeks(), 6);
            let cells: Vec<(i32, i32, i32, i32)> = check(&shown)
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Rect {
                        x,
                        y,
                        w,
                        h,
                        paint: Paint::Dots,
                        ..
                    } => Some((*x, *y, *x + *w, *y + *h)),
                    _ => None,
                })
                .collect();
            assert_eq!(cells.len(), 11);
            for (i, a) in cells.iter().enumerate() {
                for b in &cells[i + 1..] {
                    let across = (b.0 - a.2).max(a.0 - b.2);
                    let down = (b.1 - a.3).max(a.1 - b.3);
                    assert!(across.max(down) >= 4, "{a:?} and {b:?} are too close");
                }
            }
        }
    }

    #[test]
    fn the_cursors_date_is_inverted_and_today_has_the_bar_along_its_top() {
        let mut shown = view(2026, 10, 0);
        let content = shell::content_box(Rail::Expanded);
        let inversions = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Invert { x, .. } if *x >= content.x))
                .count()
        };
        let bars = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { h, paint: Paint::Ink, y, .. } if *h == TODAY_H && *y >= MONTH_TOP))
                .count()
        };
        let scene = check(&shown);
        assert_eq!((inversions(&scene), bars(&scene)), (1, 0));
        shown.today = Some(shown.cursor);
        assert_eq!(bars(&check(&shown)), 1);
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        let shown = view(2026, 10, 2);
        assert_eq!(month(&shown, &EN), month(&shown, &EN));
    }
}
