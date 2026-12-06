// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The component vocabulary every screen shares: composite drawings built from the primitives of `scene`.
//!
//! Each function returns the items of one component with its top-left corner at (`x`, `y`);
//! the renderer knows only the primitives. Sizes are the reference pixels of the design, named
//! here as constants so the screens and the shell lay out against the same numbers.

use nota_core::params::{K_BAND_BARS, K_TOAST_H};
use nota_core::view::PlayState;

use crate::font::{self, Face};
use crate::scene::{Align, Dir, GestureGlyph, Item, Paint};
use crate::SCREEN;

/// Side of a checkbox.
pub const CHECKBOX: i32 = 9;

/// What a checkbox says: open, done, or pending (started, not finished).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Open,
    Done,
    Pending,
}

/// A 9 × 9 checkbox: outline = open, fill = done, outline + hatch = pending.
pub const fn checkbox(x: i32, y: i32, state: CheckState) -> Item {
    let paint = match state {
        CheckState::Open => Paint::Paper,
        CheckState::Done => Paint::Ink,
        CheckState::Pending => Paint::Hatch,
    };
    Item::Rect {
        x,
        y,
        w: CHECKBOX,
        h: CHECKBOX,
        paint,
        outline: true,
    }
}

/// Height of a pill; its radius is half of it.
pub const PILL_H: i32 = 11;
/// Space between the pill's edge and its text on each side.
pub const PILL_PAD: i32 = 5;

/// Width of a pill around `text` in LABEL.
pub fn pill_width(text: &str) -> i32 {
    font::measure(Face::Label, text) + 2 * PILL_PAD
}

/// A pill around `text` (LABEL, uppercase): filled = a primary count, outline = secondary.
pub fn pill(x: i32, y: i32, filled: bool, text: &str) -> Item {
    Item::Pill {
        x,
        y,
        w: pill_width(text),
        h: PILL_H,
        filled,
        text: text.to_string(),
    }
}

/// Segments of the progress bar.
pub const PROGRESS_SEGMENTS: u8 = 10;
/// Segments of the countdown (the toast's short variant).
pub const COUNTDOWN_SEGMENTS: u8 = 5;
/// Width of one segment of either bar.
pub const SEGMENT_W: i32 = 12;
/// Height of a progress segment.
pub const PROGRESS_H: i32 = 10;
/// Height of a countdown segment.
pub const COUNTDOWN_H: i32 = 8;
/// Gap between two segments.
pub const SEGMENT_GAP: i32 = 2;
/// Width of the 10-segment progress bar.
pub const PROGRESS_W: i32 = segments_width(PROGRESS_SEGMENTS);
/// Width of the 5-segment countdown.
pub const COUNTDOWN_W: i32 = segments_width(COUNTDOWN_SEGMENTS);

const fn segments_width(segments: u8) -> i32 {
    segments as i32 * (SEGMENT_W + SEGMENT_GAP) - SEGMENT_GAP
}

/// The segments `percent` fills of a bar of `segments`: a segment fills once its share is
/// complete, so 99 % shows nine of ten and only 100 % all (progress is discrete).
pub const fn segments_of(percent: u8, segments: u8) -> u8 {
    let percent = if percent > 100 { 100 } else { percent };
    (percent as u16 * segments as u16 / 100) as u8
}

/// Segment width of the memo detail's position bar: ten segments next to the play icon and the
/// elapsed time in the 139 px column.
pub const POSITION_SEGMENT_W: i32 = 7;
/// Height of the position bar.
pub const POSITION_H: i32 = 10;
/// Width of the position bar (88 px).
pub const POSITION_W: i32 =
    PROGRESS_SEGMENTS as i32 * (POSITION_SEGMENT_W + SEGMENT_GAP) - SEGMENT_GAP;

/// The 10-segment progress bar, `done` segments filled (12 × 10 each, 2 px gaps).
pub fn progress(x: i32, y: i32, done: u8) -> Vec<Item> {
    segments(x, y, PROGRESS_SEGMENTS, SEGMENT_W, PROGRESS_H, done)
}

/// The 5-segment countdown of a toast, `remaining` segments filled (12 × 8 each). Once it has
/// started (`remaining` under 5) the segment after the last filled
/// one is hatched, so none jumps from full to empty: full, hatched, empty. The hatch is drawn
/// like any paint, so inside the toast's inverted inside it reads as ink with paper lines on a
/// light screen and as paper with ink lines on an inverted one.
pub fn countdown(x: i32, y: i32, remaining: u8) -> Vec<Item> {
    let mut items = segments(x, y, COUNTDOWN_SEGMENTS, SEGMENT_W, COUNTDOWN_H, remaining);
    if (1..COUNTDOWN_SEGMENTS).contains(&remaining) {
        if let Some(Item::Rect { paint, .. }) = items.get_mut(usize::from(remaining)) {
            *paint = Paint::Hatch;
        }
    }
    items
}

/// The 10-segment playback position of the memo detail (7 × 10 each, 2 px gaps): the progress bar's
/// shape in the room a strip leaves. It goes from white to hatched to black like the
/// toast's countdown in reverse: the `done` segments played are solid,
/// the segment being played is hatched **only while a playback runs or is paused inside it**, the rest
/// are empty. A stopped bar is all empty at the start and all solid at the end.
pub fn position_bar(x: i32, y: i32, done: u8, play: PlayState) -> Vec<Item> {
    let mut items = segments(
        x,
        y,
        PROGRESS_SEGMENTS,
        POSITION_SEGMENT_W,
        POSITION_H,
        done,
    );
    if play != PlayState::Stopped && done < PROGRESS_SEGMENTS {
        if let Some(Item::Rect { paint, .. }) = items.get_mut(usize::from(done)) {
            *paint = Paint::Hatch;
        }
    }
    items
}

