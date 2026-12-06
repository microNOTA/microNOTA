// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The project's own 1-bit renderer.
//!
//! [`Canvas`] holds the primitives over a [`Frame`]; [`Renderer`] walks a [`Scene`] and applies
//! the theme's `INVERT` as the last step, so a screen never sees it. The same code
//! draws on the host and on the board. Portable Rust, no allocation while drawing.

mod canvas;
mod error;

pub use canvas::{Canvas, Pattern, RenderCost};
pub use error::RenderError;

use nota_core::frame::Color;
use nota_core::{Frame, Theme};

use crate::scene::{Item, Paint, Scene, SceneRenderer};

/// Draws scenes into frames.
#[derive(Debug, Clone, Copy, Default)]
pub struct Renderer {
    theme: Theme,
}

impl Renderer {
    pub const fn new(theme: Theme) -> Renderer {
        Renderer { theme }
    }

    pub const fn theme(&self) -> Theme {
        self.theme
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Clears `frame` to paper, draws the items in order and swaps ink and paper when the theme
    /// says so. A QR code is drawn swapped under an inverting theme, so that it ends dark on light
    /// like every code phones are sure to read, and what is drawn over it later
    /// still follows the theme. A frame is 5 000 bytes: the `ui` thread renders into frames on the
    /// heap and never moves one by value. An icon whose bytes do not match its size is an error
    /// and nothing more is drawn.
    pub fn render_into(&self, scene: &Scene, frame: &mut Frame) -> Result<(), RenderError> {
        self.render_counted(scene, frame).map(|_| ())
    }

    /// [`Self::render_into`] that also returns the work it did: the host's ceiling on
    /// drawing work counts it, since a host clock says nothing about the board.
    pub fn render_counted(
        &self,
        scene: &Scene,
        frame: &mut Frame,
    ) -> Result<RenderCost, RenderError> {
        frame.fill(Color::White);
        let mut canvas = Canvas::new(frame);
        for item in &scene.items {
            draw_item(&mut canvas, item)?;
            if let Item::Modules {
                x,
                y,
                module_px,
                quiet,
                code,
            } = item
            {
                if self.theme.invert {
                    let side = Item::modules_side(code.size(), *module_px, *quiet);
                    canvas.invert_rect(*x, *y, side, side);
                }
            }
        }
        if self.theme.invert {
            canvas.invert_all();
        }
        Ok(canvas.cost())
    }
}

impl SceneRenderer for Renderer {
    type Error = RenderError;

    fn render(&mut self, scene: &Scene) -> Result<Frame, RenderError> {
        let mut frame = Frame::white();
        self.render_into(scene, &mut frame)?;
        Ok(frame)
    }
}

fn draw_item(canvas: &mut Canvas<'_>, item: &Item) -> Result<(), RenderError> {
    match item {
        Item::Text {
            x,
            y,
            w,
            align,
            face,
            text,
            invert,
        } => canvas.text((*x, *y), *w, *align, *face, text, *invert),
        Item::Marquee {
            x,
            y,
            w,
            face,
            text,
            offset,
            strike,
        } => canvas.marquee((*x, *y), *w, *face, text, *offset, *strike),
        Item::VText {
            x,
            y,
            h,
            face,
            text,
        } => canvas.vtext(*x, *y, *h, *face, text),
        Item::Rect {
            x,
            y,
            w,
            h,
            paint,
            outline,
        } => {
            match paint {
                Paint::Ink => canvas.fill_rect(*x, *y, *w, *h, Color::Black),
                Paint::Paper => canvas.fill_rect(*x, *y, *w, *h, Color::White),
                Paint::Hatch => canvas.pattern_rect(*x, *y, *w, *h, Pattern::Hatch),
                Paint::Dots => canvas.pattern_rect(*x, *y, *w, *h, Pattern::Dots),
            }
            if *outline {
                canvas.outline_rect(*x, *y, *w, *h);
            }
        }
        Item::Rule {
            x,
            y,
            w,
            thickness,
            dotted,
        } => canvas.hline(*x, *y, *w, *thickness, *dotted),
        Item::VRule {
            x,
            y,
            h,
            thickness,
            dotted,
        } => canvas.vline(*x, *y, *h, *thickness, *dotted),
        Item::Triangle {
            x,
            y,
            w,
            h,
            dir,
            invert,
        } => canvas.triangle(*x, *y, *w, *h, *dir, ink(*invert)),
        Item::Pill {
            x,
            y,
            w,
            h,
            filled,
            text,
        } => canvas.pill(*x, *y, *w, *h, *filled, text),
        Item::Glyph { x, y, kind, invert } => canvas.glyph(*x, *y, *kind, ink(*invert)),
        Item::Bitmap { x, y, icon, invert } => {
            canvas.blit(*x, *y, &icon.bitmap(), ink(*invert))?;
        }
        Item::Modules {
            x,
            y,
            module_px,
            quiet,
            code,
        } => canvas.modules(*x, *y, *module_px, *quiet, code),
        Item::Invert { x, y, w, h } => canvas.invert_rect(*x, *y, *w, *h),
        Item::Raster { x, y, w, h, bits } => canvas.raster(*x, *y, *w, *h, bits)?,
    }
    Ok(())
}

/// The colour of a drawing that is ink, or paper when `invert` is set.
const fn ink(invert: bool) -> Color {
    if invert {
        Color::White
    } else {
        Color::Black
    }
}

#[cfg(test)]
mod tests {
    use nota_core::frame::BitmapSizeError;
    use nota_core::Tone;

