// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Battery reading as handed to the app, and the estimator that produces it.

use crate::params::{Millivolts, P_BAT_BARS, P_BAT_CURVE, P_BAT_CUTOFF, P_BAT_SMOOTH, P_BAT_VALID};

pub mod shown;

/// One smoothed battery measurement, or no reading at all (the indicator is hidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryReading {
    sample: Option<(u16, u8)>,
}

impl BatteryReading {
    pub const fn none() -> BatteryReading {
        BatteryReading { sample: None }
    }

    /// `None` if `percent` is above 100.
    pub const fn new(millivolts: u16, percent: u8) -> Option<BatteryReading> {
        if percent > 100 {
            return None;
        }
        Some(BatteryReading {
            sample: Some((millivolts, percent)),
        })
    }

    pub const fn is_none(&self) -> bool {
        self.sample.is_none()
    }

    /// Cell voltage in millivolts.
    pub const fn millivolts(&self) -> Option<u16> {
        match self.sample {
            Some((mv, _)) => Some(mv),
            None => None,
        }
    }

    /// The exact estimate; every check (cut-off, web floor, queue) reads this one.
    pub const fn percent(&self) -> Option<u8> {
        match self.sample {
            Some((_, percent)) => Some(percent),
            None => None,
        }
    }

    /// The percent every display shows: [`shown_percent`] of the estimate.
    pub fn shown_percent(&self) -> Option<u8> {
        self.percent().map(shown_percent)
    }
}

impl BatteryReading {
    /// Bars of the battery icon: one for every `P_BAT_BARS` threshold the percent is strictly
    /// above (3, 2, 1 or 0); `None` without a reading, where the indicator is hidden.
    pub fn bars(&self) -> Option<u8> {
        self.percent().map(bars_for)
    }
}

/// The estimate rounded to the nearest ten for display: `0`…`4`
/// is 0, `5`…`14` is 10, …, `85`…`94` is 90 and `95`…`100` is 100.
pub const fn shown_percent(percent: u8) -> u8 {
    let percent = if percent > 100 { 100 } else { percent };
    (percent + 5) / 10 * 10
}

/// Number of `P_BAT_BARS` thresholds that `percent` is strictly above.
pub fn bars_for(percent: u8) -> u8 {
    P_BAT_BARS.iter().filter(|&&t| percent > t).count() as u8
}

/// Resting cell voltage to percent through `P_BAT_CURVE`: linear between the points, rounded to
/// the nearest percent, 0 below the first point and 100 above the last.
pub fn percent_for(cell: Millivolts) -> u8 {
    let mv = u32::from(cell.get());
    let (first, last) = (P_BAT_CURVE[0], P_BAT_CURVE[P_BAT_CURVE.len() - 1]);
    if cell <= first.0 {
        return first.1;
    }
    if cell >= last.0 {
        return last.1;
    }
    for pair in P_BAT_CURVE.windows(2) {
        let ((v0, p0), (v1, p1)) = (pair[0], pair[1]);
        if cell <= v1 {
            let span = u32::from(v1.get() - v0.get());
            let rise = u32::from(p1 - p0) * (mv - u32::from(v0.get()));
            return p0 + ((2 * rise + span) / (2 * span)) as u8;
        }
    }
    last.1
}

/// Turns raw ADC samples into a smoothed cell voltage and percent.
///
/// The state lives for one boot: the first accepted measurement seeds it, nothing is stored across
/// deep sleep. It is only fed when a screen is drawn and at each recording tick, never on a timer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimator {
    smoothed_mv: Option<f32>,
}

impl Estimator {
    /// The voltage divider on the board halves the cell voltage.
    pub const DIVIDER: u32 = 2;

    pub const fn new() -> Estimator {
        Estimator { smoothed_mv: None }
    }

    /// Feeds one measurement: `samples_mv` are the raw readings at the ADC pin
    /// (`BatterySensor::sample_mv`).
    ///
    /// Takes the median, applies the divider and rejects a value outside `P_BAT_VALID` (and an
    /// empty list): such a measurement gives [`BatteryReading::none`] for this draw and leaves the
    /// smoothed state as it was. Otherwise the smoothed voltage moves `P_BAT_SMOOTH` of the way
    /// to the new value (the first accepted one seeds it) and the reading is built from it.
    pub fn update(&mut self, samples_mv: &[u16]) -> BatteryReading {
        let Some(cell) = cell_mv(samples_mv) else {
            return BatteryReading::none();
        };
        let new = cell as f32;
        let smoothed = match self.smoothed_mv {
            Some(old) => old + P_BAT_SMOOTH * (new - old),
            None => new,
        };
        self.smoothed_mv = Some(smoothed);
        self.reading()
    }

    /// The reading of the smoothed state; `none` before the first accepted measurement.
    pub fn reading(&self) -> BatteryReading {
        match self.smoothed_cell() {
            Some(cell) => BatteryReading::new(cell.get(), percent_for(cell))
                .unwrap_or_else(BatteryReading::none),
            None => BatteryReading::none(),
        }
    }

