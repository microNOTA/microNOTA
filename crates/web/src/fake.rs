// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A device on the host (feature `fake`): the page's tests and the dev server run against it.
//! Recordings are sine WAVs generated on the fly from their number, so a thousand of them take no
//! memory; the clock, the zone, the settings and the status are plain values the tests switch.

use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::io;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nota_core::auth::{ApiToken, AuthError, Scope};
use nota_core::battery::BatteryReading;
use nota_core::boot::ResetScope;
use nota_core::date::CivilDate;
use nota_core::params::{K_TX_PREVIEW_BYTES, P_SAMPLE_RATE, P_TX_BAT_MIN};
use nota_core::recording::{Meta, RecordingId, PCM_BYTES_PER_SEC, WAV_HEADER_LEN};
use nota_core::settings::sending::Stops;
use nota_core::settings::Invalid;
use nota_core::settings::{
    KeyState, NetworkInput, Networks, Secret, SettingsChange, Ssid, UiSettings, WifiPass, ZoneName,
};
use nota_core::stats::LastTimes;
use nota_core::time::{LocalTime, Millis, UnixSecs};
use nota_core::transcribe::answer::{Class, Problem};
use nota_core::transcribe::queue::PerState;
use nota_core::transcribe::session::{LastFailure, SkipReason};
use nota_core::transcribe::state::MemoState;
use nota_core::tz::unix_from_civil;
use nota_core::usage::Prices;
use nota_core::vocab::{VocabEdit, VocabRefused, Vocabulary};
use nota_core::volume::VolumeLevel;
use nota_core::wav;
use nota_core::web::{ApInfo, WebReply};

use nota_core::agenda::edit::{Edit, TaskForm};
use nota_core::agenda::model::{ChangeId, EventId, ProjectId, TaskId};

use nota_core::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};

use crate::backend::{
    ApiEvents, ApiPage, ApiTasks, BackendError, CardSpace, EditOutcome, EventDetail, IsoWeek,
    JoinProgress, KeyCheck, KeyCheckResult, ListPage, MemoFilter, MemoOrg, MemoTx, MonthView,
    NetworkMode, OpenError, OrgStatus, ProjectCard, ProjectEdit, RecordingBody, RowMark, RowOrg,
    SeriesRule, SettingsSummary, SettingsView, Status, TagChip, TagEdit, TaskChoices, TaskDetail,
    TaskFilter, TaskPage, Transcript, TxStatus, WebBackend, WeekView, YearMonth,
};
use crate::backend::{Checked, ExistingView, Kept, PreviewError};
use crate::http::ReadAt;

mod api;
mod auth;
mod calendar;
mod card_crypt;
mod conn;
mod crash;
mod export;
mod import;
mod keys;
mod organise;
mod outlet;
mod update;
use api::ApiFake;
use auth::AuthFake;
use calendar::CalFake;
use card_crypt::CardFake;
use conn::ConnFake;
pub use conn::ConnOp;
use crash::CrashFake;
use import::ImportFake;
use keys::KeysFake;
use organise::OrgFake;
use outlet::OutletFake;
pub use outlet::OutletOp;
use update::UpdateFake;
mod projects;
use projects::ProjectFake;
mod tasks;
pub use tasks::blank_task;
use tasks::TaskFake;
mod questions;
use nota_core::agenda::model::QuestionId;
use questions::QuestionFake;

use crate::backend::WaitingQuestion;

fn first_network(ssid: &Ssid, pass: WifiPass) -> Networks {
    let mut networks = Networks::new();
    if let Ok(input) = NetworkInput::parse(ssid.as_str(), pass.expose()) {
        // A new list has room for one.
        let _ = networks.save(input);
    }
    networks
}

/// The saved home network of a new fake.
pub const FAKE_SSID: &str = "HomeNet";
/// Its password: a test searches every response for it.
pub const FAKE_PASS: &str = "correct-horse-battery";
/// The zone of a new fake.
pub const FAKE_ZONE: &str = "Europe/Berlin";
/// Recordings up to this number have no date (the clock was not set).
pub const UNDATED: u32 = 2;
/// Polls of the join progress a setup join stays `Joining` before its outcome shows.
pub const JOIN_POLLS: u8 = 2;

const CARD_TOTAL: u64 = 8_000_000_000;
const HOME_ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 50);
const AMPLITUDE: f64 = 6000.0;
/// Seconds between two fake recordings.
const SPACING: i64 = 5521;

