// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The 1-bit drawing primitives of the renderer.
//!
//! A [`Canvas`] borrows a [`Frame`] and draws in the two colours of the panel: `Color::Black` is
//! ink, `Color::White` is paper. Every primitive clips at the frame edge and accepts any `i32`
//! coordinates and sizes (a box that lies outside draws nothing). Nothing here allocates; the
//! rows of a span are set with byte masks.

use nota_core::frame::{BitmapSizeError, Color, Frame, HEIGHT, ROW_BYTES, WIDTH};

use crate::font::Face;
use crate::icons::Bitmap;
use crate::qr::QrModules;
use crate::scene::{Align, Dir, GestureGlyph};

/// Pitch of the hatch lines in pixels.
pub const HATCH_PITCH: i64 = 4;
/// Pitch in areas whose shorter side is under [`HATCH_SMALL_BELOW`]: a 4 px pitch would leave a
/// 9 × 9 checkbox with two lines.
pub const HATCH_PITCH_SMALL: i64 = 3;
/// An area whose width or height is under this many pixels uses [`HATCH_PITCH_SMALL`].
pub const HATCH_SMALL_BELOW: i32 = 12;
/// Pitch of the dots in both directions.
pub const DOTS_PITCH: i64 = 4;
/// A dotted rule is 1 px ink, 1 px paper.
pub const DOTTED_PITCH: i64 = 2;

/// The two patterns that stand for everything between ink and paper. Both are anchored to the
/// screen, not to the area, so two neighbouring areas tile seamlessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// Lines running from top left to bottom right, as the page's `repeating-linear-gradient(45deg)`.
    Hatch,
    Dots,
}

/// What colour text is drawn in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tint {
    Ink,
    Paper,
    PaperOnInk,
}

#[derive(Clone, Copy)]
enum Op {
    Set(Color),
    Flip,
}

/// The work a render did, counted where the drawing does it: a host
/// clock says nothing about the board, but these counts do not change with the machine, so a test
/// can put a ceiling on them. The counters are plain additions outside the pixel loops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderCost {
    /// Glyph and icon bitmaps blitted.
    pub blits: u32,
    /// Bits those blits examined (width times height of each): the blit tests every bit.
    pub bit_tests: u32,
    /// Pixel rows the fills painted (a single pixel of the sideways scroll is one).
    pub spans: u32,
    /// Pixels in those rows.
    pub span_pixels: u32,
}

pub struct Canvas<'a> {
    frame: &'a mut Frame,
    cost: RenderCost,
}

impl<'a> Canvas<'a> {
    pub fn new(frame: &'a mut Frame) -> Canvas<'a> {
        Canvas {
            frame,
            cost: RenderCost::default(),
        }
    }

    /// What has been drawn through this canvas so far.
    pub const fn cost(&self) -> RenderCost {
        self.cost
    }

    fn count_blit(&mut self, w: usize, h: usize) {
        self.cost.blits = self.cost.blits.saturating_add(1);
        let bits = u32::try_from(w.saturating_mul(h)).unwrap_or(u32::MAX);
        self.cost.bit_tests = self.cost.bit_tests.saturating_add(bits);
    }

    /// One row of pixels `x0..x1` (end excluded) of row `y`, clipped.
    fn span(&mut self, y: i64, x0: i64, x1: i64, op: Op) {
        if !(0..HEIGHT as i64).contains(&y) {
            return;
        }
        let (x0, x1) = (x0.max(0), x1.min(WIDTH as i64));
        if x0 >= x1 {
            return;
        }
        let (x0, x1, y) = (x0 as usize, x1 as usize, y as usize);
        self.cost.spans = self.cost.spans.saturating_add(1);
        self.cost.span_pixels = self.cost.span_pixels.saturating_add((x1 - x0) as u32);
        let row = &mut self.frame.as_bytes_mut()[y * ROW_BYTES..(y + 1) * ROW_BYTES];
        let (first, last) = (x0 / 8, (x1 - 1) / 8);
        for (index, byte) in row.iter_mut().enumerate().take(last + 1).skip(first) {
            let from = if index == first { x0 % 8 } else { 0 };
            let to = if index == last { (x1 - 1) % 8 } else { 7 };
            let mask = ((0xFFu16 >> from) & !(0xFFu16 >> (to + 1))) as u8;
            match op {
                Op::Set(Color::White) => *byte |= mask,
                Op::Set(Color::Black) => *byte &= !mask,
                Op::Flip => *byte ^= mask,
            }
        }
    }

    fn rows(y: i64, h: i64) -> std::ops::Range<i64> {
        y.max(0)..y.saturating_add(h).min(HEIGHT as i64)
    }

    fn fill(&mut self, x: i64, y: i64, w: i64, h: i64, op: Op) {
        if w <= 0 || h <= 0 {
            return;
        }
        for row in Self::rows(y, h) {
            self.span(row, x, x.saturating_add(w), op);
        }
    }

    pub fn put(&mut self, x: i32, y: i32, color: Color) {
        self.fill(x.into(), y.into(), 1, 1, Op::Set(color));
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        self.fill(x.into(), y.into(), w.into(), h.into(), Op::Set(color));
    }

    /// A 1 px ink outline inside the bounds; the inside is left as it is.
    pub fn outline_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
        if w <= 0 || h <= 0 {
            return;
        }
        let ink = Op::Set(Color::Black);
        self.fill(x, y, w, 1, ink);
        self.fill(x, y + h - 1, w, 1, ink);
        self.fill(x, y, 1, h, ink);
        self.fill(x + w - 1, y, 1, h, ink);
    }

    /// Paper, then the ink pixels of `pattern`: opaque, so what was under it does not show.
    pub fn pattern_rect(&mut self, x: i32, y: i32, w: i32, h: i32, pattern: Pattern) {
        let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
        self.fill(x, y, w, h, Op::Set(Color::White));
        if w <= 0 || h <= 0 {
            return;
        }
        let pitch = if w.min(h) < i64::from(HATCH_SMALL_BELOW) {
            HATCH_PITCH_SMALL
        } else {
            HATCH_PITCH
        };
        let columns = x.max(0)..x.saturating_add(w).min(WIDTH as i64);
        for row in Self::rows(y, h) {
            // The first ink column of the row at or after the left edge, then every `step`:
            // one remainder per row instead of one per pixel (64-bit division is software
            // on the board and the per-pixel version took 103 ms for the whole screen).
            let (offset, step) = match pattern {
                Pattern::Hatch => (row, pitch),
                Pattern::Dots if row.rem_euclid(DOTS_PITCH) == 0 => (0, DOTS_PITCH),
                Pattern::Dots => continue,
            };
            let first = columns.start + (offset - columns.start).rem_euclid(step);
            for column in (first..columns.end).step_by(step as usize) {
                self.span(row, column, column + 1, Op::Set(Color::Black));
            }
        }
    }

