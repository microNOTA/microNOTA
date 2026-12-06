// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The application state machine: one pure type, events
//! in, effects out.
//!
//! [`App::handle`] takes the time and one [`Event`] and returns the [`Effect`]s the executor
//! must run, in order. Nothing here reads a clock, a pin or the card; the executor passes the
//! time in and answers `Effect::Store`/`Effect::Audio` with `Event::Store`/`Event::Audio`, so
//! every behavior is tested on the host with virtual time.
//!
//! A press takes this way: the [`Classifier`] the application
//! owns turns the edges into a gesture (short, long or chord; no doubles); a toast on show is
//! dismissed by A short or any B, which then does nothing else; a gesture the screen has no
//! label for is dropped silently ([`nav::labels`]); the chords (long HOME, on Home SETTINGS;
//! short the next view or HOME, on Home web mode) and A long (BACK) act before the screen's own handler. Two rules keep a press from acting twice: a gesture whose press
//! began **before** the current screen was entered is dropped (the press that started or ended
//! something never acts in the next screen); and in a short transition (`Boot`,
//! `RecStarting`, `Stopping`, `PlayStarting`, `Deleting`, a list while it is loading, a playback
//! that is starting) gestures wait in a two-slot queue and are replayed once on the next stable
//! screen if they waited less than `K_DEFER_MAX_AGE`. During `TimeSync` gestures are
//! dropped: a replay would be stale after up to 20 s.
//!
//! The screen on show is [`Screen`]; the BACK path ([`Path`]) holds the places that lead to it.
//! A transition or an overlay screen (a recording, a dialog, a web screen) does not change the
//! path, so the place a recording was started from is still on top when it ends.

mod agenda;
mod agenda_nav;
mod agenda_views;
mod answer;
mod back;
mod capture;
mod card;
mod command;
mod conn_phase;
mod connect;
mod costs;
mod device;
mod dialog;
mod drive;
mod edit;
mod existing;
mod export;
mod first_run;
mod home;
mod import;
mod install;
mod last;
mod list;
mod lock;
mod look;
mod marquee;
mod memo_card;
mod org;
mod outlet;
mod page;
mod page_read;
mod playback;
mod reminder;
mod reset;
mod screens;
mod sending;
mod settings;
mod shown_level;
mod summary_scroll;
#[cfg(test)]
mod tests;
mod toast;
mod trial;
mod tutorial;
mod tx;
mod types;
mod undo;
mod unreadable;
mod usage;
mod views;
mod vocab;
mod web_mode;
mod zone;

use std::collections::VecDeque;

use crate::battery::shown::ShownLevel;
use crate::battery::{BatteryReading, Estimator};
use crate::gesture::{Button, Classifier, Gesture, GestureKind, Level, Recent, Target};
use crate::list::{ListModel, Select};
use crate::nav::{self, LabelState, Labels, Path, Place, Rail, RailMode};
use crate::organise::queue::OrgQueue;
use crate::organise::rounds::Organiser;
use crate::outlet::settings::OutletSettings;
use crate::params::{
    K_CARD_POLL, K_DEFER_MAX_AGE, P_DELETE_TIMEOUT, P_PLAY_STEP_MIN, P_RAIL_COLLAPSE, P_REC_TICK,
    P_TIMESYNC_TIMEOUT,
};
use crate::ports::TimeSyncError;
use crate::recording::RecordingId;
use crate::refresh::Change;
use crate::settings::{Networks, SettingsChange, Ssid, UiSettings, ZoneName};
use crate::sleep;
use crate::stats::LastStatus;
use crate::theme::Theme;
use crate::time::{ClockState, Millis, UnixSecs};
use crate::transcribe::preview::Excerpt;
use crate::transcribe::session::{Glyph, Sync as TxSession};
use crate::tz::TzRule;
use crate::usage::Prices;
use crate::view::{HomeStats, Mark, PlayState, Preview, Span, ToastKind};
use crate::vocab::Vocabulary;
use crate::volume::VolumeLevel;
use crate::web::{NetCmd, NetEvent, Ticket, WebMode};

pub use crate::nav::Screen;
pub use crate::sleep::SleepReason;
pub use agenda::{AgendaState, CommitError};
pub use answer::AnswerRefused;
pub use connect::{Applied, ConnApply};
pub use drive::{DriveCard, DriveCmd, DriveEvent, DriveMode, DriveStart, Mount};
pub use install::InstallBlock;
pub use look::{LookSeen, UpdateParts};
pub use reminder::ReminderShown;
pub use tx::{TxBoot, TxConfig};
pub use types::{
    AgendaFailure, AgendaStore, AudioCmd, AudioEvent, BootInfo, CaptureRefusal, CommandStore,
    Counted, DisplayEvent, Effect, Event, Fresh, ImagePayload, Known, LoadedAgenda, LockCmd,
    LockEvent, OrgCard, OrgEvent, OrgReply, OutletEvent, OutletStore, Payload, StatsStore,
    StoreCmd, StoreEvent, TrialStep, TxEvent, UndoStore, UpdateCmd, Wake,
};

/// Presses that may wait for the end of a transition.
const DEFER_SLOTS: usize = 2;

/// The time sync gives up by itself after `P_TIMESYNC_TIMEOUT`; this is the margin after which the
/// application stops waiting for its answer (the teardown of the radio took 1 s when measured).
const TIMESYNC_GRACE: Millis = Millis::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Deferred {
    gesture: Gesture,
    queued_at: Millis,
}

/// The deadlines the application can arm. Each is one-shot; the handler
/// re-arms the periodic ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// Idle sleep: the stored `SLEEP` time on a navigation screen, `P_SLEEP_PAUSED` on a paused
    /// memo detail, `K_SLEEP_RETRY` after a refused sleep.
    Idle,
    /// `P_TOAST`.
    Toast,
    /// A fifth of `P_TOAST`: one segment of the toast's countdown goes.
    ToastStep,
    /// `P_DELETE_TIMEOUT`.
    Dialog,
    /// `P_RAIL_COLLAPSE`, once per visit of a screen with a rail.
    RailCollapse,
    /// `K_SETTINGS_SETTLE` after the last change on the Settings screen: the write follows.
    SettingsSettle,
    /// `P_REC_TICK`.
    RecTick,
    /// `P_PLAY_STEP_MIN`: the player's step while a playback runs.
    PlayTick,
    /// `K_CARD_POLL`.
    CardPoll,
    /// The next step of the cursor row's sideways scroll.
    Marquee,
    /// The next line of the workbench summary's scroll: armed only while
    /// the idle sleep is, and never re-arming it.
    SummaryScroll,
    /// The safety net around the time sync.
    TimeSync,
    /// `lock::setup::SHOW`: the pattern's last press has been seen, the `LOCK` flow goes on.
    LockShow,
}

#[derive(Debug, Clone, Default)]
struct Timers {
    armed: Vec<(Timer, Millis)>,
}

impl Timers {
    fn set(&mut self, timer: Timer, at: Millis) {
        self.armed.retain(|&(t, _)| t != timer);
        self.armed.push((timer, at));
    }

