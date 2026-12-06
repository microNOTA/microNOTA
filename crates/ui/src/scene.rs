// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The declarative description of one screen and the renderer interface.
//!
//! A [`Scene`] is plain data in pixel coordinates (200 × 200, origin top left). It says what is
//! drawn where; fonts, glyph shapes and rasterization belong to the [`SceneRenderer`].

use nota_core::{Frame, Tone};

use crate::font::{self, Face};
use crate::icons::Icon;
use crate::qr::QrModules;

/// Where text sits inside its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Align {
    /// The first pixel column of `used` pixels of text aligned in the box `x..x + w`.
    pub const fn left(self, x: i32, w: i32, used: i32) -> i32 {
        match self {
            Align::Left => x,
            Align::Center => x.saturating_add(w.saturating_sub(used) / 2),
            Align::Right => x.saturating_add(w).saturating_sub(used),
        }
    }
}

/// What a [`Item::Rect`] is filled with: the two colours and the two
/// patterns that stand for everything in between. Patterns are opaque (paper behind the ink) and
/// anchored to the screen, so neighbouring areas tile seamlessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Ink,
    Paper,
    /// 45° lines, 1 px ink every 4 px (3 px in areas under 12 px): busy, tentative, placeholder.
    Hatch,
    /// 1 px dots on a 4 × 4 grid: backdrop and idle band.
    Dots,
}

/// The way a [`Item::Triangle`] points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Right,
    Left,
    Up,
    Down,
}

/// The drawn gesture glyphs of the labels, each drawn from the item's position
/// (the top-left corner of its ink box; the shell centres it in the 8 px slot): a 3 × 3 square,
/// an 8 × 3 bar, and the 8 × 5 triangle that points at the A button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureGlyph {
    Short,
    Long,
    Pointer,
}

impl GestureGlyph {
    /// Width and height of the ink box, from the top-left corner of the slot.
    pub const fn size(self) -> (i32, i32) {
        match self {
            GestureGlyph::Short => (3, 3),
            GestureGlyph::Long => (8, 3),
            GestureGlyph::Pointer => (8, 5),
        }
    }
}

/// One drawing step: the vocabulary the renderer draws, drawn by `draw::Renderer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// One line of text of `face` in the box `x..x + w`, with the top of its line box at `y`
    /// (the glyphs hang from it, `font::Glyph::bearing_y`). `invert` draws paper on an ink box
    /// the size of the text. `text` already fits the box (see [`Item::line`]).
    Text {
        x: i32,
        y: i32,
        w: i32,
        align: Align,
        face: Face,
        text: String,
        invert: bool,
    },
    /// The title of the cursor's row when it does not fit its area: `text` is the
    /// **whole** title. At `offset` 0 it draws as [`Item::line`] does (cut with an ellipsis); from
    /// 1 on the whole text is drawn that many pixels to the left and clipped at `x..x + w`.
    /// `strike` is the y of a done row's strike, which runs through what is shown.
    Marquee {
        x: i32,
        y: i32,
        w: i32,
        face: Face,
        text: String,
        offset: i32,
        strike: Option<i32>,
    },
    /// A LABEL-face line turned 90° clockwise, reading downwards, for the slim rail: its column is `face`'s line height wide from `x`, the text starts at `y` and is
    /// fitted to `h`.
    VText {
        x: i32,
        y: i32,
        h: i32,
        face: Face,
        text: String,
    },
    /// A rectangle filled with `paint`, with an optional 1 px ink outline inside its bounds.
    Rect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        paint: Paint,
        outline: bool,
    },
    /// An ink horizontal line `thickness` pixels thick; dotted = 1 px on, 1 px off.
    Rule {
        x: i32,
        y: i32,
        w: i32,
        thickness: i32,
        dotted: bool,
    },
    /// An ink vertical line `thickness` pixels thick; dotted = 1 px on, 1 px off (the scroll
    /// track).
    VRule {
        x: i32,
        y: i32,
        h: i32,
        thickness: i32,
        dotted: bool,
    },
    /// A solid triangle in the box `w × h`, its base on the side opposite to `dir`. Ink, or paper
    /// when `invert` is set.
    Triangle {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        dir: Dir,
        invert: bool,
    },
    /// A pill: radius = half the height, filled ink with paper text or a 1 px outline with ink
    /// text; `text` is a LABEL line centred in it and already fits.
    Pill {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        filled: bool,
        text: String,
    },
    /// A gesture glyph with the top-left corner of its ink box at (`x`, `y`). Ink, or paper
    /// when `invert` is set.
    Glyph {
        x: i32,
        y: i32,
        kind: GestureGlyph,
        invert: bool,
    },
    /// The pixels of the box swapped between ink and paper: a cursor row, a toast.
    Invert { x: i32, y: i32, w: i32, h: i32 },
    /// An icon with its top-left corner at (`x`, `y`): ink, or paper when `invert` is set.
    Bitmap {
        x: i32,
        y: i32,
        icon: Icon,
        invert: bool,
    },
    /// A QR code with the top-left corner of its quiet zone at (`x`, `y`): the
    /// whole square of [`Item::modules_side`] pixels is paper, every dark module an ink
    /// `module_px` square, `quiet` modules in from each edge.
    Modules {
        x: i32,
        y: i32,
        module_px: i32,
        quiet: i32,
        code: QrModules,
    },
    /// A one-bit picture composed outside the icon set, opaque: rows of `w.div_ceil(8)` bytes, the
    /// leftmost pixel in the high bit, a set bit ink and a clear one paper (the lock's wheels).
    Raster {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        bits: Vec<u8>,
    },
}

