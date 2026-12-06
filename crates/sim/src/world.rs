// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A whole device in virtual time: the real [`App`], the real [`Library`] and capture code on an
//! in-memory card, and the fake ports, wired the way the firmware's executor wires the threads.
//! A scenario writes the card and the buttons, runs time forward and reads
//! back what the screen showed, what the card holds and which effects the application asked for.
//!
//! Answers of the workers arrive after a latency (`store_latency`, `sync_duration`, the codec
//! open and the close of the file, the radio's latencies in [`SimNet`]), like the messages of the
//! real threads, so the gating and deferral rules see realistic gaps. The writes the executor
//! makes on the `app` thread (settings, the clock, a battery measurement) are answered in the same
//! step, as the firmware does. The microphone is a counter: sample `n` of the stream
//! since the capture started is `n as u16 as i16`, so a recording can be checked sample by
//! sample.
//!
//! The outlet in the `World`: `tx_command` answers `Deliver` and `Pull` from `FakeOutlet`
//! with `TxEvent::Outlet`, the TLS clients are counted (`tls.beside_outlet()` stays 0),
//! `Outbox::inherit_flight` keeps a request in flight over a list reload; `tests/app_outlet_session.rs`
//! (awake limit, a memo during the phase, wakes) and `tests/common/outlet.rs` use it.

use std::collections::VecDeque;
use std::io;

use nota_audio::{
    tone, warm_samples, BlockPool, CaptureSession, CaptureSignal, CaptureWriter, LevelMeter, Phase,
    PlaybackEvent, PlaybackPhase, PlaybackSession, PlaybackSignal, WriterState, CHUNK_SAMPLES,
};
use nota_core::about::{trusted_keys, AboutFacts, KeyName};
use nota_core::agenda::journal::{Op, Src};
use nota_core::agenda::model::QuestionId;
use nota_core::app::{
    AgendaFailure, AgendaStore, AnswerRefused, App, AudioCmd, AudioEvent, BootInfo, CaptureRefusal,
    CommitError, Counted, DisplayEvent, Effect, Event, LoadedAgenda, LockCmd, LockEvent, OrgCard,
    OutletEvent, OutletStore, Payload, SleepReason, StatsStore, StoreCmd, StoreEvent, TxBoot,
    TxEvent, UndoStore, Wake,
};
use nota_core::boot::{reset_plan, wake_of_restart, ResetScope, ResetStep};
use nota_core::cardcrypt::{
    CardFailure, CardFormat, CardReply, CardSecret, CardSetting, Unreadable,
};
use nota_core::chip::{ChipState, Fuses};
use nota_core::connect::caldav::Probe;
use nota_core::connect::{ClientIds, ConnEvent, ConnSettings, ConnStore};
use nota_core::fieldlog::StartInfo;
use nota_core::lock::policy::{Check, LockRecord, Raw as LockRaw, SALT_LEN};
use nota_core::organise::rounds::OrgCmd;
use nota_core::outlet::answer::{classify_failure, Transport};
use nota_core::outlet::phase::{AudioRequest, Reply as OutletReply, Request, Sent};
use nota_core::outlet::settings::OutletSettings;
use nota_core::outlet::state::Epoch;
use nota_core::paging::TranscriptError;
#[cfg(feature = "fieldlog")]
use nota_core::params::P_FLD_POLL_AWAKE;
use nota_core::params::{
    K_TRANSCRIPT_VIEW_MAX, K_TX_PREVIEW_BYTES, P_BAT_SAMPLES, P_TIMESYNC_TIMEOUT,
};
use nota_core::recording::{may_start_capture, CaptureEnd, CaptureSink};
use nota_core::refresh::Change;
use nota_core::settings::{Secret, SettingsChange};
use nota_core::telemetry::Session;
use nota_core::transcribe::preview::Excerpt;
use nota_core::transcribe::session::{TxCmd, TxStore};
use nota_core::update::flow::card::CardOffer;
use nota_core::update::flow::store::UpdState;
use nota_core::update::job::UpdateEvent;
use nota_core::update::keys::key_digest;
use nota_core::update::shown::UpdateShown;
use nota_core::update::version::Version;
use nota_core::usage::Prices;
use nota_core::view::{ViewModel, FIRMWARE_VERSION};
use nota_core::web::{NetCmd, NetEvent, Ticket, WebEvent, WebReply};
use nota_core::{
    BatterySensor, Button, Clock, ClockState, Millis, Power, RecordingId, Rtc, RtcError, Settings,
    SettingsError, SleepOutcome, TimeSync, TimeSyncError, ToneKind, UnixSecs, VolumeLevel,
    WakeReason,
};
use nota_storage::outbox::{self, Outbox};
use nota_storage::stats;
use nota_storage::{
    agenda, transcript, CaptureError, CaptureFile, Library, MemFile, MemVfs, Persistence,
    PlaybackReader,
};

use crate::clock::SimClock;
use crate::connect::{FakeDav, FakeRemote};
use crate::log::Log;
use crate::model::{is_answer_of, FakeModel};
use crate::net::{SimNet, SimServer};
use crate::outlet::{FakeOutlet, Outcome as OutletOutcome, Sent as OutletSent, TlsClients};
use crate::ports::{SimBattery, SimPower, SimRtc, SimSettings, SimTimeSync};
use crate::releases::{FakeReleases, MemUpd};
use crate::script::Script;
use crate::service::FakeService;
use crate::sink::{SimSink, SpeakerState};
use crate::updater::UpdHw;
use conn::Conversation;
pub use drive::DriveSim;
pub use update::{InstallScript, UpdateJobLog};

mod card;
mod conn;
mod drive;
mod google;
mod graph;
mod probe;
mod update;

/// Milliseconds between the reads of the microphone.
const CHUNK_MS: u64 = 20;

/// The samples the speaker takes at once (64 ms).
const PLAY_CHUNK: usize = 1024;

/// The milliseconds those samples take.
const PLAY_CHUNK_MS: u64 = 64;

/// The card side of the executor: the library, whether a card is there.
struct Store {
    card: MemVfs,
    lib: Library<MemVfs>,
    present: bool,
    repaired: bool,
    /// The reader `OpenPlayback` left for the stream thread; the stream takes it once, as the
    /// firmware's `PlaySlot` does.
    play_slot: Option<PlaybackReader<MemFile>>,
    /// The outlet's outbox, opened at the list load.
    outbox: Option<Outbox>,
}

impl Store {
    fn new(card: Option<MemVfs>) -> Store {
        let present = card.is_some();
        let card = card.unwrap_or_default();
        Store {
            lib: Library::new(card.clone()),
            card,
            present,
            repaired: false,
            play_slot: None,
            outbox: None,
        }
    }

    /// The agenda's load folds the journal only up to what the outbox derived.
    fn fold_to(&self) -> Option<u64> {
        let outbox = self.outbox.as_ref().filter(|outbox| outbox.exists())?;
        Some(outbox.state().jseq)
    }

    fn scan(&mut self) -> io::Result<()> {
        if !self.present || self.card.is_dead() {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        }
        self.lib.scan()?;
        if !self.repaired {
            self.repaired = true;
            self.lib.repair_mount();
        }
        Ok(())
    }
}

type Pool = BlockPool<Box<[u8]>>;

/// The audio and stream threads of one capture.
struct Capture {
    session: CaptureSession<Box<[u8]>>,
    writer: CaptureWriter<CaptureFile<MemFile>, Box<[u8]>>,
    signal: CaptureSignal,
    pool: Pool,
    /// Index of the next sample of the counter signal.
    next_sample: usize,
    started: bool,
    ending: bool,
}

/// The audio and stream threads of one playback.
struct Playback {
    session: PlaybackSession<SimSink, Box<[u8]>>,
    /// The reader on the stream thread; `None` when the file is read or the read failed.
    reader: Option<PlaybackReader<MemFile>>,
    pool: Pool,
    signal: PlaybackSignal,
}

/// What the pool and the writer looked like when the last capture ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureReport {
    pub end: CaptureEnd,
    pub overruns: u32,
    pub low_water: usize,
    pub checkpoints: u32,
    /// Samples of the counter signal discarded before the recording began.
    pub warm_samples: u64,
}

/// The outbox's epoch once the radio has run (`random_u64` on the board): the ids of
/// the events read `5e1f0001-<n>`.
pub const OUTLET_EPOCH: Epoch = Epoch(0x5e1f_0001);

/// Whom the `tx` thread's client is connected for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TxClient {
    Service,
    Outlet,
    /// The connectors': one client for a connection's turn.
    Conn,
}

/// Something that happens at a time: an event for the application or a step of the capture.
enum Due {
    Event(Event),
    AudioTick,
    FinishCapture,
    /// One chunk of the playback (64 ms of audio).
    PlayTick,
}

