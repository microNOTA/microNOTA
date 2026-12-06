// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `LOCK` row in the application: `set_lock` gives the lock as
//! the executor holds it (`None` is off; before the call the row is not in the tree); B long `SET` opens the flow of `lock::setup`: to turn
//! the lock on the options card, the pattern twice and the PIN twice; to change or turn it off the current pattern or PIN first.
//!
//! An entry takes the raw edges of the buttons (the gesture classifier is fed too and its gestures dropped, since an entry has no labels),
//! the options card the gestures. The current secret goes through the policy's chain, so a wrong one costs a try like any other: the counter
//! is written (`Effect::Lock`, answered by `Event::Lock`) **before** the entry is checked; a right entry clears it; a wait leaves the flow;
//! the wipe's failure asks for the reset of the device and the card. The compare (PBKDF2) is `LockCmd::Verify`, run by the executor off the `app` thread and answered with `LockEvent::Checked`. The pattern entered twice stays on show for `SHOW` so the last press is seen.
//!
//! The finished setup is one `LockCmd::Make` (the executor draws the salts, hashes and stores the seven keys) or `LockCmd::Remove`; the answer
//! updates the record and returns to Settings. Tests: `app/tests/lock.rs`, `crates/sim/tests/lock_row.rs`.

mod gate;

pub(in crate::app) use gate::open_while_locked;
use gate::Gate;

use super::{App, Effect, LockCmd, LockEvent, Screen, Timer};
use crate::boot::ResetScope;
use crate::gesture::{Button, Gesture, GestureKind, Level, Target};
use crate::lock::input::Timings;
use crate::lock::policy::{Begin, Checked, Entry, LockRecord, Outcome, Pending};
use crate::lock::setup::{Flow, Out, Row, Step, SHOW};
use crate::nav::Label;
use crate::time::Millis;
use crate::view::{LockCard, LockView, PatternName, PinName, ToastKind};

/// What the application keeps of the lock.
#[derive(Debug, Default)]
pub(super) struct LockUi {
    /// The lock as the executor holds it; `None` while it is off.
    record: Option<LockRecord>,
    /// `set_lock` has been called: the row is in the tree.
    known: bool,
    flow: Option<Flow>,
    awaiting: Option<Awaiting>,
    /// The buttons down now, for the press that opened an entry.
    held: [bool; 2],
    /// When the options card last came on show: a press that began before it (the one that ended an entry) is no gesture of the card.
    form_since: Millis,
    on_form: bool,
    /// The lock was opened in this boot: the screens behind it are open (a lock made in this boot opens it too).
    unlocked: bool,
    /// The lock screen's state while `Screen::Locked` is on show.
    gate: Option<Gate>,
}

/// The write whose answer the flow waits for.
#[derive(Debug)]
enum Awaiting {
    /// The counter of this entry is being written: the entry is checked after it.
    Entry {
        pending: Pending,
        entry: Entry,
    },
    Made,
    Removed,
    /// The counter of an entry on the lock screen is being written: the entry is checked after it.
    Gate {
        pending: Pending,
        entry: Entry,
    },
    /// The counter is stored and the compare runs off the `app` thread (`LockCmd::Verify`); presses count for nothing meanwhile.
    Checking {
        gate: bool,
        was_pattern: bool,
    },
}

impl LockUi {
    /// An entry's counter is being written or its compare runs: what is pressed meanwhile counts for nothing.
    fn checking(&self) -> bool {
        matches!(
            self.awaiting,
            Some(Awaiting::Entry { .. } | Awaiting::Checking { gate: false, .. })
        )
    }
}

const fn slot(button: Button) -> usize {
    match button {
        Button::A => 0,
        Button::B => 1,
    }
}

impl App {
    /// The lock as it is stored, once at start: `LOCK` joins the tree. The executor passes `None` for a device without one.
    pub fn set_lock(&mut self, record: Option<LockRecord>) {
        self.lock.record = record;
        self.lock.known = true;
    }

    /// Whether a lock is on; `None` until `set_lock`.
    pub fn lock_on(&self) -> Option<bool> {
        self.lock.known.then(|| self.lock.record.is_some())
    }

