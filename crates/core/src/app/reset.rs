// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The reset from Settings and from the page.
//!
//! The rows of `RESET ›` choose the scope, so each opens one question over the Settings level:
//! `SETTINGS ONLY` asks `Reset the device?` (the card is kept), `SETTINGS AND CARD` asks `Reset
//! device and card?`, `PAGE PASSWORD` asks `Remove the page password?` (the executor erases `pwh` and `apitok` at once, nothing restarts, and the question closes). A short (YES) starts the reset and is held back for
//! `P_DIALOG_GUARD`; B short (NO), A long and the timeout (the shared `Timer::Dialog`) leave it and
//! are never held back, because none of them erases anything. The app does nothing but ask the
//! executor: it writes the request to the settings storage and restarts, and the next boot does
//! the erasing before any thread runs.
//!
//! `USB FLASH` is the fourth row: `ResetScope::Download` (not an erase, no request,
//! no boot reads it) asks `Restart as a USB device?`; refused with `ToastKind::UsbFlashBusy` while a recording
//! is made or a playback plays (when the row is pressed and again when YES comes), and the executor sets the ROM's
//! force-download bit and restarts. YES first draws `ViewModel::UsbFlash` (the title and how to
//! leave); the executor waits for that picture before it restarts, and no press does anything
//! meanwhile.
//!
//! `Effect::Reset` carries the chosen scope out; there is one question per row of `RESET ›`. The password row: `ResetScope::Password` (`restarts()` is false, never
//! stored as `rst`), `DialogKind::ResetPassword`, `ResetDialogView.scope`; the executor's `reset_password`
//! does `apply(RemovePassword)` and then `auth_loaded(None, …)`, and the sim counts `World.password_resets`.
//!
//! The App writes nothing: the executor stores `rst`
//! (`Settings::reset_request`/`set_reset_request`) and restarts after `K_RESET_GRACE`;
//! `boot::reset_plan(Option<u8>)` is the pure list of steps the next boot runs (the settings erase
//! always last; a code that is not 2 is read as device only), and `Effect::Reset(Device)` /
//! `Effect::Reset(DeviceAndCard)` carry the scope. The page's `WebEvent::Reset{ticket, scope}`
//! answers `Saved` first, then the same effect. The restart that ends the reset is a power-on: `boot::wake_of_restart(after_reset)`; the sim's `reset_boot` starts through it.

use super::{App, Effect, Screen};
use crate::boot::ResetScope;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::DialogKind;
use crate::params::P_DIALOG_GUARD;
use crate::time::Millis;
use crate::view::{PlayState, ToastKind};
use crate::web::{Ticket, WebReply};

impl App {
    /// B long on a row of `RESET ›`: the question of its scope.
    pub(super) fn open_reset_dialog(
        &mut self,
        now: Millis,
        scope: ResetScope,
        fx: &mut Vec<Effect>,
    ) {
        if scope == ResetScope::Download && self.download_blocked() {
            return self.show_toast(now, ToastKind::UsbFlashBusy, fx);
        }
        let kind = match scope {
            ResetScope::Device => DialogKind::Reset,
            ResetScope::DeviceAndCard => DialogKind::ResetCard,
            ResetScope::Password => DialogKind::ResetPassword,
            ResetScope::Download => DialogKind::UsbFlash,
        };
        let under = Box::new(self.path.current().clone());
        self.enter_with(now, Screen::Dialog { kind, under }, false, fx);
        fx.push(Effect::Render);
    }

    /// The presses on a reset question: YES once the guard has passed, NO and A long at once.
    pub(super) fn reset_dialog_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        kind: DialogKind,
        fx: &mut Vec<Effect>,
    ) {
        if self.download_going {
            return;
        }
        let guarded = gesture.pressed_at.saturating_since(self.entered) >= P_DIALOG_GUARD;
        let scope = kind.reset_scope().unwrap_or(ResetScope::Device);
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) if guarded => self.start_reset(now, scope, fx),
            (Target::B, GestureKind::Short) | (Target::A, GestureKind::Long) => {
                self.cancel_dialog(now, fx);
            }
            _ => {}
        }
    }

    fn start_reset(&mut self, now: Millis, scope: ResetScope, fx: &mut Vec<Effect>) {
        self.timers.remove(super::Timer::Dialog);
        if scope == ResetScope::Download && self.download_blocked() {
            self.cancel_dialog(now, fx);
            return self.show_toast(now, ToastKind::UsbFlashBusy, fx);
        }
        if scope == ResetScope::Download {
            // the panel says what is happening before the restart freezes it
            self.download_going = true;
            fx.push(Effect::Render);
        }
        fx.push(Effect::Reset(scope));
        if scope == ResetScope::Password {
            self.first_run_password_removed(fx);
            // nothing restarts: the question closes over the `RESET ›` level it came from
            self.cancel_dialog(now, fx);
        }
    }

    /// A restart must not cut a memo: a recording, or a playback that runs.
    pub(super) fn download_blocked(&self) -> bool {
        self.rec.is_some() || self.is_recording_screen() || self.play_state() == PlayState::Playing
    }

    /// The page's reset: answered first, so the response leaves before the restart.
    pub(super) fn page_reset(
        &mut self,
        now: Millis,
        ticket: Ticket,
        scope: ResetScope,
        fx: &mut Vec<Effect>,
    ) {
        fx.push(Effect::WebReply(ticket, WebReply::Saved));
        self.start_reset(now, scope, fx);
    }
}
