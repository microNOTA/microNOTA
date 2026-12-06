// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reminders inside the application.
//!
//! [`crate::agenda::reminder`] decides which reminder is due, missed or next; this file is the
//! `App` around it:
//!
//! * **The alarm.** [`Effect::SetAlarm`] carries the instant of the next reminder (`None`: none, or
//!   the clock is not set). It goes out once per boot as soon as the answer is known, again after
//!   every applied record, a zone or clock change when the instant differs, and always before a
//!   sleep. While the device is awake the same instant is the one-shot `Reminder` deadline
//!   ([`App::next_deadline`]); nothing else is armed (the idle audit).
//! * **A look at the agenda** (`check`): at the agenda's load of every boot, at the deadline and
//!   after an applied record. Reminders found `missed` are marked without a tone; the ones `due`
//!   are marked `Alerted` and shown one after the other. It runs with no record in flight, so
//!   that a reminder is never found twice.
//! * **The alert.** A tone once and the Reminder screen, inverted; during a capture nothing until
//!   it is over, a playback is paused first. A short = `LATER` (snoozed
//!   `P_REMIND_SNOOZE`), A long = dismiss, B long = `DONE` (the task's own `done` record) or `OK`
//!   (an event: the reminder is dismissed). Each answer is one journal record. Unanswered, the
//!   screen sleeps after `P_SLEEP_LIST` and does not ring again.
//! * **The alarm wake.** [`Wake::Alarm`](super::Wake::Alarm) draws nothing until the agenda has
//!   said whether anything is due: the first frame is the alert, or none at all when nothing is
//!   (the early match of a reminder beyond `K_ALARM_REACH`): the alarm is set again and the
//!   device sleeps with no tone and no frame. Any other outcome is an ordinary wake, and every
//!   wake starts the transcription wake trigger with its cooldown.
//!
//! Records wait in a queue for the one in flight (`agenda_commit` takes one at a time). Nothing
//! here is logged with a title: the alarm is an instant, the records print their type only.

use std::collections::VecDeque;

use super::agenda::CommitError;
use super::{AgendaState, App, AudioCmd, Effect, Screen, SleepReason};
use crate::agenda::index::NEXT_REMINDERS;
use crate::agenda::journal::{ItemRow, Op, ReminderStateRow, Src};
use crate::agenda::model::{ItemRef, ReminderState};
use crate::agenda::reminder::{look, next_alarm, snoozed, Due};
use crate::connect::Remind;
#[cfg(feature = "fieldlog")]
use crate::fieldlog::{AlarmEv, Note};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::params::ToneKind;
use crate::time::{ClockState, Millis, UnixSecs};
use crate::view::PlayState;

/// What the application keeps beside the rules of `agenda::reminder`.
#[derive(Debug)]
pub(super) struct ReminderFlow {
    /// The boot is an alarm wake whose first frame waits for the agenda's answer.
    held: bool,
    /// A look at the agenda is wanted (boot, deadline, applied record, zone or clock change).
    check_wanted: bool,
    /// The reminders being alerted, the one on the screen first.
    pub(super) alerts: VecDeque<Due>,
    /// The reminder that was on the screen when the device went to sleep: Standby names it.
    pub(super) unanswered: Option<Due>,
    /// How many of this alert's reminders are answered (the `1/2` of the screen).
    answered: usize,
    /// Records waiting for the one in flight.
    pub(super) ops: VecDeque<Op>,
    /// The screen the alert covers; `None` when it is the first frame of an alarm wake.
    under: Option<Screen>,
    /// The alarm last handed to the executor in this boot; `None` before the first.
    sent: Option<Option<UnixSecs>>,
    /// The awake `Reminder` deadline.
    deadline: Option<Millis>,
    /// Whether the clock was set when last looked at, and how many draws gave the time so far:
    /// a clock that has just been set is read again once the next draw has told the time.
    clock_set: bool,
    utc_gen: u32,
    clock_gen: Option<u32>,
    /// Whose reminders from the other side ring: both off until the connections' settings say.
    remind: Remind,
}