    /// Whether the smoothed cell voltage is at or below `P_BAT_CUTOFF`.
    /// Smoothing keeps a load dip from stopping a recording; `false` without any accepted
    /// measurement, because nothing is known then.
    pub fn below_cutoff(&self) -> bool {
        self.smoothed_cell()
            .is_some_and(|cell| cell <= P_BAT_CUTOFF)
    }

    fn smoothed_cell(&self) -> Option<Millivolts> {
        self.smoothed_mv
            .map(|mv| Millivolts::new(mv.round() as u16))
    }
}

impl Default for Estimator {
    fn default() -> Self {
        Estimator::new()
    }
}

/// The cell voltage of one measurement: the median of the samples times the divider; `None` for
/// no samples or a value outside `P_BAT_VALID`.
fn cell_mv(samples_mv: &[u16]) -> Option<u32> {
    let cell = median(samples_mv)? * Estimator::DIVIDER;
    let (low, high) = P_BAT_VALID;
    (u32::from(low.get())..=u32::from(high.get()))
        .contains(&cell)
        .then_some(cell)
}

/// The percent of one measurement on its own, with no smoothing: what [`shown::ShownLevel`] is
/// fed. `None` where [`Estimator::update`] would give no reading.
pub fn measured_percent(samples_mv: &[u16]) -> Option<u8> {
    let cell = cell_mv(samples_mv)?;
    Some(percent_for(Millivolts::new(cell as u16)))
}

