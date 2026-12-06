// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `LOCK` row's flow as a pure state machine to turn the
//! lock on, the options form (`PATTERN` length 3 to 5, `TITLES`, the wipe's switch and threshold), the pattern twice with each
//! symbol shown, the PIN twice on the wheels; to change or turn it off, the current pattern (blind) or PIN first, then the same
//! form with `TURN OFF` added. Refusals (a trivial pattern or PIN, two entries that differ) are notes on the entry's screen.
//! The raw edges of the buttons go to the entries (the form takes the gestures); the caller ticks `next_deadline`. What was
//! entered never prints. The check of the current secret and the making of the record are the caller's (`Out`).

use super::input::{
    Pattern, PatternEntry, PatternEvent, Pin, PinEntry, PinEvent, Redacted, Symbol, Timings,
};
use super::policy::{check_pattern, check_pin, LockRecord, Refusal, Wipe};
use crate::gesture::{Button, Level};
use crate::params::{P_DLOCK_N, P_DLOCK_N_RANGE, P_PIN_LEN};
use crate::time::Millis;

/// The wipe thresholds the form steps through after `OFF` (the spec gives no range: each is at or above `P_DLOCK_WARN`).
pub const WIPE_STEPS: [u8; 4] = [12, 15, 20, 30];

/// How long the full pattern stays on show after its last press, before the next step.
pub const SHOW: Millis = Millis::from_secs(1);

/// What the lock is set up with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Presses in the pattern (`P_DLOCK_N`, 3 to 5).
    pub n: usize,
    /// `TITLES`: whether the lock screen and a reminder while locked show titles.
    pub titles: bool,
    pub wipe: Wipe,
}

impl Options {
    /// A new lock: 4 presses (the recommended `P_DLOCK_N`), no titles, no wipe.
    pub const DEFAULT: Options = Options {
        n: P_DLOCK_N,
        titles: false,
        wipe: Wipe::OFF,
    };

    /// What the stored lock was set up with.
    pub fn of(record: &LockRecord) -> Options {
        Options {
            n: record.pattern_len(),
            titles: record.titles(),
            wipe: record.wipe(),
        }
    }

    /// The next value of `row`: the length cycles 3, 4, 5, 3; the wipe `OFF` and the steps of [`WIPE_STEPS`].
    fn cycled(self, row: Row) -> Options {
        match row {
            Row::Pattern => Options {
                n: if self.n >= P_DLOCK_N_RANGE.1 {
                    P_DLOCK_N_RANGE.0
                } else {
                    self.n + 1
                },
                ..self
            },
            Row::Titles => Options {
                titles: !self.titles,
                ..self
            },
            Row::Wipe => {
                let next = match self.wipe.threshold() {
                    None => WIPE_STEPS.first().copied(),
                    Some(t) => WIPE_STEPS
                        .iter()
                        .position(|s| *s == t)
                        .and_then(|i| WIPE_STEPS.get(i + 1))
                        .copied(),
                };
                Options {
                    wipe: next.and_then(Wipe::at).unwrap_or(Wipe::OFF),
                    ..self
                }
            }
            Row::Next | Row::TurnOff => self,
        }
    }
}

/// The new lock to make: the caller draws the salts and hashes (off the `ui` thread) and stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockSetup {
    pub pattern: Pattern,
    pub pin: Pin,
    pub options: Options,
}

/// A line of the form the cursor can stand on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Pattern,
    Titles,
    Wipe,
    /// Goes on to the pattern.
    Next,
    /// Only when the lock is on.
    TurnOff,
}

const OFF_ROWS: [Row; 4] = [Row::Pattern, Row::Titles, Row::Wipe, Row::Next];
const ON_ROWS: [Row; 5] = [
    Row::Pattern,
    Row::Titles,
    Row::Wipe,
    Row::Next,
    Row::TurnOff,
];

/// Why the entry on show asks again (the chip or the line the screen draws).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// Refused as trivial.
    Simple,
    /// The second entry is not the first.
    Differs,
    /// The current pattern or PIN is wrong.
    Wrong,
    /// Tries left before the wipe, from the `P_DLOCK_WARN`th failure on; only the lock screen's combination lock says it.
    TriesLeft(u32),
}

/// Where the flow stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The current pattern, blind (change and off).
    Current,
    /// The current PIN on the wheels.
    CurrentPin,
    Form,
    Pattern {
        again: bool,
    },
    Pin {
        again: bool,
    },
}

/// What the caller does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Something visible changed.
    Draw,
    /// The current pattern was entered: check it against the lock.
    CheckPattern(Pattern),
    /// The current PIN was confirmed: check it.
    CheckPin(Pin),
    /// The long chord on the current pattern: the owner asks for the PIN (the caller gives the pattern's tries up).
    PinRequested,
    /// The pattern's last press is on show: call [`Flow::advance`] after [`SHOW`].
    Show,
    /// The setup is complete: make and store the lock.
    Make(Box<LockSetup>),
    /// `TURN OFF`.
    TurnOff,
    /// The long chord in the new pattern: back to the form.
    Back,
}

