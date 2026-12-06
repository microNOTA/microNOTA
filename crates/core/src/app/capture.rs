// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The recording flow (`RecStarting`, `Recording`, `Stopping`).
//!
//! A long A starts a capture on Home (the only screen that labels `REC`); while it runs
//! A long stops and keeps it, and A short, B and the chords are ignored (the screen labels
//! only A long). The recording screens are overlays: the path is not touched, so the place the capture
//! was started from is still on top when it ends. A kept capture, whoever ended it,
//! returns to Home with the new memo selected (no Processing screen).
//!
//! The level band: the executor reads the audio side's peak at every recording tick and hands it
//! over as `Event::Meter`, just before the tick; the tick turns it into one bar of the band, with
//! and asks for one frame.

use super::{
    App, AudioCmd, AudioEvent, CaptureRefusal, Effect, Screen, StoreCmd, StoreEvent, Timer,
};
use crate::agenda::model::QuestionId;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::list::Select;
use crate::params::{ToneKind, P_MAX_REC, P_REC_TICK};
use crate::recording::{CaptureEnd, RecordingId};
use crate::time::{Millis, UnixSecs};
use crate::view::{bar_height, Band, RecordingView, ToastKind};

/// The capture the screens are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rec {
    pub id: RecordingId,
    pub started_at: Option<UnixSecs>,
    /// When the samples started to be kept (`CaptureStarted`).
    pub began: Option<Millis>,
    pub elapsed_secs: u64,
    /// One bar per tick.
    pub band: Band,
    /// The loudest sample since the last tick (`Event::Meter`).
    pub peak: u16,
    /// The capture is the answer to this question: it is tied when it ends.
    pub answer: Option<QuestionId>,
}

impl Rec {
    pub(super) fn new(id: RecordingId, started_at: Option<UnixSecs>) -> Rec {
        Rec {
            id,
            started_at,
            began: None,
            elapsed_secs: 0,
            band: Band::EMPTY,
            peak: 0,
            answer: None,
        }
    }
}

impl App {
    /// A long A on Home: start a capture if there is a card and the battery
    /// allows it; the store checks the free space. A refusal is a toast
    /// on the screen the press was made on.
    pub(super) fn start_capture(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.begin_capture(now, fx);
    }

    /// As [`App::start_capture`]; `false` when a toast refused it (an answer recording starts from a
    /// question the same way).
    pub(super) fn begin_capture(&mut self, now: Millis, fx: &mut Vec<Effect>) -> bool {
        if !self.card_ok {
            self.show_toast(now, ToastKind::NoCard, fx);
            return false;
        }
        if self.battery.below_cutoff() {
            self.show_toast(now, ToastKind::BatteryLow, fx);
            return false;
        }
        self.stop_playback_audio(fx);
        fx.push(Effect::Store(StoreCmd::BeginCapture));
        self.enter(now, Screen::RecStarting, fx);
        true
    }

    /// The boot of a wake with A held: the capture begins at once and the recording
    /// screen is the first frame; the list is loaded when the capture is over. The battery is
    /// not measured yet: a cell below the cut-off is found by the first tick.
    pub(super) fn start_capture_from_wake(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.list_stale = true;
        fx.push(Effect::Store(StoreCmd::BeginCapture));
        self.enter(now, Screen::RecStarting, fx);
    }