    /// An ink horizontal line of `w` pixels, `thickness` rows thick. Dotted: 1 px on, 1 px off,
    /// anchored at column 0 of the screen.
    pub fn hline(&mut self, x: i32, y: i32, w: i32, thickness: i32, dotted: bool) {
        let (x, y, w) = (i64::from(x), i64::from(y), i64::from(w));
        if !dotted {
            self.fill(x, y, w, thickness.into(), Op::Set(Color::Black));
            return;
        }
        if w <= 0 {
            return;
        }
        let columns = x.max(0)..x.saturating_add(w).min(WIDTH as i64);
        for row in Self::rows(y, thickness.into()) {
            for column in columns.clone() {
                if column.rem_euclid(DOTTED_PITCH) == 0 {
                    self.span(row, column, column + 1, Op::Set(Color::Black));
                }
            }
        }
    }

    /// An ink vertical line of `h` pixels, `thickness` columns thick. Dotted: 1 px on, 1 px off,
    /// anchored at row 0 of the screen.
    pub fn vline(&mut self, x: i32, y: i32, h: i32, thickness: i32, dotted: bool) {
        let (x, y, h) = (i64::from(x), i64::from(y), i64::from(h));
        if !dotted {
            self.fill(x, y, thickness.into(), h, Op::Set(Color::Black));
            return;
        }
        if thickness <= 0 {
            return;
        }
        let left = x.max(0);
        let right = x.saturating_add(thickness.into()).min(WIDTH as i64);
        for row in Self::rows(y, h) {
            if row.rem_euclid(DOTTED_PITCH) == 0 {
                self.span(row, left, right, Op::Set(Color::Black));
            }
        }
    }

    /// A solid triangle in the box `w × h` whose apex lies on the side `dir` points to. The
    /// width of each line across the base is the rounded linear share of the base, made to have
    /// the parity of the base so that the shape is symmetric.
    pub fn triangle(&mut self, x: i32, y: i32, w: i32, h: i32, dir: Dir, color: Color) {
        if w <= 0 || h <= 0 {
            return;
        }
        let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
        let (start, length, limit, base) = match dir {
            Dir::Up | Dir::Down => (y, h, HEIGHT as i64, w),
            Dir::Left | Dir::Right => (x, w, WIDTH as i64, h),
        };
        let reversed = matches!(dir, Dir::Down | Dir::Right);
        let visible = if reversed {
            (start + length - limit).max(0)..(start + length).min(length)
        } else {
            (-start).max(0)..(limit - start).min(length)
        };
        for k in visible {
            let (offset, width) = triangle_line(k, length, base);
            let at = if reversed { length - 1 - k } else { k };
            let op = Op::Set(color);
            match dir {
                Dir::Up | Dir::Down => self.fill(x + offset, y + at, width, 1, op),
                Dir::Left | Dir::Right => self.fill(x + at, y + offset, 1, width, op),
            }
        }
    }

    /// A pill (radius = half the height) with `text` in LABEL centred in it: filled ink with
    /// paper text, or a 1 px ink outline with ink text.
    pub fn pill(&mut self, x: i32, y: i32, w: i32, h: i32, filled: bool, text: &str) {
        if w <= 0 || h <= 0 {
            return;
        }
        let shape = PillShape {
            x: x.into(),
            y: y.into(),
            w: w.into(),
            h: h.into(),
        };
        let columns = shape.x.max(0)..shape.x.saturating_add(shape.w).min(WIDTH as i64);
        for row in Self::rows(shape.y, shape.h) {
            for column in columns.clone() {
                if shape.contains(column, row) && (filled || shape.is_edge(column, row)) {
                    self.span(row, column, column + 1, Op::Set(Color::Black));
                }
            }
        }
        let table = Face::Label.table();
        let (top, cap) = table.glyph('H').map_or((0, table.line_height), |glyph| {
            (i32::from(glyph.bearing_y), i32::from(glyph.h))
        });
        let line_y = y.saturating_add((h - cap) / 2).saturating_sub(top);
        let tint = if filled { Tint::Paper } else { Tint::Ink };
        self.write((x, line_y), w, Align::Center, Face::Label, text, tint);
    }

    /// A gesture glyph with the top-left corner of its ink box at (`x`, `y`).
    pub fn glyph(&mut self, x: i32, y: i32, kind: GestureGlyph, color: Color) {
        match kind {
            GestureGlyph::Short => self.fill_rect(x, y, 3, 3, color),
            GestureGlyph::Long => self.fill_rect(x, y, 8, 3, color),
            GestureGlyph::Pointer => self.triangle(x, y, 8, 5, Dir::Up, color),
        }
    }

    /// One line of `face` in the box `x..x + w`, the top of its line box at `at.1`, in ink; with
    /// `invert` in paper on an ink box the size of the text (its measured width by the line
    /// height). A character the face lacks is drawn as `?`.
    pub fn text(
        &mut self,
        at: (i32, i32),
        w: i32,
        align: Align,
        face: Face,
        text: &str,
        invert: bool,
    ) {
        let tint = if invert { Tint::PaperOnInk } else { Tint::Ink };
        self.write(at, w, align, face, text, tint);
    }

    fn write(&mut self, at: (i32, i32), w: i32, align: Align, face: Face, text: &str, tint: Tint) {
        let table = face.table();
        let used = table.measure(text);
        let left = align.left(at.0, w, used);
        let ink = match tint {
            Tint::Ink => Color::Black,
            Tint::Paper | Tint::PaperOnInk => Color::White,
        };
        if tint == Tint::PaperOnInk {
            self.fill_rect(left, at.1, used, table.line_height, Color::Black);
        }
        let mut pen = left;
        for c in text.chars() {
            let glyph = table.glyph_or_fallback(c);
            if glyph.w > 0 && glyph.h > 0 && !glyph.is_missing() {
                let start = glyph.offset as usize;
                let len = glyph.stride() * usize::from(glyph.h);
                if let Some(bits) = table.bits.get(start..start + len) {
                    let x = pen.saturating_add(i32::from(glyph.bearing_x));
                    let y = at.1.saturating_add(i32::from(glyph.bearing_y));
                    let (w, h) = (usize::from(glyph.w), usize::from(glyph.h));
                    self.count_blit(w, h);
                    // The length matches by construction; a hand-edited table would draw nothing.
                    let _ = self.frame.blit_1bpp(x, y, w, h, bits, ink);
                }
            }
            pen = pen.saturating_add(i32::from(glyph.advance) + table.tracking);
        }
    }