/// The simulated device.
pub struct World {
    pub clock: SimClock,
    pub app: App,
    boot: BootInfo,
    /// Everything the application asked for, with the time.
    pub effects: Log<Effect>,
    /// Every event the application handled, with the time.
    pub events: Log<Event>,
    /// Every frame that was drawn.
    pub frames: Log<ViewModel>,
    /// What changed beyond the pixels at each frame (`App::take_change`), one entry per frame.
    pub changes: Log<Change>,
    pub settings: SimSettings,
    pub sync: SimTimeSync,
    pub rtc: SimRtc,
    pub battery: SimBattery,
    pub power: SimPower,
    /// The radio of web mode; its latencies and switches are public.
    pub net: SimNet,
    /// The server's activity while web mode runs.
    pub server: SimServer,
    /// The application's answers to page requests.
    pub replies: Log<(Ticket, WebReply)>,
    /// How long the store takes to answer.
    pub store_latency: Millis,
    /// How long a time sync takes.
    pub sync_duration: Millis,
    /// How long the codec takes to open before the first read.
    pub codec_open: Millis,
    /// How long closing the capture file takes after the audio side ended.
    pub close_latency: Millis,
    /// The UTC time at boot; the clock chip is set, or not, by the boot info. `None` = unknown.
    pub utc_at_boot: Option<UnixSecs>,
    /// Sleeps that really happened (not refused), with the reason.
    pub sleeps: Vec<(Millis, SleepReason)>,
    /// Sleep sequences that a press cancelled.
    pub sleeps_cancelled: usize,
    /// Tones played, with the time.
    pub tones: Vec<(Millis, ToneKind)>,
    /// How the last capture ended.
    pub last_capture: Option<CaptureReport>,
    /// The level of the capture, which the executor reads at the recording tick.
    pub meter: LevelMeter,
    /// The playback that runs now.
    playback: Option<Playback>,
    /// The speaker of the simulation: it keeps what was played.
    pub speaker: SimSink,
    store: Store,
    pending: VecDeque<(Millis, Due)>,
    /// Deadlines still in the past after the `Tick` that was to handle them: the
    /// executor would ask for a wait of zero again and again and starve the idle task.
    left_behind: Vec<(Millis, Millis)>,
    capture_file: Option<CaptureFile<MemFile>>,
    capture_free: u64,
    capture: Option<Capture>,
    /// The writer thread does not run in this window (a card write stall).
    stall: Option<(Millis, Millis)>,
    /// The transcription service the `tx` thread talks to.
    pub service: FakeService,
    /// The language model the `org` thread talks to.
    pub model: FakeModel,
    /// The user's n8n the outlet talks to: the `tx` thread's `Deliver`,
    /// `Pull` and `Audio` commands are answered by it.
    pub outlet: FakeOutlet,
    /// The other side of each connection row, calendar first; `remote(slot)`.
    pub remotes: [FakeRemote; 2],
    /// The settings of the two connection rows as the NVS holds them: `start` hands them to the application;
    /// they are kept over a reboot or a wake like the flash, so are the `remotes`.
    pub conn_settings: [Option<ConnSettings>; 2],
    /// The CalDAV server the connection rows with `Kind::CalDav` talk to and the page's look asks
    /// (`world/probe.rs`); `None`: the rows talk to the `remotes` and a look answers as nobody home.
    /// It is kept over a reboot or a wake like them; the `tx` thread's driver is not (a new process).
    pub dav: Option<FakeDav>,
    /// Microsoft's token endpoint and Graph: the rows with `Kind::Microsoft` and a sign-in for Microsoft talk to it
    /// through the board's driver (`world/graph.rs`); `None`: they talk to the `remotes`. Kept over a reboot like `dav`.
    pub graph: Option<crate::connect::FakeGraph>,
    /// Google's token endpoint, Calendar and Tasks: the rows with `Kind::Google` and a sign-in for Google talk to it
    /// through the board's driver (`world/google.rs`); `None`: they talk to the `remotes`. Kept over a reboot like `dav`.
    pub google: Option<crate::connect::FakeGoogle>,
    /// The client secret the user entered for Google's app, if any (the NVS holds it on the board); it goes to the token calls.
    pub google_secret: Option<nota_core::connect::Secret>,
    /// Writes of a renewed refresh token (`SettingsChange::ConnSecret`), a test counts them.
    pub secret_writes: u32,
    /// What the `tx` thread holds of the sign-ins (the code, the access tokens, a renewed refresh token); not kept over a reboot.
    tokens: nota_core::connect::oauth::Tokens,
    /// The connector's conversation in flight, if any (`world/conn.rs`).
    conversation: Option<Conversation>,
    /// The app passwords of the two rows as the NVS holds them; never printed.
    pub conn_secrets: [Option<Secret<String>>; 2],
    /// The user's Google and Microsoft client ids as the NVS holds them; kept over a reboot like the rows.
    pub client_ids: ClientIds,
    /// The looks the application started, in order.
    pub probes: Vec<Probe>,
    /// What a look takes on the virtual clock.
    pub probe_time: Millis,
    /// The `tx` thread's driver, which runs a CalDAV row's orders over `dav` as the board does.
    driver: nota_core::connect::run::Driver,
    /// The TLS clients open at once (`tx`, `org` and the outlet's).
    pub tls: TlsClients,
    /// What the `tx` thread's one client is connected for (it serves the service and the outlet
    /// one after the other).
    tx_client: Option<TxClient>,
    /// The `org` thread has a client open (from its first request to its `End`).
    org_client: bool,
    /// `TX_COOLDOWN_UNTIL` of the RTC memory: kept over a deep-sleep wake, lost with the power.
    pub tx_cooldown: Option<UnixSecs>,
    /// When each connection row was last read without a failure, in the RTC memory like the cool-down.
    pub conn_read: [Option<UnixSecs>; 2],
    /// The alarm of the clock chip as the last `Effect::SetAlarm` left it; kept over a deep-sleep
    /// wake like the chip's registers.
    pub alarm: Option<UnixSecs>,
    /// Every `StatsStore::Add` so far, in order; `stats()` is what the card holds.
    pub counted: Vec<Counted>,
    /// The time a clock sync that is on its way will set (told to the application with its result).
    synced_utc: Option<UnixSecs>,
    /// What the application asked the reset for (`Effect::Reset`): the request is in the settings,
    /// and [`World::reset_boot`] is the next start.
    pub reset_requested: Option<ResetScope>,
    /// How many times the application asked for `RESET › PAGE PASSWORD`: that
    /// reset is done at once and leaves no request.
    pub password_resets: u32,
    /// How many times the application asked for `RESET › USB FLASH`: the
    /// executor restarts into the ROM's download mode, with no request in the settings.
    pub download_restarts: u32,
    /// What `start` tells `ABOUT ›`, as the executor does at every start: [`about_facts`] unless a test changes it.
    pub about: AboutFacts,
    /// What `start` tells `UPDATE ›` as a picture, when `update_run` is `None`.
    pub update: Option<UpdateShown>,
    /// A's version: `start` then hands the application the update state (`upd_kv`), as the executor does.
    pub update_run: Option<Version>,
    /// The release source the look asks (the fake GitHub); clones share their state.
    pub releases: FakeReleases,
    /// The `upd.*` keys of the settings.
    pub upd_kv: MemUpd,
    /// A's slot and trial timer as the start sees them: `set_ota0(Ota0::New)` makes this boot a trial, `trial_timer()` is the armed restart.
    /// Clones share the state; a rebooted world keeps it.
    pub trial_hw: UpdHw,
    /// The file on the card as the scan finds it (`None`: no file).
    pub update_card: Option<CardOffer>,
    /// The version of the kept `OLD.BIN` as the scan reads it (`None`: no file).
    pub update_previous: Option<Version>,
    /// The update's jobs the application handed out, in order.
    pub update_jobs: Vec<UpdateJobLog>,
    /// The USB drive's side: the build's mode, the volume, how the card comes back (`world/drive.rs`).
    pub drive: DriveSim,
    /// What a look takes on the virtual clock.
    pub look_time: Millis,
    /// What the install thread tells and how it ends: the script `update_install` plays after `install_time`.
    pub install_script: update::InstallScript,
    /// An install thread holds a TLS client until its answer.
    install_client: bool,
    install_play: Option<update::InstallPlay>,
    /// The device lock's seven `lock.*` values as the encrypted settings hold them, told to the application at `start` as the executor
    /// does: an empty `Raw` (the default) is no lock, a damaged one closes the device. `None` leaves `LOCK` out of the tree (a test of
    /// the application before it is told).
    pub lock: Option<LockRaw>,
    /// A write of the lock's keys fails (the counter, the setup, the removal).
    pub lock_write_fails: bool,
    /// The compare of an entry is held on its worker until `release_compare` (the board takes seconds).
    pub lock_compare_held: bool,
    held_compare: Option<Check>,
    /// `card.on` and `card.key` as the store thread's job leaves them.
    pub card_setting: CardSetting,
    /// The card job stops after its first step until `release_card` (the board takes seconds).
    pub card_held: bool,
    held_card: Option<CardFormat>,
    /// The next card job fails at its second step.
    pub card_fails: Option<CardFailure>,
    card_draws: u8,
    /// The card in the slot is not the device's own plain card: a plain card while encryption is on, another device's
    /// header, a blank one. `None` mounts. A plain card is refused only while encryption is on and "Use plain for now" was not chosen.
    pub card_case: Option<Unreadable>,
    /// The secret the card in the slot was formatted with when it is another device's (`card_case` `AnotherDevice`): `CardJob::Adopt` checks
    /// the typed code against a header made from it. `None`: the slot holds no header of ours.
    pub card_foreign: Option<CardSecret>,
    /// The card holds the device's encrypted layout (a turn-on or "Format encrypted" ended on it).
    pub card_header: bool,
    /// The cards erased with the card's own command (the reset's and the formats').
    pub card_erases: u32,
    /// The application's answers to the page's card switch.
    pub card_replies: Log<(Ticket, CardReply)>,
    /// The salts the sim hands the lock (a counter: the firmware draws them from the random generator).
    lock_salts: u8,
    /// The telemetry session of a `fieldlog` build, fed the way the executor feeds it.
    pub field: Option<Session>,
    /// What the heap reads at each poll line of the field log.
    #[cfg(feature = "fieldlog")]
    pub heap: nota_core::fieldlog::HeapReading,
    /// When the poll timer stand-in fires next.
    #[cfg(feature = "fieldlog")]
    poll_at: Millis,
    /// The `app` thread's free stack after each event, for the stack-low line:
    /// `u32::MAX` while a test leaves it alone.
    #[cfg(feature = "fieldlog")]
    pub stack_free: u32,
}

/// The facts the sim's device tells `ABOUT ›` (the executor's at start): an open chip, A's version, no updater found in
/// the second slot (the board says the same until the updater's slot is read), and the project's and the backup's keys of
/// `tools/release/keys/` (a product build's; `dev-console` adds the development key).
pub fn about_facts() -> AboutFacts {
    let chip = ChipState::from_fuses(&Fuses::default());
    let built_in: Vec<(KeyName, [u8; 32])> = [
        (
            KeyName::Project,
            include_str!("../../../tools/release/keys/project.pub.pem"),
        ),
        (
            KeyName::Backup,
            include_str!("../../../tools/release/keys/backup.pub.pem"),
        ),
    ]
    .into_iter()
    .filter_map(|(name, pem)| key_digest(pem).ok().map(|digest| (name, digest)))
    .collect();
    AboutFacts {
        keys: trusted_keys(Some(&chip), &built_in, None),
        chip: Some(chip),
        firmware: FIRMWARE_VERSION,
        updater: None,
    }
}

impl World {
    /// A device that has just booted with `boot`, with `card` in the slot (`None` = no card). The
    /// settings hold the network of `boot`.
    pub fn new(boot: BootInfo, card: Option<MemVfs>) -> World {
        let clock = SimClock::new();
        let settings = SimSettings::new()
            .with_networks(&boot.networks)
            .with_ui(&boot.ui_settings);
        World {
            effects: Log::new(&clock),
            frames: Log::new(&clock),
            changes: Log::new(&clock),
            events: Log::new(&clock),
            replies: Log::new(&clock),
            card_replies: Log::new(&clock),
            clock,
            app: App::new(boot.clone()),
            boot,
            settings,
            sync: SimTimeSync::new(Err(TimeSyncError::Wifi)),
            rtc: SimRtc::default(),
            // a cell at 4.0 V: the pin sees half
            battery: SimBattery::new(2_000),
            power: SimPower::new(WakeReason::PowerOn),
            net: SimNet::new(),
            server: SimServer::default(),
            store_latency: Millis::new(5),
            sync_duration: Millis::new(5_000),
            codec_open: Millis::new(50),
            close_latency: Millis::new(50),
            utc_at_boot: Some(UnixSecs::new(1_760_000_000)),
            sleeps: Vec::new(),
            sleeps_cancelled: 0,
            tones: Vec::new(),
            last_capture: None,
            meter: LevelMeter::new(),
            playback: None,
            speaker: SimSink::new(),
            store: Store::new(card),
            pending: VecDeque::new(),
            left_behind: Vec::new(),
            capture_file: None,
            capture_free: 0,
            capture: None,
            stall: None,
            service: FakeService::new(),
            model: FakeModel::new(),
            outlet: FakeOutlet::new(),
            remotes: [FakeRemote::new(), FakeRemote::new()],
            conn_settings: [None, None],
            dav: None,
            graph: None,
            google: None,
            google_secret: None,
            secret_writes: 0,
            tokens: nota_core::connect::oauth::Tokens::new(),
            conversation: None,
            conn_secrets: [None, None],
            client_ids: ClientIds::default(),
            probes: Vec::new(),
            probe_time: Millis::new(1_200),
            driver: nota_core::connect::run::Driver::new(),
            tls: TlsClients::default(),
            tx_client: None,
            org_client: false,
            tx_cooldown: None,
            conn_read: [None, None],
            alarm: None,
            counted: Vec::new(),
            synced_utc: None,
            reset_requested: None,
            password_resets: 0,
            download_restarts: 0,
            about: about_facts(),
            update: None,
            update_run: None,
            releases: FakeReleases::new(),
            upd_kv: MemUpd::new(),
            trial_hw: UpdHw::new(),
            update_card: None,
            update_previous: None,
            update_jobs: Vec::new(),
            look_time: update::LOOK_TIME,
            drive: DriveSim::default(),
            install_script: update::InstallScript::default(),
            install_client: false,
            install_play: None,
            lock: Some(LockRaw::default()),
            lock_write_fails: false,
            lock_compare_held: false,
            held_compare: None,
            card_setting: CardSetting::default(),
            card_held: false,
            held_card: None,
            card_fails: None,
            card_draws: 0,
            card_case: None,
            card_header: false,
            card_foreign: None,
            card_erases: 0,
            lock_salts: 0,
            field: None,
            #[cfg(feature = "fieldlog")]
            heap: nota_core::fieldlog::HeapReading {
                free: 120_000,
                largest: 60_000,
                min: 90_000,
            },
            #[cfg(feature = "fieldlog")]
            poll_at: P_FLD_POLL_AWAKE,
            #[cfg(feature = "fieldlog")]
            stack_free: u32::MAX,
        }
    }

