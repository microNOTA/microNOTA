// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lock's input: raw button edges → strokes (short `A`, `B`, `A+B` within `P_CHORD_LOCK`, taken when every button is
//! up; a press held `P_HOLD` is never a symbol, a chord held that long is the long chord) → the pattern entry (blind on the
//! lock screen, the symbols for setup; B held `P_DLOCK_CLEAR` clears; complete after the Nth symbol, no confirm press; the
//! long chord asks for the PIN) or the PIN entry (a combination lock of wheels from 0: A one less, B one more, the short
//! chord the next wheel, the long chord confirms).
//!
//! Pure, like the gesture classifier: the caller passes every edge's time (never decreasing), arms one timer for
//! `next_deadline` and ticks it; a deadline due at `now` is applied before an edge at `now`, so a late tick changes nothing.
//! No timer runs while both buttons are up. The wake press is not a symbol: seed it with `seed_consumed`.
//! Nothing a user entered is ever printed: `Debug` of symbols, patterns, PINs and wheels shows no value.

use std::fmt;

use crate::gesture::{Button, Level};
use crate::params::{P_CHORD, P_DEBOUNCE, P_DLOCK_CLEAR, P_HOLD};
use crate::time::Millis;

/// The three presses of a pattern.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Symbol {
    A,
    B,
    Both,
}

impl Symbol {
    /// The byte the stored hash is made of: `A` 1, `B` 2, `A+B` 3.
    pub const fn byte(self) -> u8 {
        match self {
            Symbol::A => 1,
            Symbol::B => 2,
            Symbol::Both => 3,
        }
    }
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Symbol")
    }
}

/// A value shown to the owner but never to a log.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Redacted<T: Copy>(T);

impl<T: Copy> Redacted<T> {
    pub const fn get(self) -> T {
        self.0
    }
}

impl<T: Copy> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Redacted")
    }
}

/// A finished pattern entry.
#[derive(Clone, PartialEq, Eq)]
pub struct Pattern(Vec<Symbol>);

impl Pattern {
    pub fn new(symbols: &[Symbol]) -> Pattern {
        Pattern(symbols.to_vec())
    }

    pub fn symbols(&self) -> &[Symbol] {
        &self.0
    }

    /// The bytes that are hashed.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().map(|s| s.byte()).collect()
    }
}

impl fmt::Debug for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pattern(len {})", self.0.len())
    }
}

/// A finished PIN entry: digits 0 to 9.
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(Vec<u8>);

impl Pin {
    /// `None` when a value is not a digit.
    pub fn new(digits: &[u8]) -> Option<Pin> {
        digits.iter().all(|d| *d < 10).then(|| Pin(digits.to_vec()))
    }

    pub fn digits(&self) -> &[u8] {
        &self.0
    }

    /// The bytes that are hashed: the digits, one byte each.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.clone()
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pin(len {})", self.0.len())
    }
}

/// The durations the input runs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    /// Two buttons down within this count as one `A+B` (`P_CHORD_LOCK`, `P_CHORD` until the spike).
    pub chord: Millis,
    /// A press held this long is no symbol; a chord held this long is the long chord (`P_HOLD`).
    pub hold: Millis,
    /// B held this long clears a pattern entry (`P_DLOCK_CLEAR`).
    pub clear: Millis,
    /// An edge closer than this to the button's last accepted edge is a bounce.
    pub debounce: Millis,
}

impl Timings {
    pub const DEFAULT: Timings = Timings {
        chord: P_CHORD,
        hold: P_HOLD,
        clear: P_DLOCK_CLEAR,
        debounce: P_DEBOUNCE,
    };
}

impl Default for Timings {
    fn default() -> Timings {
        Timings::DEFAULT
    }
}

/// What one stroke of the buttons came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stroke {
    /// A short press: every button is up again.
    Tap(Symbol),
    /// Both buttons, down within the chord window, held for the hold time; their release gives nothing.
    LongChord,
    /// B alone has been down for the clear time; its release gives nothing.
    Cleared,
}

