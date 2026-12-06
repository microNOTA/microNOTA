// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The lock screen of a device whose lock is on: every wake that would
//! show a screen lands on `Screen::Locked`, and `App::enter_with` sends any screen that shows what the device holds there until an unlock (the screens
//! that may stand while locked are `open_while_locked`: the boot, the clock sync, the sleep frame, a recording, a reminder). Three modes: the blind
//! pattern (Standby drawn as the lock; the lock mark changes once when the device takes presses; no press is drawn; a wrong pattern says so), the
//! combination lock (after `P_DLOCK_PATTERN_TRIES` wrong patterns, the long chord, or a restart in that state), and the wait (shown once, then the
//! device sleeps with no timer; a button wake shows it again). A hold of A records in the first two modes and in the wait.
//!
//! Every entry goes through the policy's chain: the counter is written (`Effect::Lock`, answered by `Event::Lock`) **before** the entry is checked
//! and a right entry clears it, so cutting the power mid-try still costs the try. The compare (PBKDF2) is `LockCmd::Verify`, run by the executor off the `app` thread
//! and answered with `LockEvent::Checked`. Presses while the write or the compare is out count for nothing. What was entered never prints.

use super::{slot, Awaiting, Entry, LockUi};
use crate::app::{App, Effect, LockCmd, Screen, SleepReason};
use crate::boot::ResetScope;
use crate::gesture::{Button, Gesture, GestureKind, Level, Target};
use crate::lock::input::{PatternEntry, PatternEvent, PinEntry, PinEvent, Redacted, Timings};
use crate::lock::policy::{Begin, Checked, LockRecord, Outcome, Pending};
use crate::lock::setup::Note;
use crate::params::P_PIN_LEN;
use crate::time::Millis;
use crate::view::{LockCard, LockMark, LockView, PinName, ReminderView, StandbyView, ViewModel};

/// What the lock screen takes now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// The blind pattern; `wrong`: the last one was wrong and the screen says so.
    Pattern { wrong: bool },
    /// The combination lock; `wrong`: the last PIN was wrong.
    Pin { wrong: bool },
    /// The wait, shown once; `left` is what remained when it was drawn.
    Wait { left: Millis },
}

#[derive(Debug)]
pub(super) struct Gate {
    mode: Mode,
    pattern: PatternEntry,
    pin: PinEntry,
}

/// The screens that may stand while the lock is closed: nothing of them shows what the device holds.
pub(in crate::app) const fn open_while_locked(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Boot
            | Screen::TimeSync
            | Screen::Locked
            | Screen::Standby
            | Screen::Unsupported
            | Screen::Hello
            | Screen::Reminder { .. }
            | Screen::RecStarting
            | Screen::Recording
            | Screen::Stopping
    )
}

/// The events of one entry's edge or tick.
enum Events {
    Pattern(Vec<PatternEvent>),
    Pin(Vec<PinEvent>),
}

impl LockUi {
    /// The buttons that were down at the boot (the wake press) are no symbol.
    pub(in crate::app) fn at_boot(wake_press: &[Button]) -> LockUi {
        let mut ui = LockUi::default();
        for button in wake_press {
            ui.held[slot(*button)] = true;
        }
        ui
    }
}

impl App {
    /// Whether the lock is on and not yet opened in this boot.
    pub(in crate::app) fn locked(&self) -> bool {
        self.lock.record.is_some() && !self.lock.unlocked
    }