    fn clear(&mut self) {
        self.armed.clear();
    }

    fn get(&self, timer: Timer) -> Option<Millis> {
        self.armed
            .iter()
            .find(|&&(t, _)| t == timer)
            .map(|&(_, at)| at)
    }

    fn remove(&mut self, timer: Timer) {
        self.armed.retain(|&(t, _)| t != timer);
    }

    fn earliest(&self) -> Option<Millis> {
        self.armed.iter().map(|&(_, at)| at).min()
    }

    /// The timers due at `now`, earliest first.
    fn due(&self, now: Millis) -> Vec<Timer> {
        let mut due: Vec<_> = self.armed.iter().filter(|&&(_, at)| at <= now).collect();
        crate::sorted::by_key(&mut due, |&&(_, at)| at);
        due.into_iter().map(|&(t, _)| t).collect()
    }
}

/// The toast on show. `then_sleep`: the device sleeps when it goes (a low battery
/// ended the recording).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Toast {
    kind: ToastKind,
    then_sleep: bool,
    /// The segments of the countdown still filled; `None` for a toast without a timeout.
    countdown: Option<u8>,
}

/// The whole application.
#[derive(Debug)]
pub struct App {
    classifier: Classifier,
    screen: Screen,
    /// The places that lead to the screen on show; transitions and overlays leave it alone.
    path: Path,
    /// When the current screen was entered; a gesture that began earlier is dropped.
    entered: Millis,
    deferred: Vec<Deferred>,
    timers: Timers,
    toast: Option<Toast>,
    /// The rail of the current visit: expanded on entering, slim `P_RAIL_COLLAPSE` later (or
    /// slim from the start with `RAIL` = `SLIM`).
    rail: Rail,
    /// The tutorial card on show.
    tutorial_card: usize,
    /// The tutorial is the first frame of this power-on: leaving it goes on to
    /// the setup screen or Home instead of back.
    first_boot_tutorial: bool,
    /// The screen the renderer was last given (`take_change`).
    drawn: Screen,
    clock: ClockState,
    /// The UTC time of the last draw, given by the executor; `None` while unknown.
    utc: Option<UnixSecs>,
    sync_allowed: bool,
    /// The saved home networks; empty = not set up.
    networks: Networks,
    /// The boot is a power-on, not a wake.
    power_on: bool,
    /// The start came from the chord on the hello screen: the first start of a
    /// new owner, which runs as a power-on does (the tutorial, then setup mode).
    hello_start: bool,
    supported: bool,
    tz: TzRule,
    volume: VolumeLevel,
    /// The gesture timings, the sleep time and the theme.
    ui: UiSettings,
    /// What the flash holds of the device settings, as far as this boot knows.
    stored_ui: UiSettings,
    stored_volume: VolumeLevel,
    /// The `TRANSCRIBE` value the flash holds.
    stored_transcribe: bool,
    /// `ORGANISE`: **on** until the settings say otherwise.
    organise: bool,
    /// The `ORGANISE` value the flash holds.
    stored_organise: bool,
    /// The outlet's settings as the flash holds them: they change only on the
    /// page, so the written value is the running one.
    outlet: OutletSettings,
    /// The prices the costs are computed with: changed only by the page.
    prices: Prices,
    /// The user's vocabulary list: changed only by the page and an import.
    vocab: Vocabulary,
    /// The master copy in memory and what the loads and appends keep.
    agenda: AgendaState,
    agenda_books: agenda::AgendaBooks,
    /// The organise states, rebuilt with every list once the agenda is loaded.
    org: OrgQueue,
    /// The organiser and what the application keeps beside it.
    organiser: Organiser,
    org_flow: org::OrgFlow,
    /// The outlet's derivation: the record just applied, the marks and the appends in flight.
    outlet_flow: outlet::OutletFlow,
    edit_flow: edit::EditFlow,
    /// The batches of reads being applied and their reports.
    conn_flow: connect::ConnFlow,
    /// The rows' settings and states and where the session's connector phase stands.
    conns: conn_phase::ConnPhase,
    /// The update's `Flow` and where a look stands.
    look: look::LookFlow,
    /// The owner's update: the question, the run and a kept part.
    install: install::InstallFlow,
    /// Turning card encryption on or off.
    card_switch: card::CardSwitch,
    trouble: unreadable::Trouble,
    /// Answer recordings: the one that starts, the ties on their way, the one that plays.
    answer_flow: answer::AnswerFlow,
    /// The alarm, the alert and the records of reminders.
    reminder: reminder::ReminderFlow,
    /// The device's zone name, the zone new dates are meant in.
    zone_name: &'static str,
    /// The saved zone; without one dates are meant in UTC and the device says so.
    saved_zone: Option<ZoneName>,
    /// The `zone.reread` the page may still undo (`zre`).
    zone_reread: Option<u32>,
    battery: Estimator,
    /// The level the screens show: rest readings only.
    shown_level: ShownLevel,
    /// The later of the wake and the last moment the radio, the speaker or the microphone was on.
    busy_since: Millis,
    /// A rest reading was taken in this wake.
    rest_read: bool,
    list: ListModel,
    /// `false` while the card is missing or unreadable.
    card_ok: bool,
    /// A `LoadList` is in flight; `load_select` is what it will select.
    pending_list: bool,
    /// A frame was presented since the start (`DisplayEvent::Done`): the wake path's load of the
    /// agenda no longer waits.
    frame_done: bool,
    load_select: Select,
    /// The capture the recording screens show.
    rec: Option<capture::Rec>,
    /// The boot is a wake with A held: the capture starts before anything else.
    record_wake: bool,
    /// The list has not been loaded in this boot (the wake went straight to the recording).
    list_stale: bool,
    /// The playback of the memo detail.
    play: Option<playback::Play>,
    /// The recording the open dialog asks about.
    dialog_subject: Option<RecordingId>,
    /// The recording that is being deleted from the device and whether its delete was sent.
    deleting: Option<(RecordingId, bool)>,
    /// A `Fetch` is in flight.
    fetching: bool,
    /// The time sync was started and has not answered; a later answer is ignored.
    sync_pending: bool,
    /// Visible rows still lack metadata: the list is not drawn before they arrive.
    awaiting_meta: bool,
    /// Web mode; its deadlines are its own, `enter` does not clear them.
    web: WebMode,
    /// A power-on in setup mode waits on the boot screen for the hotspot.
    setup_at_boot: bool,
    /// YES was pressed on the `USB FLASH` question: the panel shows `ViewModel::UsbFlash`
    /// until the board restarts; no press does anything meanwhile.
    download_going: bool,
    /// The network the joining screen names, `Some(None)` for "a saved network".
    joining: Option<Option<Ssid>>,
    /// The home network that was joined, for the `WIFI` row.
    joined: Option<Ssid>,
    /// The network a setup join is trying, for the failure toast.
    setup_join: Option<Ssid>,
    /// The deletes the store has not answered yet, oldest first (the device's and the page's).
    store_deletes: VecDeque<page::Deleter>,
    /// Writes sent to the executor and not yet answered, oldest first: the page's carry their
    /// ticket, the device's own (the Settings screen) do not.
    pending_settings: VecDeque<(Option<Ticket>, SettingsChange)>,
    /// A clock from the browser sent to the executor.
    pending_clock: Option<Ticket>,
    /// The sync of a home join runs; not the boot sync.
    web_sync_pending: bool,
    /// The Calendar's day, the task the cursor follows and the question dialog's subject.
    nav: agenda_nav::NavFlow,
    /// The sideways scroll of the cursor's cut row.
    marquee: marquee::Flow,
    /// The workbench summary's scroll.
    summary: summary_scroll::Flow,
    /// The memo screen's view, the transcript it holds and the pager.
    memo: memo_card::MemoFlow,
    /// The page of `SENDING ›` on show.
    sending_page: usize,
    /// The usage the `COSTS ›` card shows.
    costs: costs::CostsFlow,
    /// What `UPDATE ›`, `ABOUT ›` and their cards show; `None` keeps the row out of the tree.
    device: device::DeviceFlow,
    first_run: first_run::FirstRun,
    lock: lock::LockUi,
    /// The USB drive (`app/drive.rs`).
    drive: drive::DriveFlow,
    /// The sync session and the queue.
    tx: TxSession,
    /// The settings that decide whether a session may start.
    tx_cfg: TxConfig,
    /// The radio as the session and web mode share it (the arbiter).
    tx_radio: tx::TxRadio,
    /// A wake trigger waits for the first list.
    tx_wake_pending: bool,
    /// The boot (or the alarm wake turned into an ordinary one) may start a session for work found
    /// once the agenda is in memory: the boot repair queued a memo.
    tx_wake_ok: bool,
    /// A kept recording was queued: its session starts once the reloaded list has drawn Home.
    tx_recording_pending: bool,
    /// The clock was synced over the network since boot.
    clock_synced: bool,
    /// The time of the event being handled, for the places that have no `now` of their own.
    last_now: Millis,
    /// `P_TX_AWAKE_MAX` after the idle time first ran out under a running session; its own field because entering a screen clears the timers.
    tx_awake_at: Option<Millis>,
    /// A key check of the page is out (`TxCmd::CheckKey` sent, `TxEvent::KeyCheck` not yet heard).
    tx_checking: bool,
    /// The UTC time given with `set_utc` and the monotonic time it was given at: the session
    /// reads the time between two draws from it (the state lines' stamps).
    utc_ref: Option<(Millis, UnixSecs)>,
    /// The running session heard from the transcription service (its first answer stamps
    /// `sync.tx`); cleared when a session starts.
    tx_answered: bool,
    /// What `STATS.JSN` holds of the status view's last times and failures, as far as this boot
    /// knows: a session or web mode writes it when it ends and RAM says more.
    last_saved: LastStatus,
    /// The start of the transcript of the memo detail on show; empty when the
    /// file could not be read.
    tx_preview: Option<(RecordingId, Excerpt)>,
    /// The memo whose preview was asked for and has not come yet (asked once, not per opening).
    tx_preview_asked: Option<RecordingId>,
    /// The gestures the last step classified (the field log's timeline).
    last_gestures: Recent,
    /// The markers set so far (the `MARK` row of the `fieldlog` build).
    #[cfg(feature = "fieldlog")]
    marks: u8,
    /// What the last step noted for the field log.
    #[cfg(feature = "fieldlog")]
    field_notes: Vec<crate::fieldlog::Note>,
}

