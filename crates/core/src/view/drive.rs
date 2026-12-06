// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The drive screen's view: the card's free space, its size and a bar of what is used.

use crate::battery::BatteryReading;
use crate::transcribe::session::Glyph;

/// The card on the computer: the free space and the size the computer sees, as the drive started (the screen is not drawn again while
/// the computer writes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveView {
    pub free: u64,
    pub total: u64,
    /// The computer sees the decrypted files; the card says so.
    pub encrypted: bool,
    pub battery: BatteryReading,
    pub glyph: Glyph,
}

impl DriveView {
    /// The share of the card that is used, in whole percent, rounded to the nearest; 0 for a card of no size.
    pub fn used_percent(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        let used = u128::from(self.total.saturating_sub(self.free));
        let percent = (used * 100 + u128::from(self.total) / 2) / u128::from(self.total);
        u8::try_from(percent.min(100)).unwrap_or(100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(free: u64, total: u64) -> DriveView {
        DriveView {
            free,
            total,
            encrypted: false,
            battery: BatteryReading::none(),
            glyph: Glyph::default(),
        }
    }

    #[test]
    fn the_used_share_rounds_to_the_nearest_percent_and_stays_in_range() {
        assert_eq!(view(5_180_000_000, 7_400_000_000).used_percent(), 30);
        assert_eq!(view(7_400_000_000, 7_400_000_000).used_percent(), 0);
        assert_eq!(view(0, 7_400_000_000).used_percent(), 100);
        assert_eq!(view(995, 1_000).used_percent(), 1);
        assert_eq!(view(1, 0).used_percent(), 0, "no size, no division");
        assert_eq!(view(9, 5).used_percent(), 0, "more free than the size");
    }
}