    /// Feeds a telemetry session with the field log from now on.
    pub fn with_field_log(mut self, boot: u32, wake: WakeReason, start: StartInfo) -> World {
        let mut session = Session::with_field(boot, wake, start);
        if let Some(field) = session.field_mut() {
            field.set_base(95);
        }
        self.field = Some(session);
        self
    }

    pub fn now(&self) -> Millis {
        self.clock.now()
    }

    /// Starts the application (the boot effects run now).
    pub fn start(&mut self) {
        let mut settings = self.settings.clone();
        self.app.set_transcription(TxBoot {
            transcribe: settings.transcribe().unwrap_or(false),
            key_set: settings.api_key().ok().flatten().is_some(),
            problem: settings.tx_problem().ok().flatten(),
            cooldown_until: self.tx_cooldown,
        });
        self.app.set_organise(settings.organise().unwrap_or(true));
        self.app
            .set_outlet(settings.outlet().unwrap_or(OutletSettings::DEFAULT));
        self.app
            .set_prices(settings.prices().unwrap_or(Prices::REFERENCE));
        self.app.set_vocab(settings.vocab().unwrap_or_default());
        self.app.set_ruler(crate::ruler::ruler);
        self.app.set_pager(crate::pager::pager());
        self.app.set_card_encrypted(self.card_setting.encrypted());
        self.app
            .set_card_plain_chosen(self.card_setting.plain_chosen());
        self.app.set_zone_name(settings.zone().ok().flatten());
        self.app
            .set_zone_reread(settings.zone_reread().ok().flatten());
        self.app.set_first_run(nota_core::setup::Facts {
            password: matches!(settings.password(), Ok(Some(_))),
            zone: settings.zone().ok().flatten().is_some(),
            done: settings.setup_done().unwrap_or(false),
            ..Default::default()
        });
        self.app.set_connections(self.conn_settings.clone());
        self.app.set_client_ids(self.client_ids.clone());
        self.app.set_conn_read(self.conn_read);
        self.app.set_about(self.about.clone());
        self.app.set_drive(self.drive.mode);
        match self.update_run.clone() {
            Some(running) => {
                let state = UpdState::load(&mut self.upd_kv.clone());
                self.app.set_update_state(state, running, Some(1));
            }
            None => self.app.set_update(self.update.clone()),
        }
        if let Some(raw) = &self.lock {
            self.app.set_lock(LockRecord::at_start(Ok(raw.clone())));
        }
        self.app.set_utc(self.utc_now());
        let fx = self.app.start(self.now());
        self.execute(fx);
    }

    /// The card in the slot, for checks on what is written there.
    pub fn card(&self) -> &MemVfs {
        &self.store.card
    }

    /// The device after a power loss and a fresh boot with the same configuration: the card as
    /// `keep` says, the settings (the volume) as the flash has them, nothing else carried over.
    pub fn reboot(&self, keep: Persistence) -> World {
        self.boot_with(self.boot_info(), keep, false)
    }

    /// The device after a deep-sleep wake: a full boot with button A still down, so the
    /// press that woke the device is consumed and does nothing.
    pub fn wake(&self, keep: Persistence) -> World {
        let mut boot = self.boot_info();
        boot.wake_press = vec![Button::A];
        boot.wake = Wake::Chord;
        self.boot_with(boot, keep, true)
    }

    /// The device after the short chord woke it while the hello screen was on the panel: both buttons are down, so the presses are consumed, and the start is the
    /// first one of a new owner. The wake gate's own rule (`nota_core::boot::wake_gate` with the
    /// `HELLO` flag) is tested in the core crate.
    pub fn wake_from_hello(&self, keep: Persistence) -> World {
        let mut boot = self.boot_info();
        boot.wake_press = vec![Button::A, Button::B];
        boot.wake = Wake::Hello;
        self.boot_with(boot, keep, true)
    }

    /// The device after a deep-sleep wake with A held to `P_HOLD`: the capture starts
    /// at once and the held press is consumed.
    pub fn wake_to_record(&self, keep: Persistence) -> World {
        let mut boot = self.boot_info();
        boot.wake_press = vec![Button::A];
        boot.wake = Wake::Record;
        self.boot_with(boot, keep, true)
    }

    /// The device after the clock chip's alarm woke it from deep sleep, the clock reading `at`: no button is down, so no press is consumed, and the chip keeps the alarm it held.
    pub fn wake_alarm(&self, keep: Persistence, at: UnixSecs) -> World {
        let mut boot = self.boot_info();
        boot.wake = Wake::Alarm;
        let mut world = self.boot_with(boot, keep, true);
        world.utc_at_boot = Some(at);
        world
    }

    /// The start after a reset was asked for: the steps of
    /// `nota_core::boot::reset_plan` for the stored request run on the fakes in their order,
    /// then the device boots into the state of a new one. `stop_after` is a power cut after that
    /// many steps: the world returned holds what those steps left, **the request still stored**,
    /// and is not started; calling `reset_boot` on it is the next boot. Without a request this is
    /// an ordinary [`World::reboot`].
    pub fn reset_boot(&self, keep: Persistence, stop_after: Option<usize>) -> World {
        let mut settings = self.settings.clone();
        let steps = reset_plan(settings.reset_request().ok().flatten());
        if steps.is_empty() {
            return self.reboot(keep);
        }
        let mut card = self.store.card.reboot(keep);
        let (mut utc, mut alarm, mut cooldown) = (self.utc_at_boot, self.alarm, self.tx_cooldown);
        let mut cleared = self.boot.clock == ClockState::NotSet;
        let mut slot = self.card_slot();
        let (mut conn_settings, mut conn_secrets) =
            (self.conn_settings.clone(), self.conn_secrets.clone());
        let mut client_ids = self.client_ids.clone();
        for (done, step) in steps.iter().enumerate() {
            if stop_after == Some(done) {
                break;
            }
            match step {
                ResetStep::ShowScreen | ResetStep::EraseCoreDump => {}
                ResetStep::DestroyCardKey => slot.destroy_key(),
                ResetStep::WipeCard => slot.wipe(&mut card),
                ResetStep::ClearClock => {
                    (utc, alarm, cooldown, cleared) = (None, None, None, true);
                }
                ResetStep::EraseSettings => {
                    settings.erase_all();
                    slot.setting = CardSetting::default();
                    (conn_settings, conn_secrets) = ([None, None], [None, None]);
                    client_ids = ClientIds::default();
                }
            }
        }
        let mut boot = self.boot_info_of(&settings);
        boot.wake = wake_of_restart(true);
        if cleared {
            boot.clock = ClockState::NotSet;
        }
        let mut world = World::new(boot, Some(card));
        slot.leave(&mut world);
        world.settings = settings;
        world.conn_settings = conn_settings;
        world.conn_secrets = conn_secrets;
        world.client_ids = client_ids;
        world.remotes = self.remotes.clone();
        (world.utc_at_boot, world.alarm, world.tx_cooldown) = (utc, alarm, cooldown);
        world
    }

    /// The boot information of the next boot: the same configuration, the volume, the network and
    /// the zone as the flash has them.
    fn boot_info(&self) -> BootInfo {
        self.boot_info_of(&self.settings)
    }

    fn boot_info_of(&self, flash: &SimSettings) -> BootInfo {
        let mut boot = self.boot.clone();
        let mut settings = flash.clone();
        boot.volume = VolumeLevel::from_stored(flash.stored_volume());
        boot.ui_settings = settings.ui_settings().unwrap_or_default();
        boot.networks = settings.networks().unwrap_or_default();
        if let Ok(Some(zone)) = settings.zone() {
            boot.tz = zone.rule();
        }
        boot
    }

    /// `rtc_kept`: the boot is a deep-sleep wake, so the RTC memory holds what it held.
    fn boot_with(&self, boot: BootInfo, keep: Persistence, rtc_kept: bool) -> World {
        let mut world = World::new(boot, Some(self.store.card.reboot(keep)));
        world.utc_at_boot = self.utc_at_boot;
        world.settings = self.settings.clone();
        world.remotes = self.remotes.clone();
        world.conn_settings = self.conn_settings.clone();
        world.conn_secrets = self.conn_secrets.clone();
        world.client_ids = self.client_ids.clone();
        world.dav = self.dav.clone();
        world.graph = self.graph.clone();
        world.google = self.google.clone();
        world.google_secret = self.google_secret.clone();
        world.lock = self.lock.clone();
        world.update_run = self.update_run.clone();
        world.releases = self.releases.clone();
        world.upd_kv = self.upd_kv.clone();
        world.trial_hw = self.trial_hw.clone();
        world.update_card = self.update_card.clone();
        world.card_setting = self.card_setting.clone();
        (world.card_case, world.card_header) = (self.card_case, self.card_header);
        world.card_foreign = self.card_foreign.clone();
        world.update_previous = self.update_previous.clone();
        world.look_time = self.look_time;
        world.install_script = self.install_script.clone();
        if rtc_kept {
            world.tx_cooldown = self.tx_cooldown;
            world.conn_read = self.conn_read;
            world.alarm = self.alarm;
        }
        world
    }

    /// Takes the card out: the next card access fails, the next probe says it is gone.
    pub fn remove_card(&mut self) {
        self.store.present = false;
        self.store.play_slot = None;
        self.store.card.cut_power();
    }

    /// Puts a card in (it is mounted at the next poll or load).
    pub fn insert_card(&mut self, card: MemVfs) {
        self.store = Store::new(Some(card));
    }

    /// The writer thread is stopped from `from` to `to` (the card stalls); blocks pile up in the
    /// pool meanwhile.
    pub fn stall_card(&mut self, from: Millis, to: Millis) {
        self.stall = Some((from, to));
    }

    /// Audio bytes the running capture has written to the file so far.
    pub fn capture_written(&self) -> Option<u64> {
        self.capture.as_ref().map(|c| c.writer.sink().written())
    }

    /// The samples the speaker got in the last playback.
    pub fn played_samples(&self) -> Vec<i16> {
        self.speaker.written()
    }

    /// What the speaker did in the last playback.
    pub fn speaker_state(&self) -> SpeakerState {
        self.speaker.state()
    }

    /// Schedules the edges of a script, starting now.
    pub fn play(&mut self, script: &Script) {
        let base = self.now();
        for edge in script.events() {
            self.schedule(
                base.saturating_add(edge.at),
                Event::Level(edge.button, edge.level),
            );
        }
    }

    /// A press of `button` now, held for `hold`.
    pub fn press(&mut self, button: Button, hold: Millis) {
        self.play(&Script::new().press(button, hold));
    }

    /// Delivers an event at `at` (not before now).
    pub fn schedule(&mut self, at: Millis, event: Event) {
        self.schedule_due(at, Due::Event(event));
    }

    fn schedule_due(&mut self, at: Millis, due: Due) {
        let at = at.max(self.now());
        let index = self.pending.iter().position(|(t, _)| *t > at);
        match index {
            Some(i) => self.pending.insert(i, (at, due)),
            None => self.pending.push_back((at, due)),
        }
    }

    /// Runs virtual time forward to `t`: scheduled events, the capture's steps and every deadline
    /// of the application are delivered in order.
    pub fn run_until(&mut self, t: Millis) {
        while self.step(t) {}
        self.clock.advance_to(t);
    }

