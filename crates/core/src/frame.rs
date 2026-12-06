// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The 200×200 one-bit frame handed to the panel.
//!
//! The byte layout is the panel's: 25 bytes per row, rows top to bottom, bit 7 is the leftmost
//! pixel of a byte, 1 is white. 200 is a multiple of 8, so every bit belongs to a pixel and any
//! byte pattern is a valid frame.

use std::fmt;

pub const WIDTH: usize = 200;
pub const HEIGHT: usize = 200;
pub const ROW_BYTES: usize = WIDTH / 8;
pub const FRAME_BYTES: usize = ROW_BYTES * HEIGHT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    Black,
    White,
}

/// A clockwise turn of the whole frame; the board needs none (`ROTATION` 0), the type keeps
/// that choice in one constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rotation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    /// `None` unless `degrees` is 0, 90, 180 or 270.
    pub const fn from_degrees(degrees: u16) -> Option<Rotation> {
        match degrees {
            0 => Some(Rotation::Deg0),
            90 => Some(Rotation::Deg90),
            180 => Some(Rotation::Deg180),
            270 => Some(Rotation::Deg270),
            _ => None,
        }
    }
}

/// An inclusive range of frame rows: the window of a partial refresh, which the panel driver maps
/// to its RAM Y range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowRange {
    pub first: usize,
    pub last: usize,
}

impl RowRange {
    /// Every row of the frame.
    pub const ALL: RowRange = RowRange {
        first: 0,
        last: HEIGHT - 1,
    };

    pub const fn height(&self) -> usize {
        self.last - self.first + 1
    }

    pub const fn contains(&self, row: usize) -> bool {
        self.first <= row && row <= self.last
    }

    /// The same rows after a half turn of the frame (row `y` becomes `HEIGHT - 1 - y`): how the
    /// panel driver maps a window onto the rotated plane it uploads.
    pub const fn mirrored(&self) -> RowRange {
        RowRange {
            first: HEIGHT - 1 - self.last,
            last: HEIGHT - 1 - self.first,
        }
    }
}

/// The bitmap passed to [`Frame::blit_1bpp`] does not hold `ceil(width / 8) * height` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitmapSizeError {
    pub expected: usize,
    pub actual: usize,
}

impl fmt::Display for BitmapSizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bitmap has {} bytes, its size needs {}",
            self.actual, self.expected
        )
    }
}

impl std::error::Error for BitmapSizeError {}

/// Every byte with its bits in reverse order (bit 7 leftmost becomes bit 0).
const BIT_REVERSED: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = (i as u8).reverse_bits();
        i += 1;
    }
    table
};

#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; FRAME_BYTES],
}

impl Frame {
    pub const fn white() -> Frame {
        Frame {
            bytes: [0xFF; FRAME_BYTES],
        }
    }

    pub const fn as_bytes(&self) -> &[u8; FRAME_BYTES] {
        &self.bytes
    }

    pub fn as_bytes_mut(&mut self) -> &mut [u8; FRAME_BYTES] {
        &mut self.bytes
    }

    pub fn fill(&mut self, color: Color) {
        self.bytes.fill(match color {
            Color::White => 0xFF,
            Color::Black => 0x00,
        });
    }

    /// The pixel at column `x`, row `y`; outside the frame reads as white.
    pub fn get(&self, x: usize, y: usize) -> Color {
        if x >= WIDTH || y >= HEIGHT {
            return Color::White;
        }
        if self.bytes[y * ROW_BYTES + x / 8] & (0x80 >> (x % 8)) != 0 {
            Color::White
        } else {
            Color::Black
        }
    }

    /// Sets a pixel; outside the frame nothing happens (clipping).
    pub fn set(&mut self, x: usize, y: usize, color: Color) {
        if x >= WIDTH || y >= HEIGHT {
            return;
        }
        let byte = &mut self.bytes[y * ROW_BYTES + x / 8];
        let bit = 0x80 >> (x % 8);
        match color {
            Color::White => *byte |= bit,
            Color::Black => *byte &= !bit,
        }
    }

