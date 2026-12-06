// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The gesture classifier: both buttons debounced, then short, long and chord from raw edges and
//! time only There are no double presses: a short acts at its debounced release, nothing ever waits.
//!
//! Pure: the caller passes the time of every call (never decreasing) and arms one timer for
//! [`Classifier::next_deadline`]. Transitions due at `now` are applied, earliest first, before an
//! edge at `now` is looked at, so a late [`Classifier::tick`] never changes the outcome: a
//! release at exactly `P_HOLD` is a long.
//!
//! `Button` and `Level` are the edge types the classifier takes.

use crate::params::{P_CHORD, P_DEBOUNCE, P_HOLD};
use crate::time::Millis;

/// The two buttons, as the shell names them (`docs/hardware.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    /// GPIO18, the deep-sleep wake source.
    A,
    /// GPIO0, the BOOT key.
    B,
}

impl Button {
    /// In the order of the pins `Input::spawn(b, a)` takes them.
    pub const ALL: [Button; 2] = [Button::B, Button::A];
}

/// Raw, undebounced state of a button; the platform layer hides the active-low wiring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Released,
    Pressed,
}

impl Level {
    pub const fn is_pressed(self) -> bool {
        matches!(self, Level::Pressed)
    }
}

const A: usize = 0;
const B: usize = 1;

const fn index(button: Button) -> usize {
    match button {
        Button::A => A,
        Button::B => B,
    }
}

const fn button_of(i: usize) -> Button {
    if i == A {
        Button::A
    } else {
        Button::B
    }
}

/// What a gesture belongs to: one button, or both pressed together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    A,
    B,
    Chord,
}

