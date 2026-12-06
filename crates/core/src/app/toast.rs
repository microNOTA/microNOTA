// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The toast overlay: an information panel over the screen on
//! show. It dismisses itself after `P_TOAST`; a short A or any B dismisses it at once and does
//! nothing else (the rule is in `App::act`). Only one is shown at a time. Entering a screen
//! removes it. The countdown loses one of its five segments every fifth of `P_TOAST`, one
//! partial refresh each. The toasts a sync session raises (the
//! pull's, the connectors') are shown only where `quiet_screen` is false: with the screen on, never
//! over a capture, and no frame or wake is made for them otherwise.

use super::{App, Effect, Screen, Timer, Toast};
use crate::connect::{Kinds, Slot};
use crate::params::P_TOAST;
use crate::sleep::SleepReason;
use crate::time::Millis;
use crate::view::{ToastKind, ToastView};

/// One segment of the countdown: a fifth of `P_TOAST`.
const STEP: Millis = Millis::new(P_TOAST.get() / ToastView::FULL as u64);

impl App {
    /// Shows `kind` over the screen on show, replacing an older toast.
    pub(super) fn show_toast(&mut self, now: Millis, kind: ToastKind, fx: &mut Vec<Effect>) {
        self.put_toast(now, kind, false, fx);
    }

    /// The toast of a recording that ended because the battery is low: the device sleeps when it
    /// goes.
    pub(super) fn show_toast_then_sleep(
        &mut self,
        now: Millis,
        kind: ToastKind,
        fx: &mut Vec<Effect>,
    ) {
        self.put_toast(now, kind, true, fx);
    }

    fn put_toast(&mut self, now: Millis, kind: ToastKind, then_sleep: bool, fx: &mut Vec<Effect>) {
        let countdown = kind.timed().then_some(ToastView::FULL);
        if countdown.is_some() {
            self.timers.set(Timer::Toast, now.saturating_add(P_TOAST));
            self.timers.set(Timer::ToastStep, now.saturating_add(STEP));
        } else {
            self.timers.remove(Timer::Toast);
            self.timers.remove(Timer::ToastStep);
        }
        self.toast = Some(Toast {
            kind,
            then_sleep,
            countdown,
        });
        self.render_if_ready(now, fx);
    }

    /// No sync toast is shown now: the screen is dark or going away, or a recording runs.
    pub(super) fn quiet_screen(&self) -> bool {
        matches!(
            self.screen,
            Screen::Boot | Screen::Standby | Screen::Locked | Screen::Hello | Screen::Unsupported
        ) || self.is_recording_screen()
    }

    /// A session's reads changed `changes` items per row (the Calendar's, the Tasks'): one toast names the providers that
    /// changed any and the count, when the screen is on. Asleep, over a capture or on a screen
    /// that is going away nothing is shown, no frame is drawn and no wake is made for it.
    pub(super) fn synced_toast(&mut self, changes: [u32; 2], fx: &mut Vec<Effect>) {
        let named = |slot: Slot| {
            let n = changes[slot.number() as usize - 1];
            self.connection(slot).filter(|_| n > 0).map(|s| s.kind)
        };
        let kinds = match (named(Slot::Cal), named(Slot::Task)) {
            (Some(a), Some(b)) => Kinds::two(a, b),
            (Some(k), None) | (None, Some(k)) => Kinds::one(k),
            (None, None) => return,
        };
        if self.quiet_screen() {
            return;
        }
        let n = changes[0].saturating_add(changes[1]);
        self.show_toast(self.last_now, ToastKind::Synced(n, kinds), fx);
    }

    /// A short A or a B press took the toast away.
    pub(super) fn dismiss_toast(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.timers.remove(Timer::Toast);
        self.timers.remove(Timer::ToastStep);
        let Some(toast) = self.toast.take() else {
            return;
        };
        self.toast_gone(now, toast, fx);
    }

    /// A fifth of `P_TOAST` passed: one segment goes. The last step has no tick of its own, the
    /// toast goes with the segment.
    pub(super) fn toast_step(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(left) = self.toast.as_mut().and_then(|t| t.countdown.as_mut()) else {
            return;
        };
        *left = left.saturating_sub(1);
        if *left > 1 {
            self.timers.set(Timer::ToastStep, now.saturating_add(STEP));
        }
        self.render_if_ready(now, fx);
    }

    /// `P_TOAST` passed.
    pub(super) fn toast_timeout(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some(toast) = self.toast.take() {
            self.toast_gone(now, toast, fx);
        }
    }

    fn toast_gone(&mut self, now: Millis, toast: Toast, fx: &mut Vec<Effect>) {
        if toast.then_sleep {
            self.begin_sleep(now, SleepReason::BatteryLow, fx);
        } else {
            self.render_if_ready(now, fx);
        }
    }
}
