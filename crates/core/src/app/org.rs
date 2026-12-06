// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Organising inside the application.
//!
//! [`crate::organise::rounds::Organiser`] decides what is sent and committed; this file is the `App`
//! around it, as `app/tx.rs` is around the transcription `Sync`:
//!
//! * **Enqueue.** A transcript that was stored (`TranscriptWritten`) joins the organise queue while
//!   `ORGANISE` and `TRANSCRIBE` are on and a key is set. The `.OGS` line goes
//!   to the store at once, and the card's list ([`AgendaBooks::entries`]) is patched alike, so a list or
//!   the agenda arriving later still shows the memo *queued*.
//! * **Start.** Only inside a running session whose station is up and its clock good
//!   ([`crate::transcribe::session::Sync::is_online`]), with the agenda in memory (a memo's result decides
//!   *organised*): the oldest *queued* memo is marked *working*, its transcript and
//!   recording time are read by the `store` thread (`AgendaStore::ReadMemo`), and the organiser starts it.
//!   One read at a time; the organiser runs up to `P_ORG_PARALLEL` requests.
//! * **The shared session.** [`Sync::hold`](crate::transcribe::session::Sync::hold) keeps the session while the
//!   organiser has a queued, running or uncommitted job, under `P_TX_AWAKE_MAX`; the session's
//!   end aborts every job that is not being committed and ends the `org` thread. A service problem found by
//!   either side persists `txprob` and ends the session.
//! * **Commit.** `Commit` → [`crate::organise::commit::build`] → `agenda_commit` (`Append`) → `Appended` →
//!   the agenda applies it → `WriteResult` (the index follows from `agenda_appended`), the `.OGS` line is
//!   removed, the memo is *organised*. A record the card or the agenda refuses is a failed commit: *queued*,
//!   a try counted, nothing kept. One record is in flight at a time; a commit that meets
//!   another waits for it and is built again against the agenda it will meet.
//! * **No memo lost.** The `.OGS` *queued* line goes to the store in the command of the memo's
//!   done line, before it (`TxStore::MarkDoneQueued`); a refused commit writes it again; a transcript no step mentions is
//!   queued at boot by `OrgQueue::rebuild_repairing` against `STATS.JSN`'s `orgsince` (`rebuild_org` in `app/agenda.rs`).
//! * **Set aside.** The organiser's tries decide by reach whether a failed memo goes again after its own
//!   wait; a memo done for the session with a failure that counts is settled once (`org_settle_memo`): the `Q` line with `|f<n>`,
//!   or *set aside* at `P_SET_ASIDE` (`org_mark` refuses *queued* for a set-aside memo: an abort must not revive it).
//! * **Last failure.** The class and time of the newest failed request or commit are kept in RAM for the
//!   page's status ([`App::org_last_failure`]); `last.rs` keeps the failure across a reboot.
//! * **Hints.** The spelling hints (the product's names, the vocabulary, the projects: `request::hints`) go to the `tx` thread as `TxCmd::Hints` and into round 1 as its `Spelling:` line. The `Projects:` line
//!   shows a sub-project as `Work › Alpha` (`Names::context`); the hints and the check use plain names.
//!
//! Nothing here prints a transcript, a title, a name or a question: the commands and events print sizes
//! and ids only.

use std::collections::BTreeMap;

use super::agenda::{CommitError, OrgSince};
use super::types::{AgendaStore, OrgEvent, OrgReply, Payload, StatsStore};
use super::{AgendaState, App, Effect, StoreCmd};
use crate::agenda::change::{candidate_of, candidates, Recorded};
use crate::agenda::edit::{Env, Rejected};
use crate::agenda::journal::Src;
use crate::agenda::model::{
    Agenda, ChangeKind as ModelKind, DayWord, ItemRef, Origin, Pending as ModelPending, ProjectId,
    QuestionId,
};
use crate::agenda::question;
use crate::date::local_date_time;
use crate::organise::answer::check::{CheckCtx, PARENT_SEP};
use crate::organise::answer::{OrgFailure, OrgFailureClass, OrgOutcome, OrgReason};
use crate::organise::answered::plan_answer;
use crate::organise::commit::{self, BuildEnv};
use crate::organise::queue::{Entry, OrgKind, OrgState, StateFile, Stored};
use crate::organise::request::{self, Candidate, CandidateSet, Context, Pending};
use crate::organise::resolve::{Offer, Offers};
use crate::organise::rounds::{AnswerCommit, AnswerTo, Commit, OrgCmd, OrgOutput, Organiser};
use crate::organise::schema::{ChangeDraft, ChangeKind, DateOrigin};
use crate::params::{P_ORG_MODEL, P_TX_HINTS_MAX};
use crate::recording::RecordingId;
use crate::settings::ZoneName;
use crate::time::{Millis, UnixSecs};
use crate::transcribe::answer::{Class, Problem};
use crate::transcribe::session::{HintKinds, Hints, SyncOutput, TriggerKind, TxCmd, TxStore};
use crate::transcribe::state::StoredState;
use crate::usage::Audio;
use crate::view::ToastKind;

/// What the application keeps beside the organiser.
#[derive(Debug, Default)]
pub(super) struct OrgFlow {
    /// When each memo of the organiser was recorded (for the check and the candidates).
    recorded: BTreeMap<RecordingId, Option<UnixSecs>>,
    /// The audio seconds each memo's `.TXS` records, for its commit's usage.
    audio: BTreeMap<RecordingId, Audio>,
    /// The memo whose transcript the `store` thread is reading.
    reading: Option<RecordingId>,
    /// A finished memo that waits for the record in flight.
    commit_waiting: Option<Box<Commit>>,
    /// A settled answer that waits for the record in flight.
    answer_waiting: Option<Box<AnswerCommit>>,
    /// The commit whose record is on its way to the card: the `seq`, the memo (or the answer
    /// recording) and, for an answer, what follows its record once the card has it.
    committing: Option<(u64, RecordingId, Option<AnswerDone>)>,
    /// The `org` thread was sent a request and is not ended.
    thread_up: bool,
    /// The thread was ended on purpose because requests are held back: its `Ended` is no
    /// failure.
    parked: bool,
    /// `OrgCmd::End` is sent and `Ended` is not back: the thread may still hold a TLS connection,
    /// and the radio must not go down under it.
    ending: bool,
    /// The `tx` thread was begun in this session.
    tx_up: bool,
    /// The toast `Agenda full` was shown in this session.
    full_toasted: bool,
    /// The newest failed request or commit, for the page's status; kept in
    /// `STATS.JSN` at the end of a session (`last.rs`).
    pub(super) last_failure: Option<OrgFailure>,
    /// The follow-up of this memo asked for its candidates (`NeedOffers`) and waits for the older
    /// memos of the session.
    offers_held: Option<(RecordingId, Vec<CandidateSet>)>,
    /// The hints the `tx` thread was last given, and whether they are to be looked at again.
    hints: Vec<String>,
    hints_dirty: bool,
}

