// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which kind of panel update the next frame needs.
//!
//! Skipping a frame that equals the last one is decided before this: the planner
//! only sees frames that will be shown.

use crate::ports::RefreshMode;
use crate::settings::DrawMode;

/// Whether a screen is mostly light or inverted (white on black); a change between them needs a
/// full refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Light,
    Inverted,
}

/// How the last frame was drawn: a mode change needs a full refresh first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Drawn {
    /// A full refresh, or nothing shown yet: any partial mode may follow.
    #[default]
    Clean,
    /// The controller's own partial waveform.
    Normal,
    /// A fast update with this many scans per changed pixel.
    Fast(u8),
}

/// What the panel currently shows, as far as the planner needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RefreshState {
    shown: Option<Tone>,
    partials_since_full: u8,
    drawn: Drawn,
}

impl RefreshState {
    /// Nothing shown since boot (the panel keeps its last image through deep sleep, but the
    /// controller's previous-image RAM is lost).
    pub const fn new() -> RefreshState {
        RefreshState {
            shown: None,
            partials_since_full: 0,
            drawn: Drawn::Clean,
        }
    }

    /// Records that a frame of `tone` was shown with `mode`. Call it only after the panel reported
    /// success; after a failure call [`RefreshState::invalidate`] instead.
    pub fn shown(&mut self, mode: RefreshMode, tone: Tone) {
        self.shown = Some(tone);
        self.partials_since_full = match mode {
            RefreshMode::Full => 0,
            RefreshMode::Partial | RefreshMode::Fast { .. } => {
                self.partials_since_full.saturating_add(1)
            }
        };
        self.drawn = match mode {
            RefreshMode::Full => Drawn::Clean,
            RefreshMode::Partial => Drawn::Normal,
            RefreshMode::Fast { scans } => Drawn::Fast(scans),
        };
    }

    /// Whether a partial update in `draw` may follow what is on the panel without a full refresh
    /// first (a mode change takes effect at a full refresh).
    fn follows(&self, draw: DrawMode) -> bool {
        match (self.drawn, draw.scans()) {
            (Drawn::Clean, _) | (Drawn::Normal, None) => true,
            (Drawn::Fast(was), Some(scans)) => was == scans,
            (Drawn::Normal, Some(_)) | (Drawn::Fast(_), None) => false,
        }
    }

    /// The panel's content is unknown (a refresh failed): the next frame is a full refresh.
    pub fn invalidate(&mut self) {
        *self = RefreshState::new();
    }

    /// Partial updates since the last full one.
    pub const fn partials_since_full(&self) -> u8 {
        self.partials_since_full
    }
}

/// What the application changed since the last frame it asked for, beyond the pixels: whether the
/// screen it moved to needs a full refresh whatever the count (Home entered, the Standby frame). Changes that belong to frames replaced before they were shown add up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Change {
    pub full: bool,
}

impl Change {
    pub const NONE: Change = Change { full: false };

    /// Both changes: a frame that replaces an unseen one carries what the unseen one carried.
    pub const fn or(self, other: Change) -> Change {
        Change {
            full: self.full || other.full,
        }
    }

    pub const fn is_none(self) -> bool {
        !self.full
    }
}

/// `Full` for the first frame since boot, when the effective tone changes, when `change` asks
/// for it, or after `every` partial updates (the `REFRESH` setting); `Partial` otherwise. This
/// is the plan of `DRAW MODE` `NORMAL`.
pub fn plan(state: &RefreshState, next: Tone, change: Change, every: u8) -> RefreshMode {
    plan_drawn(state, next, change, every, DrawMode::Normal)
}

