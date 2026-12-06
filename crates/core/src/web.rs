// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Web mode: when the radio, the server and the page run, and when they stop.
//!
//! [`WebMode`] is pure: the application calls one method per input with the time and acts on the
//! [`WebOutput`]s it returns, in order; it arms one timer for [`WebMode::next_deadline`]. Which
//! screen may show a "show" output is the application's rule (a join result during a
//! capture, a playback or a prompt changes the icon only). The vocabulary the application, the
//! `net` thread and the page share is here too: [`NetCmd`], [`NetEvent`], [`WebEvent`],
//! [`WebReply`], [`Ticket`].

use std::fmt;
use std::net::Ipv4Addr;
use std::sync::Arc;

use crate::agenda::edit::Edit;
use crate::agenda::model::{ChangeId, QuestionId};
use crate::boot::ResetScope;
use crate::cardcrypt::CardAsk;
use crate::connect::oauth::Connect;
use crate::connect::{Back, Epoch, First, Seeds, SetupAsk, Slot};
use crate::data::import::MergePlan;
use crate::params::{
    K_AP_ALPHABET, K_AP_LINGER, K_WEB_TICK, P_AP_NAME, P_AP_PASS_LEN, P_HOSTNAME, P_JOIN_TIMEOUT,
    P_WEB_BAT_MIN, P_WEB_IDLE,
};
use crate::ports::TimeSyncError;
use crate::recording::RecordingId;
use crate::settings::{Invalid, Network, Networks, Secret, SettingsChange, Ssid};
use crate::time::{Millis, UnixSecs};
use crate::vocab::VocabEdit;

/// Why the hotspot runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotspotReason {
    /// The device is not set up.
    Setup,
    /// The home network could not be joined.
    Fallback,
}

/// Why joining the home network failed (shown on the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JoinError {
    NotFound,
    WrongPassword,
    /// `P_JOIN_TIMEOUT` ran out.
    Timeout,
    /// Joined, but no address came.
    NoAddress,
    Failed,
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            JoinError::NotFound => "the network was not found",
            JoinError::WrongPassword => "the password was not accepted",
            JoinError::Timeout => "joining took too long",
            JoinError::NoAddress => "the network gave no address",
            JoinError::Failed => "joining failed",
        })
    }
}

/// The hotspot as the setup screen shows it; the password is shown on the panel only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApInfo {
    pub ssid: String,
    pub pass: Secret<String>,
    pub addr: Ipv4Addr,
}

/// What the application asks the `net` thread to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetCmd {
    /// Scan once and join the strongest of the saved networks that was found.
    StartHome {
        networks: Networks,
    },
    StartHotspot {
        reason: HotspotReason,
    },
    /// Keep the hotspot and join the saved network next to it.
    JoinFromSetup {
        network: Network,
    },
    /// Scan once and join the strongest of the saved networks that was found, as `StartHome`,
    /// but start no server and no name announcement: a transcription session.
    StartSync {
        networks: Networks,
    },
    /// Start the server and the name announcement on a station a sync session has joined; the
    /// answer is `NetEvent::WebUp`.
    OpenWeb,
    /// Stop the server and the announcement but keep the station; the answer is
    /// `NetEvent::WebDown`.
    CloseWeb,
    /// Sync the clock over the joined network.
    SyncClock,
    /// The `K_AP_LINGER` after a setup join is over: the hotspot closes, the station stays.
    CloseHotspot,
    /// Stop the server, the name announcement and Wi-Fi completely.
    Stop,
}

/// What the `net` thread reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetEvent {
    Joined {
        ip: Ipv4Addr,
        ssid: Ssid,
    },
    JoinFailed(JoinError),
    HotspotUp {
        ap: ApInfo,
    },
    /// Devices joined to the hotspot now.
    ApStations(u8),
    Lost,
    Rejoined,
    /// Everything is down (after `NetCmd::Stop`, or the radio failed).
    Stopped,
    Sync(Result<(), TimeSyncError>),
    /// The name in use on the home network.
    MdnsName(String),
    /// The server runs on the station of a sync session (the answer to `NetCmd::OpenWeb`).
    WebUp,
    /// The server is down, the station stays (the answer to `NetCmd::CloseWeb`).
    WebDown,
}

/// Pairs a page request with the application's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ticket(u32);

