// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `LOCK` row's screens: the options card, the pattern's card (the setup shows each
//! symbol, the entry of the current pattern shows none) and the combination lock's frame (`NEW PIN`, `PIN AGAIN`, `PIN`). The
//! `App` takes them from the setup's flow; the drawers only draw. What the owner entered never prints: `Debug` of the wheels and the
//! symbols shows nothing.

use std::fmt;

use crate::battery::BatteryReading;
use crate::lock::input::Symbol;
use crate::lock::setup::{Note, Options, Row};
use crate::nav::{Label, LabelState, Rail};
use crate::params::P_PIN_LEN;
use crate::time::Millis;
use crate::transcribe::session::Glyph;
use crate::view::{ReminderView, StandbyView};

/// Which pattern the card asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternName {
    /// The lock's own, before a change or turning it off.
    Current,
    New,
    Again,
}

/// Which PIN the wheels ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinName {
    Current,
    New,
    Again,
}

/// The state of the lock screen (Standby drawn as the lock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMark {
    /// The frame the device sleeps on: the lock, then `STANDBY`.
    Asleep,
    /// The device takes presses: the lock on a chip.
    Ready,
    /// A wrong pattern, taking presses again.
    Wrong,
}

/// What the screen shows.
#[derive(Clone, PartialEq, Eq)]
pub enum LockCard {
    /// Standby as the lock screen; `hidden`: the next event's title is not shown (a bar stands in its place), and `standby` holds
    /// none.
    Screen {
        mark: LockMark,
        standby: StandbyView,
        hidden: bool,
    },
    /// The wait after a failure: the time left and the failures in a row, shown once before the device sleeps.
    Wait { left: Millis, failures: u32 },
    /// A reminder while locked, its title and place cleared: a bar stands where the title would.
    Reminder(ReminderView),
    /// The options; `row` is the one the cursor stands on, `change` adds `TURN OFF`.
    Form {
        options: Options,
        row: Row,
        change: bool,
    },
    /// `places` presses to enter; `shown` is what was entered so far (empty for the current pattern: the entry is blind).
    Pattern {
        name: PatternName,
        places: usize,
        shown: Vec<Symbol>,
        note: Option<Note>,
    },
    Pin {
        name: PinName,
        digits: [u8; P_PIN_LEN],
        active: usize,
        note: Option<Note>,
    },
}

impl fmt::Debug for LockCard {
    /// The options and the line show; what was pressed shows as `Symbol`s (a count) and the wheels' digits not at all.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockCard::Screen { mark, hidden, .. } => f
                .debug_struct("Screen")
                .field("mark", mark)
                .field("hidden", hidden)
                .finish(),
            LockCard::Wait { left, failures } => f
                .debug_struct("Wait")
                .field("left", left)
                .field("failures", failures)
                .finish(),
            LockCard::Reminder(view) => f
                .debug_struct("Reminder")
                .field("event", &view.event)
                .field("position", &view.position)
                .finish(),
            LockCard::Form {
                options,
                row,
                change,
            } => f
                .debug_struct("Form")
                .field("options", options)
                .field("row", row)
                .field("change", change)
                .finish(),
            LockCard::Pattern {
                name,
                places,
                shown,
                note,
            } => f
                .debug_struct("Pattern")
                .field("name", name)
                .field("places", places)
                .field("shown", shown)
                .field("note", note)
                .finish(),
            LockCard::Pin {
                name, active, note, ..
            } => f
                .debug_struct("Pin")
                .field("name", name)
                .field("active", active)
                .field("digits", &"<hidden>")
                .field("note", note)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockView {
    pub card: LockCard,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl LockView {
    /// What the labels depend on: the form is labelled (B long says what the line does), an entry is not.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            lock_form: match &self.card {
                LockCard::Form { row, .. } => Some(match row {
                    Row::Next | Row::TurnOff => Label::Ok,
                    _ => Label::Set,
                }),
                _ => None,
            },
            ..LabelState::default()
        }
    }
}