fn segments(x: i32, y: i32, count: u8, seg_w: i32, h: i32, filled: u8) -> Vec<Item> {
    let filled = filled.min(count);
    (0..count)
        .map(|i| Item::Rect {
            x: x + i32::from(i) * (seg_w + SEGMENT_GAP),
            y,
            w: seg_w,
            h,
            paint: if i < filled { Paint::Ink } else { Paint::Paper },
            outline: true,
        })
        .collect()
}

/// Width of a project bar cell: ten cells next to `3 MEMOS  2 OPEN`
/// on the second line of a 30 px row.
pub const PROJECT_CELL_W: i32 = 4;
/// Height of a project bar cell.
pub const PROJECT_CELL_H: i32 = 7;
/// Width of the project bar (49 px): ten cells with 1 px gaps.
pub const PROJECT_BAR_W: i32 = PROGRESS_SEGMENTS as i32 * (PROJECT_CELL_W + 1) - 1;

/// The 10-cell progress bar of a project row, `done` cells filled (4 × 7 each, 1 px gaps): the
/// progress bar's meaning in the stepper's shape.
pub fn project_bar(x: i32, y: i32, done: u8) -> Vec<Item> {
    let done = done.min(PROGRESS_SEGMENTS);
    (0..PROGRESS_SEGMENTS)
        .map(|i| Item::Rect {
            x: x + i32::from(i) * (PROJECT_CELL_W + 1),
            y,
            w: PROJECT_CELL_W,
            h: PROJECT_CELL_H,
            paint: if i < done { Paint::Ink } else { Paint::Paper },
            outline: true,
        })
        .collect()
}

/// Width of a toggle.
pub const TOGGLE_W: i32 = 18;
/// Height of a toggle.
pub const TOGGLE_H: i32 = 9;

/// An 18 × 9 outline with a 6 × 5 filled knob at the left (off) or the right (on).
pub fn toggle(x: i32, y: i32, on: bool) -> Vec<Item> {
    let knob_x = if on { x + 11 } else { x + 1 };
    vec![
        Item::Rect {
            x,
            y,
            w: TOGGLE_W,
            h: TOGGLE_H,
            paint: Paint::Paper,
            outline: true,
        },
        Item::Rect {
            x: knob_x,
            y: y + 2,
            w: 6,
            h: 5,
            paint: Paint::Ink,
            outline: false,
        },
    ]
}

/// Width of a stepper cell.
pub const STEPPER_CELL_W: i32 = 3;
/// Height of a stepper cell.
pub const STEPPER_CELL_H: i32 = 8;

/// Width of a stepper of `cells`.
pub const fn stepper_width(cells: u8) -> i32 {
    cells as i32 * (STEPPER_CELL_W + 1) - 1
}

/// `cells` cells of 3 × 8 with 1 px gaps, filled up to `value`.
pub fn stepper(x: i32, y: i32, value: u8, cells: u8) -> Vec<Item> {
    let value = value.min(cells);
    (0..cells)
        .map(|i| Item::Rect {
            x: x + i32::from(i) * (STEPPER_CELL_W + 1),
            y,
            w: STEPPER_CELL_W,
            h: STEPPER_CELL_H,
            paint: if i < value { Paint::Ink } else { Paint::Paper },
            outline: true,
        })
        .collect()
}

/// Width of a level-band bar.
pub const BAR_W: i32 = 6;
/// Gap between two bars.
pub const BAR_GAP: i32 = 2;
/// Tallest bar; a bar's height is `0..=BAR_MAX`.
pub const BAR_MAX: u8 = 56;
/// Width of the band: `K_BAND_BARS` bars.
pub const BAND_W: i32 = K_BAND_BARS as i32 * (BAR_W + BAR_GAP) - BAR_GAP;
/// Height of the band from the tallest bar's top to the baseline: bars and the 1 px baseline.
pub const BAND_H: i32 = BAR_MAX as i32 + 1;

/// The level band of a recording: up to `K_BAND_BARS` bars 6 px wide on a
/// 1 px baseline whose top edge is at `baseline`, the first bar at `x`; bar `i` is `bars[i]`
/// pixels tall (clamped to [`BAR_MAX`]). More than `K_BAND_BARS` values are ignored.
pub fn level_band(x: i32, baseline: i32, bars: &[u8]) -> Vec<Item> {
    let mut items = vec![Item::Rule {
        x,
        y: baseline,
        w: BAND_W,
        thickness: 1,
        dotted: false,
    }];
    for (i, &height) in bars.iter().take(K_BAND_BARS).enumerate() {
        let bar_x = x + i as i32 * (BAR_W + BAR_GAP);
        let h = i32::from(height.min(BAR_MAX));
        if h > 0 {
            items.push(Item::Rect {
                x: bar_x,
                y: baseline - h,
                w: BAR_W,
                h,
                paint: Paint::Ink,
                outline: false,
            });
        }
    }
    items
}

/// Left edge of the scroll track.
pub const SCROLL_X: i32 = 197;
/// Width of the dotted scroll track.
pub const SCROLL_TRACK_W: i32 = 2;
/// Width of the solid thumb, centred on the track.
pub const SCROLL_THUMB_W: i32 = 4;
/// Top of the scroll track.
pub const SCROLL_TOP: i32 = 24;
/// Height of the scroll track (to y 186).
pub const SCROLL_H: i32 = 162;
/// A thumb is never shorter than this.
pub const SCROLL_THUMB_MIN: i32 = 8;

