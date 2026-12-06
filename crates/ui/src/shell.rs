// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shell every screen but Standby sits in: the header bar with
//! the A labels and the context, the rail with the mark and the B labels, the divider, and the
//! content box a screen draws into. A screen never draws into the header or the rail
//! (`test_support::assert_shell_rule`).
//!
//! The header is drawn in ink on paper and inverted as a region at the end, so the icons and
//! the `TODO` chip have no inverted variants; the theme is applied by the renderer.

use nota_core::format::fmt_count_capped;
use nota_core::nav::{Labels, Rail, Slot};
use nota_core::params::{
    K_HEADER_H, K_RAIL_W, K_RAIL_W_SLIM, K_ROWS_TOP, K_STATUS_Y, P_TX_COUNT_MAX,
};
use nota_core::transcribe::session::{Glyph, GlyphState};
use nota_core::web::WebIcon;
use nota_core::BatteryReading;

use crate::components::{self, BATTERY_H, BATTERY_W, GLYPH_SLOT, TODO_CHIP_H};
use crate::font::{self, Face};
use crate::icons::Icon;
use crate::scene::{Align, GestureGlyph, Item, Paint, Scene};
use crate::strings::Strings;
use crate::SCREEN;

/// Height of the header bar.
pub const HEADER_H: i32 = K_HEADER_H as i32;
/// Width of the expanded rail; the divider stands at this x.
pub const RAIL_W: i32 = K_RAIL_W as i32;
/// Width of the slim rail (`P_RAIL_SLIM`).
pub const RAIL_W_SLIM: i32 = K_RAIL_W_SLIM as i32;
/// Padding inside the content box.
pub const CONTENT_PAD: i32 = 6;
/// Where the list rows start.
pub const ROWS_TOP: i32 = K_ROWS_TOP as i32;
/// Top of the status line's LABEL line box.
pub const STATUS_Y: i32 = K_STATUS_Y as i32;

/// x of the triangle that starts the header's left group.
pub const HEADER_LEFT: i32 = 4;
/// Where the header's right group ends.
pub const HEADER_RIGHT: i32 = 194;
/// Gap after the triangle.
const POINTER_GAP: i32 = 5;
/// Gap between a glyph slot and its word.
const GLYPH_GAP: i32 = 2;
/// Gap between two label pairs.
const PAIR_GAP: i32 = 5;
/// Gap between the elements of the right group.
const GROUP_GAP: i32 = 4;
/// Gap between the transcription glyph and its count.
const COUNT_GAP: i32 = 2;
/// Least gap between the label pairs and the right group.
const GROUPS_GAP: i32 = 5;

/// The rail mark: x, y, w, h.
pub const MARK: Rect = Rect {
    x: 0,
    y: 40,
    w: 4,
    h: 22,
};
/// x of the glyph slots of the expanded rail.
const RAIL_GLYPH_X: i32 = 7;
/// x of the glyph slots of the slim rail, and of the column of its sideways words (whose
/// capitals then lie at x 10 to 14, centred on the glyphs).
const RAIL_GLYPH_X_SLIM: i32 = 8;
/// Gap between a glyph and its sideways word in the slim rail.
const SLIM_WORD_GAP: i32 = 3;
/// The longest sideways word (`MEMOS` is 31 px).
const SLIM_WORD_H: i32 = 31;
/// From one B pair of the slim rail to the next: y 40 and y 85.
const SLIM_PAIR_PITCH: i32 = 45;
/// Height of a rail line (the glyph slot) and the gap between two lines.
const RAIL_LINE: i32 = GLYPH_SLOT;
const RAIL_GAP: i32 = 3;
/// The dotted rule above the Calendar's chord entry, under the two B pairs of each rail.
const CHORD_RULE_Y: i32 = 64;
const CHORD_RULE_Y_SLIM: i32 = 131;
/// The side of the chord's two squares and the gap from the rule to the line of the entry.
const CHORD_SQUARE: i32 = 3;
const CHORD_LINE_DY: i32 = 4;

