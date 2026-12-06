// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `app` thread: `App` and the effect executor around it.
//!
//! The thread sleeps on the event channel until an event arrives or the application's next
//! deadline passes (one `recv_timeout`, no other timer). Each wake-up is one work
//! step under a [`BusyGuard`]: the event goes to `App::handle`, and the effects that come back run
//! in order. `nota_sim::World` is the host model of this loop, with the same rules:
//!
//! - `Render` measures the battery first, hands the samples to the application (it may ask for
//!   more effects, e.g. a stop at the cut-off), gives it the UTC time of the draw, and then draws
//!   `App::view()` into the `ui` mailbox with the theme, the `REFRESH` count and what changed
//!   beyond the pixels (`App::take_change`). The application asks for at most one `Render` per
//!   event.
//! - `Store` goes to the `store` thread, `Net` to the `net` thread, which exists only while the
//!   radio runs (`Net(SyncClock)` carries the saved networks, read here); their answers come back
//!   as events. This thread never touches the card, the radio or the display (NEVER rules,
//!   `AGENTS.md` §5). `WebReply` goes to the web worker that waits for its ticket, and
//!   `QueryActivity` is answered from the server's activity record ([`Web`]); the executor also
//!   keeps the page's status current (battery, network, setup mode) after each work step.
//! - `Org` goes to the `org` thread ([`Org`]): started by the first `Send` of a session with the
//!   key read here, ended by `End`; its answers come back as events. `SetAlarm` is written to the
//!   clock chip at once and again, last, by the sleep sequence (below); the reminder's tone is an
//!   ordinary `Audio(Tone)`.
//! - `Audio` goes to the `audio` thread, except `StartCapture` and `StartPlayback`, which go to
//!   the `stream` thread: it owns the file and starts the audio side itself.
//! - `EnterDeepSleep` is only noted while the effects run; the sleep sequence runs
//!   when the work step is over ([`Executor::sleep`]): it waits for the Standby frame,
//!   unmounts the card, checks that the audio is closed and calls [`Power::enter_deep_sleep`].
//!   Events that arrive meanwhile still go to the application, so a press cancels the sleep. With a
//!   reminder alarm the sequence clears the clock's `AF`, writes the alarm as its last step before
//!   the chip sleeps, and tells the power object to arm GPIO5; a refusal after that
//!   restarts the board, whose agenda load then finds the reminder that was due.
//! - `PersistSettings` and `SetClock` are written here and answered at once
//!   (`Event::SettingsWritten`, `Event::ClockWritten`); a stored change first updates the page's
//!   settings view (also the device block: volume, hold, sleep, invert, rail, shortcuts) and the process
//!   zone; `MeasureBattery` is the measurement of `Render` without
//!   the drawing, except in a list that also ends in `EnterDeepSleep`: that
//!   reading waits for the sleep sequence, which takes it once the Standby frame is shown, and
//!   the sequence stores the shown battery level in RTC memory (`rtc_mem::set_bat_shown`) just
//!   before the chip sleeps; the boot gives it back with `App::set_shown_level`.
//! - `RecordSyncFailure` and every `PersistSettings` write the settings here, never on the
//!   `audio` thread, which a flash write would stall. The application decides when: a
//!   device setting is written `K_SETTINGS_SETTLE` after the last press on the Settings screen
//!   (its own deadline, `Timer::SettingsSettle`), so this thread has no deadline of its own.
//! - At a recording tick the application's deadline is due; before it is delivered the level
//!   meter of the capture is read and cleared and goes in as `Event::Meter`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use nota_audio::LevelMeter;
use nota_core::app::{
    App, AudioCmd, AudioEvent, BootInfo, DriveCmd, DriveEvent, DriveStart, Effect, Event, LockCmd,
    LockEvent, Mount, SleepReason, StoreCmd, StoreEvent, TrialStep, TxBoot, TxEvent, UpdateCmd,
};
use nota_core::auth::Tokens;
use nota_core::battery::shown::ShownLevel;
use nota_core::boot::{BootTime, ResetScope};
use nota_core::organise::rounds::OrgCmd;
use nota_core::outlet::settings::OutletSettings;
use nota_core::params::{K_RESET_GRACE, P_BAT_SAMPLES};
use nota_core::pause::WaitFloor;
use nota_core::rtc::UtcFields;
use nota_core::settings::{Networks, SettingsChange, Ssid, UiSettings, ZoneName};
use nota_core::setup::Facts;
use nota_core::sleep::Step;
use nota_core::transcribe::session::TxCmd;
use nota_core::update::flow::store::{UpdState, Write};
use nota_core::update::job::{InstallJob, ScanJob};
use nota_core::update::version::Version;
use nota_core::usage::Prices;
use nota_core::usbdrive::End;
use nota_core::view::FIRMWARE_VERSION;
use nota_core::vocab::Vocabulary;
use nota_core::volume::VolumeLevel;
use nota_core::web::{HotspotReason, NetCmd, NetEvent, Ticket, WebEvent, WebState};
use nota_core::{
    BatterySensor, Clock, ClockState, Millis, Power, Rtc, RtcError, Settings, SleepOutcome,
    UnixSecs, WakeReason,
};
use nota_platform::battery::PlatformBattery;
use nota_platform::board::{AUDIO_RAIL_OFF_LEVEL, PIN_AUDIO_RAIL};
use nota_platform::clock::{self, BootTimer, UptimeClock};
use nota_platform::i2c::Bus;
use nota_platform::power::{self, PlatformPower};
use nota_platform::rtc::PlatformRtc;
use nota_platform::rtc_mem;
use nota_platform::sdcard::set_timezone;
use nota_platform::settings::PlatformSettings;
use nota_platform::sysinfo;
use nota_platform::wdt::BusyGuard;

use crate::audio::Order;
use crate::devlock;
use crate::drive::{self, Watch};
use crate::net::{Msg, Net};
use crate::org::Org;
use crate::runtime::{spawn_thread, RuntimeError};
use crate::store::StoreHandle;
use crate::stream::Job;
use crate::telemetry::Telemetry;
use nota_core::connect::caldav::{self, Probe};
use nota_core::connect::oauth::Registration;
use nota_core::connect::phase::ConnOrder;
use nota_core::connect::{ConnSettings, Epoch, Kind as ConnKind, Slot as ConnSlot};

use crate::probe::Probes;
use crate::tx::{ConnTarget, OutletTarget, Tx};
use crate::ui::UiHandle;
use crate::upd::{Trial, Upd};
use crate::web::Web;

pub const THREAD_NAME: &std::ffi::CStr = c"app";
pub const THREAD_PRIORITY: u8 = 6;
/// 20 KiB: 11.9 KB were measured used at `P_CAPACITY`, the earlier 10 KiB overflowed in
/// Projects, and 14 KiB overflowed on the board while a connection's answer was applied (the
/// frames of `execute`, `handle`, `apply_tx`, `conn_plan`, `conn_write` and `edit_step` alone add
/// up to about 12 KB). `stack_min_free` is in the trace at every step end.
pub const THREAD_STACK: usize = 20 * 1024;

