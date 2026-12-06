// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a debug build counts per session and the one line it logs.
//!
//! The device decides nothing here: the firmware feeds the events and effects it already handles
//! into a [`Session`], and at the end of the session asks for the [`Line`]. Release builds never
//! create a `Session`, so none of this is linked into them.

use core::fmt;

use crate::app::{AudioCmd, AudioEvent, DisplayEvent, Effect, Event};
use crate::battery::Estimator;
use crate::fieldlog::{tail::Closing, FieldLog, Probes, StartInfo};
use crate::params::P_SAMPLE_RATE;
use crate::ports::WakeReason;
use crate::sleep::SleepReason;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::session::TxCmd;
use crate::view::ViewModel;
use crate::web::{NetCmd, WebIcon};

/// Where the lines are appended on the card, inside the recordings folder. A FAT
/// 8.3 name: the card is built without long file names.
pub const CARD_FILE: &str = crate::card_path!("TELEM.TXT");

/// The cell voltage of one measurement in millivolts: the median of the raw readings at the ADC
/// pin, doubled for the divider; `None` for an empty list or a value outside `P_BAT_VALID`.
pub fn cell_mv(samples_mv: &[u16]) -> Option<u16> {
    Estimator::new().update(samples_mv).millivolts()
}

/// The short name of a wake reason in the lines.
pub const fn wake_name(wake: WakeReason) -> &'static str {
    match wake {
        WakeReason::PowerOn => "power_on",
        WakeReason::ButtonA => "button_a",
        WakeReason::Timer => "timer",
        WakeReason::Alarm => "alarm",
        WakeReason::Reset => "reset",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Playing {
    No,
    Running(Millis),
    Paused,
}

/// What one wake-to-sleep session has counted so far.
#[derive(Debug)]
pub struct Session {
    boot: u32,
    wake: WakeReason,
    vbat_start: Option<u16>,
    rec_samples: u64,
    play_ms: u64,
    playing: Playing,
    web: Option<(Millis, WebIcon)>,
    web_home_ms: u64,
    web_ap_ms: u64,
    requests: u64,
    radio_starts: u32,
    tx_sessions: u32,
    wake_short: u32,
    first_frame: Option<Millis>,
    capture_started: Option<Millis>,
    /// The field log of a `fieldlog` build; `None` keeps the session line as it was.
    field: Option<Box<FieldLog>>,
}

impl Session {
    /// `boot` counts the starts since the last power-up (the platform keeps the counter).
    pub const fn new(boot: u32, wake: WakeReason) -> Session {
        Session {
            boot,
            wake,
            vbat_start: None,
            rec_samples: 0,
            play_ms: 0,
            playing: Playing::No,
            web: None,
            web_home_ms: 0,
            web_ap_ms: 0,
            requests: 0,
            radio_starts: 0,
            tx_sessions: 0,
            wake_short: 0,
            first_frame: None,
            capture_started: None,
            field: None,
        }
    }

    /// A session that also keeps the field log.
    pub fn with_field(boot: u32, wake: WakeReason, start: StartInfo) -> Session {
        let mut session = Session::new(boot, wake);
        session.field = Some(Box::new(FieldLog::new(boot, wake, start)));
        session
    }

    /// The field log, when there is one.
    pub fn field_mut(&mut self) -> Option<&mut FieldLog> {
        self.field.as_deref_mut()
    }

    /// An event the application is about to handle. The first battery measurement of the session
    /// gives the start voltage; a capture adds what its file holds; a playback counts from its
    /// start to its end, without the time it was paused. The first frame on the panel and the
    /// first capture start are remembered for the wake timings.
    pub fn event(&mut self, now: Millis, event: &Event) {
        if let Some(field) = self.field.as_deref_mut() {
            field.event(now, event);
        }
        match event {
            Event::BatterySamples(samples) => self.battery_at(now, samples, false),
            Event::Display(DisplayEvent::Done) => {
                self.first_frame.get_or_insert(now);
            }
            Event::Audio(AudioEvent::CaptureStarted) => {
                self.capture_started.get_or_insert(now);
            }
            Event::Audio(AudioEvent::CaptureFinished { samples, .. }) => {
                self.rec_samples = self.rec_samples.saturating_add(*samples);
            }
            Event::Audio(AudioEvent::PlaybackStarted) => {
                self.end_playing(now);
                self.playing = Playing::Running(now);
            }
            Event::Audio(
                AudioEvent::PlaybackEnded | AudioEvent::PlaybackFailed | AudioEvent::Stopped,
            ) => self.end_playing(now),
            _ => {}
        }
    }

    /// An effect the application asked for.
    pub fn effect(&mut self, now: Millis, effect: &Effect) {
        if let Some(field) = self.field.as_deref_mut() {
            field.effect(now, effect);
        }
        match effect {
            Effect::Audio(AudioCmd::Pause) => {
                if let Playing::Running(since) = self.playing {
                    self.play_ms = self
                        .play_ms
                        .saturating_add(now.saturating_since(since).get());
                    self.playing = Playing::Paused;
                }
            }
            Effect::Audio(AudioCmd::Resume) if self.playing == Playing::Paused => {
                self.playing = Playing::Running(now);
            }
            Effect::Net(
                NetCmd::StartHome { .. } | NetCmd::StartSync { .. } | NetCmd::StartHotspot { .. },
            ) => self.radio_starts = self.radio_starts.saturating_add(1),
            Effect::Tx(TxCmd::Begin) => self.tx_sessions = self.tx_sessions.saturating_add(1),
            _ => {}
        }
    }

    /// A battery measurement taken at `now`: the start voltage as in [`Session::battery`], and
    /// the field log's lowest voltage and battery points. `rest` is `App::at_rest` for this
    /// measurement: the executor knows it, an event that comes through [`Session::event`] does
    /// not (the sim answers that way) and passes `false`.
    pub fn battery_at(&mut self, now: Millis, samples_mv: &[u16], rest: bool) {
        self.battery(samples_mv);
        if let Some(field) = self.field.as_deref_mut() {
            field.battery(now, cell_mv(samples_mv), rest);
        }
    }

    /// A view the application is about to draw.
    pub fn shown(&mut self, now: Millis, view: &ViewModel) {
        if let Some(field) = self.field.as_deref_mut() {
            field.shown(now, view);
        }
    }

    /// The gestures the application classified in its last step (`App::last_gestures`), for the
    /// timeline.
    #[cfg(feature = "fieldlog")]
    pub fn gestures(&mut self, now: Millis, gestures: &[crate::gesture::Gesture]) {
        if let Some(field) = self.field.as_deref_mut() {
            field.gestures(now, gestures);
        }
    }

    /// What the application noted in its last step (`App::field_notes`): the queue's changes and a
    /// refused commit.
    #[cfg(feature = "fieldlog")]
    pub fn notes(&mut self, now: Millis, notes: &[crate::fieldlog::Note]) {
        if let Some(field) = self.field.as_deref_mut() {
            field.notes(now, notes);
        }
    }

    /// The crash record this start saved: one `k=crash` line.
    pub fn crashed(&mut self, now: Millis, record: &crate::crash::Record) {
        if let Some(field) = self.field.as_deref_mut() {
            field.crashed(now, record);
        }
    }

    /// The `app` thread's free stack after an event.
    #[cfg(feature = "fieldlog")]
    pub fn app_stack_free(&mut self, now: Millis, free: u32) {
        if let Some(field) = self.field.as_deref_mut() {
            field.app_stack_free(now, free);
        }
    }

    /// One `k=poll` line; `up_ms` is the log clock.
    #[cfg(feature = "fieldlog")]
    pub fn poll(&mut self, up_ms: u64, reading: &crate::fieldlog::PollReading) {
        if let Some(field) = self.field.as_deref_mut() {
            field.poll(up_ms, reading);
        }
    }

    /// The sleep sequence starts; `alarm` is what it leaves in the clock chip.
    pub fn sleep(&mut self, now: Millis, reason: SleepReason, alarm: Option<UnixSecs>) {
        if let Some(field) = self.field.as_deref_mut() {
            field.sleep(now, reason, alarm);
        }
    }

    /// The raw readings of a battery measurement; only the first one of the session counts.
    pub fn battery(&mut self, samples_mv: &[u16]) {
        if self.vbat_start.is_none() {
            self.vbat_start = cell_mv(samples_mv);
        }
    }

    /// The header icon of web mode as the application shows it now (`None` while web mode is
    /// off or ending); call it after every step. The time from one change to the next counts for
    /// the kind of network the icon stands for: joining the home network counts as home, the
    /// hotspot (with the station join of the setup) as hotspot.
    pub fn web(&mut self, now: Millis, icon: Option<WebIcon>) {
        if self.web.map(|(_, shown)| shown) == icon {
            return;
        }
        self.close_web(now);
        self.web = icon.map(|icon| (now, icon));
    }

    /// The short wake cycles (a pocket press the wake gate sent back to sleep) since the last
    /// session; the platform keeps that counter through the sleep.
    pub fn wake_short(&mut self, n: u32) {
        self.wake_short = n;
    }

    /// Requests the page's server has answered since the last call.
    pub fn requests(&mut self, n: u32) {
        self.requests = self.requests.saturating_add(u64::from(n));
    }

    fn close_web(&mut self, now: Millis) {
        if let Some((since, icon)) = self.web.take() {
            let ms = now.saturating_since(since).get();
            let total = match icon {
                WebIcon::Web => &mut self.web_home_ms,
                WebIcon::Hotspot => &mut self.web_ap_ms,
            };
            *total = total.saturating_add(ms);
        }
    }

    /// The web time so far in milliseconds, home network and hotspot, with the open interval.
    fn web_ms(&self, now: Millis) -> (u64, u64) {
        let (mut home, mut ap) = (self.web_home_ms, self.web_ap_ms);
        if let Some((since, icon)) = self.web {
            let open = now.saturating_since(since).get();
            match icon {
                WebIcon::Web => home = home.saturating_add(open),
                WebIcon::Hotspot => ap = ap.saturating_add(open),
            }
        }
        (home, ap)
    }

    fn end_playing(&mut self, now: Millis) {
        if let Playing::Running(since) = self.playing {
            self.play_ms = self
                .play_ms
                .saturating_add(now.saturating_since(since).get());
        }
        self.playing = Playing::No;
    }

    /// The line of the session as it stands at `now`. `awake_ms` is the time since the chip
    /// started, `vbat_end` the voltage measured at the end of the session.
    pub fn line(
        &self,
        now: Millis,
        utc: Option<UnixSecs>,
        awake_ms: u64,
        vbat_end: Option<u16>,
    ) -> Line {
        let open = match self.playing {
            Playing::Running(since) => now.saturating_since(since).get(),
            Playing::No | Playing::Paused => 0,
        };
        let (web_home_ms, web_ap_ms) = self.web_ms(now);
        let uptime_at = |at: Millis| awake_ms.saturating_sub(now.saturating_since(at).get());
        Line {
            boot: self.boot,
            wake: self.wake,
            utc,
            awake_ms,
            vbat_start: self.vbat_start,
            vbat_end,
            rec_s: self.rec_samples / u64::from(P_SAMPLE_RATE.get()),
            play_s: self.play_ms.saturating_add(open) / 1000,
            web_home_s: web_home_ms / 1000,
            web_ap_s: web_ap_ms / 1000,
            req: self.requests,
            radio_starts: self.radio_starts,
            tx_sessions: self.tx_sessions,
            wake_short: self.wake_short,
            frame_ms: self.first_frame.map(uptime_at),
            cap_ms: self.capture_started.map(uptime_at),
            field: None,
        }
    }

    /// The end of a session of a `fieldlog` build: the line with the field log's fields appended
    /// and the block for `NOTA/LOG/FLD_nnnn.LOG`. Without a field log it is [`Session::line`]
    /// and no block. `percent` is the battery percent the screen showed.
    #[allow(clippy::too_many_arguments)]
    pub fn finish(
        &mut self,
        now: Millis,
        utc: Option<UnixSecs>,
        awake_ms: u64,
        vbat_end: Option<u16>,
        percent: Option<u8>,
        probes: &Probes,
    ) -> Finished {
        let mut line = self.line(now, utc, awake_ms, vbat_end);
        let busy = line.rec_s > 0 || line.play_s > 0 || line.web_home_s > 0 || line.web_ap_s > 0;
        let Some(field) = self.field.as_deref_mut() else {
            return Finished { line, block: None };
        };
        field.battery(now, vbat_end, false);
        field.shown_percent(percent);
        let closing = Closing {
            now,
            utc,
            awake_ms,
            busy,
            probes,
        };
        let (tail, block) = field.finish(&closing);
        line.field = Some(tail);
        Finished {
            line,
            block: Some(block),
        }
    }
}

/// The result of [`Session::finish`].
#[derive(Debug)]
pub struct Finished {
    pub line: Line,
    /// The text for the field log file; `None` without a field log.
    pub block: Option<String>,
}

/// One line of the telemetry: `T,boot=2,wake=button_a,utc=1792000000,awake_ms=21345,`
/// `vbat_start=4012,vbat_end=4008,rec_s=0,play_s=0,web_home_s=0,web_ap_s=0,req=0,wake_short=0,`
/// `frame_ms=1964,cap_ms=na`.
/// A value that is not known reads `na`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub boot: u32,
    pub wake: WakeReason,
    pub utc: Option<UnixSecs>,
    pub awake_ms: u64,
    pub vbat_start: Option<u16>,
    pub vbat_end: Option<u16>,
    pub rec_s: u64,
    pub play_s: u64,
    /// Web mode on the home network (joining included) and on the hotspot, in seconds.
    pub web_home_s: u64,
    pub web_ap_s: u64,
    /// Requests the page's server answered in the session.
    pub req: u64,
    /// Times the radio was started (`StartHome`, `StartSync`, `StartHotspot`) and transcription
    /// threads begun in the session (a wake in the cooldown has both at 0).
    pub radio_starts: u32,
    pub tx_sessions: u32,
    /// Short wake cycles (lone presses sent back to sleep by the wake gate) since the previous
    /// session's line.
    pub wake_short: u32,
    /// The chip uptime at which the first frame of the session was on the panel, and at which
    /// the first capture of the session started keeping samples: the wake timings.
    pub frame_ms: Option<u64>,
    pub cap_ms: Option<u64>,
    /// The fields a `fieldlog` build appends, `fl=2` last; the old fields stay as
    /// they were, in place.
    pub field: Option<crate::fieldlog::tail::Tail>,
}