    /// Delivers the next event, step of the capture or deadline if it falls at or before `t`; `false` when there is none
    /// (or a deadline was left behind). A scenario that cuts the power at every event steps with this.
    pub fn step(&mut self, t: Millis) -> bool {
        let due = self.pending.front().map(|(at, _)| *at);
        let deadline = self.app.next_deadline();
        let heap = self.heap_due();
        let Some(next) = [due, deadline, heap].into_iter().flatten().min() else {
            return false;
        };
        if next > t {
            return false;
        }
        self.clock.advance_to(next);
        if heap == Some(next) {
            self.heap_line();
            return true;
        }
        match self.pending.front() {
            Some((at, _)) if *at <= next => {
                if let Some((_, due)) = self.pending.pop_front() {
                    self.deliver(due);
                }
            }
            _ => {
                self.tick();
                if let Some(late) = self.app.next_deadline().filter(|d| *d <= self.now()) {
                    self.left_behind.push((self.now(), late));
                    // the firmware would spin here; the model stops so that a test can say so
                    return false;
                }
            }
        }
        true
    }

    /// `(now, deadline)` of every turn that left a deadline in the past: none in a
    /// healthy run.
    pub fn deadlines_left_behind(&self) -> &[(Millis, Millis)] {
        &self.left_behind
    }

    pub fn run_for(&mut self, by: Millis) {
        self.run_until(self.now().saturating_add(by));
    }

    /// The number of the selected recording.
    pub fn selected(&self) -> Option<u32> {
        self.app.list().selected_id().map(RecordingId::number)
    }

    /// The effects asked for so far.
    pub fn asked(&self) -> Vec<Effect> {
        self.effects.items()
    }

    /// A deadline of the application: the level of the capture goes in first when the recording
    /// tick is due, as in the firmware's executor.
    fn tick(&mut self) {
        if self.app.meter_due(self.now()) {
            let peak = self.meter.take();
            self.answer(Event::Meter(peak));
        }
        self.deliver(Due::Event(Event::Tick));
    }

    fn deliver(&mut self, due: Due) {
        match due {
            Due::Event(event) => self.answer(event),
            Due::AudioTick => self.audio_tick(),
            Due::FinishCapture => self.finish_capture(),
            Due::PlayTick => self.play_tick(),
        }
    }