/// The Standby frame is a full refresh (1.5 s) plus the render; the work step
/// must stay well inside the 10 s task watchdog (`K_WDT`), so the waits of one sleep sequence add
/// up to 5 s at most.
const SLEEP_PANEL_WAIT: Duration = Duration::from_millis(3500);
/// How often the sleep sequence looks at the panel while its hold ends (that sends no event).
const SETTLE_POLL: Duration = Duration::from_millis(25);
const SLEEP_AUDIO_WAIT: Duration = Duration::from_millis(500);
const SLEEP_UNMOUNT_WAIT: Duration = Duration::from_millis(1000);
/// More than a FreeRTOS tick, so that the wait is a real sleep.
const SLEEP_AUDIO_STEP: Duration = Duration::from_millis(10);

/// How long the field-test build waits for an event before it looks at the poll flag again.
#[cfg(feature = "fieldlog")]
fn poll_check() -> Millis {
    Millis::new(nota_platform::fieldlog::poll_check_ms())
}

/// Why the thread woke up.
enum Wake {
    Event(Event),
    /// A deadline passed: the application's.
    Deadline,
    /// Nothing came for half a poll period: the poll timer's reading, if it left one, becomes its
    /// line (the field-test build).
    #[cfg(feature = "fieldlog")]
    Poll,
}

/// What the application thread needs besides the application itself.
pub struct Parts {
    pub boot: BootInfo,
    pub events: SyncSender<Event>,
    pub ui: UiHandle,
    pub store: StoreHandle,
    /// One `()` per finished `StoreCmd::Unmount`.
    pub unmounted: Receiver<()>,
    pub audio: Sender<Order>,
    pub stream: Sender<Job>,
    pub settings: PlatformSettings,
    pub battery: Option<PlatformBattery>,
    pub net: Net,
    /// The `tx` thread's handle: the thread exists only while a session runs.
    pub tx: Tx,
    /// The `org` thread's handle: the thread exists only while a session has a request.
    pub org: Org,
    /// The update's look and card scan: short-lived threads, each answered with an `Event::Update`.
    pub upd: Upd,
    /// The page's look at a CalDAV server: a short-lived thread, answered with an `Event::ConnProbe`.
    pub probe: Probes,
    pub web: Web,
    /// The USB drive's start-of-frame watch; `None` in a developer build or while the first setup holds the console.
    pub drive: Option<Watch>,
    /// A developer build's shorter `P_CONN_STALE` (a `fake-service` build only; `None` in every other).
    pub conn_stale: Option<Millis>,
    /// The stand-in's copy of the forwarding page, in a developer build.
    pub conn_forwarding: Option<String>,
    pub bus: Arc<Bus>,
    /// Runs the end of the sleep sequence; `None` if the buttons could not be set up at the boot.
    pub power: Option<PlatformPower>,
    /// Button edges the `input` sink could not deliver.
    pub dropped_edges: Arc<AtomicU32>,
    /// The level of the capture in progress, shared with the `audio` thread.
    pub meter: LevelMeter,
}

struct Executor {
    app: App,
    clock: UptimeClock,
    parts: Parts,
    inbox: Receiver<Event>,
    /// Set by `Effect::EnterDeepSleep`, taken when the work step is over.
    sleep_request: Option<SleepReason>,
    /// Set by `Effect::CancelSleep`: a press came while the sleep sequence ran.
    sleep_cancelled: bool,
    /// The sleep's `MeasureBattery` waits for the sleep sequence, which takes it
    /// after the Standby frame is shown.
    sleep_measure: bool,
    /// The instant of the last `Effect::SetAlarm`: what the sleep sequence writes to the clock chip.
    alarm: Option<UnixSecs>,
    /// `Audio(Stop)` sent and `Stopped` not yet heard: the card must not be unmounted before it,
    /// the reader of a paused playback is closed by it.
    stops_pending: u32,
    /// Debug builds count the session; in a release build this is an empty type.
    telemetry: Telemetry,
    /// A's slot and the trial's timer.
    trial: Trial,
    /// How the USB drive ended, from the application's stop until the card is back: the watch is told then.
    drive_end: Option<End>,
    /// The wait for the next deadline is never zero twice in a row.
    floor: WaitFloor,
    /// The floor was reported once since the last event.
    floor_reported: bool,
}

/// Starts the thread on core 0 (priority 6): it starts the application and then serves `inbox`.
pub fn spawn(parts: Parts, inbox: Receiver<Event>) -> Result<(), RuntimeError> {
    spawn_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
        Executor::boxed(parts, inbox).run();
    })?;
    Ok(())
}

impl Executor {
    /// On the heap, built in a frame of its own: the value (the application and the parts, about 4 KiB) would
    /// otherwise sit in the thread closure's frame for the thread's whole life.
    #[inline(never)]
    fn boxed(parts: Parts, inbox: Receiver<Event>) -> Box<Self> {
        let wake = parts
            .power
            .as_ref()
            .map_or(WakeReason::Reset, Power::wake_reason);
        Box::new(Executor {
            app: App::new(parts.boot.clone()),
            clock: UptimeClock,
            parts,
            inbox,
            sleep_request: None,
            sleep_cancelled: false,
            sleep_measure: false,
            alarm: None,
            stops_pending: 0,
            telemetry: Telemetry::start(wake),
            trial: Trial::new(),
            drive_end: None,
            floor: WaitFloor::default(),
            floor_reported: false,
        })
    }