impl Item {
    pub const fn icon(x: i32, y: i32, icon: Icon, invert: bool) -> Item {
        Item::Bitmap { x, y, icon, invert }
    }

    /// Width and height in pixels of a QR code of `size` modules with its quiet zone.
    pub const fn modules_side(size: usize, module_px: i32, quiet: i32) -> i32 {
        (size as i32 + 2 * quiet) * module_px
    }

    /// A line of `face` in a box of width `w`. Text that does not fit is shortened with an
    /// ellipsis at a character boundary.
    pub fn line(
        x: i32,
        y: i32,
        w: i32,
        align: Align,
        face: Face,
        text: &str,
        invert: bool,
    ) -> Item {
        Item::Text {
            x,
            y,
            w,
            align,
            face,
            text: font::fit(face, text, w).into_owned(),
            invert,
        }
    }

    /// As [`Item::line`], but a text that does not fit is cut at a word ([`font::fit_words`]).
    pub fn line_words(x: i32, y: i32, w: i32, align: Align, face: Face, text: &str) -> Item {
        Item::Text {
            x,
            y,
            w,
            align,
            face,
            text: font::fit_words(face, text, w).into_owned(),
            invert: false,
        }
    }

    /// A row's title in the box `x..x + w`: the cursor's row, when the title does not fit, is a
    /// [`Item::Marquee`] at rest (the pixels are those of [`Item::line_words`]); every other title
    /// is an [`Item::line_words`]: a cut ends at a word.
    pub fn title(x: i32, y: i32, w: i32, face: Face, text: &str, cursor: bool) -> Item {
        if cursor && w > 0 && font::measure(face, text) > w {
            return Item::Marquee {
                x,
                y,
                w,
                face,
                text: text.to_string(),
                offset: 0,
                strike: None,
            };
        }
        Item::line_words(x, y, w, Align::Left, face, text)
    }

    /// Where the pen starts for a `Text` item once aligned (its advances measured, not counted);
    /// `None` for other items.
    pub fn line_left(&self) -> Option<i32> {
        let Item::Text {
            x,
            w,
            align,
            face,
            text,
            ..
        } = self
        else {
            return None;
        };
        Some(align.left(*x, *w, font::measure(*face, text)))
    }
}

/// Everything shown on one screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    /// Whether the screen is mostly light or inverted; a change needs a full refresh.
    pub tone: Tone,
    /// Drawn in order; later items cover earlier ones.
    pub items: Vec<Item>,
}

impl Scene {
    pub const fn new(tone: Tone) -> Scene {
        Scene {
            tone,
            items: Vec::new(),
        }
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = Item>) {
        self.items.extend(items);
    }

    /// The text items in drawing order.
    pub fn texts(&self) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(|item| matches!(item, Item::Text { .. }))
    }
}

/// Turns a scene into a frame: `draw::Renderer` on the host and the device.
pub trait SceneRenderer {
    type Error: std::error::Error;