/// A box on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The box shrunk by `pad` on every side.
    pub const fn inset(self, pad: i32) -> Rect {
        Rect {
            x: self.x + pad,
            y: self.y + pad,
            w: self.w - 2 * pad,
            h: self.h - 2 * pad,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    /// Whether `other` lies inside this box.
    pub const fn contains(self, other: Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
}

/// What the header's right group shows, from the
/// right edge: the battery, an icon (web, hotspot, or another of the 10 px grid), the update mark, the
/// transcription glyph with its count, the `TODO` chip of a placeholder, then the context text.
/// The context is shortened first and dropped when the label pairs leave no room for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeaderRight<'a> {
    pub context: &'a str,
    pub icon: Option<Icon>,
    /// The battery fill step (`components::battery`).
    pub battery: Option<u8>,
    pub todo: bool,
    pub glyph: Glyph,
    /// A release is on offer: `Icon::Update` between the icon and the glyph; the glyph, the `TODO`
    /// chip and the context give way to it, the icon and the battery do not.
    pub update: bool,
}

/// The icon of a glyph state and the count shown next to it (only *waiting* and *working* have
/// one, and not a `0`: a session that has sent its last memo is still *working*); `None` for
/// *absent*.
fn glyph_parts(glyph: &Glyph) -> Option<(Icon, Option<String>)> {
    let count = || (glyph.count > 0).then(|| fmt_count_capped(glyph.count, P_TX_COUNT_MAX));
    match glyph.state {
        GlyphState::Absent => None,
        GlyphState::Waiting => Some((Icon::TxWaiting, count())),
        GlyphState::Working => Some((Icon::TxWorking, count())),
        GlyphState::Attention => Some((Icon::TxAttention, None)),
    }
}

/// The battery fill step of the header icon (`components::battery`, six fills 0 to 5) for a
/// reading, `None` without one: a fifth of the range per step, rounded to the nearest, so a
/// full cell shows every segment and the icon only empties below 10 %.
pub fn battery_step(reading: &BatteryReading) -> Option<u8> {
    reading
        .percent()
        .map(|percent| ((u16::from(percent) + 10) / 20) as u8)
}

/// The header icon of a web-mode state.
pub const fn web_icon(web: WebIcon) -> Icon {
    match web {
        WebIcon::Web => Icon::Wifi,
        WebIcon::Hotspot => Icon::Hotspot,
    }
}

/// Width of the rail.
pub const fn rail_width(rail: Rail) -> i32 {
    match rail {
        Rail::Expanded => RAIL_W,
        Rail::Slim => RAIL_W_SLIM,
        Rail::None => 0,
    }
}

/// The content column right of the divider, below the header (x 49 or 17, or the whole width).
pub const fn content_box(rail: Rail) -> Rect {
    let left = match rail {
        Rail::None => 0,
        _ => rail_width(rail) + 1,
    };
    Rect {
        x: left,
        y: HEADER_H,
        w: SCREEN - left,
        h: SCREEN - HEADER_H,
    }
}

/// The content box less its padding: the usable area (139 px wide at the expanded rail).
pub const fn content_inner(rail: Rail) -> Rect {
    content_box(rail).inset(CONTENT_PAD)
}

/// The optional status line at the bottom of the content: LABEL at y 188.
pub fn status_line(rail: Rail, text: &str) -> Item {
    let inner = content_inner(rail);
    Item::line(
        inner.x,
        STATUS_Y,
        inner.w,
        Align::Left,
        Face::Label,
        text,
        false,
    )
}

/// A word's block of the hint cut shorter than this at the screen's edge is left out.
const HINT_MIN_H: i32 = 4;

/// The block of dots in the shape of a word of `face` whose line box starts at `y`: its capitals'
/// box, `w` wide, cut at the screen's edge; `None` when less than [`HINT_MIN_H`] of it is left.
pub fn hint_block(face: Face, x: i32, y: i32, w: i32) -> Option<Item> {
    let (cap_top, cap) = components::cap_box(face);
    let top = y + cap_top;
    (top + HINT_MIN_H <= SCREEN).then_some(Item::Rect {
        x,
        y: top,
        w,
        h: cap.min(SCREEN - top),
        paint: Paint::Dots,
        outline: false,
    })
}

/// The hint of the next row under a long list: the texts of the last row
/// (their line tops in `last_top..last_top + pitch`, left edges inside `area`) as blocks of dots
/// `drop` lower, where the next row would stand. Never readable text and never the cursor's place.
pub fn next_row_hint(scene: &mut Scene, area: Rect, (last_top, pitch): (i32, i32), drop: i32) {
    let rows = last_top..last_top + pitch;
    let blocks: Vec<Item> = scene
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Text {
                x,
                y,
                w,
                align,
                face,
                text,
                ..
            } if rows.contains(y) && (area.x..area.right()).contains(x) => {
                let text_w = font::measure(*face, text).min(*w);
                hint_block(*face, align.left(*x, *w, text_w), y + drop, text_w)
            }
            Item::Marquee {
                x,
                y,
                w,
                face,
                text,
                ..
            } if rows.contains(y) => {
                hint_block(*face, *x, y + drop, font::measure(*face, text).min(*w))
            }
            _ => None,
        })
        .collect();
    scene.extend(blocks);
}

/// The top of a LABEL line box whose capitals are centred in `h` pixels from `y`.
/// The line top that centres a LABEL's capitals in the box from `y` of height `h`.
pub fn label_y_centred(y: i32, h: i32) -> i32 {
    let (top, cap) = components::cap_box(Face::Label);
    y + (h - cap) / 2 - top
}

/// The header bar, the rail and the divider.
pub fn frame(labels: &Labels, rail: Rail, right: &HeaderRight<'_>, strings: &Strings) -> Vec<Item> {
    frame_marked(labels, rail, right, strings, Default::default())
}

/// [`frame`] with the field-test build's `mark` in a box left of the context;
/// the pairs win over it, and it wins over the context. An empty `mark` draws none.
pub fn frame_marked(
    labels: &Labels,
    rail: Rail,
    right: &HeaderRight<'_>,
    strings: &Strings,
    mark: &str,
) -> Vec<Item> {
    let mut items = header(labels, right, strings, mark);
    items.extend(rail_items(labels, rail, strings));
    items
}

const fn glyph_of(slot: Slot) -> GestureGlyph {
    match slot {
        Slot::Short => GestureGlyph::Short,
        Slot::Long => GestureGlyph::Long,
    }
}

/// The header: triangle, the A pairs, the right group, then the inversion of the whole bar.
fn header(labels: &Labels, right: &HeaderRight<'_>, strings: &Strings, mark: &str) -> Vec<Item> {
    let slot_y = (HEADER_H - GLYPH_SLOT) / 2;
    let text_y = label_y_centred(0, HEADER_H);
    let mut items = vec![components::gesture_glyph(
        HEADER_LEFT,
        slot_y,
        GestureGlyph::Pointer,
        false,
    )];
    let mut x = HEADER_LEFT + GLYPH_SLOT + POINTER_GAP;
    for (slot, label) in labels.a_pairs() {
        let word = strings.label(label);
        let w = font::measure(Face::Label, word);
        items.push(components::gesture_glyph(x, slot_y, glyph_of(slot), false));
        x += GLYPH_SLOT + GLYPH_GAP;
        items.push(Item::line(
            x,
            text_y,
            w,
            Align::Left,
            Face::Label,
            word,
            false,
        ));
        x += w + PAIR_GAP;
    }
    let pairs_end = x - PAIR_GAP;
    items.extend(right_group(right, pairs_end + GROUPS_GAP, strings, mark));
    items.push(Item::Invert {
        x: 0,
        y: 0,
        w: SCREEN,
        h: HEADER_H,
    });
    items
}