    fn run(&mut self) {
        let guard = BusyGuard::new().ok();
        self.app
            .set_transcription(tx_boot(&mut self.parts.settings));
        self.app.set_connections(ConnSlot::ALL.map(|slot| {
            self.parts.settings.conn_settings(slot).unwrap_or_else(|e| {
                log::error!("connection {} not read: {e}", slot.number());
                None
            })
        }));
        self.app
            .set_client_ids(self.parts.settings.client_ids().unwrap_or_else(|e| {
                log::error!("client ids not read: {e}");
                nota_core::connect::ClientIds::default()
            }));
        self.app
            .set_conn_read([rtc_mem::conn_read(0), rtc_mem::conn_read(1)]);
        if let Some(stale) = self.parts.conn_stale {
            log::info!(
                "connectors: stale after {} s (developer build)",
                stale.get() / 1000
            );
            self.app.set_conn_stale(stale);
        }
        if let Some(page) = self.parts.conn_forwarding.as_deref() {
            self.app.set_forwarding_page(page);
        }
        self.app
            .set_organise(self.parts.settings.organise().unwrap_or_else(|e| {
                log::error!("ORGANISE not read: {e}");
                true
            }));
        self.app
            .set_outlet(self.parts.settings.outlet().unwrap_or_else(|e| {
                log::error!("outlet settings not read: {e}");
                OutletSettings::DEFAULT
            }));
        self.app
            .set_prices(self.parts.settings.prices().unwrap_or_else(|e| {
                log::error!("prices not read: {e}");
                Prices::REFERENCE
            }));
        self.app
            .set_vocab(self.parts.settings.vocab().unwrap_or_else(|e| {
                log::error!("vocabulary not read: {e}");
                Vocabulary::new()
            }));
        self.app
            .set_zone_name(self.parts.settings.zone().unwrap_or_else(|e| {
                log::error!("zone not read: {e}");
                None
            }));
        self.app.set_drive(Some(drive::mode()));
        let card = self.parts.settings.card_setting();
        self.app.set_card_encrypted(card.encrypted());
        self.app.set_card_plain_chosen(card.plain_chosen());
        self.first_run_facts();
        self.app.set_lock(devlock::read(&mut self.parts.settings));
        self.app
            .set_zone_reread(self.parts.settings.zone_reread().unwrap_or_else(|e| {
                log::error!("zone re-read not read: {e}");
                None
            }));
        let about = crate::trust::about(&mut self.parts.settings);
        self.set_update_state(about.updater);
        self.app.set_about(about);
        self.app.set_ruler(nota_ui::cut);
        self.app.set_pager(nota_ui::pager());
        self.app
            .set_shown_level(ShownLevel::restore(rtc_mem::bat_shown()));
        self.app.set_utc(self.wall_clock());
        self.clear_alarm_flag_at_boot();
        let fx = self.app.start(self.clock.now());
        trace!("app: started at {} ms", self.clock.now().get());
        self.execute(fx);
        self.finish_step();
        drop(guard);
        while let Some(wake) = self.next_wake() {
            let guard = BusyGuard::new().ok();
            match wake {
                Wake::Event(event) => self.handle(event),
                Wake::Deadline => self.deadline(),
                #[cfg(feature = "fieldlog")]
                Wake::Poll => self.field_turn_end(),
            }
            self.finish_step();
            drop(guard);
        }
        log::error!("all event senders are gone, the app thread ends");
    }