    fn execute(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            self.effects.record(effect.clone());
            let now = self.now();
            if let Some(session) = self.field.as_mut() {
                session.effect(now, &effect);
                if let Effect::EnterDeepSleep(reason) = &effect {
                    session.sleep(now, *reason, self.alarm);
                }
            }
            match effect {
                Effect::Render => self.render(),
                Effect::Store(cmd) => self.store_command(cmd),
                Effect::Audio(cmd) => self.audio_command(cmd),
                Effect::RecordSyncFailure => {
                    let _ = self.settings.set_last_sync_failure(self.now().get() / 1000);
                }
                Effect::Net(NetCmd::SyncClock) => self.start_time_sync(),
                Effect::Net(cmd) => self.net_command(cmd),
                Effect::Tx(cmd) => self.tx_command(cmd),
                Effect::Org(cmd) => self.org_command(cmd),
                Effect::TxCooldown(until) => self.tx_cooldown = Some(until),
                Effect::ConnRead(slot, at) => {
                    self.conn_read[usize::from(slot.number()) - 1] = at;
                }
                Effect::SetAlarm(at) => self.alarm = at,
                Effect::Reset(ResetScope::Password) => {
                    // the executor's `reset_password`: erased at once, no request, no restart
                    let _ = self.persist(SettingsChange::RemovePassword);
                    self.password_resets += 1;
                }
                Effect::Reset(ResetScope::Download) => self.download_restarts += 1,
                Effect::Update(_)
                | Effect::UpdateLook(_)
                | Effect::UpdateScan(_)
                | Effect::UpdateWrite(_) => {
                    self.update_effect(effect);
                }
                Effect::Lock(cmd) => self.lock_command(cmd),
                Effect::Drive(cmd) => self.drive_command(cmd),
                Effect::ConnProbe(job) => self.conn_probe(*job),
                Effect::Reset(scope) => {
                    let _ = self.settings.set_reset_request(scope);
                    self.reset_requested = Some(scope);
                }
                Effect::WebReply(ticket, reply) => self.replies.record((ticket, reply)),
                Effect::WebCard(ticket, reply) => self.card_replies.record((ticket, reply)),
                Effect::PersistSettings(change) => {
                    let written = self.persist(change);
                    self.answer(Event::SettingsWritten(written));
                }
                Effect::QueryActivity => {
                    let activity = self.server.activity(self.now());
                    self.schedule(self.now(), Event::Web(WebEvent::Activity(activity)));
                }
                Effect::MeasureBattery => {
                    let samples = self.battery.sample_mv(P_BAT_SAMPLES).unwrap_or_default();
                    self.answer(Event::BatterySamples(samples));
                }
                Effect::SetClock(utc) => {
                    let written = self.set_clock(utc);
                    self.answer(Event::ClockWritten(written));
                }
                Effect::EnterDeepSleep(reason) => match self.power.enter_deep_sleep() {
                    SleepOutcome::Resumed => self.sleeps.push((self.now(), reason)),
                    SleepOutcome::Refused => self.schedule(self.now(), Event::SleepRefused),
                },
                Effect::CancelSleep => self.sleeps_cancelled += 1,
            }
        }
    }

    /// The held compare finishes: its answer reaches the application.
    pub fn release_compare(&mut self) {
        if let Some(check) = self.held_compare.take() {
            self.answer(Event::Lock(LockEvent::Checked(check.run())));
        }
    }

    /// The executor's way with the lock's keys: written at once and answered in the same step, the salts a counter.
    fn lock_command(&mut self, cmd: LockCmd) {
        if let (LockCmd::Verify(check), true) = (&cmd, self.lock_compare_held) {
            self.held_compare = Some((**check).clone());
            return;
        }
        let failed = SettingsError::Storage;
        let event = match cmd {
            _ if self.lock_write_fails => match cmd {
                LockCmd::Write(_) => LockEvent::Written(Err(failed)),
                LockCmd::Make(_) => LockEvent::Made(Err(failed)),
                LockCmd::Remove => LockEvent::Removed(Err(failed)),
                LockCmd::Verify(check) => LockEvent::Checked(check.run()),
            },
            LockCmd::Write(writes) => {
                writes.apply(self.lock.get_or_insert_with(LockRaw::default));
                LockEvent::Written(Ok(()))
            }
            LockCmd::Verify(check) => LockEvent::Checked(check.run()),
            LockCmd::Make(setup) => {
                let salts = [
                    [self.lock_salts.wrapping_add(1); SALT_LEN],
                    [self.lock_salts.wrapping_add(2); SALT_LEN],
                ];
                self.lock_salts = self.lock_salts.wrapping_add(2);
                let made = LockRecord::setup(
                    &setup.pattern,
                    salts[0],
                    &setup.pin,
                    salts[1],
                    setup.options.wipe,
                    setup.options.titles,
                );
                match made {
                    Ok(record) => {
                        self.lock = Some(record.to_raw());
                        LockEvent::Made(Ok(Box::new(record)))
                    }
                    Err(_) => LockEvent::Made(Err(SettingsError::Refused)),
                }
            }
            LockCmd::Remove => {
                self.lock = Some(LockRaw::default());
                LockEvent::Removed(Ok(()))
            }
        };
        self.answer(Event::Lock(event));
    }

    /// Measures the battery, then draws what the application shows.
    fn render(&mut self) {
        let samples = self.battery.sample_mv(P_BAT_SAMPLES).unwrap_or_default();
        self.answer(Event::BatterySamples(samples));
        self.app.set_utc(self.utc_now());
        let view = self.app.view();
        let now = self.now();
        if let Some(session) = self.field.as_mut() {
            session.shown(now, &view);
        }
        self.frames.record(view);
        self.changes.record(self.app.take_change());
        self.schedule(self.now(), Event::Display(DisplayEvent::Done));
    }

    /// An answer the executor gives in the same work step (no thread in between).
    fn answer(&mut self, event: Event) {
        self.events.record(event.clone());
        if matches!(
            event,
            Event::Update(UpdateEvent::Looked(_) | UpdateEvent::Installed(_))
        ) && self.install_client
        {
            self.install_client = false;
            self.tls.close();
        } else if matches!(
            event,
            Event::Update(UpdateEvent::Looked(_)) | Event::ConnProbe(_)
        ) {
            self.tls.close();
        }
        let now = self.now();
        // as the executor does: the application is told the time the sync set before the result
        if event == Event::Net(NetEvent::Sync(Ok(()))) {
            if let Some(utc) = self.synced_utc.take() {
                self.utc_at_boot = Some(UnixSecs::new(utc.get() - (now.get() / 1000) as i64));
                self.app.set_utc_at(now, Some(utc));
            }
        }
        if let Some(session) = self.field.as_mut() {
            session.event(now, &event);
        }
        let played = matches!(event, Event::Update(UpdateEvent::Run(_)));
        let more = self.app.handle(now, event);
        #[cfg(feature = "fieldlog")]
        self.feed_field_v4(now);
        self.execute(more);
        if played {
            self.install_next();
        }
        #[cfg(feature = "fieldlog")]
        self.flush_field();
        let icon = self.app.web().icon();
        if let Some(session) = self.field.as_mut() {
            session.web(now, icon);
        }
    }

    /// What the executor adds for the field log of a `fieldlog` build: the gestures the step
    /// classified and the `app` thread's stack after it.
    #[cfg(feature = "fieldlog")]
    fn feed_field_v4(&mut self, now: Millis) {
        let Some(session) = self.field.as_mut() else {
            return;
        };
        session.gestures(now, self.app.last_gestures());
        session.notes(now, self.app.field_notes());
        session.app_stack_free(now, self.stack_free);
    }

    /// What the executor does after a step: the lines the field log wants handed on go to the
    /// card as `StoreCmd::FieldAppend`.
    #[cfg(feature = "fieldlog")]
    fn flush_field(&mut self) {
        let block = self
            .field
            .as_mut()
            .and_then(Session::field_mut)
            .and_then(|field| field.take_flush());
        if let Some(block) = block {
            self.store_command(StoreCmd::FieldAppend(block));
        }
    }

    /// When the stand-in of the firmware's poll timer fires next, on the executor's
    /// clock: every `P_FLD_POLL_AWAKE` from the start, while the device is awake.
    #[cfg(feature = "fieldlog")]
    fn heap_due(&mut self) -> Option<Millis> {
        if !self.sleeps.is_empty() || self.field.is_none() {
            return None;
        }
        Some(self.poll_at.max(self.now()))
    }

    #[cfg(not(feature = "fieldlog"))]
    fn heap_due(&mut self) -> Option<Millis> {
        None
    }

    /// The timer's callback and the `app` thread's turn: one poll line with the reading the test
    /// set for the heap, one thread's stack, a cell at 3 912 mV and the 80 MHz clock.
    #[cfg(feature = "fieldlog")]
    fn heap_line(&mut self) {
        use nota_core::fieldlog::{PollReading, Thread};
        let now = self.now();
        self.poll_at = self.poll_at.max(now).saturating_add(P_FLD_POLL_AWAKE);
        let reading = PollReading {
            heap: self.heap,
            stacks: vec![(Thread::App, 2_000)],
            mv: Some(3_912),
            mhz: Some(80),
            us: None,
        };
        if let Some(session) = self.field.as_mut() {
            if let Some(up) = session.field_mut().map(|f| f.up_of(now)) {
                session.poll(up, &reading);
            }
        }
    }

    #[cfg(not(feature = "fieldlog"))]
    fn heap_line(&mut self) {}

    /// A command to the `net` thread. Web mode starts the server with the radio; `Stop` ends it,
    /// and the answers still on their way from before (a join that was not finished) are dropped
    /// with the radio.
    fn net_command(&mut self, cmd: NetCmd) {
        match cmd {
            NetCmd::StartHome { .. } | NetCmd::StartHotspot { .. } | NetCmd::OpenWeb
                if !self.server.is_running() =>
            {
                self.server.start(self.now());
            }
            NetCmd::CloseWeb => self.server.stop(),
            NetCmd::Stop => {
                self.tls.radio_stopped();
                self.server.stop();
                self.drop_tx_client();
                self.drop_org_client();
                self.pending
                    .retain(|(_, due)| !matches!(due, Due::Event(Event::Net(_))));
            }
            _ => {}
        }
        for (delay, event) in self.net.command(&cmd) {
            self.schedule(self.now().saturating_add(delay), Event::Net(event));
        }
    }

    /// A browser asked the server for something now (a page or a file).
    pub fn visit(&mut self) {
        self.server.request(self.now());
    }

    /// A change of the agenda as the application's own flows make it: the record is
    /// checked against the agenda in memory and sent to the card, and memory follows when the
    /// store has answered. The result is the record's number or why it was not sent.
    pub fn commit(&mut self, op: Op) -> Result<u64, CommitError> {
        let src = op.default_source();
        self.commit_by(src, op)
    }

    /// [`World::commit`] with the source the record names.
    pub fn commit_by(&mut self, src: Src, op: Op) -> Result<u64, CommitError> {
        let at = self.utc_now().unwrap_or(UnixSecs::new(0));
        let mut effects = Vec::new();
        let sent = self.app.agenda_commit(at, src, op, &mut effects);
        self.execute(effects);
        sent
    }

    /// A read's batch for the App to apply, now; the report is `world.app.conn_applied()`.
    pub fn conn_apply(&mut self, order: nota_core::app::ConnApply) {
        let mut effects = Vec::new();
        self.app.conn_apply(self.now(), order, &mut effects);
        self.execute(effects);
    }

    /// `ANSWER` on a question as the Questions screen will call it: the answer recording
    /// starts now, and the capture ends as any other (a long A).
    pub fn answer_question(&mut self, question: QuestionId) -> Result<(), AnswerRefused> {
        let mut effects = Vec::new();
        let sent = self.app.answer_question(self.now(), question, &mut effects);
        self.execute(effects);
        sent
    }

    /// `PLAY` on a question that has an answer recording.
    pub fn play_answer(&mut self, question: QuestionId) -> Result<(), AnswerRefused> {
        let mut effects = Vec::new();
        let sent = self.app.play_answer(self.now(), question, &mut effects);
        self.execute(effects);
        sent
    }

    /// A page request that needs the application (a delete, a setting, the clock), now: it
    /// counts as a visit, and the answer lands in [`World::replies`].
    pub fn request(&mut self, event: WebEvent) {
        self.visit();
        self.schedule(self.now(), Event::Web(event));
    }

    /// The application's answer to `ticket`, if it gave one.
    pub fn reply_to(&self, ticket: Ticket) -> Option<WebReply> {
        self.replies
            .items()
            .into_iter()
            .find(|(t, _)| *t == ticket)
            .map(|(_, reply)| reply)
    }

    /// Something the `net` thread reports by itself (a lost connection, a joined phone), now.
    pub fn net_event(&mut self, event: NetEvent) {
        self.schedule(self.now(), Event::Net(event));
    }

    /// One flash write on the `app` thread, as the firmware executor does it.
    fn persist(&mut self, change: SettingsChange) -> Result<(), SettingsError> {
        match change {
            SettingsChange::Connection { slot, settings } => {
                let n = usize::from(slot.number()) - 1;
                if settings.is_none() {
                    let secret = self.conn_secrets[n].take();
                    let tasks = self.conn_settings[1].as_mut().filter(|t| t.same_account);
                    if let (nota_core::connect::Slot::Cal, Some(tasks)) = (slot, tasks) {
                        tasks.same_account = false;
                        self.conn_secrets[1] = secret;
                    }
                }
                self.conn_settings[n] = settings.map(|settings| *settings);
                Ok(())
            }
            SettingsChange::ConnectCalDav {
                slot,
                settings,
                password,
            } => {
                let n = usize::from(slot.number()) - 1;
                self.conn_secrets[n] = Some(password);
                self.conn_settings[n] = Some(*settings);
                Ok(())
            }
            SettingsChange::ConnectOAuth {
                slot,
                settings,
                refresh,
                tasks,
            } => {
                let n = usize::from(slot.number()) - 1;
                self.conn_secrets[n] = Some(refresh);
                self.conn_settings[n] = Some(*settings);
                if let Some(tasks) = tasks {
                    self.conn_settings[1] = Some(*tasks);
                }
                Ok(())
            }
            SettingsChange::ConnSecret { slot, secret } => {
                self.secret_writes += 1;
                let same = self.conn_settings[usize::from(slot.number()) - 1]
                    .as_ref()
                    .is_some_and(|s| s.same_account);
                let owner = slot.secret_owner(same);
                self.conn_secrets[usize::from(owner.number()) - 1] = Some(secret);
                Ok(())
            }
            SettingsChange::ClientApp {
                kind,
                id,
                tenant,
                secret,
            } => self
                .client_ids
                .apply(kind, &id, &tenant, secret.is_some())
                .map_err(|_| SettingsError::Refused),
            change => self.settings.apply(change),
        }
    }

    /// The clock from the browser: the chip is written and the time the store stamps files with
    /// follows.
    fn set_clock(&mut self, utc: UnixSecs) -> Result<(), RtcError> {
        self.rtc.write_utc(utc)?;
        self.utc_at_boot = Some(UnixSecs::new(utc.get() - (self.now().get() / 1000) as i64));
        Ok(())
    }

    fn start_time_sync(&mut self) {
        let deadline = self.now().saturating_add(P_TIMESYNC_TIMEOUT);
        let result = match self.sync.run(deadline) {
            Ok(utc) => self.rtc.write_utc(utc).map_err(|e| match e {
                RtcError::Bus | RtcError::Verify => TimeSyncError::Rtc,
            }),
            Err(e) => Err(e),
        };
        let at = self.now().saturating_add(self.sync_duration);
        // the system time jumps to the server's when the answer is in, not before
        self.synced_utc = match (&result, self.rtc.writes().last()) {
            (Ok(()), Some(&utc)) => Some(utc),
            _ => None,
        };
        self.schedule(at, Event::Net(NetEvent::Sync(result)));
    }

    fn reply(&mut self, event: StoreEvent) {
        let at = self.now().saturating_add(self.store_latency);
        self.schedule(at, Event::Store(event));
    }

    /// The UTC time now, as the store reads it; `None` while the clock is not set.
    fn utc_now(&self) -> Option<UnixSecs> {
        if self.app.clock() != ClockState::Set {
            return None;
        }
        self.utc_at_boot
            .map(|boot| UnixSecs::new(boot.get() + (self.now().get() / 1000) as i64))
    }

    fn store_command(&mut self, cmd: StoreCmd) {
        if self.drive.running {
            self.drive.store_touched += 1;
        }
        match cmd {
            StoreCmd::LoadList { .. } if self.card_refusal().is_some() => {
                self.reply_refused();
            }
            StoreCmd::LoadList { .. } => match self.store.scan() {
                Ok(()) => {
                    let ids = self.store.lib.ids().to_vec();
                    if let Ok(entries) = transcript::scan(&mut self.store.lib) {
                        self.reply(StoreEvent::TxStates(entries));
                    }
                    let last = stats::read(&mut self.store.card.clone())
                        .map(|read| read.stats.last_status())
                        .unwrap_or_default();
                    self.reply(StoreEvent::Last(last));
                    if let Ok(entries) = agenda::org_entries(&mut self.store.lib) {
                        let since = stats::read(&mut self.store.card.clone())
                            .ok()
                            .and_then(|read| read.stats.org_since());
                        let unmentioned = agenda::org_unmentioned(&mut self.store.lib, &entries)
                            .unwrap_or_default();
                        self.reply(StoreEvent::OrgCard(OrgCard { since, unmentioned }));
                        self.reply(StoreEvent::OrgStates(entries));
                    }
                    let index = agenda::load_index(&mut self.store.card.clone());
                    self.reply(StoreEvent::Index(index));
                    self.open_outbox();
                    self.reply(StoreEvent::ListLoaded { ids });
                }
                Err(_) => self.reply(StoreEvent::NoCard),
            },
            StoreCmd::Fetch(ids) => {
                let fetched = self.store.lib.meta(&ids);
                self.reply(StoreEvent::MetaLoaded {
                    found: fetched.found,
                    unusable: fetched.unusable,
                });
            }
            StoreCmd::Probe => {
                if !self.store.present || self.store.card.is_dead() {
                    self.reply(StoreEvent::CardLost);
                }
            }
            StoreCmd::Mount if self.store.present && self.card_refusal().is_some() => {
                self.reply_refused();
            }
            StoreCmd::Mount => {
                if self.store.present && self.store.scan().is_ok() {
                    self.reply(StoreEvent::CardAppeared);
                }
            }
            StoreCmd::Unmount => {}
            StoreCmd::Card(job) => self.card_job(job),
            StoreCmd::BeginCapture => self.begin_capture(),
            StoreCmd::OpenPlayback(id) => self.open_playback(id),
            StoreCmd::Delete(id) => self.delete_recording(id),
            StoreCmd::Tx(write) => self.tx_write(write),
            StoreCmd::Agenda(cmd) => self.agenda_command(cmd),
            StoreCmd::Transcript(id) => self.read_transcript_view(id),
            StoreCmd::Outlet(cmd) => self.outlet_command(&cmd),
            StoreCmd::Stats(cmd) => self.stats_command(&cmd),
            StoreCmd::Conn(cmd) => {
                let event = self.conn_command(&cmd);
                self.reply(StoreEvent::Conn(event));
            }
            #[cfg(feature = "fieldlog")]
            StoreCmd::FieldAppend(block) => {
                if self.store.present {
                    let vfs = self.store.lib.vfs_mut();
                    let _ = nota_storage::fieldlog::append_events(vfs, block.text(), None);
                }
            }
        }
    }

    /// The outbox after a list load: the marks and the recordings to report go to the `app`
    /// right before the list.
    fn open_outbox(&mut self) {
        let at = self.utc_now().unwrap_or(UnixSecs::new(0));
        let opened = outbox::open(&mut self.store.lib, at, Epoch(0), &mut || {});
        if let Ok(mut opened) = opened {
            // an outlet that was never on has nothing to say (and writes nothing)
            if opened.outbox.exists() {
                self.reply(StoreEvent::Outlet(opened.event));
            }
            // a recording kept while a request is out reloads the list: its answer still counts
            if let Some(mut previous) = self.store.outbox.take() {
                opened.outbox.inherit_flight(&mut previous);
            }
            self.store.outbox = Some(opened.outbox);
        }
    }

    /// `STATS.JSN`: as the `store` thread does it, no answer; a missing or dead card
    /// loses the order. Every usage added is also kept in `counted`, in order, even when the
    /// card could not take it. `Read` is answered with the file as it is, empty
    /// without a card.
    fn stats_command(&mut self, cmd: &StatsStore) {
        match cmd {
            StatsStore::Add(counted) => self.counted.push(*counted),
            StatsStore::Read => {
                let stats = if self.store.present {
                    self.stats()
                } else {
                    nota_core::stats::Stats::new()
                };
                self.reply(StoreEvent::Stats(Box::new(stats)));
                return;
            }
            StatsStore::Stamp(..) | StatsStore::OrgSince(_) | StatsStore::Last(_) => {}
        }
        let mut card = self.store.card.clone();
        if self.store.present && !card.is_dead() {
            let _ = stats::run(&mut card, cmd);
        }
    }

    /// An order for `NOTA/CONN/`; a missing or dead card fails it.
    fn conn_command(&mut self, cmd: &ConnStore) -> ConnEvent {
        if self.store.present && !self.store.card.is_dead() {
            nota_storage::conn::run(self.store.lib.vfs_mut(), cmd).0
        } else {
            nota_storage::conn::failed(cmd)
        }
    }

    /// The other side of a connection row.
    pub fn remote(&mut self, slot: nota_core::connect::Slot) -> &mut FakeRemote {
        &mut self.remotes[usize::from(slot.number()) - 1]
    }

    /// A row's settings change while the device runs (the page) or are given before it starts (the NVS).
    pub fn set_connection(
        &mut self,
        slot: nota_core::connect::Slot,
        settings: Option<ConnSettings>,
    ) {
        self.conn_settings[usize::from(slot.number()) - 1].clone_from(&settings);
        let mut fx = Vec::new();
        self.app.set_connection(self.now(), slot, settings, &mut fx);
        self.execute(fx);
    }

    /// Runs the order on the card now and returns the answer, for a test that looks at `NOTA/CONN/` without an app
    /// that asks (the app gets no copy).
    pub fn store_conn(&mut self, cmd: &ConnStore) -> ConnEvent {
        self.conn_command(cmd)
    }

    /// `STATS.JSN` as the card holds it now (empty without a card or a file).
    pub fn stats(&self) -> nota_core::stats::Stats {
        let mut card = self.store.card.clone();
        stats::read(&mut card)
            .map(|read| read.stats)
            .unwrap_or_default()
    }

    /// The four last times of the status page, as the `store` thread answers the page's query:
    /// the stats file's two and the outbox state's two.
    pub fn last_times(&self) -> nota_core::stats::LastTimes {
        let mut card = self.store.card.clone();
        stats::last_times(
            &mut card,
            self.store.outbox.as_ref().map(|o| &o.state().last),
        )
    }

    /// An order for the outbox; a dead or missing card fails the ones with an answer.
    fn outlet_command(&mut self, cmd: &OutletStore) {
        let usable = self.store.present && !self.store.card.is_dead();
        if usable && self.store.outbox.is_none() {
            let at = self.utc_now().unwrap_or(UnixSecs::new(0));
            let opened = outbox::open(&mut self.store.lib, at, Epoch(0), &mut || {});
            self.store.outbox = opened.ok().map(|opened| opened.outbox);
        }
        // the epoch is drawn when the radio has run: a request is built only inside a session
        let epoch = match cmd {
            OutletStore::Build { .. } => OUTLET_EPOCH,
            _ => Epoch(0),
        };
        let answer = match (&mut self.store.outbox, usable) {
            (Some(outbox), true) => outbox::run(outbox, &mut self.store.lib, cmd, epoch),
            _ => match cmd {
                OutletStore::Append { .. } | OutletStore::Start { .. } => Some(OutletEvent::Failed),
                OutletStore::Build { .. } => Some(OutletEvent::BuildFailed),
                // a card that is gone knows no memo: the run ends at its first append
                OutletStore::Known(_) => Some(OutletEvent::Known(Vec::new())),
                // the card cannot give the line: the page is told it is not there
                OutletStore::Undo(UndoStore::Read(n)) => {
                    Some(OutletEvent::UndoRead { n: *n, line: None })
                }
                OutletStore::Withdraw(_)
                | OutletStore::Settle { .. }
                | OutletStore::Tidy
                | OutletStore::Clear { .. }
                | OutletStore::Status
                | OutletStore::DropAudio
                | OutletStore::Command(_)
                | OutletStore::Undo(_) => None,
            },
        };
        if let Some(event) = answer {
            self.reply(StoreEvent::Outlet(event));
        }
    }

    /// The master copy's files, by `nota_storage::agenda` on the shared card: a
    /// dead or missing card fails the commands that have an answer and loses the others.
    fn agenda_command(&mut self, cmd: AgendaStore) {
        let mut card = self.store.card.clone();
        let usable = self.store.present && !card.is_dead();
        let answer = match cmd {
            AgendaStore::Load if !usable => Some(StoreEvent::AgendaFailed(AgendaFailure::Load)),
            AgendaStore::Load => Some(match self.load_agenda(&mut card) {
                Ok((folded, tail, journal_len)) => StoreEvent::AgendaLoaded {
                    agenda: LoadedAgenda::with_tail(folded.agenda, tail),
                    seq: folded.seq,
                    journal_len,
                },
                Err(e) => StoreEvent::AgendaFailed(agenda::load_failure(&e)),
            }),
            AgendaStore::Append(record) => Some(
                match agenda::append(&mut card, &record)
                    .and_then(|()| agenda::journal_len(&mut card))
                {
                    Ok(journal_len) if usable => StoreEvent::Appended {
                        seq: record.seq,
                        journal_len,
                    },
                    _ => StoreEvent::AgendaFailed(AgendaFailure::Append),
                },
            ),
            AgendaStore::Compact {
                snapshot, image, ..
            } => Some(match agenda::compact_text(&mut card, snapshot.as_str()) {
                Ok(()) if usable => {
                    let _ = match image {
                        Some(image) => {
                            agenda::write_image_until(&mut card, image.as_bytes(), &mut || true)
                        }
                        None => agenda::remove_image(&mut card),
                    };
                    StoreEvent::Compacted
                }
                _ => StoreEvent::AgendaFailed(AgendaFailure::Compact),
            }),
            AgendaStore::WriteResult(id, text) => {
                let _ = agenda::write_result_text(&mut card, id, text.as_str());
                None
            }
            AgendaStore::WriteIndex(text) => {
                let _ = agenda::write_index(&mut card, text.as_str());
                None
            }
            AgendaStore::MarkOrg { id, state, at } => {
                let _ = agenda::write_org_state(&mut card, id, &agenda::org_line(state, at));
                None
            }
            AgendaStore::ClearOrg(id) => {
                let _ = agenda::remove_org_state(&mut card, id);
                None
            }
            AgendaStore::ReadMemo(id) => {
                let recorded_at = self.store.lib.find(id).and_then(|meta| meta.recorded_at());
                let transcript = transcript::read_transcript(&mut card, id)
                    .ok()
                    .map(Payload::new);
                let audio = transcript::read_stored(&mut card, id)
                    .ok()
                    .flatten()
                    .and_then(|stored| stored.audio());
                Some(StoreEvent::MemoRead {
                    id,
                    recorded_at,
                    transcript,
                    audio,
                })
            }
        };
        if let Some(event) = answer {
            self.reply(event);
        }
    }

    /// The master copy folded up to what the outbox derived, and the records after it.
    fn load_agenda(
        &self,
        card: &mut MemVfs,
    ) -> io::Result<(
        nota_core::agenda::journal::Folded,
        Vec<nota_core::agenda::journal::Record>,
        u64,
    )> {
        let (folded, tail, journal_len, _) =
            agenda::load_folded_to(card, self.store.fold_to(), &mut || {})?;
        Ok((folded, tail, journal_len))
    }

    /// The store's part of a capture start: the card and its free space, the next number, the
    /// file with its header.
    fn begin_capture(&mut self) {
        if !self.store.present || self.store.card.is_dead() {
            self.reply(StoreEvent::CaptureRefused(CaptureRefusal::NoCard));
            return;
        }
        let free = self.store.card.free_bytes();
        if !may_start_capture(free) {
            self.reply(StoreEvent::CaptureRefused(CaptureRefusal::Full));
            return;
        }
        let started_at = self.utc_now();
        match CaptureFile::create(&mut self.store.lib, started_at) {
            Ok(file) => {
                let id = file.id();
                self.capture_file = Some(file);
                self.capture_free = free;
                self.reply(StoreEvent::CaptureReady {
                    id,
                    started_at,
                    free_bytes: free,
                });
            }
            Err(CaptureError::NumbersExhausted) => {
                self.reply(StoreEvent::CaptureRefused(CaptureRefusal::Full));
            }
            Err(CaptureError::Io(_)) => self.reply(StoreEvent::CaptureRefused(CaptureRefusal::Io)),
        }
    }

    fn audio_command(&mut self, cmd: AudioCmd) {
        match cmd {
            AudioCmd::StartCapture { .. } => self.start_capture_audio(),
            AudioCmd::StopCapture(reason) => {
                if let Some(capture) = &self.capture {
                    capture.session.request_stop(reason);
                }
            }
            AudioCmd::Tone(kind) => {
                self.tones.push((self.now(), kind));
                let done = self.now().saturating_add(Millis::new(150));
                self.schedule(done, Event::Audio(AudioEvent::ToneDone));
            }
            AudioCmd::StartPlayback { volume, .. } => self.start_playback(volume),
            AudioCmd::Pause => self.pause_playback(),
            AudioCmd::Resume => self.resume_playback(),
            AudioCmd::SetVolume(level) => self.set_playback_volume(level),
            AudioCmd::Stop => self.stop_playback(),
        }
    }

    /// The store opens the recording: the header is repaired and the length is measured.
    /// The reader waits in the play slot for the stream thread.
    fn open_playback(&mut self, id: RecordingId) {
        if !self.store.present || self.store.card.is_dead() {
            self.reply(StoreEvent::PlaybackFailed);
            return;
        }
        match self.store.lib.open_playback(id) {
            Ok(reader) => {
                let duration_secs = reader.duration_secs();
                self.store.play_slot = Some(reader);
                self.reply(StoreEvent::PlaybackReady { id, duration_secs });
            }
            Err(_) => self.reply(StoreEvent::PlaybackFailed),
        }
    }

    /// The store removes the recording with the files that belong to it.
    fn delete_recording(&mut self, id: RecordingId) {
        if !self.store.present || self.store.card.is_dead() {
            self.reply(StoreEvent::DeleteFailed);
            return;
        }
        let removed = self.store.lib.delete(id);
        // the transcript and the state line go with the recording, and the open copy
        // of its result and its organise state with them
        let mut card = self.store.card.clone();
        let tidied = transcript::remove_all(&mut card, id)
            .and(agenda::remove_result(&mut card, id))
            .and(agenda::remove_org_state(&mut card, id));
        match removed.and(tidied) {
            Ok(()) => self.reply(StoreEvent::Deleted(id)),
            Err(_) => self.reply(StoreEvent::DeleteFailed),
        }
    }

    /// A command to the `tx` thread: the fake service answers after its latencies, the fake
    /// outlet the outlet's requests. A cancelled request or a stopped thread takes its
    /// answers with it.
    fn tx_command(&mut self, cmd: TxCmd) {
        let memo = match &cmd {
            TxCmd::Upload { id, .. } => self.store.lib.find(*id).map(|m| m.size_bytes()),
            _ => None,
        };
        match &cmd {
            TxCmd::Cancel(id) => self
                .pending
                .retain(|(_, due)| !is_tx_event_of(due, Some(*id))),
            TxCmd::End => self.pending.retain(|(_, due)| !is_tx_event_of(due, None)),
            // a capture in web mode drops the outlet's request in flight with its answer and
            // the connection; the thread says nothing
            TxCmd::Hold => {
                self.pending
                    .retain(|(_, due)| !matches!(due, Due::Event(Event::Tx(TxEvent::Outlet(_)))));
                if self.tx_client == Some(TxClient::Outlet) {
                    self.drop_tx_client();
                }
                self.conn_hold();
            }
            _ => {}
        }
        match &cmd {
            TxCmd::Upload { .. } => self.tx_client_for(TxClient::Service),
            TxCmd::Close | TxCmd::End => self.drop_tx_client(),
            TxCmd::Deliver(request) => return self.outlet_request(Sent::Delivery, request),
            TxCmd::Pull(request) => return self.outlet_request(Sent::Pull, request),
            TxCmd::Test(request) => return self.outlet_request(Sent::Test, request),
            TxCmd::Audio(request) => return self.outlet_audio(request),
            TxCmd::Conn(order) => return self.conn_order(order),
            _ => {}
        }
        let now = self.now();
        for (delay, event) in self.service.command(&cmd, now, memo) {
            self.schedule(now.saturating_add(delay), Event::Tx(event));
        }
    }

    /// The outlet's request goes to the user's n8n; the class of what comes back is the `tx`
    /// thread's report, after the time the wire and the server take.
    fn outlet_request(&mut self, sent: Sent, request: &Request) {
        self.tx_client_for(TxClient::Outlet);
        let now = self.now();
        let answer = self
            .outlet
            .command(now, OutletSent::Json(request.body.as_bytes()));
        let status = match &answer.outcome {
            OutletOutcome::Http(http) => Some(http.status),
            OutletOutcome::Failed(_) => None,
        };
        let reply = OutletReply {
            sent,
            answer: answer.outcome.classified(),
            status,
        };
        self.schedule(
            now.saturating_add(answer.after),
            Event::Tx(TxEvent::Outlet(reply)),
        );
    }

    /// The audio of one memo goes to the user's n8n: the `meta` part and the file's
    /// size, the time the wire takes at the outlet's rate. A recording that is not on the card
    /// any more is a lost request, as on the board.
    fn outlet_audio(&mut self, request: &AudioRequest) {
        self.tx_client_for(TxClient::Outlet);
        let now = self.now();
        let sent = Sent::Audio(request.id);
        let Some(bytes) = self.store.lib.find(request.id).map(|m| m.size_bytes()) else {
            let reply = OutletReply {
                sent,
                answer: classify_failure(Transport::Lost),
                status: None,
            };
            return self.schedule(now, Event::Tx(TxEvent::Outlet(reply)));
        };
        let answer = self.outlet.command(
            now,
            OutletSent::Audio {
                meta: request.meta.as_bytes(),
                bytes,
            },
        );
        let status = match &answer.outcome {
            OutletOutcome::Http(http) => Some(http.status),
            OutletOutcome::Failed(_) => None,
        };
        let reply = OutletReply {
            sent,
            answer: answer.outcome.classified_audio(),
            status,
        };
        self.schedule(
            now.saturating_add(answer.after),
            Event::Tx(TxEvent::Outlet(reply)),
        );
    }

    /// The `tx` thread connects for `owner`; a client open for the other one is dropped first.
    fn tx_client_for(&mut self, owner: TxClient) {
        if self.tx_client == Some(owner) {
            return;
        }
        self.drop_tx_client();
        match owner {
            TxClient::Service => self.tls.open(),
            TxClient::Outlet => self.tls.open_outlet(),
            TxClient::Conn => self.tls.open_conn(),
        }
        self.tx_client = Some(owner);
    }

    fn drop_tx_client(&mut self) {
        match self.tx_client.take() {
            Some(TxClient::Service) => self.tls.close(),
            Some(TxClient::Outlet) => self.tls.close_outlet(),
            Some(TxClient::Conn) => self.tls.close_conn(),
            None => {}
        }
    }

    fn drop_org_client(&mut self) {
        if std::mem::take(&mut self.org_client) {
            self.tls.close();
        }
    }

    /// A command to the `org` thread: the fake model answers after its thinking time. A cancelled
    /// request or a stopped thread takes its answer with it.
    fn org_command(&mut self, cmd: OrgCmd) {
        match &cmd {
            OrgCmd::Cancel(job) => self.drop_org_answers(Some(*job)),
            OrgCmd::End => {
                self.drop_org_answers(None);
                self.drop_org_client();
            }
            OrgCmd::Send { .. } => {
                if !std::mem::replace(&mut self.org_client, true) {
                    self.tls.open();
                }
            }
        }
        let now = self.now();
        for (delay, event) in self.model.command(&cmd, now) {
            self.schedule(now.saturating_add(delay), Event::Org(event));
        }
    }

    fn drop_org_answers(&mut self, job: Option<RecordingId>) {
        self.pending.retain(|(_, due)| match due {
            Due::Event(Event::Org(event)) => !is_answer_of(event, job),
            _ => true,
        });
    }

    /// The whole transcript for the transcript view: a dead or missing card is a
    /// card error, as on the device.
    fn read_transcript_view(&mut self, id: RecordingId) {
        let mut card = self.store.card.clone();
        let result = if self.store.present && !card.is_dead() {
            transcript::read_view(&mut card, id, K_TRANSCRIPT_VIEW_MAX.get())
        } else {
            Err(TranscriptError::Card)
        };
        self.reply(StoreEvent::Transcript(id, result));
    }

    /// A transcript or a state line written by the `store` thread.
    fn tx_write(&mut self, write: TxStore) {
        let mut card = self.store.card.clone();
        match write {
            TxStore::Mark(id, stored) => {
                let _ = transcript::write_state(&mut card, id, &stored);
            }
            TxStore::MarkDoneQueued(id, done, at) => {
                let _ = agenda::write_done_queued(&mut card, id, &done, at);
            }
            TxStore::WriteTranscript(id, text) => {
                match transcript::write_transcript(&mut card, id, &text) {
                    Ok(()) => self.reply(StoreEvent::TranscriptWritten(id)),
                    Err(_) => self.reply(StoreEvent::TxWriteFailed(id)),
                }
            }
            TxStore::Preview(id) => {
                let text = transcript::read_preview(&mut card, id, K_TX_PREVIEW_BYTES.get())
                    .map(|excerpt| excerpt.text)
                    .unwrap_or_default();
                self.reply(StoreEvent::Preview(id, Excerpt::new(text)));
            }
        }
    }

    /// The audio thread starts: the codec opens, the reader fills the pool and the session plays.
    fn start_playback(&mut self, volume: VolumeLevel) {
        if !self.store.present || self.store.card.is_dead() {
            self.schedule(self.now(), Event::Audio(AudioEvent::PlaybackFailed));
            return;
        }
        // the reader is taken once: a second start needs a new `OpenPlayback`
        let Some(reader) = self.store.play_slot.take() else {
            self.schedule(self.now(), Event::Audio(AudioEvent::PlaybackFailed));
            return;
        };
        self.speaker.reset();
        let pool = BlockPool::standard();
        let signal = PlaybackSignal::new();
        let mut session =
            PlaybackSession::new(pool.clone(), self.speaker.clone(), signal.clone(), volume);
        if session.start().is_err() {
            self.schedule(self.now(), Event::Audio(AudioEvent::PlaybackFailed));
            return;
        }
        self.playback = Some(Playback {
            session,
            reader: Some(reader),
            pool,
            signal,
        });
        // the codec is open: the audio starts
        let at = self.now().saturating_add(self.codec_open);
        self.schedule(at, Event::Audio(AudioEvent::PlaybackStarted));
        self.schedule_due(at, Due::PlayTick);
    }

    /// Button B paused: the output is closed, the position is kept.
    fn pause_playback(&mut self) {
        let Some(play) = self.playback.as_mut() else {
            return;
        };
        let _ = play.session.pause();
    }

    /// Button B resumed: the output opens again at the position.
    fn resume_playback(&mut self) {
        let Some(play) = self.playback.as_mut() else {
            return;
        };
        if play.session.resume().is_err() {
            return;
        }
        let at = self.now().saturating_add(Millis::new(PLAY_CHUNK_MS));
        self.schedule_due(at, Due::PlayTick);
    }

    /// The volume step: it takes effect at once.
    fn set_playback_volume(&mut self, level: VolumeLevel) {
        let Some(play) = self.playback.as_mut() else {
            return;
        };
        let _ = play.session.set_volume(level);
    }

    /// The playback was stopped: the output is closed and the file is closed with it, so the
    /// file may be deleted.
    fn stop_playback(&mut self) {
        if let Some(mut play) = self.playback.take() {
            let _ = play.session.stop();
            play.reader = None;
        }
        self.schedule(self.now(), Event::Audio(AudioEvent::Stopped));
    }

    /// One chunk of the playback: the reader fills the pool (the stream thread), the session
    /// plays 64 ms of it (the audio thread).
    fn play_tick(&mut self) {
        let Some(play) = self.playback.as_mut() else {
            return;
        };
        match play.session.phase() {
            PlaybackPhase::Playing => fill_pool(play),
            PlaybackPhase::Tail => {}
            // paused: the output is closed and nothing is played
            _ => return,
        }
        let result = play.session.play(PLAY_CHUNK);
        match result {
            Ok(PlaybackEvent::Continue) => {
                let at = self.now().saturating_add(Millis::new(PLAY_CHUNK_MS));
                self.schedule_due(at, Due::PlayTick);
            }
            Ok(PlaybackEvent::Ended) => {
                self.playback = None;
                self.schedule(self.now(), Event::Audio(AudioEvent::PlaybackEnded));
            }
            Err(_) => {
                self.playback = None;
                self.schedule(self.now(), Event::Audio(AudioEvent::PlaybackFailed));
            }
        }
    }

    /// The audio thread starts: the codec opens, then the microphone is read in chunks of 20 ms.
    fn start_capture_audio(&mut self) {
        let Some(file) = self.capture_file.take() else {
            return;
        };
        let pool = BlockPool::standard();
        let signal = CaptureSignal::new();
        let warm = warm_samples(tone(ToneKind::Start).len());
        self.capture = Some(Capture {
            session: CaptureSession::new(pool.clone(), signal.clone(), warm)
                .with_meter(self.meter.clone()),
            writer: CaptureWriter::new(pool.clone(), signal.clone(), file, self.capture_free),
            signal,
            pool,
            next_sample: 0,
            started: false,
            ending: false,
        });
        let first_read = self.now().saturating_add(self.codec_open);
        self.schedule_due(first_read, Due::AudioTick);
    }

    fn writer_runs(&self) -> bool {
        !matches!(self.stall, Some((from, to)) if from <= self.now() && self.now() < to)
    }

    fn audio_tick(&mut self) {
        let runs = self.writer_runs();
        let now = self.now();
        let Some(capture) = self.capture.as_mut() else {
            return;
        };
        let chunk: Vec<i16> = (capture.next_sample..capture.next_sample + CHUNK_SAMPLES)
            .map(|i| i as u16 as i16)
            .collect();
        capture.next_sample += CHUNK_SAMPLES;
        let phase = capture.session.push(&chunk);
        if runs {
            capture.writer.service();
        }
        let started = phase == Phase::Running && !capture.started;
        capture.started |= started;
        let ending = phase == Phase::Draining && !capture.ending;
        capture.ending |= ending;
        if started {
            self.schedule(now, Event::Audio(AudioEvent::CaptureStarted));
        }
        if ending {
            let at = now.saturating_add(self.close_latency);
            self.schedule_due(at, Due::FinishCapture);
        } else if phase != Phase::Draining {
            self.schedule_due(now.saturating_add(Millis::new(CHUNK_MS)), Due::AudioTick);
        }
    }

    /// The audio side ended: flush, let the writer drain, close the file (`finish`) and report.
    fn finish_capture(&mut self) {
        let Some(mut capture) = self.capture.take() else {
            return;
        };
        capture.session.finish();
        while capture.writer.service() != WriterState::Done {}
        self.last_capture = Some(CaptureReport {
            end: capture.signal.reason().unwrap_or(CaptureEnd::User),
            overruns: capture.pool.overruns(),
            low_water: capture.pool.low_water(),
            checkpoints: capture.writer.checkpoints(),
            warm_samples: capture.session.discarded_samples(),
        });
        let end = capture.signal.reason().unwrap_or(CaptureEnd::User);
        let finished = capture.writer.into_sink().finish(self.store.lib.vfs_mut());
        self.schedule(
            self.now(),
            Event::Audio(AudioEvent::CaptureFinished {
                id: finished.id,
                samples: finished.samples,
                end,
                kept: finished.kept,
            }),
        );
    }
}