/// A fake device. Clones share it.
#[derive(Debug, Clone)]
pub struct FakeBackend {
    state: Arc<Mutex<State>>,
    /// The password and the tokens: the real cell over a fake write.
    auth: Arc<AuthFake>,
    /// The agenda the device API reads.
    api: Arc<ApiFake>,
    /// The kept import plan.
    import: Arc<ImportFake>,
    /// The card switch.
    card: Arc<CardFake>,
    /// The crash records.
    crash: Arc<CrashFake>,
    /// The updates the page shows and starts.
    update: Arc<UpdateFake>,
    /// The signing keys the page shows and the owner's.
    keys: Arc<KeysFake>,
    /// How often the page asked for the settings menu's summary.
    summary_reads: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct State {
    /// Present recordings, ascending.
    ids: Vec<RecordingId>,
    newest_at: UnixSecs,
    newest: u32,
    playing: Option<RecordingId>,
    capturing: Option<RecordingId>,
    delete_fails: bool,
    change_fails: bool,
    networks: Networks,
    zone: Option<ZoneName>,
    /// The stored `setup.done`.
    setup_done: bool,
    joined: Option<Ssid>,
    setup: bool,
    /// The hotspot, password included (a test searches every response for it).
    ap: Option<ApInfo>,
    clock: Option<UnixSecs>,
    join: JoinProgress,
    /// What a setup join ends in, and the polls of the progress left until then.
    join_outcome: JoinProgress,
    join_polls: u8,
    battery: BatteryReading,
    card: bool,
    mode: NetworkMode,
    addr: Ipv4Addr,
    host: Option<String>,
    /// The device settings the page changes.
    ui: UiSettings,
    volume: VolumeLevel,
    last: LastTimes,
    /// The device lock the page shows (`None`: no row).
    lock: Option<bool>,
    /// Open readers and their revoke flags.
    open: Vec<(RecordingId, Arc<AtomicBool>)>,
    /// What the device knows of the memos' transcription; a memo not in the map is *not queued*.
    tx: BTreeMap<RecordingId, MemoTx>,
    /// `TRANSCRIBE`, the saved key and the pending service problem.
    tx_on: bool,
    key: Option<Secret<String>>,
    tx_problem: Option<Problem>,
    /// The rest of the transcription status, as the tests set it.
    tx_report: TxReport,
    /// Forces the answer of *transcribe* and *transcribe all* (the application's other replies).
    tx_reply: Option<WebReply>,
    key_check: KeyCheck,
    /// What the next key check ends in, and the polls left until then.
    key_outcome: KeyCheckResult,
    key_polls: u8,
    /// The scope of the last reset the page asked for.
    reset: Option<ResetScope>,
    /// The items the page's zone undo would put back, and the undos it asked for.
    zone_moved: u32,
    zone_undos: u32,
    /// The organising: results, states and the answer recordings.
    org: OrgFake,
    /// The agenda behind the calendar and the edits.
    cal: CalFake,
    /// The tasks and the projects and tags their form offers.
    tasks: TaskFake,
    /// The waiting questions and what reached the device.
    questions: QuestionFake,
    /// The projects and tags.
    projects: ProjectFake,
    /// Password and token writes that reached `change`.
    auth_writes: u32,
    /// The outlet's settings, token and outbox.
    outlet: OutletFake,
    /// The two connections.
    conn: ConnFake,
    /// The prices the costs are computed with.
    prices: Prices,
    /// The vocabulary list.
    vocab: Vocabulary,
}

#[derive(Debug, Clone, Copy, Default)]
struct TxReport {
    last_done: Option<UnixSecs>,
    last_failure: Option<LastFailure>,
    skipped: Option<SkipReason>,
}

impl FakeBackend {
    /// `count` recordings numbered 1 to `count` (the newest is `count`), set up on a home
    /// network with a zone and a set clock.
    pub fn new(count: u32) -> FakeBackend {
        let newest_at = unix_from_civil(
            &LocalTime::new(2026, 10, 21, 12, 3, 0).unwrap_or_else(|| unreachable!("valid date")),
        );
        let ssid = Ssid::parse(FAKE_SSID).unwrap_or_else(|_| unreachable!("valid name"));
        let pass = WifiPass::parse(FAKE_PASS).unwrap_or_else(|_| unreachable!("valid password"));
        let count = count.min(RecordingId::MAX);
        let state = State {
            ids: (1..=count).filter_map(RecordingId::new).collect(),
            newest_at,
            newest: count,
            playing: None,
            capturing: None,
            delete_fails: false,
            change_fails: false,
            networks: first_network(&ssid, pass),
            zone: ZoneName::parse(FAKE_ZONE).ok(),
            setup_done: false,
            joined: Some(ssid.clone()),
            setup: false,
            ap: None,
            clock: Some(UnixSecs::new(newest_at.get() + 600)),
            join: JoinProgress::Idle,
            join_outcome: JoinProgress::Joined {
                addr: HOME_ADDR,
                host: nota_core::params::P_HOSTNAME.to_string(),
            },
            join_polls: 0,
            battery: BatteryReading::new(3_912, 71).unwrap_or_else(BatteryReading::none),
            card: true,
            mode: NetworkMode::Home { ssid },
            addr: HOME_ADDR,
            host: Some(nota_core::params::P_HOSTNAME.to_string()),
            ui: UiSettings::DEFAULT,
            volume: VolumeLevel::DEFAULT,
            // The clock was synced when the newest recording was made.
            lock: None,
            last: LastTimes {
                clock: Some(newest_at),
                ..LastTimes::default()
            },
            open: Vec::new(),
            tx: BTreeMap::new(),
            tx_on: false,
            key: None,
            tx_problem: None,
            tx_report: TxReport::default(),
            tx_reply: None,
            key_check: KeyCheck::Idle,
            key_outcome: KeyCheckResult::Accepted,
            key_polls: 0,
            reset: None,
            zone_moved: 0,
            zone_undos: 0,
            org: OrgFake::default(),
            cal: CalFake::default(),
            tasks: TaskFake::default(),
            questions: QuestionFake::default(),
            projects: ProjectFake::default(),
            auth_writes: 0,
            outlet: OutletFake::default(),
            conn: ConnFake::default(),
            prices: Prices::REFERENCE,
            vocab: Vocabulary::new(),
        };
        FakeBackend {
            state: Arc::new(Mutex::new(state)),
            auth: Arc::new(AuthFake::default()),
            api: Arc::new(ApiFake::default()),
            card: Arc::new(CardFake::default()),
            crash: Arc::new(CrashFake::default()),
            update: Arc::new(UpdateFake::default()),
            keys: Arc::new(KeysFake::default()),
            import: Arc::new(ImportFake::default()),
            summary_reads: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// How many times `settings_summary` was asked.
    pub fn summary_reads(&self) -> usize {
        self.summary_reads.load(Ordering::Relaxed)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A test that panicked while holding the lock leaves plain values behind.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The device plays (or prompts to delete) this recording.
    pub fn set_playing(&self, id: Option<RecordingId>) {
        self.state().playing = id;
    }

    /// The device captures this recording: it is neither listed nor sent. A number
    /// above the newest adds it, so it appears once the capture ends.
    pub fn set_capturing(&self, id: Option<RecordingId>) {
        let mut state = self.state();
        if let Some(id) = id.filter(|id| id.number() > state.newest) {
            state.newest = id.number();
            state.ids.push(id);
        }
        state.capturing = id;
    }

    pub fn set_delete_fails(&self, fails: bool) {
        self.state().delete_fails = fails;
    }

    /// A settings or clock write fails (a flash error).
    pub fn set_change_fails(&self, fails: bool) {
        self.state().change_fails = fails;
    }

    /// Ends every open reader of `id` (the registry's revoke).
    pub fn revoke(&self, id: RecordingId) {
        self.state().revoke(id);
    }

    /// A delete on the device: allowed while a browser reads it.
    pub fn device_delete(&self, id: RecordingId) {
        let mut state = self.state();
        state.revoke(id);
        state.ids.retain(|&i| i != id);
        state.tx.remove(&id);
        state.org.forget(id);
    }

    pub fn set_clock_state(&self, clock: Option<UnixSecs>) {
        self.state().clock = clock;
    }

    pub fn set_networks(&self, networks: Networks) {
        self.state().networks = networks;
    }

    pub fn set_zone(&self, zone: Option<ZoneName>) {
        self.state().zone = zone;
    }

    /// The saved zone.
    pub fn zone(&self) -> Option<ZoneName> {
        self.state().zone
    }

    /// The stored `setup.done` as a test (or a device that finished its first run) has it.
    pub fn set_setup_done(&self, done: bool) {
        self.state().setup_done = done;
    }

    pub fn set_join_progress(&self, progress: JoinProgress) {
        let mut state = self.state();
        state.join = progress;
        state.join_polls = 0;
    }

    /// What the next setup join ends in, after [`JOIN_POLLS`] polls (a join of `HomeNet` at
    /// 192.168.1.50 by default).
    pub fn set_join_outcome(&self, outcome: JoinProgress) {
        self.state().join_outcome = outcome;
    }

    /// The network web mode runs on, and the name on it (`None` on the hotspot).
    pub fn set_mode(&self, mode: NetworkMode, addr: Ipv4Addr, host: Option<&str>) {
        let mut state = self.state();
        state.joined = match &mode {
            NetworkMode::Home { ssid } => Some(ssid.clone()),
            NetworkMode::Hotspot { .. } => None,
        };
        state.mode = mode;
        state.addr = addr;
        state.host = host.map(str::to_string);
        state.setup = false;
        state.ap = None;
    }

    /// Web mode on the device's hotspot; `setup` = setup mode, where a saved network is joined at
    /// once.
    pub fn set_hotspot(&self, ap: ApInfo, setup: bool) {
        self.set_mode(
            NetworkMode::Hotspot {
                ssid: ap.ssid.clone(),
            },
            ap.addr,
            None,
        );
        let mut state = self.state();
        state.setup = setup;
        state.ap = Some(ap);
    }

    pub fn set_battery(&self, battery: BatteryReading) {
        self.state().battery = battery;
    }

    pub fn set_card(&self, present: bool) {
        self.state().card = present;
    }

    pub fn set_last_sync(&self, at: Option<UnixSecs>) {
        self.state().last.clock = at;
    }

    /// What the page's device block says of the device lock: on, off, or (`None`) nothing.
    pub fn set_lock(&self, lock: Option<bool>) {
        self.state().lock = lock;
    }

    pub fn set_last_times(&self, last: LastTimes) {
        self.state().last = last;
    }

    /// The device settings as the page would have changed them.
    pub fn set_ui(&self, ui: UiSettings, volume: VolumeLevel) {
        let mut state = self.state();
        state.ui = ui;
        state.volume = volume;
    }

    /// A memo's transcription state without a transcript (*queued*, *working*, *no speech*,
    /// *failed*, or *not queued* to clear it).
    pub fn set_tx_state(&self, id: RecordingId, state: MemoState) {
        self.state().tx.insert(
            id,
            MemoTx {
                state,
                transcript: None,
                retry: None,
            },
        );
    }

    /// A *queued* memo that failed a try for `class`.
    pub fn set_tx_retry(&self, id: RecordingId, class: Class) {
        self.state().tx.insert(
            id,
            MemoTx {
                state: MemoState::Queued,
                transcript: None,
                retry: Some(class),
            },
        );
    }

    /// A memo with a transcript: *done*.
    pub fn set_transcript(&self, id: RecordingId, transcript: Transcript) {
        self.state().tx.insert(
            id,
            MemoTx {
                state: MemoState::Done,
                transcript: Some(transcript),
                retry: None,
            },
        );
    }

    /// `TRANSCRIBE`; a new fake has it off.
    pub fn set_transcribe_on(&self, on: bool) {
        self.state().tx_on = on;
    }

    pub fn transcribe_on(&self) -> bool {
        self.state().tx_on
    }

    /// Saves a key, or removes it; a pending service problem stays as it is.
    pub fn set_key(&self, key: Option<&str>) {
        self.state().key = key.map(|key| Secret::new(key.to_string()));
    }

    /// The items the zone undo would put back (the page offers it for more than none).
    pub fn set_zone_moved(&self, items: u32) {
        self.state().zone_moved = items;
    }

    /// The zone undos the page asked for.
    pub fn zone_undos(&self) -> u32 {
        self.state().zone_undos
    }

    /// What the page asked the device to reset, `None` when it did not.
    pub fn reset_requested(&self) -> Option<ResetScope> {
        self.state().reset
    }

    /// The saved key (for tests that search every response for it).
    pub fn key(&self) -> Option<String> {
        self.state().key.as_ref().map(|key| key.expose().clone())
    }

    pub fn set_tx_problem(&self, problem: Option<Problem>) {
        self.state().tx_problem = problem;
    }

    pub fn tx_problem(&self) -> Option<Problem> {
        self.state().tx_problem
    }

    /// The rest of the status: the last transcription, the last failure, the last ignored trigger.
    pub fn set_tx_report(
        &self,
        last_done: Option<UnixSecs>,
        last_failure: Option<LastFailure>,
        skipped: Option<SkipReason>,
    ) {
        self.state().tx_report = TxReport {
            last_done,
            last_failure,
            skipped,
        };
    }

    /// Makes *transcribe* and *transcribe all* answer this, queueing nothing; `None` = the rules.
    pub fn set_tx_reply(&self, reply: Option<WebReply>) {
        self.state().tx_reply = reply;
    }

    /// What the next key check ends in, after [`JOIN_POLLS`] polls of its progress.
    pub fn set_key_outcome(&self, outcome: KeyCheckResult) {
        self.state().key_outcome = outcome;
    }

    /// The state of a memo's transcription.
    pub fn tx_state(&self, id: RecordingId) -> MemoState {
        self.state()
            .tx
            .get(&id)
            .map_or(MemoState::NotQueued, |tx| tx.state)
    }

    /// The saved networks, passwords included (for tests that search responses for it).
    pub fn networks(&self) -> Networks {
        self.state().networks.clone()
    }

    /// The hotspot web mode runs on, password included.
    pub fn hotspot(&self) -> Option<ApInfo> {
        self.state().ap.clone()
    }

    /// Present recordings, the one being captured included, ascending.
    pub fn ids(&self) -> Vec<RecordingId> {
        self.state().ids.clone()
    }

    /// Readers not yet dropped.
    pub fn open_readers(&self) -> usize {
        let mut state = self.state();
        state.prune();
        state.open.len()
    }

    /// The whole file of a present recording, as `open` sends it.
    pub fn file(&self, id: RecordingId) -> Option<Vec<u8>> {
        let size = self.state().has(id).then(|| file_size(id))?;
        let mut bytes = vec![0; usize::try_from(size).ok()?];
        fill(id, 0, &mut bytes);
        Some(bytes)
    }

    /// When the recording was made (`None` up to [`UNDATED`]).
    pub fn recorded_at(&self, id: RecordingId) -> Option<UnixSecs> {
        self.state().recorded_at(id)
    }
}

impl State {
    fn has(&self, id: RecordingId) -> bool {
        self.ids.binary_search(&id).is_ok()
    }

    fn visible(&self) -> impl Iterator<Item = RecordingId> + '_ {
        self.ids
            .iter()
            .rev()
            .copied()
            .filter(move |&id| Some(id) != self.capturing && self.org.is_memo(id))
    }

    fn recorded_at(&self, id: RecordingId) -> Option<UnixSecs> {
        let older = i64::from(self.newest.saturating_sub(id.number()));
        (id.number() > UNDATED).then(|| UnixSecs::new(self.newest_at.get() - older * SPACING))
    }

    fn revoke(&mut self, id: RecordingId) {
        for (_, flag) in self.open.iter().filter(|(i, _)| *i == id) {
            flag.store(true, Ordering::Release);
        }
        self.prune();
    }

    /// The setup join ends: joined, web mode goes on on the home network.
    fn finish_join(&mut self) {
        let trying = match &self.join {
            JoinProgress::Joining { ssid } => Some(ssid.clone()),
            _ => None,
        };
        self.join = self.join_outcome.clone();
        if let (JoinProgress::Joined { addr, host }, Some(ssid)) = (&self.join, trying) {
            self.mode = NetworkMode::Home { ssid: ssid.clone() };
            self.joined = Some(ssid);
            self.addr = *addr;
            self.host = Some(host.clone());
            self.setup = false;
            self.ap = None;
        }
    }

    fn prune(&mut self) {
        self.open.retain(|(_, flag)| Arc::strong_count(flag) > 1);
    }

    fn memo_state(&self, id: RecordingId) -> MemoState {
        self.tx.get(&id).map_or(MemoState::NotQueued, |tx| tx.state)
    }

    /// What stops sending in the fake: the conditions it models (no saver, no
    /// cooldown), in the session's order.
    fn sending_stops(&self) -> Stops {
        let low = self
            .battery
            .percent()
            .is_some_and(|percent| percent < P_TX_BAT_MIN);
        let skips = [
            (!self.tx_on).then_some(SkipReason::Off),
            self.key.is_none().then_some(SkipReason::NoKey),
            self.tx_problem.map(SkipReason::ServiceProblem),
            self.networks.is_empty().then_some(SkipReason::NoNetwork),
            low.then_some(SkipReason::BatteryLow),
        ];
        Stops::of_skips(skips.into_iter().flatten(), None, None)
    }

    /// The listed memos that were never queued, and the other states' counts.
    fn tx_counts(&self) -> (u32, PerState) {
        let mut not_queued = 0;
        let mut counts = PerState::default();
        for id in self.visible() {
            match self.memo_state(id) {
                MemoState::NotQueued => not_queued += 1,
                MemoState::Queued => counts.queued += 1,
                MemoState::Working => counts.working += 1,
                MemoState::Done => counts.done += 1,
                MemoState::NoSpeech => counts.no_speech += 1,
                MemoState::Failed(_) => counts.failed += 1,
                MemoState::SetAside(_) => counts.set_aside += 1,
            }
        }
        (not_queued, counts)
    }

    fn queue(&mut self, id: RecordingId) {
        self.tx.insert(
            id,
            MemoTx {
                state: MemoState::Queued,
                transcript: None,
                retry: None,
            },
        );
    }

    /// The key check ends: a refused key is a pending service problem, as the application makes it.
    fn finish_key_check(&mut self) {
        self.key_check = KeyCheck::Done(self.key_outcome);
        if self.key_outcome == KeyCheckResult::Rejected {
            self.tx_problem = Some(Problem::KeyRejected);
        }
    }
}

impl WebBackend for FakeBackend {
    fn list(&self, offset: usize, count: usize) -> Result<ListPage, BackendError> {
        let state = self.state();
        if !state.card {
            return Err(BackendError::NoCard);
        }
        let rows = state
            .visible()
            .skip(offset)
            .take(count)
            .filter_map(|id| Meta::new(id, file_size(id), state.recorded_at(id)))
            .collect();
        Ok(ListPage {
            total: state.visible().count(),
            offset,
            rows,
        })
    }

    fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError> {
        let mut state = self.state();
        if !state.card || !state.has(id) || state.capturing == Some(id) {
            return Err(OpenError::NotFound);
        }
        let revoked = Arc::new(AtomicBool::new(false));
        state.prune();
        state.open.push((id, Arc::clone(&revoked)));
        let size = file_size(id);
        let reader = FakeReader { id, size, revoked };
        Ok(RecordingBody::new(
            size,
            state.recorded_at(id),
            Box::new(reader),
        ))
    }

    fn delete(&self, id: RecordingId) -> WebReply {
        let mut state = self.state();
        if state.playing == Some(id) {
            WebReply::InUse
        } else if !state.has(id) || state.capturing == Some(id) || !state.org.is_memo(id) {
            WebReply::AlreadyGone
        } else if state.delete_fails {
            WebReply::Failed
        } else {
            state.revoke(id);
            state.ids.retain(|&i| i != id);
            state.tx.remove(&id);
            state.org.forget(id);
            WebReply::Deleted
        }
    }

    fn status(&self) -> Status {
        let state = self.state();
        let used: u64 = state.ids.iter().map(|&id| file_size(id)).sum();
        Status {
            battery: state.battery,
            card: state.card.then(|| CardSpace {
                free: CARD_TOTAL.saturating_sub(used),
                total: CARD_TOTAL,
            }),
            recordings: if state.card {
                state.visible().count()
            } else {
                0
            },
            questions: u32::try_from(state.waiting_questions().len()).unwrap_or(u32::MAX),
            clock: state.clock,
            network: state.mode.clone(),
            addr: state.addr,
            host: state.host.clone(),
            firmware: concat!("fake-", env!("CARGO_PKG_VERSION")).to_string(),
            lock: state.lock,
            last: state.last,
        }
    }

    fn settings(&self) -> SettingsView {
        let state = self.state();
        SettingsView {
            networks: state.networks.iter().map(|n| n.ssid.clone()).collect(),
            zone: state.zone,
            joined: state.joined.clone(),
            setup: state.setup,
            ui: state.ui,
            volume: state.volume,
            zone_moved: 0,
        }
    }

    fn zone_moved(&self) -> u32 {
        self.state().zone_moved
    }

    fn zone_undo(&self) -> WebReply {
        let mut state = self.state();
        if state.change_fails {
            return WebReply::Failed;
        }
        if state.zone_moved == 0 {
            return WebReply::AlreadyGone;
        }
        state.zone_undos += 1;
        state.zone_moved = 0;
        WebReply::Saved
    }

    fn outlet(&self) -> crate::backend::OutletView {
        self.outlet_view()
    }

    fn settings_summary(&self) -> SettingsSummary {
        self.summary_reads.fetch_add(1, Ordering::Relaxed);
        SettingsSummary::read(self)
    }

    fn outlet_test(&self) -> WebReply {
        self.outlet_tested()
    }

    fn outlet_clear(&self) -> WebReply {
        self.outlet_cleared()
    }

    fn connections(&self) -> [nota_core::settings::sending::ConnCard; 2] {
        self.conn_rows_view().map(|row| row.card)
    }

    fn conn_rows(&self) -> [crate::backend::ConnRow; 2] {
        self.conn_rows_view()
    }

    fn conn_sync_now(&self) -> WebReply {
        self.conn_synced()
    }

    fn conn_remind(&self, slot: nota_core::connect::Slot, on: bool) -> WebReply {
        self.conn_changed(slot, ConnOp::Remind(slot, on))
    }

    fn conn_first(
        &self,
        slot: nota_core::connect::Slot,
        first: nota_core::connect::First,
    ) -> WebReply {
        self.conn_changed(slot, ConnOp::First(slot, first))
    }

    fn conn_disconnect(&self, slot: nota_core::connect::Slot) -> WebReply {
        self.conn_changed(slot, ConnOp::Disconnect(slot))
    }

    fn conn_setup(&self) -> Option<nota_core::connect::SetupView> {
        self.conn_setup_now()
    }

    fn conn_setup_ask(
        &self,
        slot: nota_core::connect::Slot,
        ask: nota_core::connect::SetupAsk,
    ) -> WebReply {
        self.conn_setup_asked(slot, ask, nota_core::connect::Epoch::drawn(0x00ab_cdef))
    }

    fn sign_panel(&self) -> crate::backend::SignPanel {
        self.sign_panel_view()
    }

    fn conn_connect(
        &self,
        connect: nota_core::connect::oauth::Connect,
        host: Option<&str>,
        own: &str,
    ) -> Option<String> {
        self.conn_connected(connect, host, own)
    }

    fn conn_finish(&self, state: &str, back: nota_core::connect::Back) -> WebReply {
        self.conn_finished(state, back)
    }

    fn prices(&self) -> Prices {
        self.state().prices
    }

    fn vocabulary(&self) -> Vocabulary {
        self.state().vocab.clone()
    }

    fn vocab_edit(&self, edit: VocabEdit) -> WebReply {
        let mut state = self.state();
        if state.change_fails {
            return WebReply::Failed;
        }
        match state.vocab.edited(&edit) {
            Ok(next) => {
                state.vocab = next;
                WebReply::Saved
            }
            Err(VocabRefused::Missing) => WebReply::AlreadyGone,
            Err(why) => WebReply::Invalid(Invalid::Vocab(why)),
        }
    }

    fn api_tasks(&self, query: &ApiTasks) -> Option<ApiPage<TaskRecord>> {
        self.api_tasks_page(query)
    }

    fn api_events(&self, query: &ApiEvents) -> Option<ApiPage<EventRecord>> {
        self.api_events_page(query)
    }

    fn api_questions(&self) -> Option<Vec<QuestionRecord>> {
        self.api_questions_list()
    }

    fn api_projects(&self) -> Option<Vec<ProjectCard>> {
        self.api_projects_list()
    }

    fn api_tags(&self) -> Option<Vec<TagChip>> {
        self.api_tags_list()
    }

    fn export(&self) -> Option<crate::backend::Export> {
        crate::backend::Export::open(self)
    }

    fn export_front(&self) -> Option<Vec<u8>> {
        self.export_front_bytes()
    }

    fn export_records(
        &self,
        memos: &[(Meta, MemoState)],
    ) -> Option<Vec<nota_core::outlet::wire::MemoRecord>> {
        self.export_record_list(memos)
    }

    fn export_usage(&self) -> Option<nota_core::usage::Months> {
        self.export_months()
    }

    fn stats_tasks(&self) -> Option<Vec<crate::backend::TaskDate>> {
        self.stats_task_dates()
    }

    fn card_view(&self) -> Option<crate::backend::CardView> {
        self.card_read()
    }

    fn card_ask(&self, ask: nota_core::cardcrypt::CardAsk) -> nota_core::cardcrypt::CardReply {
        self.card_answer(ask)
    }

    fn crash_blob(&self) -> Option<Vec<u8>> {
        self.crash_blob_bytes()
    }

    fn about(&self) -> Option<nota_core::about::AboutFacts> {
        self.about_facts()
    }

    fn core_dump_kept(&self) -> bool {
        self.core_dump_flag()
    }

    fn update_view(&self) -> Option<crate::backend::UpdateView> {
        self.update_view_now()
    }

    fn update_check_now(&self) -> WebReply {
        self.update_check_asked()
    }

    fn update_set_channel(&self, channel: nota_core::params::UpdateChannel) -> WebReply {
        self.update_channel_asked(channel)
    }

    fn update_pick(&self, start: &crate::backend::UpdateStart) -> crate::backend::UpdateAnswer {
        self.update_picked(start)
    }

    fn update_start(&self, start: &crate::backend::UpdateStart) -> crate::backend::UpdateAnswer {
        self.update_started(start)
    }

    fn outlet_existing(&self) -> ExistingView {
        self.outlet_existing_view()
    }

    fn outlet_send_existing(&self, lines: u32, audio: bool) -> WebReply {
        self.outlet_existing_sent(lines, audio)
    }

    fn outlet_undo(&self, n: u32, anyway: bool) -> WebReply {
        self.outlet_undid(n, anyway)
    }

    fn import_preview(&self, file: Checked) -> Result<Kept, PreviewError> {
        self.plan_import(file)
    }

    fn import_kept(&self) -> Option<Kept> {
        self.kept_import()
    }

    #[cfg(any(test, feature = "probe"))]
    fn probe_power_save(&self, mode: &str) -> Option<String> {
        self.probe_mode(mode)
    }

    fn import_apply(&self, number: u32, settings: bool) -> WebReply {
        self.apply_import(number, settings)
    }

    fn setup_done(&self) -> bool {
        self.state().setup_done
    }

    fn change(&self, change: SettingsChange) -> WebReply {
        let mut state = self.state();
        if state.change_fails {
            return WebReply::Failed;
        }
        match change {
            SettingsChange::SaveNetwork(input) => {
                let ssid = input.ssid().clone();
                if state.networks.save(input).is_err() {
                    return WebReply::Failed;
                }
                // setup does not end on UTC, as the application's rule
                if state.setup && state.zone.is_some() {
                    state.join = JoinProgress::Joining { ssid };
                    state.join_polls = JOIN_POLLS;
                }
            }
            SettingsChange::RemoveNetwork(ssid) => {
                state.networks.remove(&ssid);
            }
            SettingsChange::SetZone(zone) => state.zone = Some(zone),
            SettingsChange::Volume(level) => state.volume = level,
            SettingsChange::Transcribe(on) => state.tx_on = on,
            SettingsChange::SetApiKey(key) => {
                state.key = Some(key);
                state.tx_problem = None;
            }
            SettingsChange::RemoveApiKey => state.key = None,
            SettingsChange::TxProblem(problem) => state.tx_problem = problem,
            SettingsChange::Organise(on) => state.org.set_on(on),
            SettingsChange::ZoneReread(_) => {}
            SettingsChange::SetupDone => state.setup_done = true,
            owner @ (SettingsChange::SetOwnerKey(_) | SettingsChange::RemoveOwnerKey) => {
                drop(state);
                return self.owner_key_change(owner);
            }
            SettingsChange::SetPassword(_)
            | SettingsChange::RemovePassword
            | SettingsChange::ApiTokens(_) => state.auth_writes += 1,
            outlet @ (SettingsChange::Outlet(_)
            | SettingsChange::SetOutletToken(_)
            | SettingsChange::RemoveOutletToken) => state.outlet_change(outlet),
            SettingsChange::Prices(prices) => state.prices = prices,
            SettingsChange::ClientApp {
                kind,
                id,
                tenant,
                secret,
            } => {
                drop(state);
                return self.client_app_saved(kind, &id, &tenant, secret.is_some());
            }
            // The device settings as the application applies them.
            device => state.ui = state.ui.with(&device),
        }
        WebReply::Saved
    }

    fn set_clock(&self, utc: UnixSecs) -> WebReply {
        let mut state = self.state();
        if state.clock.is_some() || state.change_fails {
            return WebReply::Failed;
        }
        state.clock = Some(utc);
        WebReply::Saved
    }

    fn transcript(&self, id: RecordingId) -> Result<MemoTx, OpenError> {
        let state = self.state();
        if !state.card || !state.has(id) || state.capturing == Some(id) {
            return Err(OpenError::NotFound);
        }
        Ok(state
            .tx
            .get(&id)
            .cloned()
            .unwrap_or_else(MemoTx::not_queued))
    }

    fn row_marks(&self, ids: &[RecordingId]) -> Vec<RowMark> {
        let state = self.state();
        ids.iter()
            .map(|id| match state.tx.get(id) {
                None => RowMark::not_queued(),
                Some(tx) => RowMark {
                    state: tx.state,
                    first_words: tx.transcript.as_ref().map(|t| {
                        cut_at_char(&t.text, K_TX_PREVIEW_BYTES.get() as usize).to_string()
                    }),
                },
            })
            .collect()
    }

    fn tx_status(&self) -> TxStatus {
        let state = self.state();
        let (not_queued, counts) = state.tx_counts();
        TxStatus {
            on: state.tx_on,
            key: KeyState::of(state.key.is_some(), state.tx_problem),
            problem: state.tx_problem,
            not_queued,
            counts,
            last_done: state.tx_report.last_done,
            last_failure: state.tx_report.last_failure,
            skipped: state.tx_report.skipped,
            sending: state.sending_stops(),
        }
    }

    fn process_again(&self, id: RecordingId) -> WebReply {
        let mut state = self.state();
        if state.has(id) && state.capturing != Some(id) && state.memo_state(id) == MemoState::Done {
            state.organise(id)
        } else if let Some(reply) = state.tx_reply {
            reply
        } else if !state.has(id) || state.capturing == Some(id) {
            WebReply::AlreadyGone
        } else {
            if !matches!(state.memo_state(id), MemoState::Queued | MemoState::Working) {
                state.queue(id);
            }
            WebReply::Saved
        }
    }

    fn transcribe_all(&self, count: u32) -> WebReply {
        let mut state = self.state();
        if let Some(reply) = state.tx_reply {
            return reply;
        }
        let waiting: Vec<RecordingId> = state
            .visible()
            .filter(|&id| state.memo_state(id) == MemoState::NotQueued)
            .collect();
        if u32::try_from(waiting.len()) != Ok(count) {
            return WebReply::Failed;
        }
        for id in waiting {
            state.queue(id);
        }
        WebReply::Saved
    }

    fn retry(&self) -> WebReply {
        self.state().tx_problem = None;
        WebReply::Saved
    }

    fn reset(&self, scope: ResetScope) -> WebReply {
        self.state().reset = Some(scope);
        WebReply::Saved
    }

    fn check_key(&self) -> WebReply {
        let mut state = self.state();
        if state.key.is_none() || matches!(state.mode, NetworkMode::Hotspot { .. }) {
            return WebReply::Failed;
        }
        state.key_check = KeyCheck::Checking;
        state.key_polls = JOIN_POLLS;
        WebReply::Saved
    }

    fn key_check(&self) -> KeyCheck {
        let mut state = self.state();
        let progress = state.key_check;
        if state.key_polls > 0 {
            state.key_polls -= 1;
            if state.key_polls == 0 {
                state.finish_key_check();
            }
        }
        progress
    }

    fn list_filtered(
        &self,
        filter: &MemoFilter,
        offset: usize,
        count: usize,
    ) -> Result<ListPage, BackendError> {
        let state = self.state();
        if !state.card {
            return Err(BackendError::NoCard);
        }
        let ids = state.filtered(filter);
        let rows = ids
            .iter()
            .skip(offset)
            .take(count)
            .filter_map(|&id| Meta::new(id, file_size(id), state.recorded_at(id)))
            .collect();
        Ok(ListPage {
            total: ids.len(),
            offset,
            rows,
        })
    }

    fn row_orgs(&self, ids: &[RecordingId]) -> Vec<RowOrg> {
        let state = self.state();
        ids.iter().map(|&id| state.row_org(id)).collect()
    }

    fn memo_result(&self, id: RecordingId) -> Result<MemoOrg, OpenError> {
        self.state().memo_org(id).ok_or(OpenError::NotFound)
    }

    fn org_status(&self) -> OrgStatus {
        self.state().org_status()
    }

    fn organise_all(&self, count: u32) -> WebReply {
        self.state().organise_all(count)
    }

    fn undo(&self, change: ChangeId, anyway: bool) -> WebReply {
        self.state().undo(change, anyway)
    }

    fn edit(&self, edit: Edit) -> EditOutcome {
        self.state().edit(edit)
    }

    fn week(&self, week: IsoWeek) -> Result<WeekView, BackendError> {
        self.state().week(week)
    }

    fn month(&self, month: YearMonth) -> Result<MonthView, BackendError> {
        self.state().month(month)
    }

    fn calendar_events(
        &self,
        from: CivilDate,
        to: CivilDate,
    ) -> Result<Vec<EventDetail>, BackendError> {
        self.state().calendar_events(from, to)
    }

    fn event(&self, id: EventId) -> Result<Option<EventDetail>, BackendError> {
        self.state().event(id)
    }

    fn tasks(&self, filter: &TaskFilter, offset: usize, count: usize) -> TaskPage {
        self.state().tasks(filter, offset, count)
    }

    fn task(&self, id: TaskId) -> Option<TaskDetail> {
        self.state().task(id)
    }

    fn task_choices(&self) -> TaskChoices {
        self.state().task_choices()
    }

    fn new_series(&self, form: TaskForm, series: SeriesRule) -> EditOutcome {
        self.state().new_series(form, series)
    }

    fn change_series(
        &self,
        id: TaskId,
        seen: UnixSecs,
        form: TaskForm,
        series: SeriesRule,
    ) -> EditOutcome {
        self.state().change_series(id, seen, form, series)
    }

    fn projects(&self) -> Vec<ProjectCard> {
        self.state().projects()
    }

    fn project(&self, id: ProjectId) -> Option<ProjectCard> {
        self.state().project(id)
    }

    fn edit_project(&self, edit: ProjectEdit) -> EditOutcome {
        self.state().edit_project(edit)
    }

    fn tags(&self) -> Vec<TagChip> {
        self.state().tags()
    }

    fn tag(&self, name: &str) -> Option<TagChip> {
        self.state().tag(name)
    }

    fn edit_tag(&self, edit: TagEdit) -> EditOutcome {
        self.state().edit_tag(edit)
    }

    fn password_set(&self) -> bool {
        self.auth_password_set()
    }

    fn check_password(&self, password: &str) -> bool {
        self.auth_check_password(password)
    }

    fn set_password(&self, password: &str) -> Result<(), AuthError> {
        self.auth_set_password(password)
    }

    fn remove_password(&self) -> Result<(), AuthError> {
        self.auth_remove_password()
    }

    fn api_tokens(&self) -> Vec<ApiToken> {
        self.auth_tokens()
    }

    fn add_token(&self, name: &str) -> Result<String, AuthError> {
        self.auth_add_token(name)
    }

    fn revoke_token(&self, name: &str) -> Result<(), AuthError> {
        self.auth_revoke_token(name)
    }

    fn check_token(&self, text: &str) -> bool {
        self.auth_check_token(text)
    }

    fn token_scope(&self, text: &str) -> Option<Scope> {
        self.auth_token_scope(text)
    }

    fn add_token_scoped(&self, name: &str, scope: Scope) -> Result<String, AuthError> {
        self.auth_add_token_scoped(name, scope)
    }

    fn password_unreadable(&self) -> bool {
        self.auth_unreadable()
    }

    fn open_session(&self, now: Millis) -> Option<String> {
        Some(self.auth_open_session(now))
    }

    fn session_open(&self, cookie: &str) -> bool {
        self.auth_session_open(cookie)
    }

    fn close_session(&self, cookie: &str) {
        self.auth_close_session(cookie);
    }

    fn join_progress(&self) -> JoinProgress {
        let mut state = self.state();
        let progress = state.join.clone();
        if state.join_polls > 0 {
            state.join_polls -= 1;
            if state.join_polls == 0 {
                state.finish_join();
            }
        }
        progress
    }

    fn questions(&self) -> Vec<WaitingQuestion> {
        self.state().waiting_questions()
    }

    fn question(&self, id: QuestionId) -> Option<WaitingQuestion> {
        self.state().waiting_question(id)
    }

    fn drop_question(&self, id: QuestionId) -> WebReply {
        self.state().drop_question(id)
    }

    fn yes_question(&self, id: QuestionId) -> WebReply {
        self.state().yes_question(id)
    }

    fn pick_question(&self, id: QuestionId, n: u8) -> WebReply {
        self.state().pick_question(id, n)
    }
}

/// The first `max` bytes of `text`, shortened to end at a character.
fn cut_at_char(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Seconds of audio of a fake recording: 2 to 171 s, every 50th 12 minutes (for seeking).
fn length_secs(id: RecordingId) -> u64 {
    let n = u64::from(id.number());
    if n % 50 == 0 {
        12 * 60
    } else {
        2 + n * 37 % 170
    }
}

fn file_size(id: RecordingId) -> u64 {
    WAV_HEADER_LEN + length_secs(id) * PCM_BYTES_PER_SEC
}

/// The bytes of the file from `offset`: the header, then a sine whose pitch depends on the number.
fn fill(id: RecordingId, offset: u64, buf: &mut [u8]) {
    let data_len = u32::try_from(file_size(id) - WAV_HEADER_LEN).unwrap_or(u32::MAX);
    let header = wav::encode_header(data_len);
    let hz = 220.0 * f64::from(1 + id.number() % 4);
    let step = TAU * hz / f64::from(P_SAMPLE_RATE.get());
    let mut cached: Option<(u64, [u8; 2])> = None;
    for (at, byte) in (offset..).zip(buf.iter_mut()) {
        *byte = match at.checked_sub(WAV_HEADER_LEN) {
            None => header[at as usize],
            Some(pcm) => {
                let index = pcm / 2;
                let sample = match cached {
                    Some((i, bytes)) if i == index => bytes,
                    _ => {
                        let value = (AMPLITUDE * (step * index as f64).sin()).round() as i16;
                        let bytes = value.to_le_bytes();
                        cached = Some((index, bytes));
                        bytes
                    }
                };
                sample[(pcm % 2) as usize]
            }
        };
    }
}

struct FakeReader {
    id: RecordingId,
    size: u64,
    revoked: Arc<AtomicBool>,
}

impl ReadAt for FakeReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "recording deleted"));
        }
        let left = self.size.saturating_sub(offset);
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        fill(self.id, offset, &mut buf[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests;
