// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Counter-signal continuity check: a capture of a known counter shows a dropped or
//! repeated sample as a step other than +1. Used by a device check (readback of the written file) and
//! on the host (the card file test), and by the capture scenarios.

/// The counter: sample `n` is `base + (n mod modulus)`, so the signal is a sawtooth that rises by one
/// per sample and stays well inside the 16-bit range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterSignal {
    pub modulus: u32,
    pub base: i32,
}

impl CounterSignal {
    /// Peak ±0.25 of full scale, period 1.024 s at 16 kHz.
    pub const SAWTOOTH: CounterSignal = CounterSignal {
        modulus: 16_384,
        base: -8_192,
    };

    pub fn sample(&self, n: u64) -> i16 {
        let step = (n % u64::from(self.modulus)) as i32;
        (self.base + step) as i16
    }

    /// `Some(offset)` if `sample` is a valid counter value, else `None`.
    fn offset(&self, sample: i16) -> Option<u32> {
        let offset = i32::from(sample) - self.base;
        u32::try_from(offset).ok().filter(|o| *o < self.modulus)
    }

    /// Steps from `previous` to `next` modulo the period, or `None` if either is out of range.
    fn step(&self, previous: i16, next: i16) -> Option<u32> {
        let (a, b) = (self.offset(previous)?, self.offset(next)?);
        Some((b + self.modulus - a) % self.modulus)
    }

    /// `next` is exactly one counter step after `previous`.
    pub fn is_successor(&self, previous: i16, next: i16) -> bool {
        self.step(previous, next) == Some(1)
    }
}