    /// The title of a cut row: at `offset` 0 the text cut with an ellipsis to `w`,
    /// else the whole text moved `offset` pixels to the left and clipped at `x..x + w`, pixel by
    /// pixel. `strike` is the y of a done row's strike through what is shown.
    pub fn marquee(
        &mut self,
        at: (i32, i32),
        w: i32,
        face: Face,
        text: &str,
        offset: i32,
        strike: Option<i32>,
    ) {
        let table = face.table();
        if offset <= 0 {
            let shown = crate::font::fit_words(face, text, w);
            self.text(at, w, Align::Left, face, &shown, false);
            if let Some(y) = strike {
                self.hline(at.0, y, table.measure(&shown), 1, false);
            }
            return;
        }
        let (clip_left, clip_right) = (at.0, at.0.saturating_add(w));
        let mut pen = at.0.saturating_sub(offset);
        for c in text.chars() {
            let glyph = table.glyph_or_fallback(c);
            if pen >= clip_right {
                break;
            }
            if glyph.w > 0 && glyph.h > 0 && !glyph.is_missing() {
                let stride = glyph.stride();
                let start = glyph.offset as usize;
                if let Some(bits) = table.bits.get(start..start + stride * usize::from(glyph.h)) {
                    for row in 0..usize::from(glyph.h) {
                        for col in 0..usize::from(glyph.w) {
                            if bits[row * stride + col / 8] & (0x80 >> (col % 8)) == 0 {
                                continue;
                            }
                            let x = pen + i32::from(glyph.bearing_x) + col as i32;
                            if (clip_left..clip_right).contains(&x) {
                                let y = at.1 + i32::from(glyph.bearing_y) + row as i32;
                                self.put(x, y, Color::Black);
                            }
                        }
                    }
                }
            }
            pen = pen.saturating_add(i32::from(glyph.advance) + table.tracking);
        }
        if let Some(y) = strike {
            self.hline(clip_left, y, w, 1, false);
        }
    }

    /// One line of `face` turned 90° clockwise, reading downwards (the slim
    /// rail): the line box's top edge lies at `x + line height - 1` (the letters' tops face
    /// right), the text starts at `y` and is cut at `y + h`. Always in ink.
    pub fn vtext(&mut self, x: i32, y: i32, h: i32, face: Face, text: &str) {
        let table = face.table();
        let line = table.line_height;
        let mut pen = 0;
        for c in text.chars() {
            let glyph = table.glyph_or_fallback(c);
            let advance = i32::from(glyph.advance) + table.tracking;
            if pen + advance > h {
                return;
            }
            if glyph.w > 0 && glyph.h > 0 && !glyph.is_missing() {
                let stride = glyph.stride();
                let start = glyph.offset as usize;
                if let Some(bits) = table.bits.get(start..start + stride * usize::from(glyph.h)) {
                    for row in 0..usize::from(glyph.h) {
                        for col in 0..usize::from(glyph.w) {
                            if bits[row * stride + col / 8] & (0x80 >> (col % 8)) == 0 {
                                continue;
                            }
                            // horizontal (gx, gy) in the line box -> (line - 1 - gy, gx)
                            let gx = pen + i32::from(glyph.bearing_x) + col as i32;
                            let gy = i32::from(glyph.bearing_y) + row as i32;
                            self.put(x + line - 1 - gy, y + gx, Color::Black);
                        }
                    }
                }
            }
            pen += advance;
        }
    }

    /// A one-bit picture: set bits in `ink`, clear bits transparent.
    pub fn blit(
        &mut self,
        x: i32,
        y: i32,
        bitmap: &Bitmap,
        ink: Color,
    ) -> Result<(), BitmapSizeError> {
        self.count_blit(bitmap.width, bitmap.height);
        self.frame
            .blit_1bpp(x, y, bitmap.width, bitmap.height, bitmap.bits, ink)
    }

    /// An opaque one-bit picture: the box paper, then the set bits ink.
    pub fn raster(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        bits: &[u8],
    ) -> Result<(), BitmapSizeError> {
        let (Ok(width), Ok(height)) = (usize::try_from(w), usize::try_from(h)) else {
            return Ok(());
        };
        self.count_blit(width, height);
        self.fill(
            x.into(),
            y.into(),
            w.into(),
            h.into(),
            Op::Set(Color::White),
        );
        self.frame
            .blit_1bpp(x, y, width, height, bits, Color::Black)
    }

    /// A QR code with the corner of its quiet zone at (`x`, `y`): the whole square paper, every
    /// dark module an ink square of `module_px`, `quiet` modules in from each edge.
    pub fn modules(&mut self, x: i32, y: i32, module_px: i32, quiet: i32, code: &QrModules) {
        if module_px <= 0 {
            return;
        }
        let (x, y, px, quiet) = (
            i64::from(x),
            i64::from(y),
            i64::from(module_px),
            i64::from(quiet),
        );
        let size = code.size() as i64;
        let side = (size + 2 * quiet) * px;
        self.fill(x, y, side, side, Op::Set(Color::White));
        for row in 0..code.size() {
            for column in 0..code.size() {
                if code.is_dark(column, row) {
                    let (cx, cy) = (column as i64 + quiet, row as i64 + quiet);
                    self.fill(x + cx * px, y + cy * px, px, px, Op::Set(Color::Black));
                }
            }
        }
    }

    /// Swaps ink and paper inside the box.
    pub fn invert_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.fill(x.into(), y.into(), w.into(), h.into(), Op::Flip);
    }

    /// Swaps ink and paper on the whole frame (the theme's `INVERT`).
    pub fn invert_all(&mut self) {
        for byte in self.frame.as_bytes_mut() {
            *byte = !*byte;
        }
    }
}

/// The offset of line `k` (0 at the apex) across a base of `base` pixels and its width, for a
/// triangle `length` pixels from apex to base.
fn triangle_line(k: i64, length: i64, base: i64) -> (i64, i64) {
    let share =
        (i128::from(2 * k + 1) * i128::from(base) + i128::from(length)) / (2 * i128::from(length));
    let mut width = (share as i64).clamp(1, base);
    if (base - width) % 2 != 0 {
        width += 1;
    }
    ((base - width) / 2, width)
}

