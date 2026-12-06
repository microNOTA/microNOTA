// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first run on the device's screen: what the application knows of the page password and the first setup's
//! mark (`set_first_run` once at start, then the page's own writes and `RESET › PAGE PASSWORD`), so that the web ready screen and the
//! hotspot's page screen say "Set up on the page" until `setup::reached` (the password and the zone, or the stored mark). The facts
//! are booleans; nothing here is a secret. Before the call nothing is pending.

use super::{App, Effect, Screen};
use crate::settings::SettingsChange;
use crate::setup::{self, Facts};
use crate::view::SetupPage;

/// What the application keeps of the first run.
#[derive(Debug, Default)]
pub(super) struct FirstRun {
    /// `None` until the executor says.
    facts: Option<Facts>,
}

impl App {
    /// The password, the zone and the mark as the settings hold them, at every start of a web session: the page's writes and the
    /// reset of the page password keep them current after that.
    pub fn set_first_run(&mut self, facts: Facts) {
        self.first_run.facts = Some(facts);
    }

    /// The password, the zone and the mark as the application holds them; `None` before the executor said.
    pub(super) fn first_run_facts(&self) -> Option<Facts> {
        self.first_run.facts
    }

    /// Whether the first setup is still to be done (the screens say so).
    pub(super) fn first_run_pending(&self) -> bool {
        self.first_run.facts.is_some_and(|facts| {
            !setup::reached(&Facts {
                zone: self.saved_zone.is_some(),
                ..facts
            })
        })
    }

    /// A write the page asked for was stored: the password, the mark.
    pub(super) fn first_run_stored(&mut self, change: &SettingsChange, fx: &mut Vec<Effect>) {
        let before = self.first_run_pending();
        if let Some(facts) = &mut self.first_run.facts {
            match change {
                SettingsChange::SetPassword(_) => facts.password = true,
                SettingsChange::RemovePassword => facts.password = false,
                SettingsChange::SetupDone => facts.done = true,
                _ => {}
            }
        }
        self.first_run_changed(before, fx);
    }

    /// `RESET › PAGE PASSWORD` was confirmed: the page asks for a new password.
    pub(super) fn first_run_password_removed(&mut self, fx: &mut Vec<Effect>) {
        self.first_run_stored(&SettingsChange::RemovePassword, fx);
    }

    /// The zone was saved, which may complete the setup.
    pub(super) fn first_run_zone_saved(&self, before: bool, fx: &mut Vec<Effect>) {
        self.first_run_changed(before, fx);
    }

    /// The two screens redraw when what they say changes.
    fn first_run_changed(&self, before: bool, fx: &mut Vec<Effect>) {
        let shows = matches!(
            self.screen,
            Screen::WebReady
                | Screen::Setup {
                    page: SetupPage::Page,
                    ..
                }
        );
        if shows && before != self.first_run_pending() && !self.busy() {
            fx.push(Effect::Render);
        }
    }
}