impl Ticket {
    pub const fn new(n: u32) -> Ticket {
        Ticket(n)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The server's activity, read when the idle deadline expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    /// Time since the last request (or since the server started).
    pub idle_for: Millis,
    /// Recordings being sent to a browser now.
    pub transfers: u32,
}

/// What the page asks of one connection row ([`WebEvent::Conn`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnAsk {
    /// The switch *Remind me of these on the device*.
    Remind(bool),
    /// The answer of the first-sync question, until the first read has ended.
    First(First),
    /// **Disconnect**: the secrets go from the settings, the links of the connection are dropped.
    Disconnect,
    /// The calendars or lists the account offers, for the choose step of an OAuth row: answered `Saved` when a session
    /// was asked for; the answer is read with `App::conn_offered`.
    List,
}

/// What the page asks the application (through the device backend).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebEvent {
    DeleteRequested {
        ticket: Ticket,
        id: RecordingId,
    },
    Settings {
        ticket: Ticket,
        change: SettingsChange,
    },
    SetClock {
        ticket: Ticket,
        utc: UnixSecs,
    },
    /// The memo detail's **process again**: the first step the memo
    /// has no result for (the transcription, else the organising) is put back in its queue.
    /// Answered `Saved`, `AlreadyGone`, or `Failed` for a memo with nothing left to do.
    ProcessAgain {
        ticket: Ticket,
        id: RecordingId,
    },
    /// The vocabulary list's **add** or **remove**: the application
    /// applies the edit to the list it holds (the page's view may be a moment old), stores the
    /// result and answers `Saved`; `Invalid(Invalid::Vocab(..))` names a refused word,
    /// `AlreadyGone` a remove of a word that is gone, `Failed` a write that failed. The words are
    /// never logged.
    Vocab {
        ticket: Ticket,
        edit: VocabEdit,
    },
    /// **Transcribe all not yet transcribed**; `count` is what the confirmation named, and a
    /// different number now changes nothing.
    TranscribeAll {
        ticket: Ticket,
        count: u32,
    },
    /// **Retry** of a pending service problem.
    Retry {
        ticket: Ticket,
    },
    /// **Check key**: `Saved` = the check runs, `Failed` = it cannot run now.
    CheckKey {
        ticket: Ticket,
    },
    /// The page's **Check now** for an update: `Saved` = the look runs or waits for the session that holds the radio, `Failed`
    /// = it cannot run now (the hotspot, no update state).
    UpdateCheck {
        ticket: Ticket,
    },
    /// The page's **Install** after its question: `Saved` = the run began (it may wait for a session that holds the
    /// radio), `Failed` = it cannot run now (the device checked the conditions again).
    UpdateStart {
        ticket: Ticket,
        pick: crate::update::job::Pick,
    },
    /// The page's card switch: answered with `Effect::WebCard`.
    Card {
        ticket: Ticket,
        ask: CardAsk,
    },
    /// The page's update channel: written and effective at the next look.
    UpdateChannel {
        ticket: Ticket,
        channel: crate::params::UpdateChannel,
    },
    /// The page's **reset** after both of its questions: answered `Saved` when
    /// the request is made, the restart follows.
    Reset {
        ticket: Ticket,
        scope: ResetScope,
    },
    /// The answer to [`WebOutput::QueryActivity`].
    Activity(Activity),
    /// A worker of the page wants to read the application's state (the agenda, the organise queue):
    /// the executor runs the read the worker registered under `ticket` against the application
    /// before the event reaches it, and the application itself does nothing with it.
    Read {
        ticket: Ticket,
    },
    /// An edit of a task or event: saved when the card has the
    /// record, refused with `ChangedSince` when the item's stamp is not the one the form saw.
    Edit {
        ticket: Ticket,
        edit: Box<Edit>,
    },
    /// **Undo** of a change; `anyway` after the page showed `Changed since`.
    Undo {
        ticket: Ticket,
        change: ChangeId,
        anyway: bool,
    },
    /// **Undo** of the re-read the first zone save made.
    ZoneUndo {
        ticket: Ticket,
    },
    /// **Drop** of a question.
    DropQuestion {
        ticket: Ticket,
        question: QuestionId,
    },
    /// **Yes** on a question with one candidate.
    Yes {
        ticket: Ticket,
        question: QuestionId,
    },
    /// **Pick** one of the two days of the small hours' question: `n` is 1 or 2.
    QuestionPick {
        ticket: Ticket,
        question: QuestionId,
        n: u8,
    },
    /// **Organise all not yet organised**; `count` is what the confirmation named.
    OrganiseAll {
        ticket: Ticket,
        count: u32,
    },
    /// The delete of a memo that made tasks or events, with the answer to the second question
    /// : `keep_items` leaves them as `source deleted`.
    DeleteMemo {
        ticket: Ticket,
        id: RecordingId,
        keep_items: bool,
    },
    /// The page's **Clear**: the outbox is emptied through the `store`;
    /// answered `Saved` when the order is given.
    OutletClear {
        ticket: Ticket,
    },
    /// The page's **Send test**: a test request heads the next outlet
    /// request of a `WebMode` session; answered `Saved` when it is under way, `Failed` on the
    /// hotspot, without a URL or token, or while another test runs. The result is read from
    /// `App::outlet_test`.
    OutletTest {
        ticket: Ticket,
    },
    /// The page's **Sync now**: a `WebMode` session reads every ready connection.
    /// Answered `Saved` when it is under way or owed to the session that runs, `Failed` on the hotspot or without
    /// the home network and when no connection is ready.
    ConnSyncNow {
        ticket: Ticket,
    },
    /// A change of a connection row from the page's Connections group: answered
    /// `Saved` when it is stored, `Failed` when it cannot be made now (no such connection, a session of the connectors
    /// runs, the card or the settings refused it).
    Conn {
        ticket: Ticket,
        slot: Slot,
        ask: ConnAsk,
    },
    /// A step of the CalDAV set-up from the page: the look at the server, the confirmation of another
    /// host, the choice. Answered `Saved` when the step is under way or stored (the look's result is read from
    /// `App::conn_setup`), `Failed` when it cannot be made now. `epoch` is the identity a new connection takes.
    ConnSetup {
        ticket: Ticket,
        slot: Slot,
        ask: Box<SetupAsk>,
        epoch: Epoch,
    },
    /// **Connect** of a Google or Microsoft row: the state and the verifier are made from `seeds`; `host` is
    /// the request's `Host` header and `own` the device's own name or address, for the way back (`SignState::begin`).
    /// Answered `Saved` when the browser may be sent on (the address is `App::conn_authorize_url`), `Failed` otherwise.
    ConnConnect {
        ticket: Ticket,
        connect: Connect,
        host: Option<String>,
        own: String,
        seeds: Seeds,
    },
    /// The browser came back with `state` and a code or the provider's error, by the back page's script or by the paste
    /// : answered `Saved` when the state was the one made, unused and young enough (the code is then
    /// the redeem's, `App::conn_redeem`), `Failed` when it was not (nothing changes).
    ConnFinish {
        ticket: Ticket,
        /// The state the browser carried: a secret until it is used (`Debug` shows `***`).
        state: Secret<String>,
        back: Back,
    },
    /// The page's **Send existing data**: the lines of the confirmation
    /// are put into the outbox in slices; `lines` is the count it named, `audio` the box for the
    /// recordings' audio. Answered `Saved` when the run starts, `ChangedSince` when the count is
    /// not the one named, `Failed` when it cannot start (the outlet off, not loaded, no clock, a
    /// run under way).
    OutletExisting {
        ticket: Ticket,
        lines: u32,
        audio: bool,
    },
    /// The page's **Undo** of change `n` in *Changes from n8n*: a page
    /// edit from the line's before-row. Answered `Saved` when the card has the record,
    /// `ChangedSince` when the item was edited since (ask again with `anyway`), `AlreadyGone` when
    /// the change is not listed, was undone or its item is gone, `Invalid` when the item's old
    /// values no longer fit (a project that was deleted), `Failed` otherwise.
    OutletUndo {
        ticket: Ticket,
        n: u32,
        anyway: bool,
    },
    /// The preview's **Import**: the plan the page kept is
    /// queued behind the edits in flight; `settings` is the box of the file's settings. Answered
    /// `Saved` once the card has the record (the settings follow it), `ChangedSince` when the
    /// agenda moved since the plan was made ("The list changed. Preview again.").
    Import {
        ticket: Ticket,
        plan: KeptPlan,
        settings: bool,
    },
}

