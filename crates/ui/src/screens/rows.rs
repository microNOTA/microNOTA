// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary the list and detail screens share: text placed by its baseline, the 18 px rows with
//! a dotted rule or the inverted cursor band, the strike through a done title, the bottom row of
//! a detail (`DELETE`, `MEMO`) and the due label of a task in capitals.
//!
//! **A new screen** is a function `fn name(view: &NameView, strings: &Strings) -> Scene` in its own
//! file of `screens`, built from these parts and the shell: it starts with `shell::frame`, places
//! its texts with [`left_text`] and [`right_text`], ends each row with [`rule`] (or [`band`] for
//! the cursor's row) and has no string literal (the words come from `Strings`, `lib.rs` tests it).

use nota_core::format::{fmt_day, fmt_minutes, weekday_name};
use nota_core::nav::Rail;
use nota_core::time::LocalTime;
use nota_core::view::DueLabel;

use crate::components;
use crate::font::{self, Face};
use crate::scene::{Align, Item, Scene};
use crate::shell::{self, Rect};
use crate::strings::Strings;

/// The height of one list row of a panel, a question's candidates and the Calendar's band; the
/// dotted rule of a row is its last pixel row ([`RULE_DY`]).
pub const ROW_18: i32 = 18;
pub const RULE_DY: i32 = ROW_18 - 1;
/// Between a title and the words right of it.
pub const GAP: i32 = 6;
/// Between two 7 px marks, and between the marks and the due label.
pub const MARK_GAP: i32 = 3;
/// The 7 px marks (`Icon::TASK_MARKS_7`).
pub const MARK: i32 = 7;
/// The rule above the bottom row (`DELETE`, `MEMO`), as the memo detail draws it.
pub const BOTTOM_RULE_Y: i32 = shell::STATUS_Y - 3;

/// The line top that puts the capitals of `face` centred in `h` pixels from `y`.
pub fn centred(face: Face, y: i32, h: i32) -> i32 {
    let (top, cap) = components::cap_box(face);
    y + (h - cap) / 2 - top
}

/// The line top that puts the capitals of `face` on the baseline `baseline`.
pub fn on_baseline(face: Face, baseline: i32) -> i32 {
    let (top, cap) = components::cap_box(face);
    baseline - cap - top
}

/// The baseline of a row of `h` from `y`: the ROW capitals centred in it.
pub fn row_baseline(y: i32, h: i32) -> i32 {
    let (_, cap) = components::cap_box(Face::Row);
    y + (h - cap) / 2 + cap
}

/// A text of `face` right-aligned to `right` on `baseline`; returns its left edge.
pub fn right_text(scene: &mut Scene, right: i32, baseline: i32, face: Face, text: &str) -> i32 {
    let w = font::measure(face, text);
    scene.push(Item::line(
        right - w,
        on_baseline(face, baseline),
        w,
        Align::Right,
        face,
        text,
        false,
    ));
    right - w
}

/// A left-aligned text of `face` in `x..right` on `baseline`, cut with an ellipsis.
pub fn left_text(scene: &mut Scene, x: i32, right: i32, baseline: i32, face: Face, text: &str) {
    scene.push(Item::line(
        x,
        on_baseline(face, baseline),
        (right - x).max(0),
        Align::Left,
        face,
        text,
        false,
    ));
}

/// A left-aligned title of `face` in `x..right` on `baseline`, cut at a word with an ellipsis.
pub fn left_title(scene: &mut Scene, x: i32, right: i32, baseline: i32, text: &str) {
    let face = Face::Row;
    scene.push(Item::line_words(
        x,
        on_baseline(face, baseline),
        (right - x).max(0),
        Align::Left,
        face,
        text,
    ));
}

/// A row's title in `x..right` on `baseline`, struck through when `struck`. The cursor's row, when
/// the title does not fit, becomes the scene's [`Item::Marquee`], whose strike
/// the renderer draws through what is shown; every other title is cut with an ellipsis.
pub fn title_text(
    scene: &mut Scene,
    (x, right): (i32, i32),
    baseline: i32,
    text: &str,
    (cursor, struck): (bool, bool),
) {
    let face = Face::Row;
    let w = (right - x).max(0);
    let item = Item::title(x, on_baseline(face, baseline), w, face, text, cursor);
    let (_, cap) = components::cap_box(face);
    match item {
        Item::Marquee {
            x,
            y,
            w,
            face,
            text,
            offset,
            ..
        } => scene.push(Item::Marquee {
            x,
            y,
            w,
            face,
            text,
            offset,
            strike: struck.then_some(baseline - cap / 2),
        }),
        item => {
            scene.push(item);
            if struck {
                strike(scene, x, baseline, &font::fit_words(face, text, w), face);
            }
        }
    }
}

/// The strike through a done row's title: through the middle of the capitals, as long as the
/// text shown.
pub fn strike(scene: &mut Scene, x: i32, baseline: i32, text: &str, face: Face) {
    let (_, cap) = components::cap_box(face);
    scene.push(Item::Rule {
        x,
        y: baseline - cap / 2,
        w: font::measure(face, text),
        thickness: 1,
        dotted: false,
    });
}

