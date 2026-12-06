// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field log's collector.
//!
//! A [`FieldLog`] sits inside the telemetry [`Session`](crate::telemetry::Session) of a `fieldlog`
//! build. The firmware executor feeds it what it already handles (every event, every effect, each
//! drawn view, the sleep request) and, at the end of the session, the [`Probes`] that the other
//! threads kept. It adds nothing to the device's work: no timer, no poll, no peripheral. What it
//! knows ends up as the appended fields of the session line (`tail`) and as the event lines of the
//! session (`events`), written once by the `store` thread.
//!
//! Numbers and enumerated names only: no text of the user reaches this module. A
//! `Debug` of the collector prints counts.
//!
//! The collector also has `view_name`. With the feature `fieldlog` it also writes
//! the lines of field log v4 (`v4`, `fl=4`) and v5 (`v5`, `fl=5`).

mod events;
mod names;
mod probe;
mod stats;
mod steps;
pub mod tail;

pub mod crumbs;

#[cfg(feature = "fieldlog-content")]
pub mod content;
#[cfg(feature = "fieldlog")]
pub mod v4;
#[cfg(feature = "fieldlog")]
pub mod v5;

#[cfg(feature = "fieldlog")]
pub use events::FieldBlock;
pub use events::{keep_record, Drops, EventBuf, LINES_MAX, TEXT_MAX};
pub use names::{dialog_name, effect_tag, event_tag, reminder_outcome, toast_name, view_name, Tag};
pub use probe::{
    AgendaProbe, AudioProbe, CardProbe, FrameStat, MemoryProbe, Probes, Record, Thread, Warn,
};
pub use stats::{Samples, Stat};
pub use steps::{
    live_words, wake_line, FirstFrame, HeapAt, HeapReading, HeapStep, HeapSteps, Live, Stage,
    HEAP_LOW_MAX, HEAP_STEPS_MAX,
};
#[cfg(feature = "fieldlog")]
pub use v4::{HotspotWhy, Hw, Join, Peak, Pm, PmLocks, Timeline};
#[cfg(feature = "fieldlog")]
pub use v5::{
    skip_word, standby_keys, AlarmEv, Note, PollReading, QueueEv, QueueLog, StandbyFacts, Step,
    JOIN_FAILED,
};

use core::fmt;

use crate::agenda::journal::Record as Journal;
use crate::app::{
    AgendaStore, AudioCmd, AudioEvent, DisplayEvent, Effect, Event, StoreCmd, StoreEvent,
};
use crate::gesture::{Button, Level};
use crate::params::P_TX_AWAKE_MAX;
use crate::ports::WakeReason;
use crate::sleep::SleepReason;
use crate::time::{Millis, UnixSecs};
#[cfg(feature = "fieldlog")]
use crate::view::ToastKind;
use crate::view::ViewModel;
use crate::web::NetCmd;

/// The version of the session line's appended fields (`fl=3`, the last field; rev 2.19 added the
/// `vf_<view>` keys and `hp_n`, `hp_drop`); the `fieldlog` feature writes `fl=5` (v4 and v5).
pub const VERSION: u8 = if cfg!(feature = "fieldlog") { 5 } else { 3 };

/// The heap level under which the log writes a `thr` line (the 40 KiB margin).
pub const HEAP_FLOOR: u32 = 40_960;
/// A stack with less than this free gets a `thr` line.
pub const STACK_FLOOR: u32 = 512;
/// The most distinct screens, toasts and dialogs the counts hold (the rest is `other`).
const NAMES_MAX: usize = 24;
/// How long a press may take to draw something.
const GRACE: Millis = Millis::new(100);
/// An alarm wake this far from the alarm that was armed is unexpected.
const ALARM_SLACK_S: i64 = 120;

/// What the platform knows when the session starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartInfo {
    /// The chip's reset reason of this start (`sysinfo::reset_reason_name` words, see
    /// [`reset_word`]).
    pub rst: &'static str,
    /// Restarts after a refused sleep since the previous session line.
    pub restarts: u32,
    /// The alarm the previous sleep left in the clock chip.
    pub alarm_plan: Option<UnixSecs>,
    /// The time at this start, when the clock was set.
    pub utc: Option<UnixSecs>,
    pub heap_free: Option<u32>,
    /// The `CRASH|` and `CRUMBS|` lines of the start that ended badly (`crumbs::crash_lines`).
    pub crash: Vec<String>,
}