impl App {
    pub fn new(boot: BootInfo) -> App {
        let mut classifier = Classifier::new();
        classifier.set_timings(boot.ui_settings.hold);
        for &button in &boot.wake_press {
            classifier.seed_consumed(button);
        }
        App {
            classifier,
            screen: Screen::Boot,
            path: Path::new(),
            entered: Millis::ZERO,
            deferred: Vec::new(),
            timers: Timers::default(),
            toast: None,
            rail: Rail::None,
            tutorial_card: 0,
            first_boot_tutorial: false,
            drawn: Screen::Boot,
            clock: boot.clock,
            utc: None,
            sync_allowed: boot.sync_allowed,
            networks: boot.networks,
            power_on: boot.wake == Wake::PowerOn,
            hello_start: boot.wake == Wake::Hello,
            supported: boot.supported,
            tz: boot.tz,
            volume: boot.volume,
            ui: boot.ui_settings,
            stored_ui: boot.ui_settings,
            stored_volume: boot.volume,
            stored_transcribe: false,
            organise: true,
            stored_organise: true,
            outlet: OutletSettings::DEFAULT,
            prices: Prices::REFERENCE,
            vocab: Vocabulary::new(),
            agenda: AgendaState::Index(None),
            agenda_books: agenda::AgendaBooks::new(),
            org: OrgQueue::new(),
            organiser: Organiser::default(),
            org_flow: org::OrgFlow::default(),
            outlet_flow: outlet::OutletFlow::default(),
            edit_flow: edit::EditFlow::default(),
            conn_flow: connect::ConnFlow::default(),
            conns: conn_phase::ConnPhase::at_boot(boot.wake),
            look: look::LookFlow::default(),
            install: install::InstallFlow::default(),
            card_switch: card::CardSwitch::default(),
            trouble: unreadable::Trouble::default(),
            answer_flow: answer::AnswerFlow::default(),
            reminder: reminder::ReminderFlow::new(
                boot.wake == Wake::Alarm && boot.clock == ClockState::Set,
                boot.clock == ClockState::Set,
            ),
            zone_name: "UTC",
            saved_zone: None,
            zone_reread: None,
            battery: Estimator::new(),
            shown_level: ShownLevel::new(),
            busy_since: Millis::ZERO,
            rest_read: false,
            list: ListModel::new(),
            card_ok: true,
            pending_list: false,
            frame_done: false,
            load_select: Select::First,
            rec: None,
            record_wake: boot.wake == Wake::Record,
            list_stale: false,
            play: None,
            dialog_subject: None,
            deleting: None,
            fetching: false,
            sync_pending: false,
            awaiting_meta: false,
            web: WebMode::new(),
            setup_at_boot: false,
            download_going: false,
            joining: None,
            joined: None,
            setup_join: None,
            store_deletes: VecDeque::new(),
            pending_settings: VecDeque::new(),
            pending_clock: None,
            web_sync_pending: false,
            nav: agenda_nav::NavFlow::default(),
            marquee: marquee::Flow::default(),
            summary: summary_scroll::Flow::default(),
            memo: memo_card::MemoFlow::default(),
            sending_page: 0,
            costs: costs::CostsFlow::default(),
            device: device::DeviceFlow::default(),
            first_run: first_run::FirstRun::default(),
            lock: lock::LockUi::at_boot(&boot.wake_press),
            drive: drive::DriveFlow::default(),
            tx: TxSession::new(),
            tx_cfg: TxConfig::default(),
            tx_radio: tx::TxRadio::default(),
            tx_wake_pending: !matches!(boot.wake, Wake::Record | Wake::Alarm),
            tx_wake_ok: !matches!(boot.wake, Wake::Record | Wake::Alarm),
            tx_recording_pending: false,
            clock_synced: false,
            last_now: Millis::ZERO,
            tx_awake_at: None,
            tx_checking: false,
            utc_ref: None,
            tx_answered: false,
            last_saved: LastStatus::default(),
            tx_preview: None,
            tx_preview_asked: None,
            last_gestures: Recent::new(),
            #[cfg(feature = "fieldlog")]
            marks: 0,
            #[cfg(feature = "fieldlog")]
            field_notes: Vec::new(),
        }
    }