    /// B long on the `LOCK` row.
    pub(super) fn lock_open(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !self.lock.known {
            return;
        }
        let timings = Timings {
            hold: self.ui.hold,
            ..Timings::DEFAULT
        };
        self.lock.flow = Some(match &self.lock.record {
            Some(record) => Flow::change(record, timings),
            None => Flow::turn_on(timings),
        });
        self.lock.awaiting = None;
        self.lock.on_form = self
            .lock
            .flow
            .as_ref()
            .is_some_and(|flow| flow.step() == Step::Form);
        self.lock.form_since = now;
        self.open(now, Screen::Lock, fx);
        self.lock_seed();
    }

    /// The buttons down when an entry begins are no symbol of it.
    fn lock_seed(&mut self) {
        let held = self.lock.held;
        if let Some(flow) = self.lock.flow.as_mut().filter(|flow| flow.takes_edges()) {
            for (button, down) in [(Button::A, held[0]), (Button::B, held[1])] {
                if down {
                    flow.seed_consumed(button);
                }
            }
        }
    }

    /// The raw edge of a button: remembered, and the entry's when one is on.
    pub(super) fn lock_edge(
        &mut self,
        now: Millis,
        button: Button,
        level: Level,
        fx: &mut Vec<Effect>,
    ) {
        self.lock.held[slot(button)] = level.is_pressed();
        if self.screen == Screen::Locked {
            return self.gate_edge(now, button, level, fx);
        }
        if self.screen != Screen::Lock {
            return;
        }
        if self.lock.checking() {
            return;
        }
        let Some(flow) = self.lock.flow.as_mut().filter(|flow| flow.takes_edges()) else {
            return;
        };
        let out = flow.edge(now, button, level);
        self.lock_out(now, out, fx);
    }

    pub(super) fn lock_tick(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen == Screen::Locked {
            return self.gate_tick(now, fx);
        }
        if self.screen != Screen::Lock {
            return;
        }
        if self.lock.checking() {
            return;
        }
        let Some(flow) = self.lock.flow.as_mut().filter(|flow| flow.takes_edges()) else {
            return;
        };
        let out = flow.tick(now);
        self.lock_out(now, out, fx);
    }

    /// The entry's own hold and clear deadlines (none while no button is down, none on the options card).
    pub(super) fn lock_deadline(&self) -> Option<Millis> {
        if self.screen == Screen::Locked {
            return self.gate_deadline();
        }
        if self.screen != Screen::Lock {
            return None;
        }
        self.lock
            .flow
            .as_ref()
            .filter(|flow| flow.takes_edges())
            .and_then(Flow::next_deadline)
    }