/// A data file's plan as the page keeps it for `K_IMP_HOLD`. Two are equal when
/// they are the same plan.
#[derive(Debug, Clone)]
pub struct KeptPlan(pub Arc<MergePlan>);

impl PartialEq for KeptPlan {
    fn eq(&self, other: &KeptPlan) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for KeptPlan {}

/// The application's answer to a page request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebReply {
    Deleted,
    AlreadyGone,
    /// The device plays the recording or prompts to delete it.
    InUse,
    Saved,
    /// Saved, and the record made the task, event or project with this number.
    SavedAs(u32),
    Invalid(Invalid),
    Failed,
    /// The agenda is at `P_CAPACITY` for the kind of item the edit adds: nothing was saved.
    Full,
    /// The item or the change was edited since the request saw it.
    ChangedSince,
    /// A memo that made tasks or events asks the second question first; nothing was
    /// deleted.
    HasItems {
        tasks: u16,
        events: u16,
    },
}

/// The header icon while web mode runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WebIcon {
    Web,
    Hotspot,
}

/// Web-mode messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WebMessage {
    BatteryTooLow,
    ClosedBatteryLow,
    /// On the setup screen; the page shows the reason.
    SetupJoinFailed(JoinError),
}

/// The states of web mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum WebState {
    #[default]
    Off,
    Joining,
    Home,
    Hotspot(HotspotReason),
    /// Hotspot and station: the network saved in setup is being joined.
    SetupJoining,
    /// `NetCmd::Stop` sent, waiting for `NetEvent::Stopped`.
    Ending,
}