/// The scroll indicator of a list: the dotted 2 px track at x 197 from y 24 to
/// 186 and a solid 4 px thumb whose length is `visible ÷ total` of the track, placed at
/// `first ÷ total`. Nothing when everything is visible.
pub fn scroll_indicator(first: usize, visible: usize, total: usize) -> Vec<Item> {
    scroll_indicator_in(SCROLL_TOP, SCROLL_H, first, visible, total)
}

/// The same indicator with its track at `top .. top + height`: the
/// workbench's summary has a track of the middle's height, so a scroll step changes the middle only.
pub fn scroll_indicator_in(
    top: i32,
    height: i32,
    first: usize,
    visible: usize,
    total: usize,
) -> Vec<Item> {
    if total == 0 || visible >= total {
        return Vec::new();
    }
    let track = i64::from(height);
    let (first, visible, total) = (first as i64, visible as i64, total as i64);
    let length = (track * visible / total).max(i64::from(SCROLL_THUMB_MIN));
    let thumb = ((track - length) * first.min(total - visible) / (total - visible)) as i32;
    vec![
        Item::VRule {
            x: SCROLL_X,
            y: top,
            h: height,
            thickness: SCROLL_TRACK_W,
            dotted: true,
        },
        Item::Rect {
            x: SCROLL_X - (SCROLL_THUMB_W - SCROLL_TRACK_W) / 2,
            y: top + thumb,
            w: SCROLL_THUMB_W,
            h: length as i32,
            paint: Paint::Ink,
            outline: false,
        },
    ]
}

/// The dialog box: x.
pub const DIALOG_X: i32 = 30;
/// The dialog box: y.
pub const DIALOG_Y: i32 = 50;
/// The dialog box: width.
pub const DIALOG_W: i32 = 150;
/// The dialog box: height.
pub const DIALOG_H: i32 = 100;
/// Offset of the dialog's hard shadow.
pub const DIALOG_SHADOW: i32 = 4;
/// Thickness of the dialog's border.
pub const DIALOG_BORDER: i32 = 2;
/// Padding inside the dialog's border.
pub const DIALOG_PAD: i32 = 8;

/// Least backdrop left of the dialog box and right of its shadow in [`dialog_rect`].
const DIALOG_MARGIN: i32 = 4;

/// The dialog box 150 × 100 at (30, 50) with its 2 px border and +4/+4 hard shadow, over a dot
/// backdrop that dims the box `(x, y, w, h)` (the content area, never the header or the rail).
/// The screen draws the title, the question and the buttons inside [`dialog_inner`].
pub fn dialog_box(backdrop: (i32, i32, i32, i32)) -> Vec<Item> {
    dialog_box_at((DIALOG_X, DIALOG_Y, DIALOG_W, DIALOG_H), backdrop)
}

/// The dialog box for `backdrop`: [`DIALOG_W`] wide where the backdrop has room for
/// it, its shadow and a margin on each side, narrower otherwise (139 px in the 151 px column of
/// the expanded rail), centred on the backdrop, at [`DIALOG_Y`]; so the box and its shadow never
/// cover the rail.
pub const fn dialog_rect(backdrop: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (bx, _, bw, _) = backdrop;
    let room = bw - 2 * DIALOG_MARGIN - DIALOG_SHADOW;
    let w = if room < DIALOG_W { room } else { DIALOG_W };
    (bx + (bw - w - DIALOG_SHADOW) / 2, DIALOG_Y, w, DIALOG_H)
}

/// The dialog box `rect` (as [`dialog_box`] draws it at its fixed place) over the backdrop.
pub fn dialog_box_at(rect: (i32, i32, i32, i32), backdrop: (i32, i32, i32, i32)) -> Vec<Item> {
    let (bx, by, bw, bh) = backdrop;
    let (dx, dy, dw, dh) = rect;
    vec![
        Item::Rect {
            x: bx,
            y: by,
            w: bw,
            h: bh,
            paint: Paint::Dots,
            outline: false,
        },
        Item::Rect {
            x: dx + DIALOG_SHADOW,
            y: dy + DIALOG_SHADOW,
            w: dw,
            h: dh,
            paint: Paint::Ink,
            outline: false,
        },
        Item::Rect {
            x: dx,
            y: dy,
            w: dw,
            h: dh,
            paint: Paint::Paper,
            outline: true,
        },
        Item::Rect {
            x: dx + 1,
            y: dy + 1,
            w: dw - 2,
            h: dh - 2,
            paint: Paint::Paper,
            outline: true,
        },
    ]
}

/// The box inside the dialog's border and padding, as (x, y, w, h).
pub const fn dialog_inner() -> (i32, i32, i32, i32) {
    dialog_inner_of((DIALOG_X, DIALOG_Y, DIALOG_W, DIALOG_H))
}

/// The box inside the border and padding of the dialog box `rect`.
pub const fn dialog_inner_of(rect: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = rect;
    let inset = DIALOG_BORDER + DIALOG_PAD;
    (x + inset, y + inset, w - 2 * inset, h - 2 * inset)
}

/// Height of the toast panel.
pub const TOAST_H: i32 = K_TOAST_H as i32;
/// Top of the toast panel.
pub const TOAST_Y: i32 = SCREEN - TOAST_H;
/// Thickness of each of the toast's two border rings.
pub const TOAST_RING: i32 = 2;

