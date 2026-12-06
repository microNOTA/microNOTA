// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar's day view. The grid: hour labels left, a dotted rule per hour, boxes with
//! ROW titles, the now-line, the cursor's box inverted with a 2 px ring; the view adds the `ALL` band
//! of 18 px above the hours (the all-day events side by side), the hours widened to the day's
//! events (the pitch shrinks from 14 px to fit), a point event as a 1 px rule with its title on a
//! paper chip, and `n DUE` in the status line. The view holds the day's events (a day has few;
//! the grid draws every one), so `P_CAPACITY` does not enter the draw.

use nota_core::date::CivilDate;
use nota_core::format::{fmt_entry_number, fmt_ratio, fmt_weekday_day};
use nota_core::nav::{self, Action, LabelState, Screen};
use nota_core::refresh::Tone;
use nota_core::time::LocalTime;
use nota_core::view::{CalendarView, DayEvent};

use super::rows::{on_baseline, right_text, GAP, ROW_18};
use crate::components::{self, CHIP_PAD, NOW_RULE, NOW_TRIANGLE_W};
use crate::font::{self, Face};
use crate::scene::{Align, Item, Paint, Scene};
use crate::shell::{self, HeaderRight, Rect, ROWS_TOP, STATUS_Y};
use crate::strings::Strings;

/// The all-day band's height and the gap below it.
const BAND_H: i32 = ROW_18;
/// How many all-day events share the band side by side (at most two are wide enough to read).
const BAND_MAX: usize = 2;
const BAND_GAP: i32 = 4;
/// The hour labels' column.
const LABEL_COL_W: i32 = 18;
const LABEL_W: i32 = 12;
/// The pitch of an hour at most; it shrinks to fit the widened day.
const HOUR_H_MAX: i32 = 14;
/// The grid ends above the status line, with room for a box's ring.
const GRID_BOTTOM: i32 = STATUS_Y - 4;
const MIN_BOX_H: i32 = 12;
const BOX_GAP: i32 = 1;
const TEXT_DX: i32 = 3;
const TEXT_DY: i32 = 2;
const CURSOR_RING: i32 = 2;

/// `Thu 22 Oct`: the header's day; empty for a date the calendar cannot name.
pub(super) fn day_context(date: CivilDate) -> String {
    LocalTime::new(date.year(), date.month(), date.day(), 0, 0, 0)
        .map_or_else(String::new, |at| fmt_weekday_day(&at))
}

/// The grid of a day: where the hours start and how tall one is.
struct Grid {
    top: i32,
    hour_h: i32,
    first_hour: i32,
    hours: i32,
}

impl Grid {
    fn of(view: &CalendarView, band: bool) -> Grid {
        let top = if band {
            ROWS_TOP + BAND_H + BAND_GAP
        } else {
            ROWS_TOP + 4
        };
        let (h0, h1) = view.hours;
        let hours = i32::from(h1).max(i32::from(h0) + 1) - i32::from(h0);
        Grid {
            top,
            hour_h: ((GRID_BOTTOM - top) / hours).min(HOUR_H_MAX),
            first_hour: i32::from(h0),
            hours,
        }
    }

    fn bottom(&self) -> i32 {
        self.top + self.hours * self.hour_h
    }

    fn minute_y(&self, minute: u16) -> i32 {
        self.top + (i32::from(minute) - self.first_hour * 60) * self.hour_h / 60
    }

    /// A box may hang this far below the last rule (an event starting late keeps its minimum).
    fn floor(&self) -> i32 {
        self.bottom() + MIN_BOX_H
    }
}