    use super::*;
    use crate::font::Face;
    use crate::icons::Icon;
    use crate::scene::{Align, Dir, GestureGlyph};

    fn scene(items: Vec<Item>) -> Scene {
        let mut scene = Scene::new(Tone::Light);
        scene.extend(items);
        scene
    }

    fn render(items: Vec<Item>) -> Result<Frame, RenderError> {
        Renderer::default().render(&scene(items))
    }

    fn every_new_item() -> Vec<Item> {
        let code = crate::qr::encode("ABCDE").expect("short text");
        vec![
            Item::Rect {
                x: 0,
                y: 0,
                w: 200,
                h: 18,
                paint: Paint::Ink,
                outline: false,
            },
            Item::Triangle {
                x: 4,
                y: 6,
                w: 8,
                h: 5,
                dir: Dir::Up,
                invert: true,
            },
            Item::Glyph {
                x: 16,
                y: 7,
                kind: GestureGlyph::Short,
                invert: true,
            },
            Item::line(24, 5, 40, Align::Left, Face::Label, "REC", true),
            Item::VRule {
                x: 48,
                y: 18,
                h: 182,
                thickness: 1,
                dotted: false,
            },
            Item::Rect {
                x: 60,
                y: 30,
                w: 40,
                h: 20,
                paint: Paint::Hatch,
                outline: true,
            },
            Item::Rect {
                x: 110,
                y: 30,
                w: 40,
                h: 20,
                paint: Paint::Dots,
                outline: false,
            },
            Item::Rule {
                x: 49,
                y: 60,
                w: 150,
                thickness: 1,
                dotted: true,
            },
            Item::line(55, 64, 140, Align::Left, Face::Row, "Memo 048", false),
            Item::Invert {
                x: 49,
                y: 62,
                w: 151,
                h: 24,
            },
            Item::Pill {
                x: 60,
                y: 100,
                w: 40,
                h: 11,
                filled: true,
                text: "2 TASKS".to_string(),
            },
            Item::icon(120, 100, Icon::Play, false),
            Item::Modules {
                x: 60,
                y: 120,
                module_px: 2,
                quiet: 2,
                code,
            },
        ]
    }

    #[test]
    fn every_new_item_draws_something_and_the_frame_is_deterministic() {
        let items = every_new_item();
        let white = Frame::white();
        let mut black = Frame::white();
        black.fill(Color::Black);
        let backdrop = Item::Rect {
            x: 0,
            y: 0,
            w: 200,
            h: 200,
            paint: Paint::Ink,
            outline: false,
        };
        for (n, item) in items.iter().enumerate() {
            let on_white = render(vec![item.clone()]).expect("a new item");
            let on_black = render(vec![backdrop.clone(), item.clone()]).expect("a new item");
            assert!(
                on_white != white || on_black != black,
                "item {n} drew nothing: {item:?}"
            );
        }
        let a = render(items.clone()).expect("scene");
        assert_eq!(a, render(items).expect("scene"));
    }