    /// Blocks until an event arrives or the application's deadline passes. `None` when every
    /// sender has gone. The field-test build also wakes every half poll period to write the poll
    /// the timer left (it is the one wake besides the deadline).
    fn next_wake(&mut self) -> Option<Wake> {
        let deadline = self.app.next_deadline();
        let wait = deadline.map(|d| d.saturating_since(self.clock.now()));
        #[cfg(feature = "fieldlog")]
        let wait = Some(wait.map_or(poll_check(), |w| w.min(poll_check())));
        // a deadline the turn before left in the past is a wait of zero again: the floor makes it
        // one millisecond, a block that lets the idle task run
        let floored = self.floor.wait(wait);
        if floored != wait && !self.floor_reported {
            self.floor_reported = true;
            log::error!("app: a deadline is left in the past, waiting 1 ms per turn");
        }
        let Some(wait) = floored else {
            return self.inbox.recv().ok().map(Wake::Event);
        };
        match self.inbox.recv_timeout(Duration::from_millis(wait.get())) {
            Ok(event) => {
                self.floor.reset();
                self.floor_reported = false;
                Some(Wake::Event(event))
            }
            Err(RecvTimeoutError::Timeout) => Some(self.timed_out(deadline)),
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    /// What a timeout of `next_wake` was: the application's deadline, or (field-test build) only
    /// the poll check while the deadline is still ahead.
    fn timed_out(&self, deadline: Option<Millis>) -> Wake {
        #[cfg(feature = "fieldlog")]
        if deadline.is_none_or(|d| d > self.clock.now()) {
            return Wake::Poll;
        }
        let _ = deadline;
        Wake::Deadline
    }

    /// The end of a turn of the field-test build: the poll the timer left, the `app` thread's
    /// stack margin, and the lines the field log hands on.
    #[cfg(feature = "fieldlog")]
    fn field_turn_end(&mut self) {
        self.telemetry
            .handled(self.clock.now(), self.parts.battery.as_mut());
        if let Some(block) = self.telemetry.flush() {
            self.store(StoreCmd::FieldAppend(block));
        }
    }

    /// A deadline passed: the application gets a `Tick` (it fires what is due and ignores the
    /// rest), after the level of the capture when the recording tick is due.
    fn deadline(&mut self) {
        if self.app.meter_due(self.clock.now()) {
            self.handle(Event::Meter(self.parts.meter.take()));
        }
        if self.app.next_deadline().is_some() {
            self.handle(Event::Tick);
        }
    }

    /// The end of a work step: the stack margin, then the sleep if the application asked for it.
    fn finish_step(&mut self) {
        self.note_stack();
        if let Some(reason) = self.sleep_request.take() {
            trace!(
                "            app: at the sleep, stack never below {} B free",
                sysinfo::current_task().stack_min_free
            );
            self.sleep(reason);
            self.note_stack();
        }
    }

    fn handle(&mut self, event: Event) {
        if event == Event::Audio(AudioEvent::Stopped) {
            self.stops_pending = self.stops_pending.saturating_sub(1);
        }
        let now = self.clock.now();
        let dropped = self.parts.dropped_edges.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            log::error!("{dropped} button edge(s) could not be delivered");
        }
        trace!("{:>8} ms  event  {}", now.get(), describe_event(&event));
        if event == Event::Net(NetEvent::Sync(Ok(()))) {
            // the system time was set by the sync: the application stamps its time
            self.app
                .set_utc_at(now, Some(UnixSecs::new(clock::system_secs())));
        }
        if let Event::Net(net) = &event {
            self.parts.web.net_event(net);
            // Also where the radio fails and no stop was asked for; a second call finds nothing.
            if matches!(net, NetEvent::Stopped | NetEvent::WebDown) {
                self.store_token_uses();
            }
        }
        if let Event::Tx(TxEvent::KeyCheck(outcome)) = &event {
            self.parts.web.key_checked(*outcome);
        }
        if matches!(event, Event::Drive(DriveEvent::Stopped(_))) {
            self.drive_stopped();
        }
        let event = self.lock_made_stored(event);
        if let Event::Web(WebEvent::Read { ticket }) = &event {
            self.page_read(*ticket);
        }
        self.telemetry.event(now, &event);
        let began = std::time::Instant::now();
        let fx = self.app.handle(now, event);
        #[cfg(feature = "fieldlog")]
        {
            self.telemetry.gestures(now, self.app.last_gestures());
            self.telemetry.notes(now, self.app.field_notes());
        }
        trace!(
            "            app: handled in {} us, {} effects",
            began.elapsed().as_micros(),
            fx.len()
        );
        self.execute(fx);
        #[cfg(feature = "fieldlog")]
        {
            self.field_turn_end();
        }
    }

    /// A worker of the page reads the application (`Web::app_read`): its job runs here, before
    /// the event reaches the application, which ignores it. The agenda is asked for when it is not in
    /// memory; the application's step that follows the event sends the load.
    fn page_read(&mut self, ticket: Ticket) {
        let now = self.wall_clock();
        self.parts.web.run_read(ticket, &self.app, now);
        if self.app.agenda().is_none() {
            self.app.want_agenda();
        }
    }

    fn execute(&mut self, effects: Vec<Effect>) {
        let sleeping = effects
            .iter()
            .any(|effect| matches!(effect, Effect::EnterDeepSleep(_)));
        for effect in effects {
            trace!(
                "{:>8} ms  effect {}",
                self.clock.now().get(),
                describe_effect(&effect)
            );
            self.telemetry.effect(self.clock.now(), &effect);
            match effect {
                Effect::Render => self.render(),
                Effect::Store(cmd) => self.store(cmd),
                Effect::Audio(cmd) => self.audio(cmd),
                Effect::RecordSyncFailure => {
                    let uptime = BootTimer.uptime_secs();
                    if let Err(e) = self.parts.settings.set_last_sync_failure(uptime) {
                        log::error!("time sync failure not stored: {e}");
                    }
                }
                Effect::Net(cmd) => {
                    if matches!(cmd, NetCmd::Stop) {
                        log::info!(
                            "update: the radio stops, the look was {:?}",
                            self.app.look_seen()
                        );
                    }
                    self.net(cmd)
                }
                Effect::Tx(cmd) => self.tx(cmd),
                Effect::Org(cmd) => self.org(cmd),
                Effect::TxCooldown(until) => rtc_mem::set_tx_cooldown_until(until),
                Effect::ConnRead(slot, at) => {
                    rtc_mem::set_conn_read(usize::from(slot.number()) - 1, at);
                }
                Effect::SetAlarm(at) => self.set_alarm(at),
                Effect::WebReply(ticket, reply) => {
                    if !self.parts.web.answer(ticket, reply) {
                        log::warn!("web: nobody waits for {ticket:?} any more, {reply:?} dropped");
                    }
                }
                Effect::WebCard(ticket, reply) => {
                    if !self.parts.web.answer_card(ticket, reply) {
                        log::warn!("web: nobody waits for the card answer to {ticket:?} any more");
                    }
                }
                Effect::PersistSettings(change) => {
                    let page = matches!(
                        change,
                        SettingsChange::SaveNetwork(_)
                            | SettingsChange::RemoveNetwork(_)
                            | SettingsChange::SetZone(_)
                            | SettingsChange::ZoneReread(_)
                    );
                    let zone = match &change {
                        SettingsChange::SetZone(zone) => Some(*zone),
                        _ => None,
                    };
                    let written = self.parts.settings.apply(change);
                    match &written {
                        Ok(()) if page => self.settings_stored(zone),
                        Ok(()) => {
                            self.device_stored();
                            log::info!(
                                "setting stored ({} flash writes so far)",
                                self.parts.settings.writes()
                            );
                        }
                        Err(e) => log::error!("setting not stored: {e}"),
                    }
                    self.handle(Event::SettingsWritten(written));
                }
                Effect::QueryActivity => {
                    let activity = self.parts.web.activity();
                    self.post(Event::Web(WebEvent::Activity(activity)));
                }
                Effect::MeasureBattery if sleeping => self.sleep_measure = true,
                Effect::MeasureBattery => self.measure_battery(),
                Effect::SetClock(utc) => {
                    let written = self.set_clock(utc);
                    self.handle(Event::ClockWritten(written));
                }
                Effect::Reset(ResetScope::Password) => self.reset_password(),
                Effect::Reset(ResetScope::Download) => self.download_mode(),
                Effect::Reset(scope) => self.reset(scope),
                Effect::Update(UpdateCmd::Install(job)) => self.update_install(*job),
                Effect::Update(UpdateCmd::Trial(step)) => self.update_trial(step),
                Effect::UpdateLook(job) => self.parts.upd.look(*job),
                Effect::ConnProbe(job) => self.conn_probe(*job),
                Effect::UpdateScan(job) => self.update_scan(*job),
                Effect::UpdateWrite(writes) => self.update_write(writes),
                Effect::Lock(cmd) => self.lock(cmd),
                Effect::Drive(cmd) => self.drive(cmd),
                Effect::EnterDeepSleep(reason) => self.sleep_request = Some(reason),
                Effect::CancelSleep => {
                    self.sleep_request = None;
                    self.sleep_measure = false;
                    self.sleep_cancelled = true;
                }
            }
        }
        self.update_page_state();
        self.telemetry.web(self.clock.now(), self.app.web().icon());
    }

    /// What the page shows of the application: the battery and whether the hotspot is setup
    /// mode's. Only while web mode runs.
    fn update_page_state(&self) {
        let web = self.app.web();
        if web.is_on() {
            let setup = matches!(
                web.state(),
                WebState::SetupJoining | WebState::Hotspot(HotspotReason::Setup)
            );
            self.parts
                .web
                .app_state(self.app.battery(), setup, self.app.lock_on());
            self.parts
                .web
                .tx_state(self.app.tx_status(), self.app.tx().queue().states());
        }
    }

    /// Battery first, then the view: the samples may change what the view shows.
    fn render(&mut self) {
        self.measure_battery();
        self.app.set_utc(self.wall_clock());
        let view = self.app.view();
        let label = if cfg!(any(feature = "trace", feature = "fieldlog")) {
            nota_core::fieldlog::view_name(&view)
        } else {
            String::new()
        };
        self.telemetry.shown(self.clock.now(), &view);
        let scene = nota_ui::view(&view);
        #[cfg(feature = "fieldlog")]
        nota_platform::fieldlog::stage(nota_core::fieldlog::Stage::Scene);
        let change = self.app.take_change();
        let settings = self.app.ui_settings();
        let replaced = self.parts.ui.show(
            scene,
            self.app.theme(),
            change,
            settings.refresh,
            settings.draw,
            label,
        );
        trace!(
            "            scene posted, replaced an unseen one: {replaced} ({} so far)",
            self.parts.ui.replaced()
        );
    }

    /// The UTC time of this draw for Home and Standby; none while the clock is not set.
    fn wall_clock(&self) -> Option<UnixSecs> {
        (self.app.clock() == ClockState::Set).then(|| UnixSecs::new(clock::system_secs()))
    }

    /// One measurement, handed to the application at once (it may ask for more effects, e.g. a
    /// stop at the cut-off or the end of web mode below its floor).
    fn measure_battery(&mut self) {
        let samples = match self.parts.battery.as_mut() {
            Some(battery) => battery.sample_mv(P_BAT_SAMPLES).unwrap_or_else(|e| {
                log::warn!("battery not measured: {e}");
                Vec::new()
            }),
            None => Vec::new(),
        };
        let now = self.clock.now();
        self.telemetry.battery(now, &samples, self.app.at_rest(now));
        let more = self.app.handle(now, Event::BatterySamples(samples));
        self.execute(more);
    }

    /// The sleep entry's reading: one ADC burst after the Standby
    /// frame is shown, on a wake that happens anyway, when the wake took no rest reading.
    /// `false` when a press cancelled the sleep meanwhile; a reading that draws something new
    /// waits for the panel again.
    fn measure_at_sleep_entry(&mut self) -> bool {
        self.measure_battery();
        if self.sleep_cancelled {
            return false;
        }
        self.settle(Instant::now() + SLEEP_PANEL_WAIT)
    }

    /// An answer that comes back through the event channel, like a worker's.
    fn post(&self, event: Event) {
        if self.parts.events.try_send(event).is_err() {
            log::error!("answer not delivered: the event channel is full");
        }
    }

    /// A command for the `net` thread; the boot sync joins the saved networks, which only this
    /// thread may read from the settings.
    fn net(&mut self, cmd: NetCmd) {
        if matches!(cmd, NetCmd::StartHome { .. } | NetCmd::StartHotspot { .. }) {
            self.begin_web_session();
        }
        if matches!(
            cmd,
            NetCmd::StartHome { .. } | NetCmd::StartHotspot { .. } | NetCmd::OpenWeb
        ) {
            self.load_auth();
            self.load_setup_done();
            self.load_crashes();
            self.first_run_facts();
        }
        if matches!(cmd, NetCmd::CloseWeb | NetCmd::Stop) {
            self.store_token_uses();
        }
        let msg = match cmd {
            NetCmd::SyncClock => Msg::Sync(self.parts.settings.networks().unwrap_or_else(|e| {
                log::error!("saved networks not read: {e}");
                Networks::new()
            })),
            other => Msg::Cmd(other),
        };
        self.parts.net.send(msg);
    }

    /// Web mode starts: the idle time counts from now and the page's settings view is read from
    /// the settings (the networks' names only, never a password).
    fn begin_web_session(&mut self) {
        self.telemetry.web_requests(&self.parts.web);
        let (names, zone) = self.stored_view();
        self.parts.web.session_started(names, zone);
        self.device_stored();
    }

    /// The server is about to start: the page password and the API tokens are read from the
    /// settings into the page's RAM copy. An absent key is no password; a key that
    /// cannot be read or is damaged keeps the page closed, with no token valid (fail closed).
    fn load_auth(&mut self) {
        let password = match self.parts.settings.password() {
            Ok(password) => password,
            Err(e) => {
                log::error!("page password not read, the page stays closed: {e}");
                self.parts.web.auth_unreadable();
                return;
            }
        };
        let tokens = self.parts.settings.api_tokens().unwrap_or_else(|e| {
            log::error!("api tokens not read: {e}");
            Tokens::new()
        });
        self.parts.web.auth_loaded(password, tokens);
    }

    /// The server is about to start: the first setup's mark (`setup.done`) is read into
    /// the page's RAM copy. A key that cannot be read counts as not done; the page then writes it
    /// again once the password and the zone are there.
    fn load_setup_done(&mut self) {
        let done = self.parts.settings.setup_done().unwrap_or_else(|e| {
            log::error!("setup.done not read: {e}");
            false
        });
        self.parts.web.setup_loaded(done);
    }

    /// The server is about to start: the crash records' bytes (`crash.rec`, never decoded here) and whether a core dump is kept go to the page's
    /// RAM copy. A key that cannot be read is no records.
    fn load_crashes(&mut self) {
        let blob = self.parts.settings.crash_blob().unwrap_or_else(|e| {
            log::error!("crash.rec not read: {e}");
            None
        });
        self.parts
            .web
            .crashes_loaded(blob, nota_platform::crashcap::core_dump_kept());
    }

    /// The application's copy of the first setup's facts (the password, the zone, the mark): at the start and at every web session's start,
    /// after that the page's own writes keep it current. A key that cannot be read counts as absent.
    fn first_run_facts(&mut self) {
        let facts = Facts {
            password: matches!(self.parts.settings.password(), Ok(Some(_))),
            zone: matches!(self.parts.settings.zone(), Ok(Some(_))),
            done: self.parts.settings.setup_done().unwrap_or(false),
            ..Facts::default()
        };
        self.app.set_first_run(facts);
    }

    /// `Effect::Lock`: the counter and the removal are written here and answered at once; the compare and the making of a
    /// lock run on a worker (`devlock`) and answer through the event channel.
    fn lock(&mut self, cmd: LockCmd) {
        let answer = match cmd {
            LockCmd::Write(writes) => {
                Some(LockEvent::Written(self.parts.settings.write_lock(&writes)))
            }
            LockCmd::Verify(check) => devlock::verify(&self.parts.events, *check),
            LockCmd::Make(setup) => devlock::make(&self.parts.events, *setup),
            LockCmd::Remove => Some(LockEvent::Removed(self.parts.settings.remove_lock())),
        };
        if let Some(LockEvent::Written(Err(e)) | LockEvent::Removed(Err(e))) = &answer {
            log::error!("lock: not stored: {e}");
        }
        if let Some(answer) = answer {
            self.handle(Event::Lock(answer));
        }
    }

    /// A lock the worker made is stored here, before the application hears of it: the answer is `Made(Ok)` only when the keys are in flash.
    fn lock_made_stored(&mut self, event: Event) -> Event {
        let Event::Lock(LockEvent::Made(Ok(record))) = event else {
            return event;
        };
        let stored = self.parts.settings.store_lock(&record);
        if let Err(e) = &stored {
            log::error!("lock: the new lock was not stored: {e}");
        }
        Event::Lock(LockEvent::Made(stored.map(|()| record)))
    }

    /// The server stops: the tokens' *last used* times, kept in RAM while it ran, are stored in
    /// one write if any token was used (never per request).
    fn store_token_uses(&mut self) {
        let Some(tokens) = self.parts.web.auth_unsaved() else {
            return;
        };
        if let Err(e) = self.parts.settings.set_api_tokens(&tokens) {
            log::error!("api token times not stored: {e}");
        }
    }

    /// A device setting was written, or a web session starts (changes made on the Settings screen
    /// since the last session are in the store, not on the board): the page's device block is
    /// read again.
    fn device_stored(&mut self) {
        let ui = self.parts.settings.ui_settings().unwrap_or_else(|e| {
            log::error!("device settings not read: {e}");
            UiSettings::DEFAULT
        });
        let volume = VolumeLevel::from_stored(self.parts.settings.volume().unwrap_or_else(|e| {
            log::error!("saved volume not read: {e}");
            None
        }));
        self.parts.web.device_stored(ui, volume);
    }

    /// A write succeeded (before the application is told, so that the page that follows the
    /// answer shows it): the page's settings view is read again, and a new zone applies to the
    /// card's file stamps like at the boot.
    fn settings_stored(&mut self, zone: Option<ZoneName>) {
        if let Some(zone) = zone {
            if let Err(e) = set_timezone(zone.rule_text()) {
                log::error!("time zone not applied: {e}");
            }
        }
        let (names, zone) = self.stored_view();
        self.parts.web.settings_stored(names, zone);
    }

    fn stored_view(&mut self) -> (Vec<Ssid>, Option<ZoneName>) {
        let networks = self.parts.settings.networks().unwrap_or_else(|e| {
            log::error!("saved networks not read: {e}");
            Networks::new()
        });
        let zone = self.parts.settings.zone().unwrap_or_else(|e| {
            log::error!("saved zone not read: {e}");
            None
        });
        (networks.iter().map(|n| n.ssid.clone()).collect(), zone)
    }

    /// The clock from the browser: the chip first, then the system time the
    /// card stamps files with.
    fn set_clock(&self, utc: UnixSecs) -> Result<(), RtcError> {
        let mut rtc = PlatformRtc::new(&self.parts.bus).map_err(|e| {
            log::error!("clock chip not opened: {e}");
            RtcError::Bus
        })?;
        rtc.write_utc(utc)
            .inspect_err(|e| log::error!("clock chip not written: {e}"))?;
        clock::set_system_time(utc).map_err(|e| {
            log::error!("system time not set: {e}");
            RtcError::Bus
        })
    }

    /// A command for the `tx` thread. The key is read from the settings only when the command
    /// starts the thread, and goes into the service as a `Secret`.
    fn tx(&mut self, cmd: TxCmd) {
        if let TxCmd::Conn(order) = cmd {
            let target = self.conn_target(&order);
            return self.parts.tx.conn(order, target);
        }
        let session = self.app.tx().is_running();
        // The outlet's URL and token are read for each request, when it starts;
        // neither is logged.
        let target = matches!(
            cmd,
            TxCmd::Deliver(_) | TxCmd::Pull(_) | TxCmd::Test(_) | TxCmd::Audio(_)
        )
        .then(|| self.outlet_target())
        .flatten();
        let settings = &mut self.parts.settings;
        self.parts.tx.command(cmd, session, target, || {
            settings.api_key().unwrap_or_else(|e| {
                log::error!("API key not read: {e}");
                None
            })
        });
    }

    /// The row's settings and secret for a connector order that starts a conversation, read when the order is given (the
    /// application holds the settings, the encrypted NVS the secret); neither is logged. `None` for the orders that need
    /// none, and when the row is not connected or its secret cannot be read.
    fn conn_target(&mut self, order: &ConnOrder) -> Option<ConnTarget> {
        if matches!(order, ConnOrder::Next { .. } | ConnOrder::Close { .. }) {
            return None;
        }
        let slot = order.slot();
        if let ConnOrder::Redeem { .. } = order {
            return self.signing_target();
        }
        let settings = self.app.connection(slot)?.clone();
        let secret = self.parts.settings.conn_secret(slot).unwrap_or_else(|e| {
            log::error!("connection {} secret not read: {e}", slot.number());
            None
        });
        let layout = self
            .app
            .conn_state(slot)
            .map(|state| caldav::layout_of(slot, state))
            .unwrap_or_default();
        let zone_name = self.app.zone_name().to_owned();
        let registration = self.registration(settings.kind);
        let shares_account = slot == ConnSlot::Cal
            && self
                .app
                .connection(ConnSlot::Task)
                .is_some_and(|task| task.same_account);
        let state = matches!(settings.kind, ConnKind::Microsoft | ConnKind::Google)
            .then(|| self.app.conn_state(slot).cloned())
            .flatten();
        Some(ConnTarget {
            settings,
            secret,
            zone_name,
            layout,
            state,
            registration,
            shares_account,
            signing: None,
        })
    }

    /// The client an OAuth row renews with: the user's client id, Microsoft's tenant and Google's client secret, if one is stored.
    fn registration(&mut self, kind: ConnKind) -> Option<Registration> {
        if !kind.is_oauth() {
            return None;
        }
        let (client_id, tenant, redirect) = self.app.conn_registration(kind);
        let secret = (kind == ConnKind::Google)
            .then(|| {
                self.parts
                    .settings
                    .google_client_secret()
                    .unwrap_or_else(|e| {
                        log::error!("client secret not read: {e}");
                        None
                    })
            })
            .flatten();
        Some(Registration {
            kind,
            client_id,
            tenant,
            redirect,
            secret,
        })
    }

    /// The accepted code of the sign-in under way with the client's registration; the row it makes does not exist yet, so the
    /// settings are a placeholder the thread never keeps.
    fn signing_target(&mut self) -> Option<ConnTarget> {
        let kind = self.app.conn_sign().connect()?.kind;
        let google_secret = (kind == ConnKind::Google)
            .then(|| self.parts.settings.google_client_secret().ok().flatten())
            .flatten();
        // a repeat of the order finds the code on the thread already
        let signing = self.app.conn_signing(google_secret);
        Some(ConnTarget {
            settings: ConnSettings::new(kind, Epoch::drawn(1)),
            secret: None,
            zone_name: String::new(),
            layout: caldav::Layout::default(),
            state: None,
            registration: None,
            shares_account: false,
            signing,
        })
    }

    /// The URL and the token of the outlet, `None` when either is not there.
    fn outlet_target(&mut self) -> Option<OutletTarget> {
        let url = self.app.outlet().form.url.as_ref()?.as_str().to_string();
        let token = self.parts.settings.outlet_token().unwrap_or_else(|e| {
            log::error!("outlet token not read: {e}");
            None
        })?;
        Some(OutletTarget { url, token })
    }

    /// A command for the `org` thread. The key is read from the settings only when the command
    /// starts the thread (the first `Send` of a session) and goes into the clients as a `Secret`.
    fn org(&mut self, cmd: OrgCmd) {
        let settings = &mut self.parts.settings;
        self.parts.org.command(cmd, || {
            settings.api_key().unwrap_or_else(|e| {
                log::error!("API key not read: {e}");
                None
            })
        });
    }

    /// `Effect::SetAlarm`: the instant goes to the clock chip now, so that a restart
    /// keeps it, and is remembered for the sleep sequence, which writes it last.
    fn set_alarm(&mut self, at: Option<UnixSecs>) {
        self.alarm = at;
        let armed = self.write_alarm();
        log::info!("alarm: {at:?} {}", if armed { "set" } else { "not set" });
    }

    /// Writes the remembered alarm to the clock chip (`set_alarm` clears `AF` first, with the
    /// alarm interrupt off, then writes the fields and turns it on); `true` when the chip holds an
    /// alarm afterwards. An instant outside the chip's years, or a bus failure, leaves none and
    /// is logged (the reminder then waits for the next awake moment).
    fn write_alarm(&self) -> bool {
        let fields = self.alarm.and_then(|at| {
            let fields = UtcFields::from_instant(at);
            if fields.is_none() {
                log::error!("alarm: {} is outside the clock's years, none set", at.get());
            }
            fields
        });
        let mut rtc = match PlatformRtc::new(&self.parts.bus) {
            Ok(rtc) => rtc,
            Err(e) => {
                log::error!("alarm: clock chip not opened: {e}");
                return false;
            }
        };
        match rtc.set_alarm(fields) {
            Ok(()) => fields.is_some(),
            Err(e) => {
                log::error!("alarm: not written: {e}");
                false
            }
        }
    }

    /// An alarm wake leaves `AF` set and INT low (a button wake may too): the flag is cleared
    /// before the application starts, or the next sleep would refuse at its final guard. The
    /// reminder itself is found in the agenda, not in the flag.
    /// The update's state at start: the `upd.*` keys, A's version and B's. A version that does not parse leaves `UPDATE ›` out of the tree.
    fn set_update_state(&mut self, updater: Option<u32>) {
        let Ok(running) = Version::parse(FIRMWARE_VERSION) else {
            log::error!("update: A's version {FIRMWARE_VERSION} is no semantic version");
            return;
        };
        let state = UpdState::load(&mut self.parts.settings);
        self.app.set_update_state(state, running, updater);
    }

    /// Commits what the application's `Flow` changed. A write that fails is logged: the application goes on with what it knows
    /// (the next look finds the old `upd.look` and looks again, no loop).
    fn update_write(&mut self, writes: Vec<Write>) {
        for write in writes {
            if write.commit(&mut self.parts.settings).is_err() {
                log::warn!("update: {} was not stored", write.key().name());
            }
        }
    }

    /// A step of the trial: the files and the slot are the platform's, the effects that come back are executed here.
    fn update_trial(&mut self, step: TrialStep) {
        let fx = self.trial.step(&mut self.app, self.clock.now(), step);
        self.execute(fx);
    }

    /// The card file's check: the chip's trusted digests are read here (the settings are this thread's), the thread reads the card.
    fn update_scan(&mut self, job: ScanJob) {
        let trusted = crate::trust::trusted(&mut self.parts.settings)
            .inspect_err(|e| log::warn!("update: the trusted keys are unreadable: {e}"))
            .ok();
        self.parts.upd.scan(job, trusted);
    }

    /// The page's look at a CalDAV server: a connected row looks with its own password, which is read here (the settings are this
    /// thread's); a typed one came with the job.
    fn conn_probe(&mut self, job: Probe) {
        let own = if job.password.is_none() {
            self.parts
                .settings
                .conn_secret(job.slot)
                .inspect_err(|e| log::warn!("conn: the row's password is unreadable: {e}"))
                .ok()
                .flatten()
        } else {
            None
        };
        self.parts.probe.run(job, own);
    }

    /// The owner's install: the trusted digests are read here (the settings are this thread's), the thread does the rest.
    fn update_install(&mut self, job: InstallJob) {
        let trusted = crate::trust::trusted(&mut self.parts.settings)
            .inspect_err(|e| log::warn!("update: the trusted keys are unreadable: {e}"))
            .ok();
        self.parts.upd.install(job, trusted);
    }

    fn clear_alarm_flag_at_boot(&self) {
        let Ok(mut rtc) = PlatformRtc::new(&self.parts.bus) else {
            return;
        };
        match rtc.alarm_pending() {
            Ok(true) => {
                log::info!("alarm: flag set at the start, cleared");
                if let Err(e) = rtc.clear_alarm_flag() {
                    log::error!("alarm: flag not cleared: {e}");
                }
            }
            Ok(false) => {}
            Err(e) => log::error!("alarm: flag not read: {e}"),
        }
    }

    fn store(&self, cmd: StoreCmd) {
        if self.parts.store.send(cmd).is_err() {
            log::error!("store thread is gone");
        }
    }

    fn audio(&mut self, cmd: AudioCmd) {
        if matches!(cmd, AudioCmd::Stop) {
            self.stops_pending += 1;
        }
        let sent = match cmd {
            AudioCmd::StartCapture { id } => self.parts.stream.send(Job::Capture(id)).is_ok(),
            AudioCmd::StartPlayback { id, volume } => {
                self.parts.stream.send(Job::Play { id, volume }).is_ok()
            }
            other => self.parts.audio.send(Order::Command(other)).is_ok(),
        };
        if !sent {
            log::error!("audio or stream thread is gone: {cmd:?} not delivered");
        }
    }

    /// The sleep sequence (`nota_core::sleep::SEQUENCE`), run when the work step
    /// that asked for it is over. The Standby frame has been handed to the `ui` thread by then.
    /// Returns when the device stays awake; a successful sleep never returns.
    fn sleep(&mut self, reason: SleepReason) {
        let started = Instant::now();
        self.sleep_cancelled = false;
        let measure = std::mem::take(&mut self.sleep_measure);
        log::info!("sleep ({reason:?}): sequence starts");
        if power::button_a_held() {
            return self.sleep_refused(Step::CheckWakeButton);
        }
        if !self.settle(started + SLEEP_PANEL_WAIT) {
            log::info!(
                "sleep {:?}: a press cancelled the sleep",
                Step::StandbyFrame
            );
            return;
        }
        log::info!(
            "sleep {:?}: panel idle after {} ms",
            Step::StandbyFrame,
            started.elapsed().as_millis()
        );
        if power::button_a_held() {
            return self.sleep_refused(Step::CheckWakeButton);
        }
        if measure && !self.measure_at_sleep_entry() {
            log::info!("sleep: a press cancelled the sleep at the battery reading");
            return;
        }
        self.telemetry.sleep(self.clock.now(), reason, self.alarm);
        self.telemetry.session_end(
            self.clock.now(),
            self.parts.battery.as_mut(),
            &self.parts.web,
            self.app.battery().shown_percent(),
        );
        self.unmount_card();
        // A record wake whose capture never came still holds the codec open for its ring.
        if self.parts.audio.send(Order::Release).is_err() {
            log::error!("audio thread is gone: the ring is not released");
        }
        if !self.audio_is_closed() {
            log::error!(
                "sleep {:?}: the audio is still open",
                Step::VerifyAudioClosed
            );
            return self.sleep_aborted_after_unmount();
        }
        log::info!(
            "sleep {:?}: card closed, audio rail off, {} ms since the request",
            Step::VerifyAudioClosed,
            started.elapsed().as_millis()
        );
        // The alarm is the last thing written to the chip, its flag cleared first.
        let armed = self.write_alarm();
        rtc_mem::set_alarm_armed(armed);
        rtc_mem::set_hello(reason == SleepReason::Hello);
        rtc_mem::set_bat_shown(self.app.shown_level().retain());
        self.telemetry
            .alarm_left(self.alarm.filter(|_| armed), self.alarm);
        let Some(power) = self.parts.power.as_mut() else {
            log::error!("sleep: no power object, the device stays awake");
            return self.sleep_aborted_after_unmount();
        };
        power.set_alarm_armed(armed);
        match power.enter_deep_sleep() {
            SleepOutcome::Refused => log::error!("sleep refused at the last check"),
            SleepOutcome::Resumed => log::error!("deep sleep returned"),
        }
        // The pins were parked and the buses closed: the quickest way back to a working device
        // is a restart (the latch survives it; the wake press is consumed at the boot).
        log::error!("restarting after a refusal that came after the card was closed");
        self.telemetry.restart_after_refusal();
        power::restart();
    }

    /// The wake button is down: the device stays awake and the application tries again later.
    fn sleep_refused(&mut self, step: Step) {
        log::info!("sleep {step:?}: the wake button is down, refused");
        self.handle(Event::SleepRefused);
    }

    /// The card was closed and the sleep must not go on (nothing was parked yet): mount it again.
    fn sleep_aborted_after_unmount(&mut self) {
        #[cfg(feature = "fieldlog")]
        self.telemetry.sleep_aborted();
        self.store(StoreCmd::Mount);
        self.handle(Event::SleepRefused);
    }

    /// Waits until the `ui` thread is done with every scene and every `Stop` was answered, and
    /// handles the events that arrive meanwhile (a press must cancel the sleep). `false` when a
    /// press cancelled it. A wait that runs out is logged and the sleep goes on.
    fn settle(&mut self, deadline: Instant) -> bool {
        loop {
            while let Ok(event) = self.inbox.try_recv() {
                self.handle(event);
                if self.sleep_cancelled {
                    return false;
                }
            }
            // The product never sleeps with the panel's analog supply on; a
            // scene handled meanwhile takes the request back, so it is made again.
            self.parts.ui.end_hold();
            let panel_idle = self.parts.ui.is_settled() && !self.parts.ui.is_held();
            if panel_idle && self.stops_pending == 0 {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::error!(
                    "sleep {:?}: gave up waiting (panel idle {}, stops pending {})",
                    Step::StandbyFrame,
                    panel_idle,
                    self.stops_pending
                );
                return true;
            }
            // The end of the panel's hold sends no event: look again soon.
            match self.inbox.recv_timeout(left.min(SETTLE_POLL)) {
                Ok(event) => {
                    self.handle(event);
                    if self.sleep_cancelled {
                        return false;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }

    /// `Effect::Reset`: the card is closed, the request goes
    /// to the settings storage, and the chip restarts after `K_RESET_GRACE` (a page's answer was
    /// queued before this effect and needs the time to leave). The erasing is the next boot's,
    /// before any thread runs. If the request cannot be written the restart still happens, and
    /// the device simply starts as before: the user asks again. Never returns.
    fn reset(&mut self, scope: ResetScope) -> ! {
        self.unmount_card();
        match self.parts.settings.set_reset_request(scope) {
            Ok(()) => log::warn!("reset: requested, restarting"),
            Err(e) => log::error!("reset: the request was not stored: {e}"),
        }
        // A fast session's analog supply is ended in the grace, not cut by the restart.
        self.parts.ui.end_hold();
        std::thread::sleep(Duration::from_millis(K_RESET_GRACE.get()));
        power::restart()
    }

    /// `Effect::Reset(Download)`: the card is closed, the download-mode
    /// screen (drawn by the `Render` before this effect) is waited for, and the chip restarts
    /// into the ROM's download mode; nothing is written to the settings or erased, and the power
    /// cycle or reset that follows the flasher brings the app back. Never returns.
    fn download_mode(&mut self) -> ! {
        self.unmount_card();
        let deadline = Instant::now() + SLEEP_PANEL_WAIT;
        loop {
            self.parts.ui.end_hold();
            if self.parts.ui.is_settled() && !self.parts.ui.is_held() {
                break;
            }
            if Instant::now() >= deadline {
                log::error!("download mode: the panel was not idle in time, restarting anyway");
                break;
            }
            std::thread::sleep(SETTLE_POLL);
        }
        log::warn!("download mode: restarting");
        std::thread::sleep(Duration::from_millis(K_RESET_GRACE.get()));
        power::restart_into_download()
    }

    /// `Effect::Drive`: the order goes to the `store` thread, which owns the card; its answer comes back as an `Event::Drive`. A
    /// thread that is gone answers for itself, so the application is never left waiting.
    fn drive(&mut self, cmd: DriveCmd) {
        if let DriveCmd::Stop(end) = cmd {
            self.drive_end = Some(end);
        }
        if self.parts.store.drive(cmd).is_ok() {
            return;
        }
        log::error!("usb drive: the store thread is gone");
        self.drive_end = None;
        self.handle(Event::Drive(match cmd {
            DriveCmd::Start => DriveEvent::Started(DriveStart::Refused(Mount::Failed)),
            DriveCmd::Stop(_) => DriveEvent::Stopped(Mount::Failed),
        }));
    }

    /// The card is back from the computer: the watch learns how the drive ended and decides whether to wait for a computer again.
    fn drive_stopped(&mut self) {
        if let (Some(watch), Some(end)) = (&self.parts.drive, self.drive_end.take()) {
            watch.drive_over(end);
        }
    }

    /// `Effect::Reset(Password)`: `pwh` and `apitok` are erased and the
    /// page's RAM copy follows, which also ends every login and opens a page that was closed by an
    /// unreadable `pwh`. Nothing else is touched and the device does not restart. A write that
    /// fails leaves the RAM copy as it was; the user asks again.
    fn reset_password(&mut self) {
        match self.parts.settings.apply(SettingsChange::RemovePassword) {
            Ok(()) => {
                log::warn!("reset: page password and API tokens erased");
                self.parts.web.auth_loaded(None, Tokens::new());
            }
            Err(e) => log::error!("reset: the page password was not erased: {e}"),
        }
    }

    /// Step `UnmountCard`: the `store` thread closes the card (and any reader it still holds) and
    /// says so. A card that does not answer in time is left mounted: nothing is being written.
    fn unmount_card(&mut self) {
        while self.parts.unmounted.try_recv().is_ok() {}
        self.store(StoreCmd::Unmount);
        match self.parts.unmounted.recv_timeout(SLEEP_UNMOUNT_WAIT) {
            Ok(()) => {}
            Err(_) => log::error!("sleep {:?}: the card did not answer", Step::UnmountCard),
        }
    }

    /// Step `VerifyAudioClosed`: the audio rail is off once the codec is closed (the amplifier
    /// follows it). The audio thread closes it before it answers `Stopped`; a tone
    /// that is still playing gets a moment.
    fn audio_is_closed(&self) -> bool {
        let started = Instant::now();
        loop {
            if power::pad_level(PIN_AUDIO_RAIL) == AUDIO_RAIL_OFF_LEVEL {
                return true;
            }
            if started.elapsed() >= SLEEP_AUDIO_WAIT {
                return false;
            }
            thread::sleep(SLEEP_AUDIO_STEP);
        }
    }

    fn note_stack(&self) {
        trace!(
            "            app stack never below {} B free",
            sysinfo::current_task().stack_min_free
        );
    }
}

/// What transcription needs at the boot: the three settings and the join cool-down that
/// survived the deep sleep. The key is only asked for, not kept.
fn tx_boot(settings: &mut PlatformSettings) -> TxBoot {
    TxBoot {
        transcribe: settings.transcribe().unwrap_or_else(|e| {
            log::error!("TRANSCRIBE not read: {e}");
            false
        }),
        key_set: settings.api_key().ok().flatten().is_some(),
        problem: settings.tx_problem().ok().flatten(),
        cooldown_until: rtc_mem::tx_cooldown_until(),
    }
}

/// A short text for the trace: the list events carry up to a thousand ids.
fn describe_event(event: &Event) -> String {
    match event {
        Event::Store(StoreEvent::ListLoaded { ids }) => {
            format!("Store(ListLoaded, {} ids)", ids.len())
        }
        Event::Store(StoreEvent::MetaLoaded { found, unusable }) => format!(
            "Store(MetaLoaded, {} found, {} unusable)",
            found.len(),
            unusable.len()
        ),
        Event::BatterySamples(samples) => format!("BatterySamples({} readings)", samples.len()),
        other => format!("{other:?}"),
    }
}

fn describe_effect(effect: &Effect) -> String {
    match effect {
        Effect::Store(StoreCmd::Fetch(ids)) => format!("Store(Fetch, {} ids)", ids.len()),
        other => format!("{other:?}"),
    }
}