/// The `LOCK` row's flow (see the module's text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    step: Step,
    options: Options,
    on: bool,
    cursor: usize,
    pattern: PatternEntry,
    pin: PinEntry,
    shown: Vec<Symbol>,
    first_pattern: Option<Pattern>,
    first_pin: Option<Pin>,
    staged: Option<Pattern>,
    /// The pattern entered twice, kept while the PIN is entered.
    confirmed: Option<Pattern>,
    /// The stored pattern's length, for the blind entry of the current pattern.
    current_n: usize,
    note: Option<Note>,
    timings: Timings,
}

impl Flow {
    /// Turn the lock on: the form with the defaults.
    pub fn turn_on(timings: Timings) -> Flow {
        Flow::new(Step::Form, Options::DEFAULT, false, timings)
    }

    /// Change or turn off a lock that is on: its current pattern first, or its PIN when the pattern is no longer taken.
    pub fn change(record: &LockRecord, timings: Timings) -> Flow {
        let step = if record.pattern_allowed() {
            Step::Current
        } else {
            Step::CurrentPin
        };
        let mut flow = Flow::new(step, Options::of(record), true, timings);
        flow.current_n = record.pattern_len();
        flow.pattern = PatternEntry::new(flow.current_n, timings);
        flow
    }

    fn new(step: Step, options: Options, on: bool, timings: Timings) -> Flow {
        Flow {
            step,
            options,
            on,
            cursor: 0,
            pattern: PatternEntry::new(options.n, timings),
            pin: PinEntry::new(P_PIN_LEN, timings),
            shown: Vec::new(),
            first_pattern: None,
            first_pin: None,
            staged: None,
            confirmed: None,
            current_n: options.n,
            note: None,
            timings,
        }
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn note(&self) -> Option<Note> {
        self.note
    }

    /// The lock is on (the form has `TURN OFF`).
    pub fn is_change(&self) -> bool {
        self.on
    }

    /// The form's lines.
    pub fn rows(&self) -> &'static [Row] {
        if self.on {
            &ON_ROWS
        } else {
            &OFF_ROWS
        }
    }

