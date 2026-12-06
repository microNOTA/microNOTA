// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tones: the two confirmation
//! tones are a sine with raised-cosine ramps at both ends, the reminder a struck bell, the
//! low-battery warning (`K_TONE_LOW`) a phrase of such sines; computed once before
//! the codec opens (never per sample on the audio thread).

use std::f64::consts::PI;

use nota_core::params::{ToneKind, K_TONE, K_TONE_LOW, K_TONE_REMINDER, P_SAMPLE_RATE};

/// The samples of a tone at `P_SAMPLE_RATE`, mono, at 50 % of full scale. The confirmation tones
/// last 150 ms with 15 ms ramps; the start tone is 1 320 Hz, the saved tone 880 Hz. The reminder
/// bell lasts 700 ms (see [`bell`]); the low-battery warning is the phrase `K_TONE_LOW`.
pub fn tone(kind: ToneKind) -> Vec<i16> {
    match kind {
        ToneKind::Start | ToneKind::Saved => {
            sine(K_TONE.frequency(kind).get(), K_TONE.duration.get())
        }
        ToneKind::Reminder => bell(),
        ToneKind::LowBattery => low_battery(),
    }
}

/// The low-battery warning: the notes of `K_TONE_LOW`, each a ramped
/// sine at the peak of `K_TONE`, with silence between them.
pub fn low_battery() -> Vec<i16> {
    let spec = &K_TONE_LOW;
    let gap = vec![0i16; samples_in(spec.gap.get())];
    let mut out = Vec::new();
    for (i, note) in spec.notes.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(&gap);
        }
        out.extend(sine(note.hz.get(), note.duration.get()));
    }
    out
}

fn samples_in(ms: u64) -> usize {
    (ms * u64::from(P_SAMPLE_RATE.get()) / 1000) as usize
}

fn sine(hz: u32, duration_ms: u64) -> Vec<i16> {
    let len = samples_in(duration_ms);
    (0..len).map(|n| sine_sample(hz, len, n)).collect()
}

/// Sample `n` of a confirmation tone of `len` samples: the sine under its raised-cosine ramps.
fn sine_sample(hz: u32, len: usize, n: usize) -> i16 {
    let rate = f64::from(P_SAMPLE_RATE.get());
    let freq = f64::from(hz);
    let ramp = (K_TONE.ramp.get() * u64::from(P_SAMPLE_RATE.get()) / 1000) as usize;
    let amplitude = f64::from(K_TONE.amplitude_pct) / 100.0 * f64::from(i16::MAX);
    let rise = |n: usize| 0.5 * (1.0 - (PI * n as f64 / ramp as f64).cos());
    let left = len - 1 - n;
    let envelope = match (n < ramp, left < ramp) {
        (true, true) => rise(n).min(rise(left)),
        (true, false) => rise(n),
        (false, true) => rise(left),
        (false, false) => 1.0,
    };
    let phase = 2.0 * PI * freq * n as f64 / rate;
    (amplitude * envelope * phase.sin()).round() as i16
}

/// The samples of a confirmation tone from sample `from` on, into `out`; zeros past its end. For a
/// tone made a chunk at a time, between two reads of the microphone, where the whole tone at once
/// (the sine is in `f64`, tens of milliseconds) would hold the reads up.
pub fn sine_tone_chunk(kind: ToneKind, from: usize, out: &mut [i16]) {
    let hz = K_TONE.frequency(kind).get();
    let len = samples_in(K_TONE.duration.get());
    for (i, slot) in out.iter_mut().enumerate() {
        let n = from + i;
        *slot = if n < len { sine_sample(hz, len, n) } else { 0 };
    }
}

/// Samples in a confirmation tone (the start and the saved tone), before any padding.
pub fn sine_tone_len() -> usize {
    samples_in(K_TONE.duration.get())
}