    #[test]
    fn paper_and_ink_rects_fill_and_the_outline_is_ink() {
        let frame = render(vec![
            Item::Rect {
                x: 10,
                y: 10,
                w: 6,
                h: 6,
                paint: Paint::Ink,
                outline: false,
            },
            Item::Rect {
                x: 12,
                y: 12,
                w: 2,
                h: 2,
                paint: Paint::Paper,
                outline: false,
            },
            Item::Rect {
                x: 30,
                y: 10,
                w: 6,
                h: 6,
                paint: Paint::Paper,
                outline: true,
            },
        ])
        .expect("rects");
        assert_eq!(frame.get(10, 10), Color::Black);
        assert_eq!(frame.get(12, 12), Color::White);
        assert_eq!(frame.get(13, 13), Color::White);
        assert_eq!(frame.get(14, 14), Color::Black);
        assert_eq!(frame.get(30, 10), Color::Black);
        assert_eq!(frame.get(33, 13), Color::White);
        assert_eq!(frame.get(35, 15), Color::Black);
    }

    #[test]
    fn render_clears_whatever_the_frame_held() {
        let items = every_new_item();
        let renderer = Renderer::default();
        let mut dirty = Frame::white();
        dirty.fill(Color::Black);
        assert!(renderer
            .render_into(&scene(items.clone()), &mut dirty)
            .is_ok());
        assert_eq!(dirty, render(items).expect("scene"));
        let mut empty = Frame::white();
        empty.fill(Color::Black);
        assert!(renderer.render_into(&scene(vec![]), &mut empty).is_ok());
        assert_eq!(empty, Frame::white());
    }

    /// The square a QR code of `items` covers, quiet zone included: (x, y, side).
    fn code_square(items: &[Item]) -> Option<(usize, usize, usize)> {
        items.iter().find_map(|item| match item {
            Item::Modules {
                x,
                y,
                module_px,
                quiet,
                code,
            } => {
                let side = Item::modules_side(code.size(), *module_px, *quiet);
                Some((*x as usize, *y as usize, side as usize))
            }
            _ => None,
        })
    }

    #[test]
    fn the_theme_swaps_ink_and_paper_as_the_last_step_but_for_a_code() {
        let items = every_new_item();
        let (cx, cy, side) = code_square(&items).expect("a code");
        let normal = render(items.clone()).expect("scene");
        let mut inverted_renderer = Renderer::new(Theme::INVERTED);
        assert_eq!(inverted_renderer.theme(), Theme::INVERTED);
        let inverted = inverted_renderer
            .render(&scene(items.clone()))
            .expect("scene");
        for y in 0..200 {
            for x in 0..200 {
                let in_code = (cx..cx + side).contains(&x) && (cy..cy + side).contains(&y);
                assert_eq!(
                    normal.get(x, y) == inverted.get(x, y),
                    in_code,
                    "({x}, {y})"
                );
            }
        }
        inverted_renderer.set_theme(Theme::NORMAL);
        assert_eq!(
            inverted_renderer.render(&scene(items)).expect("scene"),
            normal
        );
        assert_eq!(
            Renderer::new(Theme::INVERTED)
                .render(&scene(vec![]))
                .expect("empty"),
            {
                let mut black = Frame::white();
                black.fill(Color::Black);
                black
            }
        );
    }

    /// Phones are sure to read a dark code on light paper, so `INVERT` leaves a
    /// code as it is; what is drawn over it later (a toast) still follows the theme.
    #[test]
    fn a_code_stays_dark_on_light_under_the_inverting_theme_and_items_over_it_do_not() {
        let code = crate::qr::encode("http://192.168.4.1/").expect("short text");
        let modules = Item::Modules {
            x: 20,
            y: 20,
            module_px: 4,
            quiet: 2,
            code,
        };
        let cover = Item::Rect {
            x: 0,
            y: 100,
            w: 200,
            h: 20,
            paint: Paint::Ink,
            outline: false,
        };
        let items = vec![modules, cover];
        let normal = render(items.clone()).expect("scene");
        let inverted = Renderer::new(Theme::INVERTED)
            .render(&scene(items))
            .expect("scene");
        for y in 0..200 {
            for x in 0..200 {
                let uncovered = (20..100).contains(&y) || (120..136).contains(&y);
                let in_code = (20..136).contains(&x) && uncovered;
                assert_eq!(
                    normal.get(x, y) == inverted.get(x, y),
                    in_code,
                    "({x}, {y})"
                );
            }
        }
        assert_eq!(
            inverted.get(20, 20),
            Color::White,
            "the quiet zone stays paper"
        );
    }