    /// The frame turned clockwise. The half turn, which the board needs (the panel is mounted
    /// upside down), is the byte loop of [`Frame::rotated_half_turn`]; the quarter
    /// turns go pixel by pixel.
    pub fn rotated(&self, rotation: Rotation) -> Frame {
        match rotation {
            Rotation::Deg0 => self.clone(),
            Rotation::Deg180 => self.rotated_half_turn(),
            Rotation::Deg90 | Rotation::Deg270 => self.rotated_per_pixel(rotation),
        }
    }

    /// The half turn as the panel driver does it before every upload: the rows
    /// in reverse order, the bytes of each row in reverse order, the bits of each byte through
    /// a 256-entry table; 5 000 table lookups and no per-pixel work.
    pub fn rotated_half_turn(&self) -> Frame {
        let mut out = Frame::white();
        self.rotate_half_turn_into(&mut out);
        out
    }

    /// The half turn written into `out`, for callers whose frames live on the heap (the `ui`
    /// thread and the panel driver never move a 5 000-byte frame by value).
    pub fn rotate_half_turn_into(&self, out: &mut Frame) {
        let rows_in = self.bytes.chunks_exact(ROW_BYTES);
        let rows_out = out.bytes.chunks_exact_mut(ROW_BYTES).rev();
        for (src, dst) in rows_in.zip(rows_out) {
            for (s, d) in src.iter().rev().zip(dst) {
                *d = BIT_REVERSED[usize::from(*s)];
            }
        }
    }

    /// The rows in which `self` and `other` differ, from the first to the last one that does:
    /// the upload window of a partial refresh, and `None` for equal frames,
    /// which are not shown again. Compares 25-byte rows.
    pub fn changed_rows(&self, other: &Frame) -> Option<RowRange> {
        let mut rows = self
            .bytes
            .chunks_exact(ROW_BYTES)
            .zip(other.bytes.chunks_exact(ROW_BYTES))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(y, _)| y);
        let first = rows.next()?;
        let last = rows.next_back().unwrap_or(first);
        Some(RowRange { first, last })
    }

    /// Any rotation, pixel by pixel: the oracle of the byte loop and the quarter turns.
    fn rotated_per_pixel(&self, rotation: Rotation) -> Frame {
        if rotation == Rotation::Deg0 {
            return self.clone();
        }
        let mut out = Frame::white();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (nx, ny) = match rotation {
                    Rotation::Deg0 => (x, y),
                    Rotation::Deg90 => (HEIGHT - 1 - y, x),
                    Rotation::Deg180 => (WIDTH - 1 - x, HEIGHT - 1 - y),
                    Rotation::Deg270 => (y, WIDTH - 1 - x),
                };
                out.set(nx, ny, self.get(x, y));
            }
        }
        out
    }

    /// Draws a one-bit bitmap with its top-left corner at (`x`, `y`), which may lie partly or fully
    /// outside the frame (the outside is clipped).
    ///
    /// `bits` holds `height` rows of `ceil(width / 8)` bytes, bit 7 leftmost. Set bits are painted
    /// in `ink`; clear bits are transparent and leave the frame as it is. Icons are therefore drawn
    /// with `Color::Black` on a light background and `Color::White` on an inverted one.
    pub fn blit_1bpp(
        &mut self,
        x: i32,
        y: i32,
        width: usize,
        height: usize,
        bits: &[u8],
        ink: Color,
    ) -> Result<(), BitmapSizeError> {
        let stride = width.div_ceil(8);
        let expected = stride * height;
        if bits.len() != expected {
            return Err(BitmapSizeError {
                expected,
                actual: bits.len(),
            });
        }
        for row in 0..height {
            for col in 0..width {
                if bits[row * stride + col / 8] & (0x80 >> (col % 8)) == 0 {
                    continue;
                }
                let (px, py) = (i64::from(x) + col as i64, i64::from(y) + row as i64);
                if let (Ok(px), Ok(py)) = (usize::try_from(px), usize::try_from(py)) {
                    self.set(px, py, ink);
                }
            }
        }
        Ok(())
    }
}

