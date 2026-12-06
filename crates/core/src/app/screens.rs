// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sleep sequence and the screens that end the awake time.

use super::{App, Effect, Screen, SleepReason, Timer};
use crate::sleep;
use crate::time::Millis;

impl App {
    /// The sleep sequence starts: the Standby scene is drawn with a full refresh (it is a new
    /// screen) and the executor does the rest. Standby has no deadline.
    pub(super) fn begin_sleep(&mut self, now: Millis, reason: SleepReason, fx: &mut Vec<Effect>) {
        self.play = None;
        self.reminder_sleeping(now, fx);
        self.enter(now, Screen::Standby, fx);
        fx.push(Effect::Render);
        self.sleep_measure(now, fx);
        fx.push(Effect::EnterDeepSleep(reason));
    }

    /// A button went down while the sleep sequence ran: the device was awake after all; Standby
    /// is drawn away and the press is handled normally. The path is forgotten: Home shows.
    pub(super) fn cancel_sleep(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        fx.push(Effect::CancelSleep);
        self.path.clear();
        self.goto(now, Screen::Home, fx);
    }

    /// The executor found the wake button held and did not sleep: back to Home, one more try after
    /// `K_SLEEP_RETRY`. The "unsupported hardware" screen stays on the panel and
    /// only the sleep is tried again: the device wakes with the button still down.
    pub(super) fn on_sleep_refused(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let retry = now.saturating_add(sleep::retry_period());
        match self.screen {
            Screen::Standby => {
                self.path.clear();
                self.goto(now, Screen::Home, fx);
                self.timers.set(Timer::Idle, retry);
            }
            Screen::Unsupported | Screen::Hello | Screen::Locked => {
                self.timers.set(Timer::Idle, retry);
            }
            _ => {}
        }
    }
}
