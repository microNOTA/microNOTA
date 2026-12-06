// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `DRAW MODE` setting (the `draw` key): how a partial
//! refresh drives the panel.
//!
//! `DrawMode` (NVS `draw`).

/// Scans per changed pixel in `FAST` (the picture is final about 280 ms after the change).
pub const FAST_SCANS: u8 = 8;
/// Scans per changed pixel in `SUPER FAST` (about 185 ms).
pub const SUPER_FAST_SCANS: u8 = 5;

/// `NORMAL` (the standard waveforms, the default), `FAST` or `SUPER FAST` (experimental).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DrawMode {
    #[default]
    Normal,
    Fast,
    SuperFast,
}

impl DrawMode {
    pub const ALL: [DrawMode; 3] = [DrawMode::Normal, DrawMode::Fast, DrawMode::SuperFast];

    /// What `draw` holds in the settings storage.
    pub const fn code(self) -> u8 {
        match self {
            DrawMode::Normal => 0,
            DrawMode::Fast => 1,
            DrawMode::SuperFast => 2,
        }
    }

    /// `None` for a number that is no mode; the storage then reads `NORMAL`.
    pub const fn from_code(code: u8) -> Option<DrawMode> {
        match code {
            0 => Some(DrawMode::Normal),
            1 => Some(DrawMode::Fast),
            2 => Some(DrawMode::SuperFast),
            _ => None,
        }
    }

    /// The row's press: the next mode, wrapping.
    pub const fn next(self) -> DrawMode {
        match self {
            DrawMode::Normal => DrawMode::Fast,
            DrawMode::Fast => DrawMode::SuperFast,
            DrawMode::SuperFast => DrawMode::Normal,
        }
    }

    /// Scans per changed pixel of a partial refresh; `None` for `NORMAL`, which uses the
    /// controller's own waveform.
    pub const fn scans(self) -> Option<u8> {
        match self {
            DrawMode::Normal => None,
            DrawMode::Fast => Some(FAST_SCANS),
            DrawMode::SuperFast => Some(SUPER_FAST_SCANS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_round_trip_and_an_unknown_one_is_no_mode() {
        for mode in DrawMode::ALL {
            assert_eq!(DrawMode::from_code(mode.code()), Some(mode));
        }
        assert_eq!(DrawMode::from_code(3), None);
        assert_eq!(DrawMode::from_code(255), None);
        assert_eq!(DrawMode::default(), DrawMode::Normal);
        assert_eq!(DrawMode::Normal.code(), 0, "absent and 0 read the same");
    }

    #[test]
    fn the_row_cycles_through_the_three_and_back() {
        let mut mode = DrawMode::Normal;
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(mode);
            mode = mode.next();
        }
        assert_eq!(
            seen,
            [
                DrawMode::Normal,
                DrawMode::Fast,
                DrawMode::SuperFast,
                DrawMode::Normal
            ]
        );
    }

    #[test]
    fn fast_is_eight_scans_and_super_fast_five() {
        assert_eq!(DrawMode::Normal.scans(), None);
        assert_eq!(DrawMode::Fast.scans(), Some(8));
        assert_eq!(DrawMode::SuperFast.scans(), Some(5));
    }
}