/// The stream thread of a playback: the reader fills the free blocks of the pool. When the file
/// is read the pool is closed, so the session knows that the data is over.
fn fill_pool(play: &mut Playback) {
    while let Some(mut block) = play.pool.take_free() {
        let Some(reader) = play.reader.as_mut() else {
            play.pool.recycle(block);
            break;
        };
        match reader.read_block(block.spare_mut()) {
            Ok(0) => {
                play.pool.recycle(block);
                play.reader = None;
                play.pool.close();
                break;
            }
            Ok(n) => {
                block.set_len(n);
                play.pool.push_full(block);
            }
            Err(_) => {
                play.pool.recycle(block);
                play.reader = None;
                play.signal.fail();
                play.pool.close();
                break;
            }
        }
    }
}

/// A convenience for scenarios: a card with recordings of known size on it.
/// Whether `due` is an answer or a progress report of the `tx` thread (of memo `id`, or of any).
fn is_tx_event_of(due: &Due, id: Option<RecordingId>) -> bool {
    match due {
        Due::Event(Event::Tx(
            TxEvent::Answer { id: of, .. } | TxEvent::Progress { id: of, .. },
        )) => id.is_none_or(|wanted| wanted == *of),
        Due::Event(Event::Tx(TxEvent::Outlet(_) | TxEvent::Conn(_))) => id.is_none(),
        _ => false,
    }
}