impl ReminderFlow {
    pub(super) fn new(held: bool, clock_set: bool) -> ReminderFlow {
        ReminderFlow {
            held,
            check_wanted: true,
            alerts: VecDeque::new(),
            unanswered: None,
            answered: 0,
            ops: VecDeque::new(),
            under: None,
            sent: None,
            deadline: None,
            clock_set,
            utc_gen: 0,
            clock_gen: None,
            remind: Remind::OFF,
        }
    }

    pub(super) fn utc_given(&mut self) {
        self.utc_gen = self.utc_gen.wrapping_add(1);
    }

    pub(super) fn deadline(&self) -> Option<Millis> {
        self.deadline
    }
}

/// The reminder on the Reminder screen (for its view): which one and its place among those that
/// alerted together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderShown {
    pub item: ItemRef,
    /// Its place in the item's reminder list.
    pub index: usize,
    /// The instant it was due.
    pub at: UnixSecs,
    /// 1-based, of `total`.
    pub position: usize,
    pub total: usize,
}

/// What the three answers of the screen mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Later,
    Dismiss,
    Done,
}

/// What the alarm should be, as far as this boot can tell.
enum Plan {
    /// Neither the agenda nor the index is here, or the clock's time is not known yet.
    Unknown,
    Set(Option<UnixSecs>),
}

impl App {
    /// The reminder the Reminder screen shows, if it is on show.
    pub fn reminder_shown(&self) -> Option<ReminderShown> {
        let flow = &self.reminder;
        let due = flow.alerts.front()?;
        matches!(self.screen, Screen::Reminder { .. }).then_some(ReminderShown {
            item: due.item,
            index: due.index,
            at: due.at,
            position: flow.answered + 1,
            total: flow.answered + flow.alerts.len(),
        })
    }

    /// The switches *Remind me of these on the device* of the two connections.
    pub fn remind(&self) -> Remind {
        self.reminder.remind
    }

    /// Sets the switches (at boot from the connections' settings, afterwards when the user flips one). The
    /// alarm is computed again at once, with no read of the other side: one of its reminders becomes the next
    /// alarm, or stops being it, through the same single alarm.
    pub fn set_remind(&mut self, now: Millis, remind: Remind, fx: &mut Vec<Effect>) {
        if self.reminder.remind != remind {
            self.reminder.remind = remind;
            self.reminders_changed(now, fx);
        }
    }

    /// The switches at boot, before the agenda is loaded: the alarm is computed when it is.
    pub(super) fn remind_at_boot(&mut self, remind: Remind) {
        self.reminder.remind = remind;
    }

    /// The alarm the clock chip should hold at `now`: `None` when this boot cannot tell yet,
    /// `Some(None)` for no alarm. The executor asks after a refused sleep.
    pub fn alarm(&self, now: Millis) -> Option<Option<UnixSecs>> {
        match self.alarm_plan(now) {
            Plan::Unknown => None,
            Plan::Set(at) => Some(at),
        }
    }

    fn alarm_plan(&self, now: Millis) -> Plan {
        if self.ui.reminders.is_off() || self.clock != ClockState::Set {
            return Plan::Set(None);
        }
        let Some(utc) = self.tx_clock(now).utc else {
            return Plan::Unknown;
        };
        match &self.agenda {
            AgendaState::Loaded(agenda) => {
                Plan::Set(next_alarm(agenda, utc, &self.tz, self.reminder.remind))
            }
            AgendaState::Index(Some(index)) | AgendaState::Loading(Some(index)) => {
                let lines = index.reminders();
                let next = lines
                    .iter()
                    .filter(|l| l.rings(self.reminder.remind))
                    .map(|l| l.at)
                    .filter(|&at| at > utc.get())
                    .min();
                match next {
                    Some(at) => Plan::Set(Some(UnixSecs::new(at))),
                    None if lines.len() < NEXT_REMINDERS => Plan::Set(None),
                    None => Plan::Unknown,
                }
            }
            _ => Plan::Unknown,
        }
    }

    /// The UTC time, while the clock is set and a draw has told it.
    pub(super) fn reminder_utc(&self, now: Millis) -> Option<UnixSecs> {
        (self.clock == ClockState::Set)
            .then(|| self.tx_clock(now).utc)
            .flatten()
    }

