// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Raised-cosine fades for pause, resume and stop.
//!
//! A ramp of `K_FADE` samples takes the output to exactly
//! zero (or from zero) so that closing or opening the codec never cuts audio.

use core::f32::consts::PI;

/// Fade length in samples: 16 ms at 16 kHz (the fade length parameter).
pub const K_FADE: usize = nota_core::params::K_FADE as usize;

/// Gain 1.0 in Q15.
pub const UNITY: i32 = 1 << 15;

/// A rising raised-cosine ramp of `len` gains in Q15: 0 at the first index, `UNITY` at the last.
/// A fade-out walks the same table backwards.
pub fn rising(len: usize) -> Vec<i32> {
    if len < 2 {
        return vec![UNITY; len];
    }
    (0..len)
        .map(|i| {
            let x = i as f32 / (len - 1) as f32;
            (0.5 * (1.0 - (PI * x).cos()) * UNITY as f32 + 0.5) as i32
        })
        .collect()
}

/// `sample` times a gain between 0 and `UNITY` (no overflow possible).
pub fn scale(sample: i16, gain: i32) -> i16 {
    ((i32::from(sample) * gain.clamp(0, UNITY)) >> 15) as i16
}

/// `sample` times any Q15 gain, saturating at the 16-bit limits (software gain above 1.0).
pub fn scale_saturating(sample: i16, gain: i32) -> i16 {
    let value = (i64::from(sample) * i64::from(gain)) >> 15;
    value.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
}

/// Applies the first part of a fade-in to a chunk that starts `start` samples into the fade:
/// the sample at fade position `p` is multiplied by `ramp[p]`, and by 1.0 once `p` is past the
/// ramp. Calling it chunk by chunk gives the same result as one call over all samples.
pub fn fade_in(samples: &mut [i16], ramp: &[i32], start: usize) {
    for (i, sample) in samples.iter_mut().enumerate() {
        if let Some(&gain) = ramp.get(start + i) {
            *sample = scale(*sample, gain);
        }
    }
}