/// The toast panel 200 × `K_TOAST_H` at the bottom: 2 px paper inside 2 px ink, and the inside
/// inverted, so it separates from a light and from an inverted body. `content`
/// is drawn in ink on paper inside [`toast_inner`] and comes out as paper on ink.
pub fn toast_panel(content: Vec<Item>) -> Vec<Item> {
    let (ix, iy, iw, ih) = toast_inner();
    let mut items = vec![
        Item::Rect {
            x: 0,
            y: TOAST_Y,
            w: SCREEN,
            h: TOAST_H,
            paint: Paint::Ink,
            outline: false,
        },
        Item::Rect {
            x: TOAST_RING,
            y: TOAST_Y + TOAST_RING,
            w: SCREEN - 2 * TOAST_RING,
            h: TOAST_H - 2 * TOAST_RING,
            paint: Paint::Paper,
            outline: false,
        },
    ];
    items.extend(content);
    items.push(Item::Invert {
        x: ix,
        y: iy,
        w: iw,
        h: ih,
    });
    items
}

/// The inverted inside of the toast, as (x, y, w, h).
pub const fn toast_inner() -> (i32, i32, i32, i32) {
    let inset = 2 * TOAST_RING;
    (
        inset,
        TOAST_Y + inset,
        SCREEN - 2 * inset,
        TOAST_H - 2 * inset,
    )
}

/// Width of the now-line's triangle.
pub const NOW_TRIANGLE_W: i32 = 5;
/// Height of the now-line's triangle.
pub const NOW_TRIANGLE_H: i32 = 8;
/// Thickness of the now-line.
pub const NOW_RULE: i32 = 2;

/// The now-line of the calendar: a 2 px rule of `w` pixels whose top edge is at `y`, with a 5 × 8
/// triangle pointing right at its left end, centred on the rule.
pub fn now_line(x: i32, y: i32, w: i32) -> Vec<Item> {
    vec![
        Item::Triangle {
            x,
            y: y + NOW_RULE / 2 - NOW_TRIANGLE_H / 2,
            w: NOW_TRIANGLE_W,
            h: NOW_TRIANGLE_H,
            dir: Dir::Right,
            invert: false,
        },
        Item::Rule {
            x: x + NOW_TRIANGLE_W,
            y,
            w: (w - NOW_TRIANGLE_W).max(0),
            thickness: NOW_RULE,
            dotted: false,
        },
    ]
}

/// The paper chip under text on hatch extends this far past the text's ink box on each side.
pub const CHIP_PAD: i32 = 1;

/// Where the capitals of `face` sit in its line box: (top of the capitals below the line top,
/// capital height), measured on `H`, or on `0` for a face without letters (NUMBER).
pub fn cap_box(face: Face) -> (i32, i32) {
    let table = face.table();
    table
        .glyph('H')
        .or_else(|| table.glyph('0'))
        .map_or((0, table.line_height), |glyph| {
            (i32::from(glyph.bearing_y), i32::from(glyph.h))
        })
}

/// Width of the paper chip under `text` in `face`.
pub fn chip_width(face: Face, text: &str) -> i32 {
    font::measure(face, text) + 2 * CHIP_PAD
}

/// Height of the paper chip under a line of `face`.
pub fn chip_height(face: Face) -> i32 {
    cap_box(face).1 + 2 * CHIP_PAD
}

/// `text` in `face` on a paper chip (its capital box plus 1 px on each side), the chip's
/// top-left corner at (`x`, `y`): how text sits on hatch so it stays legible.
/// The chip hugs the capitals; descenders of a lower-case text hang below it.
pub fn paper_chip(x: i32, y: i32, face: Face, text: &str) -> Vec<Item> {
    let (top, cap) = cap_box(face);
    let w = chip_width(face, text);
    vec![
        Item::Rect {
            x,
            y,
            w,
            h: cap + 2 * CHIP_PAD,
            paint: Paint::Paper,
            outline: false,
        },
        Item::Text {
            x: x + CHIP_PAD,
            y: y + CHIP_PAD - top,
            w: w - 2 * CHIP_PAD,
            align: Align::Left,
            face,
            text: text.to_string(),
            invert: false,
        },
    ]
}

/// Width of the field-test build's chip around `text`.
pub fn field_chip_width(text: &str) -> i32 {
    chip_width(Face::Label, text)
}

/// The field-test build's mark: `text` in LABEL inside a box that inverts its ground, so it is
/// paper-coloured on the header's bar and on Standby's black screen, ink on paper where the
/// scene is not inverted. `x` is the box's left edge, `line_y` the text line's top.
pub fn field_chip(x: i32, line_y: i32, text: &str) -> Vec<Item> {
    let (top, cap) = cap_box(Face::Label);
    vec![
        Item::line(
            x + CHIP_PAD,
            line_y,
            font::measure(Face::Label, text),
            Align::Left,
            Face::Label,
            text,
            false,
        ),
        Item::Invert {
            x,
            y: line_y + top - CHIP_PAD,
            w: field_chip_width(text),
            h: cap + 2 * CHIP_PAD,
        },
    ]
}

/// Height of the `TODO` chip (fits the 18 px header with 2 px above and below).
pub const TODO_CHIP_H: i32 = 14;
/// Hatch visible around the paper chip on each side.
pub const TODO_CHIP_MARGIN: i32 = 3;

/// Width of the `TODO` chip around `text`.
pub fn todo_chip_width(text: &str) -> i32 {
    chip_width(Face::Label, text) + 2 * TODO_CHIP_MARGIN
}

/// The placeholder marker: a hatched chip with `text` (LABEL, the string table's
/// `TODO`) on a paper chip in its middle.
pub fn todo_chip(x: i32, y: i32, text: &str) -> Vec<Item> {
    let w = todo_chip_width(text);
    let chip_h = chip_height(Face::Label);
    let mut items = vec![Item::Rect {
        x,
        y,
        w,
        h: TODO_CHIP_H,
        paint: Paint::Hatch,
        outline: false,
    }];
    items.extend(paper_chip(
        x + TODO_CHIP_MARGIN,
        y + (TODO_CHIP_H - chip_h) / 2,
        Face::Label,
        text,
    ));
    items
}

