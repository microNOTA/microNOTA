// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host-side encodings of a [`Frame`]: CRC32 (the value the device and the host compare) and a
//! 1-bit PNG, optionally enlarged by whole pixels so that a person can look at it comfortably.

use nota_core::frame::Color;
use nota_core::frame::{Frame, HEIGHT, ROW_BYTES, WIDTH};

/// CRC32 of the frame bytes, as logged by the device.
pub fn frame_crc32(frame: &Frame) -> u32 {
    crc32(frame.as_bytes())
}

/// A 1-bit grayscale PNG with stored (uncompressed) deflate blocks: good enough for a 5 KB frame.
/// `scale` repeats every pixel `scale` times in both directions (1 gives the frame as it is, 0 is
/// treated as 1).
pub fn frame_to_png(frame: &Frame, scale: usize) -> Vec<u8> {
    let scale = scale.max(1);
    let (width, height) = (WIDTH * scale, HEIGHT * scale);
    let row_bytes = width.div_ceil(8);
    let mut raw = Vec::with_capacity((row_bytes + 1) * height);
    if scale == 1 {
        for row in frame.as_bytes().chunks(ROW_BYTES) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
    } else {
        for y in 0..HEIGHT {
            let mut row = vec![0u8; row_bytes];
            for x in 0..width {
                if frame.get(x / scale, y) == Color::White {
                    row[x / 8] |= 0x80 >> (x % 8);
                }
            }
            for _ in 0..scale {
                raw.push(0);
                raw.extend_from_slice(&row);
            }
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xFFFF).peekable();
    while let Some(block) = blocks.next() {
        let last = u8::from(blocks.peek().is_none());
        zlib.push(last);
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[1, 0, 0, 0, 0]);

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    push_chunk(&mut png, *b"IHDR", &header);
    push_chunk(&mut png, *b"IDAT", &zlib);
    push_chunk(&mut png, *b"IEND", &[]);
    png
}

fn push_chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(&kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

/// CRC-32 (IEEE 802.3, the zlib/PNG polynomial); `crc32(b"123456789") == 0xCBF43926`.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_has_signature_and_the_three_chunks() {
        let png = frame_to_png(&Frame::white(), 1);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&png[12..16], b"IHDR");
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn the_scale_enlarges_the_header_size() {
        let png = frame_to_png(&Frame::white(), 3);
        assert_eq!(&png[16..20], &600u32.to_be_bytes());
        assert_eq!(&png[20..24], &600u32.to_be_bytes());
        let same = frame_to_png(&Frame::white(), 0);
        assert_eq!(&same[16..20], &200u32.to_be_bytes());
    }

    #[test]
    fn a_scaled_png_repeats_every_pixel() {
        let mut frame = Frame::white();
        frame.set(1, 0, Color::Black);
        let png = frame_to_png(&frame, 2);
        let raw = &png[zlib_start(&png)..];
        // Stored block: 5 bytes of block header, then rows of 1 filter byte + 50 data bytes.
        let row = &raw[5..5 + 51];
        assert_eq!(row[1], 0b1100_1111);
        let second = &raw[5 + 51..5 + 102];
        assert_eq!(second[1], 0b1100_1111);
    }

    fn zlib_start(png: &[u8]) -> usize {
        let idat = png.windows(4).position(|w| w == b"IDAT").unwrap_or(0);
        idat + 4 + 2
    }
}
