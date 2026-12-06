// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The audio ports and the pure sample helpers around them.
//!
//! The codec delivers and takes interleaved stereo (left, right); recordings are mono. The
//! microphone is on the left slot, the speaker output gets the mono signal on both.

use std::fmt;

use nota_core::VolumeLevel;

/// Why an audio operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioError {
    /// The rail, the codec or the I2S channel could not be started.
    Open,
    /// A read or write on the running stream failed.
    Stream,
    /// `read`, `write` or `set_volume` without a successful `start`.
    NotStarted,
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AudioError::Open => "audio device could not be started",
            AudioError::Stream => "audio stream error",
            AudioError::NotStarted => "audio device is not started",
        })
    }
}

impl std::error::Error for AudioError {}

/// The microphone side: ES8311 ADC through I2S receive, delivered as mono samples.
pub trait PcmSource {
    /// Powers the audio rail and opens the codec. The ADC warms up while the start tone plays.
    fn start(&mut self) -> Result<(), AudioError>;

    /// Fills `out` with mono samples (the left slot) and returns how many; blocks until data is
    /// available.
    fn read(&mut self, out: &mut [i16]) -> Result<usize, AudioError>;

    /// Closes the codec and switches the rail off. Harmless when not started.
    fn stop(&mut self);
}

/// The speaker side: I2S transmit into the ES8311 DAC and amplifier.
pub trait PcmSink {
    fn start(&mut self, volume: VolumeLevel) -> Result<(), AudioError>;

    /// Plays mono samples on both slots and returns how many were taken; blocks while the output
    /// buffer is full.
    fn write(&mut self, mono: &[i16]) -> Result<usize, AudioError>;

    fn set_volume(&mut self, volume: VolumeLevel) -> Result<(), AudioError>;

    /// Mutes, closes the codec and switches the amplifier and rail off. Harmless when
    /// not started.
    fn stop(&mut self);
}

/// Copies the left sample of every stereo frame of `stereo` (L, R, L, R, …) into `mono`.
/// Returns the number of frames converted: as many as fit in both, a lone trailing sample of
/// `stereo` is ignored.
pub fn downmix_left(stereo: &[i16], mono: &mut [i16]) -> usize {
    let frames = (stereo.len() / 2).min(mono.len());
    for (out, frame) in mono.iter_mut().zip(stereo.chunks_exact(2)) {
        *out = frame[0];
    }
    frames
}

/// Writes every sample of `mono` twice (left and right) into `stereo`. Returns the number of
/// frames written: as many as fit in both.
pub fn expand_mono(mono: &[i16], stereo: &mut [i16]) -> usize {
    let frames = mono.len().min(stereo.len() / 2);
    for (sample, frame) in mono.iter().zip(stereo.chunks_exact_mut(2)) {
        frame[0] = *sample;
        frame[1] = *sample;
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn downmix_takes_the_left_sample_of_each_frame() {
        let stereo = [1, -1, 2, -2, 3, -3];
        let mut mono = [0; 3];
        assert_eq!(downmix_left(&stereo, &mut mono), 3);
        assert_eq!(mono, [1, 2, 3]);
    }

    #[test]
    fn downmix_stops_at_the_shorter_side_and_ignores_a_lone_sample() {
        let mut mono = [9; 2];
        assert_eq!(downmix_left(&[1, 0, 2, 0, 3, 0], &mut mono), 2);
        assert_eq!(mono, [1, 2]);
        let mut mono = [9; 4];
        assert_eq!(downmix_left(&[1, 0, 2], &mut mono), 1);
        assert_eq!(mono, [1, 9, 9, 9]);
        assert_eq!(downmix_left(&[], &mut mono), 0);
        assert_eq!(downmix_left(&[1, 2], &mut []), 0);
    }

    #[test]
    fn expand_writes_each_sample_to_both_slots() {
        let mut stereo = [0; 6];
        assert_eq!(expand_mono(&[5, -6, 7], &mut stereo), 3);
        assert_eq!(stereo, [5, 5, -6, -6, 7, 7]);
    }

    #[test]
    fn expand_stops_at_the_shorter_side() {
        let mut stereo = [9; 5];
        assert_eq!(expand_mono(&[1, 2, 3], &mut stereo), 2);
        assert_eq!(stereo, [1, 1, 2, 2, 9]);
        assert_eq!(expand_mono(&[1], &mut [0]), 0);
        assert_eq!(expand_mono(&[], &mut stereo), 0);
    }

    #[test]
    fn silence_stays_silence_and_extremes_are_kept() {
        let mut stereo = [7; 8];
        assert_eq!(expand_mono(&[0; 4], &mut stereo), 4);
        assert!(stereo.iter().all(|&s| s == 0));
        let mut mono = [1; 4];
        downmix_left(&stereo, &mut mono);
        assert!(mono.iter().all(|&s| s == 0));
        let mut stereo = [0; 4];
        expand_mono(&[i16::MIN, i16::MAX], &mut stereo);
        assert_eq!(stereo, [i16::MIN, i16::MIN, i16::MAX, i16::MAX]);
    }

    proptest! {
        #[test]
        fn expanding_then_downmixing_returns_the_signal(mono in prop::collection::vec(any::<i16>(), 0..300)) {
            let mut stereo = vec![0; mono.len() * 2];
            prop_assert_eq!(expand_mono(&mono, &mut stereo), mono.len());
            let mut back = vec![0; mono.len()];
            prop_assert_eq!(downmix_left(&stereo, &mut back), mono.len());
            prop_assert_eq!(back, mono);
        }

        #[test]
        fn downmix_ignores_the_right_slot(
            left in prop::collection::vec(any::<i16>(), 0..200),
            noise in any::<i16>(),
        ) {
            let stereo: Vec<i16> = left.iter().flat_map(|&l| [l, noise]).collect();
            let mut mono = vec![0; left.len()];
            downmix_left(&stereo, &mut mono);
            prop_assert_eq!(mono, left);
        }
    }
}