/// Width and height of the slot a gesture glyph is centred in.
pub const GLYPH_SLOT: i32 = 8;

/// A gesture glyph centred in the 8 × 8 slot whose top-left corner is at (`slot_x`, `line_y`):
/// the glyphs are 3 to 8 px wide and 3 or 5 px tall.
pub const fn gesture_glyph(slot_x: i32, line_y: i32, kind: GestureGlyph, invert: bool) -> Item {
    let (w, h) = kind.size();
    Item::Glyph {
        x: slot_x + (GLYPH_SLOT - w) / 2,
        y: line_y + (GLYPH_SLOT - h) / 2,
        kind,
        invert,
    }
}

/// Width of the battery with its nub.
pub const BATTERY_W: i32 = 13;
/// Height of the battery.
pub const BATTERY_H: i32 = 7;
/// The fullest step; the fill has `BATTERY_STEPS + 1` steps, 0 = empty.
pub const BATTERY_STEPS: u8 = 5;
/// Width of the fill inside the 11 × 7 outline at each step: 1 px exact, distinct, full at 5.
const BATTERY_FILL: [i32; 6] = [0, 2, 4, 5, 7, 9];

/// The battery icon: an 11 × 7 outline, a 2 × 3 nub, and the fill of `step`
/// (0 = empty to [`BATTERY_STEPS`] = full; more is full).
pub fn battery(x: i32, y: i32, step: u8) -> Vec<Item> {
    let fill = BATTERY_FILL[usize::from(step.min(BATTERY_STEPS))];
    let mut items = vec![
        Item::Rect {
            x,
            y,
            w: 11,
            h: BATTERY_H,
            paint: Paint::Paper,
            outline: true,
        },
        Item::Rect {
            x: x + 11,
            y: y + 2,
            w: 2,
            h: 3,
            paint: Paint::Ink,
            outline: false,
        },
    ];
    if fill > 0 {
        items.push(Item::Rect {
            x: x + 1,
            y: y + 1,
            w: fill,
            h: BATTERY_H - 2,
            paint: Paint::Ink,
            outline: false,
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use nota_core::frame::Color;
    use nota_core::{Frame, Tone};

    use super::*;
    use crate::draw::Renderer;
    use crate::scene::{Scene, SceneRenderer};
    use crate::test_support::{assert_valid, bounds};

    fn paints(items: &[Item]) -> Vec<Paint> {
        items
            .iter()
            .filter_map(|i| match i {
                Item::Rect { paint, .. } => Some(*paint),
                _ => None,
            })
            .collect()
    }

    /// Black for what has played, hatched for the segment being played
    /// (only while a playback runs or is paused in it), white for the rest: it goes from white to
    /// hatched to black like the toast's countdown, and a stopped bar is all white or all black.
    #[test]
    fn the_position_bar_is_black_hatched_white() {
        let (ink, hatch, paper) = (Paint::Ink, Paint::Hatch, Paint::Paper);
        let expect = |done: usize, hatched: bool| {
            let mut bar = vec![ink; done];
            if hatched {
                bar.push(hatch);
            }
            bar.resize(10, paper);
            bar
        };
        for play in [PlayState::Playing, PlayState::Paused] {
            assert_eq!(
                paints(&position_bar(0, 0, 0, play)),
                expect(0, true),
                "{play:?} at the start"
            );
            assert_eq!(
                paints(&position_bar(0, 0, 3, play)),
                expect(3, true),
                "{play:?}"
            );
            assert_eq!(
                paints(&position_bar(0, 0, 9, play)),
                expect(9, true),
                "{play:?} in the last"
            );
            assert_eq!(
                paints(&position_bar(0, 0, 10, play)),
                expect(10, false),
                "{play:?} at the end"
            );
        }
        assert_eq!(
            paints(&position_bar(0, 0, 0, PlayState::Stopped)),
            expect(0, false),
            "stopped at the start"
        );
        assert_eq!(
            paints(&position_bar(0, 0, 10, PlayState::Stopped)),
            expect(10, false),
            "stopped at the end"
        );
        assert_eq!(
            paints(&position_bar(0, 0, 4, PlayState::Stopped)),
            expect(4, false)
        );
    }

    fn scene(items: Vec<Item>) -> Scene {
        let mut scene = Scene::new(Tone::Light);
        scene.extend(items);
        scene
    }

    fn render(items: Vec<Item>) -> Frame {
        Renderer::default()
            .render(&scene(items))
            .expect("no legacy item")
    }

    /// Every item lies on the screen and inside the box `(x, y, w, h)`.
    fn assert_inside(items: &[Item], area: (i32, i32, i32, i32)) {
        assert_valid(&scene(items.to_vec()));
        let (ax, ay, aw, ah) = area;
        for item in items {
            let (x, y, w, h) = bounds(item);
            assert!(
                x >= ax && y >= ay && x + w <= ax + aw && y + h <= ay + ah,
                "{item:?} leaves {area:?}"
            );
        }
    }

    fn ink_in(frame: &Frame, x: i32, y: i32, w: i32, h: i32) -> usize {
        (y..y + h)
            .flat_map(|py| (x..x + w).map(move |px| (px, py)))
            .filter(|&(px, py)| frame.get(px as usize, py as usize) == Color::Black)
            .count()
    }

    #[test]
    fn the_checkbox_states_are_outline_fill_and_hatch() {
        for (state, paint) in [
            (CheckState::Open, Paint::Paper),
            (CheckState::Done, Paint::Ink),
            (CheckState::Pending, Paint::Hatch),
        ] {
            let item = checkbox(55, 30, state);
            assert_inside(std::slice::from_ref(&item), (55, 30, CHECKBOX, CHECKBOX));
            assert!(matches!(item, Item::Rect { paint: p, outline: true, .. } if p == paint));
        }
        let open = ink_in(
            &render(vec![checkbox(55, 30, CheckState::Open)]),
            55,
            30,
            9,
            9,
        );
        let pending = ink_in(
            &render(vec![checkbox(55, 30, CheckState::Pending)]),
            55,
            30,
            9,
            9,
        );
        let done = ink_in(
            &render(vec![checkbox(55, 30, CheckState::Done)]),
            55,
            30,
            9,
            9,
        );
        assert_eq!(open, 32);
        assert!(open < pending && pending < done, "{open} {pending} {done}");
        assert_eq!(done, 81);
    }

    #[test]
    fn a_pill_is_as_wide_as_its_text_plus_the_padding() {
        let text = "2 TASKS";
        let item = pill(60, 100, true, text);
        let w = font::measure(Face::Label, text) + 10;
        assert_eq!(bounds(&item), (60, 100, w, PILL_H));
        assert_inside(&[item], (60, 100, w, PILL_H));
        assert_eq!(pill_width(text), w);
        assert!(matches!(
            pill(0, 0, false, text),
            Item::Pill { filled: false, .. }
        ));
    }

    #[test]
    fn progress_fills_the_segments_of_the_percentage() {
        assert_eq!(segments_of(0, PROGRESS_SEGMENTS), 0);
        assert_eq!(segments_of(50, PROGRESS_SEGMENTS), 5);
        assert_eq!(segments_of(100, PROGRESS_SEGMENTS), 10);
        assert_eq!(segments_of(99, PROGRESS_SEGMENTS), 9);
        assert_eq!(segments_of(200, PROGRESS_SEGMENTS), 10);
        assert_eq!(segments_of(50, COUNTDOWN_SEGMENTS), 2);
        for (percent, filled) in [(0, 0), (50, 5), (100, 10)] {
            let items = progress(55, 60, segments_of(percent, PROGRESS_SEGMENTS));
            assert_eq!(items.len(), 10);
            assert_inside(&items, (55, 60, PROGRESS_W, PROGRESS_H));
            let ink = items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Rect {
                            paint: Paint::Ink,
                            ..
                        }
                    )
                })
                .count();
            assert_eq!(ink, filled, "{percent} %");
        }
        assert_eq!(PROGRESS_W, 138);
        assert_eq!(bounds(&progress(55, 60, 3)[9]), (55 + 9 * 14, 60, 12, 10));
    }

    #[test]
    fn the_countdown_has_five_shorter_segments() {
        let items = countdown(120, 160, 3);
        assert_eq!(items.len(), 5);
        assert_inside(&items, (120, 160, COUNTDOWN_W, COUNTDOWN_H));
        assert_eq!(COUNTDOWN_W, 68);
        let filled: Vec<bool> = items
            .iter()
            .map(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Ink,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(filled, [true, true, true, false, false]);
        assert_eq!(countdown(0, 0, 9), countdown(0, 0, 5));
    }

    #[test]
    fn the_toggle_knob_moves_to_the_right_when_on() {
        let off = toggle(100, 40, false);
        let on = toggle(100, 40, true);
        assert_inside(&off, (100, 40, TOGGLE_W, TOGGLE_H));
        assert_inside(&on, (100, 40, TOGGLE_W, TOGGLE_H));
        assert_eq!(bounds(&off[1]), (101, 42, 6, 5));
        assert_eq!(bounds(&on[1]), (111, 42, 6, 5));
        let frame = render(on);
        assert_eq!(ink_in(&frame, 111, 42, 6, 5), 30);
        assert_eq!(ink_in(&frame, 101, 42, 6, 5), 0);
    }

    #[test]
    fn the_stepper_fills_cells_up_to_the_value() {
        let items = stepper(100, 40, 3, 5);
        assert_eq!(items.len(), 5);
        assert_inside(&items, (100, 40, stepper_width(5), STEPPER_CELL_H));
        assert_eq!(stepper_width(5), 19);
        let filled: Vec<bool> = items
            .iter()
            .map(|i| {
                matches!(
                    i,
                    Item::Rect {
                        paint: Paint::Ink,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(filled, [true, true, true, false, false]);
        assert_eq!(stepper(0, 0, 7, 5), stepper(0, 0, 5, 5));
        assert!(stepper(0, 0, 0, 0).is_empty());
    }

    #[test]
    fn the_band_draws_bars_on_the_baseline() {
        let heights: Vec<u8> = (0..K_BAND_BARS as u8).map(|i| i * 2).collect();
        let items = level_band(55, 150, &heights);
        assert_inside(&items, (55, 150 - i32::from(BAR_MAX), BAND_W, BAND_H));
        assert_eq!(BAND_W, 134);
        assert!(matches!(
            items[0],
            Item::Rule {
                x: 55,
                y: 150,
                w: BAND_W,
                ..
            }
        ));
        let bars: Vec<_> = items
            .iter()
            .filter_map(|i| match i {
                Item::Rect { x, y, w, h, .. } if *w == BAR_W => Some((*x, *y, *h)),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), K_BAND_BARS - 1, "a 0 px bar draws nothing");
        for (i, &(x, y, h)) in bars.iter().enumerate() {
            let bar = i + 1;
            assert_eq!(x, 55 + bar as i32 * 8);
            assert_eq!(h, bar as i32 * 2);
            assert_eq!(y + h, 150, "every bar ends on the baseline");
        }
        assert_eq!(
            items.len(),
            1 + bars.len(),
            "the baseline and the bars, no ticks"
        );
    }

    #[test]
    fn the_band_clamps_heights_and_ignores_extra_bars() {
        let items = level_band(55, 150, &[u8::MAX; 40]);
        let top = 150 - i32::from(BAR_MAX);
        assert_inside(&items, (55, top, BAND_W, BAND_H));
        let bars = items
            .iter()
            .filter(|i| matches!(i, Item::Rect { w, .. } if *w == BAR_W))
            .count();
        assert_eq!(bars, K_BAND_BARS);
        assert!(items.iter().all(|i| bounds(i).1 >= top));
        assert_eq!(level_band(55, 150, &[]).len(), 1);
    }

    #[test]
    fn the_scroll_indicator_sizes_and_places_the_thumb() {
        assert!(scroll_indicator(0, 5, 5).is_empty());
        assert!(scroll_indicator(0, 5, 0).is_empty());
        let top = scroll_indicator(0, 5, 10);
        assert_inside(&top, (SCROLL_X - 1, SCROLL_TOP, 4, SCROLL_H));
        assert!(matches!(
            top[0],
            Item::VRule {
                x: SCROLL_X,
                thickness: 2,
                dotted: true,
                ..
            }
        ));
        assert_eq!(bounds(&top[1]), (196, SCROLL_TOP, 4, SCROLL_H / 2));
        let bottom = scroll_indicator(5, 5, 10);
        assert_eq!(bounds(&bottom[1]).1 + SCROLL_H / 2, SCROLL_TOP + SCROLL_H);
        let long = scroll_indicator(500, 5, 1000);
        assert_eq!(bounds(&long[1]).3, SCROLL_THUMB_MIN);
        assert_inside(&long, (SCROLL_X - 1, SCROLL_TOP, 4, SCROLL_H));
        let past = scroll_indicator(99, 5, 10);
        assert_eq!(bounds(&past[1]), bounds(&bottom[1]));
    }

    #[test]
    fn a_track_in_a_box_keeps_the_thumb_inside_it_from_the_first_step_to_the_last() {
        let (top, height) = (92, 80);
        assert!(scroll_indicator_in(top, height, 0, 5, 5).is_empty());
        assert_eq!(
            scroll_indicator_in(SCROLL_TOP, SCROLL_H, 3, 5, 12),
            scroll_indicator(3, 5, 12),
            "the lists' own track is the call with its box"
        );
        let first = scroll_indicator_in(top, height, 0, 5, 12);
        assert_inside(&first, (SCROLL_X - 1, top, 4, height));
        assert_eq!(bounds(&first[1]), (196, top, 4, height * 5 / 12));
        let last = scroll_indicator_in(top, height, 7, 5, 12);
        let (_, y, _, h) = bounds(&last[1]);
        assert_eq!(y + h, top + height, "the last step ends at the track's end");
        assert_inside(&last, (SCROLL_X - 1, top, 4, height));
    }

    #[test]
    fn the_dialog_dims_the_backdrop_and_casts_a_hard_shadow() {
        let backdrop = (49, 18, 151, 182);
        let items = dialog_box(backdrop);
        assert_valid(&scene(items.clone()));
        assert!(matches!(
            items[0],
            Item::Rect {
                x: 49,
                y: 18,
                w: 151,
                h: 182,
                paint: Paint::Dots,
                ..
            }
        ));
        assert_eq!(bounds(&items[1]), (34, 54, DIALOG_W, DIALOG_H));
        assert_eq!(bounds(&items[2]), (DIALOG_X, DIALOG_Y, DIALOG_W, DIALOG_H));
        let frame = render(items);
        assert_eq!(ink_in(&frame, 30, 50, 2, 100), 200, "a 2 px left border");
        assert_eq!(ink_in(&frame, 32, 52, 146, 96), 0, "paper inside");
        assert_eq!(
            ink_in(&frame, 180, 54, 4, 100),
            400,
            "the shadow at the right"
        );
        assert_eq!(ink_in(&frame, 34, 150, 150, 4), 600, "the shadow below");
        assert!(ink_in(&frame, 60, 160, 40, 40) > 0, "dots below the box");
        assert_eq!(dialog_inner(), (40, 60, 130, 80));
    }

    #[test]
    fn the_fitted_dialog_box_and_its_shadow_stay_on_the_backdrop() {
        let expanded = (49, 18, 151, 182);
        assert_eq!(dialog_rect(expanded), (53, DIALOG_Y, 139, DIALOG_H));
        let collapsed = (17, 18, 183, 182);
        assert_eq!(dialog_rect(collapsed), (31, DIALOG_Y, DIALOG_W, DIALOG_H));
        for backdrop in [expanded, collapsed, (0, 18, 200, 182)] {
            let rect = dialog_rect(backdrop);
            let items = dialog_box_at(rect, backdrop);
            assert_inside(&items, backdrop);
            let (x, _, w, _) = rect;
            assert!(x - backdrop.0 >= DIALOG_MARGIN, "{backdrop:?}");
            let right = backdrop.0 + backdrop.2 - (x + w + DIALOG_SHADOW);
            assert!(right >= DIALOG_MARGIN, "{backdrop:?}");
            let (ix, iy, iw, ih) = dialog_inner_of(rect);
            assert_eq!((ix - x, iy - rect.1), (10, 10));
            assert_eq!((iw, ih), (w - 20, 80));
        }
        let fixed = (DIALOG_X, DIALOG_Y, DIALOG_W, DIALOG_H);
        assert_eq!(dialog_box(expanded), dialog_box_at(fixed, expanded));
    }

    #[test]
    fn the_toast_has_two_rings_and_an_inverted_inside() {
        let (ix, iy, iw, ih) = toast_inner();
        let content = Item::line(ix, iy, iw, Align::Left, Face::Title, "Saved", false);
        let items = toast_panel(vec![content]);
        assert_valid(&scene(items.clone()));
        assert!(
            matches!(items.last(), Some(Item::Invert { x, y, w, h }) if (*x, *y, *w, *h) == (ix, iy, iw, ih))
        );
        let frame = render(items);
        assert_eq!(
            ink_in(&frame, 0, TOAST_Y, 200, 2),
            400,
            "the outer ink ring"
        );
        assert_eq!(ink_in(&frame, 2, TOAST_Y + 2, 196, 2), 0, "the paper ring");
        assert_eq!(
            ink_in(&frame, ix, iy + ih - 4, iw, 4),
            iw as usize * 4,
            "the inside is ink where no text is"
        );
        assert!(
            ink_in(&frame, ix, iy, iw, ih) < iw as usize * ih as usize,
            "paper text"
        );
        assert_eq!((TOAST_Y, TOAST_H), (142, 58));
    }

    #[test]
    fn the_now_line_points_right_from_the_left_end() {
        let items = now_line(70, 100, 120);
        assert_inside(&items, (70, 97, 120, 8));
        assert!(matches!(
            items[0],
            Item::Triangle {
                dir: Dir::Right,
                w: 5,
                h: 8,
                ..
            }
        ));
        assert_eq!(bounds(&items[1]), (75, 100, 115, 2));
        assert_eq!(bounds(&now_line(70, 100, 3)[1]).2, 0);
    }

    #[test]
    fn text_on_hatch_sits_on_a_paper_chip() {
        let text = "TODO";
        let items = todo_chip(150, 2, text);
        assert_inside(&items, (150, 2, todo_chip_width(text), TODO_CHIP_H));
        assert!(matches!(
            items[0],
            Item::Rect {
                paint: Paint::Hatch,
                ..
            }
        ));
        let (chip, line) = (&items[1], &items[2]);
        let (cx, cy, cw, ch) = bounds(chip);
        assert!(matches!(
            chip,
            Item::Rect {
                paint: Paint::Paper,
                ..
            }
        ));
        let Item::Text { x, y, w, face, .. } = line else {
            unreachable!("the text is last");
        };
        let (top, cap) = cap_box(*face);
        assert_eq!(
            (cx + 1, cy + 1),
            (*x, *y + top),
            "1 px of paper around the capitals"
        );
        assert_eq!((cw, ch), (*w + 2, cap + 2));
        let frame = render(items);
        assert_eq!(ink_in(&frame, cx, cy, cw, 1), 0, "paper above the text");
        assert_eq!(ink_in(&frame, cx, cy, 1, ch), 0, "paper left of the text");
        assert!(
            ink_in(&frame, 150, 2, 3, TODO_CHIP_H) > 0,
            "hatch left of the chip"
        );
        assert!(ink_in(&frame, cx, cy, cw, ch) > 0, "the text itself");
    }

    #[test]
    fn the_cap_box_of_a_face_without_letters_is_measured_on_a_digit() {
        let zero = Face::Number.table().glyph('0').expect("digit");
        assert_eq!(
            cap_box(Face::Number),
            (i32::from(zero.bearing_y), i32::from(zero.h))
        );
        assert_ne!(cap_box(Face::Number).1, Face::Number.metrics().line_height);
        let h = Face::Label.table().glyph('H').expect("letter");
        assert_eq!(
            cap_box(Face::Label),
            (i32::from(h.bearing_y), i32::from(h.h))
        );
    }

    #[test]
    fn a_paper_chip_hugs_the_capitals_of_any_face() {
        for face in [Face::Label, Face::Row, Face::Title] {
            let items = paper_chip(60, 40, face, "Review");
            assert_valid(&scene(items.clone()));
            assert_eq!(
                bounds(&items[0]),
                (60, 40, chip_width(face, "Review"), chip_height(face))
            );
        }
    }

    #[test]
    fn gesture_glyphs_are_centred_in_their_slot() {
        let at = |kind| {
            let item = gesture_glyph(16, 5, kind, true);
            let (x, y, w, h) = bounds(&item);
            assert!(x >= 16 && x + w <= 24 && y >= 5 && y + h <= 13, "{item:?}");
            (x, y)
        };
        assert_eq!(at(GestureGlyph::Short), (18, 7));
        assert_eq!(at(GestureGlyph::Long), (16, 7));
        assert_eq!(at(GestureGlyph::Pointer), (16, 6));
    }

    #[test]
    fn the_battery_has_six_distinct_steps_and_is_full_at_five() {
        let mut fills = Vec::new();
        for step in 0..=BATTERY_STEPS {
            let items = battery(180, 5, step);
            assert_inside(&items, (180, 5, BATTERY_W, BATTERY_H));
            let frame = render(items);
            assert_eq!(ink_in(&frame, 191, 7, 2, 3), 6, "the nub");
            assert_eq!(ink_in(&frame, 180, 5, 11, 1), 11, "the outline's top");
            fills.push(ink_in(&frame, 181, 6, 9, 5));
        }
        assert_eq!(fills[0], 0);
        assert_eq!(fills[5], 45);
        assert!(fills.windows(2).all(|w| w[0] < w[1]), "{fills:?}");
        assert_eq!(battery(0, 0, 9), battery(0, 0, BATTERY_STEPS));
    }
}