impl OrgFlow {
    pub(super) fn commit_pending(&self) -> bool {
        self.commit_waiting.is_some() || self.answer_waiting.is_some() || self.committing.is_some()
    }
}

/// The memos whose open copy changes with an answer's record and the recordings it ends.
#[derive(Debug)]
struct AnswerDone {
    memos: Vec<RecordingId>,
    answers: Vec<RecordingId>,
}

/// The `.OGS` *queued* line that a stored transcript owes the card, stamped with `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QueuedLine {
    at: Option<UnixSecs>,
}

impl App {
    /// The organiser, for checks.
    pub fn organiser(&self) -> &Organiser {
        &self.organiser
    }

    /// The newest failure of organising since the power-on, for the page's status: its class, and the time when the clock was set.
    pub fn org_last_failure(&self) -> Option<OrgFailure> {
        self.org_flow.last_failure
    }

    fn org_failed(&mut self, now: Millis, class: OrgFailureClass) {
        let at = self.tx_clock(now).utc;
        self.org_flow.last_failure = Some(OrgFailure { class, at });
    }

    /// Allows this many requests in flight at once instead of `P_ORG_PARALLEL`, for a
    /// scenario that tests the order of commits against requests that overtake each other. Call
    /// before `start`: it replaces the organiser. The product never calls it.
    pub fn set_org_parallel(&mut self, parallel: u8) {
        self.organiser = Organiser::new(parallel);
    }

    /// The zone name at boot (call before `start`); without it the zone is UTC. The page's zone change
    /// updates it (`SettingsChange::SetZone`).
    pub fn set_zone_name(&mut self, zone: Option<ZoneName>) {
        self.zone_name = zone.map_or("UTC", ZoneName::as_str);
        self.saved_zone = zone;
    }

    /// The re-read the page may undo, as the storage holds it (call before `start`).
    pub fn set_zone_reread(&mut self, id: Option<u32>) {
        self.zone_reread = id;
    }

    pub(super) fn org_zone_changed(&mut self, zone: ZoneName) {
        self.zone_name = zone.as_str();
        self.saved_zone = Some(zone);
    }

    /// Organising may start work now: both settings on, a key set, no service problem.
    fn org_starts(&self) -> bool {
        self.organise
            && self.tx_cfg.transcribe
            && self.tx_cfg.key_set
            && self.tx_cfg.problem.is_none()
    }

    /// The oldest queued memo or answer to organise next. An answer whose tie is not on the card yet
    /// waits for it.
    fn org_next(&self) -> Option<RecordingId> {
        self.org
            .next(self.organiser.tries(), self.last_now)
            .filter(|id| !self.answer_untied_yet(*id))
    }

    /// Whether a memo waits in the organise queue: from the queue once the agenda is in memory, from
    /// the card's state lines before (the transcription wake trigger meets this before the agenda is loaded).
    pub(super) fn org_work_waiting(&self) -> bool {
        if !self.organise {
            return false;
        }
        match self.agenda {
            AgendaState::Loaded(_) => self.org_next().is_some(),
            _ => self.org_queued_on_card(),
        }
    }

    fn org_queued_on_card(&self) -> bool {
        self.card_ok
            && self.agenda_books.failure.is_none()
            && self.agenda_books.entries.iter().any(|e| {
                matches!(
                    e.file,
                    StateFile::Queued | StateFile::Retry(_) | StateFile::Damaged
                ) && e.has_transcript
            })
    }

    /// The session is kept for organising: a job is queued, running or uncommitted. A memo
    /// that failed and waits for its retry is none of these: it is tried again at the next wake, by
    /// *Process again* or by `RETRY`.
    fn org_holds(&self) -> bool {
        if self.organiser.busy()
            || self.org_flow.reading.is_some()
            || self.org_flow.commit_pending()
        {
            return true;
        }
        if !self.org_starts() {
            return false;
        }
        if self.answer_waits_for_its_tie() {
            return true;
        }
        match self.agenda {
            AgendaState::Loaded(_) => self.org_next().is_some(),
            AgendaState::Loading(_) | AgendaState::Index(_) => self.org_queued_on_card(),
        }
    }

    // --- the session ----------------------------------------------------------------------

