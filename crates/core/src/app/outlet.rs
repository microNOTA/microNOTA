// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Events reach the outbox with their change, the `app` side.
//!
//! Every change the outlet reports has one **commit point** and its event is written so that after
//! a power cut the change and its event both exist or neither does:
//!
//! | Change | Commit point | The event |
//! |--------|--------------|-----------|
//! | a journal record | the journal line | after `Appended`, [`derive`](crate::outlet::derive::derive) → `OutletStore::Append { jseq }`; the load applies the records above `STATE.jseq` one at a time and derives them again |
//! | a recording kept | the WAV | after the capture's end with `rec`; the load derives the recordings above `rec` (crash recordings too) |
//! | a transcript | the `.TXT` (the transcript wins over the `.TXS`) | the line goes **before** the `.TXT`; a pending line whose transcript is not there is dropped at load |
//! | a memo without a result deleted | the WAV's removal | the line goes **before** it; a pending line whose WAV still exists is dropped at load, and `Withdraw` follows the removal |
//!
//! `OUTLET` off derives and writes nothing; turning it on sends `OutletStore::Start`, which sets the
//! marks to now. Nothing here adds a wake or a timer: the lines are written when the
//! change is, and sent in a session that something else started.
//!
//! Status: `OutletStore::{Clear { outbox, problem }, Status}` is answered by
//! `OutletEvent::Status { waiting, blocked, note }`; `App::outlet_status()` and the page's
//! `WebEvent::OutletClear` use it, and a changed URL or a new or removed token forgets an outlet problem
//! (`apply_setting`). Send test: `WebEvent::OutletTest`, `App::outlet_test()`, the
//! `Testing` step. Web delay: `App::outlet_delay_deadline()` is the one timer, only while
//! web mode is on the home network. Outbox: `OutletFlow`, the derivation after `Appended`,
//! the tail the load applies one record at a time, `memo.recorded`, `memo.transcribed` and `memo.deleted`
//! derived before their change, `Withdraw`, the compaction gate; `StoreCmd::Outlet(OutletStore::{Append,
//! Withdraw, Start})` is answered by `StoreEvent::Outlet(OutletEvent::{Loaded, Written, Failed})`, and
//! `LoadedAgenda::with_tail` carries the tail.
//!
//! `Before::of` is read in `agenda_appended` before `apply`; the derivation runs at the end of the
//! `Appended` handling.

use super::agenda::AgendaState;
use super::command::Run;
use super::page::Deleter;
use super::{App, Effect, OutletEvent, OutletStore, StoreCmd};
use crate::agenda::journal::{apply, Record};
use crate::agenda::model::Agenda;
use crate::outlet::answer::Class;
use crate::outlet::derive::{self, AudioPlan, Before, Ctx, Memos};
use crate::outlet::line::{Entry, Fact, Src};
use crate::outlet::phase::{Ask, Body, OutletOut, OutletWork, Request, Sent};
use crate::outlet::sendtest::{SendTest, TestDone};
use crate::outlet::state::{status_of, CmdMark, Epoch, Note, OutletState, Status};
use crate::outlet::webdelay::WebDelay;
use crate::outlet::wire::{
    Envelope, ItemRef, MemoFacts, MemoStates, OrganiseState, RequestKind, Source, TranscribeState,
};
use crate::recording::{RecordingId, PCM_BYTES_PER_SEC, WAV_HEADER_LEN};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::session::{EndReason, TriggerKind};
use crate::web::{Ticket, WebReply, WebState};

/// Transcript lengths kept for `text_len`: the most recent memos (a length is 8 bytes).
const LENGTHS_KEPT: usize = 32;