/// The geometry of a pill: two half circles of diameter `h` joined by a straight part, tested at
/// pixel centres in doubled coordinates (so the centres of an even height are integers).
struct PillShape {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl PillShape {
    fn contains(&self, px: i64, py: i64) -> bool {
        if px < self.x || py < self.y || px >= self.x + self.w || py >= self.y + self.h {
            return false;
        }
        let left = 2 * self.x + self.h - 1;
        let right = (2 * (self.x + self.w - 1) - (self.h - 1)).max(left);
        let (px2, py2) = (
            i128::from(2 * px),
            i128::from(2 * py - (2 * self.y + self.h - 1)),
        );
        let dx = if 2 * px < left {
            px2 - i128::from(left)
        } else if 2 * px > right {
            px2 - i128::from(right)
        } else {
            0
        };
        let radius = i128::from(self.h);
        dx * dx + py2 * py2 <= radius * radius
    }

    fn is_edge(&self, px: i64, py: i64) -> bool {
        [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .any(|(dx, dy)| !self.contains(px + dx, py + dy))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::font::{self, FALLBACK};
    use crate::icons::Icon;

    fn frame_of(draw: impl FnOnce(&mut Canvas<'_>)) -> Frame {
        let mut frame = Frame::white();
        draw(&mut Canvas::new(&mut frame));
        frame
    }

    fn ink_pixels(frame: &Frame) -> Vec<(usize, usize)> {
        (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .filter(|&(x, y)| frame.get(x, y) == Color::Black)
            .collect()
    }

    fn art(frame: &Frame, x: usize, y: usize, w: usize, h: usize) -> Vec<String> {
        (y..y + h)
            .map(|row| {
                (x..x + w)
                    .map(|col| match frame.get(col, row) {
                        Color::Black => '#',
                        Color::White => '.',
                    })
                    .collect()
            })
            .collect()
    }

    fn black_frame() -> Frame {
        let mut frame = Frame::white();
        frame.fill(Color::Black);
        frame
    }

    /// The naive per-pixel fill that the byte masks must equal.
    fn oracle_fill(frame: &mut Frame, x: i32, y: i32, w: i32, h: i32, color: Color) {
        for py in 0..HEIGHT as i32 {
            for px in 0..WIDTH as i32 {
                if px >= x && py >= y && px < x + w && py < y + h {
                    frame.set(px as usize, py as usize, color);
                }
            }
        }
    }

    #[test]
    fn a_three_by_three_rect_sets_exactly_nine_pixels() {
        let frame = frame_of(|c| c.fill_rect(10, 20, 3, 3, Color::Black));
        let expected: Vec<_> = (20..23)
            .flat_map(|y| (10..13).map(move |x| (x, y)))
            .collect();
        assert_eq!(ink_pixels(&frame), expected);
    }

    #[test]
    fn a_rect_crossing_a_byte_boundary_keeps_its_neighbours() {
        let mut frame = black_frame();
        Canvas::new(&mut frame).fill_rect(6, 4, 12, 2, Color::White);
        assert_eq!(
            art(&frame, 4, 3, 16, 4),
            [
                "################",
                "##............##",
                "##............##",
                "################"
            ]
        );
    }

    #[test]
    fn the_outline_is_one_pixel_inside_the_bounds() {
        let frame = frame_of(|c| c.outline_rect(2, 3, 5, 4));
        assert_eq!(
            art(&frame, 1, 2, 7, 6),
            [".......", ".#####.", ".#...#.", ".#...#.", ".#####.", "......."]
        );
        let single = frame_of(|c| c.outline_rect(5, 5, 1, 3));
        assert_eq!(ink_pixels(&single), [(5, 5), (5, 6), (5, 7)]);
    }

    #[test]
    fn a_rect_clips_at_every_edge() {
        for (x, y) in [
            (-3, 10),
            (198, 10),
            (10, -3),
            (10, 198),
            (-5, -5),
            (197, 197),
        ] {
            let frame = frame_of(|c| c.fill_rect(x, y, 5, 5, Color::Black));
            let mut oracle = Frame::white();
            oracle_fill(&mut oracle, x, y, 5, 5, Color::Black);
            assert_eq!(frame, oracle, "{x},{y}");
        }
        let all = frame_of(|c| c.fill_rect(-50, -50, 400, 400, Color::Black));
        assert_eq!(all, black_frame());
    }

    #[test]
    fn empty_and_negative_boxes_draw_nothing() {
        let frame = frame_of(|c| {
            c.fill_rect(10, 10, 0, 5, Color::Black);
            c.fill_rect(10, 10, 5, -2, Color::Black);
            c.outline_rect(10, 10, 0, 0);
            c.triangle(10, 10, 0, 5, Dir::Up, Color::Black);
            c.pill(10, 10, 5, 0, true, "");
            c.pattern_rect(10, 10, -4, 4, Pattern::Dots);
            c.hline(10, 10, 0, 1, true);
            c.vline(10, 10, 5, 0, false);
            c.invert_rect(10, 10, 0, 0);
        });
        assert_eq!(frame, Frame::white());
    }

    #[test]
    fn the_hatch_runs_top_left_to_bottom_right_one_pixel_every_four() {
        let frame = frame_of(|c| c.pattern_rect(0, 0, 16, 16, Pattern::Hatch));
        for y in 0..16usize {
            for x in 0..16usize {
                let ink = (x + 16 - y) % 4 == 0;
                assert_eq!(frame.get(x, y) == Color::Black, ink, "{x},{y}");
            }
        }
        assert_eq!(
            art(&frame, 0, 0, 8, 4),
            ["#...#...", ".#...#..", "..#...#.", "...#...#"]
        );
    }

    #[test]
    fn a_hatch_in_a_small_area_has_a_three_pixel_pitch() {
        let frame = frame_of(|c| c.pattern_rect(0, 0, 9, 9, Pattern::Hatch));
        assert_eq!(
            art(&frame, 0, 0, 9, 3),
            ["#..#..#..", ".#..#..#.", "..#..#..#"]
        );
        let thin = frame_of(|c| c.pattern_rect(0, 0, 40, 11, Pattern::Hatch));
        assert_eq!(thin.get(3, 0), Color::Black, "11 px high is still small");
        let big = frame_of(|c| c.pattern_rect(0, 0, 40, 12, Pattern::Hatch));
        assert_eq!(big.get(3, 0), Color::White);
        assert_eq!(big.get(4, 0), Color::Black);
    }

    #[test]
    fn the_phase_is_anchored_to_the_screen_so_neighbours_tile() {
        let joined = frame_of(|c| c.pattern_rect(5, 7, 40, 20, Pattern::Hatch));
        let halves = frame_of(|c| {
            c.pattern_rect(5, 7, 17, 20, Pattern::Hatch);
            c.pattern_rect(22, 7, 23, 20, Pattern::Hatch);
        });
        assert_eq!(joined, halves);
        let moved = frame_of(|c| c.pattern_rect(8, 4, 20, 20, Pattern::Hatch));
        for y in 4..24usize {
            for x in 8..28usize {
                assert_eq!(moved.get(x, y) == Color::Black, (x + 100 - y) % 4 == 0);
            }
        }
        let dots = frame_of(|c| c.pattern_rect(0, 0, 40, 40, Pattern::Dots));
        let dots_apart = frame_of(|c| {
            c.pattern_rect(0, 0, 13, 40, Pattern::Dots);
            c.pattern_rect(13, 0, 27, 40, Pattern::Dots);
        });
        assert_eq!(dots, dots_apart);
    }

    #[test]
    fn dots_sit_on_a_four_by_four_grid() {
        let frame = frame_of(|c| c.pattern_rect(0, 0, 12, 8, Pattern::Dots));
        assert_eq!(
            art(&frame, 0, 0, 12, 8),
            [
                "#...#...#...",
                "............",
                "............",
                "............",
                "#...#...#...",
                "............",
                "............",
                "............",
            ]
        );
    }

    proptest! {
        /// The stepped loop of `pattern_rect` equals the definition per pixel.
        #[test]
        fn a_pattern_rect_equals_the_per_pixel_definition(
            x in -30i32..230, y in -30i32..230, w in -5i32..260, h in -5i32..260,
            dots in any::<bool>(),
        ) {
            let pattern = if dots { Pattern::Dots } else { Pattern::Hatch };
            let pitch = if w.min(h) < HATCH_SMALL_BELOW { HATCH_PITCH_SMALL } else { HATCH_PITCH };
            let actual = frame_of(|c| c.pattern_rect(x, y, w, h, pattern));
            let mut expected = Frame::white();
            for row in 0..HEIGHT as i32 {
                for column in 0..WIDTH as i32 {
                    let inside = (x..x + w).contains(&column) && (y..y + h).contains(&row);
                    let ink = match pattern {
                        Pattern::Hatch => (column - row).rem_euclid(pitch as i32) == 0,
                        Pattern::Dots => column % 4 == 0 && row % 4 == 0,
                    };
                    if inside && ink {
                        expected.set(column as usize, row as usize, Color::Black);
                    }
                }
            }
            prop_assert_eq!(actual, expected);
        }
    }

    #[test]
    fn a_pattern_is_opaque_over_what_was_there() {
        let mut frame = black_frame();
        Canvas::new(&mut frame).pattern_rect(20, 20, 16, 16, Pattern::Dots);
        let ink = ink_pixels(&frame)
            .iter()
            .filter(|&&(x, y)| (20..36).contains(&x) && (20..36).contains(&y))
            .count();
        assert_eq!(ink, 16);
        assert_eq!(frame.get(21, 21), Color::White);
        assert_eq!(frame.get(19, 19), Color::Black);
    }

    #[test]
    fn a_dotted_rule_alternates_and_is_anchored_at_column_zero() {
        let frame = frame_of(|c| c.hline(0, 10, 12, 1, true));
        assert_eq!(art(&frame, 0, 10, 12, 1), ["#.#.#.#.#.#."]);
        let odd_start = frame_of(|c| c.hline(3, 10, 6, 1, true));
        assert_eq!(art(&odd_start, 2, 10, 8, 1), ["..#.#.#."]);
        let solid = frame_of(|c| c.hline(3, 10, 6, 2, false));
        assert_eq!(
            art(&solid, 2, 9, 8, 4),
            ["........", ".######.", ".######.", "........"]
        );
    }

    #[test]
    fn a_vertical_rule_is_a_filled_column() {
        let frame = frame_of(|c| c.vline(48, 18, 182, 1, false));
        assert_eq!(ink_pixels(&frame).len(), 182);
        assert!(ink_pixels(&frame).iter().all(|&(x, y)| x == 48 && y >= 18));
    }

    #[test]
    fn a_dotted_vertical_rule_alternates_and_is_anchored_at_row_zero() {
        let frame = frame_of(|c| c.vline(197, 0, 8, 2, true));
        assert_eq!(
            art(&frame, 196, 0, 4, 8),
            [".##.", "....", ".##.", "....", ".##.", "....", ".##.", "...."]
        );
        let odd_start = frame_of(|c| c.vline(10, 3, 5, 1, true));
        assert_eq!(
            art(&odd_start, 10, 2, 1, 7),
            [".", ".", "#", ".", "#", ".", "."]
        );
        let nothing = frame_of(|c| c.vline(10, 3, 5, 0, true));
        assert!(ink_pixels(&nothing).is_empty());
    }

    #[test]
    fn triangles_point_in_four_directions() {
        let draw = |dir, w, h| frame_of(|c| c.triangle(1, 1, w, h, dir, Color::Black));
        assert_eq!(
            art(&draw(Dir::Up, 8, 5), 0, 0, 10, 7),
            [
                "..........",
                "....##....",
                "....##....",
                "...####...",
                "..######..",
                ".########.",
                ".........."
            ]
        );
        assert_eq!(
            art(&draw(Dir::Down, 8, 5), 0, 0, 10, 7),
            [
                "..........",
                ".########.",
                "..######..",
                "...####...",
                "....##....",
                "....##....",
                ".........."
            ]
        );
        assert_eq!(
            art(&draw(Dir::Right, 5, 8), 0, 0, 7, 10),
            [
                ".......", ".#.....", ".##....", ".###...", ".#####.", ".#####.", ".###...",
                ".##....", ".#.....", ".......",
            ]
        );
        assert_eq!(
            art(&draw(Dir::Left, 5, 8), 0, 0, 7, 10),
            [
                ".......", ".....#.", "....##.", "...###.", ".#####.", ".#####.", "...###.",
                "....##.", ".....#.", ".......",
            ]
        );
    }

    #[test]
    fn triangles_are_symmetric_and_clip() {
        for (w, h) in [(8, 5), (9, 5), (5, 8), (5, 9), (3, 3), (1, 1), (2, 7)] {
            for dir in [Dir::Up, Dir::Down] {
                let frame = frame_of(|c| c.triangle(10, 10, w, h, dir, Color::Black));
                for y in 10..10 + h as usize {
                    for x in 0..w as usize {
                        let mirror = w as usize - 1 - x;
                        assert_eq!(
                            frame.get(10 + x, y),
                            frame.get(10 + mirror, y),
                            "{w}x{h} {dir:?}"
                        );
                    }
                }
            }
        }
        for dir in [Dir::Up, Dir::Down, Dir::Left, Dir::Right] {
            let draw = |c: &mut Canvas<'_>, x, y| c.triangle(x, y, 8, 8, dir, Color::Black);
            assert_clips_like_a_shifted_copy(draw, (20, 100), (-24, 0));
            assert_clips_like_a_shifted_copy(draw, (100, 100), (96, 0));
            assert_clips_like_a_shifted_copy(draw, (100, 20), (0, -24));
            assert_clips_like_a_shifted_copy(draw, (100, 100), (0, 96));
        }
    }

    #[test]
    fn the_gesture_glyphs_have_the_designed_shapes() {
        let draw = |kind| frame_of(|c| c.glyph(1, 1, kind, Color::Black));
        assert_eq!(
            art(&draw(GestureGlyph::Short), 0, 0, 5, 5),
            [".....", ".###.", ".###.", ".###.", "....."]
        );
        assert_eq!(
            art(&draw(GestureGlyph::Long), 0, 1, 10, 3),
            [".########.", ".########.", ".########."]
        );
        let pointer = draw(GestureGlyph::Pointer);
        assert_eq!(
            pointer,
            frame_of(|c| c.triangle(1, 1, 8, 5, Dir::Up, Color::Black))
        );
        let paper = {
            let mut frame = black_frame();
            Canvas::new(&mut frame).glyph(1, 1, GestureGlyph::Short, Color::White);
            frame
        };
        assert_eq!(paper.get(2, 2), Color::White);
        assert_eq!(paper.get(0, 0), Color::Black);
    }

    #[test]
    fn a_filled_pill_has_round_caps_and_paper_text() {
        let frame = frame_of(|c| c.pill(2, 2, 30, 11, true, "OK"));
        let rows = art(&frame, 2, 2, 30, 11);
        assert_eq!(rows[0], "...########################...");
        assert_eq!(rows[1], "..##########################..");
        for (y, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), 30);
            if !(3..=7).contains(&y) {
                assert_eq!(rows[10 - y], *row, "top and bottom mirror at {y}");
                let reversed: String = row.chars().rev().collect();
                assert_eq!(reversed, *row, "left and right mirror at {y}");
            }
        }
        let text_rows: Vec<_> = (0..11).filter(|&y| rows[y][8..22].contains('.')).collect();
        assert_eq!(
            text_rows,
            [3, 4, 5, 6, 7],
            "LABEL capitals: 5 rows centred in 11"
        );
        assert_eq!(frame.get(2, 2), Color::White);
        assert_eq!(frame.get(2 + 29, 2 + 10), Color::White);
    }

    #[test]
    fn an_outline_pill_is_one_pixel_wide_with_ink_text() {
        let frame = frame_of(|c| c.pill(2, 16, 30, 11, false, "OK"));
        let rows = art(&frame, 2, 16, 30, 11);
        assert_eq!(rows[0], "...########################...");
        assert!(rows[5].chars().filter(|&c| c == '#').count() >= 2);
        assert!(rows[5].starts_with('#') && rows[5].ends_with('#'));
        for row in [1usize, 2, 8, 9] {
            assert!(
                rows[row][7..23].chars().all(|c| c == '.'),
                "row {row}: {}",
                rows[row]
            );
        }
        let text_rows: Vec<_> = (1..10).filter(|&y| rows[y][7..23].contains('#')).collect();
        assert_eq!(text_rows, [3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_small_pill_still_rounds_its_corners() {
        let flat = frame_of(|c| c.pill(0, 0, 14, 6, true, ""));
        assert_eq!(
            art(&flat, 0, 0, 14, 6),
            [
                ".############.",
                "##############",
                "##############",
                "##############",
                "##############",
                ".############.",
            ]
        );
    }

    fn glyph_ink(face: Face, c: char, left: i32, top: i32) -> Vec<(usize, usize)> {
        let table = face.table();
        let glyph = table.glyph(c).expect("glyph");
        let mut found = Vec::new();
        for gy in 0..glyph.h {
            for gx in 0..glyph.w {
                if table.pixel(glyph, gx, gy) {
                    let x = left + i32::from(glyph.bearing_x) + i32::from(gx);
                    let y = top + i32::from(glyph.bearing_y) + i32::from(gy);
                    found.push((x as usize, y as usize));
                }
            }
        }
        found.sort_by_key(|&(x, y)| (y, x));
        found
    }

    #[test]
    fn a_character_is_drawn_exactly_as_its_table_bits() {
        for face in Face::ALL {
            let frame = frame_of(|c| c.text((10, 20), 150, Align::Left, face, "3", false));
            assert_eq!(
                ink_pixels(&frame).len(),
                glyph_ink(face, '3', 10, 20).len(),
                "{face:?}"
            );
            let mut drawn = ink_pixels(&frame);
            drawn.sort_by_key(|&(x, y)| (y, x));
            assert_eq!(drawn, glyph_ink(face, '3', 10, 20), "{face:?}");
        }
    }

    #[test]
    fn the_pen_advances_by_advance_plus_tracking() {
        let face = Face::Display;
        let table = face.table();
        let frame = frame_of(|c| c.text((4, 4), 190, Align::Left, face, "30", false));
        let pen = i32::from(table.glyph('3').expect("3").advance) + table.tracking;
        let mut expected = glyph_ink(face, '3', 4, 4);
        expected.extend(glyph_ink(face, '0', 4 + pen, 4));
        expected.sort_by_key(|&(x, y)| (y, x));
        let mut drawn = ink_pixels(&frame);
        drawn.sort_by_key(|&(x, y)| (y, x));
        assert_eq!(drawn, expected);
    }

    #[test]
    fn text_aligns_by_its_measured_width() {
        let used = font::measure(Face::Title, "Oct 22");
        let (x, w) = (20, 120);
        let right = frame_of(|c| c.text((x, 5), w, Align::Right, Face::Title, "Oct 22", false));
        assert_eq!(
            right,
            frame_of(|c| c.text(
                (x + w - used, 5),
                0,
                Align::Left,
                Face::Title,
                "Oct 22",
                false
            ))
        );
        let centre = frame_of(|c| c.text((x, 5), w, Align::Center, Face::Title, "Oct 22", false));
        assert_eq!(
            centre,
            frame_of(|c| c.text(
                (x + (w - used) / 2, 5),
                0,
                Align::Left,
                Face::Title,
                "Oct 22",
                false
            ))
        );
        let left = frame_of(|c| c.text((x, 5), w, Align::Left, Face::Title, "Oct 22", false));
        let first = ink_pixels(&left).iter().map(|&(x, _)| x).min().unwrap_or(0);
        let a = i32::from(Face::Title.table().glyph('O').expect("O").bearing_x);
        assert_eq!(first as i32, x + a);
    }

    const MARQUEE_TEXT: &str = "Take the old television set to the tip";

    #[test]
    fn a_marquee_at_rest_draws_what_a_cut_line_draws() {
        let face = Face::Row;
        let cut = frame_of(|c| {
            c.text(
                (20, 10),
                120,
                Align::Left,
                face,
                &font::fit_words(face, MARQUEE_TEXT, 120),
                false,
            );
        });
        let rest = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, 0, None));
        assert_eq!(rest, cut);
        assert!(!ink_pixels(&rest).is_empty());
    }

    #[test]
    fn a_scrolled_marquee_is_the_whole_text_moved_left_and_clipped_at_its_box() {
        let face = Face::Row;
        let whole =
            frame_of(|c| c.text((20 - 33, 10), 400, Align::Left, face, MARQUEE_TEXT, false));
        let moved = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, 33, None));
        let inside: Vec<_> = ink_pixels(&whole)
            .into_iter()
            .filter(|&(x, _)| (20..140).contains(&x))
            .collect();
        assert_eq!(
            ink_pixels(&moved),
            inside,
            "the part of the whole text in the box"
        );
        assert!(!inside.is_empty());
    }

    #[test]
    fn the_end_of_the_text_is_in_the_box_at_the_last_offset() {
        let face = Face::Row;
        let excess = font::measure(face, MARQUEE_TEXT) - 120;
        let end = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, excess, None));
        let last = ink_pixels(&end).iter().map(|&(x, _)| x).max().expect("ink");
        assert!(
            (135..140).contains(&last),
            "the last glyph ends at the box's edge: {last}"
        );
    }