    /// Hands the executor the alarm when it differs from what it holds (or `force`), and arms the
    /// awake deadline at the same instant.
    pub(super) fn reminder_arm(&mut self, now: Millis, fx: &mut Vec<Effect>, force: bool) {
        let Plan::Set(at) = self.alarm_plan(now) else {
            self.reminder.deadline = None;
            return;
        };
        self.reminder.deadline = at.and_then(|at| self.reminder_deadline_at(at));
        if force || self.reminder.sent != Some(at) {
            self.reminder.sent = Some(at);
            fx.push(Effect::SetAlarm(at));
            #[cfg(feature = "fieldlog")]
            self.field_alarm(now, AlarmEv::Planned, at);
        }
    }

    /// The field log's `k=alm`: the moment the line is about and the clock's
    /// time now.
    #[cfg(feature = "fieldlog")]
    fn field_alarm(&mut self, now: Millis, ev: AlarmEv, plan: Option<UnixSecs>) {
        let at = self.reminder_utc(now);
        self.field_notes.push(Note::Alarm { ev, plan, at });
    }

    /// The monotonic time at which the clock reaches `at`, counted from the draw that told the
    /// time, so that the check finds the reminder due.
    fn reminder_deadline_at(&self, at: UnixSecs) -> Option<Millis> {
        let (stamp, utc) = self.utc_ref?;
        let secs = u64::try_from(at.get() - utc.get()).ok()?;
        Some(stamp.saturating_add(Millis::from_secs(secs)))
    }

    pub(super) fn reminder_tick(&mut self, now: Millis) {
        if self.reminder.deadline.is_some_and(|at| at <= now) {
            self.reminder.deadline = None;
            self.reminder.check_wanted = true;
        }
    }

    // --- the hooks ------------------------------------------------------------------------

    /// A record is on the card and applied (or refused): what it did to the reminders is looked at.
    pub(super) fn reminder_appended(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.check_wanted = true;
        self.reminder_arm(now, fx, false);
    }