pub fn card_with(recordings: &[(u32, u64)]) -> MemVfs {
    use nota_core::wav::encode_header;
    let card = MemVfs::new();
    for &(number, pcm_bytes) in recordings {
        let id = RecordingId::new(number).unwrap_or(RecordingId::FIRST);
        let mut bytes = encode_header(pcm_bytes as u32).to_vec();
        bytes.resize(44 + pcm_bytes as usize, 0);
        card.put(
            &format!("{}/{}", nota_core::card_root!(), id.file_name()),
            &bytes,
        );
    }
    card
}

#[cfg(test)]
mod tests {
    use nota_core::settings::{NetworkInput, Networks, ZoneName};
    use nota_core::tz::UTC;
    use nota_core::web::{HotspotReason, JoinError};

    use nota_core::app::OrgEvent;
    use nota_core::organise::rounds::Wire;

    use super::*;
    use crate::clock::ms;
    use crate::net::{home, home_network, Radio};

    fn world() -> World {
        let boot = BootInfo {
            clock: ClockState::Set,
            sync_allowed: false,
            networks: home_network(),
            wake: Wake::PowerOn,
            tz: UTC,
            volume: VolumeLevel::DEFAULT,
            // the tutorial of the first boot has its own scenario (app_map)
            ui_settings: nota_core::settings::UiSettings {
                tutorial_seen: true,
                ..nota_core::settings::UiSettings::DEFAULT
            },
            wake_press: Vec::new(),
            supported: true,
        };
        World::new(boot, Some(MemVfs::new()))
    }