    /// The gestures the last `handle` step classified (usually none, at most
    /// [`Recent::MAX`]): the field log's timeline reads them.
    pub fn last_gestures(&self) -> &[Gesture] {
        self.last_gestures.as_slice()
    }

    /// What the last `handle` step noted for the field log: the queue changes and a refused
    /// commit. Read it right after `handle`, as the gestures.
    #[cfg(feature = "fieldlog")]
    pub fn field_notes(&self) -> &[crate::fieldlog::Note] {
        &self.field_notes
    }

    /// Moves the queues' changes of this step into the notes.
    #[cfg(feature = "fieldlog")]
    fn collect_queue_notes(&mut self) {
        use crate::fieldlog::{Note, Step};
        let tx = self.tx.take_queue_log().into_iter().map(|c| (Step::Tx, c));
        let org = self.org.take_log().into_iter().map(|c| (Step::Org, c));
        let notes: Vec<Note> = tx
            .chain(org)
            .map(|(step, (id, ev))| Note::Queue {
                step,
                memo: id.number(),
                ev,
            })
            .collect();
        self.field_notes.extend(notes);
        for (memo, resolutions) in self.organiser.take_dates() {
            let memo = memo.number();
            let dates = resolutions.into_iter().map(|res| Note::Date { memo, res });
            self.field_notes.extend(dates);
        }
    }

    /// The screen on show.
    pub fn screen(&self) -> Screen {
        self.screen.clone()
    }

    /// The BACK path: the places from Home to where the screen on show was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The rail of the current visit.
    pub fn rail(&self) -> Rail {
        self.rail
    }

    pub fn volume(&self) -> VolumeLevel {
        self.volume
    }

    pub fn clock(&self) -> ClockState {
        self.clock
    }

    /// The gesture timings, the sleep time and the theme as the device uses them now.
    pub fn ui_settings(&self) -> UiSettings {
        self.ui
    }

    /// The theme the renderer applies (`INVERT`).
    pub fn theme(&self) -> Theme {
        Theme {
            invert: self.ui.invert,
        }
    }

    /// The battery level the screens and the web page's status show.
    pub fn battery(&self) -> BatteryReading {
        self.shown_battery()
    }

    pub fn list(&self) -> &ListModel {
        &self.list
    }

    /// Web mode, for the executor's status and for checks.
    pub fn web(&self) -> &WebMode {
        &self.web
    }

    /// The toast on show, if any.
    pub fn toast(&self) -> Option<&ToastKind> {
        self.toast.as_ref().map(|toast| &toast.kind)
    }

    /// The UTC time of this draw (the executor reads it with the battery before it asks for the
    /// view): Home and Standby show the date and the clock from it.
    pub fn set_utc(&mut self, utc: Option<UnixSecs>) {
        self.set_utc_at(self.last_now, utc);
    }

    /// As [`App::set_utc`], the time given at `now`: the executor tells the application the time a
    /// clock sync has just set before the result reaches it, so the sync's stamp is that time and
    /// not the one of the last draw.
    pub fn set_utc_at(&mut self, now: Millis, utc: Option<UnixSecs>) {
        self.utc = utc;
        self.utc_ref = utc.map(|utc| (now, utc));
        self.reminder.utc_given();
    }

    /// What changed beyond the pixels since the last frame handed to the renderer, for
    /// `refresh::plan`: Home entered or the Standby frame asks for a full refresh whatever the
    /// count. The executor calls it when it draws the view. A transition
    /// that was never drawn counts as nothing: the picture is what the panel shows against what
    /// it will show.
    pub fn take_change(&mut self) -> Change {
        let change = Change {
            full: !same_picture(&self.drawn, &self.screen)
                && matches!(self.screen, Screen::Home | Screen::Standby | Screen::Hello),
        };
        self.drawn = self.screen.clone();
        change
    }

    /// The effects of starting up at `now` (`Boot` row).
    pub fn start(&mut self, now: Millis) -> Vec<Effect> {
        self.last_now = now;
        self.organiser.at(now, self.tx_clock(now).utc);
        let mut fx = Vec::new();
        if !self.supported {
            self.enter(now, Screen::Unsupported, &mut fx);
            fx.push(Effect::Render);
            fx.push(Effect::EnterDeepSleep(SleepReason::Unsupported));
        } else if self.hello_due() {
            self.enter(now, Screen::Hello, &mut fx);
            fx.push(Effect::Render);
            fx.push(Effect::EnterDeepSleep(SleepReason::Hello));
        } else if self.record_wake {
            self.start_capture_from_wake(now, &mut fx);
        } else if self.clock == ClockState::NotSet
            && self.sync_allowed
            && !self.networks.is_empty()
            && !self.battery_saver()
        {
            self.enter(now, Screen::TimeSync, &mut fx);
            self.sync_pending = true;
            self.show_toast(now, ToastKind::SettingClock, &mut fx);
            fx.push(Effect::Net(NetCmd::SyncClock));
        } else {
            if self.networks.is_empty() && self.first_start() && !self.locked() {
                self.start_setup_mode(now, &mut fx);
            }
            self.load_list(now, Select::First, &mut fx);
            if self.locked() && !self.reminder_holds() {
                // the lock screen at once: it does not wait for the list
                self.enter(now, Screen::Locked, &mut fx);
                fx.push(Effect::Render);
            }
        }
        let hello = self.screen == Screen::Hello;
        if self.supported
            && self.first_start()
            && !hello
            && !self.record_wake
            && !self.locked()
            && !self.ui.tutorial_seen
        {
            self.show_first_boot_tutorial(now, &mut fx);
        }
        coalesce_renders(&mut fx);
        fx
    }

    /// Somebody powered the device on, or started it from the hello screen: only then does a
    /// device that is not set up start setup mode.
    fn first_start(&self) -> bool {
        self.power_on || self.hello_start
    }

    /// A new owner's device at a power-on: no tutorial seen and no network saved, as after a reset
    /// of settings and on a board that never organised a memo. The hello screen
    /// is drawn once instead of Home and the board sleeps; no setup mode starts.
    fn hello_due(&self) -> bool {
        self.power_on && !self.ui.tutorial_seen && self.networks.is_empty() && !self.locked()
    }

    /// The short chord while the hello screen is still up and the device awake (the sleep has not
    /// begun, or was refused for the pressed button): the same first start the wake gate gives
    /// after a sleep, the tutorial first, setup mode behind it.
    fn start_from_hello(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.hello_start = true;
        fx.push(Effect::CancelSleep);
        self.start_setup_mode(now, fx);
        self.load_list(now, Select::First, fx);
        self.show_first_boot_tutorial(now, fx);
        coalesce_renders(fx);
    }