/// What the application must do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebOutput {
    Net(NetCmd),
    /// Read the server's [`Activity`] and answer with [`WebMode::activity`].
    QueryActivity,
    /// Measure the battery and answer with [`WebMode::battery`] (the web tick).
    MeasureBattery,
    /// The setup screen ([`HotspotReason::Setup`]) or the hotspot screen ([`HotspotReason::Fallback`]).
    ShowSetup(HotspotReason),
    /// "Connecting to <ssid>"; no name when several networks are saved.
    ShowJoining(Option<Ssid>),
    /// The web ready screen; offered once per session.
    ShowReady,
    /// The combination stopped web mode: the list.
    ShowList,
    Message(WebMessage),
    /// Web mode is off; the sleep rules restart from now.
    Ended,
}

/// Web mode and its deadlines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebMode {
    state: WebState,
    idle_at: Option<Millis>,
    tick_at: Option<Millis>,
    rejoin_until: Option<Millis>,
    linger_until: Option<Millis>,
    querying: bool,
    stations: u8,
    ready_offered: bool,
    ap: Option<ApInfo>,
    addr: Option<Ipv4Addr>,
    host: Option<String>,
}

impl WebMode {
    pub fn new() -> WebMode {
        WebMode::default()
    }

    pub fn state(&self) -> WebState {
        self.state
    }

    /// Web mode runs (or is still stopping): the device does not sleep.
    pub fn is_on(&self) -> bool {
        self.state() != WebState::Off
    }

    /// The header icon; none while off or ending.
    pub fn icon(&self) -> Option<WebIcon> {
        match self.state() {
            WebState::Joining | WebState::Home => Some(WebIcon::Web),
            WebState::Hotspot(_) | WebState::SetupJoining => Some(WebIcon::Hotspot),
            WebState::Off | WebState::Ending => None,
        }
    }

    /// The hotspot, once it is up.
    pub fn ap(&self) -> Option<&ApInfo> {
        self.ap.as_ref()
    }

    /// The address on the home network, once joined.
    pub fn addr(&self) -> Option<Ipv4Addr> {
        self.addr
    }

    /// The name in use on the home network (`P_HOSTNAME` until the announcement reports another).
    pub fn host_name(&self) -> &str {
        self.host.as_deref().unwrap_or(P_HOSTNAME)
    }