    /// The `Net` events waiting in the queue, with their time.
    fn net_events(world: &World) -> Vec<(u64, NetEvent)> {
        world
            .pending
            .iter()
            .filter_map(|(at, due)| match due {
                Due::Event(Event::Net(event)) => Some((at.get(), event.clone())),
                _ => None,
            })
            .collect()
    }

    /// The transcript answers waiting in the queue.
    fn transcript_answers(world: &World) -> Vec<StoreEvent> {
        world
            .pending
            .iter()
            .filter_map(|(_, due)| match due {
                Due::Event(Event::Store(event @ StoreEvent::Transcript(..))) => Some(event.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_transcript_command_answers_with_the_text_a_missing_file_or_a_card_error() {
        let mut world = world();
        let id = |n| RecordingId::new(n).unwrap();
        world
            .card()
            .put(nota_core::card_path!("R0000007.TXT"), b"Hallo Welt");
        world.execute(vec![
            Effect::Store(StoreCmd::Transcript(id(7))),
            Effect::Store(StoreCmd::Transcript(id(8))),
        ]);
        let answers = transcript_answers(&world);
        assert_eq!(answers.len(), 2);
        assert!(matches!(&answers[0],
            StoreEvent::Transcript(i, Ok(text)) if *i == id(7) && text.as_str() == "Hallo Welt"));
        assert_eq!(
            answers[1],
            StoreEvent::Transcript(id(8), Err(TranscriptError::Missing))
        );
        world.remove_card();
        world.pending.clear();
        world.execute(vec![Effect::Store(StoreCmd::Transcript(id(7)))]);
        assert_eq!(
            transcript_answers(&world),
            [StoreEvent::Transcript(id(7), Err(TranscriptError::Card))]
        );
    }

    #[test]
    fn the_settings_of_the_boot_are_in_the_flash_and_a_reboot_reads_them_back() {
        let mut world = world();
        assert_eq!(world.settings.networks(), Ok(home_network()));
        world.execute(vec![
            Effect::PersistSettings(SettingsChange::RemoveNetwork(home().ssid)),
            Effect::PersistSettings(SettingsChange::SetZone(
                ZoneName::parse("Europe/Berlin").unwrap(),
            )),
        ]);
        assert_eq!(world.settings.networks(), Ok(Networks::new()));
        let next = world.reboot(Persistence::Synced);
        assert_eq!(next.boot.networks, Networks::new());
        assert_ne!(next.boot.tz, UTC, "the saved zone is the next boot's");
        assert!(!world.wake(Persistence::Synced).boot.wake_press.is_empty());
        assert_eq!(world.wake(Persistence::Synced).boot.wake, Wake::Chord);
    }

    #[test]
    fn an_alarm_wake_has_no_press_keeps_the_alarm_and_reads_the_clock_it_is_given() {
        let mut world = world();
        world.alarm = Some(UnixSecs::new(1_760_000_600));
        let woken = world.wake_alarm(Persistence::Synced, UnixSecs::new(1_760_000_601));
        assert_eq!(woken.boot.wake, Wake::Alarm);
        assert!(woken.boot.wake_press.is_empty(), "no button woke it");
        assert_eq!(woken.alarm, Some(UnixSecs::new(1_760_000_600)));
        assert_eq!(woken.utc_at_boot, Some(UnixSecs::new(1_760_000_601)));
        assert_eq!(
            world.reboot(Persistence::Synced).alarm,
            None,
            "a power cut clears it"
        );
    }

    #[test]
    fn a_saved_network_keeps_its_password_when_the_field_is_left_empty() {
        let mut world = world();
        let input = NetworkInput::parse("Home", "").unwrap();
        world.execute(vec![Effect::PersistSettings(SettingsChange::SaveNetwork(
            input,
        ))]);
        assert_eq!(world.settings.networks(), Ok(home_network()));
        assert!(world
            .asked()
            .iter()
            .all(|e| matches!(e, Effect::PersistSettings(_))));
    }

    /// The `Org` events waiting in the queue, with their time.
    fn org_events(world: &World) -> Vec<(u64, OrgEvent)> {
        world
            .pending
            .iter()
            .filter_map(|(at, due)| match due {
                Due::Event(Event::Org(event)) => Some((at.get(), event.clone())),
                _ => None,
            })
            .collect()
    }

    fn send(n: u32) -> Effect {
        Effect::Org(OrgCmd::Send {
            job: RecordingId::new(n).unwrap(),
            round: 1,
            wire: Wire::Round1,
            body: b"{}".to_vec(),
        })
    }

    #[test]
    fn org_requests_are_answered_after_the_thinking_time_and_a_cancel_or_end_drops_the_answer() {
        let mut world = world();
        world.execute(vec![send(1), send(2)]);
        let answers = org_events(&world);
        assert_eq!(answers.len(), 2);
        assert!(answers.iter().all(|(at, _)| *at == 2_500), "{answers:?}");

        world.execute(vec![Effect::Org(OrgCmd::Cancel(
            RecordingId::new(1).unwrap(),
        ))]);
        let events = org_events(&world);
        assert!(
            matches!(
                events[..],
                [
                    (20, OrgEvent::Cancelled(_)),
                    (2_500, OrgEvent::Answer { .. })
                ]
            ),
            "{events:?}"
        );

        world.execute(vec![Effect::Org(OrgCmd::End)]);
        let events = org_events(&world);
        assert!(
            matches!(
                events[..],
                [(20, OrgEvent::Cancelled(_)), (20, OrgEvent::Ended)]
            ),
            "the answer of the other memo is gone: {events:?}"
        );
        assert_eq!(world.model.requests().len(), 2);
    }

    #[test]
    fn net_commands_are_answered_after_their_latency_and_a_stop_drops_what_was_on_its_way() {
        let mut world = world();
        world.net.in_range = vec![home()];
        world.execute(vec![Effect::Net(NetCmd::StartHome {
            networks: home_network(),
        })]);
        assert!(world.server.is_running());
        assert_eq!(world.net.radio(), Radio::Station);
        let events = net_events(&world);
        assert!(
            matches!(events[..], [(3_000, NetEvent::Joined { .. })]),
            "{events:?}"
        );
        world.execute(vec![Effect::Net(NetCmd::Stop)]);
        assert_eq!(net_events(&world), [(300, NetEvent::Stopped)]);
        assert!(!world.server.is_running());
        world.execute(vec![Effect::Net(NetCmd::StartHotspot {
            reason: HotspotReason::Setup,
        })]);
        assert!(matches!(
            net_events(&world)[1],
            (800, NetEvent::HotspotUp { .. })
        ));
        world.net.in_range.clear();
        world.execute(vec![Effect::Net(NetCmd::JoinFromSetup { network: home() })]);
        assert_eq!(
            net_events(&world)[2],
            (3_000, NetEvent::JoinFailed(JoinError::NotFound))
        );
        assert_eq!(world.asked().len(), 4, "every effect is recorded");
    }

    #[test]
    fn the_boot_sync_and_the_web_sync_are_one_command() {
        let mut world = world();
        world.sync.set_result(Ok(UnixSecs::new(1_760_000_000)));
        world.execute(vec![Effect::Net(NetCmd::SyncClock)]);
        assert_eq!(net_events(&world), [(5_000, NetEvent::Sync(Ok(())))]);
        assert_eq!(world.rtc.writes(), [UnixSecs::new(1_760_000_000)]);
    }

    #[test]
    fn activity_battery_clock_and_replies_are_served() {
        let mut world = world();
        world.server.start(ms(0));
        world.clock.advance_to(ms(70_000));
        world.visit();
        world.clock.advance_to(ms(100_000));
        world.execute(vec![Effect::QueryActivity]);
        let queued: Vec<_> = world.pending.iter().map(|(at, d)| (at.get(), d)).collect();
        assert!(matches!(
            queued[..],
            [(100_000, Due::Event(Event::Web(WebEvent::Activity(a))))]
                if a.idle_for == ms(30_000) && a.transfers == 0
        ));
        let frames = world.frames.len();
        world.execute(vec![Effect::MeasureBattery]);
        assert_eq!(world.battery.samples_taken(), P_BAT_SAMPLES);
        assert_eq!(world.frames.len(), frames, "a measurement draws nothing");
        world.execute(vec![Effect::SetClock(UnixSecs::new(1_800_000_100))]);
        assert_eq!(world.rtc.writes(), [UnixSecs::new(1_800_000_100)]);
        assert_eq!(world.utc_at_boot, Some(UnixSecs::new(1_800_000_000)));
        world.execute(vec![Effect::WebReply(Ticket::new(7), WebReply::Saved)]);
        assert_eq!(world.replies.items(), [(Ticket::new(7), WebReply::Saved)]);
    }
}