    /// The lock screen was entered: the mode is decided from the record (a running wait, the PIN after the pattern's tries, else the pattern).
    pub(in crate::app) fn gate_enter(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let utc = self.reminder_utc(now);
        let timings = Timings {
            hold: self.ui.hold,
            ..Timings::DEFAULT
        };
        let held = self.lock.held;
        let Some(record) = self.lock.record.as_mut() else {
            return;
        };
        let mut gate = Gate {
            mode: Mode::Pattern { wrong: false },
            pattern: PatternEntry::new(record.pattern_len(), timings),
            pin: PinEntry::new(P_PIN_LEN, timings),
        };
        for (button, down) in [(Button::A, held[0]), (Button::B, held[1])] {
            if down {
                gate.pattern.seed_consumed(button);
                gate.pin.seed_consumed(button);
            }
        }
        match record.waiting(utc) {
            Some((wait, writes)) => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                gate.mode = Mode::Wait {
                    left: wait.remaining,
                };
            }
            None if !record.pattern_allowed() => gate.mode = Mode::Pin { wrong: false },
            None => {}
        }
        self.lock.awaiting = None;
        self.lock.gate = Some(gate);
        self.gate_sleeps_on_wait(fx);
    }

    /// The wait is drawn once and the device sleeps, no timer set.
    fn gate_sleeps_on_wait(&mut self, fx: &mut Vec<Effect>) {
        if self
            .gate_mode()
            .is_some_and(|m| matches!(m, Mode::Wait { .. }))
        {
            fx.push(Effect::Render);
            fx.push(Effect::EnterDeepSleep(SleepReason::Locked));
        }
    }

    fn gate_mode(&self) -> Option<Mode> {
        self.lock.gate.as_ref().map(|g| g.mode)
    }

    /// The lock screen on show is the wait (a press during its sleep sequence cancels the sleep, as on Standby).
    pub(in crate::app) fn gate_waiting(&self) -> bool {
        self.screen == Screen::Locked
            && self
                .gate_mode()
                .is_some_and(|m| matches!(m, Mode::Wait { .. }))
    }

    pub(in crate::app) fn gate_edge(
        &mut self,
        now: Millis,
        button: Button,
        level: Level,
        fx: &mut Vec<Effect>,
    ) {
        if self.lock.awaiting.is_some() {
            return;
        }
        let events = match self.lock.gate.as_mut() {
            Some(Gate {
                mode: Mode::Pattern { .. },
                pattern,
                ..
            }) => Events::Pattern(pattern.edge(now, button, level)),
            Some(Gate {
                mode: Mode::Pin { .. },
                pin,
                ..
            }) => Events::Pin(pin.edge(now, button, level)),
            _ => return,
        };
        self.gate_events(now, events, fx);
    }

    pub(in crate::app) fn gate_tick(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.lock.awaiting.is_some() {
            return;
        }
        let events = match self.lock.gate.as_mut() {
            Some(Gate {
                mode: Mode::Pattern { .. },
                pattern,
                ..
            }) => Events::Pattern(pattern.tick(now)),
            Some(Gate {
                mode: Mode::Pin { .. },
                pin,
                ..
            }) => Events::Pin(pin.tick(now)),
            _ => return,
        };
        self.gate_events(now, events, fx);
    }

    /// The entry's own hold and clear deadlines: none while no button is down, none in the wait.
    pub(in crate::app) fn gate_deadline(&self) -> Option<Millis> {
        match self.lock.gate.as_ref()? {
            Gate {
                mode: Mode::Pattern { .. },
                pattern,
                ..
            } => pattern.next_deadline(),
            Gate {
                mode: Mode::Pin { .. },
                pin,
                ..
            } => pin.next_deadline(),
            _ => None,
        }
    }

    fn gate_events(&mut self, now: Millis, events: Events, fx: &mut Vec<Effect>) {
        match events {
            Events::Pattern(events) => {
                for event in events {
                    match event {
                        // blind: no press is drawn
                        PatternEvent::Added { .. } | PatternEvent::Cleared => {}
                        PatternEvent::Complete(pattern) => {
                            self.gate_check(now, Entry::Pattern(pattern), fx);
                        }
                        PatternEvent::PinRequested => self.gate_open_pin(fx),
                    }
                }
            }
            Events::Pin(events) => {
                for event in events {
                    match event {
                        PinEvent::Turned { .. } | PinEvent::Moved { .. } => fx.push(Effect::Render),
                        PinEvent::Complete(pin) => self.gate_check(now, Entry::Pin(pin), fx),
                    }
                }
            }
        }
    }

    /// The long chord on the pattern: the combination lock, and the pattern's remaining tries are given up.
    fn gate_open_pin(&mut self, fx: &mut Vec<Effect>) {
        if let Some(record) = self.lock.record.as_mut() {
            let writes = record.open_pin();
            if !writes.is_empty() {
                fx.push(Effect::Lock(LockCmd::Write(writes)));
            }
        }
        self.gate_to_pin(false, fx);
    }

    fn gate_to_pin(&mut self, wrong: bool, fx: &mut Vec<Effect>) {
        let held = self.lock.held;
        if let Some(gate) = self.lock.gate.as_mut() {
            gate.mode = Mode::Pin { wrong };
            gate.pin.reset();
            for (button, down) in [(Button::A, held[0]), (Button::B, held[1])] {
                if down {
                    gate.pin.seed_consumed(button);
                }
            }
        }
        fx.push(Effect::Render);
    }

    /// Counts the entry (the write goes out first); the check follows the answer.
    fn gate_check(&mut self, now: Millis, entry: Entry, fx: &mut Vec<Effect>) {
        let utc = self.reminder_utc(now);
        let Some(record) = self.lock.record.as_mut() else {
            return;
        };
        match record.begin(utc, &entry) {
            Begin::Try { pending, writes } => {
                self.lock.awaiting = Some(Awaiting::Gate { pending, entry });
                fx.push(Effect::Lock(LockCmd::Write(writes)));
            }
            Begin::Wait { wait, writes } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                self.gate_wait(wait.remaining, fx);
            }
            Begin::PinRequired => self.gate_to_pin(false, fx),
        }
    }

    fn gate_wait(&mut self, left: Millis, fx: &mut Vec<Effect>) {
        if let Some(gate) = self.lock.gate.as_mut() {
            gate.mode = Mode::Wait { left };
        }
        self.gate_sleeps_on_wait(fx);
    }

    /// The answer to the counter's write: only a stored counter lets the entry be checked (fail closed); the check is sent off the
    /// `app` thread.
    pub(in crate::app) fn gate_verify(
        &mut self,
        _now: Millis,
        pending: Pending,
        entry: Entry,
        stored: bool,
        fx: &mut Vec<Effect>,
    ) {
        let was_pattern = matches!(entry, Entry::Pattern(_));
        if !stored {
            drop(pending);
            return self.gate_again(was_pattern, true, fx);
        }
        let Some(record) = self.lock.record.as_ref() else {
            return;
        };
        let check = record.check(pending.written(), entry);
        self.lock.awaiting = Some(Awaiting::Checking {
            gate: true,
            was_pattern,
        });
        fx.push(Effect::Lock(LockCmd::Verify(Box::new(check))));
    }

    /// The compare has answered: the outcome of the entry.
    pub(in crate::app) fn gate_checked(
        &mut self,
        now: Millis,
        checked: Checked,
        was_pattern: bool,
        fx: &mut Vec<Effect>,
    ) {
        let utc = self.reminder_utc(now);
        let Some(record) = self.lock.record.as_mut() else {
            return;
        };
        let outcome = record.finish(checked, utc);
        let pattern_open = record.pattern_allowed();
        match outcome {
            Outcome::Unlocked { writes } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                self.gate_unlock(now, fx);
            }
            Outcome::Failed { writes, wait, .. } => {
                if !writes.is_empty() {
                    fx.push(Effect::Lock(LockCmd::Write(writes)));
                }
                match wait {
                    Some(wait) => self.gate_wait(wait.remaining, fx),
                    None => self.gate_again(was_pattern, pattern_open, fx),
                }
            }
            Outcome::Wipe => {
                self.lock.gate = None;
                fx.push(Effect::Reset(ResetScope::DeviceAndCard));
            }
        }
    }

    /// A wrong (or uncounted) entry: the pattern says `WRONG PATTERN` and takes presses again while it is still taken, else the wheels come
    /// (without a note: the pattern was the wrong one); a wrong PIN starts them again from 0 with `WRONG PIN`.
    fn gate_again(&mut self, was_pattern: bool, pattern_open: bool, fx: &mut Vec<Effect>) {
        if was_pattern && pattern_open {
            if let Some(gate) = self.lock.gate.as_mut() {
                gate.mode = Mode::Pattern { wrong: true };
                gate.pattern.reset();
            }
            fx.push(Effect::Render);
        } else {
            self.gate_to_pin(!was_pattern, fx);
        }
    }

    /// A right entry: the counter is cleared, the device is open for the rest of this wake and Home shows.
    fn gate_unlock(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.lock.unlocked = true;
        self.lock.gate = None;
        self.lock.awaiting = None;
        self.path.clear();
        self.goto(now, Screen::Home, fx);
    }

    /// A hold of A on the lock screen records without an unlock; the combination lock's footers offer nothing else.
    pub(in crate::app) fn gate_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        fx: &mut Vec<Effect>,
    ) {
        let on_wheels = matches!(self.gate_mode(), Some(Mode::Pin { .. }));
        if (gesture.target, gesture.kind) == (Target::A, GestureKind::Long)
            && !on_wheels
            && self.lock.awaiting.is_none()
        {
            self.begin_capture(now, fx);
        }
    }

    // --- the views --------------------------------------------------------------------

    /// What the panel shows while the lock is closed, for the screens that may stand then; `None` for a recording (its own view).
    pub(in crate::app) fn locked_view(&self) -> Option<ViewModel> {
        if !self.locked() {
            return None;
        }
        match &self.screen {
            Screen::Recording | Screen::RecStarting | Screen::Stopping => {
                self.recording_view().map(ViewModel::Recording)
            }
            Screen::Reminder { .. } => self.hidden_reminder_view(),
            _ => Some(self.lock_card_view()),
        }
    }

    /// The sleep frame of a device with a lock: Standby drawn as the lock, unlocked or not.
    pub(in crate::app) fn asleep_view(&self) -> ViewModel {
        self.lock_screen_card(LockMark::Asleep)
    }

    fn lock_card_view(&self) -> ViewModel {
        let Some(gate) = self
            .lock
            .gate
            .as_ref()
            .filter(|_| self.screen == Screen::Locked)
        else {
            return self.lock_screen_card(LockMark::Asleep);
        };
        match gate.mode {
            Mode::Pattern { wrong } => self.lock_screen_card(if wrong {
                LockMark::Wrong
            } else {
                LockMark::Ready
            }),
            Mode::Pin { wrong } => {
                let (digits, active) = wheels(&gate.pin);
                let tries = self.lock.record.as_ref().and_then(LockRecord::tries_left);
                let note = match (tries, wrong) {
                    (Some(n), _) => Some(Note::TriesLeft(n)),
                    (None, true) => Some(Note::Wrong),
                    (None, false) => None,
                };
                self.lock_view_of(LockCard::Pin {
                    name: PinName::Current,
                    digits,
                    active,
                    note,
                })
            }
            Mode::Wait { left } => {
                let failures = self.lock.record.as_ref().map_or(0, LockRecord::failures);
                self.lock_view_of(LockCard::Wait { left, failures })
            }
        }
    }

    fn lock_screen_card(&self, mark: LockMark) -> ViewModel {
        let hidden = !self
            .lock
            .record
            .as_ref()
            .is_some_and(LockRecord::titles_shown);
        let mut standby: StandbyView = self.standby_view();
        if hidden {
            standby.next_event = standby.next_event.map(|event| event.untitled());
        }
        self.lock_view_of(LockCard::Screen {
            mark,
            standby,
            hidden,
        })
    }

    fn lock_view_of(&self, card: LockCard) -> ViewModel {
        ViewModel::Lock(LockView {
            card,
            battery: self.shown_battery(),
            rail: crate::nav::Rail::None,
            glyph: Default::default(),
        })
    }

    /// A reminder while locked: "Reminder" with its time, the title (and the place) only while `TITLES` is on and no entry has failed.
    fn hidden_reminder_view(&self) -> Option<ViewModel> {
        let ViewModel::Reminder(view) = self.question_place_view(&self.screen)? else {
            return None;
        };
        if self
            .lock
            .record
            .as_ref()
            .is_some_and(LockRecord::titles_shown)
        {
            return Some(ViewModel::Reminder(view));
        }
        Some(self.lock_view_of(LockCard::Reminder(ReminderView {
            title: String::new(),
            place: None,
            ..view
        })))
    }
}

fn wheels(pin: &PinEntry) -> ([u8; P_PIN_LEN], usize) {
    let mut digits = [0; P_PIN_LEN];
    for (i, d) in digits.iter_mut().enumerate() {
        *d = pin.digit(i).map_or(0, Redacted::get);
    }
    (digits, pin.active())
}