/// Median of the samples (the mean of the two middle ones, rounded down, for an even count).
fn median(samples: &[u16]) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    crate::sorted::ordered(&mut sorted);
    let mid = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        u32::from(sorted[mid])
    } else {
        (u32::from(sorted[mid - 1]) + u32::from(sorted[mid])) / 2
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_has_no_values() {
        let r = BatteryReading::none();
        assert!(r.is_none());
        assert_eq!((r.millivolts(), r.percent()), (None, None));
    }

    #[test]
    fn the_shown_percent_is_the_nearest_ten_and_a_hundred_only_from_95() {
        for (exact, shown) in [
            (0, 0),
            (4, 0),
            (5, 10),
            (14, 10),
            (15, 20),
            (49, 50),
            (50, 50),
            (84, 80),
            (85, 90),
            (94, 90),
            (95, 100),
            (99, 100),
            (100, 100),
        ] {
            assert_eq!(shown_percent(exact), shown, "{exact}");
        }
        for exact in 0..=100u8 {
            let shown = shown_percent(exact);
            assert_eq!(shown % 10, 0);
            assert!(shown.abs_diff(exact) <= 5, "{exact}");
            assert!(shown >= shown_percent(exact.saturating_sub(1)));
        }
    }

    #[test]
    fn a_reading_keeps_the_exact_percent_and_shows_the_rounded_one() {
        let reading = BatteryReading::new(3912, 94).expect("reading");
        assert_eq!(
            (reading.percent(), reading.shown_percent(), reading.bars()),
            (Some(94), Some(90), Some(3))
        );
        assert_eq!(BatteryReading::none().shown_percent(), None);
    }

    #[test]
    fn new_keeps_values_and_checks_percent() {
        let r = BatteryReading::new(3790, 50);
        assert_eq!(
            r.map(|r| (r.millivolts(), r.percent())),
            Some((Some(3790), Some(50)))
        );
        assert!(BatteryReading::new(4200, 100).is_some());
        assert!(BatteryReading::new(3400, 0).is_some());
        assert_eq!(BatteryReading::new(4200, 101), None);
    }

    use proptest::prelude::*;

    fn mv(v: u16) -> Millivolts {
        Millivolts::new(v)
    }

    /// Samples for a cell at an even `cell_mv` (the pin sees half).
    fn at(cell_mv: u16) -> [u16; 3] {
        [cell_mv / 2; 3]
    }

    #[test]
    fn curve_returns_every_point_exactly() {
        for &(v, p) in &P_BAT_CURVE {
            assert_eq!(percent_for(v), p, "{} mV", v.get());
        }
    }

    #[test]
    fn curve_interpolates_each_segment_and_rounds_to_nearest() {
        // 3450..3545 mV: 0..5 % (about 0.053 % per mV)
        assert_eq!(percent_for(mv(3459)), 0);
        assert_eq!(percent_for(mv(3460)), 1);
        assert_eq!(percent_for(mv(3500)), 3);
        // 3545..3625: 5..10
        assert_eq!(percent_for(mv(3590)), 8);
        // 3625..3685: 10..20
        assert_eq!(percent_for(mv(3655)), 15);
        // 3685..3715: 20..30
        assert_eq!(percent_for(mv(3700)), 25);
        // 3715..3735: 30..40
        assert_eq!(percent_for(mv(3725)), 35);
        // 3735..3765: 40..50
        assert_eq!(percent_for(mv(3750)), 45);
        // 3765..3815: 50..60
        assert_eq!(percent_for(mv(3790)), 55);
        // 3815..3885: 60..70
        assert_eq!(percent_for(mv(3850)), 65);
        // 3885..3945: 70..80
        assert_eq!(percent_for(mv(3915)), 75);
        // 3945..4045: 80..90
        assert_eq!(percent_for(mv(3995)), 85);
        // 4045..4090: 90..95
        assert_eq!(percent_for(mv(4065)), 92);
        // 4090..4200: 95..100
        assert_eq!(percent_for(mv(4150)), 98);
    }

    #[test]
    fn curve_clamps_outside_its_ends() {
        assert_eq!(percent_for(mv(0)), 0);
        assert_eq!(percent_for(mv(3449)), 0);
        assert_eq!(percent_for(mv(4200)), 100);
        assert_eq!(percent_for(mv(4201)), 100);
        assert_eq!(percent_for(mv(4500)), 100);
    }

    proptest! {
        #[test]
        fn curve_never_decreases_and_stays_within_100(a in 0u16..=5000, b in 0u16..=5000) {
            let (lo, hi) = (a.min(b), a.max(b));
            prop_assert!(percent_for(mv(lo)) <= percent_for(mv(hi)));
            prop_assert!(percent_for(mv(hi)) <= 100);
        }
    }

    #[test]
    fn bars_change_strictly_above_each_threshold() {
        for (percent, bars) in [
            (0, 0),
            (10, 0),
            (11, 1),
            (33, 1),
            (34, 2),
            (66, 2),
            (67, 3),
            (100, 3),
        ] {
            assert_eq!(bars_for(percent), bars, "{percent} %");
        }
        assert_eq!(
            BatteryReading::new(3790, 55).and_then(|r| r.bars()),
            Some(2)
        );
        assert_eq!(BatteryReading::none().bars(), None);
    }

    #[test]
    fn median_ignores_outliers_and_order() {
        let mut samples = vec![1900u16; 21];
        for (i, s) in samples.iter_mut().enumerate().take(8) {
            *s = if i % 2 == 0 { 0 } else { 4095 };
        }
        let mut e = Estimator::new();
        assert_eq!(e.update(&samples).millivolts(), Some(3800));
        assert_eq!(median(&[5, 1, 3]), Some(3));
        assert_eq!(median(&[4, 1, 3, 2]), Some(2));
        assert_eq!(median(&[7]), Some(7));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn divider_doubles_the_pin_voltage() {
        let r = Estimator::new().update(&[1895; 21]);
        assert_eq!(r.millivolts(), Some(3790));
        assert_eq!(r.percent(), Some(55));
    }

    #[test]
    fn measurements_outside_the_valid_range_are_no_reading() {
        for (pin, accepted) in [(1399u16, false), (1400, true), (2250, true), (2251, false)] {
            let r = Estimator::new().update(&[pin; 5]);
            assert_eq!(!r.is_none(), accepted, "{pin} mV at the pin");
        }
        assert!(Estimator::new().update(&[]).is_none());
        assert!(Estimator::new().update(&[0; 21]).is_none());
        assert!(Estimator::new().update(&[u16::MAX; 21]).is_none());
    }

    #[test]
    fn a_rejected_measurement_leaves_the_state_alone() {
        let mut e = Estimator::new();
        let before = e.update(&at(3900));
        assert!(e.update(&at(100)).is_none());
        assert!(e.update(&[]).is_none());
        assert_eq!(e.reading(), before);
    }

    #[test]
    fn nothing_is_known_before_the_first_measurement() {
        let e = Estimator::new();
        assert!(e.reading().is_none());
        assert!(!e.below_cutoff());
    }

    #[test]
    fn first_measurement_seeds_and_later_ones_move_by_the_smoothing_weight() {
        let mut e = Estimator::new();
        assert_eq!(e.update(&at(4000)).millivolts(), Some(4000));
        // 4000 + 0.18 * (3800 - 4000) = 3964
        assert_eq!(e.update(&at(3800)).millivolts(), Some(3964));
        // 3964 + 0.18 * (3800 - 3964) = 3934.48
        assert_eq!(e.update(&at(3800)).millivolts(), Some(3934));
    }

    #[test]
    fn smoothing_converges_to_a_steady_voltage_from_either_side() {
        for (seed, target) in [(4150u16, 3700u16), (3500, 4100)] {
            let mut e = Estimator::new();
            e.update(&at(seed));
            let mut last = e.reading();
            for _ in 0..60 {
                last = e.update(&at(target));
            }
            assert_eq!(last.millivolts(), Some(target), "{seed} -> {target}");
        }
    }

    #[test]
    fn cutoff_applies_at_and_below_the_limit_of_the_smoothed_voltage() {
        for (cell, expected) in [(3454u16, false), (3452, false), (3450, true), (3448, true)] {
            let mut e = Estimator::new();
            e.update(&at(cell));
            assert_eq!(e.below_cutoff(), expected, "{cell} mV");
        }
    }

    #[test]
    fn a_load_dip_does_not_trip_the_cutoff_but_a_sustained_drop_does() {
        let mut e = Estimator::new();
        e.update(&at(3700));
        e.update(&at(3400));
        assert!(!e.below_cutoff());
        for _ in 0..30 {
            e.update(&at(3400));
        }
        assert!(e.below_cutoff());
    }
}