    /// The frame is rebuilt from the scene every time; nothing is retained between calls.
    fn render(&mut self, scene: &Scene) -> Result<Frame, Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_items() -> Vec<Item> {
        vec![
            Item::line(4, 2, 60, Align::Left, Face::Row, "Memo 048", false),
            Item::Rect {
                x: 1,
                y: 2,
                w: 9,
                h: 9,
                paint: Paint::Hatch,
                outline: true,
            },
            Item::Rule {
                x: 0,
                y: 30,
                w: 100,
                thickness: 1,
                dotted: true,
            },
            Item::VRule {
                x: 48,
                y: 18,
                h: 182,
                thickness: 1,
                dotted: false,
            },
            Item::Triangle {
                x: 4,
                y: 6,
                w: 8,
                h: 5,
                dir: Dir::Up,
                invert: true,
            },
            Item::Pill {
                x: 10,
                y: 10,
                w: 40,
                h: 11,
                filled: false,
                text: "2 TASKS".to_string(),
            },
            Item::Glyph {
                x: 20,
                y: 5,
                kind: GestureGlyph::Long,
                invert: true,
            },
            Item::Invert {
                x: 49,
                y: 22,
                w: 151,
                h: 24,
            },
        ]
    }

    #[test]
    fn the_items_are_distinct_values() {
        let items = new_items();
        for (i, a) in items.iter().enumerate() {
            for b in &items[i + 1..] {
                assert_ne!(a, b);
            }
            assert_eq!(a, &a.clone());
        }
    }

    #[test]
    fn a_scene_compares_and_prints_the_new_items() {
        let mut a = Scene::new(Tone::Light);
        a.extend(new_items());
        let mut b = a.clone();
        assert_eq!(a, b);
        let text = format!("{a:?}");
        for name in [
            "Text", "Rect", "Rule", "VRule", "Triangle", "Pill", "Glyph", "Invert",
        ] {
            assert!(text.contains(name), "{name} is missing from {text}");
        }
        assert!(text.contains("Hatch") && text.contains("Long") && text.contains("Up"));
        b.items.push(Item::Invert {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        });
        assert_ne!(a, b);
        let Some(Item::Rect { paint, .. }) = b.items.get_mut(1) else {
            unreachable!("the second item is the rect");
        };
        *paint = Paint::Dots;
        assert_ne!(a.items[1], b.items[1]);
    }

    #[test]
    fn new_text_is_shortened_by_measure_and_aligned_by_advances() {
        let wide = "Weekly review with the whole team";
        let Item::Text { text, .. } = Item::line(0, 0, 60, Align::Left, Face::Row, wide, false)
        else {
            unreachable!("a text item");
        };
        assert!(text.ends_with('\u{2026}') && font::measure(Face::Row, &text) <= 60);
        let at = |align| {
            Item::line(10, 0, 100, align, Face::Title, "Oct", false)
                .line_left()
                .unwrap_or(-1)
        };
        let used = font::measure(Face::Title, "Oct");
        assert_eq!(at(Align::Left), 10);
        assert_eq!(at(Align::Center), 10 + (100 - used) / 2);
        assert_eq!(at(Align::Right), 10 + 100 - used);
        assert_eq!(Item::icon(0, 0, Icon::Wifi, false).line_left(), None);
    }

    #[test]
    fn texts_lists_the_text_items_in_order() {
        let mut scene = Scene::new(Tone::Light);
        scene.push(Item::line(0, 0, 40, Align::Left, Face::Label, "A", false));
        scene.push(Item::icon(0, 0, Icon::Wifi, false));
        scene.push(Item::line(0, 0, 40, Align::Left, Face::Title, "B", false));
        let texts: Vec<_> = scene.texts().collect();
        assert_eq!(texts.len(), 2);
        assert!(matches!(
            texts[1],
            Item::Text {
                face: Face::Title,
                ..
            }
        ));
    }

    #[test]
    fn the_glyph_boxes_are_those_of_the_design() {
        assert_eq!(GestureGlyph::Short.size(), (3, 3));
        assert_eq!(GestureGlyph::Long.size(), (8, 3));
        assert_eq!(GestureGlyph::Pointer.size(), (8, 5));
    }
}
