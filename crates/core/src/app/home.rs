// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The presses on Home and the Menu, and the cursor steps every cursor screen shares.

use super::{App, Effect, Screen};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::{Place, Shortcut};
use crate::time::Millis;
use crate::view::{MenuEntry, TasksFilter};

impl App {
    /// Home: A short and B short are the user's shortcuts, B long opens the Menu, A long records
    /// (the only screen where it does).
    pub(super) fn home_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.follow_shortcut(now, 0, fx),
            (Target::B, GestureKind::Short) => self.follow_shortcut(now, 1, fx),
            (Target::B, GestureKind::Long) => self.open(now, Screen::Menu, fx),
            (Target::A, GestureKind::Long) => self.start_capture(now, fx),
            _ => {}
        }
    }

    /// The shortcut of button `which` (0 = A, 1 = B): its screen opens over Home, or the web
    /// function of the chord runs, or nothing (`OFF`).
    fn follow_shortcut(&mut self, now: Millis, which: usize, fx: &mut Vec<Effect>) {
        match self.ui.shortcuts[which] {
            Shortcut::Web => self.web_combo(now, fx),
            Shortcut::Off => {}
            target => {
                if let Some(screen) = target.screen() {
                    self.open(now, screen, fx);
                }
            }
        }
    }

    /// Opens `screen` on top of the path (BACK returns here).
    pub(super) fn open(&mut self, now: Millis, screen: Screen, fx: &mut Vec<Effect>) {
        self.path.push(Place::new(screen.clone()));
        match screen {
            Screen::Calendar => self.calendar_open(),
            Screen::Tasks => self.nav.tasks_filter = TasksFilter::Today,
            _ => {}
        }
        self.goto(now, screen, fx);
    }

    /// The entries of the Menu, in the order of its rows (the view is their one source).
    pub(super) fn menu_entries(&self) -> Vec<MenuEntry> {
        self.menu_view().rows.iter().map(|row| row.entry).collect()
    }

    /// The Menu: A short = row up, B short = row down, B long = open it.
    pub(super) fn menu_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let rows = self.menu_entries().len();
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(rows, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(rows, fx),
            (Target::B, GestureKind::Long) => {
                let entries = self.menu_entries();
                let cursor = self.path.current().cursor.min(entries.len() - 1);
                self.open(now, entries[cursor].screen(), fx);
            }
            _ => {}
        }
    }

    /// The cursor of the place on show one row down, wrapping over `rows`; drawn in one partial
    /// refresh (B short).
    pub(super) fn step_cursor(&mut self, rows: usize, fx: &mut Vec<Effect>) {
        if rows < 2 {
            return;
        }
        let cursor = self.path.current().cursor % rows;
        self.path.set_cursor((cursor + 1) % rows);
        fx.push(Effect::Render);
    }

    /// The cursor of the place on show one row up, wrapping from the first row to the last
    /// (A short).
    pub(super) fn step_cursor_back(&mut self, rows: usize, fx: &mut Vec<Effect>) {
        if rows < 2 {
            return;
        }
        let cursor = self.path.current().cursor % rows;
        self.path.set_cursor((cursor + rows - 1) % rows);
        fx.push(Effect::Render);
    }
}
