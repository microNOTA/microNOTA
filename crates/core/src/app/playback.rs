// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo detail and its playback.
//!
//! B long on the Memos screen asks the store to open the recording (`PlayStarting`)
//! and the detail shows it stopped with the cursor on the playback strip; B long there plays,
//! pauses and resumes; the cursor walks on to the summary items and the `DELETE` row. The
//! application does not touch the audio: it asks the audio thread to play and shows what the
//! audio reports. The elapsed time is counted here from the moment the playback started (and
//! while it is paused it stands still); the audio thread keeps the exact position.

use super::{App, AudioCmd, AudioEvent, Effect, Screen, StoreCmd, StoreEvent, Timer};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::{DetailItem, Label, Place};
use crate::params::P_PLAY_STEP_MIN;
use crate::recording::RecordingId;
use crate::time::Millis;
use crate::transcribe::session::Glyph;
use crate::view::{play_segments, Bench, MemoDetailView, PlayState, Stop, Subject, ToastKind};

/// The playback the memo detail is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Play {
    pub id: RecordingId,
    /// The length of the recording in whole seconds.
    pub total_secs: u64,
    /// The elapsed time the screen shows.
    pub elapsed_secs: u64,
    /// The elapsed time of the stretches that are over.
    done: Millis,
    /// When the current stretch began; `None` while the playback is not running.
    since: Option<Millis>,
    pub state: PlayState,
    /// `StartPlayback` was sent and the audio has not answered yet: presses wait.
    pub starting: bool,
    /// `StartPlayback` was sent: the stream took the store's reader, so the next play asks the
    /// store for a new one.
    reader_taken: bool,
    /// The replay's `OpenPlayback` is on its way: presses wait for the store's answer.
    opening: bool,
}

impl Play {
    pub(super) fn new(id: RecordingId, total_secs: u64) -> Play {
        Play {
            id,
            total_secs,
            elapsed_secs: 0,
            done: Millis::ZERO,
            since: None,
            state: PlayState::Stopped,
            starting: false,
            reader_taken: false,
            opening: false,
        }
    }

    /// The audio started from the store's answer of `OpenPlayback` (an answer's `PLAY`).
    pub(super) fn start_from_new_reader(&mut self) {
        self.reader_taken = true;
        self.starting = true;
        // a bar that stayed full after the end starts again from empty
        self.elapsed_secs = 0;
    }

    /// The elapsed time now, in whole seconds.
    fn elapsed(&self, now: Millis) -> u64 {
        let live = self.since.map_or(Millis::ZERO, |s| now.saturating_since(s));
        self.done.saturating_add(live).get() / 1000
    }

    /// The playback is paused: the elapsed time stands still.
    pub(super) fn pause(&mut self, now: Millis) {
        self.elapsed_secs = self.elapsed(now);
        if let Some(since) = self.since.take() {
            self.done = self.done.saturating_add(now.saturating_since(since));
        }
        self.state = PlayState::Paused;
    }

    /// The playback goes on: the elapsed time runs again.
    fn resume(&mut self, now: Millis) {
        self.since = Some(now);
        self.state = PlayState::Playing;
    }

    /// Nothing plays any more (the end of the file, a stop, a failure): the next play starts at
    /// the beginning.
    fn reset(&mut self) {
        self.elapsed_secs = 0;
        self.done = Millis::ZERO;
        self.since = None;
        self.state = PlayState::Stopped;
        self.starting = false;
    }

    /// The audio side holds this playback (it plays, it is paused, or it is starting): it must be
    /// stopped before the card is touched or the device sleeps.
    pub(super) fn audio_open(&self) -> bool {
        self.starting || self.state != PlayState::Stopped
    }
}

impl App {
    /// B long on the Memos screen (or the Processing placeholder): the store opens the selected
    /// recording and answers with `PlaybackReady` or `PlaybackFailed`.
    pub(super) fn open_memo(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some(id) = self.list.selected_id() else {
            return;
        };
        self.open_memo_id(now, id, fx);
    }

    /// As [`App::open_memo`] for the recording `id`, which the list need not select (an event's
    /// source memo).
    pub(super) fn open_memo_id(&mut self, now: Millis, id: RecordingId, fx: &mut Vec<Effect>) {
        // The store answers in order: the preview of a transcript is in before the detail's
        // first frame, so the frame never shows a state word that the text replaces.
        self.tx_preview_wanted(id, fx);
        fx.push(Effect::Store(StoreCmd::OpenPlayback(id)));
        self.enter(now, Screen::PlayStarting, fx);
    }

