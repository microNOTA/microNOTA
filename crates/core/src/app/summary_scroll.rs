// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The workbench summary's scroll in the application. One
//! timer, `Timer::SummaryScroll`: armed `P_SUMMARY_PAUSE` after the workbench is drawn with the cursor
//! on `PLAY` or `DELETE` while the summary has more lines than the middle has rows (the UI's measure,
//! `Pager::bench`) and nothing plays; each firing moves the summary up by one line (one partial
//! refresh, `P_SUMMARY_SCROLL` to the next), rests `P_SUMMARY_PAUSE` on the first and on the last
//! line, and starts over. **A step is not a press**: it never calls `touch`, so `Timer::Idle` ends the
//! scroll at the same time with and without it, and the timer is armed only while `Timer::Idle` is (a
//! screen that never sleeps does not scroll). `summary_settle` runs at the end of every event but a
//! step: a gesture that acted or a redraw puts the summary back on its first line and starts the rest
//! again (a scroll that had moved is drawn back in one partial); while the rail's collapse is still
//! to come it waits, because the collapse changes the width of the lines.

use super::{App, Effect, Screen, Timer};
use crate::params::{P_SUMMARY_PAUSE, P_SUMMARY_SCROLL};
use crate::time::Millis;
use crate::view::{Bench, Panel, PlayState, Stop};

/// What the application keeps of the scroll.
#[derive(Debug, Default)]
pub(super) struct Flow {
    /// The first summary line shown.
    first: usize,
    /// The last first-line: the lines the middle cannot show (0: no scroll).
    last: usize,
    /// A gesture acted since the last settle.
    pressed: bool,
    /// The event being handled was a step: the settle leaves it alone.
    stepped: bool,
}

impl Flow {
    /// A gesture acted.
    pub(super) fn press(&mut self) {
        self.pressed = true;
    }
}

impl App {
    /// The first summary line to draw: 0 at rest, and whenever no step is pending.
    pub(super) fn summary_first(&self) -> usize {
        match self.timers.get(Timer::SummaryScroll) {
            Some(_) => self.summary.first,
            None => 0,
        }
    }

    /// `Timer::SummaryScroll`: one line up (or back to the top after the rest at the end), drawn as
    /// one partial refresh.
    pub(super) fn summary_step(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let flow = &mut self.summary;
        if flow.last == 0 || self.timers.get(Timer::Idle).is_none() {
            return;
        }
        flow.first = if flow.first >= flow.last {
            0
        } else {
            flow.first + 1
        };
        let rests = flow.first == 0 || flow.first == flow.last;
        let wait = if rests {
            P_SUMMARY_PAUSE
        } else {
            P_SUMMARY_SCROLL
        };
        flow.stepped = true;
        self.timers
            .set(Timer::SummaryScroll, now.saturating_add(wait));
        self.render_if_ready(now, fx);
    }

    /// Runs at the end of every event (see the module comment).
    pub(super) fn summary_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if std::mem::take(&mut self.summary.stepped) {
            return;
        }
        let drawn = fx.contains(&Effect::Render);
        if !(std::mem::take(&mut self.summary.pressed) || drawn) {
            return;
        }
        let moved = self.summary_first() > 0;
        self.timers.remove(Timer::SummaryScroll);
        self.summary.first = 0;
        self.summary.last = self.summary_overflow().unwrap_or(0);
        if self.summary.last > 0 {
            self.timers
                .set(Timer::SummaryScroll, now.saturating_add(P_SUMMARY_PAUSE));
        }
        if moved && !drawn {
            fx.push(Effect::Render);
        }
    }

    /// How many lines the summary on show cannot fit, when it is to scroll: the workbench with the
    /// cursor on `PLAY` or `DELETE`, nothing playing, no toast, the screen able to sleep (the scroll
    /// ends with the idle time).
    fn summary_overflow(&self) -> Option<usize> {
        let pager = self.memo.pager?;
        let waiting = self.timers.get(Timer::RailCollapse).is_some();
        if self.screen != Screen::MemoDetail
            || self.memo.view.is_card()
            || self.toast.is_some()
            || self.busy()
            || waiting
            || self.play_state() == PlayState::Playing
            || self.timers.get(Timer::Idle).is_none()
        {
            return None;
        }
        let view = self.workbench_on_show()?;
        let Panel::Summary(bullets) = &view.panel else {
            return None;
        };
        if !matches!(view.bench, Bench::Main(Stop::Play | Stop::Delete)) {
            return None;
        }
        let fit = (pager.bench)(view.chrome.rail, !view.pills.is_empty(), bullets);
        Some(fit.overflow()).filter(|&lines| lines > 0)
    }
}