/// A reset reason of the chip as one word of the log. The `code` is an `esp_reset_reason_t`.
pub const fn reset_word(code: u32) -> &'static str {
    match code {
        1 => "power_on",
        2 => "ext",
        3 => "sw",
        4 => "panic",
        5 => "int_wdt",
        6 => "task_wdt",
        7 => "wdt",
        8 => "deep_sleep",
        9 => "brownout",
        _ => "unknown",
    }
}

/// Whether a reset reason is a crash (the breadcrumbs and the dump are worth reporting).
pub const fn is_crash(rst: &str) -> bool {
    matches!(
        rst.as_bytes(),
        b"panic" | b"int_wdt" | b"task_wdt" | b"wdt" | b"brownout"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    ReleaseA = 0,
    ReleaseB = 1,
    Hold = 2,
}

pub struct FieldLog {
    boot: u32,
    wake: WakeReason,
    start: StartInfo,
    /// The chip uptime at the executor's clock zero, so that `up` of a line is the log clock.
    base: u64,
    sleep: Option<(Millis, SleepReason)>,
    alarm_next: Option<Option<UnixSecs>>,
    refused: u32,
    vmin: Option<u16>,
    mv: Option<u16>,
    pct: Option<u8>,
    point: Option<&'static str>,
    /// The session's one `what=rest` battery line is written.
    rest_logged: bool,
    down: [bool; 2],
    input_at: Option<Millis>,
    pending: Option<(Millis, Class)>,
    rendered: bool,
    gestures: [Samples; 3],
    rec_from: Option<Millis>,
    rec_latency: Samples,
    agenda_asked: Option<Millis>,
    agenda_ms: Option<u32>,
    rec_n: u32,
    play_n: u32,
    del_n: u32,
    card_out: u32,
    card_in: u32,
    web_n: u32,
    screen: String,
    screens: Vec<(String, u32)>,
    toast: Option<&'static str>,
    toasts: Vec<(&'static str, u32)>,
    dialog: Option<&'static str>,
    dialogs: Vec<(&'static str, u32)>,
    alert: Option<Millis>,
    alert_press: Option<u32>,
    alerts: u32,
    outcomes: [u32; 3],
    events: EventBuf,
    /// Blocks of lines handed on before the session's end (`flush=`).
    #[cfg(feature = "fieldlog")]
    flushes: u32,
    #[cfg(feature = "fieldlog")]
    v4: v4::State,
    #[cfg(feature = "fieldlog")]
    v5: v5::State,
    /// The console mirror: `Some` once the firmware asked for it, then every
    /// line made since the last [`FieldLog::take_mirror`], newline-ended.
    #[cfg(feature = "fieldlog")]
    mirror: Option<String>,
}

impl fmt::Debug for FieldLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldLog")
            .field("boot", &self.boot)
            .field("event_lines", &self.events.lines())
            .finish_non_exhaustive()
    }
}

impl FieldLog {
    pub fn new(boot: u32, wake: WakeReason, start: StartInfo) -> FieldLog {
        FieldLog {
            boot,
            wake,
            start,
            base: 0,
            sleep: None,
            alarm_next: None,
            refused: 0,
            vmin: None,
            mv: None,
            pct: None,
            point: None,
            rest_logged: false,
            down: [false; 2],
            input_at: None,
            pending: None,
            rendered: false,
            gestures: [Samples::new(), Samples::new(), Samples::new()],
            rec_from: None,
            rec_latency: Samples::new(),
            agenda_asked: None,
            agenda_ms: None,
            rec_n: 0,
            play_n: 0,
            del_n: 0,
            card_out: 0,
            card_in: 0,
            web_n: 0,
            screen: String::new(),
            screens: Vec::new(),
            toast: None,
            toasts: Vec::new(),
            dialog: None,
            dialogs: Vec::new(),
            alert: None,
            alert_press: None,
            alerts: 0,
            outcomes: [0; 3],
            events: EventBuf::new(),
            #[cfg(feature = "fieldlog")]
            flushes: 0,
            #[cfg(feature = "fieldlog")]
            v4: v4::State::default(),
            #[cfg(feature = "fieldlog")]
            v5: v5::State::default(),
            #[cfg(feature = "fieldlog")]
            mirror: None,
        }
    }

    /// Starts or stops collecting the lines for the console (the sim never asks: no cost there).
    #[cfg(feature = "fieldlog")]
    pub fn set_mirror(&mut self, on: bool) {
        self.mirror = on.then(String::new);
    }

    /// The lines made since the last call, one per line, even those the session's buffer had no
    /// room for; empty when the mirror is off. The RAM copy stays the record.
    #[cfg(feature = "fieldlog")]
    pub fn take_mirror(&mut self) -> String {
        self.mirror.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// The chip uptime (the log clock, which started before the executor's) at the executor's
    /// clock zero; set once at the start.
    pub fn set_base(&mut self, base_ms: u64) {
        self.base = base_ms;
    }

    fn up(&self, now: Millis) -> u64 {
        self.base.saturating_add(now.get())
    }

    /// An event line of the session; `up` is the uptime in milliseconds.
    fn line(&mut self, up: u64, kind: &str, fields: &str) {
        let line = format!(
            "E,boot={},up={up},k={kind}{}{fields}",
            self.boot,
            if fields.is_empty() { "" } else { "," }
        );
        #[cfg(feature = "fieldlog")]
        if let Some(mirror) = self.mirror.as_mut() {
            mirror.push_str(&line);
            mirror.push('\n');
        }
        self.events.push(kind, &line);
    }

    /// One `k=crash` line for a crash record saved at this start: the record's own
    /// fields, which hold no memory and no message (`crash::Record::fields`).
    pub fn crashed(&mut self, now: Millis, record: &crate::crash::Record) {
        let up = self.up(now);
        self.line(up, "crash", &record.fields());
    }

    /// The lines made since the last call, when enough wait to hand them on (`K_FLD_FLUSH` lines
    /// or a buffer three quarters full): the executor sends them to the `store` thread as
    /// `StoreCmd::FieldAppend` after every step while the device is awake, so a long session
    /// (a web hour of polls) loses nothing. The block is lines only; the session's own
    /// block follows at its end.
    #[cfg(feature = "fieldlog")]
    pub fn take_flush(&mut self) -> Option<FieldBlock> {
        if !self.events.flush_due() {
            return None;
        }
        self.flushes = self.flushes.saturating_add(1);
        Some(FieldBlock::new(self.events.take_text()))
    }

    /// A press that has drawn nothing [`GRACE`] after its event is forgotten, or its time would run
    /// to the next picture of something else. (The classifier decides a gesture at the next tick,
    /// some 15 ms after the edge, so the picture does not come in the step of the edge.)
    fn expire(&mut self, now: Millis) {
        if let Some((since, _)) = self.pending {
            if !self.rendered && now.saturating_since(since) > GRACE {
                self.pending = None;
            }
        }
    }

    fn begin(&mut self, now: Millis, class: Class) {
        self.input_at = Some(now);
        if self.pending.is_none() {
            self.pending = Some((now, class));
            self.rendered = false;
        }
    }

    pub fn event(&mut self, now: Millis, event: &Event) {
        let up = self.up(now);
        #[cfg(feature = "fieldlog")]
        {
            self.v4_event(event);
            self.v5_event(now, event);
        }
        self.expire(now);
        match event {
            Event::Level(button, level) => {
                let i = usize::from(*button == Button::B);
                self.down[i] = *level == Level::Pressed;
                self.input_at = Some(now);
                if *level == Level::Released {
                    self.begin(
                        now,
                        if i == 0 {
                            Class::ReleaseA
                        } else {
                            Class::ReleaseB
                        },
                    );
                } else if let (Some(shown), None) = (self.alert, self.alert_press) {
                    self.alert_press = Some(millis_u32(now.saturating_since(shown).get()));
                }
            }
            Event::Tick if self.down.iter().any(|d| *d) => self.begin(now, Class::Hold),
            Event::Display(DisplayEvent::Done) => {
                if let Some((since, class)) = self.pending.take() {
                    let ms = now.saturating_since(since).get();
                    self.gestures[class as usize].add(millis_u32(ms));
                }
            }
            Event::Audio(AudioEvent::CaptureStarted) => {
                if let Some(from) = self.rec_from.take() {
                    self.rec_latency
                        .add(millis_u32(now.saturating_since(from).get()));
                }
            }
            Event::Audio(AudioEvent::CaptureFinished { kept, .. }) => {
                self.rec_n = self.rec_n.saturating_add(u32::from(*kept));
                self.point = Some("rec");
            }
            Event::Audio(AudioEvent::PlaybackStarted) => {
                self.play_n = self.play_n.saturating_add(1)
            }
            Event::Store(StoreEvent::Deleted(_)) => self.del_n = self.del_n.saturating_add(1),
            Event::Store(StoreEvent::CardLost) => {
                self.card_out = self.card_out.saturating_add(1);
                self.line(up, "card", "what=out");
            }
            Event::Store(StoreEvent::CardAppeared) => {
                self.card_in = self.card_in.saturating_add(1);
                self.line(up, "card", "what=in");
            }
            Event::Store(StoreEvent::AgendaLoaded { .. }) => {
                if let Some(asked) = self.agenda_asked.take() {
                    self.agenda_ms = Some(millis_u32(now.saturating_since(asked).get()));
                }
            }
            Event::Net(crate::web::NetEvent::Stopped) => self.point = Some("radio"),
            Event::SleepRefused => {
                self.refused = self.refused.saturating_add(1);
                self.line(up, "refuse", &format!("n={}", self.refused));
            }
            _ => {}
        }
    }

    pub fn effect(&mut self, now: Millis, effect: &Effect) {
        #[cfg(feature = "fieldlog")]
        self.v5_effect(now, effect);
        match effect {
            Effect::Render => self.rendered = true,
            Effect::Audio(AudioCmd::StartCapture { .. }) => {
                self.rec_from = self.pending.map(|p| p.0).or(self.input_at);
            }
            Effect::Store(StoreCmd::Agenda(AgendaStore::Load)) => self.agenda_asked = Some(now),
            Effect::Store(StoreCmd::Agenda(AgendaStore::Append(record))) => {
                self.reminder_record(self.up(now), record);
            }
            Effect::Net(
                NetCmd::StartHome { .. } | NetCmd::StartHotspot { .. } | NetCmd::OpenWeb,
            ) => {
                self.web_n = self.web_n.saturating_add(1);
            }
            _ => {}
        }
    }

    fn reminder_record(&mut self, up: u64, record: &Journal) {
        let Some(outcome) = reminder_outcome(&record.op) else {
            return;
        };
        if self.outcomes.iter().sum::<u32>() >= self.alerts {
            return;
        }
        let slot = match outcome {
            "later" => 0,
            "done" => 1,
            _ => 2,
        };
        self.outcomes[slot] += 1;
        let press = self
            .alert_press
            .take()
            .map_or("na".to_string(), |p| p.to_string());
        self.alert = None;
        self.line(up, "alert", &format!("outcome={outcome},press_ms={press}"));
        #[cfg(feature = "fieldlog")]
        self.v4_alert_ended(up, Some(outcome));
    }

    /// A view the application is about to draw.
    pub fn shown(&mut self, now: Millis, view: &ViewModel) {
        let name = view_name(view);
        if name != self.screen {
            #[cfg(feature = "fieldlog")]
            self.v4_screen(now, &name);
            bump(&mut self.screens, &name);
            self.screen.clone_from(&name);
        }
        let toast = match view {
            ViewModel::Toast { toast, .. } => Some(toast_name(&toast.kind)),
            _ => None,
        };
        #[cfg(feature = "fieldlog")]
        if let ViewModel::Toast { toast, .. } = view {
            if let ToastKind::Mark(n) = toast.kind {
                self.v4_mark(now, n);
            }
        }
        if toast != self.toast {
            if let Some(kind) = toast {
                bump_static(&mut self.toasts, kind);
            }
            self.toast = toast;
        }
        let dialog = match view {
            ViewModel::Dialog(d) => Some(dialog_name(&d.kind)),
            ViewModel::ResetDialog(_) => Some("reset"),
            ViewModel::InstallDialog(_) => Some("install"),
            _ => None,
        };
        if dialog != self.dialog {
            if let Some(kind) = dialog {
                bump_static(&mut self.dialogs, kind);
            }
            self.dialog = dialog;
        }
        if matches!(view, ViewModel::Reminder(_)) {
            if self.alert.is_none() {
                self.alert = Some(now);
                self.alert_press = None;
                self.alerts += 1;
                #[cfg(feature = "fieldlog")]
                {
                    // an alert still waiting for its answer is over: the next one is a new line
                    self.v4_alert_ended(self.up(now), None);
                    self.v4_alert_shown(now);
                }
            }
        } else {
            self.alert = None;
        }
    }

    /// The sleep sequence starts.
    pub fn sleep(&mut self, now: Millis, reason: SleepReason, alarm: Option<UnixSecs>) {
        self.sleep = Some((now, reason));
        self.alarm_next = Some(alarm);
    }

    /// One battery measurement (millivolts at the cell) at uptime `up`. `rest` is the
    /// application's own verdict (`App::at_rest`: the radio, the speaker and the microphone off
    /// for `P_BAT_REST`), so the first reading the shown level could use writes `what=rest`;
    /// a point after a recording or a radio session writes its own name instead.
    pub fn battery(&mut self, now: Millis, mv: Option<u16>, rest: bool) {
        let Some(mv) = mv else {
            return;
        };
        let up = self.up(now);
        self.mv = Some(mv);
        self.vmin = Some(self.vmin.map_or(mv, |v| v.min(mv)));
        let what = match self.point.take() {
            Some(what) => Some(what),
            None if rest && !self.rest_logged => {
                self.rest_logged = true;
                Some("rest")
            }
            None => None,
        };
        if let Some(what) = what {
            self.line(up, "bat", &format!("what={what},mv={mv}"));
        }
    }

    pub fn shown_percent(&mut self, percent: Option<u8>) {
        self.pct = percent;
    }
}

fn millis_u32(ms: u64) -> u32 {
    u32::try_from(ms).unwrap_or(u32::MAX)
}

fn bump(list: &mut Vec<(String, u32)>, name: &str) {
    if let Some(entry) = list.iter_mut().find(|(n, _)| n == name) {
        entry.1 = entry.1.saturating_add(1);
    } else if list.len() < NAMES_MAX {
        list.push((name.to_string(), 1));
    } else if let Some(entry) = list.iter_mut().find(|(n, _)| n == "other") {
        entry.1 = entry.1.saturating_add(1);
    }
}

fn bump_static(list: &mut Vec<(&'static str, u32)>, name: &'static str) {
    if let Some(entry) = list.iter_mut().find(|(n, _)| *n == name) {
        entry.1 = entry.1.saturating_add(1);
    } else if list.len() < NAMES_MAX {
        list.push((name, 1));
    }
}

/// An alarm wake is unexpected when no alarm was armed, or it came far from the armed time.
fn alarm_offset(start: &StartInfo, wake: WakeReason) -> (Option<i64>, bool) {
    if wake != WakeReason::Alarm {
        return (None, false);
    }
    let off = match (start.utc, start.alarm_plan) {
        (Some(utc), Some(plan)) => Some(utc.get() - plan.get()),
        _ => None,
    };
    let unexpected = start.alarm_plan.is_none() || off.is_some_and(|o| o.abs() > ALARM_SLACK_S);
    (off, unexpected)
}

/// Whether the awake time passes what a session without recording, playing or web mode may take.
fn awake_over_cap(awake_ms: u64, busy: bool) -> bool {
    !busy && awake_ms > P_TX_AWAKE_MAX.get()
}

#[cfg(test)]
mod tests;