impl Line {
    /// The line of a wake that only measured the battery (the standby timer): both voltages are
    /// the one measurement.
    pub const fn standby(
        boot: u32,
        utc: Option<UnixSecs>,
        awake_ms: u64,
        vbat: Option<u16>,
    ) -> Line {
        Line {
            boot,
            wake: WakeReason::Timer,
            utc,
            awake_ms,
            vbat_start: vbat,
            vbat_end: vbat,
            rec_s: 0,
            play_s: 0,
            web_home_s: 0,
            web_ap_s: 0,
            req: 0,
            radio_starts: 0,
            tx_sessions: 0,
            wake_short: 0,
            frame_ms: None,
            cap_ms: None,
            field: None,
        }
    }
}

struct Value<T>(Option<T>);

impl<T: fmt::Display> fmt::Display for Value<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("na"),
        }
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "T,boot={},wake={},utc={},awake_ms={},vbat_start={},vbat_end={},rec_s={},play_s={},\
             web_home_s={},web_ap_s={},req={},net={},tx={},wake_short={},frame_ms={},cap_ms={}",
            self.boot,
            wake_name(self.wake),
            Value(self.utc.map(UnixSecs::get)),
            self.awake_ms,
            Value(self.vbat_start),
            Value(self.vbat_end),
            self.rec_s,
            self.play_s,
            self.web_home_s,
            self.web_ap_s,
            self.req,
            self.radio_starts,
            self.tx_sessions,
            self.wake_short,
            Value(self.frame_ms),
            Value(self.cap_ms)
        )?;
        match &self.field {
            Some(tail) => write!(f, ",{tail}"),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::{CaptureEnd, RecordingId};

    fn at(ms: u64) -> Millis {
        Millis::new(ms)
    }

    fn session() -> Session {
        Session::new(3, WakeReason::ButtonA)
    }

    fn finished(samples: u64) -> Event {
        Event::Audio(AudioEvent::CaptureFinished {
            id: RecordingId::FIRST,
            samples,
            end: CaptureEnd::User,
            kept: true,
        })
    }

    /// Raw readings at the ADC pin for this cell voltage.
    fn pin_samples(cell_mv: u16) -> Vec<u16> {
        vec![cell_mv / 2; 21]
    }

    #[test]
    fn the_line_has_every_field_in_order() {
        let line = Line {
            boot: 2,
            wake: WakeReason::ButtonA,
            utc: Some(UnixSecs::new(1_792_000_000)),
            awake_ms: 21_345,
            vbat_start: Some(4012),
            vbat_end: Some(4008),
            rec_s: 61,
            play_s: 7,
            web_home_s: 300,
            web_ap_s: 45,
            req: 812,
            radio_starts: 2,
            tx_sessions: 1,
            wake_short: 3,
            frame_ms: Some(1964),
            cap_ms: None,
            field: None,
        };
        assert_eq!(
            line.to_string(),
            "T,boot=2,wake=button_a,utc=1792000000,awake_ms=21345,vbat_start=4012,vbat_end=4008,rec_s=61,play_s=7,web_home_s=300,web_ap_s=45,req=812,net=2,tx=1,wake_short=3,frame_ms=1964,cap_ms=na"
        );
    }

    #[test]
    fn the_wake_timings_are_chip_uptimes_of_the_first_frame_and_the_first_capture() {
        let mut s = session();
        s.event(at(1_900), &Event::Display(DisplayEvent::Done));
        s.event(at(2_400), &Event::Display(DisplayEvent::Done));
        s.event(at(3_000), &Event::Audio(AudioEvent::CaptureStarted));
        s.event(at(9_000), &Event::Audio(AudioEvent::CaptureStarted));
        // The executor's clock started 95 ms after the chip: awake 20 095 ms at clock 20 000.
        let line = s.line(at(20_000), None, 20_095, None);
        assert_eq!(line.frame_ms, Some(1_995));
        assert_eq!(line.cap_ms, Some(3_095));
    }

    #[test]
    fn radio_starts_and_transcription_threads_are_counted() {
        use crate::settings::Networks;
        let mut s = session();
        s.effect(
            at(1),
            &Effect::Net(NetCmd::StartSync {
                networks: Networks::default(),
            }),
        );
        s.effect(
            at(2),
            &Effect::Net(NetCmd::StartHome {
                networks: Networks::default(),
            }),
        );
        s.effect(at(3), &Effect::Net(NetCmd::OpenWeb));
        s.effect(at(4), &Effect::Net(NetCmd::Stop));
        s.effect(at(5), &Effect::Tx(TxCmd::Begin));
        s.effect(at(6), &Effect::Tx(TxCmd::End));
        let line = s.line(at(10), None, 10, None);
        assert_eq!((line.radio_starts, line.tx_sessions), (2, 1));
        let quiet = session().line(at(10), None, 10, None);
        assert_eq!((quiet.radio_starts, quiet.tx_sessions), (0, 0));
    }

    #[test]
    fn a_session_without_a_frame_or_a_capture_has_no_wake_timings() {
        let line = session().line(at(5_000), None, 5_095, None);
        assert_eq!((line.frame_ms, line.cap_ms), (None, None));
    }

    #[test]
    fn unknown_values_read_na() {
        let line = session().line(at(0), None, 95, None);
        assert_eq!(
            line.to_string(),
            "T,boot=3,wake=button_a,utc=na,awake_ms=95,vbat_start=na,vbat_end=na,rec_s=0,play_s=0,web_home_s=0,web_ap_s=0,req=0,net=0,tx=0,wake_short=0,frame_ms=na,cap_ms=na"
        );
    }

    #[test]
    fn the_standby_line_uses_one_measurement_twice() {
        let line = Line::standby(7, Some(UnixSecs::new(1_792_000_000)), 140, Some(3921));
        assert_eq!(
            line.to_string(),
            "T,boot=7,wake=timer,utc=1792000000,awake_ms=140,vbat_start=3921,vbat_end=3921,rec_s=0,play_s=0,web_home_s=0,web_ap_s=0,req=0,net=0,tx=0,wake_short=0,frame_ms=na,cap_ms=na"
        );
    }

    #[test]
    fn every_wake_reason_has_its_own_name() {
        let names = [
            WakeReason::PowerOn,
            WakeReason::ButtonA,
            WakeReason::Timer,
            WakeReason::Alarm,
            WakeReason::Reset,
        ]
        .map(wake_name);
        for (i, a) in names.iter().enumerate() {
            assert!(!a.contains(',') && !a.contains(' '));
            assert!(names[i + 1..].iter().all(|b| a != b));
        }
    }

    #[test]
    fn the_cell_voltage_is_the_doubled_median() {
        let mut samples = vec![1980, 2000, 2010, 2020, 2030];
        samples.push(100);
        samples.push(3000);
        assert_eq!(cell_mv(&samples), Some(4020));
        assert_eq!(cell_mv(&[]), None);
        assert_eq!(cell_mv(&[0; 21]), None);
        assert_eq!(cell_mv(&[3000; 21]), None);
    }

    #[test]
    fn only_the_first_battery_measurement_is_the_start_voltage() {
        let mut s = session();
        s.event(at(10), &Event::BatterySamples(Vec::new()));
        s.event(at(20), &Event::BatterySamples(pin_samples(4100)));
        s.event(at(900), &Event::BatterySamples(pin_samples(3900)));
        let line = s.line(at(1000), None, 1000, Some(3890));
        assert_eq!(line.vbat_start, Some(4100));
        assert_eq!(line.vbat_end, Some(3890));
    }

    #[test]
    fn captures_add_what_their_files_hold() {
        let mut s = session();
        s.event(at(0), &finished(16_000 * 60));
        s.event(at(100_000), &finished(16_000 * 5 + 8_000));
        assert_eq!(s.line(at(200_000), None, 0, None).rec_s, 65);
    }

    #[test]
    fn a_playback_counts_without_its_pauses() {
        let mut s = session();
        s.event(at(1_000), &Event::Audio(AudioEvent::PlaybackStarted));
        s.effect(at(5_000), &Effect::Audio(AudioCmd::Pause));
        s.effect(at(65_000), &Effect::Audio(AudioCmd::Resume));
        s.event(at(70_500), &Event::Audio(AudioEvent::PlaybackEnded));
        assert_eq!(s.line(at(80_000), None, 0, None).play_s, 9);
    }

    #[test]
    fn a_playback_that_is_still_running_counts_up_to_now() {
        let mut s = session();
        s.event(at(0), &Event::Audio(AudioEvent::PlaybackStarted));
        assert_eq!(s.line(at(12_900), None, 0, None).play_s, 12);
    }

    #[test]
    fn a_stop_after_the_end_or_a_pause_adds_nothing() {
        let mut s = session();
        s.event(at(0), &Event::Audio(AudioEvent::PlaybackStarted));
        s.effect(at(3_000), &Effect::Audio(AudioCmd::Pause));
        s.event(at(60_000), &Event::Audio(AudioEvent::Stopped));
        s.event(at(61_000), &Event::Audio(AudioEvent::Stopped));
        s.effect(at(62_000), &Effect::Audio(AudioCmd::Resume));
        assert_eq!(s.line(at(90_000), None, 0, None).play_s, 3);
    }

    #[test]
    fn a_failed_playback_start_counts_nothing() {
        let mut s = session();
        s.event(at(0), &Event::Audio(AudioEvent::PlaybackFailed));
        s.effect(at(10), &Effect::Audio(AudioCmd::Resume));
        assert_eq!(s.line(at(50_000), None, 0, None).play_s, 0);
    }

    #[test]
    fn web_time_is_counted_per_kind_of_network() {
        let mut s = session();
        s.web(at(1_000), Some(WebIcon::Web));
        s.web(at(1_500), Some(WebIcon::Web));
        s.web(at(61_000), None);
        s.web(at(70_000), Some(WebIcon::Hotspot));
        s.web(at(100_900), None);
        s.web(at(200_000), Some(WebIcon::Web));
        s.web(at(210_000), None);
        let line = s.line(at(300_000), None, 0, None);
        assert_eq!((line.web_home_s, line.web_ap_s), (70, 30));
    }

    #[test]
    fn web_mode_that_is_still_running_counts_up_to_now() {
        let mut s = session();
        s.web(at(5_000), Some(WebIcon::Hotspot));
        let line = s.line(at(125_900), None, 0, None);
        assert_eq!((line.web_home_s, line.web_ap_s), (0, 120));
        s.web(at(130_000), None);
        assert_eq!(s.line(at(900_000), None, 0, None).web_ap_s, 125);
    }

    #[test]
    fn a_change_of_kind_closes_the_interval_of_the_old_one() {
        let mut s = session();
        s.web(at(0), Some(WebIcon::Web));
        s.web(at(40_000), Some(WebIcon::Hotspot));
        s.web(at(100_000), Some(WebIcon::Web));
        let line = s.line(at(110_000), None, 0, None);
        assert_eq!((line.web_home_s, line.web_ap_s), (50, 60));
    }

    #[test]
    fn the_short_wake_cycles_of_the_platform_reach_the_line() {
        let mut s = session();
        assert_eq!(s.line(at(0), None, 0, None).wake_short, 0);
        s.wake_short(4);
        let line = s.line(at(10), None, 0, None);
        assert_eq!(line.wake_short, 4);
        assert!(line
            .to_string()
            .ends_with(",req=0,net=0,tx=0,wake_short=4,frame_ms=na,cap_ms=na"));
    }

    #[test]
    fn a_session_without_web_mode_counts_nothing() {
        let mut s = session();
        s.web(at(10), None);
        s.web(at(20), None);
        let line = s.line(at(1_000_000), None, 0, None);
        assert_eq!((line.web_home_s, line.web_ap_s, line.req), (0, 0, 0));
    }

    #[test]
    fn requests_of_every_web_session_add_up() {
        let mut s = session();
        s.requests(40);
        s.requests(0);
        s.requests(2);
        assert_eq!(s.line(at(0), None, 0, None).req, 42);
        s.requests(u32::MAX);
        s.requests(u32::MAX);
        assert_eq!(
            s.line(at(0), None, 0, None).req,
            42 + 2 * u64::from(u32::MAX)
        );
    }

    #[test]
    fn a_second_start_does_not_count_the_time_in_between_twice() {
        let mut s = session();
        s.event(at(0), &Event::Audio(AudioEvent::PlaybackStarted));
        s.event(at(4_000), &Event::Audio(AudioEvent::PlaybackStarted));
        s.event(at(6_000), &Event::Audio(AudioEvent::PlaybackEnded));
        assert_eq!(s.line(at(9_000), None, 0, None).play_s, 6);
    }
}