pub fn day(view: &CalendarView, strings: &Strings) -> Scene {
    let mut scene = Scene::new(Tone::Light);
    let state = LabelState {
        action: if view.cursor.is_some() {
            Action::Usual
        } else {
            Action::Nothing
        },
        still: view.still,
        alone: view.alone,
        chord: view.chord,
        ..LabelState::default()
    };
    let labels = nav::labels(&Screen::Calendar, &state);
    let context = view
        .day
        .map_or_else(|| strings.no_clock.to_string(), day_context);
    let right = HeaderRight {
        context: &context,
        icon: view.chrome.web.map(shell::web_icon),
        battery: shell::battery_step(&view.chrome.battery),
        todo: false,
        glyph: view.chrome.glyph,
        update: false,
    };
    scene.extend(shell::frame(&labels, view.chrome.rail, &right, strings));
    let content = shell::content_box(view.chrome.rail);
    let inner = shell::content_inner(view.chrome.rail);
    if view.events.is_empty() {
        scene.push(Item::line(
            inner.x,
            ROWS_TOP + 6,
            inner.w,
            Align::Left,
            Face::Body,
            strings.calendar_empty,
            false,
        ));
        return scene;
    }
    let events_x = inner.x + LABEL_COL_W;
    let all_day: Vec<&DayEvent> = view.events.iter().filter(|e| e.all_day).collect();
    let timed: Vec<&DayEvent> = view.events.iter().filter(|e| !e.all_day).collect();
    let grid = Grid::of(view, !all_day.is_empty());
    let band_rects = if all_day.is_empty() {
        Vec::new()
    } else {
        let focus = view.cursor.filter(|c| *c < all_day.len()).unwrap_or(0);
        all_day_band(&mut scene, &all_day, focus, inner, events_x, strings)
    };
    hour_rules(&mut scene, inner, events_x, &grid);
    let rects = boxes(&timed, events_x, inner.right() - events_x, &grid);
    for (event, rect) in timed.iter().zip(&rects) {
        if let Some(rect) = rect {
            event_box(&mut scene, event, *rect);
        }
    }
    if let Some(now) = view.now_min {
        let (h0, h1) = (grid.first_hour * 60, (grid.first_hour + grid.hours) * 60);
        if (h0..=h1).contains(&i32::from(now)) {
            let x = events_x - NOW_TRIANGLE_W - 1;
            scene.extend(components::now_line(
                x,
                grid.minute_y(now) - NOW_RULE / 2,
                inner.right() - x,
            ));
        }
    }
    if view.due > 0 {
        scene.push(shell::status_line(
            view.chrome.rail,
            &strings.fmt_due(view.due),
        ));
    }
    if let Some(cursor) = view.cursor {
        // the cursor walks the all-day events first, then the timed ones (the view's order)
        let rect = if cursor < band_rects.len() {
            Some(band_rects[cursor])
        } else {
            rects.get(cursor - band_rects.len()).copied().flatten()
        };
        if let Some(rect) = rect {
            scene.push(cursor_ring(rect, content));
        }
    }
    scene
}

/// A dotted rule per hour and its two-digit label.
fn hour_rules(scene: &mut Scene, inner: Rect, events_x: i32, grid: &Grid) {
    let (_, cap) = components::cap_box(Face::Label);
    for hour in 0..=grid.hours {
        let y = grid.top + hour * grid.hour_h;
        scene.push(Item::Rule {
            x: events_x,
            y,
            w: inner.right() - events_x,
            thickness: 1,
            dotted: true,
        });
        let label = fmt_entry_number((grid.first_hour + hour) as u32);
        scene.push(Item::line(
            inner.x,
            on_baseline(Face::Label, y + (cap + 1) / 2),
            LABEL_W,
            Align::Right,
            Face::Label,
            &label,
            false,
        ));
    }
}

/// The stacking rule over the timed events of the day, in their order: a box starts at its
/// minute but not above the one before it (plus the gap), is at least `MIN_BOX_H` tall and ends
/// before the next; an event that no longer fits above the floor is not drawn.
fn boxes(events: &[&DayEvent], x: i32, w: i32, grid: &Grid) -> Vec<Option<Rect>> {
    let mut tops: Vec<Option<i32>> = Vec::with_capacity(events.len());
    let mut previous: Option<i32> = None;
    for event in events {
        let mut y = grid.minute_y(event.start_min);
        if let Some(p) = previous {
            y = y.max(p + MIN_BOX_H + BOX_GAP);
        }
        let fits = y + MIN_BOX_H <= grid.floor();
        if fits {
            previous = Some(y);
        }
        tops.push(fits.then_some(y));
    }
    events
        .iter()
        .enumerate()
        .map(|(i, event)| {
            let y = tops[i]?;
            let natural = (grid.minute_y(event.end_min) - y).max(MIN_BOX_H);
            let next_top = tops[i + 1..].iter().flatten().next();
            let limit = next_top.map_or(grid.floor(), |t| t - BOX_GAP);
            let h = natural.min(limit - y);
            Some(Rect { x, y, w, h })
        })
        .collect()
}