impl From<Button> for Target {
    fn from(button: Button) -> Target {
        match button {
            Button::A => Target::A,
            Button::B => Target::B,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GestureKind {
    /// Released before `P_HOLD`; reported at the debounced release, never later.
    Short,
    /// Still down when `P_HOLD` elapsed; reported then, not on release.
    Long,
}

/// One classified press. `pressed_at` is the raw press time (of the first button for a chord),
/// so the app can drop a gesture that began before the current screen was entered .
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Gesture {
    pub target: Target,
    pub kind: GestureKind,
    pub pressed_at: Millis,
}

impl Gesture {
    const fn new(target: Target, kind: GestureKind, pressed_at: Millis) -> Gesture {
        Gesture {
            target,
            kind,
            pressed_at,
        }
    }
}

/// The gestures one step of the application classified, kept for the field log's timeline
/// : at most [`Recent::MAX`], no allocation, cleared at the next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recent {
    items: [Gesture; Recent::MAX],
    len: usize,
}

impl Recent {
    pub const MAX: usize = 4;

    pub const fn new() -> Recent {
        let none = Gesture::new(Target::A, GestureKind::Short, Millis::ZERO);
        Recent {
            items: [none; Recent::MAX],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, gesture: Gesture) {
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = gesture;
            self.len += 1;
        }
    }

    pub fn as_slice(&self) -> &[Gesture] {
        &self.items[..self.len]
    }
}

impl Default for Recent {
    fn default() -> Recent {
        Recent::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Press {
    /// Raw press time.
    at: Millis,
    /// The `P_HOLD` the press runs with, taken when it began.
    hold: Millis,
    /// Nothing more is reported for this press.
    spent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Up,
    DownPending(Press),
    Down(Press),
    UpPending { press: Press, released: Millis },
}

impl Phase {
    fn spend(&mut self) {
        match self {
            Phase::Down(p) | Phase::UpPending { press: p, .. } => p.spent = true,
            Phase::Up | Phase::DownPending(_) => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chord {
    Idle,
    /// Both presses are down, or one of them has been let go: no single-button gesture of either
    /// happens. `ats` are the raw press times by button; `released` once a member was let go
    /// (then it can only end short).
    Candidate {
        ats: [Millis; 2],
        hold: Millis,
        released: bool,
    },
    /// The chord acted or was cancelled: nothing is reported until both buttons are up.
    Spent,
}

#[derive(Debug, Clone, Copy)]
enum Due {
    Phase(usize),
    ChordLong,
}

/// Debounces both buttons and classifies presses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classifier {
    phases: [Phase; 2],
    chord: Chord,
    hold: Millis,
}

impl Default for Classifier {
    fn default() -> Classifier {
        Classifier::new()
    }
}

fn first_of(ats: [Millis; 2]) -> Millis {
    ats[A].min(ats[B])
}

impl Classifier {
    pub fn new() -> Classifier {
        Classifier {
            phases: [Phase::Up; 2],
            chord: Chord::Idle,
            hold: P_HOLD,
        }
    }

    /// Marks a button that is already down at boot (the wake press) as consumed: its release, or a
    /// bounce of it, produces nothing, and it never joins a chord. Seeding both
    /// buttons (a chord wake) also keeps the chord's rule: nothing until both are up.
    pub fn seed_consumed(&mut self, button: Button) {
        self.phases[index(button)] = Phase::Down(Press {
            at: Millis::ZERO,
            hold: self.hold,
            spent: true,
        });
        if self.phases.iter().all(|p| matches!(p, Phase::Down(_))) {
            self.chord = Chord::Spent;
        }
    }

    /// `P_HOLD` from the settings; a press already down keeps the value it began with, the next
    /// press uses this one.
    pub fn set_timings(&mut self, hold: Millis) {
        self.hold = hold;
    }

    /// A raw (undebounced) level of `button` at `now`. Repeating the current level is harmless.
    pub fn level(&mut self, now: Millis, button: Button, level: Level) -> Vec<Gesture> {
        let mut out = Vec::new();
        self.advance(now, &mut out);
        let phase = &mut self.phases[index(button)];
        *phase = match (*phase, level) {
            (Phase::Up, Level::Pressed) => Phase::DownPending(Press {
                at: now,
                hold: self.hold,
                spent: false,
            }),
            (Phase::UpPending { press, .. }, Level::Pressed) => Phase::Down(press),
            (Phase::DownPending(_), Level::Released) => Phase::Up,
            (Phase::Down(press), Level::Released) => Phase::UpPending {
                press,
                released: now,
            },
            (other, _) => other,
        };
        self.settle(&mut out);
        out
    }

    /// A deadline from [`Classifier::next_deadline`] passed.
    pub fn tick(&mut self, now: Millis) -> Vec<Gesture> {
        let mut out = Vec::new();
        self.advance(now, &mut out);
        out
    }

    /// The earliest time at which [`Classifier::tick`] has something to do; `None` while both
    /// buttons are up, or while they are held past every hold: no timer runs while idle.
    pub fn next_deadline(&self) -> Option<Millis> {
        self.earliest().map(|(at, _)| at)
    }

    fn phase_deadline(&self, i: usize) -> Option<(Millis, u8)> {
        match self.phases[i] {
            Phase::Up => None,
            Phase::DownPending(p) => Some((p.at.saturating_add(P_DEBOUNCE), 0)),
            Phase::Down(p) if p.spent => None,
            Phase::Down(p) => Some((p.at.saturating_add(p.hold), 1)),
            Phase::UpPending { released, .. } => Some((released.saturating_add(P_DEBOUNCE), 1)),
        }
    }

    /// Both presses of a chord are down at `first press + P_HOLD`.
    fn chord_long_deadline(&self) -> Option<Millis> {
        let Chord::Candidate {
            ats,
            hold,
            released: false,
        } = self.chord
        else {
            return None;
        };
        self.phases
            .iter()
            .all(|p| matches!(p, Phase::Down(_)))
            .then(|| first_of(ats).saturating_add(hold))
    }

    /// Ties go to the debounce of a press (it can still join a chord), then to the phases in
    /// order, then the chord.
    fn earliest(&self) -> Option<(Millis, Due)> {
        let phases = (0..2).filter_map(|i| {
            self.phase_deadline(i)
                .map(|(at, rank)| ((at, rank, i), Due::Phase(i)))
        });
        let chord = self
            .chord_long_deadline()
            .map(|at| ((at, 1, 2), Due::ChordLong));
        phases
            .chain(chord)
            .min_by_key(|(key, _)| *key)
            .map(|((at, _, _), due)| (at, due))
    }

    fn advance(&mut self, now: Millis, out: &mut Vec<Gesture>) {
        while let Some((at, due)) = self.earliest() {
            if at > now {
                return;
            }
            match due {
                Due::Phase(i) => self.fire_phase(i, out),
                Due::ChordLong => {
                    if let Chord::Candidate { ats, .. } = self.chord {
                        self.chord = Chord::Spent;
                        out.push(Gesture::new(
                            Target::Chord,
                            GestureKind::Long,
                            first_of(ats),
                        ));
                    }
                }
            }
        }
    }

    fn fire_phase(&mut self, i: usize, out: &mut Vec<Gesture>) {
        match self.phases[i] {
            Phase::DownPending(p) => self.debounced_down(i, p),
            Phase::Down(p) => {
                self.phases[i] = Phase::Down(Press { spent: true, ..p });
                if !p.spent {
                    out.push(Gesture::new(button_of(i).into(), GestureKind::Long, p.at));
                }
            }
            Phase::UpPending { press, .. } => {
                self.phases[i] = Phase::Up;
                if let Chord::Candidate { released, .. } = &mut self.chord {
                    *released = true;
                }
                if !press.spent {
                    out.push(Gesture::new(
                        button_of(i).into(),
                        GestureKind::Short,
                        press.at,
                    ));
                }
                self.settle(out);
            }
            Phase::Up => {}
        }
    }

    /// A press of button `i` has stayed down `P_DEBOUNCE`: a chord with the other button, or a
    /// press of its own; nothing while a chord is still being let go.
    fn debounced_down(&mut self, i: usize, p: Press) {
        if !matches!(self.chord, Chord::Idle) {
            self.phases[i] = Phase::Down(Press { spent: true, ..p });
            return;
        }
        match self.partner(i, p.at) {
            Some(q) => self.form_chord(i, p, q),
            None => self.phases[i] = Phase::Down(p),
        }
    }

    /// The other button's press that a press of `i` at `at` joins into a chord: still undecided
    /// (not spent), made at most `P_CHORD` earlier, and down when `at` happened.
    fn partner(&self, i: usize, at: Millis) -> Option<Press> {
        let q = match self.phases[1 - i] {
            Phase::Down(q) => q,
            Phase::UpPending { press, released } if at < released => press,
            _ => return None,
        };
        (!q.spent && at.saturating_since(q.at) <= P_CHORD).then_some(q)
    }

    fn form_chord(&mut self, i: usize, p: Press, q: Press) {
        let mut ats = [q.at; 2];
        ats[i] = p.at;
        self.phases[i] = Phase::Down(p);
        self.phases[0].spend();
        self.phases[1].spend();
        let hold = if q.at <= p.at { q.hold } else { p.hold };
        self.chord = Chord::Candidate {
            ats,
            hold,
            released: false,
        };
    }

    /// Both buttons are up: a chord that ended before its hold was a short chord; a spent chord
    /// is over.
    fn settle(&mut self, out: &mut Vec<Gesture>) {
        if !self.phases.iter().all(|p| matches!(p, Phase::Up)) {
            return;
        }
        if let Chord::Candidate { ats, .. } = std::mem::replace(&mut self.chord, Chord::Idle) {
            out.push(Gesture::new(
                Target::Chord,
                GestureKind::Short,
                first_of(ats),
            ));
        }
    }
}

#[cfg(test)]
mod tests;