/// The right group, laid out from [`HEADER_RIGHT`] leftwards and never left of `limit`: the
/// context is shortened first and dropped when nothing fits; an element that would cross the
/// limit is left out together with everything left of it (the `TODO` chip before the glyph, the
/// glyph before the icon, the icon before the battery). A context that would be a bare ellipsis is dropped. The label pairs
/// always win.
fn right_group(right: &HeaderRight<'_>, limit: i32, strings: &Strings, mark: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut cursor = Cursor {
        x: HEADER_RIGHT + GROUP_GAP,
        limit,
    };
    if let Some(step) = right.battery {
        let Some(x) = cursor.take(BATTERY_W) else {
            return items;
        };
        items.extend(components::battery(x, (HEADER_H - BATTERY_H) / 2, step));
    }
    if let Some(icon) = right.icon {
        let Some(x) = cursor.take(icon.size()) else {
            return items;
        };
        items.push(Item::icon(x, (HEADER_H - icon.size()) / 2, icon, false));
    }
    if right.update {
        let Some(x) = cursor.take(Icon::Update.size()) else {
            return items;
        };
        items.push(Item::icon(
            x,
            (HEADER_H - Icon::Update.size()) / 2,
            Icon::Update,
            false,
        ));
    }
    if let Some((icon, count)) = glyph_parts(&right.glyph) {
        let count_w = count
            .as_deref()
            .map_or(0, |c| COUNT_GAP + font::measure(Face::Label, c));
        let Some(x) = cursor.take(icon.size() + count_w) else {
            return items;
        };
        items.push(Item::icon(x, (HEADER_H - icon.size()) / 2, icon, false));
        if let Some(count) = count {
            let w = font::measure(Face::Label, &count);
            items.push(Item::line(
                x + icon.size() + COUNT_GAP,
                label_y_centred(0, HEADER_H),
                w,
                Align::Left,
                Face::Label,
                &count,
                false,
            ));
        }
    }
    if right.todo {
        let Some(x) = cursor.take(components::todo_chip_width(strings.todo)) else {
            return items;
        };
        items.extend(components::todo_chip(
            x,
            (HEADER_H - TODO_CHIP_H) / 2,
            strings.todo,
        ));
    }
    if !mark.is_empty() {
        let Some(x) = cursor.take(components::field_chip_width(mark)) else {
            return items;
        };
        items.extend(components::field_chip(
            x,
            label_y_centred(0, HEADER_H),
            mark,
        ));
    }
    let text = font::fit(Face::Label, right.context, cursor.room());
    if !text.is_empty() && text != font::ELLIPSIS.to_string() {
        let w = font::measure(Face::Label, &text);
        if let Some(x) = cursor.take(w) {
            items.push(Item::Text {
                x,
                y: label_y_centred(0, HEADER_H),
                w,
                align: Align::Left,
                face: Face::Label,
                text: text.into_owned(),
                invert: false,
            });
        }
    }
    items
}

/// Lays the right group out leftwards: `x` is the left edge of the last element placed (plus
/// one gap before the first).
struct Cursor {
    x: i32,
    limit: i32,
}

impl Cursor {
    /// The width left for one more element.
    fn room(&self) -> i32 {
        self.x - GROUP_GAP - self.limit
    }

    /// The left edge of an element `w` wide placed next, if it fits.
    fn take(&mut self, w: i32) -> Option<i32> {
        (w <= self.room()).then(|| {
            self.x -= GROUP_GAP + w;
            self.x
        })
    }
}

/// The rail: the mark, the B pairs and the divider. Expanded, each pair is a glyph and its word
/// in one line; slim, the word stands below its glyph turned sideways.
fn rail_items(labels: &Labels, rail: Rail, strings: &Strings) -> Vec<Item> {
    let width = rail_width(rail);
    if rail == Rail::None {
        return Vec::new();
    }
    let mut items = vec![
        Item::Rect {
            x: MARK.x,
            y: MARK.y,
            w: MARK.w,
            h: MARK.h,
            paint: Paint::Ink,
            outline: false,
        },
        Item::VRule {
            x: width,
            y: HEADER_H,
            h: SCREEN - HEADER_H,
            thickness: 1,
            dotted: false,
        },
    ];
    for (i, (slot, label)) in labels.b_pairs().enumerate() {
        let word = strings.label(label);
        if rail == Rail::Expanded {
            let line_y = MARK.y + i as i32 * (RAIL_LINE + RAIL_GAP);
            items.push(components::gesture_glyph(
                RAIL_GLYPH_X,
                line_y,
                glyph_of(slot),
                false,
            ));
            let x = RAIL_GLYPH_X + GLYPH_SLOT + GLYPH_GAP;
            // up to the divider: the advance of the last letter ends in paper, so `MEMOS` (31 px)
            // fits without touching it
            items.push(Item::line(
                x,
                label_y_centred(line_y, RAIL_LINE),
                width - x,
                Align::Left,
                Face::Label,
                word,
                false,
            ));
        } else {
            let line_y = MARK.y + i as i32 * SLIM_PAIR_PITCH;
            items.push(components::gesture_glyph(
                RAIL_GLYPH_X_SLIM,
                line_y,
                glyph_of(slot),
                false,
            ));
            items.push(Item::VText {
                x: RAIL_GLYPH_X_SLIM,
                y: line_y + RAIL_LINE + SLIM_WORD_GAP,
                h: SLIM_WORD_H,
                face: Face::Label,
                text: font::fit(Face::Label, word, SLIM_WORD_H).into_owned(),
            });
        }
    }
    if let Some(label) = labels.chord {
        items.extend(chord_entry(strings.label(label), rail));
    }
    items
}

/// The Calendar's chord entry under the B pairs (the one
/// exception): a dotted rule, two squares in the glyph slot (the two buttons) and the word of the
/// view the chord leads to, beside them on the expanded rail and turned 90° below them on the slim
/// one.
fn chord_entry(word: &str, rail: Rail) -> Vec<Item> {
    let (rule_y, slot_x) = match rail {
        Rail::Slim => (CHORD_RULE_Y_SLIM, RAIL_GLYPH_X_SLIM),
        _ => (CHORD_RULE_Y, RAIL_GLYPH_X),
    };
    let line_y = rule_y + CHORD_LINE_DY;
    let width = rail_width(rail);
    let square = |x| Item::Rect {
        x,
        y: line_y + 2,
        w: CHORD_SQUARE,
        h: CHORD_SQUARE,
        paint: Paint::Ink,
        outline: false,
    };
    let mut items = vec![
        Item::Rule {
            x: 4,
            y: rule_y,
            w: width - 6,
            thickness: 1,
            dotted: true,
        },
        square(slot_x),
        square(slot_x + CHORD_SQUARE + 2),
    ];
    if rail == Rail::Slim {
        items.push(Item::VText {
            x: slot_x,
            y: line_y + 8 + SLIM_WORD_GAP,
            h: SLIM_WORD_H,
            face: Face::Label,
            text: font::fit(Face::Label, word, SLIM_WORD_H).into_owned(),
        });
    } else {
        let x = slot_x + 8 + GLYPH_GAP;
        items.push(Item::line(
            x,
            label_y_centred(line_y, 8),
            width - x,
            Align::Left,
            Face::Label,
            word,
            false,
        ));
    }
    items
}