const fn index(button: Button) -> usize {
    match button {
        Button::A => 0,
        Button::B => 1,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Active {
    first: Button,
    at: Millis,
    down: [bool; 2],
    presses: u8,
    both: bool,
    /// Held past the hold time: no symbol at the release (a clear may still come).
    held: bool,
    /// Nothing comes of it: the wake press, a second button later than the chord window, a third press, a long chord, a
    /// clear.
    void: bool,
}

impl Active {
    fn press(&mut self, button: Button, now: Millis, chord: Millis) {
        self.presses = self.presses.saturating_add(1);
        self.down[index(button)] = true;
        if self.presses == 2 && now.saturating_since(self.at) <= chord {
            self.both = true;
        } else {
            self.void = true;
        }
    }

    fn all_up(&self) -> bool {
        !self.down.iter().any(|d| *d)
    }

    fn symbol(&self) -> Symbol {
        match (self.both, self.first) {
            (true, _) => Symbol::Both,
            (false, Button::A) => Symbol::A,
            (false, Button::B) => Symbol::B,
        }
    }
}

/// Debounces both buttons and cuts their edges into strokes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Strokes {
    timings: Timings,
    clear_enabled: bool,
    level: [Level; 2],
    last_edge: [Option<Millis>; 2],
    active: Option<Active>,
}

impl Strokes {
    fn new(timings: Timings, clear_enabled: bool) -> Strokes {
        Strokes {
            timings,
            clear_enabled,
            level: [Level::Released; 2],
            last_edge: [None; 2],
            active: None,
        }
    }

    fn seed_consumed(&mut self, button: Button) {
        self.level[index(button)] = Level::Pressed;
        let mut down = [false; 2];
        let mut first = button;
        if let Some(a) = self.active {
            down = a.down;
            first = a.first;
        }
        down[index(button)] = true;
        self.active = Some(Active {
            first,
            at: Millis::ZERO,
            down,
            presses: 1,
            both: false,
            held: false,
            void: true,
        });
    }

    fn hold_deadline(&self) -> Option<Millis> {
        let a = self.active.as_ref()?;
        (!a.void && !a.held).then(|| a.at.saturating_add(self.timings.hold))
    }

    fn clear_deadline(&self) -> Option<Millis> {
        let a = self.active.as_ref()?;
        let single_b = a.first == Button::B && a.presses == 1 && a.down[index(Button::B)];
        (self.clear_enabled && single_b && !a.void).then(|| a.at.saturating_add(self.timings.clear))
    }

    fn next_deadline(&self) -> Option<Millis> {
        match (self.hold_deadline(), self.clear_deadline()) {
            (Some(h), Some(c)) => Some(h.min(c)),
            (h, c) => h.or(c),
        }
    }

    fn advance(&mut self, now: Millis) -> Vec<Stroke> {
        let mut out = Vec::new();
        if self.hold_deadline().is_some_and(|at| at <= now) {
            if let Some(a) = &mut self.active {
                if a.both && a.down == [true, true] {
                    a.void = true;
                    out.push(Stroke::LongChord);
                } else {
                    a.held = true;
                }
            }
        }
        if self.clear_deadline().is_some_and(|at| at <= now) {
            if let Some(a) = &mut self.active {
                a.void = true;
            }
            out.push(Stroke::Cleared);
        }
        out
    }

    fn edge(&mut self, now: Millis, button: Button, level: Level) -> Vec<Stroke> {
        let mut out = self.advance(now);
        let i = index(button);
        if self.level[i] == level
            || self.last_edge[i].is_some_and(|at| now.saturating_since(at) < self.timings.debounce)
        {
            return out;
        }
        self.level[i] = level;
        self.last_edge[i] = Some(now);
        match (&mut self.active, level) {
            (None, Level::Pressed) => {
                let mut down = [false; 2];
                down[i] = true;
                self.active = Some(Active {
                    first: button,
                    at: now,
                    down,
                    presses: 1,
                    both: false,
                    held: false,
                    void: false,
                });
            }
            (Some(a), Level::Pressed) => a.press(button, now, self.timings.chord),
            (Some(a), Level::Released) => {
                a.down[i] = false;
                if a.all_up() {
                    let done = *a;
                    self.active = None;
                    if !done.void && !done.held {
                        out.push(Stroke::Tap(done.symbol()));
                    }
                }
            }
            (None, Level::Released) => {}
        }
        out
    }
}

/// What the pattern entry tells the screen and the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternEvent {
    /// A symbol was taken: `count` now. Setup shows the symbol, the lock screen nothing.
    Added { count: usize, symbol: Symbol },
    /// B was held for the clear time: the entry is empty.
    Cleared,
    /// The Nth symbol was taken; the entry is empty again. The check is the caller's, after it wrote the counter.
    Complete(Pattern),
    /// The long chord: the owner asks for the PIN; the entry is empty again.
    PinRequested,
}

/// A pattern of `n` symbols being entered.
#[derive(Clone, PartialEq, Eq)]
pub struct PatternEntry {
    strokes: Strokes,
    n: usize,
    symbols: Vec<Symbol>,
}

impl PatternEntry {
    /// `n` symbols, at least one.
    pub fn new(n: usize, timings: Timings) -> PatternEntry {
        PatternEntry {
            strokes: Strokes::new(timings, true),
            n: n.max(1),
            symbols: Vec::new(),
        }
    }

    /// A button already down when the entry began (the wake press, the gesture that opened it).
    pub fn seed_consumed(&mut self, button: Button) {
        self.strokes.seed_consumed(button);
    }

    /// Symbols taken so far.
    pub fn count(&self) -> usize {
        self.symbols.len()
    }

    /// Empties the entry (a screen change); strokes in progress go on.
    pub fn reset(&mut self) {
        self.symbols.clear();
    }