    pub fn next_deadline(&self) -> Option<Millis> {
        [
            self.idle_at,
            self.tick_at,
            self.rejoin_until,
            self.linger_until,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// A power-on boot of a device that is not set up.
    pub fn power_on_unconfigured(&mut self, now: Millis) -> Vec<WebOutput> {
        if self.is_on() {
            return Vec::new();
        }
        self.start_setup(now)
    }

    fn start_setup(&mut self, now: Millis) -> Vec<WebOutput> {
        self.start(now, WebState::Hotspot(HotspotReason::Setup));
        vec![WebOutput::Net(NetCmd::StartHotspot {
            reason: HotspotReason::Setup,
        })]
    }

    /// The double chord and the `WEB UI` row (the two-button hold is retired): starts web mode when it is off, stops it when it runs.
    /// `battery_pct` is `None` without a reading (then the floor does not refuse).
    pub fn toggle(
        &mut self,
        now: Millis,
        networks: &Networks,
        battery_pct: Option<u8>,
    ) -> Vec<WebOutput> {
        match self.state() {
            WebState::Off if below_floor(battery_pct) => {
                vec![WebOutput::Message(WebMessage::BatteryTooLow)]
            }
            WebState::Off if networks.is_empty() => self.start_setup(now),
            WebState::Off => {
                self.start(now, WebState::Joining);
                let only = match networks.iter().as_slice() {
                    [one] => Some(one.ssid.clone()),
                    _ => None,
                };
                vec![
                    WebOutput::Net(NetCmd::StartHome {
                        networks: networks.clone(),
                    }),
                    WebOutput::ShowJoining(only),
                ]
            }
            WebState::Ending => Vec::new(),
            _ => {
                let mut out = self.end();
                out.push(WebOutput::ShowList);
                out
            }
        }
    }

    /// A long on the joining screen: the join or the hotspot start ends and the
    /// radio goes down. The screen is the application's to change (no [`WebOutput::ShowList`]).
    pub fn cancel(&mut self) -> Vec<WebOutput> {
        if self.is_running() {
            self.end()
        } else {
            Vec::new()
        }
    }

    /// A network was saved on the page. Only in setup mode does it start a join, and
    /// not while no zone is saved: setup cannot end on UTC; otherwise it takes
    /// effect at the next start.
    pub fn network_saved(&mut self, network: &Network, zone_saved: bool) -> Vec<WebOutput> {
        if self.state() != WebState::Hotspot(HotspotReason::Setup) || !zone_saved {
            return Vec::new();
        }
        self.set(WebState::SetupJoining);
        vec![WebOutput::Net(NetCmd::JoinFromSetup {
            network: network.clone(),
        })]
    }

    pub fn net(&mut self, now: Millis, event: NetEvent) -> Vec<WebOutput> {
        let state = self.state();
        match (state, event) {
            (WebState::Off, _) => Vec::new(),
            (_, NetEvent::Stopped) => {
                self.reset();
                vec![WebOutput::Ended]
            }
            (WebState::Ending, _) => Vec::new(),
            (WebState::Joining | WebState::SetupJoining, NetEvent::Joined { ip, .. }) => {
                self.set(WebState::Home);
                self.addr = Some(ip);
                if state == WebState::SetupJoining {
                    self.linger_until = Some(now.saturating_add(K_AP_LINGER));
                }
                let mut out = vec![WebOutput::Net(NetCmd::SyncClock)];
                if !self.ready_offered {
                    self.ready_offered = true;
                    out.push(WebOutput::ShowReady);
                }
                out
            }
            (WebState::Joining, NetEvent::JoinFailed(_)) => {
                self.set(WebState::Hotspot(HotspotReason::Fallback));
                vec![WebOutput::Net(NetCmd::StartHotspot {
                    reason: HotspotReason::Fallback,
                })]
            }
            (WebState::SetupJoining, NetEvent::JoinFailed(e)) => {
                self.set(WebState::Hotspot(HotspotReason::Setup));
                vec![WebOutput::Message(WebMessage::SetupJoinFailed(e))]
            }
            (WebState::Hotspot(reason), NetEvent::HotspotUp { ap }) => {
                self.ap = Some(ap);
                vec![WebOutput::ShowSetup(reason)]
            }
            (_, NetEvent::HotspotUp { ap }) => {
                self.ap = Some(ap);
                Vec::new()
            }
            (_, NetEvent::ApStations(n)) => {
                self.stations = n;
                Vec::new()
            }
            (WebState::Home, NetEvent::Lost) => {
                self.rejoin_until = Some(now.saturating_add(P_JOIN_TIMEOUT));
                Vec::new()
            }
            (WebState::Home, NetEvent::Rejoined) => {
                self.rejoin_until = None;
                Vec::new()
            }
            (_, NetEvent::MdnsName(name)) => {
                self.host = Some(name);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The answer to [`WebOutput::QueryActivity`]: a visitor re-arms the idle
    /// deadline, no visitor ends web mode without a message.
    pub fn activity(&mut self, now: Millis, activity: Activity) -> Vec<WebOutput> {
        if !self.querying || !self.is_running() {
            return Vec::new();
        }
        self.querying = false;
        let joined = self.on_hotspot() && self.stations > 0;
        if activity.transfers > 0 || joined {
            self.idle_at = Some(now.saturating_add(P_WEB_IDLE));
            Vec::new()
        } else if activity.idle_for < P_WEB_IDLE {
            let left = P_WEB_IDLE.saturating_since(activity.idle_for);
            self.idle_at = Some(now.saturating_add(left));
            Vec::new()
        } else {
            self.end()
        }
    }

    /// The battery level measured for [`WebOutput::MeasureBattery`].
    pub fn battery(&mut self, battery_pct: Option<u8>) -> Vec<WebOutput> {
        if !self.is_running() || !below_floor(battery_pct) {
            return Vec::new();
        }
        let mut out = self.end();
        out.push(WebOutput::Message(WebMessage::ClosedBatteryLow));
        out
    }

    /// The deadline of [`WebMode::next_deadline`] passed.
    pub fn deadline(&mut self, now: Millis) -> Vec<WebOutput> {
        let mut out = Vec::new();
        if due(self.rejoin_until, now) {
            return self.end();
        }
        if due(self.idle_at, now) {
            self.idle_at = None;
            self.querying = true;
            out.push(WebOutput::QueryActivity);
        }
        if due(self.tick_at, now) {
            self.tick_at = Some(now.saturating_add(K_WEB_TICK));
            out.push(WebOutput::MeasureBattery);
        }
        if due(self.linger_until, now) {
            self.linger_until = None;
            out.push(WebOutput::Net(NetCmd::CloseHotspot));
        }
        out
    }

    fn is_running(&self) -> bool {
        !matches!(self.state(), WebState::Off | WebState::Ending)
    }

    /// The hotspot is up for visitors (the setup linger does not count: the page has moved on).
    fn on_hotspot(&self) -> bool {
        matches!(self.state(), WebState::Hotspot(_) | WebState::SetupJoining)
    }

    fn set(&mut self, state: WebState) {
        self.state = state;
    }

    fn start(&mut self, now: Millis, state: WebState) {
        self.reset();
        self.set(state);
        self.idle_at = Some(now.saturating_add(P_WEB_IDLE));
        self.tick_at = Some(now.saturating_add(K_WEB_TICK));
    }

    fn end(&mut self) -> Vec<WebOutput> {
        self.reset();
        self.set(WebState::Ending);
        vec![WebOutput::Net(NetCmd::Stop)]
    }

    fn reset(&mut self) {
        *self = WebMode::default();
    }
}

fn below_floor(battery_pct: Option<u8>) -> bool {
    battery_pct.is_some_and(|pct| pct < P_WEB_BAT_MIN)
}

fn due(at: Option<Millis>, now: Millis) -> bool {
    at.is_some_and(|at| at <= now)
}

/// The text of the join code: `WIFI:T:WPA;S:<ssid>;P:<pass>;;` with
/// `\ ; , : "` escaped by a backslash. It holds the password, so it is a [`Secret`].
pub fn join_code_text(ap: &ApInfo) -> Secret<String> {
    Secret::new(format!(
        "WIFI:T:WPA;S:{};P:{};;",
        escape(&ap.ssid),
        escape(ap.pass.expose())
    ))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The text of the page code: `http://<addr>/` (numeric: phones may not resolve `.local`).
pub fn page_code_text(addr: Ipv4Addr) -> String {
    format!("http://{addr}/")
}

/// The device's four characters: the last two MAC bytes in hex.
fn unique(mac: [u8; 6]) -> String {
    format!("{:02X}{:02X}", mac[4], mac[5])
}

/// The hotspot name `P_AP_NAME` (`NOTA-3F2A`).
pub fn ap_name(mac: [u8; 6]) -> String {
    format!("{}{}", P_AP_NAME.prefix, unique(mac))
}

/// The name used when `P_HOSTNAME` is taken (`nota-3f2a`).
pub fn fallback_host_name(mac: [u8; 6]) -> String {
    format!("{P_HOSTNAME}-{}", unique(mac).to_ascii_lowercase())
}

/// A hotspot password of `P_AP_PASS_LEN` characters of `K_AP_ALPHABET`, each drawn evenly from
/// `random` (rejection sampling; the device passes `esp_random`).
pub fn ap_password(mut random: impl FnMut() -> u32) -> Secret<String> {
    let alphabet = K_AP_ALPHABET.as_bytes();
    let n = alphabet.len() as u64;
    let limit = (1u64 << 32) / n * n;
    let mut out = String::with_capacity(P_AP_PASS_LEN);
    while out.len() < P_AP_PASS_LEN {
        let r = u64::from(random());
        if r < limit {
            out.push(char::from(alphabet[(r % n) as usize]));
        }
    }
    Secret::new(out)
}

#[cfg(test)]
mod tests;