    pub fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.cursor.min(rows.len() - 1)]
    }

    /// The symbols entered so far (all of them while the last is on show); the lock screen never draws them.
    pub fn shown(&self) -> &[Symbol] {
        &self.shown
    }

    /// The pattern's places on the card on show (the current lock's length, or the one being set up).
    pub fn places(&self) -> usize {
        match self.step {
            Step::Current => self.current_n,
            _ => self.options.n,
        }
    }

    /// The wheels' digits and the active wheel.
    pub fn wheels(&self) -> ([u8; P_PIN_LEN], usize) {
        let mut digits = [0; P_PIN_LEN];
        for (i, d) in digits.iter_mut().enumerate() {
            *d = self.pin.digit(i).map_or(0, Redacted::get);
        }
        (digits, self.pin.active())
    }

    /// The raw edges of the buttons are the flow's (an entry is on), not the gestures'.
    pub fn takes_edges(&self) -> bool {
        self.step != Step::Form
    }

    /// A button down at the moment an entry begins (the press that opened it) is no symbol.
    pub fn seed_consumed(&mut self, button: Button) {
        self.pattern.seed_consumed(button);
        self.pin.seed_consumed(button);
    }

    pub fn next_deadline(&self) -> Option<Millis> {
        [self.pattern.next_deadline(), self.pin.next_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn edge(&mut self, now: Millis, button: Button, level: Level) -> Vec<Out> {
        let pattern = self.pattern.edge(now, button, level);
        let pin = self.pin.edge(now, button, level);
        self.entries(pattern, pin)
    }

    pub fn tick(&mut self, now: Millis) -> Vec<Out> {
        let pattern = self.pattern.tick(now);
        let pin = self.pin.tick(now);
        self.entries(pattern, pin)
    }

    fn entries(&mut self, pattern: Vec<PatternEvent>, pin: Vec<PinEvent>) -> Vec<Out> {
        let mut out = Vec::new();
        match self.step {
            Step::Form => {}
            Step::Current | Step::Pattern { .. } => {
                for event in pattern {
                    self.pattern_event(event, &mut out);
                }
            }
            Step::CurrentPin | Step::Pin { .. } => {
                for event in pin {
                    self.pin_event(event, &mut out);
                }
            }
        }
        out
    }

    fn pattern_event(&mut self, event: PatternEvent, out: &mut Vec<Out>) {
        if self.staged.is_some() {
            self.pattern.reset();
            return;
        }
        match (self.step, event) {
            (Step::Current, PatternEvent::Complete(pattern)) => {
                out.push(Out::CheckPattern(pattern));
            }
            (Step::Current, PatternEvent::PinRequested) => out.push(Out::PinRequested),
            (Step::Pattern { .. }, PatternEvent::Added { symbol, .. }) => {
                self.shown.push(symbol);
                self.note = None;
                out.push(Out::Draw);
            }
            (Step::Pattern { .. }, PatternEvent::Cleared) => {
                self.shown.clear();
                out.push(Out::Draw);
            }
            (Step::Pattern { .. }, PatternEvent::Complete(pattern)) => {
                if let Some(last) = pattern.symbols().last() {
                    self.shown.push(*last);
                }
                self.note = None;
                self.staged = Some(pattern);
                out.push(Out::Draw);
                out.push(Out::Show);
            }
            (Step::Pattern { .. }, PatternEvent::PinRequested) => {
                self.shown.clear();
                self.first_pattern = None;
                self.step = Step::Form;
                out.push(Out::Back);
                out.push(Out::Draw);
            }
            _ => {}
        }
    }

    fn pin_event(&mut self, event: PinEvent, out: &mut Vec<Out>) {
        match (self.step, event) {
            (_, PinEvent::Turned { .. } | PinEvent::Moved { .. }) => {
                self.note = None;
                out.push(Out::Draw);
            }
            (Step::CurrentPin, PinEvent::Complete(pin)) => out.push(Out::CheckPin(pin)),
            (Step::Pin { again: false }, PinEvent::Complete(pin)) => {
                self.note = match check_pin(&pin) {
                    Ok(()) => {
                        self.first_pin = Some(pin);
                        self.step = Step::Pin { again: true };
                        None
                    }
                    Err(Refusal::PinTrivial | Refusal::PinLength) => Some(Note::Simple),
                    Err(Refusal::PatternLength | Refusal::PatternTrivial) => Some(Note::Simple),
                };
                out.push(Out::Draw);
            }
            (Step::Pin { again: true }, PinEvent::Complete(pin)) => {
                let first = self.first_pin.take();
                match (first, self.confirmed.clone()) {
                    (Some(first), Some(pattern)) if first == pin => {
                        out.push(Out::Make(Box::new(LockSetup {
                            pattern,
                            pin,
                            options: self.options,
                        })));
                    }
                    _ => {
                        self.note = Some(Note::Differs);
                        self.step = Step::Pin { again: false };
                        out.push(Out::Draw);
                    }
                }
            }
            _ => {}
        }
    }

    /// The pattern's last press has been on show long enough: the refusal, the second entry, the mismatch or the PIN.
    pub fn advance(&mut self) -> Vec<Out> {
        let Some(entered) = self.staged.take() else {
            return Vec::new();
        };
        self.pattern.reset();
        self.shown.clear();
        let Step::Pattern { again } = self.step else {
            return Vec::new();
        };
        if again {
            if self.first_pattern.as_ref() == Some(&entered) {
                self.confirmed = Some(entered);
                self.first_pattern = None;
                self.pin.reset();
                self.step = Step::Pin { again: false };
            } else {
                self.first_pattern = None;
                self.note = Some(Note::Differs);
                self.step = Step::Pattern { again: false };
            }
        } else {
            match check_pattern(&entered) {
                Ok(()) => {
                    self.first_pattern = Some(entered);
                    self.step = Step::Pattern { again: true };
                }
                Err(_) => self.note = Some(Note::Simple),
            }
        }
        vec![Out::Draw]
    }

    /// The caller found the current pattern or PIN wrong: ask again with a note.
    pub fn wrong(&mut self) -> Vec<Out> {
        self.note = Some(Note::Wrong);
        vec![Out::Draw]
    }

    /// The current pattern or PIN was right: the form, filled with what the lock has.
    pub fn unlocked(&mut self) -> Vec<Out> {
        self.step = Step::Form;
        self.note = None;
        self.cursor = 0;
        vec![Out::Draw]
    }

    /// The owner asked for the PIN instead of the current pattern.
    pub fn to_pin(&mut self) -> Vec<Out> {
        self.step = Step::CurrentPin;
        self.pin.reset();
        vec![Out::Draw]
    }

    /// A short A on the form.
    pub fn up(&mut self) -> Vec<Out> {
        if self.step != Step::Form {
            return Vec::new();
        }
        let rows = self.rows().len();
        self.cursor = (self.cursor + rows - 1) % rows;
        vec![Out::Draw]
    }

    /// A short B on the form.
    pub fn down(&mut self) -> Vec<Out> {
        if self.step != Step::Form {
            return Vec::new();
        }
        self.cursor = (self.cursor + 1) % self.rows().len();
        vec![Out::Draw]
    }

    /// B long on the form: the line's next value, or its action.
    pub fn set(&mut self) -> Vec<Out> {
        if self.step != Step::Form {
            return Vec::new();
        }
        match self.row() {
            Row::TurnOff => vec![Out::TurnOff],
            Row::Next => {
                self.pattern = PatternEntry::new(self.options.n, self.timings);
                self.pin.reset();
                self.shown.clear();
                self.first_pattern = None;
                self.first_pin = None;
                self.staged = None;
                self.note = None;
                self.step = Step::Pattern { again: false };
                vec![Out::Draw]
            }
            row => {
                self.options = self.options.cycled(row);
                vec![Out::Draw]
            }
        }
    }
}

#[cfg(test)]
mod tests;