fn event_box(scene: &mut Scene, event: &DayEvent, rect: Rect) {
    let (top, _) = components::cap_box(Face::Row);
    let text_x = rect.x + TEXT_DX;
    let text_w = rect.w - 2 * TEXT_DX;
    if event.point {
        // a point event is a line at its minute with the title on a chip
        scene.push(Item::Rule {
            x: rect.x,
            y: rect.y,
            w: rect.w,
            thickness: 1,
            dotted: false,
        });
        let text = font::fit_words(Face::Row, &event.title, text_w - 2 * CHIP_PAD);
        scene.extend(components::paper_chip(
            text_x,
            rect.y + TEXT_DY - CHIP_PAD,
            Face::Row,
            &text,
        ));
        return;
    }
    scene.push(Item::Rect {
        x: rect.x,
        y: rect.y,
        w: rect.w,
        h: rect.h,
        paint: Paint::Paper,
        outline: true,
    });
    scene.push(Item::line(
        text_x,
        rect.y + TEXT_DY - top,
        text_w,
        Align::Left,
        Face::Row,
        &event.title,
        false,
    ));
}

/// The all-day band: up to [`BAND_MAX`] events side by side in outline boxes, `ALL` in the label
/// column. A day with more all-day events shows one full-width box with the event of the cursor
/// (the first when the cursor is below) and `3/5` at its right: side by side they would be
/// slivers. One rect per event is returned, the
/// cursor's ring goes round the one of its event.
fn all_day_band(
    scene: &mut Scene,
    events: &[&DayEvent],
    focus: usize,
    inner: Rect,
    events_x: i32,
    strings: &Strings,
) -> Vec<Rect> {
    let (_, cap) = components::cap_box(Face::Label);
    scene.push(Item::line(
        inner.x,
        on_baseline(Face::Label, ROWS_TOP + (BAND_H + cap) / 2),
        LABEL_COL_W,
        Align::Left,
        Face::Label,
        strings.band_all,
        false,
    ));
    let w = inner.right() - events_x;
    let (top, _) = components::cap_box(Face::Row);
    let one_box = events.len() > BAND_MAX;
    let n = if one_box { 1 } else { events.len().max(1) } as i32;
    let each = (w - BOX_GAP * (n - 1)) / n;
    let rect_at = |i: i32| Rect {
        x: events_x + i * (each + BOX_GAP),
        y: ROWS_TOP,
        w: each,
        h: BAND_H,
    };
    let shown: Vec<(usize, Rect)> = if one_box {
        vec![(focus.min(events.len() - 1), rect_at(0))]
    } else {
        (0..events.len()).map(|i| (i, rect_at(i as i32))).collect()
    };
    for &(event, rect) in &shown {
        scene.push(Item::Rect {
            x: rect.x,
            y: rect.y,
            w: rect.w,
            h: rect.h,
            paint: Paint::Paper,
            outline: true,
        });
        let count = one_box.then(|| fmt_ratio(event as u32 + 1, events.len() as u32));
        let count_w = count
            .as_ref()
            .map_or(0, |c| font::measure(Face::Label, c) + GAP);
        scene.push(Item::line(
            rect.x + TEXT_DX,
            rect.y + (BAND_H - cap) / 2 - top,
            rect.w - 2 * TEXT_DX - count_w,
            Align::Left,
            Face::Row,
            &events[event].title,
            false,
        ));
        if let Some(count) = count {
            right_text(
                scene,
                rect.right() - TEXT_DX,
                rect.y + (BAND_H + cap) / 2,
                Face::Label,
                &count,
            );
        }
    }
    if one_box {
        vec![shown[0].1; events.len()]
    } else {
        shown.into_iter().map(|(_, rect)| rect).collect()
    }
}