impl Default for Frame {
    fn default() -> Self {
        Frame::white()
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let white = self
            .bytes
            .iter()
            .map(|b| b.count_ones() as usize)
            .sum::<usize>();
        write!(f, "Frame({WIDTH}x{HEIGHT}, {white} white pixels)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use Color::{Black, White};

    const ROTATIONS: [Rotation; 4] = [
        Rotation::Deg0,
        Rotation::Deg90,
        Rotation::Deg180,
        Rotation::Deg270,
    ];

    fn frame_from(bytes: Vec<u8>) -> Frame {
        let mut f = Frame::white();
        f.as_bytes_mut().copy_from_slice(&bytes);
        f
    }

    fn black_pixels(f: &Frame) -> Vec<(usize, usize)> {
        (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .filter(|&(x, y)| f.get(x, y) == Black)
            .collect()
    }

    #[test]
    fn layout_is_25_bytes_per_row() {
        assert_eq!((ROW_BYTES, FRAME_BYTES), (25, 5000));
        assert_eq!(Frame::white().as_bytes().len(), FRAME_BYTES);
        assert!(Frame::default().as_bytes().iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn debug_does_not_dump_the_bytes() {
        assert_eq!(
            format!("{:?}", Frame::white()),
            "Frame(200x200, 40000 white pixels)"
        );
    }

    #[test]
    fn pixels_sit_where_the_panel_expects_them() {
        let cases = [
            ((0, 0), 0, 0x80),
            ((7, 0), 0, 0x01),
            ((8, 0), 1, 0x80),
            ((199, 0), 24, 0x01),
            ((0, 1), 25, 0x80),
            ((3, 2), 50, 0x10),
            ((199, 199), 4999, 0x01),
        ];
        for ((x, y), byte, bit) in cases {
            let mut f = Frame::white();
            f.set(x, y, Black);
            assert_eq!(f.as_bytes()[byte], !bit, "({x}, {y})");
            assert_eq!(
                f.as_bytes().iter().filter(|&&b| b != 0xFF).count(),
                1,
                "({x}, {y})"
            );
        }
    }

    #[test]
    fn set_and_get_round_trip_and_clip() {
        let mut f = Frame::white();
        f.set(10, 20, Black);
        assert_eq!(
            (f.get(10, 20), f.get(11, 20), f.get(10, 21)),
            (Black, White, White)
        );
        f.set(10, 20, White);
        assert_eq!(f, Frame::white());
        let before = f.clone();
        f.set(200, 0, Black);
        f.set(0, 200, Black);
        f.set(usize::MAX, usize::MAX, Black);
        assert_eq!(f, before);
        assert_eq!((f.get(200, 0), f.get(0, 200)), (White, White));
    }

    #[test]
    fn fill_and_equality() {
        let mut a = Frame::white();
        let mut b = Frame::white();
        assert_eq!(a, b);
        a.set(5, 5, Black);
        assert_ne!(a, b);
        b.set(5, 5, Black);
        assert_eq!(a, b);
        a.fill(Black);
        assert!(a.as_bytes().iter().all(|&v| v == 0));
        a.fill(White);
        assert_eq!(a, Frame::white());
    }

    #[test]
    fn rotation_moves_the_corners_clockwise() {
        let mut f = Frame::white();
        f.set(0, 0, Black);
        for (rotation, expected) in [
            (Rotation::Deg0, (0, 0)),
            (Rotation::Deg90, (199, 0)),
            (Rotation::Deg180, (199, 199)),
            (Rotation::Deg270, (0, 199)),
        ] {
            assert_eq!(
                black_pixels(&f.rotated(rotation)),
                [expected],
                "{rotation:?}"
            );
        }
        let mut f = Frame::white();
        f.set(3, 10, Black);
        assert_eq!(black_pixels(&f.rotated(Rotation::Deg90)), [(189, 3)]);
        assert_eq!(black_pixels(&f.rotated(Rotation::Deg180)), [(196, 189)]);
        assert_eq!(black_pixels(&f.rotated(Rotation::Deg270)), [(10, 196)]);
    }

    #[test]
    fn rotation_degrees_are_checked() {
        for (deg, rotation) in [
            (0, Rotation::Deg0),
            (90, Rotation::Deg90),
            (180, Rotation::Deg180),
            (270, Rotation::Deg270),
        ] {
            assert_eq!(Rotation::from_degrees(deg), Some(rotation));
        }
        for deg in [1, 45, 360, 450] {
            assert_eq!(Rotation::from_degrees(deg), None);
        }
    }

    #[test]
    fn the_bit_table_reverses_every_byte() {
        for (i, reversed) in BIT_REVERSED.iter().enumerate() {
            let bits = format!("{i:08b}");
            let mirrored = bits.chars().rev().collect::<String>();
            assert_eq!(format!("{reversed:08b}"), mirrored, "byte {i}");
        }
    }

    #[test]
    fn the_half_turn_byte_loop_moves_single_pixels_like_the_per_pixel_version() {
        for (x, y) in [
            (0, 0),
            (7, 0),
            (8, 0),
            (199, 0),
            (0, 199),
            (3, 10),
            (199, 199),
            (100, 77),
        ] {
            let mut f = Frame::white();
            f.set(x, y, Black);
            let turned = f.rotated_half_turn();
            assert_eq!(black_pixels(&turned), [(WIDTH - 1 - x, HEIGHT - 1 - y)]);
            assert_eq!(turned, f.rotated_per_pixel(Rotation::Deg180));
        }
    }

    #[test]
    fn the_half_turn_of_a_white_or_black_frame_is_itself() {
        assert_eq!(Frame::white().rotated(Rotation::Deg180), Frame::white());
        let mut black = Frame::white();
        black.fill(Black);
        assert_eq!(black.rotated(Rotation::Deg180), black);
    }

    fn row_of(f: &Frame, y: usize) -> &[u8] {
        &f.as_bytes()[y * ROW_BYTES..(y + 1) * ROW_BYTES]
    }

    #[test]
    fn the_half_turn_reverses_rows_bytes_and_bits() {
        let mut f = Frame::white();
        for (i, byte) in f.as_bytes_mut().iter_mut().enumerate() {
            *byte = (i * 7 + i / 25) as u8;
        }
        let turned = f.rotated(Rotation::Deg180);
        for y in 0..HEIGHT {
            let expected: Vec<u8> = row_of(&f, HEIGHT - 1 - y)
                .iter()
                .rev()
                .map(|b| b.reverse_bits())
                .collect();
            assert_eq!(row_of(&turned, y), expected, "row {y}");
        }
    }

    #[test]
    fn equal_frames_have_no_changed_rows() {
        let mut a = Frame::white();
        a.set(10, 10, Black);
        assert_eq!(a.changed_rows(&a.clone()), None);
        assert_eq!(Frame::white().changed_rows(&Frame::white()), None);
    }

    #[test]
    fn one_changed_pixel_gives_a_one_row_range_in_every_row_and_column() {
        for y in [0, 1, 99, 198, 199] {
            for x in [0, 1, 7, 8, 100, 198, 199] {
                let mut b = Frame::white();
                b.set(x, y, Black);
                let range = Frame::white().changed_rows(&b);
                assert_eq!(range, Some(RowRange { first: y, last: y }), "({x}, {y})");
                assert_eq!(b.changed_rows(&Frame::white()), range, "symmetric");
                assert_eq!(range.map(|r| r.height()), Some(1));
            }
        }
    }

    #[test]
    fn the_range_runs_from_the_first_to_the_last_changed_row() {
        let mut b = Frame::white();
        b.set(5, 40, Black);
        b.set(190, 120, Black);
        b.set(1, 80, Black);
        let range = Frame::white().changed_rows(&b).unwrap();
        assert_eq!(
            range,
            RowRange {
                first: 40,
                last: 120
            }
        );
        assert_eq!(range.height(), 81);
        assert!(range.contains(40) && range.contains(120) && range.contains(80));
        assert!(!range.contains(39) && !range.contains(121));
        let mut b = Frame::white();
        b.set(0, 0, Black);
        b.set(199, 199, Black);
        assert_eq!(Frame::white().changed_rows(&b), Some(RowRange::ALL));
        assert_eq!(RowRange::ALL.height(), HEIGHT);
    }

    #[test]
    fn a_pixel_set_to_its_own_colour_changes_nothing() {
        let mut a = Frame::white();
        a.set(10, 10, White);
        assert_eq!(a.changed_rows(&Frame::white()), None);
    }

    #[test]
    fn a_mirrored_range_names_the_same_rows_after_the_half_turn() {
        assert_eq!(RowRange::ALL.mirrored(), RowRange::ALL);
        assert_eq!(
            RowRange { first: 0, last: 0 }.mirrored(),
            RowRange {
                first: 199,
                last: 199
            }
        );
        assert_eq!(
            RowRange {
                first: 18,
                last: 40
            }
            .mirrored(),
            RowRange {
                first: 159,
                last: 181
            }
        );
        let window = RowRange { first: 3, last: 7 };
        assert_eq!(window.mirrored().mirrored(), window);
        assert_eq!(window.mirrored().height(), window.height());
    }

    proptest! {
        #[test]
        fn the_half_turn_byte_loop_equals_the_per_pixel_oracle(bytes in prop::collection::vec(any::<u8>(), FRAME_BYTES)) {
            let f = frame_from(bytes);
            prop_assert_eq!(f.rotated(Rotation::Deg180), f.rotated_per_pixel(Rotation::Deg180));
            prop_assert_eq!(f.rotated_half_turn().rotated_half_turn(), f.clone());
            let mut into = Frame::white();
            f.rotate_half_turn_into(&mut into);
            prop_assert_eq!(&into, &f.rotated_half_turn());
        }

        #[test]
        fn a_mirrored_window_holds_the_rotated_copies_of_the_changed_rows(
            a in prop::collection::vec(any::<u8>(), FRAME_BYTES),
            flips in prop::collection::vec((0usize..HEIGHT, 0usize..ROW_BYTES, 1u8..=255), 1..6),
        ) {
            let a = frame_from(a);
            let mut b = a.clone();
            for (y, x, mask) in flips {
                b.as_bytes_mut()[y * ROW_BYTES + x] ^= mask;
            }
            let window = a.changed_rows(&b).unwrap();
            let turned = a.rotated_half_turn().changed_rows(&b.rotated_half_turn()).unwrap();
            prop_assert_eq!(turned, window.mirrored());
        }

        #[test]
        fn the_changed_rows_are_the_first_and_last_row_with_a_differing_pixel(
            a in prop::collection::vec(any::<u8>(), FRAME_BYTES),
            flips in prop::collection::vec((0usize..HEIGHT, 0usize..ROW_BYTES, 1u8..=255), 0..6),
        ) {
            let a = frame_from(a);
            let mut b = a.clone();
            for (y, x, mask) in flips {
                b.as_bytes_mut()[y * ROW_BYTES + x] ^= mask;
            }
            let rows: Vec<usize> = (0..HEIGHT)
                .filter(|&y| (0..WIDTH).any(|x| a.get(x, y) != b.get(x, y)))
                .collect();
            let expected = rows.first().map(|&first| RowRange { first, last: *rows.last().unwrap() });
            prop_assert_eq!(a.changed_rows(&b), expected);
            prop_assert_eq!(b.changed_rows(&a), expected);
        }

        #[test]
        fn four_quarter_turns_return_to_the_start(bytes in prop::collection::vec(any::<u8>(), FRAME_BYTES)) {
            let f = frame_from(bytes);
            let mut turned = f.clone();
            for _ in 0..4 {
                turned = turned.rotated(Rotation::Deg90);
            }
            prop_assert_eq!(&turned, &f);
        }

        #[test]
        fn rotations_compose(bytes in prop::collection::vec(any::<u8>(), FRAME_BYTES)) {
            let f = frame_from(bytes);
            prop_assert_eq!(f.rotated(Rotation::Deg90).rotated(Rotation::Deg90), f.rotated(Rotation::Deg180));
            prop_assert_eq!(f.rotated(Rotation::Deg180).rotated(Rotation::Deg180), f.clone());
            prop_assert_eq!(f.rotated(Rotation::Deg90).rotated(Rotation::Deg270), f.clone());
            prop_assert_eq!(f.rotated(Rotation::Deg270), f.rotated(Rotation::Deg90).rotated(Rotation::Deg180));
            for r in ROTATIONS {
                let white = f.as_bytes().iter().map(|b| b.count_ones()).sum::<u32>();
                let rotated = f.rotated(r).as_bytes().iter().map(|b| b.count_ones()).sum::<u32>();
                prop_assert_eq!(white, rotated);
            }
        }
    }

    /// 10 × 3 bitmap (stride 2): set pixels at (0, 0), (1, 1), (9, 1) and (2, 2).
    const BITMAP: [u8; 6] = [
        0b1000_0000,
        0b0000_0000,
        0b0100_0000,
        0b0100_0000,
        0b0010_0000,
        0b0000_0000,
    ];

    #[test]
    fn blit_paints_set_bits_and_leaves_the_rest() {
        let mut f = Frame::white();
        f.set(51, 30, Black);
        assert_eq!(f.blit_1bpp(50, 30, 10, 3, &BITMAP, Black), Ok(()));
        assert_eq!(
            black_pixels(&f),
            [(50, 30), (51, 30), (51, 31), (59, 31), (52, 32)]
        );
    }

    #[test]
    fn a_blank_bitmap_changes_nothing() {
        let mut f = Frame::white();
        f.set(3, 3, Black);
        let before = f.clone();
        assert_eq!(f.blit_1bpp(0, 0, 10, 3, &[0; 6], White), Ok(()));
        assert_eq!(f, before);
    }

    #[test]
    fn blit_in_white_ink_on_a_black_area() {
        let mut f = Frame::white();
        f.fill(Black);
        f.blit_1bpp(0, 0, 10, 3, &BITMAP, White).unwrap();
        let white: Vec<_> = (0..3)
            .flat_map(|y| (0..10).map(move |x| (x, y)))
            .filter(|&(x, y)| f.get(x, y) == White)
            .collect();
        assert_eq!(white, [(0, 0), (1, 1), (9, 1), (2, 2)]);
    }

    #[test]
    fn blit_clips_at_every_edge() {
        let mut f = Frame::white();
        f.blit_1bpp(-1, -1, 10, 3, &BITMAP, Black).unwrap();
        assert_eq!(black_pixels(&f), [(0, 0), (8, 0), (1, 1)]);

        let mut f = Frame::white();
        f.blit_1bpp(195, 198, 10, 3, &BITMAP, Black).unwrap();
        assert_eq!(black_pixels(&f), [(195, 198), (196, 199)]);
    }

    #[test]
    fn a_bitmap_wholly_outside_or_at_extreme_positions_is_harmless() {
        for (x, y) in [
            (200, 0),
            (0, 200),
            (-10, 0),
            (0, -3),
            (-1000, -1000),
            (i32::MAX, i32::MAX),
            (i32::MIN, i32::MIN),
        ] {
            let mut f = Frame::white();
            assert_eq!(f.blit_1bpp(x, y, 10, 3, &BITMAP, Black), Ok(()));
            assert_eq!(f, Frame::white(), "at ({x}, {y})");
        }
    }

    #[test]
    fn a_bitmap_of_the_wrong_size_is_refused_and_draws_nothing() {
        let mut f = Frame::white();
        assert_eq!(
            f.blit_1bpp(0, 0, 10, 3, &BITMAP[..5], Black),
            Err(BitmapSizeError {
                expected: 6,
                actual: 5
            })
        );
        assert_eq!(
            f.blit_1bpp(0, 0, 8, 3, &BITMAP, Black),
            Err(BitmapSizeError {
                expected: 3,
                actual: 6
            })
        );
        assert_eq!(f, Frame::white());
        assert_eq!(f.blit_1bpp(0, 0, 0, 0, &[], Black), Ok(()));
        assert!(BitmapSizeError {
            expected: 6,
            actual: 5
        }
        .to_string()
        .contains("needs 6"));
    }
}