    /// Hands the session machine the hold as it stands now (before the events that can end it).
    pub(super) fn org_hold_now(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.tx.set_outlet(self.outlet_work());
        self.tx.set_conn(self.conn_work());
        let hold = self.org_holds();
        let outputs = self.tx.hold(hold, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// A capture runs while web mode is on: no organising request is sent, the memos stay queued
    /// (reduced capability). Uploads are not affected.
    pub(super) fn org_blocked(&self) -> bool {
        (self.rec.is_some() || self.is_recording_screen()) && self.web.is_on()
    }

    /// Holds the organiser's requests while [`Self::org_blocked`]. With none in flight the `org`
    /// thread and its kept connection go too, so the capture does not carry their memory; the next
    /// `Send` starts it again.
    fn org_sync_block(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let blocked = self.org_blocked();
        if blocked != self.organiser.is_paused() {
            let outputs = self.organiser.set_paused(blocked);
            self.apply_org(now, outputs, fx);
        }
        if blocked && self.org_flow.thread_up && self.organiser.in_flight() == 0 {
            self.org_flow.parked = true;
            self.org_flow.thread_up = false;
            self.org_flow.ending = true;
            fx.push(Effect::Org(OrgCmd::End));
        }
    }

    /// Runs at the end of every event: a commit that waited, the next memo, the hold, the hints.
    pub(super) fn org_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.answers_queue_up(now, fx);
        self.org_retry_commit(now, fx);
        self.org_release_offers(now, fx);
        self.org_sync_block(now, fx);
        self.org_pump(fx);
        self.org_hold_now(now, fx);
        self.org_send_hints(fx);
    }

    /// The session's outlet phase needs the `org` thread gone, so the outlet's TLS client is the
    /// only one. A thread that never ran is answered at once.
    pub(super) fn org_close(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.org_flow.thread_up {
            self.org_end(fx);
        } else {
            self.org_closed(now, fx);
        }
    }

    fn org_closed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let outputs = self.tx.org_closed(&self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// The session ended (or is ending): what is not being committed goes back to *queued*, the `org`
    /// thread stops.
    pub(super) fn org_session_ended(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.org_settle_all(fx);
        let outputs = self.organiser.abort();
        self.apply_org(now, outputs, fx);
        if let Some(memo) = self.org_flow.reading.take() {
            self.org_mark(memo, OrgState::Queued, fx);
        }
        if let Some(commit) = self.org_flow.commit_waiting.take() {
            self.org_mark(commit.memo, OrgState::Queued, fx);
        }
        if let Some(commit) = self.org_flow.answer_waiting.take() {
            self.org_mark(commit.answer, OrgState::Queued, fx);
        }
        let flow = &mut self.org_flow;
        flow.recorded.retain(|memo, _| {
            flow.committing
                .as_ref()
                .is_some_and(|(_, held, _)| held == memo)
        });
        flow.tx_up = false;
        flow.full_toasted = false;
        flow.offers_held = None;
        flow.hints.clear();
        self.org_end(fx);
    }

    /// Ends the `org` thread if it runs and no `End` is on its way yet.
    pub(super) fn org_end(&mut self, fx: &mut Vec<Effect>) {
        if std::mem::take(&mut self.org_flow.thread_up) {
            self.org_flow.ending = true;
            fx.push(Effect::Org(OrgCmd::End));
        }
    }

    /// The `org` thread exists and has not said `Ended`: a connection of its client may be open.
    pub(super) fn org_holds_connection(&self) -> bool {
        self.org_flow.thread_up || self.org_flow.ending
    }

    /// The card is gone: nothing can be read or committed any more.
    pub(super) fn org_card_lost(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let mut failed = Vec::new();
        failed.extend(self.org_flow.committing.take().map(|(_, memo, _)| memo));
        failed.extend(
            self.org_flow
                .commit_waiting
                .take()
                .map(|commit| commit.memo),
        );
        failed.extend(
            self.org_flow
                .answer_waiting
                .take()
                .map(|commit| commit.answer),
        );
        if !failed.is_empty() {
            self.org_failed(now, OrgFailureClass::Transient);
        }
        for memo in failed {
            let outputs = self.organiser.commit_failed(memo);
            self.apply_org(now, outputs, fx);
        }
        self.org_flow.reading = None;
        if self.tx.is_running() {
            self.org_settle_all(fx);
            let outputs = self.organiser.abort();
            self.apply_org(now, outputs, fx);
        }
    }

    // --- the queue ------------------------------------------------------------------------

    /// A transcript was stored: the memo joins the organise queue, and the
    /// session is held for it before the transcription side looks for more work.
    pub(super) fn org_transcript_stored(
        &mut self,
        now: Millis,
        id: RecordingId,
        fx: &mut Vec<Effect>,
    ) -> Option<QueuedLine> {
        if !self.org_enqueues() {
            return None;
        }
        let kind = self.answer_kind(id);
        let owed = self.org.enqueue(id, kind).map(|_| {
            self.org_patch(id, StateFile::Queued, true);
            QueuedLine {
                at: self.tx_clock(now).utc,
            }
        });
        self.org_hold_now(now, fx);
        owed
    }

    /// `ORGANISE`, `TRANSCRIBE` and a key are on: a transcript joins the organise queue, and the boot repair applies.
    pub(super) fn org_enqueues(&self) -> bool {
        self.organise && self.tx_cfg.transcribe && self.tx_cfg.key_set
    }

    /// The `.OGS` *queued* line of a stored transcript goes to the store in the command of the memo's
    /// done line, written before it; where the session has no done line to write (it
    /// is draining), as a command of its own.
    pub(super) fn org_queued_with_done(
        &mut self,
        id: RecordingId,
        owed: Option<QueuedLine>,
        outputs: &mut [SyncOutput],
        fx: &mut Vec<Effect>,
    ) {
        let Some(QueuedLine { at }) = owed else {
            return;
        };
        let found = outputs.iter().enumerate().find_map(|(i, out)| match out {
            SyncOutput::Store(TxStore::Mark(memo, line))
                if *memo == id && line.state() == StoredState::Done =>
            {
                Some((i, line.clone()))
            }
            _ => None,
        });
        if let Some((i, line)) = found {
            outputs[i] = SyncOutput::Store(TxStore::MarkDoneQueued(id, line, at));
            return;
        }
        fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg {
            id,
            state: Stored::Queued,
            at,
        })));
    }

    /// The `.OGS` *queued* line of a memo, written again: it is still queued, and the card must say
    /// so (a refused commit; the boot repair).
    pub(super) fn org_write_queued(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        let stored = Stored::queued(self.org.fails(id));
        self.org_patch(id, StateFile::from(stored), true);
        fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg {
            id,
            state: stored,
            at: self.tx_clock(self.last_now).utc,
        })));
    }

    /// The boot repair queued these memos: their `.OGS` lines are written, and a wake that may start a
    /// session does (the wake trigger fired before the agenda was here, and saw no work).
    pub(super) fn org_repaired(&mut self, repaired: &[RecordingId], fx: &mut Vec<Effect>) {
        for &id in repaired {
            self.org_write_queued(id, fx);
        }
        if !repaired.is_empty() && self.tx_wake_ok {
            self.tx_trigger(self.last_now, TriggerKind::Wake, fx);
        }
    }

    /// `orgsince` for the repair: what the card said, or, on a card without one that
    /// holds recordings, made now from the oldest committed memo's time (none: the clock) and sent to
    /// be stored. `None` until the list load answered, while the clock is not set, and on a card with
    /// nothing on it (looking creates nothing; [`App::org_since_ensure`] makes it at the first memo).
    pub(super) fn org_since_known(&mut self, fx: &mut Vec<Effect>) -> Option<UnixSecs> {
        let OrgSince::Read(read) = self.agenda_books.org_since else {
            return None;
        };
        if read.is_some() || self.agenda_books.entries.is_empty() {
            return read;
        }
        let now = self.tx_clock(self.last_now).utc?;
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return None;
        };
        let first = agenda.memos().map(|memo| memo.at).min().unwrap_or(now);
        self.org_since_set(first, fx);
        Some(first)
    }

    /// A card without `orgsince` gets one when its first memo is kept, before the memo's state line is
    /// written: a cut after that line has a time to compare with.
    pub(super) fn org_since_ensure(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.agenda_books.org_since != OrgSince::Read(None) || !self.org_enqueues() {
            return;
        }
        if let Some(at) = self.tx_clock(now).utc {
            self.org_since_set(at, fx);
        }
    }

    fn org_since_set(&mut self, at: UnixSecs, fx: &mut Vec<Effect>) {
        self.agenda_books.org_since = OrgSince::Read(Some(at));
        fx.push(Effect::Store(StoreCmd::Stats(StatsStore::OrgSince(at))));
    }

    /// `ORGANISE` was switched: on, memos waiting from before may start a session, and
    /// the boot repair counts from now (a memo transcribed while it was off stays as
    /// it is).
    pub(super) fn org_setting(
        &mut self,
        now: Millis,
        on: bool,
        was_on: bool,
        fx: &mut Vec<Effect>,
    ) {
        if on {
            if !was_on {
                if let Some(at) = self.tx_clock(now).utc {
                    self.org_since_set(at, fx);
                }
            }
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
    }

    /// A memo is deleted: its job goes, its answer is discarded (the dialogs and the items
    /// are handled elsewhere).
    pub(super) fn org_deleted(&mut self, now: Millis, id: RecordingId, fx: &mut Vec<Effect>) {
        let outputs = self.organiser.cancel(id);
        self.apply_org(now, outputs, fx);
        self.org.remove(id);
        self.org_patch_remove(id);
        let flow = &mut self.org_flow;
        flow.recorded.remove(&id);
        if flow
            .offers_held
            .as_ref()
            .is_some_and(|(memo, _)| *memo == id)
        {
            flow.offers_held = None;
        }
        if flow.reading == Some(id) {
            flow.reading = None;
        }
        if flow
            .commit_waiting
            .as_ref()
            .is_some_and(|commit| commit.memo == id)
        {
            flow.commit_waiting = None;
        }
        if flow
            .answer_waiting
            .as_ref()
            .is_some_and(|commit| commit.answer == id)
        {
            flow.answer_waiting = None;
        }
    }

    pub(super) fn org_patch(&mut self, id: RecordingId, file: StateFile, has_transcript: bool) {
        let entries = &mut self.agenda_books.entries;
        match entries.iter_mut().find(|e| e.id == id) {
            Some(entry) => {
                entry.file = file;
                entry.has_transcript |= has_transcript;
            }
            None => entries.push(Entry {
                id,
                file,
                has_transcript,
            }),
        }
    }

    fn org_patch_remove(&mut self, id: RecordingId) {
        self.agenda_books.entries.retain(|e| e.id != id);
    }

    /// The failed sessions in a row the card's line for the memo holds (as patched).
    fn org_card_fails(&self, id: RecordingId) -> u8 {
        let entries = &self.agenda_books.entries;
        entries.iter().find(|e| e.id == id).map_or(0, Entry::fails)
    }

    /// Applies a state of the organiser to the queue and the card: *queued* and *failed* are written
    /// (not the *queued* that follows *working* with the same count: the card still holds it),
    /// *organised* removes the line.
    fn org_mark(&mut self, id: RecordingId, to: OrgState, fx: &mut Vec<Effect>) {
        let from = self.org.state(id);
        // an abort puts its open jobs back to queued: a memo settled as set aside stays so
        if matches!(from, OrgState::SetAside(_)) && to == OrgState::Queued {
            return;
        }
        let Ok(stored) = self.org.mark(id, to) else {
            return;
        };
        let at = self.tx_clock(self.last_now).utc;
        // working to queued is the line the card holds, unless the count of failed sessions changed
        let on_card = from == OrgState::Working
            && to == OrgState::Queued
            && self.org_card_fails(id) == self.org.fails(id);
        match (to, stored) {
            (OrgState::Organised, _) => {
                self.org_patch(id, StateFile::Absent, true);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::ClearOrg(id))));
            }
            (_, Some(stored)) if !on_card => {
                self.org_patch(id, StateFile::from(stored), true);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg {
                    id,
                    state: stored,
                    at,
                })));
            }
            _ => {}
        }
    }

    // --- starting a memo ------------------------------------------------------------------

    /// The next memo goes to the organiser when a request may be sent and a slot is free.
    fn org_pump(&mut self, fx: &mut Vec<Effect>) {
        if self.org_flow.reading.is_some()
            || !self.tx.is_online()
            || !self.org_starts()
            || !matches!(self.agenda, AgendaState::Loaded(_))
            || !self.organiser.has_room()
            || self.org_blocked()
        {
            return;
        }
        let Some(id) = self.org_next() else {
            return;
        };
        self.org_mark(id, OrgState::Working, fx);
        self.org_flow.reading = Some(id);
        fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::ReadMemo(id))));
    }

    /// The transcript and the recording time of the memo that was picked.
    pub(super) fn org_memo_read(
        &mut self,
        now: Millis,
        id: RecordingId,
        recorded_at: Option<UnixSecs>,
        transcript: Option<Payload>,
        audio: Option<Audio>,
        fx: &mut Vec<Effect>,
    ) {
        if self.org_flow.reading != Some(id) {
            return;
        }
        self.org_flow.reading = None;
        if let Some(text) = &transcript {
            self.outlet_note_length(id, text.as_str().len());
        }
        if !(self.tx.is_online() && self.org_starts()) || self.org_blocked() {
            self.org_mark(id, OrgState::Queued, fx);
            return;
        }
        if let OrgKind::Answer(question) = self.org.kind(id) {
            return self.org_start_answer(now, id, question, recorded_at, transcript, fx);
        }
        let Some((projects, tags)) = self.org_names() else {
            self.org_mark(id, OrgState::Queued, fx);
            return;
        };
        self.org_flow.recorded.insert(id, recorded_at);
        match audio {
            Some(audio) => self.org_flow.audio.insert(id, audio),
            None => self.org_flow.audio.remove(&id),
        };
        let text = transcript.map(Payload::into_string);
        let spelling = request::hints_of_kinds(
            self.vocab.words(),
            &projects.shown,
            &projects.hint_aliases(),
        )
        .0;
        let ctx = Context {
            recorded: recorded_at,
            zone: self.zone_name,
            rule: &self.tz,
            projects: &projects.context,
            tags: &tags.context,
            spelling: &spelling,
        };
        let outputs = self.organiser.start(id, text.as_deref(), &ctx);
        self.apply_org(now, outputs, fx);
    }

    /// The names the model is shown (most recently changed first, not archived) and the ones the check
    /// resolves against (every stored spelling).
    fn org_names(&self) -> Option<(Names, Names)> {
        let agenda = self.agenda()?;
        let mut projects: Vec<_> = agenda
            .projects()
            .filter(|p| p.id != ProjectId::INBOX)
            .collect();
        crate::sorted::by_cached_key(&mut projects, |p| {
            std::cmp::Reverse((p.changed, p.id.get()))
        });
        let mut tags: Vec<_> = agenda.tags().collect();
        crate::sorted::by_cached_key(&mut tags, |t| std::cmp::Reverse((t.changed, t.id.get())));
        Some((
            Names {
                shown: projects
                    .iter()
                    .filter(|p| !p.archived)
                    .map(|p| agenda.text(p.title).to_owned())
                    .collect(),
                context: projects
                    .iter()
                    .filter(|p| !p.archived)
                    .map(
                        |p| match agenda.parent_of(p.id).and_then(|id| agenda.project(id)) {
                            Some(parent) => format!(
                                "{} {} {}",
                                agenda.text(parent.title),
                                PARENT_SEP,
                                agenda.text(p.title)
                            ),
                            None => agenda.text(p.title).to_owned(),
                        },
                    )
                    .collect(),
                parents: projects
                    .iter()
                    .filter_map(|p| {
                        let parent = agenda.project(agenda.parent_of(p.id)?)?;
                        Some((
                            agenda.text(p.title).to_owned(),
                            agenda.text(parent.title).to_owned(),
                        ))
                    })
                    .collect(),
                stored: projects
                    .iter()
                    .map(|p| agenda.text(p.title).to_owned())
                    .collect(),
                aliases: projects
                    .iter()
                    .flat_map(|p| {
                        let owner = agenda.text(p.title);
                        agenda
                            .texts(p.aliases)
                            .map(move |alias| (alias.to_owned(), owner.to_owned()))
                    })
                    .collect(),
            },
            Names {
                shown: tags
                    .iter()
                    .map(|t| agenda.text(t.name).to_owned())
                    .collect(),
                context: tags
                    .iter()
                    .map(|t| agenda.text(t.name).to_owned())
                    .collect(),
                parents: Vec::new(),
                stored: tags
                    .iter()
                    .map(|t| agenda.text(t.name).to_owned())
                    .collect(),
                aliases: Vec::new(),
            },
        ))
    }

    // --- the org thread's events ----------------------------------------------------------

    pub(super) fn on_org_event(&mut self, now: Millis, event: OrgEvent, fx: &mut Vec<Effect>) {
        match event {
            OrgEvent::Answer {
                job,
                round,
                reply,
                usage,
            } => {
                self.usage_counted(now, usage, fx);
                self.organiser.counted(job, &usage);
                self.org_note_transient(now, &reply);
                let outputs = match *reply {
                    OrgReply::Round1(outcome) => self.org_round1(job, round, outcome),
                    OrgReply::FollowUp(outcome) => {
                        self.organiser.follow_up_answered(job, round, outcome)
                    }
                    OrgReply::Answer(outcome) => {
                        self.organiser.answer_answered(job, round, outcome)
                    }
                };
                self.apply_org(now, outputs, fx);
            }
            OrgEvent::Cancelled(_) => {}
            OrgEvent::Ended => {
                self.org_flow.ending = false;
                if std::mem::take(&mut self.org_flow.parked) {
                    self.radio_down_after_org(fx);
                    return;
                }
                self.org_flow.thread_up = false;
                self.radio_down_after_org(fx);
                self.org_closed(now, fx);
                if self.tx.is_running() && self.organiser.busy() {
                    // the thread died under a running session: each job counts the failure and
                    // starts again after its own wait
                    let outputs = self.organiser.lost();
                    self.apply_org(now, outputs, fx);
                    self.org_failed(now, OrgFailureClass::Transient);
                }
            }
        }
    }

    /// A transient failure is the page's last failure; the memo's wait is its own, set by
    /// the organiser's tries (`Retry-After`, else `P_TX_RETRY_WAIT`). An answer cut at the
    /// output limit is the memo's own: the page names it.
    fn org_note_transient(&mut self, now: Millis, reply: &OrgReply) {
        let class = match reply {
            OrgReply::Round1(OrgOutcome::Transient(failure))
            | OrgReply::FollowUp(OrgOutcome::Transient(failure))
            | OrgReply::Answer(OrgOutcome::Transient(failure)) => {
                OrgFailureClass::Retry(Class::of(failure))
            }
            OrgReply::Round1(OrgOutcome::Incomplete)
            | OrgReply::FollowUp(OrgOutcome::Incomplete)
            | OrgReply::Answer(OrgOutcome::Incomplete) => {
                OrgFailureClass::Memo(OrgReason::Transient(Class::Incomplete))
            }
            _ => return,
        };
        self.org_failed(now, class);
    }

    fn org_round1(
        &mut self,
        job: RecordingId,
        round: u8,
        outcome: OrgOutcome<crate::organise::schema::Round1>,
    ) -> Vec<OrgOutput> {
        let Some((projects, tags)) = self.org_names() else {
            return Vec::new();
        };
        let Some(agenda) = self.agenda() else {
            return Vec::new();
        };
        let recorded = self.org_flow.recorded.get(&job).copied().flatten();
        let slots = agenda.slots();
        let ctx = CheckCtx {
            recorded: recorded.and_then(|at| local_date_time(at, &self.tz)),
            projects: &projects.stored,
            project_aliases: &projects.aliases,
            project_parents: &projects.parents,
            tags: &tags.stored,
            project_slots: slots.projects,
            tag_slots: slots.tags,
            questions_waiting: question::waiting(agenda),
            defaults: self.ui.defaults(),
        };
        self.organiser.round1_answered(job, round, outcome, &ctx)
    }

    /// The end of the earliest wait of a failed memo that is still to come (the
    /// wait is per memo; one that has passed is a memo the pump starts at the end of this event).
    pub(super) fn org_next_deadline(&self) -> Option<Millis> {
        self.organiser
            .tries()
            .next_due()
            .filter(|due| *due > self.last_now)
    }

    /// Every memo whose session failed in a way that counts is settled (the session ends, the card
    /// is lost): its count is written, or it is set aside.
    fn org_settle_all(&mut self, fx: &mut Vec<Effect>) {
        for id in self.organiser.tries().unsettled() {
            self.org_settle_memo(id, fx);
        }
    }

    /// The memo is done for the session with a failure that counts: one more failed session in its
    /// line, or *set aside* at `P_SET_ASIDE`. Written once.
    fn org_settle_memo(&mut self, id: RecordingId, fx: &mut Vec<Effect>) {
        let Some(settled) = self.organiser.settle_tries(id, self.org.fails(id)) else {
            return;
        };
        if settled.aside() {
            self.org_mark(
                id,
                OrgState::SetAside(OrgReason::Transient(settled.class)),
                fx,
            );
        } else {
            self.org.set_fails(id, settled.fails);
            self.org_write_queued(id, fx);
        }
    }

    // --- applying what the organiser says -------------------------------------------------

    fn apply_org(&mut self, now: Millis, outputs: Vec<OrgOutput>, fx: &mut Vec<Effect>) {
        for output in outputs {
            match output {
                OrgOutput::Send(cmd) => {
                    #[cfg(feature = "fieldlog")]
                    if let OrgCmd::Send { job, .. } = &cmd {
                        self.field_notes.push(crate::fieldlog::Note::Fails {
                            step: crate::fieldlog::Step::Org,
                            memo: job.number(),
                            fs: self.org.fails(*job),
                        });
                    }
                    self.org_flow.thread_up |= matches!(cmd, OrgCmd::Send { .. });
                    fx.push(Effect::Org(cmd));
                }
                OrgOutput::NeedOffers { memo, sets } => {
                    self.org_flow.offers_held = Some((memo, sets));
                    self.org_release_offers(now, fx);
                }
                OrgOutput::Commit(commit) => self.org_commit(now, commit, fx),
                OrgOutput::AnswerCommit(commit) => self.org_answer_commit(now, commit, fx),
                OrgOutput::Mark(id, state) => {
                    if let OrgState::Failed(reason) = state {
                        self.org_failed(now, OrgFailureClass::Memo(reason));
                    }
                    self.org_mark(id, state, fx);
                    if state == OrgState::Queued && self.organiser.tries().used_up(id) {
                        self.org_settle_memo(id, fx);
                    }
                    if !matches!(state, OrgState::Working) {
                        self.org_forget(id);
                    }
                }
                OrgOutput::Problem(problem) => self.org_problem(now, problem, fx),
                OrgOutput::Ended => {}
            }
        }
    }

    /// The follow-up's candidates are built, and the follow-up goes out, once no older recording of the
    /// session waits for its transcript or its organising: the candidates then hold everything the
    /// older memos created. The first round never waits.
    fn org_release_offers(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Some((memo, _)) = &self.org_flow.offers_held else {
            return;
        };
        if self.org_older_waits(*memo) {
            return;
        }
        let Some((memo, sets)) = self.org_flow.offers_held.take() else {
            return;
        };
        let offers = self.org_offers(memo, &sets);
        let outputs = self.organiser.offers(memo, offers);
        self.apply_org(now, outputs, fx);
    }

    /// An older recording is still to be transcribed or organised in this session: it is being sent or
    /// organised (a memo being read is already *working*), or *queued* with tries left. A final one (done, failed, no speech, organised, deleted)
    /// or one whose tries are used up or that waits for its own retry does not count, so the
    /// wait ends with the session at the latest.
    fn org_older_waits(&self, memo: RecordingId) -> bool {
        let tries = self.organiser.tries();
        self.tx
            .queue()
            .states()
            .take_while(|(id, _)| *id < memo)
            .any(|(id, _)| self.tx.transcript_pending(id))
            || self
                .org
                .states()
                .take_while(|(id, _)| *id < memo)
                .any(|(id, state)| match state {
                    OrgState::Working => true,
                    OrgState::Queued => !tries.used_up(id) && !tries.deferred(id),
                    _ => false,
                })
    }

    /// What a finished job leaves behind in the flow.
    fn org_forget(&mut self, id: RecordingId) {
        if self
            .org_flow
            .offers_held
            .as_ref()
            .is_some_and(|(memo, _)| *memo == id)
        {
            self.org_flow.offers_held = None;
        }
        let committing = self
            .org_flow
            .committing
            .as_ref()
            .is_some_and(|(_, memo, _)| *memo == id);
        if !committing {
            self.org_flow.recorded.remove(&id);
            self.org_flow.audio.remove(&id);
        }
    }

    fn org_problem(&mut self, now: Millis, problem: Problem, fx: &mut Vec<Effect>) {
        self.org_failed(now, OrgFailureClass::Service(problem));
        let outputs = self.tx.org_problem(problem, &self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
    }

    /// The candidates behind the numbers of a follow-up, from the agenda as it is now (everything older has committed).
    fn org_offers(&self, memo: RecordingId, sets: &[CandidateSet]) -> Offers {
        let Some(agenda) = self.agenda() else {
            return Offers::default();
        };
        let recorded = self
            .org_flow
            .recorded
            .get(&memo)
            .copied()
            .flatten()
            .and_then(|at| {
                local_date_time(at, &self.tz).map(|local| Recorded {
                    day: local.date,
                    at,
                })
            });
        let list = |kind| offers_of(agenda, candidates(kind, agenda, recorded));
        let mut offers = Offers::default();
        for set in sets {
            match set {
                CandidateSet::OpenTasks => offers.open_tasks = list(ModelKind::Done),
                CandidateSet::DoneTasks => offers.done_tasks = list(ModelKind::Reopen),
                CandidateSet::Events => offers.events = list(ModelKind::RescheduleEvent),
                CandidateSet::Items => offers.items = list(ModelKind::Delete),
            }
        }
        offers
    }

    // --- the commit -----------------------------------------------------------------------

    fn org_commit(&mut self, now: Millis, commit: Box<Commit>, fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now).utc;
        let memo = commit.memo;
        let sent = match self.org_op(&commit, at) {
            Some(op) => self.agenda_commit(at.unwrap_or(UnixSecs::new(0)), Src::Voice, op, fx),
            None => Err(CommitError::NotLoaded),
        };
        match sent {
            Ok(seq) => self.org_flow.committing = Some((seq, memo, None)),
            Err(CommitError::Busy) => self.org_flow.commit_waiting = Some(commit),
            Err(refused) if refused.is_full() => self.org_commit_full(now, memo, fx),
            Err(CommitError::NotLoaded | CommitError::Refused(_)) => {
                self.org_commit_failed(now, memo, fx)
            }
        }
    }

    fn org_op(&self, commit: &Commit, now: Option<UnixSecs>) -> Option<crate::agenda::journal::Op> {
        let agenda = self.agenda()?;
        let env = BuildEnv {
            now,
            zone: self.zone_name,
            rule: &self.tz,
            model: P_ORG_MODEL,
            audio: self.org_flow.audio.get(&commit.memo).copied(),
        };
        Some(commit::build(agenda, commit, &env))
    }

    fn org_commit_failed(&mut self, now: Millis, memo: RecordingId, fx: &mut Vec<Effect>) {
        #[cfg(feature = "fieldlog")]
        self.field_notes.push(crate::fieldlog::Note::CommitFailed {
            memo: memo.number(),
        });
        self.org_failed(now, OrgFailureClass::Transient);
        let outputs = self.organiser.commit_failed(memo);
        self.apply_org(now, outputs, fx);
        // the line is on the card, but the card is what a reboot reads
        if self.org.state(memo) == OrgState::Queued {
            self.org_write_queued(memo, fx);
        }
    }

    /// The agenda is full: the memo is *failed* with that reason, not tried
    /// again, and the user is told once per session. Nothing was created or lost.
    fn org_commit_full(&mut self, now: Millis, memo: RecordingId, fx: &mut Vec<Effect>) {
        let outputs = self.organiser.commit_full(memo);
        self.apply_org(now, outputs, fx);
        if !self.org_flow.full_toasted && !self.is_recording_screen() {
            self.org_flow.full_toasted = true;
            self.show_toast(now, ToastKind::AgendaFull, fx);
        }
    }

    /// A commit that waited for the record in flight is built again and sent.
    fn org_retry_commit(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.org_flow.committing.is_some() || !self.agenda_books.appends.is_empty() {
            return;
        }
        if let Some(commit) = self.org_flow.commit_waiting.take() {
            self.org_commit(now, commit, fx);
        }
        if let Some(commit) = self.org_flow.answer_waiting.take() {
            self.org_answer_commit(now, commit, fx);
        }
    }

    /// The record is on the card and applied: the memo's result file is written and the memo is
    /// *organised* (the index followed from the apply).
    pub(super) fn org_appended(&mut self, now: Millis, seq: u64, fx: &mut Vec<Effect>) {
        if self.org_flow.committing.as_ref().map(|(held, _, _)| *held) != Some(seq) {
            return;
        }
        let Some((_, memo, answer)) = self.org_flow.committing.take() else {
            return;
        };
        if self.agenda_seq() < seq {
            return self.org_commit_failed(now, memo, fx);
        }
        // A voice delete may have taken the subject of a question.
        self.edit_sweep();
        if let Some(done) = answer {
            return self.org_answer_done(now, memo, done, fx);
        }
        self.agenda_write_result(memo, fx);
        let outputs = self.organiser.committed(memo);
        self.apply_org(now, outputs, fx);
    }

    /// The card refused the record.
    pub(super) fn org_append_failed(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if let Some((_, memo, _)) = self.org_flow.committing.take() {
            self.org_commit_failed(now, memo, fx);
        }
    }

    // --- an answer to a question ---------------------------------------

    /// The answer recording's transcript and time are here: the organiser takes one round with the
    /// question as context. A question that is gone ends the entry (its recording went with it).
    fn org_start_answer(
        &mut self,
        now: Millis,
        id: RecordingId,
        question: QuestionId,
        recorded_at: Option<UnixSecs>,
        transcript: Option<Payload>,
        fx: &mut Vec<Effect>,
    ) {
        self.org_flow.recorded.insert(id, recorded_at);
        let text = transcript.map(Payload::into_string);
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return self.org_mark(id, OrgState::Queued, fx);
        };
        let Some(held) = agenda.question(question).copied() else {
            self.org.remove(id);
            self.org_patch_remove(id);
            self.org_forget(id);
            return;
        };
        let asked = AnswerAsked::of(agenda, &held, recorded_at, &self.tz);
        let ctx = Context {
            recorded: recorded_at,
            zone: self.zone_name,
            rule: &self.tz,
            projects: &[],
            tags: &[],
            spelling: &[],
        };
        let to = AnswerTo {
            question,
            text: &asked.text,
            pending: asked.pending(),
            offers: asked
                .offers
                .as_ref()
                .map(|(set, list)| (*set, list.as_slice())),
        };
        let outputs = self.organiser.start_answer(id, &to, text.as_deref(), &ctx);
        self.apply_org(now, outputs, fx);
    }

    /// The settled answer becomes one record: the change, the series, the reminder, a drop or the
    /// follow-up question. One record is in flight at a time.
    fn org_answer_commit(&mut self, now: Millis, commit: Box<AnswerCommit>, fx: &mut Vec<Effect>) {
        let env = Env {
            now: self.tx_clock(now).utc,
            zone: self.zone_name,
        };
        let planned = match self.agenda() {
            Some(agenda) => plan_answer(agenda, &commit, &env),
            None => return self.org_commit_failed(now, commit.answer, fx),
        };
        let planned = match planned {
            Ok(planned) => planned,
            Err(Rejected::Gone) => return self.org_answer_gone(now, commit.answer, fx),
            Err(_) => return self.org_commit_failed(now, commit.answer, fx),
        };
        let done = AnswerDone {
            memos: planned.memos,
            answers: planned.answers,
        };
        match self.agenda_commit(planned.at, Src::Voice, planned.op, fx) {
            Ok(seq) => {
                self.org_flow.committing = Some((seq, commit.answer, Some(done)));
            }
            Err(CommitError::Busy) => self.org_flow.answer_waiting = Some(commit),
            Err(refused) if refused.is_full() => self.org_commit_full(now, commit.answer, fx),
            Err(CommitError::NotLoaded | CommitError::Refused(_)) => {
                self.org_commit_failed(now, commit.answer, fx);
            }
        }
    }

    /// The question ended before its answer was settled (it was dropped, answered another way, or
    /// its answer replaced): nothing is left to apply.
    fn org_answer_gone(&mut self, now: Millis, answer: RecordingId, fx: &mut Vec<Effect>) {
        let outputs = self.organiser.committed(answer);
        self.apply_org(now, outputs, fx);
        self.org.remove(answer);
        self.org_patch_remove(answer);
        self.org_forget(answer);
    }

    /// The record is on the card: the memos' open copies are written, the entry ends with its
    /// question, and the recordings the question ended go (the answer itself included).
    fn org_answer_done(
        &mut self,
        now: Millis,
        answer: RecordingId,
        done: AnswerDone,
        fx: &mut Vec<Effect>,
    ) {
        for memo in &done.memos {
            self.agenda_write_result(*memo, fx);
        }
        let outputs = self.organiser.committed(answer);
        self.apply_org(now, outputs, fx);
        self.org.remove(answer);
        self.org_patch_remove(answer);
        self.org_forget(answer);
        for recording in done.answers {
            self.delete_recording(recording, super::page::Deleter::Quiet, fx);
        }
        self.hide_answers(now, fx);
    }

    // --- hints ----------------------------------------------------------------------------

    /// The `tx` thread was begun: the hints are looked at.
    pub(super) fn org_tx_begun(&mut self, fx: &mut Vec<Effect>) {
        self.org_flow.tx_up = true;
        self.org_flow.hints.clear();
        self.org_flow.hints_dirty = true;
        self.org_send_hints(fx);
    }

    /// The agenda changed under a running `tx` thread: its names are looked at again.
    pub(super) fn org_hints_dirty(&mut self) {
        self.org_flow.hints_dirty = true;
    }

    /// The spelling hints for the uploads: the product's names, the vocabulary, the
    /// projects (most recently changed first, not archived); sent when they differ from what the
    /// thread has.
    fn org_send_hints(&mut self, fx: &mut Vec<Effect>) {
        if !std::mem::take(&mut self.org_flow.hints_dirty) || !self.org_flow.tx_up {
            return;
        }
        let (names, kinds) = self.org_hints();
        if names != self.org_flow.hints {
            self.org_flow.hints.clone_from(&names);
            fx.push(Effect::Tx(TxCmd::Hints(Hints(names, kinds))));
        }
    }

    /// The hints as they are now: without the projects while the agenda is not loaded.
    fn org_hints(&self) -> (Vec<String>, HintKinds) {
        let projects = self
            .org_names()
            .map(|(projects, _)| projects)
            .unwrap_or_default();
        request::hints_of_kinds(
            self.vocab.words(),
            &projects.shown,
            &projects.hint_aliases(),
        )
    }
}