    #[test]
    fn the_scene_tone_does_not_change_the_pixels() {
        let items = every_new_item();
        let mut inverted_tone = scene(items.clone());
        inverted_tone.tone = Tone::Inverted;
        let mut renderer = Renderer::default();
        assert_eq!(
            renderer.render(&inverted_tone).expect("scene"),
            render(items).expect("scene")
        );
    }

    #[test]
    fn a_bad_icon_is_reported() {
        let mut frame = Frame::white();
        let mut canvas = Canvas::new(&mut frame);
        let bitmap = crate::icons::Bitmap {
            width: 8,
            height: 8,
            bits: &[],
        };
        let err = canvas.blit(0, 0, &bitmap, Color::Black).expect_err("size");
        assert_eq!(RenderError::from(err), RenderError::Bitmap(err));
        assert!(RenderError::Bitmap(BitmapSizeError {
            expected: 8,
            actual: 0
        })
        .to_string()
        .contains("icon"));
    }

    #[test]
    fn a_raster_is_opaque_and_a_wrong_size_is_reported() {
        let ink = Item::Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
            paint: Paint::Ink,
            outline: false,
        };
        // 10 × 2: the first row's leftmost and rightmost pixels ink, the rest paper.
        let raster = Item::Raster {
            x: 5,
            y: 5,
            w: 10,
            h: 2,
            bits: vec![0x80, 0x40, 0x00, 0x00],
        };
        let frame = render(vec![ink.clone(), raster]).expect("scene");
        let ink_at = |x, y| frame.get(x, y) == Color::Black;
        assert!(ink_at(5, 5) && ink_at(14, 5));
        assert!((6..14).all(|x| !ink_at(x, 5)) && (5..15).all(|x| !ink_at(x, 6)));
        assert!(
            ink_at(4, 5) && ink_at(15, 6) && ink_at(5, 7),
            "only its box changes"
        );
        let short = Item::Raster {
            x: 0,
            y: 0,
            w: 10,
            h: 2,
            bits: vec![0; 3],
        };
        assert!(matches!(
            render(vec![ink, short]),
            Err(RenderError::Bitmap(_))
        ));
    }

    #[test]
    fn inverted_icons_and_triangles_are_paper() {
        let frame = render(vec![
            Item::Rect {
                x: 0,
                y: 0,
                w: 200,
                h: 200,
                paint: Paint::Ink,
                outline: false,
            },
            Item::icon(10, 10, Icon::Play, true),
            Item::Triangle {
                x: 100,
                y: 100,
                w: 8,
                h: 5,
                dir: Dir::Up,
                invert: true,
            },
        ])
        .expect("scene");
        let paper = (0..200)
            .flat_map(|y| (0..200).map(move |x| (x, y)))
            .filter(|&(x, y)| frame.get(x, y) == Color::White)
            .count();
        let expected = {
            let mut bitmap = Frame::white();
            assert!(Canvas::new(&mut bitmap)
                .blit(10, 10, &Icon::Play.bitmap(), Color::Black)
                .is_ok());
            bitmap
                .as_bytes()
                .iter()
                .map(|b| 8 - b.count_ones() as usize)
                .sum::<usize>()
        };
        assert_eq!(paper, expected + (2 + 2 + 4 + 6 + 8));
    }

    /// No allocation per item: the drawing code builds no
    /// `Vec`, `String`, `Box` or formatted text. (A counting allocator needs `unsafe`, which
    /// the portable crates forbid; this checks the source instead.)
    #[test]
    fn the_drawing_code_allocates_nothing() {
        const FORBIDDEN: [&str; 12] = [
            "Vec",
            "String",
            "Box",
            "Rc",
            "Arc",
            "format!",
            "vec!",
            "to_string",
            "to_owned",
            "into_owned",
            "collect",
            "Cow",
        ];
        for (name, source) in [
            ("canvas.rs", include_str!("canvas.rs")),
            ("mod.rs", include_str!("mod.rs")),
        ] {
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            for (n, line) in code.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for word in FORBIDDEN {
                    assert!(!line.contains(word), "{name}:{}: {word}: {line}", n + 1);
                }
            }
        }
    }
}