    #[test]
    fn a_strike_runs_through_what_is_shown() {
        let face = Face::Row;
        let plain = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, 33, None));
        let struck = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, 33, Some(15)));
        let extra: Vec<_> = ink_pixels(&struck)
            .into_iter()
            .filter(|p| !ink_pixels(&plain).contains(p))
            .collect();
        assert!(extra.iter().all(|&(_, y)| y == 15));
        assert!(extra.iter().all(|&(x, _)| (20..140).contains(&x)));
        assert!(extra.len() > 50, "most of the 120 px");
        let rest = frame_of(|c| c.marquee((20, 10), 120, face, MARQUEE_TEXT, 0, Some(15)));
        let at_rest: Vec<_> = ink_pixels(&rest)
            .into_iter()
            .filter(|&(_, y)| y == 15)
            .collect();
        let shown = font::measure(face, &font::fit_words(face, MARQUEE_TEXT, 120));
        assert!(
            at_rest.len() >= shown as usize,
            "through the cut text at rest too"
        );
    }

    #[test]
    fn inverted_text_is_paper_on_an_ink_box_of_the_text_size() {
        let face = Face::Row;
        let used = font::measure(face, "Memo");
        let lines = face.metrics().line_height;
        let frame = frame_of(|c| c.text((10, 10), 100, Align::Left, face, "Memo", true));
        let normal = frame_of(|c| c.text((10, 10), 100, Align::Left, face, "Memo", false));
        let ink = ink_pixels(&frame).len();
        assert_eq!(ink + ink_pixels(&normal).len(), (used * lines) as usize);
        assert_eq!(frame.get(10, 10), Color::Black);
        assert_eq!(frame.get(9, 10), Color::White);
        assert_eq!(frame.get(10 + used as usize, 10), Color::White);
        assert_eq!(frame.get(10, 10 + lines as usize), Color::White);
    }

    #[test]
    fn a_missing_character_is_drawn_as_the_fallback_and_a_space_as_nothing() {
        let draw = |text| frame_of(|c| c.text((3, 3), 100, Align::Left, Face::Body, text, false));
        let question = FALLBACK.to_string();
        assert_eq!(draw("\u{e6}"), draw(&question));
        assert_eq!(draw("   "), Frame::white());
        assert_eq!(draw(""), Frame::white());
    }

    /// What a clipped drawing shows is the part of the unclipped drawing on the screen.
    fn assert_clips_like_a_shifted_copy(
        draw: impl Fn(&mut Canvas<'_>, i32, i32),
        (home_x, home_y): (i32, i32),
        (dx, dy): (i32, i32),
    ) {
        let whole = frame_of(|c| draw(c, home_x, home_y));
        let clipped = frame_of(|c| draw(c, home_x + dx, home_y + dy));
        assert!(!ink_pixels(&clipped).is_empty());
        for y in 0..HEIGHT as i32 {
            for x in 0..WIDTH as i32 {
                let (sx, sy) = (x - dx, y - dy);
                let source = if (0..WIDTH as i32).contains(&sx) && (0..HEIGHT as i32).contains(&sy)
                {
                    whole.get(sx as usize, sy as usize)
                } else {
                    Color::White
                };
                assert_eq!(clipped.get(x as usize, y as usize), source, "{x},{y}");
            }
        }
    }

    #[test]
    fn text_clips_at_the_edges() {
        let draw = |c: &mut Canvas<'_>, x, y| {
            c.text((x, y), 80, Align::Left, Face::Title, "Hello", false);
        };
        assert_clips_like_a_shifted_copy(draw, (40, 100), (-50, 0));
        assert_clips_like_a_shifted_copy(draw, (100, 100), (90, 0));
        assert_clips_like_a_shifted_copy(draw, (40, 40), (0, -45));
        assert_clips_like_a_shifted_copy(draw, (40, 100), (0, 92));
        let out = frame_of(|c| c.text((300, 20), 60, Align::Left, Face::Title, "Hello", false));
        assert_eq!(out, Frame::white());
    }

    #[test]
    fn an_icon_blits_like_the_frame_does_and_a_bad_size_is_an_error() {
        let bitmap = Icon::NoEntry.bitmap();
        let drawn = frame_of(|c| assert!(c.blit(20, 30, &bitmap, Color::Black).is_ok()));
        let mut expected = Frame::white();
        assert!(expected
            .blit_1bpp(
                20,
                30,
                bitmap.width,
                bitmap.height,
                bitmap.bits,
                Color::Black
            )
            .is_ok());
        assert_eq!(drawn, expected);
        assert!(!ink_pixels(&drawn).is_empty());
        let bad = Bitmap {
            width: 16,
            height: 16,
            bits: &[0u8; 3],
        };
        let mut frame = Frame::white();
        let err = Canvas::new(&mut frame).blit(0, 0, &bad, Color::Black);
        assert_eq!(
            err,
            Err(BitmapSizeError {
                expected: 32,
                actual: 3
            })
        );
    }

    #[test]
    fn qr_modules_paint_the_quiet_zone_and_the_dark_squares() {
        let code = crate::qr::encode("ABCDE").expect("short text");
        let mut frame = black_frame();
        Canvas::new(&mut frame).modules(10, 20, 3, 2, &code);
        let side = (code.size() as i32 + 4) * 3;
        assert_eq!(frame.get(10, 20), Color::White);
        assert_eq!(
            frame.get(10 + side as usize - 1, 20 + side as usize - 1),
            Color::White
        );
        assert_eq!(frame.get(9, 20), Color::Black);
        assert_eq!(frame.get(10, 20 + side as usize), Color::Black);
        for row in 0..code.size() {
            for column in 0..code.size() {
                let (x, y) = (10 + (column + 2) * 3, 20 + (row + 2) * 3);
                let expected = if code.is_dark(column, row) {
                    Color::Black
                } else {
                    Color::White
                };
                assert_eq!(frame.get(x + 1, y + 1), expected, "{column},{row}");
                assert_eq!(frame.get(x, y), expected);
                assert_eq!(frame.get(x + 2, y + 2), expected);
            }
        }
        let mut clipped = black_frame();
        Canvas::new(&mut clipped).modules(-9, 190, 4, 2, &code);
        Canvas::new(&mut clipped).modules(0, 0, 0, 2, &code);
    }

    #[test]
    fn inverting_a_region_swaps_it_and_twice_is_the_identity() {
        let base = frame_of(|c| {
            c.pattern_rect(0, 0, 200, 200, Pattern::Hatch);
            c.fill_rect(30, 30, 20, 20, Color::Black);
        });
        let mut frame = base.clone();
        Canvas::new(&mut frame).invert_rect(27, 28, 70, 13);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let inside = (27..97).contains(&x) && (28..41).contains(&y);
                assert_eq!(frame.get(x, y) != base.get(x, y), inside, "{x},{y}");
            }
        }
        Canvas::new(&mut frame).invert_rect(27, 28, 70, 13);
        assert_eq!(frame, base);
        Canvas::new(&mut frame).invert_all();
        assert_ne!(frame, base);
        Canvas::new(&mut frame).invert_all();
        assert_eq!(frame, base);
        let mut white = Frame::white();
        Canvas::new(&mut white).invert_all();
        assert_eq!(white, black_frame());
    }

    proptest! {
        #[test]
        fn fills_equal_the_per_pixel_oracle(
            x in -60i32..260, y in -60i32..260, w in -10i32..300, h in -10i32..300, black in any::<bool>()
        ) {
            let color = if black { Color::Black } else { Color::White };
            let mut base = Frame::white();
            for (i, byte) in base.as_bytes_mut().iter_mut().enumerate() {
                *byte = (i * 37 % 251) as u8;
            }
            let mut drawn = base.clone();
            Canvas::new(&mut drawn).fill_rect(x, y, w, h, color);
            let mut expected = base;
            oracle_fill(&mut expected, x, y, w, h, color);
            prop_assert_eq!(drawn, expected);
        }

        #[test]
        fn inverting_twice_is_the_identity(x in -60i32..260, y in -60i32..260, w in -10i32..300, h in -10i32..300) {
            let base = frame_of(|c| c.pattern_rect(0, 0, 200, 200, Pattern::Hatch));
            let mut frame = base.clone();
            let mut canvas = Canvas::new(&mut frame);
            canvas.invert_rect(x, y, w, h);
            canvas.invert_rect(x, y, w, h);
            prop_assert_eq!(frame, base);
        }

        #[test]
        fn no_primitive_panics_on_any_coordinates(
            x in any::<i32>(), y in any::<i32>(), w in any::<i32>(), h in any::<i32>(),
            thickness in any::<i32>(), dotted in any::<bool>(),
            dir in prop::sample::select(vec![Dir::Up, Dir::Down, Dir::Left, Dir::Right]),
            face in prop::sample::select(Face::ALL.to_vec()),
            align in prop::sample::select(vec![Align::Left, Align::Center, Align::Right]),
            text in "\\PC{0,12}", invert in any::<bool>(),
        ) {
            let mut frame = Frame::white();
            let mut canvas = Canvas::new(&mut frame);
            canvas.put(x, y, Color::Black);
            canvas.fill_rect(x, y, w, h, Color::Black);
            canvas.outline_rect(x, y, w, h);
            canvas.pattern_rect(x, y, w, h, Pattern::Hatch);
            canvas.pattern_rect(x, y, w, h, Pattern::Dots);
            canvas.hline(x, y, w, thickness, dotted);
            canvas.vline(x, y, h, thickness, dotted);
            canvas.triangle(x, y, w, h, dir, Color::Black);
            canvas.pill(x, y, w, h, dotted, &text);
            canvas.glyph(x, y, GestureGlyph::Long, Color::White);
            canvas.vtext(x, y, h, face, &text);
            canvas.text((x, y), w, align, face, &text, invert);
            canvas.invert_rect(x, y, w, h);
            let code = crate::qr::encode("x").expect("short text");
            canvas.modules(x, y, w, h, &code);
            let bitmap = Icon::Pause.bitmap();
            prop_assert!(canvas.blit(x, y, &bitmap, Color::Black).is_ok());
        }

        #[test]
        /// Both parts and the whole are at least 12 px wide, so all use the same pitch.
        fn a_pattern_depends_only_on_the_screen_position(
            x in 0i32..120, y in 0i32..120, w in 36i32..80, h in 12i32..80, split in 12i32..24
        ) {
            let joined = frame_of(|c| c.pattern_rect(x, y, w, h, Pattern::Hatch));
            let parts = frame_of(|c| {
                c.pattern_rect(x, y, split, h, Pattern::Hatch);
                c.pattern_rect(x + split, y, w - split, h, Pattern::Hatch);
            });
            prop_assert_eq!(joined, parts);
        }
    }
}
