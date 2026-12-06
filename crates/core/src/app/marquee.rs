// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sideways scroll of the cursor's cut row in the application. One timer, `Timer::Marquee`: it is armed `P_MARQUEE_DELAY` after the cursor arrived on
//! a row whose title the drawer reports as cut, and each firing is one step (one partial refresh)
//! or the jump back after the hold. The steps never call `touch`, so the idle sleep comes at the
//! same time with and without a scroll; after the last pass no timer is left.
//!
//! **What resets it:** a press, a toast, a screen change and any other redraw. `marquee_settle`
//! runs at the end of every event but a step: when a gesture acted (not the button's edge: its own
//! redraw comes with the gesture) or the event drew, the
//! scroll starts again from the screen as it is (a new delay for the row under the cursor, if it
//! is cut), and a scroll that had moved is drawn back at its start in one partial. While the
//! rail's collapse is still to come the row waits for it: the collapse redraws the screen with a
//! wider title area, so the scroll would be reset by it anyway (a partial each for nothing).

use super::{App, Effect, Screen, Timer};
use crate::marquee::{Cut, Plan, Ruler, Scroll};
use crate::time::Millis;
use crate::view::ViewModel;

/// What the application keeps of the scroll.
#[derive(Debug, Default)]
pub(super) struct Flow {
    /// The UI's measure; without it (core's own tests) nothing scrolls.
    ruler: Option<RulerFn>,
    scroll: Option<Scroll>,
    /// A gesture acted since the last settle.
    pressed: bool,
    /// The event being handled was a step: the settle leaves it alone.
    stepped: bool,
}

/// A `fn` pointer that prints as its presence.
#[derive(Clone, Copy)]
struct RulerFn(Ruler);

impl std::fmt::Debug for RulerFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ruler")
    }
}

impl Flow {
    /// A gesture acted.
    pub(super) fn press(&mut self) {
        self.pressed = true;
    }
}

impl App {
    /// Gives the application the drawer's measure of a cut row (the firmware passes
    /// `nota_ui::cut`); until then no row scrolls.
    pub fn set_ruler(&mut self, ruler: Ruler) {
        self.marquee.ruler = Some(RulerFn(ruler));
    }

    /// How far the cursor row's title is scrolled now, in pixels (0 at rest).
    pub(super) fn marquee_offset(&self) -> i32 {
        match (&self.marquee.scroll, self.timers.get(Timer::Marquee)) {
            (Some(scroll), Some(_)) => scroll.offset(),
            _ => 0,
        }
    }

    /// The screens whose rows can scroll: the memo list, Tasks, a project's
    /// tasks, Projects, Questions and the workbench of a memo with a result.
    fn scrolls(&self) -> bool {
        matches!(
            self.screen,
            Screen::Memos
                | Screen::Tasks
                | Screen::ProjectTasks(_)
                | Screen::Projects
                | Screen::Questions
                | Screen::MemoDetail
        )
    }

    /// The cut of the cursor's row on show; `None` under a toast, while the screen waits for its
    /// data, or when the title fits.
    fn cursor_cut(&self) -> Option<Cut> {
        let RulerFn(ruler) = self.marquee.ruler?;
        if self.toast.is_some() || self.busy() || !self.scrolls() || self.memo.view.is_card() {
            return None;
        }
        let view: ViewModel = self.view();
        ruler(&view)
    }

    /// `Timer::Marquee`: the next step, drawn as one partial refresh.
    pub(super) fn marquee_step(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(scroll) = self.marquee.scroll.as_mut() else {
            return;
        };
        match scroll.fire(now) {
            Some(at) => self.timers.set(Timer::Marquee, at),
            None => self.marquee.scroll = None,
        }
        self.marquee.stepped = true;
        self.render_if_ready(now, fx);
    }

    /// Runs at the end of every event (see the module comment).
    pub(super) fn marquee_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.marquee.ruler.is_none() || std::mem::take(&mut self.marquee.stepped) {
            return;
        }
        let drawn = fx.contains(&Effect::Render);
        if !(std::mem::take(&mut self.marquee.pressed) || drawn) {
            return;
        }
        let moved = self.marquee_offset() > 0;
        self.timers.remove(Timer::Marquee);
        self.marquee.scroll = None;
        let collapse_pending = self.timers.get(Timer::RailCollapse).is_some();
        if let Some(plan) = self
            .cursor_cut()
            .filter(|_| !collapse_pending)
            .and_then(Plan::of)
        {
            let (scroll, at) = Scroll::start(plan, now);
            self.marquee.scroll = Some(scroll);
            self.timers.set(Timer::Marquee, at);
        }
        if moved && !drawn {
            fx.push(Effect::Render);
        }
    }
}