    /// The whole behavior: one event in, the effects to run out.
    pub fn handle(&mut self, now: Millis, event: Event) -> Vec<Effect> {
        self.last_now = now;
        self.organiser.at(now, self.tx_clock(now).utc);
        self.last_gestures.clear();
        #[cfg(feature = "fieldlog")]
        self.field_notes.clear();
        let busy_on_entry = self.busy_on_entry(&event);
        let mut fx = Vec::new();
        self.settle_summary(&mut fx);
        let before = (!matches!(event, Event::Meter(_))).then(|| self.shown());
        let session = self.tx.is_running();
        let look_due = self.look_due(now, session);
        self.tx.set_look(look_due);
        match event {
            Event::Level(..) if self.trial_pending() => {}
            Event::Level(button, level) => self.on_level(now, button, level, &mut fx),
            Event::Tick => self.on_tick(now, &mut fx),
            Event::BatterySamples(samples) => {
                self.battery_samples(now, &samples);
                self.warn_low_battery(&mut fx);
                self.check_cutoff(now, &mut fx);
                self.check_web_floor(now, &mut fx);
                self.tx_battery(now, &mut fx);
            }
            Event::Store(event) => self.on_store(now, event, &mut fx),
            Event::Display(DisplayEvent::Done) => {
                self.on_frame_done();
                self.trial_frame_done();
            }
            Event::Net(NetEvent::Sync(result)) if self.sync_pending => {
                self.on_time_sync(now, result, &mut fx);
            }
            Event::Net(NetEvent::Sync(result)) => self.on_sync_result(now, result, &mut fx),
            Event::Net(event) => self.on_net(now, event, &mut fx),
            Event::Tx(event) => self.on_tx_event(now, event, &mut fx),
            Event::Org(event) => self.on_org_event(now, event, &mut fx),
            Event::Web(event) => self.on_page(now, event, &mut fx),
            Event::SettingsWritten(written) => self.settings_written(now, written, &mut fx),
            Event::ClockWritten(written) => self.clock_written(now, written, &mut fx),
            Event::SleepRefused => self.on_sleep_refused(now, &mut fx),
            Event::Lock(event) => self.on_lock_event(now, event, &mut fx),
            Event::Update(event) => self.on_update_event(now, event, &mut fx),
            Event::Drive(event) => self.on_drive_event(now, event, &mut fx),
            Event::ConnProbe(probed) => self.conn_probed(now, *probed, &mut fx),
            Event::Meter(peak) => self.on_meter(peak),
            Event::Audio(event) => {
                self.on_capture_audio(now, event, &mut fx);
                self.on_playback_audio(now, &event, &mut fx);
            }
        }
        if let Some(before) = before {
            let after = self.shown();
            if before != after {
                self.draw_change(now, &before, &after, &mut fx);
            }
        }
        if !session && self.tx.is_running() {
            self.tx_answered = false;
            self.want_agenda();
        }
        self.answer_settle(now, &mut fx);
        self.settle_agenda(&mut fx);
        self.org_settle(now, &mut fx);
        self.outlet_gate(now, &mut fx);
        self.outlet_web_settle(now, &mut fx);
        self.edit_settle(now, &mut fx);
        self.conn_settle(now, &mut fx);
        self.conn_gate(now, &mut fx);
        self.reminder_settle(now, &mut fx);
        self.memo_settle(&mut fx);
        self.sending_settle();
        self.costs_settle();
        self.device_settle(now, &mut fx);
        self.install_settle(now, &mut fx);
        self.card_settle();
        self.trouble_settle(now, &mut fx);
        self.trial_settle(now, &mut fx);
        self.lock_settle();
        self.drive_settle(now, &mut fx);
        self.rail_settle(now, &mut fx);
        self.card_tables();
        self.nav_settle(now, &mut fx);
        self.marquee_settle(now, &mut fx);
        self.summary_settle(now, &mut fx);
        self.note_busy(now, busy_on_entry, &fx);
        #[cfg(feature = "fieldlog")]
        self.collect_queue_notes();
        coalesce_renders(&mut fx);
        fx
    }

    /// What a change of the application draws on its own, without a press or a deadline of the
    /// screen: the header glyph, the memo list's marks and the
    /// open detail's preview.
    fn shown(&self) -> Shown {
        let marks = (self.screen == Screen::Memos).then(|| {
            let rows = self.memos_view().rows;
            rows.into_iter().map(|row| (row.mark, row.title)).collect()
        });
        let home = (self.screen == Screen::Home).then(|| self.home_day());
        let preview = match &self.play {
            Some(play) if self.screen == Screen::MemoDetail => Some(self.tx_preview_of(play.id)),
            _ => None,
        };
        Shown {
            glyph: self.tx_glyph(),
            marks,
            preview,
            home,
        }
    }

    /// `after` differs from `before`: one partial to show it. A glyph change is left to the next
    /// draw when the screen has no header, or rides the capture's tick or the player's next
    /// segment. A `Render` already asked for in this step shows the new state too
    /// (the executor takes the view after the whole event) and keeps its place before the effects
    /// that follow it.
    fn draw_change(&mut self, now: Millis, before: &Shown, after: &Shown, fx: &mut Vec<Effect>) {
        let ticking =
            self.screen == Screen::Recording || self.timers.get(Timer::PlayTick).is_some();
        let headless = matches!(
            self.screen,
            Screen::Standby | Screen::Locked | Screen::Unsupported | Screen::Hello
        );
        let glyph = before.glyph != after.glyph && !headless && !ticking;
        let marks = before.marks.is_some() && after.marks.is_some() && before.marks != after.marks;
        // numbers that change on show are drawn; a strip that appears (no index on the card yet)
        // waits for the next draw, so that a first boot costs no refresh of its own
        let home = matches!((&before.home, &after.home), (Some(Some(a)), Some(Some(b))) if a != b);
        let preview =
            before.preview.is_some() && after.preview.is_some() && before.preview != after.preview;
        if (glyph || marks || preview || home) && !fx.contains(&Effect::Render) {
            self.render_if_ready(now, fx);
        }
    }