/// The cursor's 2 px ring around its box, kept inside the content box.
fn cursor_ring(rect: Rect, content: Rect) -> Item {
    let x = (rect.x - CURSOR_RING).max(content.x);
    let y = (rect.y - CURSOR_RING).max(content.y);
    let right = (rect.right() + CURSOR_RING).min(content.right());
    let bottom = (rect.y + rect.h + CURSOR_RING).min(content.y + content.h);
    Item::Invert {
        x,
        y,
        w: right - x,
        h: bottom - y,
    }
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::EventId;
    use nota_core::nav::Rail;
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

    fn timed(n: u32, title: &str, start: u16, end: u16) -> DayEvent {
        DayEvent {
            id: EventId::new(n).expect("id"),
            title: title.to_string(),
            all_day: false,
            start_min: start,
            end_min: end,
            point: false,
            began_before: false,
            ends_after: false,
        }
    }

    fn all_day(n: u32, title: &str) -> DayEvent {
        DayEvent {
            all_day: true,
            start_min: 0,
            end_min: 1440,
            ..timed(n, title, 0, 0)
        }
    }

    fn point(n: u32, title: &str, minute: u16) -> DayEvent {
        DayEvent {
            point: true,
            ..timed(n, title, minute, minute)
        }
    }

    fn view(events: Vec<DayEvent>, cursor: Option<usize>, hours: (u8, u8)) -> CalendarView {
        CalendarView {
            day: Some(CivilDate::new(2026, 10, 22).expect("date")),
            is_today: true,
            events,
            cursor,
            hours,
            now_min: Some(14 * 60 + 32),
            due: 2,
            still: false,
            alone: false,
            chord: None,
            chrome: chrome(Rail::Expanded),
        }
    }

    fn usual() -> CalendarView {
        view(
            vec![
                all_day(1, "Ana's birthday"),
                timed(2, "Sprint review", 10 * 60, 11 * 60),
                timed(3, "Lunch with Ana", 12 * 60 + 30, 13 * 60 + 30),
                timed(4, "Dentist", 15 * 60, 15 * 60 + 30),
                point(5, "Call Mum", 17 * 60),
            ],
            Some(3),
            (8, 18),
        )
    }

    /// No clock and no day stepped to: the header says `NO CLOCK`, the day is
    /// empty, no now-line and no `n DUE`.
    #[test]
    fn without_a_clock_the_day_has_no_name_but_no_clock_and_no_events() {
        let no_clock = CalendarView {
            day: None,
            is_today: false,
            now_min: None,
            due: 0,
            ..view(Vec::new(), None, (8, 18))
        };
        let scene = check(&no_clock);
        let words: Vec<String> = scene
            .texts()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(words.contains(&EN.no_clock.to_string()), "{words:?}");
        assert!(words.contains(&EN.calendar_empty.to_string()), "{words:?}");
        assert!(!words.iter().any(|w| w.contains("DUE")), "{words:?}");
    }

    /// Every title of the crowded day: eight events 20 minutes apart.
    fn crowded() -> CalendarView {
        let events = (0..8)
            .map(|i| {
                timed(
                    i + 1,
                    &format!("Meeting {i}"),
                    9 * 60 + 20 * i as u16,
                    9 * 60 + 20 * i as u16 + 15,
                )
            })
            .collect();
        view(events, Some(2), (8, 18))
    }

    fn check(view: &CalendarView) -> Scene {
        let scene = day(view, &EN);
        assert_valid(&scene);
        let labels = nav::labels(&Screen::Calendar, &state_of(view));
        let context = view
            .day
            .map_or_else(|| EN.no_clock.to_string(), day_context);
        let right = HeaderRight {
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

    fn state_of(view: &CalendarView) -> LabelState {
        LabelState {
            action: if view.cursor.is_some() {
                Action::Usual
            } else {
                Action::Nothing
            },
            still: view.still,
            alone: view.alone,
            ..LabelState::default()
        }
    }

    fn words(scene: &Scene) -> Vec<String> {
        scene
            .texts()
            .filter_map(|item| match item {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn triangles(scene: &Scene) -> usize {
        scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Triangle { .. }))
            .count()
    }

    /// The cursor's ring is the one inversion inside the content box.
    fn rings(scene: &Scene) -> Vec<(i32, i32, i32, i32)> {
        let content = shell::content_box(Rail::Expanded);
        scene
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Invert { x, y, w, h } if *x >= content.x => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn every_face_of_a_day_draws_inside_the_content_box_and_every_text_fits() {
        let widened = view(
            vec![
                timed(1, "Early flight", 6 * 60 + 15, 8 * 60 + 30),
                timed(2, "Dinner with the team", 19 * 60, 21 * 60 + 30),
            ],
            Some(1),
            (6, 22),
        );
        let faces = [usual(), crowded(), widened, view(Vec::new(), None, (8, 18))];
        for rail in [Rail::Expanded, Rail::Slim] {
            for mut shown in faces.clone() {
                shown.chrome.rail = rail;
                for cursor in 0..shown.events.len().max(1) {
                    shown.cursor = (!shown.events.is_empty()).then_some(cursor);
                    check(&shown);
                }
            }
        }
    }

    #[test]
    fn the_all_day_band_is_drawn_only_for_all_day_events_and_the_hours_move_down_for_it() {
        let with = check(&usual());
        assert!(words(&with).contains(&"ALL".to_string()));
        assert!(words(&with).contains(&"Ana's birthday".to_string()));
        let mut without = usual();
        without.events.remove(0);
        without.cursor = Some(2);
        let without = check(&without);
        assert!(!words(&without).contains(&"ALL".to_string()));
        let first_rule = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Rule {
                        y, dotted: true, ..
                    } => Some(*y),
                    _ => None,
                })
                .min()
                .expect("an hour rule")
        };
        assert!(
            first_rule(&with) > first_rule(&without),
            "room for the band"
        );
    }

    #[test]
    fn up_to_two_all_day_events_share_the_band_and_more_show_the_cursors_one_with_a_count() {
        let many = |count: u32, cursor: usize| {
            let mut events: Vec<DayEvent> = (1..=count)
                .map(|n| all_day(n, &format!("Holiday {n}")))
                .collect();
            events.push(timed(9, "Sprint review", 10 * 60, 11 * 60));
            check(&view(events, Some(cursor), (8, 18)))
        };
        let boxes = |scene: &Scene| {
            scene
                .items
                .iter()
                .filter(|i| matches!(i, Item::Rect { y, h, outline: true, .. } if *y == ROWS_TOP && *h == BAND_H))
                .count()
        };
        assert_eq!(boxes(&many(2, 1)), 2, "side by side");
        let three = many(3, 2);
        assert_eq!(boxes(&three), 1, "one box for three");
        let shown = words(&three);
        assert!(shown.contains(&"Holiday 3".to_string()) && shown.contains(&"3/3".to_string()));
        assert!(!shown.contains(&"Holiday 1".to_string()));
        // the cursor on the timed event: the band shows the first, and the ring is on the block
        let below = many(3, 3);
        assert!(words(&below).contains(&"Holiday 1".to_string()));
        assert!(words(&below).contains(&"1/3".to_string()));
        assert_eq!(rings(&below).len(), 1);
        assert!(
            rings(&below)[0].1 > ROWS_TOP + BAND_H,
            "the ring is below the band"
        );
        // a day full of all-day events is still one box
        assert_eq!(boxes(&many(40, 7)), 1);
    }

    #[test]
    fn a_point_event_is_a_line_with_its_title_on_a_chip_and_a_block_an_outline() {
        let scene = check(&usual());
        let outlines = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Rect { y, outline: true, .. } if *y >= ROWS_TOP))
            .count();
        // the all-day box and three timed blocks; the point event has none
        assert_eq!(outlines, 4);
        assert!(words(&scene).contains(&"Call Mum".to_string()));
        let solid = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Rule { dotted: false, thickness: 1, w, .. } if *w > 100))
            .count();
        assert_eq!(solid, 1, "the point's line");
    }

    #[test]
    fn the_now_line_needs_a_minute_inside_the_hours() {
        assert_eq!(triangles(&check(&usual())), 1);
        let mut late = usual();
        late.now_min = Some(20 * 60);
        assert_eq!(
            triangles(&check(&late)),
            0,
            "after 18:00 on an 08 to 18 day"
        );
        let mut other_day = usual();
        other_day.now_min = None;
        assert_eq!(triangles(&check(&other_day)), 0);
        let mut widened = view(vec![timed(1, "Dinner", 19 * 60, 21 * 60)], Some(0), (8, 22));
        widened.now_min = Some(20 * 60);
        assert_eq!(triangles(&check(&widened)), 1, "the widened hours cover it");
    }

    #[test]
    fn the_status_line_counts_the_tasks_due_that_day() {
        assert!(words(&check(&usual())).contains(&"2 DUE".to_string()));
        let mut none = usual();
        none.due = 0;
        assert!(!words(&check(&none)).iter().any(|w| w.ends_with("DUE")));
    }

    #[test]
    fn a_widened_day_shrinks_the_hour_pitch_to_fit_above_the_status_line() {
        let long = view(
            vec![timed(1, "Long day", 6 * 60, 22 * 60)],
            Some(0),
            (6, 22),
        );
        let scene = check(&long);
        let rules: Vec<i32> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Rule {
                    y, dotted: true, ..
                } => Some(*y),
                _ => None,
            })
            .collect();
        assert_eq!(rules.len(), 17, "06 to 22 is sixteen hours");
        assert!(rules.windows(2).all(|w| w[1] - w[0] < HOUR_H_MAX));
        assert!(*rules.last().expect("a rule") <= GRID_BOTTOM);
    }

    #[test]
    fn a_crowded_day_stacks_the_boxes_and_leaves_none_below_the_floor() {
        let scene = check(&crowded());
        let boxes: Vec<(i32, i32)> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Rect {
                    y,
                    h,
                    outline: true,
                    ..
                } if *y >= ROWS_TOP => Some((*y, *h)),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 8);
        assert!(boxes.windows(2).all(|w| w[1].0 >= w[0].0 + MIN_BOX_H));
        assert!(boxes.iter().all(|(y, h)| y + h <= STATUS_Y));
    }

    #[test]
    fn the_cursor_is_one_ring_on_its_block_or_its_all_day_box() {
        for cursor in 0..usual().events.len() {
            let mut shown = usual();
            shown.cursor = Some(cursor);
            assert_eq!(rings(&check(&shown)).len(), 1, "cursor {cursor}");
        }
        let mut none = usual();
        none.cursor = None;
        assert!(rings(&check(&none)).is_empty());
    }

    #[test]
    fn the_labels_follow_the_view() {
        let has = |scene: &Scene, word: &str| words(scene).iter().any(|w| w == word);
        let plain = check(&usual());
        assert!(has(&plain, "UP") && has(&plain, "DOWN") && has(&plain, "OPEN"));
        let mut empty = view(Vec::new(), None, (8, 18));
        let open_day = check(&empty);
        assert!(
            has(&open_day, "DOWN") && !has(&open_day, "OPEN"),
            "nothing to open"
        );
        empty.still = true;
        let still = check(&empty);
        assert!(has(&still, "BACK") && !has(&still, "DOWN") && !has(&still, "UP"));
        let mut alone = view(vec![timed(1, "Only", 9 * 60, 10 * 60)], Some(0), (8, 18));
        alone.alone = true;
        let alone = check(&alone);
        assert!(has(&alone, "OPEN") && !has(&alone, "DOWN") && !has(&alone, "UP"));
    }

    /// The view's chord word is drawn by the shell in the rail, under the
    /// B pairs, and only when the view carries one.
    #[test]
    fn the_chord_word_of_the_view_stands_in_the_rail() {
        assert!(!words(&check(&usual())).contains(&"WEEK".to_string()));
        for rail in [Rail::Expanded, Rail::Slim] {
            let mut shown = usual();
            shown.chrome.rail = rail;
            shown.chord = Some(nav::Label::Week);
            let scene = day(&shown, &EN);
            assert_valid(&scene);
            let sideways = scene
                .items
                .iter()
                .any(|i| matches!(i, Item::VText { text, .. } if text == "WEEK"));
            assert!(
                words(&scene).contains(&"WEEK".to_string()) || (rail == Rail::Slim && sideways)
            );
            let state = LabelState {
                chord: shown.chord,
                ..state_of(&shown)
            };
            let labels = nav::labels(&Screen::Calendar, &state);
            let right = HeaderRight {
                context: "Thu 22 Oct",
                icon: None,
                battery: shell::battery_step(&shown.chrome.battery),
                todo: false,
                glyph: shown.chrome.glyph,
                update: false,
            };
            let chrome = shell::frame(&labels, rail, &right, &EN);
            assert_shell_rule(&scene, &chrome, rail);
        }
    }

    #[test]
    fn the_header_names_the_day_and_an_empty_day_says_so() {
        assert!(words(&check(&usual())).contains(&"Thu 22 Oct".to_string()));
        let empty = check(&view(Vec::new(), None, (8, 18)));
        assert!(words(&empty).contains(&"No events".to_string()));
        assert_eq!(triangles(&empty), 0, "no grid on an empty day");
    }

    #[test]
    fn the_same_view_always_gives_the_same_scene() {
        assert_eq!(day(&usual(), &EN), day(&usual(), &EN));
    }
}
