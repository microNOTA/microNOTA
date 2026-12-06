// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sideways scroll of the cursor's cut row: the pure
//! rule. A [`Cut`] is what the drawer measured (the title's area and the whole title's width), a
//! [`Plan`] the steps that bring the end into view, a [`Scroll`] the machine of one cursor stop
//! (start delay, steps, hold, jump back, passes). The `App` owns the timer and the redraws
//! (`app/marquee.rs`); the UI supplies the metrics through a [`Ruler`], so this file knows no font.

use crate::params::{
    P_MARQUEE_DELAY, P_MARQUEE_HOLD, P_MARQUEE_PASSES, P_MARQUEE_STEPS, P_MARQUEE_TICK,
};
use crate::time::Millis;
use crate::view::ViewModel;

/// What the drawer measured of the cursor's row when its title does not fit: the width of the
/// title's area and of the whole title, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub area: i32,
    pub text: i32,
}

/// The drawer's measure of a view: the cut of the cursor's row, `None` when there is none or the
/// title fits. `nota_ui::cut` is the one the firmware uses.
pub type Ruler = fn(&ViewModel) -> Option<Cut>;

/// The steps of one pass over a cut title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    step: i32,
    excess: i32,
}

impl Plan {
    /// `None` when the title fits its area. The step is an eighth of the area, or wider so that
    /// a pass has at most `P_MARQUEE_STEPS` steps.
    pub fn of(cut: Cut) -> Option<Plan> {
        let excess = cut.text.checked_sub(cut.area).filter(|&e| e > 0)?;
        let most = i32::from(P_MARQUEE_STEPS.max(1));
        let step = (cut.area / 8).max((excess + most - 1) / most).max(1);
        Some(Plan { step, excess })
    }

    /// Steps in one pass.
    pub fn steps(&self) -> u32 {
        ((self.excess + self.step - 1) / self.step) as u32
    }

    /// How far the text has moved after `n` steps; the last step ends exactly at the text's end.
    pub fn offset(&self, n: u32) -> i32 {
        (i32::try_from(n)
            .unwrap_or(i32::MAX)
            .saturating_mul(self.step))
        .min(self.excess)
    }
}

/// The scroll of one cursor stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scroll {
    plan: Plan,
    /// Steps taken in the pass on show.
    step: u32,
    /// Passes finished.
    pass: u8,
}

impl Scroll {
    /// The cursor arrived at `now`: the first step is due `P_MARQUEE_DELAY` later.
    pub fn start(plan: Plan, now: Millis) -> (Scroll, Millis) {
        let scroll = Scroll {
            plan,
            step: 0,
            pass: 0,
        };
        (scroll, now.saturating_add(P_MARQUEE_DELAY))
    }

    /// The deadline passed: one step (a partial refresh), or the jump back after the hold, which
    /// is one too. Returns the next deadline; `None` after the last pass.
    pub fn fire(&mut self, now: Millis) -> Option<Millis> {
        if self.step < self.plan.steps() {
            self.step += 1;
            let wait = if self.step == self.plan.steps() {
                P_MARQUEE_HOLD
            } else {
                P_MARQUEE_TICK
            };
            return Some(now.saturating_add(wait));
        }
        self.step = 0;
        self.pass += 1;
        (self.pass < P_MARQUEE_PASSES).then(|| now.saturating_add(P_MARQUEE_DELAY))
    }

    /// How far the title is scrolled now, in pixels.
    pub fn offset(&self) -> i32 {
        self.plan.offset(self.step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(area: i32, text: i32) -> Plan {
        Plan::of(Cut { area, text }).expect("cut")
    }

    #[test]
    fn a_title_that_fits_has_no_plan() {
        assert_eq!(
            Plan::of(Cut {
                area: 100,
                text: 100
            }),
            None
        );
        assert_eq!(
            Plan::of(Cut {
                area: 100,
                text: 60
            }),
            None
        );
    }

    #[test]
    fn the_step_is_an_eighth_of_the_area() {
        let plan = plan(120, 180);
        assert_eq!(plan.offset(1), 15);
        assert_eq!(plan.steps(), 4);
        assert_eq!(plan.offset(4), 60, "the last step ends at the text's end");
        assert_eq!(plan.offset(9), 60, "never beyond it");
    }

    #[test]
    fn a_very_long_title_is_bounded_by_p_marquee_steps() {
        let plan = plan(120, 1_000);
        assert_eq!(plan.steps(), u32::from(P_MARQUEE_STEPS));
        assert_eq!(plan.offset(plan.steps()), 880);
    }

    #[test]
    fn a_pass_takes_the_delay_the_ticks_the_hold_and_the_jump_back() {
        let plan = plan(120, 180);
        let (mut scroll, mut at) = Scroll::start(plan, Millis::new(10_000));
        assert_eq!(at, Millis::new(11_000));
        for n in 1..=plan.steps() {
            let next = scroll.fire(at).expect("goes on");
            assert_eq!(scroll.offset(), plan.offset(n));
            let wait = if n == plan.steps() {
                P_MARQUEE_HOLD
            } else {
                P_MARQUEE_TICK
            };
            assert_eq!(next, at.saturating_add(wait));
            at = next;
        }
        let next = scroll.fire(at).expect("a second pass");
        assert_eq!(scroll.offset(), 0, "jumped back");
        assert_eq!(next, at.saturating_add(P_MARQUEE_DELAY));
    }

    #[test]
    fn it_stops_after_the_last_pass_with_one_partial_less_than_the_bound() {
        let plan = plan(120, 1_000);
        let (mut scroll, mut at) = Scroll::start(plan, Millis::ZERO);
        let mut partials = 0;
        loop {
            partials += 1;
            match scroll.fire(at) {
                Some(next) => at = next,
                None => break,
            }
        }
        let bound = u32::from(P_MARQUEE_PASSES) * (u32::from(P_MARQUEE_STEPS) + 1);
        assert_eq!(partials, bound, "22 at the reference values");
        assert_eq!(scroll.offset(), 0);
    }
}