    /// The options card: A short up, B short down, B long sets the line or goes on.
    pub(super) fn lock_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if self.lock.checking() {
            return;
        }
        let Some(flow) = self.lock.flow.as_mut() else {
            return;
        };
        if gesture.pressed_at < self.lock.form_since {
            return;
        }
        let out = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => flow.up(),
            (Target::B, GestureKind::Short) => flow.down(),
            (Target::B, GestureKind::Long) => flow.set(),
            _ => return,
        };
        self.lock_out(now, out, fx);
        self.lock_seed();
    }

    /// The last press of the pattern has been on show long enough.
    pub(super) fn lock_advance(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(flow) = self.lock.flow.as_mut() else {
            return;
        };
        let out = flow.advance();
        self.lock_out(now, out, fx);
    }

    fn lock_out(&mut self, now: Millis, out: Vec<Out>, fx: &mut Vec<Effect>) {
        self.lock_out_steps(now, out, fx);
        let on_form = self
            .lock
            .flow
            .as_ref()
            .is_some_and(|flow| flow.step() == Step::Form);
        if on_form && !self.lock.on_form {
            self.lock.form_since = now;
        }
        self.lock.on_form = on_form;
    }

    fn lock_out_steps(&mut self, now: Millis, out: Vec<Out>, fx: &mut Vec<Effect>) {
        for step in out {
            match step {
                Out::Draw | Out::Back => self.render_if_ready(now, fx),
                Out::Show => self.timers.set(Timer::LockShow, now.saturating_add(SHOW)),
                Out::CheckPattern(pattern) => self.lock_check(now, Entry::Pattern(pattern), fx),
                Out::CheckPin(pin) => self.lock_check(now, Entry::Pin(pin), fx),
                Out::PinRequested => self.lock_open_pin(now, fx),
                Out::Make(setup) => {
                    self.lock.awaiting = Some(Awaiting::Made);
                    fx.push(Effect::Lock(LockCmd::Make(setup)));
                }
                Out::TurnOff => {
                    self.lock.awaiting = Some(Awaiting::Removed);
                    fx.push(Effect::Lock(LockCmd::Remove));
                }
            }
        }
    }

    /// The long chord on the current pattern: the PIN, and the pattern's remaining tries are given up.
    fn lock_open_pin(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(record) = self.lock.record.as_mut() else {
            return;
        };
        let writes = record.open_pin();
        if !writes.is_empty() {
            fx.push(Effect::Lock(LockCmd::Write(writes)));
        }
        if let Some(flow) = self.lock.flow.as_mut() {
            let out = flow.to_pin();
            self.lock_out(now, out, fx);
        }
    }

    /// Counts the entry (the write goes out first); the check follows the answer.
    fn lock_check(&mut self, now: Millis, entry: Entry, fx: &mut Vec<Effect>) {
        let utc = self.reminder_utc(now);
        let Some(record) = self.lock.record.as_mut() else {
            return self.lock_leave(now, fx);
        };
        match record.begin(utc, &entry) {
            Begin::Try { pending, writes } => {
                self.lock.awaiting = Some(Awaiting::Entry { pending, entry });
                fx.push(Effect::Lock(LockCmd::Write(writes)));
            }
            Begin::Wait { writes, .. } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                self.lock_leave(now, fx);
            }
            Begin::PinRequired => {
                if let Some(flow) = self.lock.flow.as_mut() {
                    let out = flow.to_pin();
                    self.lock_out(now, out, fx);
                }
            }
        }
    }

    /// The answer to the counter's write: only a stored counter lets the entry be checked, and the check is sent off the `app` thread.
    fn lock_verify(
        &mut self,
        now: Millis,
        pending: Pending,
        entry: Entry,
        stored: bool,
        fx: &mut Vec<Effect>,
    ) {
        if !stored {
            drop(pending);
            return self.lock_refused(now, fx);
        }
        let Some(record) = self.lock.record.as_ref() else {
            return self.lock_leave(now, fx);
        };
        let was_pattern = matches!(entry, Entry::Pattern(_));
        let check = record.check(pending.written(), entry);
        self.lock.awaiting = Some(Awaiting::Checking {
            gate: false,
            was_pattern,
        });
        fx.push(Effect::Lock(LockCmd::Verify(Box::new(check))));
    }

    /// The compare has answered: the outcome of the entry.
    fn lock_checked(
        &mut self,
        now: Millis,
        checked: Checked,
        was_pattern: bool,
        fx: &mut Vec<Effect>,
    ) {
        let utc = self.reminder_utc(now);
        let Some(record) = self.lock.record.as_mut() else {
            return self.lock_leave(now, fx);
        };
        let outcome = record.finish(checked, utc);
        let pattern_open = record.pattern_allowed();
        match outcome {
            Outcome::Unlocked { writes } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                if let Some(flow) = self.lock.flow.as_mut() {
                    let out = flow.unlocked();
                    self.lock_out(now, out, fx);
                }
            }
            Outcome::Failed { writes, wait, .. } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                if wait.is_some() {
                    return self.lock_leave(now, fx);
                }
                if let Some(flow) = self.lock.flow.as_mut() {
                    let out = if was_pattern && !pattern_open {
                        flow.to_pin()
                    } else {
                        flow.wrong()
                    };
                    self.lock_out(now, out, fx);
                }
            }
            Outcome::Wipe => {
                self.lock.flow = None;
                fx.push(Effect::Reset(ResetScope::DeviceAndCard));
            }
        }
    }

    /// The counter could not be stored: the entry is not checked (fail closed), and the card asks again.
    fn lock_refused(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some(flow) = self.lock.flow.as_mut() {
            let out = flow.wrong();
            self.lock_out(now, out, fx);
        }
    }

    /// Back to Settings with nothing changed.
    fn lock_leave(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.lock.flow = None;
        self.lock.awaiting = None;
        if self.screen == Screen::Lock {
            self.back(now, fx);
        }
    }

    /// The executor's answer to a write of the lock.
    pub(super) fn on_lock_event(&mut self, now: Millis, event: LockEvent, fx: &mut Vec<Effect>) {
        let waiting = self.lock.awaiting.take();
        match (event, waiting) {
            (LockEvent::Written(written), Some(Awaiting::Entry { pending, entry })) => {
                self.lock_verify(now, pending, entry, written.is_ok(), fx);
            }
            (LockEvent::Written(written), Some(Awaiting::Gate { pending, entry })) => {
                self.gate_verify(now, pending, entry, written.is_ok(), fx);
            }
            (LockEvent::Checked(checked), Some(Awaiting::Checking { gate, was_pattern })) => {
                if gate {
                    self.gate_checked(now, checked, was_pattern, fx);
                } else {
                    self.lock_checked(now, checked, was_pattern, fx);
                }
            }
            (LockEvent::Made(Ok(record)), Some(Awaiting::Made)) => {
                self.lock.record = Some(*record);
                self.lock.unlocked = true;
                self.lock_leave(now, fx);
            }
            (LockEvent::Removed(Ok(())), Some(Awaiting::Removed)) => {
                self.lock.record = None;
                self.lock_leave(now, fx);
            }
            (LockEvent::Made(Err(_)) | LockEvent::Removed(Err(_)), Some(_)) => {
                self.lock_leave(now, fx);
                self.show_toast(now, ToastKind::SaveFailed, fx);
            }
            (_, waiting) => self.lock.awaiting = waiting,
        }
    }

    /// Leaves nothing of the flow behind once its screen is gone (a sleep, a chord).
    pub(super) fn lock_settle(&mut self) {
        if self.screen != Screen::Lock {
            self.lock.flow = None;
            if !matches!(
                self.lock.awaiting,
                Some(Awaiting::Gate { .. } | Awaiting::Checking { gate: true, .. })
            ) {
                self.lock.awaiting = None;
            }
        }
    }

    /// B long's word on the options card: `SET` on a value, `OK` on the lines that go on; `None` for an entry.
    pub(super) fn lock_form_label(&self) -> Option<Label> {
        if self.screen != Screen::Lock {
            return None;
        }
        let flow = self.lock.flow.as_ref().filter(|f| f.step() == Step::Form)?;
        Some(match flow.row() {
            Row::Next | Row::TurnOff => Label::Ok,
            _ => Label::Set,
        })
    }

    /// The `LOCK` screen's view, from the flow.
    pub(super) fn lock_view(&self) -> Option<LockView> {
        let flow = self.lock.flow.as_ref()?;
        let note = flow.note();
        let card = match flow.step() {
            Step::Form => LockCard::Form {
                options: flow.options(),
                row: flow.row(),
                change: flow.is_change(),
            },
            Step::Current => LockCard::Pattern {
                name: PatternName::Current,
                places: flow.places(),
                shown: Vec::new(),
                note,
            },
            Step::Pattern { again } => LockCard::Pattern {
                name: if again {
                    PatternName::Again
                } else {
                    PatternName::New
                },
                places: flow.places(),
                shown: flow.shown().to_vec(),
                note,
            },
            Step::CurrentPin | Step::Pin { .. } => {
                let (digits, active) = flow.wheels();
                LockCard::Pin {
                    name: match flow.step() {
                        Step::Pin { again: true } => PinName::Again,
                        Step::Pin { again: false } => PinName::New,
                        _ => PinName::Current,
                    },
                    digits,
                    active,
                    note,
                }
            }
        };
        Some(LockView {
            card,
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        })
    }
}