#[cfg(test)]
mod tests {
    use nota_core::nav::Label;
    use nota_core::Tone;

    use super::*;
    use crate::scene::Scene;
    use crate::strings::EN;
    use crate::test_support::{assert_shell_rule, assert_valid, bounds, hint_blocks};

    const FULL: Labels = Labels::new(
        [Some(Label::Up), Some(Label::Back)],
        [Some(Label::Down), Some(Label::Open)],
    );
    /// The widest words in every slot: never a real screen, the stress case.
    const WIDEST: Labels = Labels::new(
        [Some(Label::Pause), Some(Label::Memos)],
        [Some(Label::Pause), Some(Label::Memos)],
    );
    #[test]
    fn a_hint_block_under_four_pixels_is_left_out_and_a_taller_one_is_cut_at_the_edge() {
        let (cap_top, cap) = components::cap_box(Face::Label);
        let y = SCREEN - HINT_MIN_H - cap_top;
        let rect = |item: Option<Item>| match item {
            Some(Item::Rect { y, h, paint, .. }) => Some((y, h, paint)),
            other => {
                assert!(other.is_none(), "{other:?}");
                None
            }
        };
        assert_eq!(
            rect(hint_block(Face::Label, 10, y, 30)),
            Some((SCREEN - HINT_MIN_H, HINT_MIN_H, Paint::Dots)),
            "four pixels are drawn"
        );
        assert_eq!(rect(hint_block(Face::Label, 10, y + 1, 30)), None);
        let whole = rect(hint_block(Face::Label, 10, 100, 30));
        assert_eq!(whole, Some((100 + cap_top, cap, Paint::Dots)));
    }

    #[test]
    fn the_hint_is_the_last_rows_texts_one_row_lower_as_dots_and_never_text() {
        let area = content_inner(Rail::Expanded);
        let mut scene = Scene::new(nota_core::Tone::Light);
        let (last, pitch) = (130, 27);
        scene.push(Item::line(
            area.x,
            last + 2,
            area.w,
            Align::Left,
            Face::Label,
            "012",
            false,
        ));
        scene.push(Item::line(
            area.x,
            last + 12,
            area.w,
            Align::Left,
            Face::Row,
            "Memo 012",
            false,
        ));
        scene.push(Item::line(
            area.right() - 30,
            last + 2,
            30,
            Align::Right,
            Face::Label,
            "9:41",
            false,
        ));
        scene.push(Item::line(
            2,
            last + 2,
            40,
            Align::Left,
            Face::Label,
            "RAIL",
            false,
        ));
        let before = scene.items.len();
        next_row_hint(&mut scene, area, (last, pitch), pitch);
        assert_eq!(
            scene.items.len(),
            before + 3,
            "one block per text in the area"
        );
        assert!(scene.items[before..]
            .iter()
            .all(|item| !matches!(item, Item::Text { .. } | Item::Marquee { .. })));
        let blocks = hint_blocks(&scene);
        let (cap_top, cap) = components::cap_box(Face::Row);
        assert!(blocks.contains(&(
            area.x,
            last + 12 + pitch + cap_top,
            font::measure(Face::Row, "Memo 012"),
            (SCREEN - (last + 12 + pitch + cap_top)).min(cap)
        )));
        let (right_x, ..) = blocks[2];
        assert_eq!(right_x, area.right() - font::measure(Face::Label, "9:41"));
    }

    #[test]
    fn the_battery_step_is_the_nearest_fifth_and_absent_without_a_reading() {
        assert_eq!(battery_step(&BatteryReading::none()), None);
        let step = |p| battery_step(&BatteryReading::new(3900, p).expect("reading"));
        assert_eq!(step(0), Some(0));
        assert_eq!(step(9), Some(0));
        assert_eq!(step(10), Some(1));
        assert_eq!(step(29), Some(1));
        assert_eq!(step(50), Some(3));
        assert_eq!(step(89), Some(4));
        assert_eq!(step(90), Some(5));
        assert_eq!(step(100), Some(5));
        for p in 0..=100 {
            assert!(step(p).is_some_and(|s| s <= components::BATTERY_STEPS));
        }
    }

