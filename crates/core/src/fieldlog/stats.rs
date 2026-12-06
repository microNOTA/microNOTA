// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two small accumulators of the field log: a count with a maximum and a sum,
//! and a count with the first few samples, for a median. Both are fixed in size.

use core::fmt;

/// How many samples [`Samples`] keeps for the median.
pub const KEPT: usize = 48;

/// A count, the largest value and the sum of the values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stat {
    pub n: u32,
    pub max: u32,
    pub sum: u64,
}

impl Stat {
    pub fn add(&mut self, value: u32) {
        self.n = self.n.saturating_add(1);
        self.max = self.max.max(value);
        self.sum = self.sum.saturating_add(u64::from(value));
    }
}

/// A count, the largest value and the median of the first [`KEPT`] values (milliseconds): the
/// median of a session with more samples is the median of its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Samples {
    n: u32,
    max: u32,
    kept: [u16; KEPT],
}

impl Default for Samples {
    fn default() -> Samples {
        Samples::new()
    }
}

impl Samples {
    pub const fn new() -> Samples {
        Samples {
            n: 0,
            max: 0,
            kept: [0; KEPT],
        }
    }

    pub fn add(&mut self, value: u32) {
        if let Some(slot) = self.kept.get_mut(self.n as usize) {
            *slot = u16::try_from(value).unwrap_or(u16::MAX);
        }
        self.n = self.n.saturating_add(1);
        self.max = self.max.max(value);
    }

    pub const fn n(&self) -> u32 {
        self.n
    }

    pub const fn max(&self) -> u32 {
        self.max
    }

    /// The median of the kept samples (the upper middle one for an even count).
    pub fn p50(&self) -> Option<u32> {
        let len = (self.n as usize).min(KEPT);
        let mut sorted = self.kept;
        let part = sorted.get_mut(..len)?;
        crate::sorted::ordered(part);
        part.get(len / 2).copied().map(u32::from)
    }

    /// `n/p50/max`, with `na` for an empty set.
    pub fn text(&self) -> String {
        match self.p50() {
            Some(p50) => format!("{}/{}/{}", self.n, p50, self.max),
            None => "0/na/na".to_string(),
        }
    }
}

impl fmt::Display for Stat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.n, self.max, self.sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_counts_the_largest_and_the_sum() {
        let mut stat = Stat::default();
        stat.add(30);
        stat.add(10);
        stat.add(55);
        assert_eq!(stat.to_string(), "3/55/95");
    }

    #[test]
    fn the_median_is_the_upper_middle_sample() {
        let mut s = Samples::new();
        assert_eq!(s.text(), "0/na/na");
        for v in [900, 100, 500] {
            s.add(v);
        }
        assert_eq!(s.text(), "3/500/900");
        s.add(700);
        assert_eq!(s.p50(), Some(700));
    }

    #[test]
    fn samples_past_the_kept_ones_still_count_and_move_the_maximum() {
        let mut s = Samples::new();
        for _ in 0..KEPT {
            s.add(10);
        }
        s.add(5_000);
        assert_eq!(
            (s.n(), s.max(), s.p50()),
            (KEPT as u32 + 1, 5_000, Some(10))
        );
        let mut big = Samples::new();
        big.add(1_000_000);
        assert_eq!(big.p50(), Some(u32::from(u16::MAX)));
        assert_eq!(big.max(), 1_000_000);
    }

    #[test]
    fn the_counters_do_not_overflow() {
        let mut stat = Stat {
            n: u32::MAX,
            max: 0,
            sum: u64::MAX,
        };
        stat.add(7);
        assert_eq!((stat.n, stat.sum), (u32::MAX, u64::MAX));
    }
}