    /// The presses on the recording screen: A long stops and keeps the capture; every other press does nothing.
    pub(super) fn recording_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        fx: &mut Vec<Effect>,
    ) {
        if (gesture.target, gesture.kind) == (Target::A, GestureKind::Long) {
            self.stop_capture(now, CaptureEnd::User, fx);
        }
    }

    fn stop_capture(&mut self, now: Millis, reason: CaptureEnd, fx: &mut Vec<Effect>) {
        fx.push(Effect::Audio(AudioCmd::StopCapture(reason)));
        self.enter(now, Screen::Stopping, fx);
    }

    /// Every battery measurement while recording checks the cut-off: the executor
    /// measures at each draw, so the check runs at each `P_REC_TICK`.
    pub(super) fn check_cutoff(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen == Screen::Recording && self.battery.below_cutoff() {
            self.stop_capture(now, CaptureEnd::LowBattery, fx);
        }
    }

    /// The executor reads the audio side's peak before it delivers the tick that is due now: true while the recording tick is due.
    pub fn meter_due(&self, now: Millis) -> bool {
        self.screen == Screen::Recording
            && self.timers.get(Timer::RecTick).is_some_and(|at| at <= now)
    }

    /// The loudest sample since the last tick.
    pub(super) fn on_meter(&mut self, peak: u16) {
        if let Some(rec) = self.rec.as_mut() {
            rec.peak = rec.peak.max(peak);
        }
    }

    /// One tick: the elapsed time moves on, the bar of the window that ended joins the band, one
    /// frame follows (timer and band change together).
    pub(super) fn rec_tick(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(rec) = self.rec.as_mut() else {
            return;
        };
        let began = rec.began.unwrap_or(now);
        let elapsed = now.saturating_since(began);
        rec.elapsed_secs = (elapsed.get() / 1000).min(P_MAX_REC.get() / 1000);
        rec.band.push(bar_height(std::mem::take(&mut rec.peak)));
        let ticks = elapsed.get() / P_REC_TICK.get() + 1;
        self.timers.set(
            Timer::RecTick,
            began.saturating_add(Millis::new(ticks * P_REC_TICK.get())),
        );
        fx.push(Effect::Render);
    }

    pub(super) fn recording_view(&self) -> Option<RecordingView> {
        self.rec.map(|rec| RecordingView {
            id: rec.id,
            elapsed_secs: rec.elapsed_secs,
            band: rec.band,
            glyph: Default::default(),
        })
    }

    /// Answers of the store that belong to a capture.
    pub(super) fn on_capture_store(
        &mut self,
        now: Millis,
        event: &StoreEvent,
        fx: &mut Vec<Effect>,
    ) {
        if self.screen != Screen::RecStarting {
            return;
        }
        match *event {
            StoreEvent::CaptureReady { id, started_at, .. } => {
                let mut rec = Rec::new(id, started_at);
                rec.answer = self.answer_flow.starting.take();
                self.rec = Some(rec);
                fx.push(Effect::Audio(AudioCmd::StartCapture { id }));
                fx.push(Effect::Render);
            }
            StoreEvent::CaptureRefused(why) => {
                self.answer_flow.starting = None;
                let kind = match why {
                    CaptureRefusal::NoCard => {
                        self.card_ok = false;
                        ToastKind::NoCard
                    }
                    CaptureRefusal::Full => ToastKind::CardFull { kept: false },
                    CaptureRefusal::Io => ToastKind::SaveFailed,
                };
                self.leave_recording(now, fx);
                self.show_toast(now, kind, fx);
            }
            _ => {}
        }
    }

    pub(super) fn on_capture_audio(
        &mut self,
        now: Millis,
        event: AudioEvent,
        fx: &mut Vec<Effect>,
    ) {
        match event {
            AudioEvent::CaptureStarted if self.screen == Screen::RecStarting => {
                if let Some(rec) = self.rec.as_mut() {
                    rec.began = Some(now);
                }
                self.enter(now, Screen::Recording, fx);
            }
            AudioEvent::CaptureFinished {
                id,
                end,
                kept,
                samples,
            } if matches!(
                self.screen,
                Screen::RecStarting | Screen::Recording | Screen::Stopping
            ) =>
            {
                self.capture_finished(now, (id, samples), end, kept, fx);
            }
            _ => {}
        }
    }

    /// The capture ended for any reason and the file is closed: back to Home with the new memo
    /// selected in the reloaded list (there is no Processing screen, the glyph and
    /// the toasts carry what follows), or the toast the reason calls for. A kept
    /// recording is always confirmed with the saved tone, whatever ended the capture.
    fn capture_finished(
        &mut self,
        now: Millis,
        (id, samples): (RecordingId, u64),
        end: CaptureEnd,
        kept: bool,
        fx: &mut Vec<Effect>,
    ) {
        let select = if kept { Select::Id(id) } else { Select::Keep };
        let queued = kept && self.tx_recording_kept(now, id, fx);
        let answer = self
            .answer_flow
            .starting
            .take()
            .or(self.rec.and_then(|r| r.answer));
        if kept {
            self.outlet_kept(now, id, samples, answer.is_some(), fx);
        }
        match (end, kept) {
            // an answer is not a memo: back to the question, the list unchanged
            (CaptureEnd::User, true) if answer.is_some() => {
                self.rec = None;
                self.load_list(now, Select::Keep, fx);
                self.leave_recording(now, fx);
            }
            (CaptureEnd::User | CaptureEnd::IoError | CaptureEnd::Overrun, true) => {
                self.rec = None;
                self.load_list(now, select, fx);
                self.leave_recording(now, fx);
            }
            (CaptureEnd::User, false) => {
                self.rec = None;
                self.leave_recording(now, fx);
                self.show_toast(now, ToastKind::TooShort, fx);
            }
            (CaptureEnd::LowSpace, _) => {
                self.rec = None;
                if kept {
                    self.load_list(now, select, fx);
                }
                self.leave_recording(now, fx);
                self.show_toast(now, ToastKind::CardFull { kept }, fx);
            }
            (CaptureEnd::MaxLength, _) => {
                self.rec = None;
                if kept {
                    self.load_list(now, select, fx);
                }
                self.leave_recording(now, fx);
                self.show_toast(now, ToastKind::RecordingLimit, fx);
            }
            (CaptureEnd::LowBattery, _) => {
                self.rec = None;
                self.load_list(now, select, fx);
                self.leave_recording(now, fx);
                self.show_toast_then_sleep(now, ToastKind::BatteryLow, fx);
            }
            (CaptureEnd::IoError | CaptureEnd::Overrun, false) => {
                self.rec = None;
                self.leave_recording(now, fx);
                self.show_toast(now, ToastKind::SaveFailed, fx);
            }
        }
        if let (Some(question), true) = (answer, kept) {
            self.answer_kept(id, question);
        }
        if queued {
            self.tx_recording_pending = true;
        }
        if kept {
            fx.push(Effect::Audio(AudioCmd::Tone(ToneKind::Saved)));
        }
    }

    /// Back to Home, where every recording is started. A device that woke into the
    /// recording has no list yet.
    fn leave_recording(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if std::mem::take(&mut self.list_stale) && !self.pending_list {
            self.load_list(now, Select::First, fx);
        }
        self.show_current(now, fx);
    }
}