    const RIGHT_FULL: HeaderRight<'static> = HeaderRight {
        context: "2/5",
        icon: Some(Icon::Wifi),
        battery: Some(4),
        todo: true,
        glyph: Glyph::ABSENT,
        update: false,
    };
    /// Web mode off: the placeholder's context has room next to three A labels.
    const RIGHT_NO_ICON: HeaderRight<'static> = HeaderRight {
        icon: None,
        ..RIGHT_FULL
    };

    fn scene(items: Vec<Item>) -> Scene {
        let mut scene = Scene::new(Tone::Light);
        scene.extend(items);
        scene
    }

    fn header_items(items: &[Item]) -> Vec<&Item> {
        items
            .iter()
            .filter(|item| !matches!(item, Item::Invert { .. }))
            .filter(|item| bounds(item).1 < HEADER_H)
            .collect()
    }

    fn texts(items: &[Item]) -> Vec<(i32, i32, String)> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Text { x, y, text, .. } => Some((*x, *y, text.clone())),
                _ => None,
            })
            .collect()
    }

    fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
        a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
    }

    /// The glyphs and words are atomic and may not overlap each other; the composites of the
    /// right group (battery, icon, chip) start at least `GROUPS_GAP` right of the last pair.
    fn assert_header_layout(items: &[Item], pairs: usize) {
        let header = header_items(items);
        let atomic: Vec<&&Item> = header
            .iter()
            .filter(|i| matches!(i, Item::Glyph { .. } | Item::Text { .. }))
            .collect();
        for (i, a) in atomic.iter().enumerate() {
            for b in &atomic[i + 1..] {
                assert!(!overlaps(bounds(a), bounds(b)), "{a:?} overlaps {b:?}");
            }
        }
        let pairs_end = atomic
            .iter()
            .take(1 + 2 * pairs)
            .map(|i| bounds(i).0 + bounds(i).2)
            .max()
            .unwrap_or(0);
        let group_start = header
            .iter()
            .filter(|i| !atomic[..1 + 2 * pairs].contains(i))
            .map(|i| bounds(i).0)
            .min();
        if let Some(start) = group_start {
            assert!(
                start >= pairs_end + GROUPS_GAP,
                "{start} < {pairs_end} + gap"
            );
        }
    }

    /// The composites below the header: items of the rail may not overlap the words.
    fn assert_no_overlap(items: &[&Item]) {
        for (i, a) in items.iter().enumerate() {
            for b in &items[i + 1..] {
                assert!(!overlaps(bounds(a), bounds(b)), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn a_screen_with_every_slot_full_fits_and_nothing_in_the_header_overlaps() {
        let items = frame(&FULL, Rail::Expanded, &RIGHT_NO_ICON, &EN);
        assert_valid(&scene(items.clone()));
        let header = header_items(&items);
        assert_header_layout(&items, 2);
        let words: Vec<String> = texts(&items).into_iter().map(|t| t.2).collect();
        assert_eq!(words, ["UP", "BACK", "TODO", "2/5", "DOWN", "OPEN"]);
        for item in &header {
            let (_, y, _, h) = bounds(item);
            assert!(y >= 0 && y + h <= HEADER_H, "{item:?}");
        }
        let right_edge = header.iter().map(|i| bounds(i).0 + bounds(i).2).max();
        assert_eq!(right_edge, Some(HEADER_RIGHT));
    }

    /// A context is whole, cut with at least one letter before the ellipsis, or gone; never a
    /// bare ellipsis, and nothing else moves ("in place of").
    #[test]
    fn a_context_without_room_is_dropped_rather_than_shown_as_an_ellipsis() {
        let ellipsis = font::ELLIPSIS.to_string();
        for len in 0..40 {
            let context: String = "MEMO 048 OF 1027 TOTAL WORDS ON THE CARD"
                .chars()
                .take(len)
                .collect();
            let right = HeaderRight {
                context: &context,
                ..RIGHT_FULL
            };
            let items = frame(&WIDEST, Rail::Expanded, &right, &EN);
            assert_header_layout(&items, 2);
            let words: Vec<String> = texts(&items).into_iter().map(|t| t.2).collect();
            assert!(!words.contains(&ellipsis), "{words:?}");
            let no_context = HeaderRight {
                context: "",
                ..RIGHT_FULL
            };
            let fixed = |items: &[Item]| -> Vec<Item> {
                items
                    .iter()
                    .filter(|i| !matches!(i, Item::Text { .. }))
                    .cloned()
                    .collect()
            };
            assert_eq!(
                fixed(&items),
                fixed(&frame(&WIDEST, Rail::Expanded, &no_context, &EN))
            );
        }
    }

    #[test]
    fn the_pairs_come_in_the_order_short_long_with_the_triangle_first() {
        let items = frame(&FULL, Rail::None, &HeaderRight::default(), &EN);
        let glyphs: Vec<(i32, GestureGlyph)> = items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { x, kind, .. } => Some((*x, *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs[0], (HEADER_LEFT, GestureGlyph::Pointer));
        assert_eq!(
            glyphs[1..]
                .iter()
                .map(|(_, kind)| *kind)
                .collect::<Vec<_>>(),
            [GestureGlyph::Short, GestureGlyph::Long]
        );
        assert!(glyphs.windows(2).all(|w| w[0].0 < w[1].0), "{glyphs:?}");
        let short_slot = HEADER_LEFT + GLYPH_SLOT + POINTER_GAP;
        assert_eq!(glyphs[1].0, short_slot + (GLYPH_SLOT - 3) / 2);
        assert_eq!(texts(&items)[0].0, short_slot + GLYPH_SLOT + GLYPH_GAP);
    }

    #[test]
    fn the_widest_pairs_leave_room_for_the_whole_right_group_and_never_overlap_it() {
        let items = frame(&WIDEST, Rail::Expanded, &RIGHT_FULL, &EN);
        assert_valid(&scene(items.clone()));
        assert_header_layout(&items, 2);
        let words: Vec<String> = texts(&items).into_iter().map(|t| t.2).collect();
        assert_eq!(words[..2], ["PAUSE", "MEMOS"]);
        // two A pairs: the context and the chip stay
        assert!(words.contains(&"2/5".to_string()), "{words:?}");
        assert!(words.contains(&"TODO".to_string()), "{words:?}");
        assert!(
            items.iter().any(|i| matches!(i, Item::Bitmap { .. })),
            "the icon stays"
        );
        let battery = items
            .iter()
            .find(|i| matches!(i, Item::Rect { w: 11, .. }))
            .expect("the battery outline");
        assert_eq!(bounds(battery).0 + BATTERY_W, HEADER_RIGHT);
    }

    #[test]
    fn a_long_context_is_shortened_with_an_ellipsis_before_anything_else_moves() {
        let right = HeaderRight {
            context: "MEMO 048 OF 1027 TOTAL",
            ..RIGHT_NO_ICON
        };
        let items = frame(&FULL, Rail::Expanded, &right, &EN);
        assert_header_layout(&items, 2);
        let words: Vec<String> = texts(&items).into_iter().map(|t| t.2).collect();
        let context = &words[3];
        assert!(context.ends_with(font::ELLIPSIS), "{context:?}");
        assert!(context.starts_with('M'), "{context:?}");
        assert_eq!(words[2], "TODO");
        let full = frame(&FULL, Rail::Expanded, &RIGHT_NO_ICON, &EN);
        let fixed = |items: &[Item]| -> Vec<Item> {
            items
                .iter()
                .filter(|i| !matches!(i, Item::Text { .. }))
                .cloned()
                .collect()
        };
        assert_eq!(fixed(&items), fixed(&full));
    }

    #[test]
    fn an_empty_right_group_and_no_a_labels_leave_only_the_triangle_and_the_bar() {
        let items = frame(&Labels::NONE, Rail::None, &HeaderRight::default(), &EN);
        assert_eq!(items.len(), 2);
        assert!(matches!(
            items[0],
            Item::Glyph {
                kind: GestureGlyph::Pointer,
                ..
            }
        ));
        assert_eq!(
            items[1],
            Item::Invert {
                x: 0,
                y: 0,
                w: SCREEN,
                h: HEADER_H
            }
        );
    }

    #[test]
    fn the_context_alone_ends_at_the_right_edge() {
        let right = HeaderRight {
            context: "47 MEMOS",
            ..HeaderRight::default()
        };
        let items = frame(&FULL, Rail::Expanded, &right, &EN);
        let (x, _, text) = texts(&items)[2].clone();
        assert_eq!(text, "47 MEMOS");
        assert_eq!(x + font::measure(Face::Label, &text), HEADER_RIGHT);
    }

    fn waiting(count: u32) -> Glyph {
        Glyph {
            state: GlyphState::Waiting,
            count,
        }
    }

    fn icon_x(items: &[Item], wanted: Icon) -> Option<i32> {
        items.iter().find_map(|item| match item {
            Item::Bitmap { x, icon, .. } if *icon == wanted => Some(*x),
            _ => None,
        })
    }

    #[test]
    fn an_absent_glyph_changes_nothing_in_the_header() {
        let plain = frame(&FULL, Rail::Expanded, &RIGHT_FULL, &EN);
        let right = HeaderRight {
            glyph: Glyph::ABSENT,
            ..RIGHT_FULL
        };
        assert_eq!(frame(&FULL, Rail::Expanded, &right, &EN), plain);
        let counted = HeaderRight {
            glyph: Glyph {
                state: GlyphState::Absent,
                count: 7,
            },
            ..RIGHT_FULL
        };
        assert_eq!(frame(&FULL, Rail::Expanded, &counted, &EN), plain);
    }

    #[test]
    fn the_glyph_stands_between_the_web_icon_and_the_chip_with_its_count_two_pixels_right() {
        let right = HeaderRight {
            glyph: waiting(12),
            context: "",
            ..RIGHT_FULL
        };
        let items = frame(&FULL, Rail::None, &right, &EN);
        assert_header_layout(&items, 2);
        let web = icon_x(&items, Icon::Wifi).expect("the web icon");
        let glyph = icon_x(&items, Icon::TxWaiting).expect("the glyph");
        let count = texts(&items)
            .into_iter()
            .find(|t| t.2 == "12")
            .expect("the count");
        assert_eq!(count.0, glyph + 10 + COUNT_GAP);
        assert_eq!(count.0 + font::measure(Face::Label, "12") + GROUP_GAP, web);
        let chip = texts(&items)
            .into_iter()
            .find(|t| t.2 == "TODO")
            .expect("the chip");
        assert!(chip.0 + font::measure(Face::Label, "TODO") < glyph);
    }

    #[test]
    fn the_count_is_capped_and_attention_has_none() {
        let words = |glyph| {
            let right = HeaderRight {
                glyph,
                context: "",
                todo: false,
                ..RIGHT_FULL
            };
            let items = frame(&FULL, Rail::None, &right, &EN);
            texts(&items).into_iter().map(|t| t.2).collect::<Vec<_>>()
        };
        let working_empty = Glyph {
            state: GlyphState::Working,
            count: 0,
        };
        assert_eq!(
            words(working_empty),
            ["UP", "BACK"],
            "no 0 next to the glyph"
        );
        assert!(words(waiting(3)).contains(&"3".to_string()));
        assert!(words(waiting(250)).contains(&"99+".to_string()));
        let working = Glyph {
            state: GlyphState::Working,
            count: 5,
        };
        assert!(words(working).contains(&"5".to_string()));
        let attention = Glyph {
            state: GlyphState::Attention,
            count: 5,
        };
        assert_eq!(words(attention), ["UP", "BACK"]);
        let right = HeaderRight {
            glyph: attention,
            ..RIGHT_FULL
        };
        let items = frame(&FULL, Rail::None, &right, &EN);
        assert!(icon_x(&items, Icon::TxAttention).is_some());
    }

    #[test]
    fn the_chip_drops_before_the_glyph_when_the_pairs_leave_no_room() {
        let crowded = |glyph| HeaderRight {
            glyph,
            context: "MEMO 048 OF 1027",
            ..RIGHT_FULL
        };
        let items = frame(&WIDEST, Rail::Expanded, &crowded(waiting(99)), &EN);
        assert_header_layout(&items, 2);
        assert!(icon_x(&items, Icon::Wifi).is_some());
        assert!(icon_x(&items, Icon::TxWaiting).is_some(), "the glyph stays");
        let words: Vec<String> = texts(&items).into_iter().map(|t| t.2).collect();
        assert!(words.contains(&"99".to_string()), "{words:?}");
        assert!(!words.contains(&"TODO".to_string()), "{words:?}");
    }

    #[test]
    fn glyphs_and_capitals_share_their_vertical_centre_in_the_header_and_the_rail() {
        let items = frame(&FULL, Rail::Expanded, &RIGHT_FULL, &EN);
        let (top, cap) = components::cap_box(Face::Label);
        let centre_of = |item: &Item| -> i32 {
            match item {
                Item::Text { y, .. } => 2 * (*y + top) + cap,
                _ => {
                    let (_, y, _, h) = bounds(item);
                    2 * y + h
                }
            }
        };
        let short = items
            .iter()
            .find(|i| {
                matches!(
                    i,
                    Item::Glyph {
                        kind: GestureGlyph::Short,
                        ..
                    }
                )
            })
            .expect("a short glyph");
        assert_eq!(centre_of(short), centre_of(&items[2]), "header");
        assert!((centre_of(short) - HEADER_H).abs() <= 1);
        let rail_glyph = items
            .iter()
            .find(|i| matches!(i, Item::Glyph { y, .. } if *y >= MARK.y))
            .expect("a rail glyph");
        let rail_text = items
            .iter()
            .find(|i| matches!(i, Item::Text { x, y, .. } if *x < RAIL_W && *y >= HEADER_H))
            .expect("a rail word");
        assert_eq!(centre_of(rail_glyph), centre_of(rail_text), "rail");
        assert!((centre_of(rail_glyph) - (2 * MARK.y + RAIL_LINE)).abs() <= 1);
    }

    #[test]
    fn the_expanded_rail_has_the_mark_the_words_and_the_divider_at_48() {
        let items = frame(&FULL, Rail::Expanded, &HeaderRight::default(), &EN);
        let rail: Vec<&Item> = items.iter().filter(|i| bounds(i).1 >= HEADER_H).collect();
        assert!(rail.contains(&&Item::Rect {
            x: 0,
            y: 40,
            w: 4,
            h: 22,
            paint: Paint::Ink,
            outline: false,
        }));
        assert!(rail.contains(&&Item::VRule {
            x: RAIL_W,
            y: HEADER_H,
            h: SCREEN - HEADER_H,
            thickness: 1,
            dotted: false,
        }));
        let glyphs: Vec<(i32, i32, GestureGlyph)> = rail
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { x, y, kind, .. } => Some((*x, *y, *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(
            glyphs,
            [
                (RAIL_GLYPH_X + 2, 40 + 2, GestureGlyph::Short),
                (RAIL_GLYPH_X, 51 + 2, GestureGlyph::Long),
            ]
        );
        let words: Vec<(i32, i32, String)> = texts(&items)
            .into_iter()
            .filter(|t| t.1 >= HEADER_H)
            .collect();
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].0, RAIL_GLYPH_X + GLYPH_SLOT + GLYPH_GAP);
        assert_eq!(words[0].2, "DOWN");
        assert_eq!(words[1].2, "OPEN");
        for item in &rail {
            let (x, _, w, _) = bounds(item);
            assert!(x + w <= RAIL_W + 1, "{item:?}");
        }
        assert_no_overlap(&rail);
    }

    #[test]
    fn the_slim_rail_has_each_glyph_with_its_word_sideways_and_the_divider_at_20() {
        let items = frame(&FULL, Rail::Slim, &HeaderRight::default(), &EN);
        let rail: Vec<&Item> = items.iter().filter(|i| bounds(i).1 >= HEADER_H).collect();
        assert!(
            texts(&items).iter().all(|t| t.1 < HEADER_H),
            "no flat words"
        );
        let glyphs: Vec<(i32, i32)> = rail
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { x, y, kind, .. } => Some((*x - (GLYPH_SLOT - kind.size().0) / 2, *y)),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs.len(), 2);
        assert!(glyphs.iter().all(|g| g.0 == RAIL_GLYPH_X_SLIM));
        let words: Vec<(i32, i32, &str)> = rail
            .iter()
            .filter_map(|item| match item {
                Item::VText { x, y, text, .. } => Some((*x, *y, text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            words,
            [
                (
                    RAIL_GLYPH_X_SLIM,
                    MARK.y + RAIL_LINE + SLIM_WORD_GAP,
                    "DOWN"
                ),
                (
                    RAIL_GLYPH_X_SLIM,
                    MARK.y + SLIM_PAIR_PITCH + RAIL_LINE + SLIM_WORD_GAP,
                    "OPEN"
                ),
            ]
        );
        assert!(rail
            .iter()
            .any(|i| matches!(i, Item::VRule { x, .. } if *x == RAIL_W_SLIM)));
        for item in &rail {
            let (x, _, w, _) = bounds(item);
            assert!(x + w <= RAIL_W_SLIM + 1, "{item:?}");
        }
        assert_no_overlap(&rail);
        assert_valid(&scene(items.clone()));
    }

    #[test]
    fn every_label_fits_the_slim_rail_sideways() {
        // `CANCEL` (6 letters), `RESUME` and `FORMAT` are A words: the rail's sideways text holds 5
        for label in Label::ALL
            .into_iter()
            .filter(|l| !matches!(l, Label::Cancel | Label::Resume | Label::Format))
        {
            let labels = Labels::new([None; 2], [Some(label); 2]);
            let items = frame(&labels, Rail::Slim, &HeaderRight::default(), &EN);
            assert_valid(&scene(items.clone()));
            for item in &items {
                if let Item::VText { text, .. } = item {
                    assert_eq!(text, EN.label(label), "never cut");
                }
            }
        }
    }

    /// The Calendar's chord is the one labelled
    /// chord, an entry under the B pairs after a dotted rule: two squares and the word of the view
    /// it leads to, beside them (expanded) or turned below them (slim); nothing else changes.
    #[test]
    fn the_calendars_chord_entry_stands_under_the_b_pairs_of_both_rails() {
        for word in [Label::Week, Label::Month, Label::Today, Label::Day] {
            let labels = FULL.with_chord(Some(word));
            for rail in [Rail::Expanded, Rail::Slim] {
                let plain = frame(&FULL, rail, &HeaderRight::default(), &EN);
                let with = frame(&labels, rail, &HeaderRight::default(), &EN);
                assert_eq!(with[..plain.len()], plain[..], "the entry only adds");
                assert_valid(&scene(with.clone()));
                let added: Vec<&Item> = with[plain.len()..].iter().collect();
                assert_eq!(added.len(), 4, "rule, two squares, the word: {added:?}");
                let pairs_bottom = plain
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Glyph { .. } | Item::VText { .. } | Item::Text { .. }
                        )
                    })
                    .map(bounds)
                    .filter(|b| b.1 >= HEADER_H)
                    .map(|b| b.1 + b.3)
                    .max()
                    .unwrap_or(0);
                let width = rail_width(rail);
                for item in &added {
                    let (x, y, w, _) = bounds(item);
                    assert!(
                        y > pairs_bottom,
                        "{item:?} under the B pairs ({pairs_bottom})"
                    );
                    assert!(x + w <= width + 1, "{item:?} inside the rail");
                }
                assert!(matches!(added[0], Item::Rule { dotted: true, .. }));
                assert!(matches!(added[1], Item::Rect { w: 3, h: 3, .. }));
                assert!(matches!(added[2], Item::Rect { w: 3, h: 3, .. }));
                let text = match added[3] {
                    Item::Text { text, .. } | Item::VText { text, .. } => text.as_str(),
                    other => panic!("not the word: {other:?}"),
                };
                assert_eq!(text, EN.label(word), "never cut");
                assert_eq!(
                    matches!(added[3], Item::VText { .. }),
                    rail == Rail::Slim,
                    "sideways on the slim rail only"
                );
            }
        }
    }

    #[test]
    fn a_rail_without_a_chord_word_or_no_rail_draws_no_chord_entry() {
        let labels = FULL.with_chord(Some(Label::Week));
        assert_eq!(
            frame(&labels, Rail::None, &HeaderRight::default(), &EN),
            frame(&FULL, Rail::None, &HeaderRight::default(), &EN)
        );
        for rail in [Rail::Expanded, Rail::Slim] {
            let none = FULL.with_chord(None);
            assert_eq!(
                frame(&none, rail, &HeaderRight::default(), &EN),
                frame(&FULL, rail, &HeaderRight::default(), &EN)
            );
        }
    }

    #[test]
    fn no_rail_draws_nothing_below_the_header_and_frees_the_whole_width() {
        let items = frame(&FULL, Rail::None, &RIGHT_FULL, &EN);
        assert!(items.iter().all(|i| bounds(i).1 < HEADER_H), "{items:?}");
        assert_eq!(
            content_box(Rail::None),
            Rect {
                x: 0,
                y: 18,
                w: 200,
                h: 182
            }
        );
    }

    #[test]
    fn the_content_boxes_match_the_anatomy() {
        assert_eq!(
            content_box(Rail::Expanded),
            Rect {
                x: 49,
                y: 18,
                w: 151,
                h: 182
            }
        );
        assert_eq!(
            content_box(Rail::Slim),
            Rect {
                x: 21,
                y: 18,
                w: 179,
                h: 182
            }
        );
        assert_eq!(content_inner(Rail::Expanded).w, 139);
        assert_eq!(content_inner(Rail::Expanded).x, 55);
        assert_eq!(content_inner(Rail::Slim).w, 167);
        assert_eq!(content_inner(Rail::None).w, 188);
        assert_eq!(ROWS_TOP, 22);
        assert_eq!(STATUS_Y, 188);
        assert!(content_box(Rail::Expanded).contains(content_inner(Rail::Expanded)));
        assert!(!content_inner(Rail::Expanded).contains(content_box(Rail::Expanded)));
    }

    #[test]
    fn every_label_fits_the_rail_and_the_header_without_an_ellipsis() {
        for label in Label::ALL {
            // the 6-letter words stand alone in the header as on the joining screen and the `UPDATE` card
            let labels = if label == Label::Cancel {
                Labels::new([None, Some(label)], [None; 2])
            } else if matches!(label, Label::Resume | Label::Format) {
                Labels::new([Some(label), None], [None; 2])
            } else {
                Labels::new([Some(label); 2], [Some(label); 2])
            };
            let items = frame(&labels, Rail::Expanded, &HeaderRight::default(), &EN);
            assert_valid(&scene(items.clone()));
            for (_, _, text) in texts(&items) {
                assert_eq!(text, EN.label(label));
            }
        }
    }

    #[test]
    fn the_status_line_sits_in_the_inner_box_at_y_188_and_fits() {
        for rail in [Rail::Expanded, Rail::Slim, Rail::None] {
            let line = status_line(rail, "MEMO 048  2 NEW");
            let inner = content_inner(rail);
            let (x, y, w, h) = bounds(&line);
            assert_eq!((x, y, w), (inner.x, STATUS_Y, inner.w));
            assert!(y + h <= SCREEN);
            let shell = frame(&FULL, rail, &RIGHT_FULL, &EN);
            let mut all = shell.clone();
            all.push(line);
            let scene = scene(all);
            assert_valid(&scene);
            assert_shell_rule(&scene, &shell, rail);
        }
    }

    #[test]
    #[should_panic(expected = "lies outside the content box")]
    fn the_shell_rule_refuses_a_screen_item_in_the_header() {
        let shell = frame(&FULL, Rail::Expanded, &RIGHT_FULL, &EN);
        let mut all = shell.clone();
        all.push(Item::line(60, 2, 40, Align::Left, Face::Label, "X", false));
        assert_shell_rule(&scene(all), &shell, Rail::Expanded);
    }

    #[test]
    #[should_panic(expected = "lies outside the content box")]
    fn the_shell_rule_refuses_a_screen_item_in_the_rail() {
        let shell = frame(&FULL, Rail::Expanded, &RIGHT_FULL, &EN);
        let mut all = shell.clone();
        all.push(Item::Rect {
            x: 20,
            y: 100,
            w: 30,
            h: 10,
            paint: Paint::Ink,
            outline: false,
        });
        assert_shell_rule(&scene(all), &shell, Rail::Expanded);
    }

    #[test]
    fn the_web_icons_are_the_10_px_ones() {
        assert_eq!(web_icon(WebIcon::Web), Icon::Wifi);
        assert_eq!(web_icon(WebIcon::Hotspot), Icon::Hotspot);
        assert_eq!(Icon::Wifi.size(), 10);
    }

    /// The update mark stands 4 px left of the battery and the icon, right of the glyph, and gives way to
    /// them: a crowded header drops the glyph, the `TODO` chip and the context before it.
    #[test]
    fn the_update_mark_stands_between_the_icon_and_the_glyph() {
        let marks = |items: &[Item]| -> Vec<(i32, Icon)> {
            items
                .iter()
                .filter_map(|i| match i {
                    Item::Bitmap { x, icon, .. } => Some((*x, *icon)),
                    _ => None,
                })
                .collect()
        };
        let right = HeaderRight {
            update: true,
            context: "",
            todo: false,
            ..RIGHT_FULL
        };
        let items = frame(&Labels::NONE, Rail::Expanded, &right, &EN);
        let icons: Vec<Icon> = marks(&items).into_iter().map(|(_, icon)| icon).collect();
        let wifi = marks(&items)
            .iter()
            .find(|m| m.1 == Icon::Wifi)
            .map(|m| m.0);
        let update = marks(&items)
            .iter()
            .find(|m| m.1 == Icon::Update)
            .map(|m| m.0);
        assert!(icons.contains(&Icon::Update), "{icons:?}");
        assert_eq!(
            update,
            wifi.map(|x| x - GROUP_GAP - 10),
            "4 px left of the icon"
        );
        let without = frame(&Labels::NONE, Rail::Expanded, &RIGHT_FULL, &EN);
        assert!(!marks(&without).iter().any(|m| m.1 == Icon::Update));
        assert_header_layout(&items, 0);
        let with_glyph = HeaderRight {
            glyph: Glyph {
                state: crate::shell::GlyphState::Waiting,
                count: 3,
            },
            ..right
        };
        let items = frame(&Labels::NONE, Rail::Expanded, &with_glyph, &EN);
        let (glyph_x, update_x) = (
            marks(&items)
                .iter()
                .find(|m| m.1 == Icon::TxWaiting)
                .map(|m| m.0),
            marks(&items)
                .iter()
                .find(|m| m.1 == Icon::Update)
                .map(|m| m.0),
        );
        assert!(glyph_x < update_x, "{glyph_x:?} left of {update_x:?}");
    }
}
