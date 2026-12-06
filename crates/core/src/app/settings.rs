// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Settings screen and the device settings behind it.
//!
//! B long on a real row sets its next value at once: the volume goes to the `audio` thread,
//! `SLEEP` to the idle period, `INVERT` to the theme (the planner draws a full frame), `REFRESH`
//! to the planner's count (read with the next frame), `HOLD` to the classifier (it applies to the next press), `RAIL` to the rail on show, the shortcuts to
//! Home's labels; `TUTORIAL` opens the cards; `TRANSCRIBE` and `ORGANISE` flip and `API KEY` says that the key is
//! set on the page. The flash write is not made per press:
//! [`Timer::SettingsSettle`] is armed and re-armed per change and the write follows
//! `K_SETTINGS_SETTLE` after the last one, or earlier when the screen is left or the device goes
//! to sleep. The page's change arrives as `SettingsWritten` and is applied the same way.
//!
//! Settings is a tree: every level is a place of its
//! own, `Screen::Settings(level)`. B long on a sub-menu row pushes its level, A long (BACK) pops
//! it with the cursor on the row it came from, as every list; `ADVANCED` shows `ADVANCED ›`;
//! the rows of `RESET ›` each open their reset question.

use super::{App, AudioCmd, Effect, Screen, Timer};
use crate::boot::ResetScope;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::SettingsRow;
use crate::params::K_SETTINGS_SETTLE;
#[cfg(feature = "fieldlog")]
use crate::params::P_FLD_MARKS;
use crate::settings::tree::{self, SettingsLevel};
use crate::settings::{SettingsChange, UiRow};
use crate::time::Millis;
use crate::view::{SettingKey, ToastKind};