    /// The earliest time something must happen without an event: a debounce, hold or double
    /// deadline, or an armed timer. `None` while idle without timers.
    pub fn next_deadline(&self) -> Option<Millis> {
        [
            self.classifier.next_deadline(),
            self.timers.earliest(),
            self.web.next_deadline(),
            self.tx.next_deadline(),
            self.tx_awake_at,
            self.org_next_deadline(),
            self.outlet_delay_deadline(),
            self.conn_delay_deadline(),
            self.reminder.deadline(),
            self.lock_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    // --- screens ------------------------------------------------------------------------

    /// Makes `screen` current: clears the deadlines and the toast, arms the ones this screen
    /// owns, gives it a fresh rail, and replays the presses that waited for a stable screen.
    fn enter(&mut self, now: Millis, screen: Screen, fx: &mut Vec<Effect>) {
        self.enter_with(now, screen, true, fx);
    }

    /// As [`App::enter`]; `fresh_rail` false keeps the rail of the visit that goes on (a dialog
    /// opens over a screen and closes back to it).
    fn enter_with(&mut self, now: Millis, screen: Screen, fresh_rail: bool, fx: &mut Vec<Effect>) {
        // fail closed: with the lock closed only the screens of `open_while_locked` stand, any other lands on the lock screen
        let screen = if self.locked() && !lock::open_while_locked(&screen) {
            Screen::Locked
        } else {
            screen
        };
        if self.screen.is_settings() && !screen.is_settings() {
            self.flush_settings(fx);
        }
        if screen.needs_agenda() {
            self.want_agenda();
        }
        self.screen = screen;
        self.entered = now;
        self.timers.clear();
        self.toast = None;
        if fresh_rail {
            self.rail = rail_for(&self.screen, self.ui.rail);
        }
        self.arm_screen_timers(now);
        if self.screen == Screen::Locked {
            self.gate_enter(now, fx);
        }
        self.flush_deferred(now, fx);
    }

    /// Enters `screen` and draws it as soon as it can be.
    fn goto(&mut self, now: Millis, screen: Screen, fx: &mut Vec<Effect>) {
        self.enter(now, screen, fx);
        self.render_if_ready(now, fx);
    }

    /// The screen the path ends in: where BACK from a transition or an overlay lands.
    fn show_current(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let screen = self.path.current().screen.clone();
        self.goto(now, screen, fx);
    }

    /// Draws the screen unless it still waits for data (a loading list, a starting playback).
    fn render_if_ready(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !self.busy() {
            fx.push(Effect::Render);
            self.flush_deferred(now, fx);
        }
    }

    /// The deadlines of the screen just entered: the idle sleep, the card poll, the ticks, the
    /// dialog's timeout, the safety net of the time sync and the rail's collapse.
    fn arm_screen_timers(&mut self, now: Millis) {
        self.rearm_idle(now);
        match &self.screen {
            Screen::Home | Screen::Memos => {
                self.timers
                    .set(Timer::CardPoll, now.saturating_add(K_CARD_POLL));
            }
            Screen::Recording => self
                .timers
                .set(Timer::RecTick, now.saturating_add(P_REC_TICK)),
            Screen::Dialog { .. } => self
                .timers
                .set(Timer::Dialog, now.saturating_add(P_DELETE_TIMEOUT)),
            Screen::TimeSync => self.timers.set(
                Timer::TimeSync,
                now.saturating_add(P_TIMESYNC_TIMEOUT)
                    .saturating_add(TIMESYNC_GRACE),
            ),
            _ => {}
        }
        if self.play_state() == PlayState::Playing && self.screen == Screen::MemoDetail {
            self.timers
                .set(Timer::PlayTick, now.saturating_add(P_PLAY_STEP_MIN));
        }
        if self.rail == Rail::Expanded && self.rail_collapses() {
            self.timers
                .set(Timer::RailCollapse, now.saturating_add(P_RAIL_COLLAPSE));
        }
    }

    /// The playback state of the memo detail; `Stopped` where there is none.
    fn play_state(&self) -> PlayState {
        self.play.as_ref().map_or(PlayState::Stopped, |p| p.state)
    }

    /// Arms or removes the idle sleep for the screen and playback state on show.
    fn rearm_idle(&mut self, now: Millis) {
        match sleep::idle_period(
            &self.screen,
            self.play_state(),
            self.ui.sleep,
            self.web.is_on(),
        ) {
            Some(period) => self.timers.set(Timer::Idle, now.saturating_add(period)),
            None => self.timers.remove(Timer::Idle),
        }
    }

    /// Whether presses must wait: a short transition, a list that is loading, a playback that is
    /// starting.
    fn busy(&self) -> bool {
        let loading = match self.screen {
            Screen::Home | Screen::Menu => self.pending_list,
            Screen::Memos => self.pending_list || self.awaiting_meta,
            Screen::MemoDetail => self.card_loading(),
            Screen::Costs => self.costs_loading(),
            _ => false,
        };
        let starting = matches!(self.screen, Screen::MemoDetail | Screen::Question(_))
            && self.play.as_ref().is_some_and(|p| p.starting);
        is_transient(&self.screen) || loading || starting
    }

    /// The labels of the screen on show: what the rail draws and what the dispatch answers.
    pub fn labels(&self) -> Labels {
        if self.card_working() {
            return Labels::NONE;
        }
        nav::labels(&self.screen, &self.label_state())
    }

    fn label_state(&self) -> LabelState {
        let nav = self.nav_labels();
        LabelState {
            playing: self.play_state() == PlayState::Playing,
            list_empty: self.list_kind() != crate::view::MemosKind::Normal,
            settings_row: self.settings_row_kind(),
            detail_item: self.detail_item(),
            shortcuts: self.ui.shortcuts,
            action: nav.action,
            still: nav.still,
            alone: nav.alone,
            chord: nav.chord,
            card: self
                .card_place()
                .or_else(|| self.sending_place())
                .or_else(|| self.about_place()),
            start: self.update_start_label(),
            run: self.install_phase(),
            lock_form: self.lock_form_label(),
            plain_offer: self.plain_offer(),
        }
    }

    // --- presses ------------------------------------------------------------------------

    fn on_level(&mut self, now: Millis, button: Button, level: Level, fx: &mut Vec<Effect>) {
        if level.is_pressed() {
            if self.screen == Screen::Standby || self.gate_waiting() {
                self.cancel_sleep(now, fx);
            } else {
                self.touch(now);
            }
        }
        for gesture in self.classifier.level(now, button, level) {
            self.last_gestures.push(gesture);
            self.on_gesture(now, gesture, fx);
        }
        // after the gestures: the release that ends an entry must not also act on the options card it leads to
        self.lock_edge(now, button, level, fx);
    }

    /// Activity: re-arms the idle sleep.
    fn touch(&mut self, now: Millis) {
        let period = sleep::idle_period(
            &self.screen,
            self.play_state(),
            self.ui.sleep,
            self.web.is_on(),
        );
        if let Some(period) = period {
            self.timers.set(Timer::Idle, now.saturating_add(period));
        }
    }

    fn on_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if self.screen == Screen::TimeSync || gesture.pressed_at < self.entered {
            return;
        }
        if self.card_working() {
            return;
        }
        if self.busy() {
            self.defer(now, gesture);
            return;
        }
        self.act(now, gesture, fx);
    }

    fn defer(&mut self, now: Millis, gesture: Gesture) {
        if self.deferred.len() < DEFER_SLOTS {
            self.deferred.push(Deferred {
                gesture,
                queued_at: now,
            });
        }
    }

    /// Replays the waiting presses on a stable screen: once, and only the young ones.
    fn flush_deferred(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.deferred.is_empty() || self.busy() || self.screen == Screen::TimeSync {
            return;
        }
        for waiting in std::mem::take(&mut self.deferred) {
            let age = now.saturating_since(waiting.queued_at);
            if age < K_DEFER_MAX_AGE && !self.busy() && self.screen != Screen::TimeSync {
                self.act(now, waiting.gesture, fx);
            }
        }
    }

    /// A gesture that passed the gating, on the current stable screen.
    fn act(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        self.touch(now);
        self.marquee.press();
        self.summary.press();
        if self.screen == Screen::Locked {
            return self.gate_gesture(now, gesture, fx);
        }
        if self.screen == Screen::Drive {
            return self.drive_gesture(now, gesture, fx);
        }
        if self.toast.is_some() && dismisses_toast(&gesture) {
            self.dismiss_toast(now, fx);
            return;
        }
        if !self.is_labelled(&gesture) {
            return;
        }
        let back = nav::a_long_is_back(&self.screen, &self.label_state());
        match (gesture.target, gesture.kind) {
            (Target::Chord, kind) => self.chord(now, kind, fx),
            (Target::A, GestureKind::Long) if back => self.back(now, fx),
            _ => self.screen_gesture(now, gesture, fx),
        }
    }

    /// Whether the screen on show answers this gesture: the chords exist wherever
    /// they act, unlabelled.
    fn is_labelled(&self, gesture: &Gesture) -> bool {
        let labels = self.labels();
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => labels.a[0].is_some(),
            (Target::A, GestureKind::Long) => labels.a[1].is_some(),
            (Target::B, GestureKind::Short) => labels.b[0].is_some(),
            (Target::B, GestureKind::Long) => labels.b[1].is_some(),
            // a screen with views: the short chord switches them and says to which, HOME never
            // happens there
            (Target::Chord, GestureKind::Short) if nav::has_views(&self.screen) => {
                labels.chord.is_some()
            }
            (Target::Chord, _) => nav::chords_act(&self.screen),
        }
    }

