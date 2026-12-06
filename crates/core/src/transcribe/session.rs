// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sync session machine.
//!
//! [`Sync`] owns the queue and the tries of the running session and decides, event by event,
//! what the `App` asks of the radio, the `tx` thread and the store ([`SyncOutput`]). It does no
//! I/O and reads no clock: every call that needs the time gets a [`Now`]. The `App` applies the
//! screen rules and the radio arbiter (a [`SyncOutput::ReleaseRadio`] is a wish, not a
//! `Net(Stop)`); the cooldown stamp lives in the firmware's RTC memory and is passed in and out
//! as a value ([`Sync::set_cooldown`], [`SyncOutput::SetCooldown`]).
//!
//! The connectors' phase (`session/conn.rs`) and the outlet's phase (`session/outlet.rs`) are
//! states of the same machine: where the session would end for want of work it closes the
//! transcription and organising connections, lets each ready connection take its turn, then
//! delivers, sends audio, pulls, and only then ends.

mod conn;
mod look;
mod outlet;

use std::collections::BTreeMap;
use std::fmt;

use crate::connect::phase::{ConnOrder, ConnOut};
use crate::connect::ConnWork;
use crate::outlet::phase::{AudioRequest, OutletOut, OutletWork, Request};
use crate::params::{
    P_TX_BAT_MIN, P_TX_JOIN_COOLDOWN, P_TX_MODEL, P_TX_RETRY_WAIT, P_TX_TIMEOUT, P_TX_TRIES,
};
use crate::recording::RecordingId;
use crate::settings::SettingsChange;
use crate::time::{Millis, UnixSecs};
use crate::tries::{Failure, Next, Tries};
use crate::usage::{Audio, Usage};
use crate::web::NetEvent;

use super::answer::{Class, NetKind, Outcome, Problem, Reach};
use super::queue::{Entry, PerState, Queue};
use super::state::{MemoState, Reason, Stored};

/// What starts a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    /// A recording was kept and queued; the cooldown applies.
    AfterRecording,
    /// The device booted or woke with a memo queued; the cooldown applies.
    Wake,
    /// Web mode runs on the home network, or the page queued a memo: no cooldown.
    WebMode,
}

/// Where the radio stands when a trigger arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Station {
    /// No Wi-Fi.
    Down,
    /// Joined to a home network (web mode runs): the session shares it.
    Joined,
    /// Only the hotspot: no internet, nothing is sent.
    Hotspot,
}

/// What the application knows when it asks for a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conditions {
    pub transcribe: bool,
    pub key_set: bool,
    pub problem: Option<Problem>,
    /// At least one saved network.
    pub networks_saved: bool,
    /// Organising has work: `ORGANISE` is on and a memo waits in the organise queue. It counts like
    /// queued transcription for the work condition.
    pub organise: bool,
    /// Battery percent; `None`: no reading yet (the rule lets the session start).
    pub battery: Option<u8>,
    /// Battery saver is on and the shown level is at or below `P_BAT_SAVER`:
    /// only a session the user starts in web mode may start.
    pub saver: bool,
    pub station: Station,
    /// What the outlet has to send: with something waiting and the outlet ready
    /// a session starts also while transcription is off, has no key or has a problem.
    pub outlet: OutletWork,
    /// What the connectors have to do: like the outlet's work, ready connector work lets a session
    /// start while transcription is off, has no key or has a problem.
    pub conn: ConnWork,
}

/// Transcription may work the queue: the switch, a key and no pending service problem.
fn tx_allowed(c: &Conditions) -> bool {
    c.transcribe && c.key_set && c.problem.is_none()
}

/// The conditions of a session that need no queue and no clock, in the order the session asks them.
/// The first one is the session's skip; all of them are what `SENDING ›` says stops sending.
/// Battery saver does not hold back web mode's session. The first three hold back the transcription
/// queue only: with the outlet's lines waiting or a connector with work they do not stop the
/// session.
fn holds_back(kind: TriggerKind, c: &Conditions) -> impl Iterator<Item = SkipReason> {
    let queue_only = c.outlet.starts() || c.conn.starts();
    [
        (!c.transcribe && !queue_only).then_some(SkipReason::Off),
        (!c.key_set && !queue_only).then_some(SkipReason::NoKey),
        c.problem
            .filter(|_| !queue_only)
            .map(SkipReason::ServiceProblem),
        (!c.networks_saved).then_some(SkipReason::NoNetwork),
        c.battery
            .is_some_and(|b| b < P_TX_BAT_MIN)
            .then_some(SkipReason::BatteryLow),
        (c.saver && kind != TriggerKind::WebMode).then_some(SkipReason::BatterySaver),
    ]
    .into_iter()
    .flatten()
}

/// The clock, as the application reads it for one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub mono: Millis,
    /// `None`: the clock was never set.
    pub utc: Option<UnixSecs>,
    /// The clock was synced since boot.
    pub synced: bool,
}

