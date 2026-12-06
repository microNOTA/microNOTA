// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device-wide theme: ink and paper swapped by the `INVERT` setting.
//!
//! Screens never see it: the renderer applies it as the last step of a frame, and the refresh
//! planner asks for the tone the panel will actually show.
//!
//! `Theme{invert}` and `effective_tone` are the whole of it.

use crate::refresh::Tone;

/// Whether ink and paper are swapped for the whole device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Theme {
    pub invert: bool,
}

impl Theme {
    /// Dark ink on light paper.
    pub const NORMAL: Theme = Theme { invert: false };

    /// Ink and paper swapped.
    pub const INVERTED: Theme = Theme { invert: true };

    pub const fn new(invert: bool) -> Theme {
        Theme { invert }
    }
}

/// The tone the panel shows for a scene of `scene_tone` under `theme`: the scene's tone, flipped
/// when the theme swaps ink and paper. A change of this tone between two frames needs a full
/// refresh.
pub const fn effective_tone(scene_tone: Tone, theme: Theme) -> Tone {
    match (scene_tone, theme.invert) {
        (tone, false) => tone,
        (Tone::Light, true) => Tone::Inverted,
        (Tone::Inverted, true) => Tone::Light,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TONES: [Tone; 2] = [Tone::Light, Tone::Inverted];

    #[test]
    fn the_normal_theme_leaves_the_tone_alone() {
        for tone in TONES {
            assert_eq!(effective_tone(tone, Theme::NORMAL), tone);
        }
    }

    #[test]
    fn the_inverted_theme_flips_the_tone() {
        assert_eq!(effective_tone(Tone::Light, Theme::INVERTED), Tone::Inverted);
        assert_eq!(effective_tone(Tone::Inverted, Theme::INVERTED), Tone::Light);
    }

    #[test]
    fn flipping_twice_gives_the_scene_tone_back() {
        for tone in TONES {
            let once = effective_tone(tone, Theme::INVERTED);
            assert_eq!(effective_tone(once, Theme::INVERTED), tone);
            assert_ne!(once, tone);
        }
    }

    #[test]
    fn the_default_theme_is_normal_and_new_keeps_the_flag() {
        assert_eq!(Theme::default(), Theme::NORMAL);
        assert_eq!(Theme::new(true), Theme::INVERTED);
        assert_eq!(Theme::new(false), Theme::NORMAL);
    }

    #[test]
    fn a_theme_change_alone_changes_the_effective_tone_the_planner_sees() {
        for tone in TONES {
            assert_ne!(
                effective_tone(tone, Theme::NORMAL),
                effective_tone(tone, Theme::INVERTED)
            );
        }
    }
}