/// A struck bell, `K_TONE_REMINDER`: a fundamental and one inharmonic partial decaying
/// exponentially after a short linear attack, closed with the raised-cosine ramp of `K_TONE` and
/// scaled so that the peak is the amplitude of `K_TONE`.
fn bell() -> Vec<i16> {
    let spec = K_TONE_REMINDER;
    let rate = f64::from(P_SAMPLE_RATE.get());
    let seconds = |ms: u64| ms as f64 / 1000.0;
    let len = (spec.duration.get() * u64::from(P_SAMPLE_RATE.get()) / 1000) as usize;
    let ramp = (K_TONE.ramp.get() * u64::from(P_SAMPLE_RATE.get()) / 1000) as usize;
    let hz = f64::from(spec.hz.get());
    let partial_hz = hz * f64::from(spec.partial_ratio_tenths) / 10.0;
    let partial = f64::from(spec.partial_pct) / 100.0;
    let mut wave: Vec<f64> = (0..len)
        .map(|n| {
            let t = n as f64 / rate;
            let attack = (t / seconds(spec.attack.get())).min(1.0);
            let main = (-t / seconds(spec.decay.get())).exp() * (2.0 * PI * hz * t).sin();
            let upper = partial
                * (-t / seconds(spec.partial_decay.get())).exp()
                * (2.0 * PI * partial_hz * t).sin();
            attack * (main + upper)
        })
        .collect();
    for n in 0..ramp.min(len) {
        wave[len - 1 - n] *= 0.5 * (1.0 - (PI * n as f64 / ramp as f64).cos());
    }
    let top = wave.iter().fold(0.0f64, |m, s| m.max(s.abs())).max(1e-9);
    let scale = f64::from(K_TONE.amplitude_pct) / 100.0 * f64::from(i16::MAX) / top;
    wave.iter().map(|s| (s * scale).round() as i16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zero_crossings(samples: &[i16]) -> usize {
        samples
            .windows(2)
            .filter(|w| (w[0] < 0) != (w[1] < 0))
            .count()
    }

    #[test]
    fn a_tone_made_in_chunks_is_the_tone() {
        for kind in [ToneKind::Start, ToneKind::Saved] {
            let whole = tone(kind);
            assert_eq!(sine_tone_len(), whole.len());
            let mut pieces = Vec::new();
            let mut chunk = [0i16; 320];
            for from in (0..whole.len() + 320).step_by(320) {
                sine_tone_chunk(kind, from, &mut chunk);
                pieces.extend_from_slice(&chunk);
            }
            assert_eq!(&pieces[..whole.len()], &whole[..]);
            assert!(pieces[whole.len()..].iter().all(|&s| s == 0));
        }
    }

    #[test]
    fn a_tone_lasts_150_ms() {
        for kind in [ToneKind::Start, ToneKind::Saved] {
            assert_eq!(tone(kind).len(), 2400);
        }
    }

    #[test]
    fn the_tones_have_their_own_pitch() {
        let start = tone(ToneKind::Start);
        let saved = tone(ToneKind::Saved);
        // two zero crossings per cycle in the 120 ms between the ramps: 1 320 Hz = 158.4 cycles,
        // 880 Hz = 105.6
        assert!((zero_crossings(&start[240..2160]) as i64 - 317).abs() <= 3);
        assert!((zero_crossings(&saved[240..2160]) as i64 - 211).abs() <= 3);
        assert_ne!(start, saved);
    }

    #[test]
    fn the_tone_starts_and_ends_at_zero_and_peaks_at_half_scale() {
        for kind in [ToneKind::Start, ToneKind::Saved] {
            let samples = tone(kind);
            assert_eq!((samples[0], samples[samples.len() - 1]), (0, 0));
            let peak = samples.iter().map(|s| i32::from(s.unsigned_abs())).max();
            let half = i32::from(i16::MAX) / 2;
            assert!(
                peak <= Some(half + 1) && peak >= Some(half - 200),
                "{peak:?}"
            );
        }
    }

    #[test]
    fn the_ramps_follow_a_raised_cosine() {
        let samples = tone(ToneKind::Start);
        let half = f64::from(i16::MAX) / 2.0;
        for n in (0..240).chain(2160..2400) {
            let into = n.min(2399 - n) as f64;
            let envelope = 0.5 * (1.0 - (PI * into / 240.0).cos());
            let bound = half * envelope + 1.0;
            assert!(f64::from(samples[n]).abs() <= bound, "sample {n}");
        }
        let early: f64 = samples[..120].iter().map(|&s| f64::from(s).abs()).sum();
        let steady: f64 = samples[1000..1120]
            .iter()
            .map(|&s| f64::from(s).abs())
            .sum();
        assert!(early < steady / 3.0, "the ramp starts gently");
    }

    /// The energy of `samples` at `hz` (a single-bin DFT, normalised by the length).
    fn energy_at(samples: &[i16], hz: f64) -> f64 {
        let rate = f64::from(P_SAMPLE_RATE.get());
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &s) in samples.iter().enumerate() {
            let phase = 2.0 * PI * hz * n as f64 / rate;
            re += f64::from(s) * phase.cos();
            im += f64::from(s) * phase.sin();
        }
        (re * re + im * im).sqrt() / samples.len() as f64
    }

    fn rms_dbfs(samples: &[i16]) -> f64 {
        let sum: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
        20.0 * ((sum / samples.len() as f64).sqrt() / f64::from(i16::MAX)).log10()
    }

    #[test]
    fn the_reminder_bell_lasts_700_ms_and_is_as_loud_as_the_other_tones_at_its_peak() {
        let samples = tone(ToneKind::Reminder);
        assert_eq!(samples.len(), 11_200);
        assert_eq!((samples[0], samples[samples.len() - 1]), (0, 0));
        let peak = samples.iter().map(|s| i32::from(s.unsigned_abs())).max();
        let half = i32::from(i16::MAX) / 2;
        assert!(
            peak <= Some(half + 1) && peak >= Some(half - 200),
            "{peak:?}"
        );
    }

    #[test]
    fn the_reminder_bell_has_the_level_the_user_heard_in_s21() {
        // Measured on the board: -20.8 dBFS RMS, 11 dB under the 150 ms tones' -9.6.
        let level = rms_dbfs(&tone(ToneKind::Reminder));
        assert!((-21.0..=-20.6).contains(&level), "{level}");
        let start = rms_dbfs(&tone(ToneKind::Start));
        assert!((-9.8..=-9.4).contains(&start), "{start}");
    }

    #[test]
    fn the_reminder_bell_has_a_fundamental_and_a_weaker_partial() {
        let samples = tone(ToneKind::Reminder);
        let window = &samples[200..2400];
        let fundamental = energy_at(window, 1175.0);
        let partial = energy_at(window, 1175.0 * 2.4);
        assert!(fundamental > partial * 1.5, "{fundamental} {partial}");
        assert!(partial > fundamental / 20.0, "the partial is audible");
        // Pitches that are not in the bell carry far less.
        for hz in [700.0, 1760.0, 2000.0] {
            assert!(energy_at(window, hz) < fundamental / 4.0, "{hz} Hz");
        }
    }

    #[test]
    fn the_reminder_bell_strikes_hard_and_dies_away() {
        let samples = tone(ToneKind::Reminder);
        let abs_sum = |part: &[i16]| part.iter().map(|&s| f64::from(s).abs()).sum::<f64>();
        let first = abs_sum(&samples[..1600]);
        let second = abs_sum(&samples[1600..3200]);
        let last = abs_sum(&samples[9600..]);
        assert!(
            first > second * 1.5 && second > last * 4.0,
            "{first} {second} {last}"
        );
        // The strike rises over 4 ms (64 samples): after 1 ms it is under a quarter of the peak.
        let early = samples[..16].iter().map(|s| s.unsigned_abs()).max();
        assert!(early < Some(4_000), "{early:?}");
    }

    #[test]
    fn the_bell_is_a_third_sound_apart_from_the_confirmation_tones() {
        let bell = tone(ToneKind::Reminder);
        assert_ne!(bell, tone(ToneKind::Start));
        assert_ne!(bell, tone(ToneKind::Saved));
        assert_eq!(K_TONE.frequency(ToneKind::Reminder), K_TONE_REMINDER.hz);
    }

    fn peak(samples: &[i16]) -> i32 {
        samples
            .iter()
            .map(|s| i32::from(s.unsigned_abs()))
            .max()
            .unwrap_or(0)
    }

    /// The sample ranges of the notes inside the phrase.
    fn note_ranges() -> Vec<std::ops::Range<usize>> {
        let mut at = 0;
        K_TONE_LOW
            .notes
            .iter()
            .map(|note| {
                let range = at..at + samples_in(note.duration.get());
                at = range.end + samples_in(K_TONE_LOW.gap.get());
                range
            })
            .collect()
    }

    #[test]
    fn the_low_battery_warning_has_the_length_of_its_phrase() {
        assert_eq!(low_battery().len(), 5120, "120 + 40 + 160 ms");
    }

    #[test]
    fn each_low_battery_note_starts_and_ends_at_zero_and_the_gap_is_silent() {
        let samples = low_battery();
        let ranges = note_ranges();
        assert_eq!(ranges.last().map(|r| r.end), Some(samples.len()));
        for range in &ranges {
            assert_eq!(samples[range.start], 0);
            assert_eq!(samples[range.end - 1], 0);
        }
        for pair in ranges.windows(2) {
            let gap = &samples[pair[0].end..pair[1].start];
            assert!(!gap.is_empty() && gap.iter().all(|&s| s == 0));
        }
    }

    #[test]
    fn the_low_battery_warning_peaks_at_half_scale_without_clipping_or_offset() {
        let half = i32::from(i16::MAX) / 2;
        let samples = low_battery();
        let top = peak(&samples);
        assert!((half - 200..=half + 1).contains(&top), "{top}");
        assert!(samples.iter().all(|&s| s != i16::MIN && s != i16::MAX));
        // No DC: the mean is a tiny fraction of the peak (a sine over whole-ish cycles).
        let mean = samples.iter().map(|&s| f64::from(s)).sum::<f64>() / samples.len() as f64;
        assert!(mean.abs() < f64::from(half) / 100.0, "mean {mean}");
    }

    #[test]
    fn the_low_battery_notes_have_their_pitch_and_the_silence_control_has_none() {
        let samples = low_battery();
        for (note, range) in K_TONE_LOW.notes.iter().zip(note_ranges()) {
            let body = &samples[range.start + 240..range.end - 240];
            let seconds = body.len() as f64 / f64::from(P_SAMPLE_RATE.get());
            let heard = zero_crossings(body) as f64 / 2.0 / seconds;
            let want = f64::from(note.hz.get());
            assert!((heard - want).abs() < want / 20.0, "{heard} {want}");
            let at_pitch = energy_at(body, want);
            let silence = energy_at(&vec![0i16; body.len()], want);
            assert_eq!(silence, 0.0);
            assert!(at_pitch > f64::from(i16::MAX) / 8.0, "{at_pitch}");
        }
    }

    #[test]
    fn the_low_battery_warning_is_a_fourth_sound() {
        assert_eq!(tone(ToneKind::LowBattery), low_battery());
        for other in [ToneKind::Start, ToneKind::Saved, ToneKind::Reminder] {
            assert_ne!(tone(ToneKind::LowBattery), tone(other));
        }
        assert_eq!(
            K_TONE.frequency(ToneKind::LowBattery),
            K_TONE_LOW.notes[0].hz
        );
    }
}