/// Why a trigger did nothing; the first failing condition, in order (the status
/// page shows it, never a toast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Off,
    NoKey,
    ServiceProblem(Problem),
    NoNetwork,
    BatteryLow,
    /// Battery saver: a recording or a wake does not start a session; web
    /// mode's still does.
    BatterySaver,
    NothingQueued,
    /// The last session could not join less than `P_TX_JOIN_COOLDOWN` ago, or the clock is unset
    /// and the stamp cannot be compared.
    Cooldown,
    Hotspot,
    /// A session is just ending; the memo waits for the next trigger.
    Ending,
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// No memo can be worked on any more (queue empty or every rest skipped).
    Empty,
    ServiceProblem(Problem),
    BatteryLow,
    /// `TRANSCRIBE` was turned off.
    SettingOff,
    /// `P_TX_AWAKE_MAX` ran out.
    AwakeMax,
    JoinFailed,
    /// The radio went down under the session.
    NetDown,
    /// The certificates need the time and the clock sync failed with the clock unset.
    ClockUnset,
    /// `P_OUT_TRIES` outlet requests failed, or the outlet asked to wait longer than the session
    /// can; the outbox keeps what was not delivered.
    OutletFailed,
    /// The `tx` thread vanished.
    TxLost,
    /// The user cancelled the radio start on the joining screen.
    Cancelled,
}

/// How many of the spelling hints are of each kind: counts for the field log,
/// never the names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HintKinds {
    /// The product's own names.
    pub product: u32,
    /// The user's vocabulary list.
    pub vocab: u32,
    /// The projects' names.
    pub projects: u32,
    /// The projects' aliases.
    pub aliases: u32,
}

/// The spelling hints that go to the speech service with every upload (built by
/// `organise::request::hints`) and how many there are of each kind. The user's words: `Debug`
/// shows how many, never the names.
#[derive(Clone, PartialEq, Eq)]
pub struct Hints(pub Vec<String>, pub HintKinds);

impl fmt::Debug for Hints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Hints(<{} names>)", self.0.len())
    }
}

/// What the application asks the `tx` thread (the executor adds the key and the
/// request at `Begin` and `Upload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxCmd {
    /// Start the thread.
    Begin,
    /// The names for the `keywords[]` of the uploads that follow, replacing the ones before. Sent
    /// only when there are some, and again when they change.
    Hints(Hints),
    /// Send part `part` (0-based) of the memo; the thread knows how the memo is split.
    Upload { id: RecordingId, part: u32 },
    /// Drop the request of this memo (a delete, or the awake limit).
    Cancel(RecordingId),
    /// Stop the thread; it answers `Ended`.
    End,
    /// Drop the connection of the last request, the thread stays; answered with
    /// `TxEvent::Closed` (the outlet opens its own, never two at once).
    Close,
    /// One step of a connector's turn; answered with `TxEvent::Conn`.
    Conn(ConnOrder),
    /// Send this delivery to the outlet; answered with `TxEvent::Outlet`.
    Deliver(Request),
    /// Send a pull alone to the outlet; answered with `TxEvent::Outlet`.
    Pull(Request),
    /// Send the page's test to the outlet; answered with `TxEvent::Outlet`.
    Test(Request),
    /// Send the audio of this memo to the outlet; answered with `TxEvent::Outlet`.
    Audio(AudioRequest),
    /// Drop the outlet request in flight, if any, and its answer (a capture started in
    /// web mode). The thread stays; it says nothing, the machine has already moved on.
    Hold,
    /// The free key check of the page: the thread is started for it when no session
    /// holds one, and the answer is `TxEvent::KeyCheck`.
    CheckKey,
}

/// What the store writes for a session. `Debug` shows the size of a transcript, not the text.
#[derive(Clone, PartialEq, Eq)]
pub enum TxStore {
    /// The state line of a memo.
    Mark(RecordingId, Stored),
    /// A done memo's state line, written after its organise *queued* line, both in this one
    /// command: a cut between them leaves a queued memo, never a done one that
    /// the organise queue does not know. `at` is the time of the `.OGS` line.
    MarkDoneQueued(RecordingId, Stored, Option<UnixSecs>),
    /// The transcript, the parts joined; the answer is `transcript_written`.
    WriteTranscript(RecordingId, String),
    /// Read the start of the transcript for the memo detail; the answer is
    /// `StoreEvent::Preview`.
    Preview(RecordingId),
}

impl fmt::Debug for TxStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TxStore::Mark(id, stored) => f.debug_tuple("Mark").field(id).field(stored).finish(),
            TxStore::MarkDoneQueued(id, stored, at) => f
                .debug_tuple("MarkDoneQueued")
                .field(id)
                .field(stored)
                .field(at)
                .finish(),
            TxStore::WriteTranscript(id, text) => {
                write!(f, "WriteTranscript({id:?}, <{} bytes>)", text.len())
            }
            TxStore::Preview(id) => f.debug_tuple("Preview").field(id).finish(),
        }
    }
}