/// What went wrong at one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnomalyKind {
    /// The same value twice (step 0): a repeated sample.
    Repeated,
    /// A step of `1 + lost`: `lost` samples are missing.
    Dropped { lost: u32 },
    /// A value outside the counter range, or a step backwards.
    Corrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anomaly {
    /// Index of the offending sample in the checked stream.
    pub index: u64,
    pub previous: i16,
    pub actual: i16,
    pub kind: AnomalyKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterReport {
    pub samples: u64,
    pub repeated: u64,
    pub dropped_events: u64,
    pub dropped_samples: u64,
    pub corrupt: u64,
    /// The first anomalies, at most `CounterChecker::KEEP`.
    pub first: Vec<Anomaly>,
}

impl CounterReport {
    pub fn anomalies(&self) -> u64 {
        self.repeated + self.dropped_events + self.corrupt
    }

    pub fn is_clean(&self) -> bool {
        self.anomalies() == 0
    }
}

/// Streaming checker: feed the samples in order, in any chunking. The first sample only starts the
/// chain; after an anomaly the chain restarts from the offending sample.
#[derive(Debug, Clone)]
pub struct CounterChecker {
    signal: CounterSignal,
    previous: Option<i16>,
    report: CounterReport,
}

impl CounterChecker {
    pub const KEEP: usize = 32;

    pub fn new(signal: CounterSignal) -> Self {
        Self {
            signal,
            previous: None,
            report: CounterReport {
                samples: 0,
                repeated: 0,
                dropped_events: 0,
                dropped_samples: 0,
                corrupt: 0,
                first: Vec::with_capacity(Self::KEEP),
            },
        }
    }

    pub fn feed(&mut self, samples: &[i16]) {
        for &sample in samples {
            self.push(sample);
        }
    }

    pub fn push(&mut self, sample: i16) {
        let index = self.report.samples;
        self.report.samples += 1;
        let Some(previous) = self.previous.replace(sample) else {
            if self.signal.offset(sample).is_none() {
                self.note(index, sample, sample, AnomalyKind::Corrupt);
            }
            return;
        };
        match self.signal.step(previous, sample) {
            Some(1) => {}
            Some(0) => self.note(index, previous, sample, AnomalyKind::Repeated),
            Some(step) if step <= self.signal.modulus / 2 => {
                let lost = step - 1;
                self.note(index, previous, sample, AnomalyKind::Dropped { lost });
            }
            _ => self.note(index, previous, sample, AnomalyKind::Corrupt),
        }
    }

    fn note(&mut self, index: u64, previous: i16, actual: i16, kind: AnomalyKind) {
        match kind {
            AnomalyKind::Repeated => self.report.repeated += 1,
            AnomalyKind::Dropped { lost } => {
                self.report.dropped_events += 1;
                self.report.dropped_samples += u64::from(lost);
            }
            AnomalyKind::Corrupt => self.report.corrupt += 1,
        }
        if self.report.first.len() < Self::KEEP {
            self.report.first.push(Anomaly {
                index,
                previous,
                actual,
                kind,
            });
        }
    }

    pub fn report(&self) -> &CounterReport {
        &self.report
    }

    pub fn finish(self) -> CounterReport {
        self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNAL: CounterSignal = CounterSignal::SAWTOOTH;

    fn counter(from: u64, count: u64) -> Vec<i16> {
        (from..from + count).map(|n| SIGNAL.sample(n)).collect()
    }

    fn check(samples: &[i16]) -> CounterReport {
        let mut checker = CounterChecker::new(SIGNAL);
        checker.feed(samples);
        checker.finish()
    }

    #[test]
    fn a_clean_counter_with_wraps_passes() {
        let report = check(&counter(100, 40_000));
        assert!(report.is_clean());
        assert_eq!(report.samples, 40_000);
    }

    #[test]
    fn a_dropped_sample_is_found_with_its_position() {
        let mut samples = counter(0, 1000);
        samples.remove(500);
        let report = check(&samples);
        assert_eq!(report.dropped_events, 1);
        assert_eq!(report.dropped_samples, 1);
        assert_eq!(report.anomalies(), 1);
        assert_eq!(report.first[0].index, 500);
        assert_eq!(report.first[0].kind, AnomalyKind::Dropped { lost: 1 });
    }

    #[test]
    fn a_dropped_run_counts_all_lost_samples() {
        let mut samples = counter(0, 1000);
        samples.drain(300..540);
        let report = check(&samples);
        assert_eq!(report.dropped_events, 1);
        assert_eq!(report.dropped_samples, 240);
    }

    #[test]
    fn a_drop_across_the_wrap_is_found() {
        let mut samples = counter(16_000, 800);
        let at = samples
            .iter()
            .position(|s| *s == SIGNAL.sample(0))
            .unwrap_or(0);
        samples.remove(at);
        let report = check(&samples);
        assert_eq!(report.dropped_samples, 1);
    }

    #[test]
    fn a_repeated_sample_is_found() {
        let mut samples = counter(0, 1000);
        samples.insert(200, samples[199]);
        let report = check(&samples);
        assert_eq!(report.repeated, 1);
        assert_eq!(report.anomalies(), 1);
        assert_eq!(report.first[0].kind, AnomalyKind::Repeated);
    }

    #[test]
    fn a_repeated_chunk_is_found() {
        let mut samples = counter(0, 1000);
        let chunk: Vec<i16> = samples[400..720].to_vec();
        samples.splice(720..720, chunk);
        let report = check(&samples);
        assert_eq!(report.corrupt, 1);
        assert_eq!(report.anomalies(), 1);
    }

    #[test]
    fn out_of_range_values_are_corrupt_and_silence_is_repeats() {
        let mut samples = counter(0, 100);
        samples[50] = i16::MAX;
        let report = check(&samples);
        assert_eq!(
            report.corrupt, 2,
            "one step into and one out of the bad value"
        );
        let silence = check(&[0; 10]);
        assert_eq!(
            silence.repeated, 9,
            "zero is inside the range, so silence repeats"
        );
        assert_eq!(silence.corrupt, 0);
    }

    #[test]
    fn chunking_does_not_change_the_result() {
        let mut samples = counter(0, 5000);
        samples.remove(1234);
        samples.insert(3000, samples[2999]);
        let whole = check(&samples);
        let mut checker = CounterChecker::new(SIGNAL);
        for chunk in samples.chunks(320) {
            checker.feed(chunk);
        }
        assert_eq!(checker.finish(), whole);
    }

    #[test]
    fn only_the_first_anomalies_are_kept_but_all_are_counted() {
        let samples: Vec<i16> = (0..400).map(|_| SIGNAL.sample(7)).collect();
        let report = check(&samples);
        assert_eq!(report.repeated, 399);
        assert_eq!(report.first.len(), CounterChecker::KEEP);
    }

    #[test]
    fn successor_wraps_at_the_modulus() {
        let last = SIGNAL.sample(u64::from(SIGNAL.modulus) - 1);
        assert!(SIGNAL.is_successor(last, SIGNAL.base as i16));
        assert!(!SIGNAL.is_successor(last, last));
        assert!(!SIGNAL.is_successor(0, 0));
    }
}