/// The dotted rule under a row.
pub fn rule(scene: &mut Scene, content: Rect, y: i32) {
    scene.push(Item::Rule {
        x: content.x,
        y,
        w: content.w,
        thickness: 1,
        dotted: true,
    });
}

/// The cursor band over the content box from `y`, `h` tall.
pub fn band(content: Rect, y: i32, h: i32) -> Item {
    Item::Invert {
        x: content.x,
        y,
        w: content.w,
        h,
    }
}

/// The bottom row of a detail (`DELETE`, `MEMO`): a dotted rule and the word in the status
/// line's place, inverted to the bottom edge when the cursor is on it.
pub fn bottom_row(scene: &mut Scene, rail: Rail, text: &str, cursor: bool) {
    let inner = shell::content_inner(rail);
    scene.push(Item::Rule {
        x: inner.x,
        y: BOTTOM_RULE_Y,
        w: inner.w,
        thickness: 1,
        dotted: true,
    });
    scene.push(shell::status_line(rail, text));
    if cursor {
        let content = shell::content_box(rail);
        scene.push(band(
            content,
            BOTTOM_RULE_Y + 1,
            crate::SCREEN - BOTTOM_RULE_Y - 1,
        ));
    }
}

/// A BODY paragraph wrapped to at most `max_lines` from `y`; returns the y below it.
pub fn paragraph(scene: &mut Scene, inner: Rect, y: i32, text: &str, max_lines: usize) -> i32 {
    let line_h = Face::Body.metrics().line_height;
    let lines = font::wrap(Face::Body, text, inner.w, max_lines);
    for (i, line) in lines.iter().enumerate() {
        scene.push(Item::line(
            inner.x,
            y + line_h * i as i32,
            inner.w,
            Align::Left,
            Face::Body,
            line,
            false,
        ));
    }
    y + line_h * lines.len() as i32
}

/// The due label of a task in capitals: a time for today, a weekday within the
/// week, else a date; empty for a task with no date.
pub fn due_caps(due: DueLabel, strings: &Strings) -> String {
    match due {
        DueLabel::None => String::new(),
        DueLabel::Today => strings.due_today.to_string(),
        DueLabel::Time(minute) => fmt_minutes(minute),
        DueLabel::Weekday(day) => weekday_name(day).to_uppercase(),
        DueLabel::Date(date) => LocalTime::new(date.year(), date.month(), date.day(), 0, 0, 0)
            .map_or_else(String::new, |at| fmt_day(&at).to_uppercase()),
    }
}

#[cfg(test)]
mod tests {
    use nota_core::date::CivilDate;
    use nota_core::time::Weekday;

    use super::*;
    use crate::strings::EN;

    #[test]
    fn the_due_label_is_a_time_a_weekday_or_a_date_in_capitals() {
        let date = CivilDate::new(2026, 10, 29).expect("date");
        let cases = [
            (DueLabel::None, ""),
            (DueLabel::Today, "TODAY"),
            (DueLabel::Time(14 * 60 + 5), "14:05"),
            (DueLabel::Weekday(Weekday::Fri), "FRI"),
            (DueLabel::Date(date), "29 OCT"),
        ];
        for (due, text) in cases {
            assert_eq!(due_caps(due, &EN), text);
        }
    }

    #[test]
    fn capitals_centred_in_a_row_sit_on_the_baseline_of_that_row() {
        for (y, h) in [(0, 18), (30, 22), (100, 17)] {
            let base = row_baseline(y, h);
            let (top, cap) = components::cap_box(Face::Row);
            assert_eq!(on_baseline(Face::Row, base) + top + cap, base);
            assert!(base - cap >= y && base <= y + h, "{y} {h}");
            let line = centred(Face::Row, y, h);
            assert_eq!(line + top, y + (h - cap) / 2);
        }
    }

    #[test]
    fn a_right_text_ends_at_the_edge_and_a_strike_is_as_long_as_the_text() {
        let mut scene = Scene::new(nota_core::refresh::Tone::Light);
        let left = right_text(&mut scene, 100, 50, Face::Label, "FRI");
        assert_eq!(left, 100 - font::measure(Face::Label, "FRI"));
        strike(&mut scene, 10, 50, "Order", Face::Row);
        assert!(matches!(
            scene.items.last(),
            Some(Item::Rule { x: 10, w, dotted: false, .. }) if *w == font::measure(Face::Row, "Order")
        ));
    }

    #[test]
    fn the_bottom_row_keeps_the_cursor_band_to_the_bottom_edge() {
        let mut scene = Scene::new(nota_core::refresh::Tone::Light);
        bottom_row(&mut scene, Rail::Expanded, "DELETE", true);
        assert!(scene.items.iter().any(|i| matches!(
            i,
            Item::Invert { y, h, .. } if *y + *h == crate::SCREEN
        )));
        let mut plain = Scene::new(nota_core::refresh::Tone::Light);
        bottom_row(&mut plain, Rail::Expanded, "DELETE", false);
        assert!(!plain.items.iter().any(|i| matches!(i, Item::Invert { .. })));
    }
}