/// What the outlet's derivation keeps between events.
#[derive(Default)]
pub(super) struct OutletFlow {
    /// The record just applied and what it took out, until the end of the `Appended` handling
    /// (the organiser and the edit queue settle their own state first).
    pending: Option<Box<(Record, Before)>>,
    /// The highest journal record whose events were handed over (or that gives none).
    handled: u64,
    /// `Append`s and `Start`s the store has not answered yet.
    inflight: u32,
    /// An append failed: the records above the card's `jseq` are derived again at the next load, so
    /// the journal is not compacted before it.
    failed: bool,
    /// `OUTLET` was turned on and the marks are not set yet.
    start: bool,
    /// The store has an outbox with marks (it said so at a list load, or answered our `Start`);
    /// without one the first thing sent is `Start`, so a first line never makes an outbox whose
    /// marks are zero (the load would then derive the whole past).
    known: bool,
    /// The lines and audio entries that wait, as the store last said (`Loaded`, `Written`,
    /// `Built`, `Settled`).
    waiting: u32,
    /// A problem stops the deliveries until the URL or the token changes, as the
    /// store last said.
    blocked: bool,
    /// The second line of the status as the store last said: what the page shows.
    note: Note,
    /// The page's Send test: RAM only, read by `GET /settings/outlet/test`.
    test: SendTest,
    /// The short delay of web mode: RAM only, armed by an appended event while web mode
    /// runs on the home network, gone when it does not.
    delay: WebDelay,
    /// Recordings the store found above `rec` without a `memo.recorded` line.
    fresh: Vec<crate::app::Fresh>,
    /// `(memo, bytes)` of the transcripts this session wrote or read, for `text_len`.
    lengths: Vec<(u32, u32)>,
    /// `STATE.cmd` as the store last said (the list load) and as this `app` advanced it: the `app` is the only writer, so it is what `check` resumes from.
    mark: Option<CmdMark>,
    /// The batch of a pull being applied (`app/command.rs`).
    pub(super) run: Option<Run>,
    /// **Send existing data** under way: RAM only, `app/existing.rs`.
    pub(super) existing: Option<super::existing::Run>,
    /// The heads of the undo file and the undo being read: `app/undo.rs`.
    pub(super) undo: super::undo::UndoBook,
}

impl std::fmt::Debug for OutletFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "OutletFlow(handled {}, inflight {}, failed {}, start {}, known {}, fresh {})",
            self.handled,
            self.inflight,
            self.failed,
            self.start,
            self.known,
            self.fresh.len()
        )
    }
}

impl OutletFlow {
    /// The command mark as an `OutletState`, which owns the resume rules (`was_applied`).
    pub(super) fn ledger(&self) -> OutletState {
        let mut state = OutletState::new(Epoch::default(), 0, 0);
        state.cmd.clone_from(&self.mark);
        state
    }

    pub(super) fn with_ledger(&mut self, change: impl FnOnce(&mut OutletState)) {
        let mut state = self.ledger();
        change(&mut state);
        self.mark = state.cmd;
    }

    /// The store has the outbox with its marks, and no `Start` is owed: a line may be appended.
    pub(super) fn marked(&self) -> bool {
        self.known && !self.start
    }

    fn note_length(&mut self, memo: u32, bytes: u32) {
        self.lengths.retain(|(held, _)| *held != memo);
        if self.lengths.len() == LENGTHS_KEPT {
            self.lengths.remove(0);
        }
        self.lengths.push((memo, bytes));
    }
}

/// What the agenda does not know of a memo, from the lists the `app` keeps.
pub(super) struct MemoView<'a> {
    pub(super) app: &'a App,
    pub(super) agenda: Option<&'a Agenda>,
}

impl Memos for MemoView<'_> {
    fn facts(&self, memo: u32) -> MemoFacts {
        let id = RecordingId::new(memo);
        let meta = id.and_then(|id| self.app.list.meta(id));
        let transcribe = id.map_or(TranscribeState::NotQueued, |id| {
            self.app.tx.queue().state(id).into()
        });
        let result = id.and_then(|id| self.agenda.and_then(|agenda| agenda.memo(id)));
        let organise = match (result, id) {
            (Some(_), _) => OrganiseState::Organised,
            (None, Some(id)) => self.app.org.state(id).into(),
            (None, None) => OrganiseState::NotOrganised,
        };
        MemoFacts {
            started: meta.and_then(|m| m.recorded_at()),
            length_s: meta.map(|m| u32::try_from(m.length_secs()).unwrap_or(u32::MAX)),
            states: MemoStates {
                transcribe,
                organise,
            },
        }
    }

    fn transcript_len(&self, memo: u32) -> Option<u32> {
        let held = &self.app.outlet_flow.lengths;
        held.iter().find(|(m, _)| *m == memo).map(|(_, len)| *len)
    }
}

impl App {
    fn outlet_on(&self) -> bool {
        self.outlet.form.on
    }