/// Project or tag names in two spellings: what the model is shown and what the check resolves against.
#[derive(Default)]
struct Names {
    shown: Vec<String>,
    /// What the `Projects:` and `Tags:` lines say: `shown`, with `Work › Alpha` for a sub-project; the spelling hints and the check use the plain names.
    context: Vec<String>,
    /// Each sub-project's stored name and its parent's.
    parents: Vec<(String, String)>,
    stored: Vec<String>,
    /// A project's aliases as (alias, its stored name), in the projects' order; none for tags.
    aliases: Vec<(String, String)>,
}

impl Names {
    /// The aliases of the projects the hints name (the first `P_TX_HINTS_MAX` shown), so an archived
    /// project's aliases are resolved but never sent.
    fn hint_aliases(&self) -> Vec<&str> {
        let named = &self.shown[..self.shown.len().min(P_TX_HINTS_MAX)];
        self.aliases
            .iter()
            .filter(|(_, owner)| named.contains(owner))
            .map(|(alias, _)| alias.as_str())
            .collect()
    }
}

fn offers_of(agenda: &Agenda, list: Vec<crate::agenda::change::Candidate>) -> Vec<Offer> {
    list.into_iter()
        .map(|c| Offer {
            item: c.item,
            shown: Candidate {
                title: agenda.text(c.title).to_owned(),
                project: c
                    .project
                    .and_then(|id| agenda.project(id))
                    .map(|p| agenda.text(p.title).to_owned()),
                date: c.date,
                clock: c.clock,
                event: matches!(c.item, ItemRef::Event(_)),
            },
        })
        .collect()
}