impl App {
    /// Settings: A short = row up, B short = row down, B long = the row's next value or its
    /// action.
    pub(super) fn settings_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let rows = self.settings_rows().len();
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(rows, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(rows, fx),
            (Target::B, GestureKind::Long) => self.set_row(now, fx),
            _ => {}
        }
    }

    /// The level on show, `None` off Settings.
    pub(super) fn settings_level(&self) -> Option<SettingsLevel> {
        match self.screen {
            Screen::Settings(level) => Some(level),
            _ => None,
        }
    }

    /// The rows of the level on show (none off Settings).
    pub(super) fn settings_rows(&self) -> &'static [SettingKey] {
        self.settings_level().map_or(&[], |level| {
            tree::rows(level, &self.ui, self.settings_present())
        })
    }

    /// The key of the row under the cursor.
    fn row_under_cursor(&self) -> Option<SettingKey> {
        let rows = self.settings_rows();
        rows.get(self.path.current().cursor % rows.len().max(1))
            .copied()
    }

    /// The kind of the Settings row under the cursor, for its B long label.
    pub(super) fn settings_row_kind(&self) -> SettingsRow {
        self.row_under_cursor()
            .map_or(SettingsRow::Normal, SettingKey::row_kind)
    }

    /// B long: the next value of the row, or the row's own action.
    fn set_row(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let change = match self.row_under_cursor() {
            Some(SettingKey::Volume) => SettingsChange::Volume(self.volume.next()),
            Some(SettingKey::Sleep) => self.ui.step(UiRow::Sleep),
            Some(SettingKey::Invert) => self.ui.step(UiRow::Invert),
            Some(SettingKey::Hold) => self.ui.step(UiRow::Hold),
            Some(SettingKey::Refresh) => self.ui.step(UiRow::Refresh),
            Some(SettingKey::Rail) => self.ui.step(UiRow::Rail),
            Some(SettingKey::ShortcutA) => self.ui.step(UiRow::ShortcutA),
            Some(SettingKey::ShortcutB) => self.ui.step(UiRow::ShortcutB),
            Some(SettingKey::WebUi) => return self.toggle_web(now, fx),
            Some(SettingKey::Advanced) => self.ui.step(UiRow::Advanced),
            Some(SettingKey::EventLen) => self.ui.step(UiRow::EventLen),
            Some(SettingKey::Morning) => self.ui.step(UiRow::Morning),
            Some(SettingKey::BatterySaver) => self.ui.step(UiRow::BatterySaver),
            Some(SettingKey::DrawMode) => self.ui.step(UiRow::Draw),
            Some(SettingKey::Tutorial) => return self.open(now, Screen::Tutorial, fx),
            Some(SettingKey::Sending) => return self.open(now, Screen::Sending, fx),
            Some(SettingKey::Costs) => return self.costs_open(now, fx),
            Some(SettingKey::Update) => return self.open(now, Screen::Update, fx),
            Some(SettingKey::About) => return self.open(now, Screen::About, fx),
            Some(SettingKey::Lock) => return self.lock_open(now, fx),
            Some(SettingKey::UsbDrive) => return self.drive_row(),
            Some(SettingKey::Menu(level)) => return self.open(now, Screen::Settings(level), fx),
            Some(SettingKey::ResetSettings) => {
                return self.open_reset_dialog(now, ResetScope::Device, fx);
            }
            Some(SettingKey::ResetAll) => {
                return self.open_reset_dialog(now, ResetScope::DeviceAndCard, fx);
            }
            Some(SettingKey::ResetPassword) => {
                return self.open_reset_dialog(now, ResetScope::Password, fx);
            }
            Some(SettingKey::UsbFlash) => {
                return self.open_reset_dialog(now, ResetScope::Download, fx);
            }
            #[cfg(feature = "fieldlog")]
            Some(SettingKey::Mark) => return self.set_mark(now, fx),
            Some(SettingKey::Transcribe) => SettingsChange::Transcribe(!self.tx_cfg.transcribe),
            Some(SettingKey::Organise) => SettingsChange::Organise(!self.organise),
            Some(SettingKey::Reminders) => {
                let now_utc = self.reminder_utc(now);
                SettingsChange::Reminders(self.ui.reminders.toggled(now_utc))
            }
            Some(SettingKey::ApiKey) => return self.show_toast(now, ToastKind::SetOnThePage, fx),
            Some(SettingKey::Wifi | SettingKey::Zone) | None => return,
        };
        self.change_setting(now, &change, fx);
    }

    /// `MARK`: the next marker's number as a toast, which the field log writes
    /// as `k=mark`; the number stops at `P_FLD_MARKS`.
    #[cfg(feature = "fieldlog")]
    fn set_mark(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if usize::from(self.marks) < P_FLD_MARKS {
            self.marks += 1;
        }
        self.show_toast(now, ToastKind::Mark(self.marks), fx);
    }

    /// A change made on the device: applied at once, written once settled.
    pub(super) fn change_setting(
        &mut self,
        now: Millis,
        change: &SettingsChange,
        fx: &mut Vec<Effect>,
    ) {
        self.apply_setting(now, change, fx);
        self.timers
            .set(Timer::SettingsSettle, now.saturating_add(K_SETTINGS_SETTLE));
    }

    /// Puts a device setting to work: the volume reaches the `audio` thread, the hold time the
    /// classifier, the sleep time the idle deadline, the theme the next frame, the rail mode the
    /// rail on show. The Settings screen shows the new value in one partial; a theme change
    /// redraws whatever is shown (the planner makes it a full refresh).
    pub(super) fn apply_setting(
        &mut self,
        now: Millis,
        change: &SettingsChange,
        fx: &mut Vec<Effect>,
    ) {
        match change {
            SettingsChange::Volume(level) => {
                self.volume = *level;
                fx.push(Effect::Audio(AudioCmd::SetVolume(*level)));
            }
            ui if ui.is_ui() => {
                self.ui = self.ui.with(change);
                self.classifier.set_timings(self.ui.hold);
                if matches!(change, SettingsChange::Reminders(_)) {
                    self.reminders_changed(now, fx);
                }
            }
            SettingsChange::Transcribe(_)
            | SettingsChange::SetApiKey(_)
            | SettingsChange::RemoveApiKey
            | SettingsChange::TxProblem(_) => self.tx_setting(now, change, fx),
            SettingsChange::Organise(on) => {
                let was_on = std::mem::replace(&mut self.organise, *on);
                self.org_setting(now, *on, was_on, fx);
            }
            SettingsChange::Outlet(form) => {
                let was_on = self.outlet.form.on;
                let url_changed = self.outlet.form.url != form.url;
                let audio_off = self.outlet.form.audio && !form.audio;
                self.outlet.form = form.clone();
                self.outlet_toggled(was_on);
                if audio_off {
                    self.outlet_audio_off(fx);
                }
                if url_changed {
                    self.outlet_problem_cleared(fx);
                }
            }
            SettingsChange::SetOutletToken(_) => {
                self.outlet.token_set = true;
                self.outlet_problem_cleared(fx);
            }
            SettingsChange::RemoveOutletToken => {
                self.outlet.token_set = false;
                self.outlet_problem_cleared(fx);
            }
            SettingsChange::Prices(prices) => self.prices = *prices,
            SettingsChange::Vocab(vocab) => {
                self.vocab = vocab.clone();
                self.org_hints_dirty();
                return;
            }
            _ => return,
        }
        match change {
            SettingsChange::Sleep(_) => self.rearm_idle(now),
            SettingsChange::Rail(_) => self.apply_rail_mode(now),
            _ => {}
        }
        let redraws = match change {
            SettingsChange::Invert(_) => !self.is_recording_screen(),
            SettingsChange::Rail(_) => self.rail != crate::nav::Rail::None,
            SettingsChange::ShortcutA(_) | SettingsChange::ShortcutB(_) => {
                matches!(
                    self.screen,
                    Screen::Settings(_) | Screen::Home | Screen::Joining
                )
            }
            _ => self.screen.is_settings(),
        };
        if redraws {
            self.render_if_ready(now, fx);
        }
    }

    pub(super) fn is_recording_screen(&self) -> bool {
        matches!(
            self.screen,
            Screen::RecStarting | Screen::Recording | Screen::Stopping
        )
    }

    /// The changes the flash does not hold yet, one per setting (a run of presses is
    /// one write, and a value that came back to the stored one is no write). A change whose write
    /// is under way is not asked for again.
    fn unsaved_changes(&self) -> Vec<SettingsChange> {
        let mut changes = Vec::new();
        if self.volume != self.stored_volume {
            changes.push(SettingsChange::Volume(self.volume));
        }
        changes.extend(self.stored_ui.changes_to(&self.ui));
        if self.tx_cfg.transcribe != self.stored_transcribe {
            changes.push(SettingsChange::Transcribe(self.tx_cfg.transcribe));
        }
        if self.organise != self.stored_organise {
            changes.push(SettingsChange::Organise(self.organise));
        }
        changes.retain(|change| {
            !self.pending_settings.iter().any(|(ticket, queued)| {
                ticket.is_none() && std::mem::discriminant(queued) == std::mem::discriminant(change)
            })
        });
        changes
    }

    /// Writes what is not stored yet: the settle time passed, the screen is left, or the device
    /// is about to sleep. Each write is answered with `SettingsWritten` in the same work step.
    pub(super) fn flush_settings(&mut self, fx: &mut Vec<Effect>) {
        self.timers.remove(Timer::SettingsSettle);
        for change in self.unsaved_changes() {
            self.pending_settings.push_back((None, change.clone()));
            fx.push(Effect::PersistSettings(change));
        }
    }

    /// The flash holds this device setting now.
    pub(super) fn note_stored(&mut self, change: &SettingsChange) {
        match change {
            SettingsChange::Volume(level) => self.stored_volume = *level,
            SettingsChange::Transcribe(on) => self.stored_transcribe = *on,
            SettingsChange::Organise(on) => self.stored_organise = *on,
            ui if ui.is_ui() => self.stored_ui = self.stored_ui.with(change),
            _ => {}
        }
    }
}