/// One thing the session wants done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutput {
    /// Join a saved network (never the hotspot).
    JoinHome,
    /// Sync the clock over the joined network.
    SyncClock,
    /// The session no longer needs Wi-Fi; the arbiter stops it unless web mode keeps it.
    ReleaseRadio,
    Tx(TxCmd),
    /// The organising thread is no longer needed: stop it (`OrgCmd::End`) and answer
    /// [`Sync::org_closed`] when it is gone, or at once when it never ran.
    CloseOrg,
    /// A step of the outlet phase for the `store`.
    Outlet(OutletOut),
    /// A step of the connector phase for the `app`.
    Conn(ConnOut),
    /// Run the update look: the other connections are closed, the application starts the job and answers with [`Sync::look_done`].
    Look,
    Store(TxStore),
    /// Write `TxProblem` to the settings.
    Persist(SettingsChange),
    /// One toast for a new service problem.
    Toast(Problem),
    /// The new cooldown stamp for the RTC memory.
    SetCooldown(UnixSecs),
    /// A trigger did nothing.
    Skipped(SkipReason),
    /// The session is over.
    Ended(EndReason),
}

/// The four states of the header glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphState {
    Absent,
    Waiting,
    Working,
    Attention,
}

/// The glyph and the count next to it (capped for display by `format::fmt_count_capped`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub state: GlyphState,
    pub count: u32,
}

impl Default for Glyph {
    fn default() -> Glyph {
        Glyph::ABSENT
    }
}

impl Glyph {
    /// Nothing in the header (`TRANSCRIBE` off, or nothing queued and no problem).
    pub const ABSENT: Glyph = Glyph {
        state: GlyphState::Absent,
        count: 0,
    };
}

/// What kind of request failure the status page reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    /// A timeout, a refusal to answer or a transient status; the memo is tried again.
    Transient,
    /// [`FailureClass::Transient`] with its class, so a queued memo's card can say why it will be
    /// tried again.
    Retry(Class),
    /// The service refused this memo for good.
    Memo(Reason),
    /// A pending problem of the key or the account.
    Service(Problem),
}

/// The newest failed request and when it happened (`None`: the clock was never set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastFailure {
    pub class: FailureClass,
    pub at: Option<UnixSecs>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    Joining,
    ClockSync,
    /// A request for part `part` of `id` is out.
    Working {
        id: RecordingId,
        part: u32,
    },
    /// The transcript of `id` is being written.
    Writing(RecordingId),
    /// The memo of the request in flight was deleted: its answer is discarded.
    Draining,
    /// No transcription work is left, but organising holds the session.
    Organising,
    /// The connectors' phase.
    Conn(conn::ConnStep),
    /// The outlet's phase.
    Outlet(outlet::OutStep),
    /// The update look's phase, the last step.
    Look(look::LookStep),
    /// `Tx(End)` was sent; `tx_ended` follows.
    Ending(EndReason),
}

/// A memo's work kept while it waits for its retry: the seconds billed so far and the parts already
/// transcribed, so the retry goes on with the part that failed.
#[derive(Debug, Clone, Default)]
struct Parked {
    billed: Usage,
    /// The texts of the finished parts, joined.
    text: String,
    /// The part the retry sends.
    part: u32,
}

/// The session machine and the queue it works off.
#[derive(Debug, Clone)]
pub struct Sync {
    state: State,
    queue: Queue,
    tries: Tries,
    /// The `tx` thread was started in this session.
    tx_up: bool,
    /// Organising has a queued, running or uncommitted job: the session is kept.
    hold: bool,
    /// The session ends as soon as the request in flight is stored (battery, setting).
    stop: Option<EndReason>,
    /// The parts' texts of the memo being sent, joined.
    text: String,
    /// The audio seconds the service was asked to transcribe for the memo being sent, every try of
    /// every part, reported and estimated apart; the *done* line keeps it.
    billed: Usage,
    /// What a memo that waits for its retry keeps for its next attempt (RAM, this session only).
    parked: BTreeMap<RecordingId, Parked>,
    retry_at: Option<Millis>,
    cooldown_until: Option<UnixSecs>,
    /// A certificate time error: sync the clock at the next join.
    clock_fault: bool,
    /// What the outlet has to send, as the application last said (the trigger, then every event).
    outlet: OutletWork,
    /// What the connectors have to do, as the application last said, and how far their turns are.
    conn: ConnWork,
    conn_run: conn::Run,
    /// The update look is due, as the application last said.
    look_due: bool,
    /// The look has run in this session.
    looked: bool,
    /// Transcription works the queue in this session (`TRANSCRIBE`, a key, no problem at its start).
    tx_allowed: bool,
    /// The pull was done in this session.
    pulled: bool,
    /// Outlet requests that failed in this session (`P_OUT_TRIES`).
    out_tries: u32,
    /// The request in flight asks for the pull.
    asked_pull: bool,
    last_skip: Option<SkipReason>,
    last_end: Option<EndReason>,
    last_done: Option<UnixSecs>,
    last_failure: Option<LastFailure>,
}

impl Default for Sync {
    fn default() -> Self {
        Sync::new()
    }
}

