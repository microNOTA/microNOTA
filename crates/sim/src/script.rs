// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A script of button edges in virtual time: `Script::new().press(Button::A, ms(120))`.
//!
//! Time in a script is a cursor that starts at 0. `wait` moves it, `down`/`up` put an edge at the
//! cursor, `press` is a down edge, a hold of the given length and an up edge. Edges are stored in
//! the order written, which is also time order because the cursor never moves back.

use nota_core::{Button, Level, Millis};

/// One raw edge of one button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptEvent {
    pub at: Millis,
    pub button: Button,
    pub level: Level,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    cursor: Millis,
    events: Vec<ScriptEvent>,
}

impl Script {
    pub fn new() -> Script {
        Script::default()
    }

    /// Moves the cursor forward without an edge.
    pub fn wait(mut self, by: Millis) -> Script {
        self.cursor = self.cursor.saturating_add(by);
        self
    }

    /// A press edge now; the button stays down until an `up`.
    pub fn down(self, button: Button) -> Script {
        self.edge(button, Level::Pressed)
    }

    /// A release edge now.
    pub fn up(self, button: Button) -> Script {
        self.edge(button, Level::Released)
    }

    /// Press now, release after `hold`; the cursor ends at the release.
    pub fn press(self, button: Button, hold: Millis) -> Script {
        self.down(button).wait(hold).up(button)
    }

    /// A short contact bounce: `n` extra press/release pairs, each level lasting `gap`, then the
    /// real press (stays down). `gap` below `P_DEBOUNCE` must not change the outcome.
    pub fn down_bouncing(mut self, button: Button, n: u32, gap: Millis) -> Script {
        for _ in 0..n {
            self = self.down(button).wait(gap).up(button).wait(gap);
        }
        self.down(button)
    }

    fn edge(mut self, button: Button, level: Level) -> Script {
        self.events.push(ScriptEvent {
            at: self.cursor,
            button,
            level,
        });
        self
    }

    pub fn events(&self) -> &[ScriptEvent] {
        &self.events
    }

    /// Where the cursor stands: the time after the last thing written.
    pub fn end(&self) -> Millis {
        self.cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ms;

    #[test]
    fn press_is_down_then_up_after_the_hold() {
        let script = Script::new()
            .wait(ms(1000))
            .press(Button::B, ms(120))
            .wait(ms(50))
            .press(Button::A, ms(700));
        let edges: Vec<_> = script
            .events()
            .iter()
            .map(|e| (e.at.get(), e.button, e.level))
            .collect();
        assert_eq!(
            edges,
            [
                (1000, Button::B, Level::Pressed),
                (1120, Button::B, Level::Released),
                (1170, Button::A, Level::Pressed),
                (1870, Button::A, Level::Released),
            ]
        );
        assert_eq!(script.end(), ms(1870));
    }

    #[test]
    fn bouncing_ends_with_the_button_down() {
        let script = Script::new().down_bouncing(Button::B, 2, ms(3));
        let levels: Vec<_> = script.events().iter().map(|e| e.level).collect();
        assert_eq!(
            levels,
            [
                Level::Pressed,
                Level::Released,
                Level::Pressed,
                Level::Released,
                Level::Pressed
            ]
        );
        assert_eq!(script.events().last().map(|e| e.at), Some(ms(12)));
    }
}