    pub fn edge(&mut self, now: Millis, button: Button, level: Level) -> Vec<PatternEvent> {
        let strokes = self.strokes.edge(now, button, level);
        self.apply(strokes)
    }

    pub fn tick(&mut self, now: Millis) -> Vec<PatternEvent> {
        let strokes = self.strokes.advance(now);
        self.apply(strokes)
    }

    /// The moment a press becomes a hold, or B has been held long enough to clear; `None` while no button is down.
    pub fn next_deadline(&self) -> Option<Millis> {
        self.strokes.next_deadline()
    }

    fn apply(&mut self, strokes: Vec<Stroke>) -> Vec<PatternEvent> {
        let mut out = Vec::new();
        for stroke in strokes {
            match stroke {
                Stroke::Cleared => {
                    self.symbols.clear();
                    out.push(PatternEvent::Cleared);
                }
                Stroke::LongChord => {
                    self.symbols.clear();
                    out.push(PatternEvent::PinRequested);
                }
                Stroke::Tap(symbol) => {
                    self.symbols.push(symbol);
                    if self.symbols.len() >= self.n {
                        out.push(PatternEvent::Complete(Pattern(std::mem::take(
                            &mut self.symbols,
                        ))));
                    } else {
                        out.push(PatternEvent::Added {
                            count: self.symbols.len(),
                            symbol,
                        });
                    }
                }
            }
        }
        out
    }
}

impl fmt::Debug for PatternEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatternEntry")
            .field("n", &self.n)
            .field("count", &self.symbols.len())
            .finish()
    }
}

/// What the PIN entry tells the screen and the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinEvent {
    /// The active wheel turned (its digit: [`PinEntry::digit`]).
    Turned { wheel: usize },
    /// The short chord made this wheel the active one.
    Moved { wheel: usize },
    /// The long chord confirmed the wheels; they stand at 0 again with the first one active.
    Complete(Pin),
}

/// A PIN of `len` digits being entered on a combination lock of wheels.
#[derive(Clone, PartialEq, Eq)]
pub struct PinEntry {
    strokes: Strokes,
    wheels: Vec<u8>,
    active: usize,
}

impl fmt::Debug for PinEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinEntry")
            .field("len", &self.wheels.len())
            .field("active", &self.active)
            .finish()
    }
}

impl PinEntry {
    /// `len` wheels, at least one, each at 0; the first is active.
    pub fn new(len: usize, timings: Timings) -> PinEntry {
        PinEntry {
            strokes: Strokes::new(timings, false),
            wheels: vec![0; len.max(1)],
            active: 0,
        }
    }

    pub fn seed_consumed(&mut self, button: Button) {
        self.strokes.seed_consumed(button);
    }

    pub fn len(&self) -> usize {
        self.wheels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.wheels.is_empty()
    }

    /// The wheel with the solid frame.
    pub fn active(&self) -> usize {
        self.active
    }

    /// The digit a wheel stands at; the one above it is one less, the one below one more (wrapping).
    pub fn digit(&self, wheel: usize) -> Option<Redacted<u8>> {
        self.wheels.get(wheel).copied().map(Redacted)
    }

    /// Every wheel back to 0, the first one active; strokes in progress go on.
    pub fn reset(&mut self) {
        self.wheels.iter_mut().for_each(|d| *d = 0);
        self.active = 0;
    }

    pub fn edge(&mut self, now: Millis, button: Button, level: Level) -> Vec<PinEvent> {
        let strokes = self.strokes.edge(now, button, level);
        self.apply(strokes)
    }

    pub fn tick(&mut self, now: Millis) -> Vec<PinEvent> {
        let strokes = self.strokes.advance(now);
        self.apply(strokes)
    }

    /// The moment a press becomes a hold (the long chord confirms then); `None` while no button is down.
    pub fn next_deadline(&self) -> Option<Millis> {
        self.strokes.next_deadline()
    }

    fn apply(&mut self, strokes: Vec<Stroke>) -> Vec<PinEvent> {
        let mut out = Vec::new();
        for stroke in strokes {
            let wheel = self.active;
            match stroke {
                Stroke::Tap(Symbol::A) => {
                    self.wheels[wheel] = (self.wheels[wheel] + 9) % 10;
                    out.push(PinEvent::Turned { wheel });
                }
                Stroke::Tap(Symbol::B) => {
                    self.wheels[wheel] = (self.wheels[wheel] + 1) % 10;
                    out.push(PinEvent::Turned { wheel });
                }
                Stroke::Tap(Symbol::Both) => {
                    self.active = (wheel + 1) % self.wheels.len();
                    out.push(PinEvent::Moved { wheel: self.active });
                }
                Stroke::LongChord => {
                    let pin = Pin(self.wheels.clone());
                    self.reset();
                    out.push(PinEvent::Complete(pin));
                }
                Stroke::Cleared => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