impl Sync {
    pub fn new() -> Sync {
        Sync {
            state: State::Idle,
            queue: Queue::new(),
            tries: Tries::new(P_TX_TRIES, P_TX_TIMEOUT),
            tx_up: false,
            hold: false,
            stop: None,
            text: String::new(),
            billed: Usage::ZERO,
            parked: BTreeMap::new(),
            retry_at: None,
            cooldown_until: None,
            clock_fault: false,
            outlet: OutletWork::default(),
            conn: ConnWork::default(),
            conn_run: conn::Run::default(),
            look_due: false,
            looked: false,
            tx_allowed: true,
            pulled: false,
            out_tries: 0,
            asked_pull: false,
            last_skip: None,
            last_end: None,
            last_done: None,
            last_failure: None,
        }
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    /// The queue's changes since the last call (the field log's `k=q` lines).
    #[cfg(feature = "fieldlog")]
    pub fn take_queue_log(&mut self) -> Vec<(RecordingId, crate::fieldlog::QueueEv)> {
        self.queue.take_log()
    }

    pub fn counts(&self) -> PerState {
        self.queue.counts()
    }

    /// The memo has a transcript to come in this session: it is being sent, or is *queued* with tries
    /// left and not waiting for its own retry (the organiser holds a later memo's follow-up for it;
    /// nothing waits for a memo that failed).
    pub fn transcript_pending(&self, id: RecordingId) -> bool {
        match self.queue.state(id) {
            MemoState::Working => true,
            MemoState::Queued => !self.tries.used_up(id) && !self.tries.deferred(id),
            _ => false,
        }
    }

    /// A session is anywhere between its trigger and its end.
    pub fn is_running(&self) -> bool {
        self.state != State::Idle
    }

    pub fn last_skip(&self) -> Option<SkipReason> {
        self.last_skip
    }

    pub fn last_end(&self) -> Option<EndReason> {
        self.last_end
    }

    /// When the newest transcript of this boot was stored; `None` before the first,
    /// or when the clock was not set.
    pub fn last_done(&self) -> Option<UnixSecs> {
        self.last_done
    }

    /// The newest failed request of this boot.
    pub fn last_failure(&self) -> Option<LastFailure> {
        self.last_failure
    }

    /// The memo whose request is out, if any.
    pub fn sending(&self) -> Option<RecordingId> {
        match self.state {
            State::Working { id, .. } | State::Writing(id) => Some(id),
            _ => None,
        }
    }

    /// The stamp from the RTC memory at boot.
    pub fn set_cooldown(&mut self, until: Option<UnixSecs>) {
        self.cooldown_until = until;
    }

    pub fn cooldown_until(&self) -> Option<UnixSecs> {
        self.cooldown_until
    }

    /// The card's view of the memos (every list load).
    pub fn rebuild(&mut self, entries: impl IntoIterator<Item = Entry>) {
        self.queue.rebuild(entries);
    }

    /// Puts a memo in the queue; the state line to write, or `None` when nothing changes.
    pub fn enqueue(&mut self, id: RecordingId, at: &Now) -> Option<TxStore> {
        self.queue
            .enqueue(id, at.utc)
            .map(|stored| TxStore::Mark(id, stored))
    }

    /// The header glyph. `transcribe` is the setting, `problem` the pending
    /// service problem. The count is only set where it is drawn (*waiting*, *working*): a
    /// change that shows nothing must not change the view and cause a refresh.
    pub fn glyph(&self, transcribe: bool, problem: Option<Problem>) -> Glyph {
        self.glyph_of(transcribe, problem, self.queue.counts().pending())
    }

    /// The glyph for `count` memos that wait or are worked on, counted by the caller, which adds
    /// the memos that wait for organising, each memo once.
    pub fn glyph_of(&self, transcribe: bool, problem: Option<Problem>, count: u32) -> Glyph {
        let state = if !transcribe {
            GlyphState::Absent
        } else if problem.is_some() {
            GlyphState::Attention
        } else if self.is_running() {
            GlyphState::Working
        } else if count > 0 {
            GlyphState::Waiting
        } else {
            GlyphState::Absent
        };
        match state {
            GlyphState::Waiting | GlyphState::Working => Glyph { state, count },
            GlyphState::Absent | GlyphState::Attention => Glyph { state, count: 0 },
        }
    }

    /// A trigger: starts a session, or says why not. A session that runs takes
    /// the new memo by itself.
    pub fn trigger(&mut self, kind: TriggerKind, c: &Conditions, at: &Now) -> Vec<SyncOutput> {
        match self.state {
            State::Idle => {}
            State::Ending(_) => return self.skip(SkipReason::Ending),
            State::Organising => return self.resume(at),
            _ => return Vec::new(),
        }
        if let Some(reason) = self.skip_reason(kind, c, at) {
            return self.skip(reason);
        }
        self.last_skip = None;
        self.tries.clear();
        self.stop = None;
        self.outlet = c.outlet;
        self.conn = c.conn;
        self.conn_run = conn::Run::default();
        self.tx_allowed = tx_allowed(c);
        self.pulled = false;
        self.out_tries = 0;
        let mut out = Vec::new();
        match c.station {
            Station::Joined => self.joined(at, &mut out),
            _ => {
                self.state = State::Joining;
                out.push(SyncOutput::JoinHome);
            }
        }
        out
    }

    /// A memo was queued while only organising kept the session: transcription starts.
    fn resume(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.stop.is_none() && self.next_queued(at).is_some() {
            if !self.tx_up {
                self.tx_up = true;
                out.push(SyncOutput::Tx(TxCmd::Begin));
            }
            self.next_memo(at, &mut out);
        }
        out
    }

    fn skip(&mut self, reason: SkipReason) -> Vec<SyncOutput> {
        self.last_skip = Some(reason);
        vec![SyncOutput::Skipped(reason)]
    }

    fn skip_reason(&self, kind: TriggerKind, c: &Conditions, at: &Now) -> Option<SkipReason> {
        if let Some(reason) = holds_back(kind, c).next() {
            return Some(reason);
        }
        let queued = self.queue.workable() && tx_allowed(c);
        if !queued && !c.organise && !c.outlet.starts() && !c.conn.starts() {
            return Some(SkipReason::NothingQueued);
        }
        if kind != TriggerKind::WebMode && self.cooling_down(at) {
            return Some(SkipReason::Cooldown);
        }
        (c.station == Station::Hotspot).then_some(SkipReason::Hotspot)
    }

    /// Every reason that holds back a session started by a recording or a wake now, in the order of
    /// [`Sync::trigger`]'s conditions, the cooldown last: what `SENDING ›` lists. The queue and the
    /// station are no stop of sending, so they are not here.
    pub fn stops(&self, c: &Conditions, at: &Now) -> Vec<SkipReason> {
        let mut reasons: Vec<SkipReason> = holds_back(TriggerKind::AfterRecording, c).collect();
        if self.cooling_down(at) {
            reasons.push(SkipReason::Cooldown);
        }
        reasons
    }

    /// The last session could not join less than `P_TX_JOIN_COOLDOWN` ago (or the clock is unset
    /// and the stamp cannot be compared).
    pub fn cooling_down(&self, at: &Now) -> bool {
        match (self.cooldown_until, at.utc) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(until), Some(now)) => now < until,
        }
    }

    /// The station is joined: sync the clock first when it is unset or not synced this boot or a
    /// certificate failed on the time, else start the work.
    fn joined(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if at.utc.is_none() || !at.synced || self.clock_fault {
            self.state = State::ClockSync;
            out.push(SyncOutput::SyncClock);
        } else {
            self.begin(at, out);
        }
    }

    fn begin(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if self.stop.is_none() && self.next_queued(at).is_some() {
            self.tx_up = true;
            out.push(SyncOutput::Tx(TxCmd::Begin));
        }
        self.next_memo(at, out);
    }

    /// The memo to send next: none while transcription is held back for this session, and none
    /// that is set aside, used up in this session or still waiting for its retry.
    fn next_queued(&self, at: &Now) -> Option<RecordingId> {
        self.tx_allowed
            .then(|| self.queue.next(&self.tries, at.mono))
            .flatten()
    }

    /// Starts the next memo, or ends the session.
    fn next_memo(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        if let Some(reason) = self.stop {
            return self.finish(reason, out);
        }
        let Some(id) = self.next_queued(at) else {
            // a memo that waits for its retry never holds the board: the session
            // ends with nothing else due and the memo is tried at the next wake with work
            if self.hold {
                self.state = State::Organising;
                return;
            }
            return self.conn_or_outlet(out);
        };
        self.mark(id, MemoState::Working, at, out);
        self.tries.begin(id, at.mono);
        self.retry_at = None;
        let parked = self.parked.remove(&id).unwrap_or_default();
        self.state = State::Working {
            id,
            part: parked.part,
        };
        self.text = parked.text;
        self.billed = parked.billed;
        out.push(SyncOutput::Tx(TxCmd::Upload {
            id,
            part: parked.part,
        }));
    }

    /// Moves a memo along an arrow and asks for the state line, except where the card already
    /// holds it (*working* is never stored; back to *queued* is the line that is there).
    fn mark(&mut self, id: RecordingId, to: MemoState, at: &Now, out: &mut Vec<SyncOutput>) {
        self.mark_at(id, to, at.utc, out);
    }

    fn mark_at(
        &mut self,
        id: RecordingId,
        to: MemoState,
        utc: Option<UnixSecs>,
        out: &mut Vec<SyncOutput>,
    ) {
        let from = self.queue.state(id);
        if let Ok(Some(stored)) = self.queue.mark(id, to, utc, P_TX_MODEL) {
            let stored = if to == MemoState::Done {
                stored.with_audio(Audio::of(&self.billed))
            } else {
                stored
            };
            let on_card = from == MemoState::Working && to == MemoState::Queued;
            if !on_card {
                out.push(SyncOutput::Store(TxStore::Mark(id, stored)));
            }
        }
    }

    /// Ends the session: stops the thread if it runs, else goes idle at once.
    fn finish(&mut self, reason: EndReason, out: &mut Vec<SyncOutput>) {
        self.retry_at = None;
        if self.tx_up {
            self.state = State::Ending(reason);
            out.push(SyncOutput::Tx(TxCmd::End));
        } else {
            self.idle(reason, out);
        }
    }

    fn idle(&mut self, reason: EndReason, out: &mut Vec<SyncOutput>) {
        for id in self.tries.unsettled() {
            self.settle(id, out);
        }
        self.parked.clear();
        self.conn_run = conn::Run::default();
        self.looked = false;
        self.state = State::Idle;
        self.tx_up = false;
        self.stop = None;
        self.retry_at = None;
        self.text.clear();
        self.billed = Usage::ZERO;
        self.tries.clear();
        self.pulled = false;
        self.out_tries = 0;
        self.asked_pull = false;
        self.last_end = Some(reason);
        out.push(SyncOutput::ReleaseRadio);
        out.push(SyncOutput::Ended(reason));
    }

    /// The `tx` thread is gone (`Tx(End)` was answered, or it died).
    pub fn tx_ended(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match self.state {
            State::Idle => {}
            State::Ending(reason) => self.idle(reason, &mut out),
            State::Working { id, .. } | State::Writing(id) => {
                self.failed(FailureClass::Transient, at);
                self.mark(id, MemoState::Queued, at, &mut out);
                self.idle(EndReason::TxLost, &mut out);
            }
            _ => {
                self.failed(FailureClass::Transient, at);
                self.idle(EndReason::TxLost, &mut out);
            }
        }
        out
    }

    /// The `net` thread's report (a session only cares about the join, the clock and the end).
    pub fn net(&mut self, event: &NetEvent, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match (self.state.clone(), event) {
            (State::Joining, NetEvent::Joined { .. }) => self.joined(at, &mut out),
            (State::Joining, NetEvent::JoinFailed(_)) => {
                if let Some(now) = at.utc {
                    let until = UnixSecs::new(
                        now.get()
                            .saturating_add(millis_to_secs(P_TX_JOIN_COOLDOWN.get())),
                    );
                    self.cooldown_until = Some(until);
                    out.push(SyncOutput::SetCooldown(until));
                }
                self.finish(EndReason::JoinFailed, &mut out);
            }
            (State::ClockSync, NetEvent::Sync(Ok(()))) => {
                self.clock_fault = false;
                self.begin(at, &mut out);
            }
            (State::ClockSync, NetEvent::Sync(Err(_))) if at.utc.is_none() => {
                self.finish(EndReason::ClockUnset, &mut out);
            }
            (State::ClockSync, NetEvent::Sync(Err(_))) => self.begin(at, &mut out),
            (State::Idle | State::Ending(_), _) => {}
            (_, NetEvent::Stopped) => self.net_down(at, &mut out),
            _ => {}
        }
        out
    }

    /// Everything is down under a running session (`Lost` alone is not: the request fails by
    /// itself and the memo is tried again).
    fn net_down(&mut self, at: &Now, out: &mut Vec<SyncOutput>) {
        match self.state {
            State::Working { id, .. } => {
                self.mark(id, MemoState::Queued, at, out);
                out.push(SyncOutput::Tx(TxCmd::Cancel(id)));
                self.finish(EndReason::NetDown, out);
            }
            State::Writing(_) | State::Draining => self.stop = Some(EndReason::NetDown),
            State::Joining
            | State::ClockSync
            | State::Organising
            | State::Conn(_)
            | State::Outlet(_)
            | State::Look(_) => {
                self.finish(EndReason::NetDown, out);
            }
            State::Idle | State::Ending(_) => {}
        }
    }

    /// A certificate failed on the time: the next session syncs the clock after the join.
    pub fn cert_time_error(&mut self) {
        self.clock_fault = true;
    }

    /// What the request that is being answered cost: added to the memo being
    /// sent, whose *done* line keeps the seconds. The application also counts it in the month, so an
    /// answer for a memo that is gone still counts there.
    pub fn counted(&mut self, id: RecordingId, usage: &Usage) {
        if matches!(self.state, State::Working { id: current, .. } if current == id) {
            self.billed.add(usage);
        }
    }

    /// The `tx` thread's answer for part `part` of `parts`. An answer for a memo that
    /// is not the one being sent, or for an old part, is dropped.
    pub fn answer(
        &mut self,
        id: RecordingId,
        part: u32,
        parts: u32,
        outcome: Outcome,
        at: &Now,
    ) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match self.state {
            State::Draining => self.next_memo(at, &mut out),
            State::Working {
                id: current,
                part: expected,
            } if current == id && expected == part => {
                self.worked(id, part, parts, outcome, at, &mut out);
            }
            _ => {}
        }
        out
    }

    fn worked(
        &mut self,
        id: RecordingId,
        part: u32,
        parts: u32,
        outcome: Outcome,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        match outcome {
            Outcome::Text(text) => self.part_text(id, part, parts, &text, at, out),
            Outcome::NoSpeech => {
                self.mark(id, MemoState::NoSpeech, at, out);
                self.next_memo(at, out);
            }
            Outcome::MemoPermanent(reason) => {
                self.failed(FailureClass::Memo(reason), at);
                self.mark(id, MemoState::Failed(reason), at, out);
                self.next_memo(at, out);
            }
            Outcome::Transient(failure) => {
                self.failed(FailureClass::Retry(Class::of(&failure)), at);
                let failure = Failure {
                    class: Class::of(&failure),
                    reach: failure.reach,
                    wait: failure.retry_after.unwrap_or(P_TX_RETRY_WAIT),
                };
                self.attempt_failed(id, Some(part), failure, at, out);
            }
            Outcome::ServiceProblem(problem) => {
                self.failed(FailureClass::Service(problem), at);
                self.mark(id, MemoState::Queued, at, out);
                out.push(SyncOutput::Persist(SettingsChange::TxProblem(Some(
                    problem,
                ))));
                out.push(SyncOutput::Toast(problem));
                self.finish(EndReason::ServiceProblem(problem), out);
            }
        }
    }

    fn failed(&mut self, class: FailureClass, at: &Now) {
        self.last_failure = Some(LastFailure { class, at: at.utc });
    }

    /// The store's answer about a transcript, on any path that writes one (a session that drains
    /// included): a stored one is the last transcription, one the card did not take
    /// is a failure.
    fn stored(&mut self, written: bool, at: &Now) {
        if !written {
            self.failed(FailureClass::Transient, at);
        } else if at.utc.is_some() {
            self.last_done = at.utc;
        }
    }

    /// What `STATS.JSN` kept of an earlier boot: a part this boot has not set.
    pub fn restore_last(&mut self, done: Option<UnixSecs>, failure: Option<LastFailure>) {
        self.last_done = self.last_done.or(done);
        self.last_failure = self.last_failure.or(failure);
    }

    fn part_text(
        &mut self,
        id: RecordingId,
        part: u32,
        parts: u32,
        text: &str,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        self.tries.part_done(id, at.mono);
        if part > 0 {
            self.text.push_str("\n\n");
        }
        self.text.push_str(text);
        if part + 1 < parts {
            self.state = State::Working { id, part: part + 1 };
            out.push(SyncOutput::Tx(TxCmd::Upload { id, part: part + 1 }));
        } else {
            self.state = State::Writing(id);
            let whole = std::mem::take(&mut self.text);
            out.push(SyncOutput::Store(TxStore::WriteTranscript(id, whole)));
        }
    }

    /// The attempt for `id` failed: the tries decide whether it goes again after
    /// its wait, or is done for this session, in which case a failure that counts is written once.
    /// The queue goes on with the next memo meanwhile.
    ///
    /// `part` is the part that failed: its retry starts there and the texts of the parts before it
    /// are kept; `None` (the transcript was complete and the card did not take
    /// it) starts again from the first part.
    fn attempt_failed(
        &mut self,
        id: RecordingId,
        part: Option<u32>,
        failure: Failure,
        at: &Now,
        out: &mut Vec<SyncOutput>,
    ) {
        match self.tries.failed(id, failure, at.mono, at.utc) {
            Next::Again { .. } => {
                let parked = Parked {
                    billed: std::mem::take(&mut self.billed),
                    text: part
                        .map(|_| std::mem::take(&mut self.text))
                        .unwrap_or_default(),
                    part: part.unwrap_or(0),
                };
                self.parked.insert(id, parked);
            }
            Next::Done => self.settle(id, out),
        }
        if self.queue.state(id) == MemoState::Working {
            self.mark(id, MemoState::Queued, at, out);
        }
        self.next_memo(at, out);
    }

    /// The session's counted failure of a memo, written once: another failed session in its line,
    /// or *set aside* at `P_SET_ASIDE`. The memo is *working* or *queued* here; the
    /// caller puts a *working* one back.
    fn settle(&mut self, id: RecordingId, out: &mut Vec<SyncOutput>) {
        let Some(settled) = self.tries.settle(id, self.queue.fails(id)) else {
            return;
        };
        if settled.aside() {
            let reason = Reason::Transient(settled.class);
            self.mark_at(id, MemoState::SetAside(reason), settled.at, out);
        } else if matches!(self.queue.state(id), MemoState::Queued | MemoState::Working) {
            self.queue.set_fails(id, settled.fails);
            let line = Stored::of(MemoState::Queued, settled.at, P_TX_MODEL)
                .map(|stored| stored.with_fails(settled.fails));
            out.extend(line.map(|stored| SyncOutput::Store(TxStore::Mark(id, stored))));
        }
    }

    /// The store's answer to `TxStore::WriteTranscript`.
    pub fn transcript_written(
        &mut self,
        id: RecordingId,
        written: bool,
        at: &Now,
    ) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match self.state {
            State::Draining => {
                self.stored(written, at);
                self.next_memo(at, &mut out);
            }
            State::Writing(current) if current == id => {
                if written {
                    self.stored(true, at);
                    self.mark(id, MemoState::Done, at, &mut out);
                    self.next_memo(at, &mut out);
                } else {
                    self.stored(false, at);
                    // the service answered; the device failed after
                    let failure = Failure {
                        class: Class::Net(NetKind::Source),
                        reach: Reach::Answered,
                        wait: P_TX_RETRY_WAIT,
                    };
                    self.attempt_failed(id, None, failure, at, &mut out);
                }
            }
            _ => {}
        }
        out
    }

    /// The `tx` thread dropped the request of `id` (`TxCmd::Cancel`).
    pub fn cancelled(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        if self.state == State::Draining {
            self.next_memo(at, &mut out);
        }
        out
    }

    /// The memo is deleted, on the device or from the page.
    pub fn deleted(&mut self, id: RecordingId, _at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        self.queue.remove(id);
        self.tries.forget(id);
        self.parked.remove(&id);
        match self.state {
            State::Working { id: current, .. } if current == id => {
                self.state = State::Draining;
                out.push(SyncOutput::Tx(TxCmd::Cancel(id)));
            }
            State::Writing(current) if current == id => self.state = State::Draining,
            _ => {}
        }
        out
    }

    /// The battery reading; below `P_TX_BAT_MIN` the session ends after the current memo.
    pub fn battery(&mut self, percent: u8) -> Vec<SyncOutput> {
        if percent >= P_TX_BAT_MIN {
            return Vec::new();
        }
        self.stop_after_current(EndReason::BatteryLow)
    }

    /// `TRANSCRIBE` was turned off: the current request is still answered and stored.
    pub fn setting_off(&mut self) -> Vec<SyncOutput> {
        self.stop_after_current(EndReason::SettingOff)
    }

    fn stop_after_current(&mut self, reason: EndReason) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        match self.state.clone() {
            State::Idle | State::Ending(_) => {}
            // the outlet does not depend on `TRANSCRIBE`
            State::Outlet(_) if reason == EndReason::SettingOff => {}
            // the connectors do not depend on `TRANSCRIBE` either
            State::Conn(_) if reason == EndReason::SettingOff => {}
            State::Conn(step) => self.stop_conn(step, reason, &mut out),
            State::Outlet(step) => self.stop_outlet(step, reason, &mut out),
            // the look does not depend on `TRANSCRIBE` either
            State::Look(_) if reason == EndReason::SettingOff => {}
            State::Look(step) => self.stop_look(step, reason, &mut out),
            State::Joining | State::ClockSync | State::Organising => self.finish(reason, &mut out),
            State::Working { .. } | State::Writing(_) | State::Draining => {
                self.stop.get_or_insert(reason);
            }
        }
        out
    }

    /// `P_TX_AWAKE_MAX` ran out: cancel what is out and end. A transcript that is
    /// being written is finished first.
    pub fn awake_max(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        self.end_now(EndReason::AwakeMax, at, &mut out);
        out
    }

    /// The user cancelled the radio start: the session ends as at the awake limit,
    /// what was sent stays sent and its memos wait for the next session.
    pub fn user_cancelled(&mut self, at: &Now) -> Vec<SyncOutput> {
        let mut out = Vec::new();
        self.end_now(EndReason::Cancelled, at, &mut out);
        out
    }

    /// Ends the session for `reason` now, except for what is being written or discarded, which is
    /// finished first.
    fn end_now(&mut self, reason: EndReason, at: &Now, out: &mut Vec<SyncOutput>) {
        match self.state {
            State::Idle | State::Ending(_) => {}
            State::Working { id, .. } => {
                self.mark(id, MemoState::Queued, at, out);
                out.push(SyncOutput::Tx(TxCmd::Cancel(id)));
                self.finish(reason, out);
            }
            State::Writing(_) | State::Draining => {
                self.stop.get_or_insert(reason);
            }
            State::Joining
            | State::ClockSync
            | State::Organising
            | State::Conn(_)
            | State::Outlet(_)
            | State::Look(_) => {
                self.finish(reason, out);
            }
        }
    }

    /// Organising found a service problem (key rejected, no credit): the same
    /// outcome as one found by a transcription. Both queues pause (the problem is persisted), the
    /// user is told once and the session ends.
    pub fn org_problem(&mut self, problem: Problem, at: &Now) -> Vec<SyncOutput> {
        let mut out = vec![
            SyncOutput::Persist(SettingsChange::TxProblem(Some(problem))),
            SyncOutput::Toast(problem),
        ];
        self.failed(FailureClass::Service(problem), at);
        self.end_now(EndReason::ServiceProblem(problem), at, &mut out);
        out
    }

    /// Organising keeps the session while it has a queued, running or uncommitted job. Called
    /// before the events that can end the session, and after the ones that change the organiser;
    /// when the hold is let go in the waiting state the session ends, or goes on with transcription
    /// work that arrived.
    pub fn hold(&mut self, hold: bool, at: &Now) -> Vec<SyncOutput> {
        self.hold = hold;
        let mut out = Vec::new();
        if !hold && self.state == State::Organising {
            self.next_memo(at, &mut out);
        }
        out
    }

    /// A transcript is being written.
    pub fn is_writing(&self) -> bool {
        matches!(self.state, State::Writing(_))
    }

    /// Only organising keeps the session open.
    pub fn is_organising(&self) -> bool {
        self.state == State::Organising
    }

    /// The radio is up and the clock is good: a request may be sent (the join and the clock sync are
    /// over, the end has not begun).
    pub fn is_online(&self) -> bool {
        matches!(
            self.state,
            State::Working { .. } | State::Writing(_) | State::Draining | State::Organising
        )
    }

    /// When the retry wait ends, the only deadline a session has of its own.
    pub fn next_deadline(&self) -> Option<Millis> {
        self.retry_at
    }

    /// The deadline passed: the memos that waited are sent again from their first part.
    pub fn deadline(&mut self, at: &Now) -> Vec<SyncOutput> {
        if let State::Conn(step) = self.state {
            return self.conn_deadline(step, at);
        }
        if let State::Outlet(step) = self.state.clone() {
            return self.outlet_deadline(step, at);
        }
        Vec::new()
    }
}

fn millis_to_secs(ms: u64) -> i64 {
    i64::try_from(ms / 1000).unwrap_or(i64::MAX)
}