    /// `REMINDERS` was turned on or off off sets no alarm at all, on looks
    /// at the agenda again, which finds nothing from before the moment it was turned on, and
    /// sets the next future reminder as the alarm.
    pub(super) fn reminders_changed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.check_wanted = true;
        self.reminder_arm(now, fx, false);
    }

    /// The zone changed: every instant moved and the local values stayed.
    pub(super) fn reminder_zone_changed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.check_wanted = true;
        self.reminder_arm(now, fx, false);
    }

    /// The agenda could not be read: an alarm wake is an ordinary one.
    pub(super) fn reminder_load_failed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.reminder.held {
            self.reminder_release(now, fx);
        }
    }

    /// The first frame of an alarm wake waits for the agenda's answer (list.rs).
    pub(super) fn reminder_holds(&self) -> bool {
        self.reminder.held && self.card_ok && self.agenda_books.failure.is_none()
    }

    /// A reminder record is waiting or on its way: the idle sleep waits for it.
    pub(super) fn reminder_writing(&self) -> bool {
        !self.reminder.ops.is_empty() || !self.agenda_books.appends.is_empty()
    }

    /// The device goes to sleep: the alert is over (it stays `Alerted`), the alarm is handed over.
    pub(super) fn reminder_sleeping(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.unanswered = matches!(self.screen, Screen::Reminder { .. })
            .then(|| self.reminder.alerts.front().copied())
            .flatten();
        self.reminder.alerts.clear();
        self.reminder.under = None;
        self.reminder.answered = 0;
        self.reminder_arm(now, fx, true);
    }

    /// An alarm wake that is an ordinary one: Home as any wake, and the wake trigger.
    fn reminder_release(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.held = false;
        self.list_ready(now, fx);
        self.reminder_wake_trigger(now, fx);
    }

    fn reminder_wake_trigger(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.tx_wake_pending = true;
        self.tx_wake_ok = true;
        self.tx_wake(now, fx);
    }

    // --- the look at the agenda -----------------------------------------------------------

    /// Runs at the end of every event.
    pub(super) fn reminder_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.drive_active() {
            return;
        }
        self.reminder_watch_clock(now, fx);
        let loaded = matches!(self.agenda, AgendaState::Loaded(_));
        if self.reminder.held && loaded && self.reminder_utc(now).is_none() {
            self.reminder_release(now, fx);
        }
        if self.reminder.check_wanted {
            self.reminder_check(now, fx);
        }
        self.reminder_show(now, fx);
        if self.reminder.sent.is_none() {
            self.reminder_arm(now, fx, false);
        }
        self.reminder_pump(now, fx);
    }

    /// A clock that has just been set gives the alarm and the look a new start, once the next draw
    /// has told the time.
    fn reminder_watch_clock(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let set = self.clock == ClockState::Set;
        let flow = &mut self.reminder;
        if set != flow.clock_set {
            flow.clock_set = set;
            flow.clock_gen = Some(flow.utc_gen);
        }
        if flow.clock_gen.is_some_and(|seen| flow.utc_gen != seen) {
            flow.clock_gen = None;
            flow.check_wanted = true;
            self.reminder_arm(now, fx, false);
        }
    }

    /// Missed reminders are marked, due ones queued for the alert, then the alarm is set for what
    /// comes next. Nothing happens while a record is in flight (a reminder would
    /// be found again) or the agenda or the time is not here: the look stays wanted.
    fn reminder_check(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let (Some(utc), AgendaState::Loaded(agenda)) = (self.reminder_utc(now), &self.agenda)
        else {
            return;
        };
        if self.reminder_writing() || self.reminder_capturing() {
            return;
        }
        let (late, ripe) = if self.ui.reminders.is_off() {
            (Vec::new(), Vec::new())
        } else {
            let (late, ripe) = look(agenda, utc, &self.tz, self.reminder.remind);
            let covered = |d: &Due| self.ui.reminders.covers(d.at);
            (
                late.into_iter().filter(covered).collect::<Vec<_>>(),
                ripe.into_iter().filter(covered).collect::<Vec<_>>(),
            )
        };
        let found: Vec<Due> = ripe
            .into_iter()
            .filter(|d| !self.reminder.alerts.iter().any(|a| same(a, d)))
            .collect();
        self.reminder.check_wanted = false;
        for reminder in &late {
            self.reminder
                .ops
                .push_back(state_op(reminder, ReminderStateRow::Missed));
            #[cfg(feature = "fieldlog")]
            self.field_alarm(now, AlarmEv::Missed, Some(reminder.at));
        }
        for reminder in found {
            self.reminder
                .ops
                .push_back(state_op(&reminder, ReminderStateRow::Alerted));
            #[cfg(feature = "fieldlog")]
            self.field_alarm(now, AlarmEv::Fired, Some(reminder.at));
            self.reminder.alerts.push_back(reminder);
        }
        self.reminder_decide_wake(now, late.is_empty(), fx);
        self.reminder_arm(now, fx, false);
    }

    /// The alarm wake's verdict: an alert shows as the first frame (`reminder_show`); a wake with
    /// nothing due and nothing missed sets the alarm again and sleeps at once, with no frame; the
    /// rest is an ordinary wake.
    fn reminder_decide_wake(&mut self, now: Millis, nothing_missed: bool, fx: &mut Vec<Effect>) {
        if !self.reminder.held || !self.reminder.alerts.is_empty() {
            return;
        }
        if !nothing_missed {
            return self.reminder_release(now, fx);
        }
        self.reminder.held = false;
        self.reminder_arm(now, fx, true);
        self.enter(now, Screen::Standby, fx);
        fx.push(Effect::EnterDeepSleep(SleepReason::Rearm));
    }

    // --- the alert ------------------------------------------------------------------------

    /// A capture runs or is ending: nothing is shown and no card write of ours goes out.
    fn reminder_capturing(&self) -> bool {
        self.rec.is_some() || self.is_recording_screen()
    }

    /// What may not be interrupted by an alert: a capture, a screen in transition, the sleep.
    /// The first frame of an alarm wake may take the boot screen's place.
    fn reminder_blocked(&self) -> bool {
        if self.reminder_capturing() {
            return true;
        }
        match self.screen {
            Screen::Boot => !self.reminder_holds(),
            Screen::TimeSync
            | Screen::PlayStarting
            | Screen::Deleting
            | Screen::Standby
            | Screen::Hello
            | Screen::Unsupported => true,
            _ => false,
        }
    }

    /// Shows the Reminder screen with its tone when reminders wait and nothing blocks it. A new
    /// reminder found while the screen is up joins the ones waiting: no second tone.
    fn reminder_show(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(first) = self.reminder.alerts.front().copied() else {
            return;
        };
        if matches!(self.screen, Screen::Reminder { .. }) || self.reminder_blocked() {
            return;
        }
        let first_frame = self.reminder_holds();
        self.reminder.under = if first_frame {
            self.path.clear();
            None
        } else {
            Some(self.screen.clone())
        };
        self.reminder.held = false;
        self.reminder.answered = 0;
        self.reminder_pause_playback(now, fx);
        fx.push(Effect::Audio(AudioCmd::Tone(ToneKind::Reminder)));
        self.enter(
            now,
            Screen::Reminder {
                event: is_event(&first),
            },
            fx,
        );
        self.render_if_ready(now, fx);
        if first_frame {
            self.reminder_wake_trigger(now, fx);
        }
    }

    /// A playback that runs pauses for the tone and the screen; it stays paused.
    fn reminder_pause_playback(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(play) = self.play.as_mut() else {
            return;
        };
        if play.state == PlayState::Playing {
            fx.push(Effect::Audio(AudioCmd::Pause));
            play.pause(now);
        }
    }

    pub(super) fn reminder_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        let answer = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => Answer::Later,
            (Target::A, GestureKind::Long) => Answer::Dismiss,
            (Target::B, GestureKind::Long) => Answer::Done,
            _ => return,
        };
        self.reminder_answer(now, answer, fx);
    }

    /// Answers the reminder on show with a journal record and goes on to the next one, or back to
    /// where the alert came from.
    pub(super) fn reminder_answer(&mut self, now: Millis, answer: Answer, fx: &mut Vec<Effect>) {
        let Some(shown) = self.reminder.alerts.pop_front() else {
            return;
        };
        let utc = self.reminder_utc(now).unwrap_or(shown.at);
        let op = match (answer, shown.item) {
            (Answer::Later, _) => match snoozed(utc) {
                ReminderState::Snoozed(until) => {
                    state_op(&shown, ReminderStateRow::Snoozed(until.get()))
                }
                _ => state_op(&shown, ReminderStateRow::Dismissed),
            },
            (Answer::Done, ItemRef::Task(id)) => Op::TaskDone {
                id: id.get(),
                done: true,
                done_at: Some(utc.get()),
            },
            (Answer::Dismiss | Answer::Done, _) => state_op(&shown, ReminderStateRow::Dismissed),
        };
        let flow = &mut self.reminder;
        flow.ops.push_back(op);
        flow.answered += 1;
        match flow.alerts.front().copied() {
            Some(next) => {
                self.enter(
                    now,
                    Screen::Reminder {
                        event: is_event(&next),
                    },
                    fx,
                );
                self.render_if_ready(now, fx);
            }
            None => self.reminder_leave(now, fx),
        }
    }

    /// The last reminder was answered: back to the screen the alert covered.
    fn reminder_leave(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.reminder.answered = 0;
        match self.reminder.under.take() {
            Some(screen) => self.goto(now, screen, fx),
            None => self.show_current(now, fx),
        }
    }

    // --- the records ----------------------------------------------------------------------

    /// Sends the next waiting record when none is in flight. A record the agenda refuses (its
    /// reminder is gone) is dropped: nothing changed.
    fn reminder_pump(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.reminder_capturing() {
            return;
        }
        while let Some(op) = self.reminder.ops.front().cloned() {
            let at = self.reminder_utc(now).unwrap_or(UnixSecs::new(0));
            match self.agenda_commit(at, Src::Device, op, fx) {
                Ok(_) => {
                    self.reminder.ops.pop_front();
                    return;
                }
                Err(CommitError::Busy) => return,
                Err(CommitError::NotLoaded | CommitError::Refused(_)) => {
                    self.reminder.ops.pop_front();
                }
            }
        }
    }
}

fn same(a: &Due, b: &Due) -> bool {
    (a.item, a.index) == (b.item, b.index)
}

fn is_event(due: &Due) -> bool {
    matches!(due.item, ItemRef::Event(_))
}

fn state_op(due: &Due, state: ReminderStateRow) -> Op {
    let item = match due.item {
        ItemRef::Task(id) => ItemRow::Task(id.get()),
        ItemRef::Event(id) => ItemRow::Event(id.get()),
    };
    Op::Reminder {
        item,
        index: u16::try_from(due.index).unwrap_or(u16::MAX),
        state,
    }
}