/// What the model is told about a question (owned, so the organiser can borrow it): the question's
/// text, what it waits for and the candidates a change is numbered in.
struct AnswerAsked {
    text: String,
    change: Option<ChangeDraft>,
    line: String,
    offers: Option<(CandidateSet, Vec<Offer>)>,
}

impl AnswerAsked {
    fn of(
        agenda: &Agenda,
        question: &crate::agenda::model::Question,
        recorded_at: Option<UnixSecs>,
        rule: &crate::tz::TzRule,
    ) -> AnswerAsked {
        let text = agenda.text(question.text).to_owned();
        match question.pending {
            ModelPending::Change {
                kind,
                phrase,
                new_date,
                new_clock,
                origin,
            } => {
                let draft = ChangeDraft {
                    kind: schema_kind(kind),
                    phrase: agenda.text(phrase).to_owned(),
                    all: false,
                    new_date: new_date.map(|d| d.to_string()),
                    new_time: new_clock.map(|c| c.to_string()),
                    day_part: None,
                    weekend: false,
                    date_origin: schema_origin(origin),
                };
                let set = CandidateSet::of(draft.kind);
                let own: Vec<_> = agenda
                    .items(question.candidates)
                    .iter()
                    .filter_map(|item| candidate_of(agenda, *item))
                    .collect();
                let list = if own.is_empty() {
                    let recorded = recorded_at.and_then(|at| {
                        local_date_time(at, rule).map(|local| Recorded {
                            day: local.date,
                            at,
                        })
                    });
                    candidates(kind, agenda, recorded)
                } else {
                    own
                };
                let list = offers_of(agenda, list);
                AnswerAsked {
                    text,
                    change: Some(draft),
                    line: String::new(),
                    offers: Some((set, list)),
                }
            }
            ModelPending::Series { task, .. } => AnswerAsked {
                text,
                change: None,
                line: format!(
                    "the end date of the repeating task \"{}\"",
                    agenda.text(task.title)
                ),
                offers: None,
            },
            ModelPending::Day { word, began, other } => {
                let word = match word {
                    DayWord::Tomorrow => "tomorrow",
                    DayWord::DayAfter => "the day after tomorrow",
                };
                AnswerAsked {
                    text,
                    change: None,
                    line: format!("the day meant by \"{word}\": {began} or {other}"),
                    offers: None,
                }
            }
            ModelPending::Reminder { item, phrase } => {
                let what = match item {
                    ItemRef::Task(id) => agenda.task(id).map(|t| agenda.text(t.body.title)),
                    ItemRef::Event(id) => agenda.event(id).map(|e| agenda.text(e.title)),
                };
                AnswerAsked {
                    text,
                    change: None,
                    line: format!(
                        "the time of a reminder for \"{}\" ({})",
                        what.unwrap_or_default(),
                        agenda.text(phrase)
                    ),
                    offers: None,
                }
            }
        }
    }

    fn pending(&self) -> Pending<'_> {
        match &self.change {
            Some(draft) => Pending::Change(draft),
            None => Pending::Text(&self.line),
        }
    }
}

fn schema_kind(kind: ModelKind) -> ChangeKind {
    match kind {
        ModelKind::Done => ChangeKind::Done,
        ModelKind::Reopen => ChangeKind::Reopen,
        ModelKind::RescheduleTask => ChangeKind::RescheduleTask,
        ModelKind::RescheduleEvent => ChangeKind::RescheduleEvent,
        ModelKind::Delete => ChangeKind::Delete,
    }
}

fn schema_origin(origin: Origin) -> DateOrigin {
    match origin {
        Origin::Explicit => DateOrigin::Explicit,
        Origin::Relative => DateOrigin::Relative,
        Origin::Unknown => DateOrigin::Unknown,
    }
}