    /// The per-screen handlers.
    fn screen_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        match self.screen.clone() {
            Screen::Home => self.home_gesture(now, gesture, fx),
            Screen::Joining => self.joining_gesture(now, gesture, fx),
            Screen::Menu => self.menu_gesture(now, gesture, fx),
            Screen::Memos => self.memos_gesture(now, gesture, fx),
            Screen::MemoDetail => self.detail_gesture(now, gesture, fx),
            Screen::Settings(_) => self.settings_gesture(now, gesture, fx),
            Screen::Tutorial => self.tutorial_gesture(now, gesture, fx),
            Screen::Sending => self.sending_gesture(gesture, fx),
            Screen::Update => self.update_gesture(gesture, fx),
            Screen::UpdateRun => self.install_gesture(now, gesture, fx),
            Screen::About => self.about_gesture(gesture, fx),
            Screen::CardNotReadable => self.trouble_gesture(now, gesture, fx),
            Screen::Lock => self.lock_gesture(now, gesture, fx),
            Screen::Tasks | Screen::ProjectTasks(_) => self.tasks_gesture(now, gesture, fx),
            Screen::Calendar => self.calendar_gesture(now, gesture, fx),
            Screen::Projects => self.projects_gesture(now, gesture, fx),
            Screen::Event(_) => self.event_gesture(now, gesture, fx),
            Screen::Questions => self.questions_gesture(now, gesture, fx),
            Screen::Question(_) => self.question_gesture(now, gesture, fx),
            Screen::Reminder { .. } => self.reminder_gesture(now, gesture, fx),
            Screen::Dialog { .. } => self.dialog_gesture(now, gesture, fx),
            Screen::Recording => self.recording_gesture(now, gesture, fx),
            Screen::Setup { kind, page } => self.setup_gesture(now, gesture, kind, page, fx),
            Screen::WebReady => self.ready_gesture(now, gesture, fx),
            _ => {}
        }
    }

    // --- the chords and BACK ---------------------------------------------------------------

    /// Long = HOME (on Home: SETTINGS); short = the next view where the screen has
    /// views (the Calendar; the event detail opens the Calendar at its date), else
    /// HOME (on Home: web mode).
    fn chord(&mut self, now: Millis, kind: GestureKind, fx: &mut Vec<Effect>) {
        match kind {
            GestureKind::Short => match self.screen {
                Screen::Home => self.web_combo(now, fx),
                Screen::Calendar => self.calendar_chord_press(fx),
                Screen::Tasks => self.tasks_chord_press(fx),
                Screen::MemoDetail => self.memo_chord_press(now, fx),
                Screen::Event(id) => self.event_chord_press(now, id, fx),
                Screen::Tutorial => self.leave_tutorial(now, true, fx),
                Screen::Hello => self.start_from_hello(now, fx),
                _ => self.go_home(now, fx),
            },
            GestureKind::Long => match self.screen {
                Screen::Home => self.open_settings(now, fx),
                Screen::Hello => {}
                Screen::Tutorial => self.leave_tutorial(now, true, fx),
                _ => self.go_home(now, fx),
            },
        }
    }

    /// HOME: Home shows and the path is forgotten (the long chord, the short one on a screen
    /// without views, the sleep, the end of web mode, a press on the joining screen). A web
    /// screen leaves with web mode running.
    fn go_home(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.leave_playback(fx);
        self.path.clear();
        self.goto(now, Screen::Home, fx);
    }

    /// SETTINGS, the long chord on Home: opens on top of Home; BACK returns there.
    /// A web screen over Settings (web mode started from the `WEB UI` row) shows the Settings
    /// place that is already on the path instead of pushing a second one.
    fn open_settings(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen.is_settings() {
            return;
        }
        self.stop_playback_audio(fx);
        if !self.path.current().screen.is_settings() {
            self.path.push(Place::new(Screen::SETTINGS));
        }
        self.show_current(now, fx);
    }

    /// BACK, A long: one level up, with the cursor of the place below where it was.
    /// The screens that are not on the path (setup, hotspot, joining, web ready) return to the
    /// place web mode was started from; the tutorial
    /// marks itself seen. Home never gets here (A long records there).
    fn back(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        match self.screen {
            Screen::Home => return,
            Screen::Tutorial => return self.leave_tutorial(now, false, fx),
            _ => {}
        }
        if self.calendar_back(fx) || (self.screen == Screen::MemoDetail && self.bench_up(fx)) {
            return;
        }
        if self.path.current().screen == self.screen {
            match self.path.pop() {
                None => return,
                Some(place) if place.screen == Screen::MemoDetail => self.leave_playback(fx),
                Some(place) if matches!(place.screen, Screen::Question(_)) => {
                    self.leave_question_playback(fx);
                }
                Some(_) => {}
            }
        }
        self.show_current(now, fx);
    }

    // --- time ---------------------------------------------------------------------------

    fn on_tick(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        for gesture in self.classifier.tick(now) {
            self.last_gestures.push(gesture);
            self.on_gesture(now, gesture, fx);
        }
        for timer in self.timers.due(now) {
            if self.timers.get(timer).is_some_and(|at| at <= now) {
                self.timers.remove(timer);
                self.fire(now, timer, fx);
            }
        }
        if self.web.next_deadline().is_some_and(|at| at <= now) {
            self.web_step(now, fx, |web| web.deadline(now));
        }
        self.lock_tick(now, fx);
        self.tx_deadline(now, fx);
        self.tx_awake_deadline(now, fx);
        self.reminder_tick(now);
    }

    fn fire(&mut self, now: Millis, timer: Timer, fx: &mut Vec<Effect>) {
        match timer {
            Timer::CardPoll if matches!(self.screen, Screen::Home | Screen::Memos) => {
                self.poll_card(now, fx);
            }
            Timer::RecTick if self.screen == Screen::Recording => self.rec_tick(now, fx),
            Timer::PlayTick if self.screen == Screen::MemoDetail => self.play_tick(now, fx),
            Timer::Idle => self.idle_timeout(now, fx),
            Timer::Dialog if matches!(self.screen, Screen::Dialog { .. }) => {
                self.cancel_dialog(now, fx);
            }
            Timer::Toast => self.toast_timeout(now, fx),
            Timer::ToastStep => self.toast_step(now, fx),
            Timer::RailCollapse => self.collapse_rail(now, fx),
            Timer::Marquee => self.marquee_step(now, fx),
            Timer::SummaryScroll => self.summary_step(now, fx),
            Timer::SettingsSettle => self.flush_settings(fx),
            Timer::LockShow if self.screen == Screen::Lock => self.lock_advance(now, fx),
            Timer::TimeSync => self.on_time_sync(now, Err(TimeSyncError::Timeout), fx),
            _ => {}
        }
    }

    /// The rail shrinks to the slim rail, in one partial refresh; it stays so
    /// while the screen is shown.
    fn collapse_rail(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.rail != Rail::Expanded {
            return;
        }
        self.rail = Rail::Slim;
        self.render_if_ready(now, fx);
    }

    /// The `RAIL` setting changed: the rail of the screen on show follows at once,
    /// the collapse timer with it.
    pub(super) fn apply_rail_mode(&mut self, now: Millis) {
        if self.rail == Rail::None {
            return;
        }
        self.rail = rail_for(&self.screen, self.ui.rail);
        self.timers.remove(Timer::RailCollapse);
        if self.rail == Rail::Expanded && self.rail_collapses() {
            self.timers
                .set(Timer::RailCollapse, now.saturating_add(P_RAIL_COLLAPSE));
        }
    }

    /// Runs at the end of every event: a screen whose labels give B no gesture (found from the
    /// label table) has the slim rail from its first frame and no collapse timer, in both `RAIL`
    /// modes. Like the collapse it stays so while the screen
    /// is shown; a screen that still waits for its data is judged when the data is there.
    fn rail_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.rail != Rail::Expanded
            || !self.rail_follows_labels()
            || self.labels().has_b()
            || self.card_keeps_rail()
        {
            return;
        }
        self.rail = Rail::Slim;
        self.timers.remove(Timer::RailCollapse);
        self.render_if_ready(now, fx);
    }

    /// Whether the labels of the screen on show decide its rail: not the transitions and the
    /// clock sync (no labels at all), not a dialog, which keeps the rail of the screen under
    /// it, and not a screen whose list or agenda is still on its way.
    fn rail_follows_labels(&self) -> bool {
        let waiting = self.busy() || (self.screen.needs_agenda() && self.agenda().is_none());
        !waiting && !matches!(self.screen, Screen::TimeSync | Screen::Dialog { .. })
    }

    /// Whether the screen on show collapses its rail with `RAIL` = `AUTO` (not Home, not the
    /// web screens that behave as Home).
    fn rail_collapses(&self) -> bool {
        !matches!(
            self.screen,
            Screen::Home | Screen::Joining | Screen::TimeSync
        )
    }

    /// The idle time ran out: the device sleeps. A playback that is
    /// open (paused) is closed first.
    fn idle_timeout(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.trial_pending() || self.card_working() {
            return;
        }
        if self.screen == Screen::Unsupported {
            fx.push(Effect::EnterDeepSleep(SleepReason::Unsupported));
            return;
        }
        if self.screen == Screen::Hello {
            fx.push(Effect::EnterDeepSleep(SleepReason::Hello));
            return;
        }
        if self.gate_waiting() {
            fx.push(Effect::EnterDeepSleep(SleepReason::Locked));
            return;
        }
        if !sleep::may_sleep(
            &self.screen,
            self.play_state(),
            self.ui.sleep,
            self.web.is_on(),
        ) {
            return;
        }
        if self.tx_stays_awake(now) {
            return;
        }
        if self.reminder_writing() {
            self.timers
                .set(Timer::Idle, now.saturating_add(sleep::retry_period()));
            return;
        }
        self.stop_playback_audio(fx);
        self.begin_sleep(now, SleepReason::Idle, fx);
    }
}

