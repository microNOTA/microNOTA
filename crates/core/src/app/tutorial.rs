// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tutorial cards: opened from Settings, and the first frame of a power-on while it has not been
//! seen. Leaving it (BACK, HOME) marks it seen; at the first boot leaving goes on to the setup
//! screen or Home.

use super::{App, Effect, Screen};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::params::P_TUTORIAL_CARDS;
use crate::settings::SettingsChange;
use crate::time::Millis;
use crate::view::{SetupPage, TutorialView};
use crate::web::WebState;

impl App {
    /// The first frame of a power-on on a device that has not seen the tutorial:
    /// the boot goes on underneath (the list loads, setup mode starts).
    pub(super) fn show_first_boot_tutorial(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.first_boot_tutorial = true;
        self.tutorial_card = 0;
        self.enter(now, Screen::Tutorial, fx);
        fx.push(Effect::Render);
    }

    /// B short = next card, A short = previous card, both wrapping.
    pub(super) fn tutorial_gesture(
        &mut self,
        _now: Millis,
        gesture: Gesture,
        fx: &mut Vec<Effect>,
    ) {
        let step = match (gesture.target, gesture.kind) {
            (Target::B, GestureKind::Short) => 1,
            (Target::A, GestureKind::Short) => P_TUTORIAL_CARDS - 1,
            _ => return,
        };
        self.tutorial_card = (self.tutorial_card + step) % P_TUTORIAL_CARDS;
        fx.push(Effect::Render);
    }

    /// BACK or HOME on the tutorial: it is seen (persisted like any setting); then back to
    /// Settings, Home, or, at the first boot, on to the setup screen or Home.
    pub(super) fn leave_tutorial(&mut self, now: Millis, home: bool, fx: &mut Vec<Effect>) {
        // written at once: the screen that follows clears the settle deadline
        self.apply_setting(now, &SettingsChange::TutorialSeen(true), fx);
        self.flush_settings(fx);
        if self.first_boot_tutorial {
            self.first_boot_tutorial = false;
            self.path.clear();
            match self.web.state() {
                WebState::Hotspot(kind) if self.web.ap().is_some() => {
                    self.goto(
                        now,
                        Screen::Setup {
                            kind,
                            page: SetupPage::Join,
                        },
                        fx,
                    );
                }
                _ => self.goto(now, Screen::Home, fx),
            }
            return;
        }
        if home {
            self.go_home(now, fx);
            return;
        }
        if self.path.current().screen == Screen::Tutorial {
            self.path.pop();
        }
        self.show_current(now, fx);
    }

    pub(super) fn tutorial_view(&self) -> TutorialView {
        TutorialView {
            card: self.tutorial_card % P_TUTORIAL_CARDS,
            cards: P_TUTORIAL_CARDS,
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        }
    }
}