/// The fade-out counterpart of [`fade_in`]: the sample at fade position `p` is multiplied by
/// `ramp[len - 1 - p]` (the last ramp sample is exactly silent), and by 0 once `p` is past the
/// ramp, so the output stays silent after the fade.
pub fn fade_out(samples: &mut [i16], ramp: &[i32], start: usize) {
    for (i, sample) in samples.iter_mut().enumerate() {
        let p = start + i;
        let gain = ramp.len().checked_sub(p + 1).map_or(0, |at| ramp[at]);
        *sample = scale(*sample, gain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ramp_starts_at_zero_and_ends_at_unity() {
        let ramp = rising(K_FADE);
        assert_eq!(ramp.len(), K_FADE);
        assert_eq!(ramp[0], 0);
        assert_eq!(ramp[K_FADE - 1], UNITY);
    }

    #[test]
    fn the_ramp_never_falls() {
        let ramp = rising(K_FADE);
        assert!(ramp.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn the_ramp_is_symmetric_around_the_middle() {
        let ramp = rising(K_FADE);
        for i in 0..K_FADE {
            assert!(
                (ramp[i] + ramp[K_FADE - 1 - i] - UNITY).abs() <= 1,
                "index {i}"
            );
        }
    }

    #[test]
    fn a_full_scale_fade_never_steps_more_than_a_small_fraction() {
        let ramp = rising(K_FADE);
        let faded: Vec<i16> = ramp.iter().map(|g| scale(i16::MAX, *g)).collect();
        let biggest = faded
            .windows(2)
            .map(|w| (i32::from(w[1]) - i32::from(w[0])).abs())
            .max()
            .unwrap_or(0);
        assert!(biggest <= 205, "largest step {biggest}");
    }

    #[test]
    fn a_fade_out_ends_at_exactly_zero() {
        let ramp = rising(K_FADE);
        let last = scale(i16::MIN, ramp[0]);
        assert_eq!(last, 0);
        assert_eq!(scale(i16::MIN, UNITY), i16::MIN);
        assert_eq!(scale(i16::MAX, UNITY), i16::MAX);
    }

    #[test]
    fn short_ramps_are_defined() {
        assert!(rising(0).is_empty());
        assert_eq!(rising(1), vec![UNITY]);
        assert_eq!(rising(2), vec![0, UNITY]);
    }

    #[test]
    fn software_gain_saturates_instead_of_wrapping() {
        let twice = 2 * UNITY;
        assert_eq!(scale_saturating(20_000, twice), i16::MAX);
        assert_eq!(scale_saturating(-20_000, twice), i16::MIN);
        assert_eq!(scale_saturating(1_000, twice), 2_000);
        assert_eq!(scale_saturating(1_000, UNITY), 1_000);
    }

    use proptest::prelude::*;

    #[test]
    fn k_fade_is_the_core_parameter() {
        assert_eq!(K_FADE, 256);
        assert_eq!(K_FADE as u32, nota_core::params::K_FADE);
    }

    #[test]
    fn fade_in_starts_silent_and_ends_at_full_level() {
        let ramp = rising(K_FADE);
        let mut samples = vec![i16::MAX; K_FADE + 10];
        fade_in(&mut samples, &ramp, 0);
        assert_eq!(samples[0], 0);
        assert_eq!(samples[K_FADE - 1], i16::MAX);
        assert!(samples[K_FADE..].iter().all(|&s| s == i16::MAX));
        assert!(samples.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn fade_out_ends_exactly_silent_and_stays_silent() {
        let ramp = rising(K_FADE);
        let mut samples = vec![i16::MIN; K_FADE + 10];
        fade_out(&mut samples, &ramp, 0);
        assert_eq!(samples[0], i16::MIN);
        assert_eq!(samples[K_FADE - 1], 0);
        assert!(samples[K_FADE..].iter().all(|&s| s == 0));
        assert!(samples[..K_FADE].windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn silence_stays_silence_in_both_directions() {
        let ramp = rising(K_FADE);
        let mut a = vec![0i16; K_FADE + 5];
        let mut b = a.clone();
        fade_in(&mut a, &ramp, 0);
        fade_out(&mut b, &ramp, 0);
        assert!(a.iter().chain(&b).all(|&s| s == 0));
    }

    #[test]
    fn a_fade_never_leaves_the_sample_range_or_exceeds_the_input() {
        let ramp = rising(K_FADE);
        for extreme in [i16::MIN, i16::MAX, -1, 1] {
            let mut up = vec![extreme; K_FADE];
            let mut down = up.clone();
            fade_in(&mut up, &ramp, 0);
            fade_out(&mut down, &ramp, 0);
            for s in up.iter().chain(&down) {
                assert!(s.unsigned_abs() <= extreme.unsigned_abs(), "{extreme}: {s}");
                assert!(i32::from(*s) * i32::from(extreme) >= 0, "sign kept");
            }
        }
    }

    #[test]
    fn a_degenerate_ramp_is_defined() {
        let mut samples = [100i16, 200];
        fade_in(&mut samples, &[], 0);
        assert_eq!(samples, [100, 200]);
        fade_out(&mut samples, &[], 0);
        assert_eq!(samples, [0, 0]);
    }

    proptest! {
        #[test]
        fn chunked_fades_equal_one_pass(
            samples in prop::collection::vec(any::<i16>(), 0..600),
            cuts in prop::collection::vec(1usize..200, 0..8),
        ) {
            let ramp = rising(K_FADE);
            let mut whole_in = samples.clone();
            let mut whole_out = samples.clone();
            fade_in(&mut whole_in, &ramp, 0);
            fade_out(&mut whole_out, &ramp, 0);
            let (mut chunk_in, mut chunk_out) = (samples.clone(), samples.clone());
            let mut start: usize = 0;
            for cut in cuts.iter().copied().chain([usize::MAX]) {
                let end = start.saturating_add(cut).min(samples.len());
                fade_in(&mut chunk_in[start..end], &ramp, start);
                fade_out(&mut chunk_out[start..end], &ramp, start);
                start = end;
            }
            prop_assert_eq!(chunk_in, whole_in);
            prop_assert_eq!(chunk_out, whole_out);
        }
    }
}
