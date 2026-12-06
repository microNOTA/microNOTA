// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Volume level as an index into `P_VOLUME_STEPS`: stepping, percent and codec volume.

use crate::params::{K_VOL_MAP, P_VOLUME_STEPS};

/// Index into the volume steps (0..[`VolumeLevel::COUNT`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VolumeLevel(u8);

impl VolumeLevel {
    /// Number of steps in `P_VOLUME_STEPS` (20, 40, 60, 80, 100).
    pub const COUNT: u8 = 5;
    pub const DEFAULT: VolumeLevel = VolumeLevel(3);

    /// `None` for an index outside the steps, such as a corrupt stored value.
    pub const fn new(index: u8) -> Option<VolumeLevel> {
        if index < Self::COUNT {
            Some(VolumeLevel(index))
        } else {
            None
        }
    }

    pub const fn index(self) -> u8 {
        self.0
    }

    /// The level a stored index stands for: `None` (never stored) or an index outside the steps
    /// (a corrupt value) gives the default.
    pub const fn from_stored(index: Option<u8>) -> VolumeLevel {
        match index {
            Some(i) => match VolumeLevel::new(i) {
                Some(level) => level,
                None => VolumeLevel::DEFAULT,
            },
            None => VolumeLevel::DEFAULT,
        }
    }

    /// The level that shows `percent` (one of `P_VOLUME_STEPS`); `None` for any other number.
    pub fn from_percent(percent: u8) -> Option<VolumeLevel> {
        let index = P_VOLUME_STEPS.iter().position(|&p| p == percent)?;
        VolumeLevel::new(index as u8)
    }

    /// The next louder level; after the loudest, the quietest (wrapping).
    pub const fn next(self) -> VolumeLevel {
        VolumeLevel((self.0 + 1) % Self::COUNT)
    }

    /// The level as shown to the user, from `P_VOLUME_STEPS`.
    pub const fn percent(self) -> u8 {
        P_VOLUME_STEPS[self.0 as usize]
    }

    /// The ES8311 volume register value for this level, from `K_VOL_MAP`.
    pub const fn codec_volume(self) -> u8 {
        K_VOL_MAP[self.0 as usize]
    }
}

impl Default for VolumeLevel {
    fn default() -> Self {
        VolumeLevel::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_every_step_and_rejects_the_rest() {
        for i in 0..VolumeLevel::COUNT {
            assert_eq!(VolumeLevel::new(i).map(VolumeLevel::index), Some(i));
        }
        assert_eq!(VolumeLevel::new(VolumeLevel::COUNT), None);
        assert_eq!(VolumeLevel::new(u8::MAX), None);
    }

    #[test]
    fn default_is_index_three() {
        assert_eq!(VolumeLevel::default().index(), 3);
    }

    #[test]
    fn next_steps_up_and_wraps_after_the_loudest() {
        let mut level = VolumeLevel::new(0).expect("valid");
        let mut seen = Vec::new();
        for _ in 0..VolumeLevel::COUNT {
            seen.push(level.index());
            level = level.next();
        }
        assert_eq!(seen, [0, 1, 2, 3, 4]);
        assert_eq!(level.index(), 0);
        assert_eq!(
            VolumeLevel::new(4).map(VolumeLevel::next),
            VolumeLevel::new(0)
        );
    }

    #[test]
    fn five_presses_return_to_the_start_from_every_level() {
        for i in 0..VolumeLevel::COUNT {
            let start = VolumeLevel::new(i).expect("valid");
            let end = (0..VolumeLevel::COUNT).fold(start, |l, _| l.next());
            assert_eq!(end, start);
        }
    }

    #[test]
    fn index_percent_and_codec_volume_follow_the_parameter_tables() {
        let table = [
            (0, 20, 50),
            (1, 40, 68),
            (2, 60, 85),
            (3, 80, 93),
            (4, 100, 100),
        ];
        for (index, percent, codec) in table {
            let level = VolumeLevel::new(index).expect("valid");
            assert_eq!((level.percent(), level.codec_volume()), (percent, codec));
            assert_eq!(VolumeLevel::from_percent(percent), Some(level));
        }
    }

    #[test]
    fn percents_that_are_not_steps_are_rejected() {
        for p in [0, 10, 21, 59, 61, 99, 101, 255] {
            assert_eq!(VolumeLevel::from_percent(p), None, "{p}");
        }
    }

    #[test]
    fn a_missing_or_invalid_stored_value_falls_back_to_the_default() {
        assert_eq!(VolumeLevel::from_stored(None), VolumeLevel::DEFAULT);
        assert_eq!(VolumeLevel::from_stored(Some(5)), VolumeLevel::DEFAULT);
        assert_eq!(VolumeLevel::from_stored(Some(255)), VolumeLevel::DEFAULT);
        for i in 0..VolumeLevel::COUNT {
            assert_eq!(VolumeLevel::from_stored(Some(i)).index(), i);
        }
    }

    #[test]
    fn the_default_level_is_80_percent_at_codec_volume_93() {
        assert_eq!(VolumeLevel::DEFAULT.percent(), 80);
        assert_eq!(VolumeLevel::DEFAULT.codec_volume(), 93);
    }
}
