// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! QR codes for the setup and web screens.
//!
//! The text is encoded at error correction Low in the smallest version that holds it; where that
//! version has room for a stronger level, `qrcodegen` raises it (more margin for the same modules).
//! The module size and the quiet zone on the panel are the screen's business.

use std::fmt;

use qrcodegen::{DataTooLong, QrCode, QrCodeEcc, QrSegment, Version};

/// Pixels per module of the join code where the column holds it (read at arm's
/// length in under 1 s): the content column with the collapsed rail.
pub const JOIN_MODULE_PX: i32 = 5;
/// Smallest pixels per module of any code (the page code read at 4 px): the join
/// code while the rail is expanded (the user's choice), the page code everywhere;
/// larger where the layout has room.
pub const MIN_MODULE_PX: i32 = 4;
/// Largest pixels per module tried on the panel (4 to 7 were read on the panel).
pub const MAX_MODULE_PX: i32 = 7;
/// Light modules around every code.
pub const QUIET_MODULES: i32 = 2;

/// The text does not fit the largest QR code (version 40).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrError {
    TooLong { bytes: usize },
}

impl fmt::Display for QrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for QrError {}

/// The square module matrix of one QR code, without the quiet zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrModules {
    version: u8,
    size: usize,
    /// `size` rows of `size.div_ceil(8)` bytes, bit 7 leftmost, a set bit is a dark module.
    bits: Bits,
}

#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u8>);

/// Prints the number of bytes only: the modules of a join code hold the hotspot password.
impl fmt::Debug for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0.len(), f)
    }
}

impl QrModules {
    /// The QR version, 1…40.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Modules per side (21 for version 1, 4 more per version).
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether the module at column `x`, row `y` is dark; outside the matrix is light.
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        self.bits.0[y * self.size.div_ceil(8) + x / 8] & (0x80 >> (x % 8)) != 0
    }
}

/// Encodes `text`: the smallest version at error correction Low or better.
pub fn encode(text: &str) -> Result<QrModules, QrError> {
    let segments = QrSegment::make_segments(text);
    let code = QrCode::encode_segments_advanced(
        &segments,
        QrCodeEcc::Low,
        Version::MIN,
        Version::MAX,
        None,
        true,
    )
    .map_err(|_: DataTooLong| QrError::TooLong { bytes: text.len() })?;
    let size = usize::try_from(code.size()).unwrap_or(0);
    let stride = size.div_ceil(8);
    let mut bits = vec![0u8; stride * size];
    for (y, row) in bits.chunks_mut(stride.max(1)).enumerate() {
        for x in 0..size {
            if code.get_module(x as i32, y as i32) {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    Ok(QrModules {
        version: code.version().value(),
        size,
        bits: Bits(bits),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The join code of a hotspot `NOTA-XXXX` with a 10-character password.
    const JOIN: &str = "WIFI:T:WPA;S:NOTA-3F2A;P:k7mq2xpa9d;;";

    #[test]
    fn the_join_code_of_the_hotspot_is_version_3() -> Result<(), QrError> {
        let code = encode(JOIN)?;
        assert_eq!((code.version(), code.size()), (3, 29));
        Ok(())
    }

    #[test]
    fn page_codes_are_version_2() -> Result<(), QrError> {
        for url in ["http://192.168.4.1/", "http://192.168.100.200/"] {
            let code = encode(url)?;
            assert_eq!((code.version(), code.size()), (2, 25), "{url}");
        }
        Ok(())
    }

    #[test]
    fn a_short_text_takes_version_1() -> Result<(), QrError> {
        assert_eq!(encode("nota")?.size(), 21);
        Ok(())
    }

    #[test]
    fn the_largest_code_holds_2953_bytes_and_not_one_more() -> Result<(), QrError> {
        let largest = "a".repeat(2953);
        assert_eq!(encode(&largest)?.version(), 40);
        assert_eq!(encode(&largest)?.size(), 177);
        let oversize = "a".repeat(2954);
        assert_eq!(encode(&oversize), Err(QrError::TooLong { bytes: 2954 }));
        Ok(())
    }

    /// The three finder patterns: a dark 7 × 7 ring, a light ring inside, a dark 3 × 3 centre, and
    /// the light separator around them.
    #[test]
    fn the_finder_patterns_sit_in_three_corners() -> Result<(), QrError> {
        let code = encode(JOIN)?;
        let n = code.size();
        for (left, top) in [(0, 0), (n - 7, 0), (0, n - 7)] {
            for dy in 0..7 {
                for dx in 0..7 {
                    let from_edge = dx.min(dy).min(6 - dx).min(6 - dy);
                    let dark = from_edge != 1;
                    assert_eq!(code.is_dark(left + dx, top + dy), dark, "({dx}, {dy})");
                }
            }
        }
        for i in 0..8 {
            assert!(!code.is_dark(7, i) && !code.is_dark(i, 7));
            assert!(!code.is_dark(n - 8, i) && !code.is_dark(i, n - 8));
        }
        Ok(())
    }

    #[test]
    fn outside_the_matrix_is_light() -> Result<(), QrError> {
        let code = encode(JOIN)?;
        assert!(!code.is_dark(code.size(), 0));
        assert!(!code.is_dark(0, code.size()));
        assert!(!code.is_dark(usize::MAX, usize::MAX));
        Ok(())
    }

    #[test]
    fn the_same_text_gives_the_same_modules() -> Result<(), QrError> {
        assert_eq!(encode(JOIN)?, encode(JOIN)?);
        assert_ne!(encode(JOIN)?, encode("http://192.168.4.1/")?);
        Ok(())
    }

    #[test]
    fn debug_shows_the_size_but_not_the_modules() -> Result<(), QrError> {
        let text = format!("{:?}", encode(JOIN)?);
        assert_eq!(text, "QrModules { version: 3, size: 29, bits: 116 }");
        Ok(())
    }

    #[test]
    fn the_error_names_the_length() {
        let error = QrError::TooLong { bytes: 3000 };
        assert_eq!(error.to_string(), "TooLong { bytes: 3000 }");
    }
}