/// A short transition in which presses wait in the deferral queue.
const fn is_transient(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Boot
            | Screen::RecStarting
            | Screen::Stopping
            | Screen::PlayStarting
            | Screen::Deleting
    )
}

/// Whether two screens are the same picture: the recording screen is drawn from `RecStarting`
/// through `Stopping` without a new screen.
fn same_picture(a: &Screen, b: &Screen) -> bool {
    let recording = |s: &Screen| {
        matches!(
            s,
            Screen::RecStarting | Screen::Recording | Screen::Stopping
        )
    };
    a == b || (recording(a) && recording(b))
}

/// The rail a screen starts its visit with: none on the recording, the transitions and the
/// terminal screens; slim from the start with `RAIL` = `SLIM`.
fn rail_for(screen: &Screen, mode: RailMode) -> Rail {
    match screen {
        Screen::Boot
        | Screen::RecStarting
        | Screen::Recording
        | Screen::Stopping
        | Screen::Standby
        | Screen::Locked
        | Screen::Hello
        | Screen::Unsupported => Rail::None,
        // only A long acts: the slim rail from the first frame
        Screen::Sending
        | Screen::Costs
        | Screen::Update
        | Screen::UpdateRun
        | Screen::About
        | Screen::Drive
        | Screen::CardNotReadable
        | Screen::Lock => Rail::Slim,
        _ if mode == RailMode::Slim => Rail::Slim,
        _ => Rail::Expanded,
    }
}

/// A short A or any B with a toast up only dismisses it.
fn dismisses_toast(gesture: &Gesture) -> bool {
    matches!(
        (gesture.target, gesture.kind),
        (Target::A, GestureKind::Short) | (Target::B, _)
    )
}

/// What the application draws on its own accord, compared before and after an event.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    glyph: Glyph,
    /// The marks and titles of the memo list's rows while it is on show.
    marks: Option<Vec<(Mark, String)>>,
    /// Home's numbers and timeline while Home is on show.
    home: Option<Option<(HomeStats, Vec<Span>)>>,
    /// The transcript's start or the state in words while a memo detail is on show.
    preview: Option<Preview>,
}

/// The executor draws the view after the whole event was handled, so one `Render` is enough.
fn coalesce_renders(fx: &mut Vec<Effect>) {
    if let Some(last) = fx.iter().rposition(|e| *e == Effect::Render) {
        let mut at = 0;
        fx.retain(|e| {
            let keep = *e != Effect::Render || at == last;
            at += 1;
            keep
        });
    }
}