/// [`plan`] in a draw mode: the partial updates of `FAST` and `SUPER FAST` are
/// `Fast`; everything that is a full refresh in `NORMAL` stays one, and so does the first frame
/// after the mode changed.
pub fn plan_drawn(
    state: &RefreshState,
    next: Tone,
    change: Change,
    every: u8,
    draw: DrawMode,
) -> RefreshMode {
    match state.shown {
        Some(shown)
            if shown == next
                && !change.full
                && state.partials_since_full < every
                && state.follows(draw) =>
        {
            match draw.scans() {
                Some(scans) => RefreshMode::Fast { scans },
                None => RefreshMode::Partial,
            }
        }
        _ => RefreshMode::Full,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{P_FULL_REFRESH_EVERY, P_FULL_REFRESH_STEPS};
    use crate::settings::DrawMode;
    use proptest::prelude::*;
    use RefreshMode::{Full, Partial};
    use Tone::{Inverted, Light};

    const HOME: Change = Change { full: true };

    /// Plans and records one successful frame with the default count.
    fn show(state: &mut RefreshState, tone: Tone) -> RefreshMode {
        show_with(state, tone, Change::NONE, P_FULL_REFRESH_EVERY)
    }

    fn show_with(state: &mut RefreshState, tone: Tone, change: Change, every: u8) -> RefreshMode {
        let mode = plan(state, tone, change, every);
        state.shown(mode, tone);
        mode
    }

    fn count(modes: &[RefreshMode], wanted: RefreshMode) -> usize {
        modes.iter().filter(|&&m| m == wanted).count()
    }

    #[test]
    fn the_first_frame_since_boot_is_full_in_either_tone() {
        let every = P_FULL_REFRESH_EVERY;
        assert_eq!(plan(&RefreshState::new(), Light, Change::NONE, every), Full);
        assert_eq!(
            plan(&RefreshState::new(), Inverted, Change::NONE, every),
            Full
        );
    }

    #[test]
    fn a_full_refresh_is_due_after_every_partials_for_each_step_of_the_setting() {
        for &every in P_FULL_REFRESH_STEPS {
            let mut s = RefreshState::new();
            assert_eq!(show_with(&mut s, Light, Change::NONE, every), Full);
            for n in 1..=every {
                assert_eq!(
                    show_with(&mut s, Light, Change::NONE, every),
                    Partial,
                    "partial {n} of {every}"
                );
            }
            assert_eq!(s.partials_since_full(), every);
            assert_eq!(show_with(&mut s, Light, Change::NONE, every), Full);
            assert_eq!(s.partials_since_full(), 0);
            assert_eq!(show_with(&mut s, Light, Change::NONE, every), Partial);
        }
    }

    #[test]
    fn the_default_count_is_the_first_step() {
        assert_eq!(P_FULL_REFRESH_EVERY, 80);
        assert_eq!(P_FULL_REFRESH_STEPS, [80, 50, 30]);
    }

    #[test]
    fn lowering_the_count_below_the_partials_already_shown_makes_the_next_frame_full() {
        let mut s = RefreshState::new();
        show_with(&mut s, Light, Change::NONE, 80);
        for _ in 0..40 {
            show_with(&mut s, Light, Change::NONE, 80);
        }
        assert_eq!(plan(&s, Light, Change::NONE, 50), Partial);
        assert_eq!(plan(&s, Light, Change::NONE, 30), Full);
    }

    #[test]
    fn a_tone_change_is_full_in_both_directions_and_restarts_the_count() {
        let mut s = RefreshState::new();
        show(&mut s, Light);
        show(&mut s, Light);
        show(&mut s, Light);
        assert_eq!(show(&mut s, Inverted), Full);
        assert_eq!(s.partials_since_full(), 0);
        assert_eq!(show(&mut s, Inverted), Partial);
        assert_eq!(show(&mut s, Light), Full);
        assert_eq!(show(&mut s, Light), Partial);
    }

    #[test]
    fn planning_alone_changes_nothing() {
        let mut s = RefreshState::new();
        show(&mut s, Light);
        let before = s;
        let every = P_FULL_REFRESH_EVERY;
        assert_eq!(plan(&s, Light, Change::NONE, every), Partial);
        assert_eq!(plan(&s, Inverted, Change::NONE, every), Full);
        assert_eq!(s, before);
    }

    #[test]
    fn a_full_change_forces_a_full_refresh_in_the_same_tone_and_restarts_the_count() {
        let mut s = RefreshState::new();
        show(&mut s, Light);
        show(&mut s, Light);
        let every = P_FULL_REFRESH_EVERY;
        assert_eq!(plan(&s, Light, Change::NONE, every), Partial);
        assert_eq!(plan(&s, Light, HOME, every), Full);
        s.shown(Full, Light);
        assert_eq!(s.partials_since_full(), 0);
        assert_eq!(plan(&s, Light, Change::NONE, every), Partial);
    }

    #[test]
    fn changes_of_replaced_frames_add_up() {
        assert!(Change::NONE.is_none());
        assert_eq!(Change::NONE.or(Change::NONE), Change::NONE);
        assert_eq!(Change::NONE.or(HOME), HOME);
        assert_eq!(HOME.or(Change::NONE), HOME);
        assert!(!HOME.is_none());
    }

    #[test]
    fn after_a_failed_refresh_the_next_frame_is_full() {
        let mut s = RefreshState::new();
        show(&mut s, Light);
        show(&mut s, Light);
        s.invalidate();
        assert_eq!(show(&mut s, Light), Full);
        assert_eq!(show(&mut s, Light), Partial);
    }

    #[test]
    fn a_recording_session_costs_one_full_refresh_per_tone_change_and_per_period() {
        for &every in P_FULL_REFRESH_STEPS {
            let period = usize::from(every) + 1;
            let ticks = 400;
            let mut s = RefreshState::new();
            let mut modes = vec![show_with(&mut s, Light, HOME, every)];
            modes.push(show_with(&mut s, Inverted, Change::NONE, every));
            for _ in 0..ticks {
                modes.push(show_with(&mut s, Inverted, Change::NONE, every));
            }
            modes.push(show_with(&mut s, Light, HOME, every));
            // Home, the inverted screen, the ticks (a full refresh at every `period`-th frame
            // after the inverted screen appeared), Home again
            let period_fulls = ticks / period;
            assert_eq!(modes[..2], [Full, Full]);
            assert_eq!(
                count(&modes[2..2 + ticks], Full),
                period_fulls,
                "every {every}"
            );
            assert_eq!(count(&modes[2..2 + ticks], Partial), ticks - period_fulls);
            assert_eq!(modes[2 + ticks], Full);
            assert_eq!(count(&modes, Full), 3 + period_fulls);
        }
    }

    #[test]
    fn a_walk_through_screens_other_than_home_is_all_partials() {
        let mut s = RefreshState::new();
        assert_eq!(show_with(&mut s, Light, HOME, 80), Full);
        // Home -> Menu -> Memos -> detail -> dialog: no screen of these asks for a full refresh
        for _ in 0..4 {
            assert_eq!(show_with(&mut s, Light, Change::NONE, 80), Partial);
        }
        assert_eq!(show_with(&mut s, Light, HOME, 80), Full);
    }

    #[test]
    fn a_long_list_session_has_a_full_refresh_every_period() {
        for &every in P_FULL_REFRESH_STEPS {
            let period = usize::from(every) + 1;
            let mut s = RefreshState::new();
            let modes: Vec<_> = (0..300)
                .map(|_| show_with(&mut s, Light, Change::NONE, every))
                .collect();
            let fulls: Vec<_> = (0..modes.len()).filter(|&i| modes[i] == Full).collect();
            let expected: Vec<_> = (0..modes.len()).step_by(period).collect();
            assert_eq!(fulls, expected, "every {every}");
            assert_eq!(count(&modes, Partial), modes.len() - expected.len());
        }
    }

    fn show_drawn(
        state: &mut RefreshState,
        tone: Tone,
        change: Change,
        draw: DrawMode,
    ) -> RefreshMode {
        let mode = plan_drawn(state, tone, change, P_FULL_REFRESH_EVERY, draw);
        state.shown(mode, tone);
        mode
    }

    const FAST: RefreshMode = RefreshMode::Fast { scans: 8 };
    const SUPER: RefreshMode = RefreshMode::Fast { scans: 5 };

    #[test]
    fn normal_plans_exactly_as_before() {
        let mut s = RefreshState::new();
        assert_eq!(
            show_drawn(&mut s, Light, Change::NONE, DrawMode::Normal),
            Full
        );
        assert_eq!(
            show_drawn(&mut s, Light, Change::NONE, DrawMode::Normal),
            Partial
        );
        assert_eq!(
            plan_drawn(&s, Light, Change::NONE, 80, DrawMode::Normal),
            plan(&s, Light, Change::NONE, 80)
        );
    }

    /// The first picture of a wake, every Home arrival and a tone change stay the OTP full
    /// refresh in every mode; only the partials become fast.
    #[test]
    fn the_fast_modes_change_only_the_partials() {
        for (draw, fast) in [(DrawMode::Fast, FAST), (DrawMode::SuperFast, SUPER)] {
            let mut s = RefreshState::new();
            assert_eq!(show_drawn(&mut s, Light, HOME, draw), Full, "first frame");
            assert_eq!(show_drawn(&mut s, Light, Change::NONE, draw), fast);
            assert_eq!(show_drawn(&mut s, Light, Change::NONE, draw), fast);
            assert_eq!(show_drawn(&mut s, Light, HOME, draw), Full, "Home arrival");
            assert_eq!(show_drawn(&mut s, Light, Change::NONE, draw), fast);
            assert_eq!(
                show_drawn(&mut s, Inverted, Change::NONE, draw),
                Full,
                "tone"
            );
            assert_eq!(show_drawn(&mut s, Inverted, Change::NONE, draw), fast);
        }
    }

    #[test]
    fn fast_updates_count_toward_the_full_refresh_every_period() {
        let mut s = RefreshState::new();
        show_drawn(&mut s, Light, Change::NONE, DrawMode::SuperFast);
        for n in 1..=P_FULL_REFRESH_EVERY {
            assert_eq!(
                show_drawn(&mut s, Light, Change::NONE, DrawMode::SuperFast),
                SUPER,
                "fast {n}"
            );
        }
        assert_eq!(s.partials_since_full(), P_FULL_REFRESH_EVERY);
        assert_eq!(
            show_drawn(&mut s, Light, Change::NONE, DrawMode::SuperFast),
            Full
        );
        assert_eq!(s.partials_since_full(), 0);
        assert_eq!(
            show_drawn(&mut s, Light, Change::NONE, DrawMode::SuperFast),
            SUPER
        );
    }

    /// After a change of the mode the next screen change is a full refresh, and
    /// the one after it is in the new mode.
    #[test]
    fn a_mode_change_makes_the_next_frame_a_full_refresh() {
        let modes = [DrawMode::Normal, DrawMode::Fast, DrawMode::SuperFast];
        for from in modes {
            for to in modes {
                let mut s = RefreshState::new();
                show_drawn(&mut s, Light, Change::NONE, from);
                show_drawn(&mut s, Light, Change::NONE, from);
                let next = show_drawn(&mut s, Light, Change::NONE, to);
                let expected = if from == to {
                    match to.scans() {
                        Some(scans) => RefreshMode::Fast { scans },
                        None => Partial,
                    }
                } else {
                    Full
                };
                assert_eq!(next, expected, "{from:?} to {to:?}");
                let after = show_drawn(&mut s, Light, Change::NONE, to);
                assert_ne!(
                    after, Full,
                    "{from:?} to {to:?}: the full refresh is a one-off"
                );
            }
        }
    }

    #[test]
    fn a_full_refresh_is_clean_for_any_mode_and_a_failure_starts_over() {
        let mut s = RefreshState::new();
        show_drawn(&mut s, Light, Change::NONE, DrawMode::Normal);
        s.shown(Full, Light);
        assert_eq!(
            plan_drawn(&s, Light, Change::NONE, 80, DrawMode::Fast),
            FAST
        );
        assert_eq!(
            plan_drawn(&s, Light, Change::NONE, 80, DrawMode::Normal),
            Partial
        );
        s.shown(FAST, Light);
        s.invalidate();
        assert_eq!(
            plan_drawn(&s, Light, Change::NONE, 80, DrawMode::Fast),
            Full
        );
        assert_eq!(s, RefreshState::new());
    }

    proptest! {
        #[test]
        fn never_more_than_the_limit_of_partials_in_a_row(
            frames in prop::collection::vec((any::<bool>(), any::<bool>()), 1..400),
            step in 0..P_FULL_REFRESH_STEPS.len(),
            draw in 0..3usize,
        ) {
            let draw = DrawMode::ALL[draw];
            let every = P_FULL_REFRESH_STEPS[step];
            let mut s = RefreshState::new();
            let mut previous: Option<Tone> = None;
            let mut run = 0u8;
            for (inverted, home) in frames {
                let tone = if inverted { Inverted } else { Light };
                let change = Change { full: home };
                let mode = plan_drawn(&s, tone, change, every, draw);
                s.shown(mode, tone);
                prop_assert_eq!(
                    mode == Full,
                    previous != Some(tone) || home || run >= every
                );
                if mode != Full {
                    prop_assert_eq!(mode == Partial, draw == DrawMode::Normal);
                }
                run = if mode == Full { 0 } else { run + 1 };
                prop_assert!(run <= every);
                previous = Some(tone);
            }
        }
    }
}