    /// The UTC moment of an event of the device's own: none while the clock is not set.
    fn outlet_at(&self, now: Millis) -> Option<UnixSecs> {
        self.reminder_utc(now)
    }

    pub(super) fn outlet_ctx<'a>(&'a self, memos: &'a dyn Memos) -> Ctx<'a> {
        Ctx {
            device: self.web.host_name(),
            zone: self.zone_name,
            rule: &self.tz,
            switches: self.outlet.form.switches,
            transcripts: self.outlet.form.transcripts,
            audio: self.outlet.form.audio,
            memos,
        }
    }

    /// The lines of a record just applied; the agenda is the one after it.
    fn outlet_entries(&self, record: &Record, before: &Before) -> Vec<Entry> {
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return Vec::new();
        };
        let view = MemoView {
            app: self,
            agenda: Some(agenda),
        };
        let ctx = self.outlet_ctx(&view);
        derive::derive(record, agenda, before, &ctx)
            .into_iter()
            .filter_map(|draft| derive::entry(draft, Src::Journal(record.seq)))
            .collect()
    }

    /// One memo's own event as a line.
    fn outlet_memo_entry(
        &self,
        fact: Fact,
        draft: Option<derive::Draft>,
        memo: RecordingId,
    ) -> Vec<Entry> {
        let src = Src::Memo(memo.number(), fact);
        draft
            .and_then(|draft| derive::entry(draft, src))
            .into_iter()
            .collect()
    }

    // --- the store's end ---------------------------------------------------------------------

    /// Sends the lines and the marks. Nothing is written for a record that gives no line: its
    /// `jseq` is only counted here (`handled`), because deriving it again after a power cut gives
    /// nothing either (the mark advances with every derivation).
    fn outlet_send(
        &mut self,
        lines: Vec<Entry>,
        jseq: Option<u64>,
        rec: Option<u32>,
        fx: &mut Vec<Effect>,
    ) {
        if let Some(seq) = jseq {
            self.outlet_flow.handled = self.outlet_flow.handled.max(seq);
        }
        if lines.is_empty() && rec.is_none() {
            return;
        }
        self.outlet_append(lines, jseq, rec, fx);
    }

    pub(super) fn outlet_append(
        &mut self,
        lines: Vec<Entry>,
        jseq: Option<u64>,
        rec: Option<u32>,
        fx: &mut Vec<Effect>,
    ) {
        if !lines.is_empty() {
            self.outlet_web_event();
        }
        self.outlet_flow.inflight += 1;
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Append {
            lines,
            jseq,
            rec,
        })));
    }

    /// The lines and audio entries waiting in the outbox as the store last said: what the status
    /// shows.
    pub fn outlet_waiting(&self) -> u32 {
        self.outlet_flow.waiting
    }

    /// The two lines of the outlet's status as the page shows them: the
    /// switch and the count, then the one thing that matters most, as the store last said.
    pub fn outlet_status(&self) -> Status {
        status_of(
            self.outlet_on(),
            self.outlet_flow.waiting,
            self.outlet_flow.note,
        )
    }

    /// The page's **Clear**: the outbox is emptied by the store. The count shows 0 at
    /// once; the store's answer brings the rest of the status.
    pub(super) fn outlet_cleared(&mut self, ticket: Ticket, fx: &mut Vec<Effect>) {
        self.existing_stop();
        let flow = &mut self.outlet_flow;
        flow.waiting = 0;
        if matches!(flow.note, Note::Gap(_)) {
            flow.note = Note::None;
        }
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Clear {
            outbox: true,
            problem: false,
        })));
        fx.push(Effect::WebReply(ticket, WebReply::Saved));
    }

    /// The URL or the token changed: a problem that stopped the deliveries is forgotten. The next session tries again.
    pub(super) fn outlet_problem_cleared(&mut self, fx: &mut Vec<Effect>) {
        let flow = &mut self.outlet_flow;
        flow.blocked = false;
        if matches!(flow.note, Note::Problem(_)) {
            flow.note = Note::None;
        }
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Clear {
            outbox: false,
            problem: true,
        })));
    }

    /// The store's answers.
    pub(super) fn on_outlet_store(
        &mut self,
        now: Millis,
        event: OutletEvent,
        fx: &mut Vec<Effect>,
    ) {
        match event {
            OutletEvent::Loaded {
                fresh,
                waiting,
                blocked,
                cmd,
                undo,
                ..
            } => {
                self.outlet_flow.undo.load(undo);
                self.outlet_flow.mark = cmd;
                self.outlet_flow.known = true;
                self.outlet_flow.waiting = waiting;
                self.outlet_flow.blocked = blocked;
                self.outlet_flow.fresh = fresh;
                self.outlet_fresh(now, fx);
                fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Status)));
            }
            OutletEvent::Written { waiting, .. } => {
                self.outlet_flow.known = true;
                self.outlet_flow.waiting = waiting;
                self.outlet_flow.inflight = self.outlet_flow.inflight.saturating_sub(1);
                self.existing_written(fx);
            }
            OutletEvent::Failed => {
                self.outlet_flow.inflight = self.outlet_flow.inflight.saturating_sub(1);
                self.outlet_flow.failed = true;
                self.existing_stop();
            }
            OutletEvent::Built {
                request,
                waiting,
                blocked,
            } => {
                self.outlet_counted(waiting, blocked);
                let outputs = self.tx.built(request, &self.tx_clock(now));
                self.apply_tx(now, outputs, fx);
            }
            OutletEvent::BuiltAudio {
                audio,
                waiting,
                blocked,
            } => {
                self.outlet_counted(waiting, blocked);
                let outputs = self.tx.built_audio(audio, &self.tx_clock(now));
                self.apply_tx(now, outputs, fx);
            }
            OutletEvent::BuildFailed => {
                let outputs = self.tx.build_failed();
                self.apply_tx(now, outputs, fx);
            }
            OutletEvent::Settled { waiting, blocked } => self.outlet_counted(waiting, blocked),
            OutletEvent::Status {
                waiting,
                blocked,
                note,
            } => {
                self.outlet_counted(waiting, blocked);
                self.outlet_flow.note = note;
            }
            OutletEvent::Known(known) => self.existing_known(known, fx),
            OutletEvent::UndoRead { n, line } => self.undo_read(n, line, fx),
        }
    }

    fn outlet_counted(&mut self, waiting: u32, blocked: bool) {
        self.outlet_flow.waiting = waiting;
        self.outlet_flow.blocked = blocked;
    }

    // --- the session's outlet phase ----------------------------------------------------------

    /// What the outlet has to send now, for the session machine: ready with the
    /// URL and the token set and no problem; lines waiting, or an append on its way to the outbox.
    pub(super) fn outlet_work(&self) -> OutletWork {
        let usable = self.outlet.ready() && self.outlet.token_set;
        OutletWork {
            ready: usable && !self.outlet_flow.blocked,
            pending: self.outlet_flow.waiting > 0 || self.outlet_flow.inflight > 0,
            pull: self.outlet.form.pull,
            test: self.outlet_flow.test == SendTest::Waiting,
            stopped: usable && self.outlet_flow.blocked,
            capture: self.org_blocked(),
            web_start: false,
            audio: self.outlet_audio_wanted(),
        }
    }

    // --- web mode: the short delay and the capture -------------

    /// An event was appended to the outbox: while web mode runs on the home network and the outlet
    /// can send, the short delay is armed, or armed again for more events of the same action.
    fn outlet_web_event(&mut self) {
        if self.web.state() == WebState::Home && self.outlet_work().ready {
            self.outlet_flow.delay.event(self.last_now);
        }
    }

    /// When the short delay ends. The only timer of the outlet: it exists while web mode runs on
    /// the home network and a group of events waits, never otherwise.
    pub fn outlet_delay_deadline(&self) -> Option<Millis> {
        self.outlet_flow
            .delay
            .deadline()
            .filter(|_| self.web.state() == WebState::Home)
    }

    /// Runs at the end of every event: the delay that ended makes a `WebMode` session start, or the
    /// running one takes the delivery next. The delivery waits while a capture runs
    /// (`org_blocked`'s rule) and while a session runs; when that session ended without it, one
    /// follows unless the session failed (the next event or trigger tries again).
    pub(super) fn outlet_web_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.web.state() != WebState::Home {
            return self.outlet_flow.delay.clear();
        }
        if self.outlet_delay_deadline().is_some_and(|at| at <= now) {
            self.outlet_flow.delay.ended(now);
        }
        if !self.outlet_flow.delay.is_owed() {
            return;
        }
        let work = self.outlet_work();
        if !(work.ready && work.pending) {
            return self.outlet_flow.delay.settled();
        }
        if work.capture || self.tx.is_running() {
            return;
        }
        self.outlet_flow.delay.settled();
        self.tx_trigger(now, TriggerKind::WebMode, fx);
    }

    /// A capture started or ended: the outlet's request in flight is dropped, or the held phase goes on.
    pub(super) fn outlet_gate(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let outputs = self.tx.outlet_gate(self.org_blocked(), &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    // --- Send test ------------------------------------------------------

    /// Where the page's test stands and how it ended: what `GET /settings/outlet/test` shows.
    pub fn outlet_test(&self) -> SendTest {
        self.outlet_flow.test
    }

    /// The page's **Send test**: only on the home network (the hotspot has no internet), with a
    /// URL and a token, and one at a time. The test heads the next outlet request of a
    /// `WebMode` session, which starts for it when none runs; nothing goes into the outbox. The
    /// answer is `Saved` when the test is under way (it can still end `NotSent`: the page reads
    /// that), `Failed` when it could not even be asked.
    pub(super) fn outlet_test_asked(&mut self, now: Millis, ticket: Ticket, fx: &mut Vec<Effect>) {
        let possible = self.web.state() == WebState::Home
            && self.outlet.form.url.is_some()
            && self.outlet.token_set
            && !self.outlet_flow.test.is_running();
        if !possible {
            return fx.push(Effect::WebReply(ticket, WebReply::Failed));
        }
        self.outlet_flow.test = SendTest::Waiting;
        // a session that runs takes the test at its next request; one that does not is started
        self.tx.set_outlet(self.outlet_work());
        self.tx.set_conn(self.conn_work());
        let outputs = self.tx.trigger(
            TriggerKind::WebMode,
            &self.tx_conditions(),
            &self.tx_clock(now),
        );
        let skipped = outputs
            .iter()
            .any(|output| matches!(output, crate::transcribe::session::SyncOutput::Skipped(_)));
        self.apply_tx(now, outputs, fx);
        if skipped {
            self.outlet_flow.test = SendTest::Done(TestDone::NotSent);
        }
        fx.push(Effect::WebReply(ticket, WebReply::Saved));
    }

    /// The session ended: a test it never sent is over, and a delivery owed to web mode's delay is
    /// not owed after a session that failed (the next event or trigger tries again).
    pub(super) fn outlet_session_ended(&mut self, reason: EndReason) {
        self.outlet_flow.test = self.outlet_flow.test.session_ended();
        if reason != EndReason::Empty {
            self.outlet_flow.delay.settled();
        }
    }

    /// The body of the test request: the envelope of kind `test` with no events (the example
    /// `docs/outlet/examples/request.test.json`), built here because no line of the outbox is
    /// in it.
    fn outlet_test_request(&self, now: Millis) -> Option<Request> {
        let at = self.tx_clock(now).utc?;
        let host = self.web.host_name().to_string();
        let envelope = Envelope::new(RequestKind::Test, &host, at, None, Vec::new());
        let bytes = serde_json::to_vec(&envelope).ok()?;
        Some(Request {
            body: Body::new(bytes),
            events: 0,
            pull: false,
        })
    }

    fn outlet_test_building(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.outlet_flow.test = SendTest::Sending;
        let request = self.outlet_test_request(now);
        if request.is_none() {
            self.outlet_flow.test = SendTest::Done(TestDone::NotSent);
        }
        let outputs = self.tx.built(request, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// The test's answer: kept for the page, and the `store` lifts or sets the problem; its
    /// status follows so the page and `SENDING ›` drop a problem a pass cleared.
    fn outlet_test_settled(&mut self, class: Class, status: Option<u16>, fx: &mut Vec<Effect>) {
        self.outlet_flow.test = SendTest::Done(TestDone::Answered { class, status });
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Status)));
    }

    /// A phase order for the `store`, with what only the `app` knows: the device's name and the
    /// time of the request.
    pub(super) fn outlet_phase_out(&mut self, now: Millis, out: OutletOut, fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now).utc.unwrap_or(UnixSecs::new(0));
        let cmd = match out {
            OutletOut::Build(Ask::Test) => return self.outlet_test_building(now, fx),
            OutletOut::Build(Ask::Audio) if !self.outlet_audio_wanted() => {
                // the switch is looked at again before every request
                let outputs = self.tx.built_audio(None, &self.tx_clock(now));
                return self.apply_tx(now, outputs, fx);
            }
            OutletOut::Build(ask) => OutletStore::Build {
                ask,
                device: self.web.host_name().to_string(),
                sent: at,
            },
            OutletOut::Settle(settle) => {
                let sent = settle.sent;
                fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Settle {
                    settle,
                    at,
                })));
                if sent == Sent::Test {
                    self.outlet_test_settled(settle.class, settle.status, fx);
                }
                return;
            }
            OutletOut::Tidy => {
                // the phase is over: the page's status follows what it delivered
                fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Tidy)));
                OutletStore::Status
            }
            OutletOut::Commands(batch) => return self.command_batch(batch, fx),
            OutletOut::TestWaits => {
                self.outlet_flow.test = SendTest::Waiting;
                return;
            }
        };
        fx.push(Effect::Store(StoreCmd::Outlet(cmd)));
    }

    /// The item as it is now, as a `snapshot` line answering a stale command: source
    /// `outlet`, the command's id. `None` when it is gone, its kind is switched off or the clock is
    /// not set.
    pub(super) fn outlet_snapshot_line(&self, item: ItemRef, cmd: &str) -> Option<Entry> {
        let at = self.outlet_on().then(|| self.outlet_at(self.last_now))??;
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return None;
        };
        let view = MemoView {
            app: self,
            agenda: Some(agenda),
        };
        let ctx = self.outlet_ctx(&view);
        derive::snapshot_item(&ctx, at, Source::Outlet, Some(cmd), agenda, item)
            .and_then(|draft| derive::entry(draft, Src::None))
    }

    // --- journal records ---------------------------------------------------------------------

    /// A record was applied to the agenda (`Appended`): its derivation waits for the end of the
    /// handling. `before` was read before `apply`.
    pub(super) fn outlet_applied(&mut self, record: Record, before: Before) {
        if self.outlet_on() {
            self.outlet_flow.pending = Some(Box::new((record, before)));
        }
    }

    /// The end of the `Appended` handling: the record is derived and its lines go to the outbox.
    pub(super) fn outlet_appended(&mut self, fx: &mut Vec<Effect>) {
        let Some(pending) = self.outlet_flow.pending.take() else {
            return;
        };
        let (record, before) = *pending;
        if !self.outlet_on() {
            return;
        }
        let lines = self.outlet_entries(&record, &before);
        self.outlet_send(lines, Some(record.seq), None, fx);
    }

    /// The load: the records above what the outbox derived are applied one at a time, each
    /// derived right after. With the outlet off they are only
    /// applied.
    pub(super) fn outlet_replay(&mut self, tail: Vec<Record>, fx: &mut Vec<Effect>) {
        let on = self.outlet_on();
        let mut lines = Vec::new();
        let mut applied = false;
        for record in tail {
            if record.seq <= self.agenda_books.seq {
                continue;
            }
            let AgendaState::Loaded(agenda) = &mut self.agenda else {
                break;
            };
            let before = if on {
                Before::of(&record, agenda)
            } else {
                Before::default()
            };
            if apply(agenda, &record).is_err() {
                continue;
            }
            self.agenda_books.seq = record.seq;
            applied = true;
            if on {
                lines.extend(self.outlet_entries(&record, &before));
            }
        }
        let seq = self.agenda_books.seq;
        if on && applied {
            self.outlet_flow.handled = self.outlet_flow.handled.max(seq);
            self.outlet_append(lines, Some(seq), None, fx);
        }
        self.outlet_flow.handled = self.outlet_flow.handled.max(seq);
    }

    /// The journal may be compacted: every record is derived and nothing is on its way to the
    /// card (compaction waits for `jseq >= seq`).
    pub(super) fn outlet_compaction_ok(&self) -> bool {
        let flow = &self.outlet_flow;
        !self.outlet_on()
            || (flow.pending.is_none()
                && flow.inflight == 0
                && !flow.failed
                && !flow.start
                && flow.known
                && flow.handled >= self.agenda_books.seq)
    }

    // --- recordings --------------------------------------------------------------------------

    /// A capture ended and its recording is on the card. The line goes to the outbox with `rec`
    /// (an answer to a question is no memo: only `rec` moves). With no clock nothing is written, so
    /// the load finds the recording above `rec` later.
    pub(super) fn outlet_kept(
        &mut self,
        now: Millis,
        id: RecordingId,
        samples: u64,
        answer: bool,
        fx: &mut Vec<Effect>,
    ) {
        let Some(at) = self.outlet_on().then(|| self.outlet_at(now)).flatten() else {
            return;
        };
        let started = self.rec.and_then(|rec| rec.started_at);
        let length_s = u32::try_from(samples * 2 / PCM_BYTES_PER_SEC).unwrap_or(u32::MAX);
        let lines = if answer {
            Vec::new()
        } else {
            let view = MemoView {
                app: self,
                agenda: self.agenda(),
            };
            let mut facts = view.facts(id.number());
            facts.started = started;
            facts.length_s = Some(length_s);
            let bytes = samples * 2 + WAV_HEADER_LEN;
            self.outlet_recorded_lines(at, id, facts, bytes)
        };
        self.outlet_append(lines, None, Some(id.number()), fx);
    }

    /// The store found recordings above `rec` with no line: they are reported, answers aside (the
    /// agenda must be in memory to know them).
    pub(super) fn outlet_fresh(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if !self.outlet_on()
            || self.outlet_flow.fresh.is_empty()
            || !matches!(self.agenda, AgendaState::Loaded(_))
        {
            return;
        }
        let answers = self.answer_recordings();
        let mut fresh = std::mem::take(&mut self.outlet_flow.fresh);
        crate::sorted::by_key(&mut fresh, |f| f.id);
        let mut lines = Vec::new();
        let mut top = None;
        let mut kept = Vec::new();
        for item in fresh {
            let Some(at) = item.started.or_else(|| self.outlet_at(now)) else {
                kept.push(item);
                continue;
            };
            top = top.max(Some(item.id.number()));
            if answers.contains(&item.id) {
                continue;
            }
            let view = MemoView {
                app: self,
                agenda: self.agenda(),
            };
            let mut facts = view.facts(item.id.number());
            facts.started = item.started;
            facts.length_s = Some(item.length_s);
            lines.extend(self.outlet_recorded_lines(at, item.id, facts, item.bytes));
        }
        self.outlet_flow.fresh = kept;
        if top.is_some() {
            self.outlet_append(lines, None, top, fx);
        }
    }

    // --- transcripts -------------------------------------------------------------------------

    /// A transcript is about to be written (`TxStore::WriteTranscript`, `text` is what the file
    /// will hold): the `memo.transcribed` line goes to the outbox first, in the store's order, so
    /// that the transcript, which is the commit point, never exists without it.
    pub(super) fn outlet_transcribed(
        &mut self,
        now: Millis,
        id: RecordingId,
        text: &str,
        fx: &mut Vec<Effect>,
    ) {
        if !self.outlet_on() {
            return;
        }
        let bytes = text.len() - text.matches("\r\n").count();
        let len = u32::try_from(bytes).unwrap_or(u32::MAX);
        self.outlet_flow.note_length(id.number(), len);
        let Some(at) = self.outlet_at(now).filter(|_| !text.is_empty()) else {
            return;
        };
        let view = MemoView {
            app: self,
            agenda: self.agenda(),
        };
        let mut facts = view.facts(id.number());
        facts.states.transcribe = TranscribeState::Done;
        let draft = derive::memo_transcribed(&self.outlet_ctx(&view), at, id.number(), facts, len);
        let lines = self.outlet_memo_entry(Fact::Transcribed, draft, id);
        self.outlet_send(lines, None, None, fx);
    }

    /// The organiser read a memo's transcript: its length is known for `text_len`.
    pub(super) fn outlet_note_length(&mut self, id: RecordingId, bytes: usize) {
        if self.outlet_on() {
            let len = u32::try_from(bytes).unwrap_or(u32::MAX);
            self.outlet_flow.note_length(id.number(), len);
        }
    }

    // --- deletes -----------------------------------------------------------------------------

    /// A memo without a result is about to be deleted (a memo with one is deleted by its journal
    /// record, which derives `memo.deleted` itself): the line goes to the outbox before the file
    /// is removed. An answer recording is no memo.
    pub(super) fn outlet_memo_deleting(
        &mut self,
        id: RecordingId,
        who: Deleter,
        fx: &mut Vec<Effect>,
    ) {
        let source = match who {
            Deleter::Page(..) => Source::Page,
            Deleter::Device => Source::Device,
            Deleter::Quiet => return,
        };
        let Some(at) = self
            .outlet_on()
            .then(|| self.outlet_at(self.last_now))
            .flatten()
        else {
            return;
        };
        let view = MemoView {
            app: self,
            agenda: self.agenda(),
        };
        let draft = derive::memo_deleted(&self.outlet_ctx(&view), at, source, id.number());
        let lines = self.outlet_memo_entry(Fact::Deleted, draft, id);
        self.outlet_send(lines, None, None, fx);
    }

    /// The store deleted the recording: what waits of it in the outbox is never sent.
    pub(super) fn outlet_deleted(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        if self.outlet_on() {
            fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Withdraw(id))));
        }
    }

    // --- audio -----------------------------

    /// Audio may go now: the outlet and **send audio** are on.
    fn outlet_audio_wanted(&self) -> bool {
        self.outlet_on() && self.outlet.form.audio
    }

    /// The lines of a recording just kept: its `memo.recorded` (when that kind is on) and, where
    /// **send audio** is on and the recording is not over `P_OUT_AUDIO_MAX`, the audio entry right
    /// behind it, which the outbox ties to that line (`Outbox::append`).
    fn outlet_recorded_lines(
        &self,
        at: UnixSecs,
        id: RecordingId,
        facts: MemoFacts,
        bytes: u64,
    ) -> Vec<Entry> {
        let view = MemoView {
            app: self,
            agenda: self.agenda(),
        };
        let ctx = self.outlet_ctx(&view);
        let plan = ctx.audio_plan(facts.length_s);
        let draft = derive::memo_recorded(&ctx, at, id.number(), facts);
        let mut lines = self.outlet_memo_entry(Fact::Recorded, draft, id);
        if plan == AudioPlan::Send {
            let size = u32::try_from(bytes).unwrap_or(u32::MAX);
            lines.push(Entry::audio(id.number(), None, size, at));
        }
        lines
    }

    /// **Send audio** was turned off: what waits of it is dropped at once (the switch is looked at
    /// again before every request as well).
    pub(super) fn outlet_audio_off(&mut self, fx: &mut Vec<Effect>) {
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::DropAudio)));
    }

    // --- the switch --------------------------------------------------------------------------

    /// `OUTLET` changed: turning it on sets the marks to now once the agenda is in memory; turning it off drops what waited to be derived.
    pub(super) fn outlet_toggled(&mut self, was_on: bool) {
        match (was_on, self.outlet_on()) {
            (false, true) => {
                self.outlet_flow.start = true;
                self.want_agenda();
            }
            (true, false) => {
                self.existing_stop();
                self.outlet_flow.start = false;
                self.outlet_flow.pending = None;
                self.outlet_flow.fresh.clear();
            }
            _ => {}
        }
    }

    /// The end of every event: the marks of a switch that was turned on, or of an outbox the card
    /// does not have yet, are set when the agenda is loaded and no record is on its way.
    pub(super) fn outlet_settle(&mut self, fx: &mut Vec<Effect>) {
        let ready = matches!(self.agenda, AgendaState::Loaded(_))
            && self.agenda_books.appends.is_empty()
            && self.outlet_flow.pending.is_none();
        let wanted = self.outlet_flow.start || !self.outlet_flow.known;
        if !(wanted && self.outlet_on() && ready) {
            return;
        }
        let seq = self.agenda_books.seq;
        self.outlet_flow.start = false;
        self.outlet_flow.known = true;
        self.outlet_flow.handled = seq;
        self.outlet_flow.inflight += 1;
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Start {
            jseq: seq,
        })));
    }

    /// The card went away: what the flow knew of the old one goes with it.
    pub(super) fn outlet_reset(&mut self) {
        self.outlet_flow = OutletFlow::default();
    }
}