    /// The presses on the memo detail: A short and B short walk the items (the
    /// playback strip, the summary bullets, `DELETE`), B long acts on the item under the cursor
    /// (A long goes back, stopping the playback).
    pub(super) fn detail_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if self.memo.view.is_card() {
            return self.card_gesture(gesture, fx);
        }
        if self.bench_memo().is_some() {
            return self.bench_gesture(now, gesture, fx);
        }
        let items = DetailItem::count_of(self.detail_retry());
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => self.step_cursor_back(items, fx),
            (Target::B, GestureKind::Short) => self.step_cursor(items, fx),
            (Target::B, GestureKind::Long) => match self.detail_item() {
                DetailItem::Play => self.toggle_playback(now, fx),
                DetailItem::Summary => self.show_toast(now, ToastKind::NotYet, fx),
                DetailItem::Retry => self.detail_retry_gesture(now, fx),
                DetailItem::Delete => self.open_delete_dialog(now, fx),
            },
            _ => {}
        }
    }

    /// The item of the memo detail under the cursor; `Play` when the detail is not on show.
    pub(super) fn detail_item(&self) -> DetailItem {
        if self.screen != Screen::MemoDetail {
            return DetailItem::Play;
        }
        if let Some((_, at)) = self.bench_at(self.path.current().cursor) {
            return match at {
                Bench::Main(Stop::Play) => DetailItem::Play,
                Bench::Main(Stop::Delete) => DetailItem::Delete,
                Bench::Main(Stop::Pill(_)) | Bench::List(..) => DetailItem::Summary,
            };
        }
        DetailItem::of(self.path.current().cursor, self.detail_retry())
    }

    /// Plays from the start, pauses, or resumes at the place the playback had.
    pub(super) fn toggle_playback(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let volume = self.volume;
        let Some(play) = self.play.as_mut() else {
            return;
        };
        match play.state {
            PlayState::Stopped if play.opening => {}
            // the stream took the reader of the last play: the store opens the file again and
            // `replay_opened` starts on its answer
            PlayState::Stopped if play.reader_taken => {
                play.opening = true;
                fx.push(Effect::Store(StoreCmd::OpenPlayback(play.id)));
            }
            PlayState::Stopped => {
                play.start_from_new_reader();
                fx.push(Effect::Audio(AudioCmd::StartPlayback {
                    id: play.id,
                    volume,
                }));
            }
            PlayState::Playing => {
                fx.push(Effect::Audio(AudioCmd::Pause));
                play.pause(now);
                self.timers.remove(Timer::PlayTick);
                self.rearm_idle(now);
                fx.push(Effect::Render);
            }
            PlayState::Paused => {
                fx.push(Effect::Audio(AudioCmd::Resume));
                play.resume(now);
                self.timers
                    .set(Timer::PlayTick, now.saturating_add(P_PLAY_STEP_MIN));
                self.rearm_idle(now);
                fx.push(Effect::Render);
            }
        }
    }

    /// Closes the audio side of the playback if it holds one: the next play starts at the
    /// beginning. The detail stays.
    pub(super) fn stop_playback_audio(&mut self, fx: &mut Vec<Effect>) {
        if let Some(play) = self.play.as_mut() {
            if play.audio_open() {
                fx.push(Effect::Audio(AudioCmd::Stop));
            }
            play.reset();
        }
        self.timers.remove(Timer::PlayTick);
    }

    /// Leaves the playback altogether (BACK, HOME, a section jump, the sleep): the audio is
    /// closed and the detail forgotten.
    pub(super) fn leave_playback(&mut self, fx: &mut Vec<Effect>) {
        self.stop_playback_audio(fx);
        self.play = None;
    }

    /// The progress step of the detail (`P_PLAY_STEP_MIN`): the elapsed time
    /// is counted every step, the strip is drawn only when a segment of the bar changed. It never
    /// touches the idle timer and runs only while a playback does.
    pub(super) fn play_tick(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.play_state() != PlayState::Playing {
            return;
        }
        self.timers
            .set(Timer::PlayTick, now.saturating_add(P_PLAY_STEP_MIN));
        let Some(play) = self.play.as_mut() else {
            return;
        };
        let before = play_segments(play.elapsed_secs, play.total_secs);
        play.elapsed_secs = play.elapsed(now);
        if play_segments(play.elapsed_secs, play.total_secs) != before {
            fx.push(Effect::Render);
        }
    }

    /// Answers of the store about opening a recording.
    pub(super) fn on_playback_store(
        &mut self,
        now: Millis,
        event: &StoreEvent,
        fx: &mut Vec<Effect>,
    ) {
        if self.replay_opened(now, event, fx) || self.screen != Screen::PlayStarting {
            return;
        }
        match *event {
            StoreEvent::PlaybackReady { id, duration_secs }
                if self.answer_playback_ready(now, id, duration_secs, fx) => {}
            StoreEvent::PlaybackReady { id, duration_secs } => {
                self.play = Some(Play::new(id, duration_secs));
                self.path.push(Place::new(Screen::MemoDetail));
                self.tx_detail_opened(id, fx);
                self.goto(now, Screen::MemoDetail, fx);
            }
            StoreEvent::PlaybackFailed => {
                self.answer_playback_failed();
                self.play = None;
                self.show_current(now, fx);
                self.show_toast(now, ToastKind::CannotPlay, fx);
            }
            _ => {}
        }
    }

    /// The answer of the store to a replay's `OpenPlayback`: the audio starts on a new
    /// reader, or the memo cannot be played. `false` when no replay is opening.
    fn replay_opened(&mut self, now: Millis, event: &StoreEvent, fx: &mut Vec<Effect>) -> bool {
        let volume = self.volume;
        let Some(play) = self.play.as_mut().filter(|play| play.opening) else {
            return false;
        };
        match *event {
            StoreEvent::PlaybackReady { id, .. } if id == play.id => {
                play.opening = false;
                play.start_from_new_reader();
                fx.push(Effect::Audio(AudioCmd::StartPlayback { id, volume }));
                true
            }
            StoreEvent::PlaybackFailed => {
                play.opening = false;
                self.show_toast(now, ToastKind::CannotPlay, fx);
                true
            }
            _ => false,
        }
    }

    /// Answers of the audio about a playback.
    pub(super) fn on_playback_audio(
        &mut self,
        now: Millis,
        event: &AudioEvent,
        fx: &mut Vec<Effect>,
    ) {
        match *event {
            AudioEvent::PlaybackStarted if self.play.as_ref().is_some_and(|p| p.starting) => {
                if let Some(play) = self.play.as_mut() {
                    play.starting = false;
                    play.resume(now);
                }
                self.arm_screen_timers(now);
                self.render_if_ready(now, fx);
            }
            AudioEvent::PlaybackEnded if self.play_state() != PlayState::Stopped => {
                self.playback_over(now, true, fx);
            }
            AudioEvent::PlaybackFailed if self.play.as_ref().is_some_and(|p| p.audio_open()) => {
                self.playback_over(now, false, fx);
                self.show_toast(now, ToastKind::CannotPlay, fx);
            }
            AudioEvent::Stopped if self.screen == Screen::Deleting => {
                // The audio is closed: the file may be deleted now.
                self.delete_after_stop(fx);
            }
            _ => {}
        }
    }

    /// The file ended or failed: the detail stays, stopped, and plays from the start again. After the
    /// end the strip stays full and its time at the length until the next play (`ended`); after a failure it is back at the start.
    fn playback_over(&mut self, now: Millis, ended: bool, fx: &mut Vec<Effect>) {
        if let Some(play) = self.play.as_mut() {
            play.reset();
            if ended {
                play.elapsed_secs = play.total_secs;
            }
        }
        self.timers.remove(Timer::PlayTick);
        if matches!(self.screen, Screen::MemoDetail | Screen::Question(_)) {
            self.rearm_idle(now);
        }
        self.render_if_ready(now, fx);
    }

    /// What the memo detail shows.
    pub(super) fn detail_view(&self, play: &Play) -> MemoDetailView {
        let meta = self.list.meta(play.id).copied();
        let subject = Subject {
            id: play.id,
            recorded_at: meta.and_then(|m| m.recorded_at()),
            tz: self.tz,
        };
        let items = DetailItem::count_of(self.detail_retry());
        let cursor = self.path_cursor_of(Screen::MemoDetail) % items;
        MemoDetailView {
            title: self
                .memo_title_of(play.id)
                .unwrap_or_else(|| subject.title()),
            subject,
            length_secs: play.total_secs,
            play: play.state,
            elapsed_secs: play.elapsed_secs,
            cursor,
            battery: self.shown_battery(),
            web: self.web.icon(),
            rail: self.rail,
            glyph: Glyph::ABSENT,
            preview: self.tx_preview_of(play.id),
            chord: Some(Label::Text),
        }
    }

    /// The cursor stored with the place of `screen` on the path (0 when it is not on it).
    pub(super) fn path_cursor_of(&self, screen: Screen) -> usize {
        self.path
            .places()
            .iter()
            .rev()
            .find(|place| place.screen == screen)
            .map_or(0, |place| place.cursor)
    }
}
