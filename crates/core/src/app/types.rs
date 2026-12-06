// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The vocabulary of the application state machine:
//! what goes in ([`Event`]), what comes out ([`Effect`]), the screens, and the commands and
//! answers of the `store`, `audio` and `net` workers and of the page.

use std::fmt;
use std::sync::{Arc, Mutex};

use crate::agenda::index::Index;
use crate::agenda::journal::Record;
use crate::agenda::model::Agenda;
use crate::boot::ResetScope;
use crate::cardcrypt::{CardEvent, CardJob, CardReply, Unreadable};
use crate::connect::caldav::{Probe, Probed};
use crate::connect::phase::ConnReply;
use crate::connect::{ConnEvent, ConnStore};
use crate::gesture::{Button, Level};
use crate::list::Select;
use crate::lock::policy::{Check, Checked, LockRecord, Writes};
use crate::lock::setup::LockSetup;
use crate::organise::answer::OrgOutcome;
use crate::organise::queue::{Entry as OrgEntry, Stored, Unmentioned};
use crate::organise::rounds::OrgCmd;
use crate::organise::schema::{AnswerRound, FollowUp, Round1};
use crate::outlet::line::Entry as OutletEntry;
use crate::outlet::phase::{Ask, AudioRequest, Reply, Request, Settle};
use crate::outlet::state::{CmdMark, Note};
use crate::outlet::undo::{Head as UndoHead, Line as UndoLine};
use crate::paging::{TranscriptError, TranscriptText};
use crate::params::ToneKind;
use crate::ports::{RtcError, SettingsError};
use crate::recording::{CaptureEnd, Meta, RecordingId};
use crate::settings::{Networks, SettingsChange, UiSettings};
use crate::stats::{LastStatus, Stats, SyncKind};
use crate::time::{ClockState, UnixSecs};
use crate::transcribe::answer::{KeyOutcome, Outcome};
use crate::transcribe::preview::Excerpt;
use crate::transcribe::queue::Entry;
use crate::transcribe::session::{TxCmd, TxStore};
use crate::tz::TzRule;
use crate::update::flow::store::Write;
use crate::update::job::{InstallJob, LookJob, ScanJob, UpdateEvent};
use crate::usage::{Audio, Month, Usage};
use crate::volume::VolumeLevel;
use crate::web::{NetCmd, NetEvent, Ticket, WebEvent, WebReply};

pub use crate::sleep::SleepReason;

/// How this boot began: what the wake gate or the reset reason decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// A deep-sleep wake by a short chord (both buttons down): Home after the scan.
    Chord,
    /// A deep-sleep wake with A held to `P_HOLD`: the capture starts at once, with the recording
    /// screen as the first frame.
    Record,
    /// Somebody powered the device on: only then does a device that is not set up start setup
    /// mode.
    PowerOn,
    /// A deep-sleep wake by the clock's alarm for the next reminder. Nothing is
    /// drawn until the agenda says whether a reminder is due: when none is (the early match of a
    /// reminder beyond `K_ALARM_REACH`), the alarm is set again and the device sleeps at once.
    Alarm,
    /// A deep-sleep wake by a short chord while the hello screen is on the panel: the first start of a new owner, so the tutorial first and setup mode after
    /// it, as a power-on does.
    Hello,
    /// Any other start: a reset, a panic, a watchdog, the debug timer.
    Reset,
}

/// What the boot knows when the application starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootInfo {
    /// Whether the clock chip held a plausible time.
    pub clock: ClockState,
    /// The cool-down gate lets a time sync run. Only looked at while the
    /// clock is not set, and only with a saved network.
    pub sync_allowed: bool,
    /// The saved home networks; empty means the device is not set up.
    pub networks: Networks,
    pub wake: Wake,
    pub tz: TzRule,
    pub volume: VolumeLevel,
    /// The gesture timings, the sleep time and the theme as stored.
    pub ui_settings: UiSettings,
    /// The buttons that were still down when the application started (the wake press, both after
    /// a chord wake): their release does nothing. Read from the pins at that
    /// moment, not from the wake gate: a button let go since is not listed.
    pub wake_press: Vec<Button>,
    /// `false` if the module lacks the flash or PSRAM this firmware needs.
    pub supported: bool,
}

/// Commands to the `store` thread (card and library).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreCmd {
    /// Mount the card if needed, scan, repair the newest files at mount; answered with
    /// `ListLoaded` or `NoCard`.
    LoadList {
        select: Select,
    },
    /// Metadata of these recordings.
    Fetch(Vec<RecordingId>),
    /// Check the free space, take the next number and create the file; the executor keeps the
    /// file for the audio side (answered with `CaptureReady` or `CaptureRefused`).
    BeginCapture,
    OpenPlayback(RecordingId),
    Delete(RecordingId),
    /// The card poll while it is present; a failing probe is answered with `CardLost`.
    Probe,
    /// The card poll while it is missing; answered with `CardAppeared` or not at all.
    Mount,
    Unmount,
    /// A transcription write: a state line or a transcript. The answer to a
    /// transcript is `TranscriptWritten` or `TxWriteFailed`; a state line has none.
    Tx(TxStore),
    /// The master copy of the agenda on the card.
    Agenda(AgendaStore),
    /// Read the whole transcript of a memo, at most `K_TRANSCRIPT_VIEW_MAX`, for the transcript view; answered with `StoreEvent::Transcript`.
    Transcript(RecordingId),
    /// The outlet's outbox on the card.
    Outlet(OutletStore),
    /// `NOTA/STATS.JSN`: usage counted and the times of the last syncs.
    Stats(StatsStore),
    /// `NOTA/CONN/`: a connection's state and the listing of an unfinished read.
    Conn(ConnStore),
    /// Turning card encryption on or off: the store thread draws the secret and runs the format job,
    /// announcing its steps; answered with `StoreEvent::Card`.
    Card(CardJob),
    /// Event lines of the field log, handed on in mid-session:
    /// appended to the newest `FLD_nnnn.LOG`. Made by the executor, never by the application;
    /// no answer.
    #[cfg(feature = "fieldlog")]
    FieldAppend(crate::fieldlog::FieldBlock),
}

/// `STATS.JSN`'s `orgsince` and the transcripts that no state, commit or result mentions, with the
/// time of their `.TXS` line: the boot repair's input. `since` is `None` on a card
/// that has none (an older card, or a file that does not read); `unmentioned` is a few entries,
/// not one per recording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrgCard {
    pub since: Option<UnixSecs>,
    pub unmentioned: Vec<Unmentioned>,
}

/// What the `store` thread does with `STATS.JSN`. One small
/// temp-and-rename write each, in a session whose card is mounted; no answer (a write that fails
/// is logged and the count is lost, never retried). The file is created by the first of these.
/// `Read` is the one that is answered: the app never reads the card itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsStore {
    /// A request's cost, added to its month.
    Add(Counted),
    /// The time of a clock sync or of the first answer of a session from the service.
    Stamp(SyncKind, UnixSecs),
    /// The moment `ORGANISE` went on, or the first boot's guess on a card without one: `STATS.JSN`'s `orgsince`.
    OrgSince(UnixSecs),
    /// The status view's last transcription and failures: a part it lacks keeps
    /// the file's.
    Last(LastStatus),
    /// The file as it is now, for the `COSTS ›` card: answered with
    /// `StoreEvent::Stats`, an empty `Stats` where the card has no file, cannot be read or is
    /// missing. Writes nothing.
    Read,
}

/// What the `store` thread does with the outbox. The outbox is
/// created by the first of these, so an outlet that is off writes nothing. `Debug` prints sizes,
/// not the events (the trace logs every command).
#[derive(Clone, PartialEq, Eq)]
pub enum OutletStore {
    /// Add the lines in one sync and move the marks with them: `jseq`, the journal records
    /// derived so far (raised), and `rec`, the highest recording derived (set). Answered with
    /// `OutletEvent::Written` or `OutletEvent::Failed`.
    Append {
        lines: Vec<OutletEntry>,
        jseq: Option<u64>,
        rec: Option<u32>,
    },
    /// The recording is gone: its undelivered lines and audio are never sent, and
    /// `rec` follows the highest recording that is left. Sent after the store deleted the file.
    Withdraw(RecordingId),
    /// `OUTLET` was turned on: the past is not sent. The marks become the journal's
    /// `seq` given and the library's highest recording. Answered like `Append`.
    Start { jseq: u64 },
    /// Build the next request of the session's outlet phase from the outbox. `device` is the name the envelope carries, `sent` the moment of the request.
    /// Answered with `OutletEvent::Built` (`None`: nothing is left) or `BuildFailed`.
    Build {
        ask: Ask,
        device: String,
        sent: UnixSecs,
    },
    /// The answer to the request the last `Build` made: a delivery's lines leave the outbox, the
    /// last result and a problem are kept. Answered with `OutletEvent::Settled`.
    Settle { settle: Settle, at: UnixSecs },
    /// The phase is over: a rewrite a card error left is done (`Outbox::tidy`). No answer.
    Tidy,
    /// The page's **Clear** and a changed URL or token: `outbox` empties the
    /// outbox (nothing waits, no gap is reported; the problem and the last results stay),
    /// `problem` forgets the outlet problem (the URL or the token changed). Nothing
    /// is written for an outbox the card does not have. Answered with `OutletEvent::Status`.
    Clear { outbox: bool, problem: bool },
    /// Asks for the outlet's status after a list load and at the end of a phase. Answered with
    /// `OutletEvent::Status`.
    Status,
    /// What a pull's commands leave in the outbox.
    Command(CommandStore),
    /// **Send audio** was turned off: every waiting audio entry goes.
    /// Answered with `OutletEvent::Settled`.
    DropAudio,
    /// **Send existing data**: what the card knows of these memos (at most a
    /// slice of 50), which the `app` does not keep for the rows outside its window. Answered with
    /// `OutletEvent::Known`, which lacks a memo the card no longer has.
    Known(Vec<RecordingId>),
    /// The undo file of command changes.
    Undo(UndoStore),
}

/// What the `store` thread does with `NOTA/OUT/UNDO.JSL`. The file is a
/// convenience: nothing here fails a command, and nothing is written for an outbox the card does
/// not have.
#[derive(Clone, PartialEq, Eq)]
pub enum UndoStore {
    /// Add the line of a command whose record is on the card. Best effort: a card error, or a
    /// line over `undo::LINE_MAX`, loses it. No answer.
    Add(Box<UndoLine>),
    /// The line `n`, for an undo that was asked for. Answered with `OutletEvent::UndoRead`
    /// (`None` when the card has no such line or cannot read it).
    Read(u32),
    /// The undo of line `n` is on the card: the line is marked undone. No answer.
    Mark(u32),
}

impl fmt::Debug for UndoStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UndoStore::Add(line) => write!(f, "UndoAdd(#{})", line.n),
            UndoStore::Read(n) => write!(f, "UndoRead(#{n})"),
            UndoStore::Mark(n) => write!(f, "UndoMark(#{n})"),
        }
    }
}

/// The outbox's part of the commands of a pull.
/// Nothing is written for an outbox the card does not have.
#[derive(Clone, PartialEq, Eq)]
pub enum CommandStore {
    /// Command `index` of `batch` has its journal record on the card: `STATE.cmd` moves up to
    /// it, so a power cut does not apply it again. No answer.
    Applied { batch: String, index: u32 },
    /// The commands the App took are settled: `lines` (the `command.result` record, a stale
    /// command's `snapshot`) join the outbox in one sync and, when `done`, `STATE.done_batch`
    /// becomes `batch` and `STATE.cmd` is forgotten, so the next request's `pull.after` names it. A batch with commands beyond `P_PULL_MAX` is not `done`.
    /// Answered with `OutletEvent::Settled` once written, not at all when the card refuses.
    Done {
        batch: String,
        lines: Vec<OutletEntry>,
        done: bool,
    },
}

impl fmt::Debug for CommandStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandStore::Applied { index, .. } => write!(f, "Applied(#{index})"),
            CommandStore::Done { lines, done, .. } => {
                write!(f, "Done({} lines, done {done})", lines.len())
            }
        }
    }
}

impl fmt::Debug for OutletStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutletStore::Append { lines, jseq, rec } => write!(
                f,
                "Append({} lines, {} B, jseq {jseq:?}, rec {rec:?})",
                lines.len(),
                lines.iter().map(|l| l.json.len()).sum::<usize>()
            ),
            OutletStore::Withdraw(id) => f.debug_tuple("Withdraw").field(id).finish(),
            OutletStore::Start { jseq } => write!(f, "Start(jseq {jseq})"),
            OutletStore::Build { ask, .. } => write!(f, "Build({ask:?})"),
            OutletStore::Settle { settle, .. } => write!(f, "Settle({settle:?})"),
            OutletStore::Tidy => f.write_str("Tidy"),
            OutletStore::Clear { outbox, problem } => {
                write!(f, "Clear(outbox {outbox}, problem {problem})")
            }
            OutletStore::Status => f.write_str("Status"),
            OutletStore::Command(command) => command.fmt(f),
            OutletStore::DropAudio => f.write_str("DropAudio"),
            OutletStore::Known(ids) => write!(f, "Known({} memos)", ids.len()),
            OutletStore::Undo(undo) => undo.fmt(f),
        }
    }
}

/// A recording above the outbox's `rec` mark that has no `memo.recorded` line (a crash recording
/// found at mount, or one kept while the clock was not set): what the load derives it from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fresh {
    pub id: RecordingId,
    pub started: Option<UnixSecs>,
    pub length_s: u32,
    /// The file's size, for the audio entry.
    pub bytes: u64,
}

/// What the card knows of a memo that **Send existing data** reports: the
/// recording's start, length and size from the scan, and the transcript's size from its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub id: RecordingId,
    pub started: Option<UnixSecs>,
    pub length_s: u32,
    /// The recording's size, for the audio entry.
    pub bytes: u64,
    /// The transcript's size in bytes (`text_len`), when the memo has one.
    pub text_len: Option<u32>,
}

/// What the `store` thread says of the outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutletEvent {
    /// The outbox as the card holds it, sent right before every `ListLoaded`: the marks and the
    /// recordings still to report.
    Loaded {
        jseq: u64,
        rec: u32,
        waiting: u32,
        /// A problem stops the deliveries: no session starts for the outlet.
        blocked: bool,
        fresh: Vec<Fresh>,
        /// `STATE.cmd`: the last command applied of a batch not yet done; a power cut
        /// between two commands resumes after it.
        cmd: Option<CmdMark>,
        /// The heads of `UNDO.JSL`, oldest first.
        undo: Vec<UndoHead>,
    },
    /// An `Append` or `Start` is on the card.
    Written { jseq: u64, rec: u32, waiting: u32 },
    /// An `Append` or `Start` could not be written; nothing was counted.
    Failed,
    /// The answer to `OutletStore::Build`: the request, or `None` when nothing is left to send
    /// (also when the outbox is empty after the lines it held were found to have no event).
    Built {
        request: Option<Request>,
        waiting: u32,
        blocked: bool,
    },
    /// The answer to `OutletStore::Build { ask: Ask::Audio }`: the request of the
    /// oldest audio entry that may go now, or `None` when there is none (or a problem stops the
    /// outlet).
    BuiltAudio {
        audio: Option<AudioRequest>,
        waiting: u32,
        blocked: bool,
    },
    /// The body could not be built (a card error): no request failed, no try is counted.
    BuildFailed,
    /// The answer to `OutletStore::Settle` and to `CommandStore::Done`.
    Settled { waiting: u32, blocked: bool },
    /// The answer to `OutletStore::Clear` and `OutletStore::Status`: the count, whether a problem
    /// stops the deliveries and the second line of the status.
    Status {
        waiting: u32,
        blocked: bool,
        note: Note,
    },
    /// The answer to `OutletStore::Known`, in the order asked.
    Known(Vec<Known>),
    /// The answer to `UndoStore::Read`: the line, or `None` when the card does not have it.
    UndoRead { n: u32, line: Option<Box<UndoLine>> },
}

/// A text the `app` thread made for the card: a memo's result, the index, a snapshot. Its
/// `Debug` prints the size only (the trace logs every command, and these hold the
/// user's words).
#[derive(Clone, PartialEq, Eq)]
pub struct Payload(String);

impl Payload {
    pub fn new(text: String) -> Payload {
        Payload(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Payload({} B)", self.0.len())
    }
}

/// The binary image of the agenda the `app` thread made at a compaction: bytes, not a
/// text. `Debug` prints the size only.
#[derive(Clone, PartialEq, Eq)]
pub struct ImagePayload(Vec<u8>);

impl ImagePayload {
    pub fn new(bytes: Vec<u8>) -> ImagePayload {
        ImagePayload(bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for ImagePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImagePayload({} B)", self.0.len())
    }
}

/// What the `store` thread does with the master copy. The `store` thread
/// holds no agenda: it gets the texts the `app` made (`result_json`, `Index::encode`,
/// `snapshot_lines`) and a record it appends as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgendaStore {
    /// Read the snapshot and the journal and fold them; answered with `AgendaLoaded` or
    /// `AgendaFailed`. Deferred while a capture runs.
    Load,
    /// Append a record that `validate`d against the agenda in memory (one line, `sync`): the
    /// commit point. Answered with `Appended` or `AgendaFailed(Append)`.
    Append(Box<Record>),
    /// `R0000123.ORG`, temp and rename; no answer.
    WriteResult(RecordingId, Payload),
    /// `INDEX.JSN`, temp and rename; no answer.
    WriteIndex(Payload),
    /// Fold the journal into `snapshot` (the whole new `BASE.JSL`, `seq` its last record), at a
    /// quiet moment only; answered with `Compacted` or `AgendaFailed(Compact)`. `image` is the
    /// folded agenda in binary, tied to this snapshot: written after the swap, and a
    /// failure to write it is not a failed compaction. `None` where it could not be made.
    Compact {
        seq: u64,
        snapshot: Payload,
        image: Option<ImagePayload>,
    },
    /// The memo's organise state line `Q` or `F` (the `.TXS` pattern of the transcription queue); `at` is the UTC second
    /// it is written for, `None` while the clock is not set. No answer.
    MarkOrg {
        id: RecordingId,
        state: Stored,
        at: Option<UnixSecs>,
    },
    /// Remove the state line (the memo committed); no answer.
    ClearOrg(RecordingId),
    /// Read what organising a memo needs from the card: its transcript and when it was recorded.
    /// Answered with `StoreEvent::MemoRead` (the `app` builds the request, the card
    /// is the `store` thread's).
    ReadMemo(RecordingId),
}

/// The agenda in memory, handed from the `store` thread to the `app` once. Events are cloned and
/// compared in tests and logs, an agenda is neither: a copy of the event shares the one slot, the
/// first [`LoadedAgenda::into_agenda`] takes the agenda out and a later one finds it empty. Two
/// are equal when they share the slot; `Debug` prints no content.
///
/// With the outlet's outbox on the card the agenda is folded only up to the records the outbox
/// derived (`STATE.jseq`); the records above it are the **tail**, which the `app` applies one at a
/// time and derives from.
#[derive(Clone)]
pub struct LoadedAgenda(Arc<Mutex<Option<Held>>>);

/// What the cell holds: the agenda and the tail to apply.
type Held = (Agenda, Vec<Record>);

impl LoadedAgenda {
    pub fn new(agenda: Agenda) -> LoadedAgenda {
        LoadedAgenda::with_tail(agenda, Vec::new())
    }

    /// The agenda up to `jseq` and the records after it, in order.
    pub fn with_tail(agenda: Agenda, tail: Vec<Record>) -> LoadedAgenda {
        LoadedAgenda(Arc::new(Mutex::new(Some((agenda, tail)))))
    }

    /// The agenda, if nobody took it yet.
    pub fn into_agenda(self) -> Option<Agenda> {
        self.into_parts().map(|(agenda, _)| agenda)
    }

    /// The agenda and the tail still to apply, if nobody took them yet.
    pub fn into_parts(self) -> Option<(Agenda, Vec<Record>)> {
        self.0.lock().ok().and_then(|mut slot| slot.take())
    }
}

impl PartialEq for LoadedAgenda {
    fn eq(&self, other: &LoadedAgenda) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LoadedAgenda {}

impl fmt::Debug for LoadedAgenda {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = self.0.lock().is_ok_and(|slot| slot.is_some());
        write!(f, "LoadedAgenda({})", if held { "held" } else { "taken" })
    }
}

/// Why the master copy could not be read or written (`StoreEvent::AgendaFailed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgendaFailure {
    /// The card could not be read: try again at the next occasion.
    Load,
    /// `BASE.JSL` does not check: nothing is written over it, the agenda stays unavailable.
    Damaged,
    /// A record could not be appended: it was not applied, nothing changed.
    Append,
    /// The compaction failed; the old snapshot and journal stay valid.
    Compact,
}

/// Why a capture could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureRefusal {
    NoCard,
    /// Less than `P_FREE_START` free, or no free number.
    Full,
    Io,
}

/// Answers of the `store` thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreEvent {
    ListLoaded {
        ids: Vec<RecordingId>,
    },
    /// The card is missing or cannot be read.
    NoCard,
    /// A card is there and the device does not mount it: why. It counts as missing, as `NoCard`; nothing on it was written.
    CardRefused(Unreadable),
    MetaLoaded {
        found: Vec<Meta>,
        unusable: Vec<RecordingId>,
    },
    /// The file exists and its header is synced. `started_at` is the UTC start time to show and
    /// to stamp the file with, `None` when the clock is not set.
    CaptureReady {
        id: RecordingId,
        started_at: Option<UnixSecs>,
        free_bytes: u64,
    },
    CaptureRefused(CaptureRefusal),
    PlaybackReady {
        id: RecordingId,
        duration_secs: u64,
    },
    PlaybackFailed,
    Deleted(RecordingId),
    DeleteFailed,
    CardLost,
    CardAppeared,
    /// The answers of `StoreCmd::Card`.
    Card(CardEvent),
    /// What the card holds of the memos' transcripts and states, sent with (right before) every
    /// `ListLoaded`; the queue is rebuilt from it.
    TxStates(Vec<Entry>),
    /// The transcript is on the card (the answer to `TxStore::WriteTranscript`).
    TranscriptWritten(RecordingId),
    /// The transcript could not be written.
    TxWriteFailed(RecordingId),
    /// The start of a memo's transcript (the answer to `TxStore::Preview`); empty when the file
    /// cannot be read.
    Preview(RecordingId, Excerpt),
    /// The whole transcript of a memo (the answer to `StoreCmd::Transcript`): its text, closed by
    /// `…` when the file was longer than `K_TRANSCRIPT_VIEW_MAX`, or why there is none.
    Transcript(RecordingId, Result<TranscriptText, TranscriptError>),
    /// The outlet's outbox.
    Outlet(OutletEvent),
    /// The master copy, folded (the answer to `AgendaStore::Load`). `seq` is the last record in
    /// it, `journal_len` the journal's size in bytes.
    AgendaLoaded {
        agenda: LoadedAgenda,
        seq: u64,
        journal_len: u64,
    },
    /// The record is on the card (the answer to `AgendaStore::Append`); `journal_len` is the
    /// journal's size now.
    Appended {
        seq: u64,
        journal_len: u64,
    },
    /// The snapshot replaced the journal (the answer to `AgendaStore::Compact`).
    Compacted,
    /// The answer to a failed `Load`, `Append` or `Compact`.
    AgendaFailed(AgendaFailure),
    /// What the card holds of each memo's organise state, sent with (right before) every
    /// `ListLoaded` beside `TxStates`; the organise queue is rebuilt from it once the agenda is
    /// loaded.
    OrgStates(Vec<OrgEntry>),
    /// What the card holds beside the organise states, sent right before
    /// `OrgStates`.
    OrgCard(OrgCard),
    /// `STATS.JSN`'s `last`, sent with every `ListLoaded`; empty without a card,
    /// a file or a `last`.
    Last(LastStatus),
    /// The derived index as stored, sent right before every `ListLoaded`; `None` when there is
    /// none or it is damaged.
    Index(Option<Index>),
    /// The answer to `AgendaStore::ReadMemo`: the transcript (`None` when there is none or it
    /// cannot be read) and the moment the memo was recorded (`None` when its date is unknown).
    MemoRead {
        id: RecordingId,
        recorded_at: Option<UnixSecs>,
        transcript: Option<Payload>,
        /// The audio seconds the memo's `.TXS` (version 2) records, for its result's usage.
        audio: Option<Audio>,
    },
    /// `STATS.JSN` as the card holds it (the answer to `StatsStore::Read`): the counted usage by
    /// month and the sync times; empty without a card, a file or a readable one.
    Stats(Box<Stats>),
    /// `NOTA/CONN/`: the answers to `StoreCmd::Conn`.
    Conn(ConnEvent),
}

/// What the `tx` thread reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxEvent {
    /// How far the upload of a memo is, in percent of its bytes (nothing shows it).
    Progress { id: RecordingId, percent: u8 },
    /// The answer for part `part` (0-based) of `parts` of a memo.
    Answer {
        id: RecordingId,
        part: u32,
        parts: u32,
        outcome: Outcome,
        /// What this request cost: the seconds the service reported for an
        /// answer, else the part's length as an estimate; also an estimate for a request that
        /// timed out once its body was sent; zero for any other failure.
        usage: Usage,
    },
    /// The request of a deleted memo was dropped (the answer to `TxCmd::Cancel`).
    Cancelled(RecordingId),
    /// A certificate failed on the time: the next session syncs the clock first.
    CertTime,
    /// The thread is gone (the answer to `TxCmd::End`).
    Ended,
    /// The connection of the last request was dropped (the answer to `TxCmd::Close`).
    Closed,
    /// What the outlet answered to a `Deliver`, `Audio` or `Pull`.
    Outlet(Reply),
    /// What a connector's order came to: the answer to a `TxCmd::Conn`.
    Conn(ConnReply),
    /// What the service said to the free key check (the answer to `TxCmd::CheckKey`; a network
    /// failure is `Unavailable { status: 0 }`).
    KeyCheck(KeyOutcome),
}

/// The answer of one request of the `org` thread, in the type of the round it was for. The executor classifies it with `organise::answer::classify::<T>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgReply {
    Round1(OrgOutcome<Round1>),
    FollowUp(OrgOutcome<FollowUp>),
    Answer(OrgOutcome<AnswerRound>),
}

/// What the `org` thread reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgEvent {
    /// The answer to the request `Effect::Org(OrgCmd::Send { job, round, .. })`.
    Answer {
        job: RecordingId,
        round: u8,
        reply: Box<OrgReply>,
        /// What this request cost: the tokens the answer reported, else an
        /// estimate from the sent and received text; an estimate of the sent text for a request
        /// that timed out once its body was sent; zero for any other failure.
        usage: Usage,
    },
    /// The request of a deleted memo was dropped (the answer to `OrgCmd::Cancel`).
    Cancelled(RecordingId),
    /// The thread is gone (the answer to `OrgCmd::End`, or it died).
    Ended,
}

/// Commands to the `audio` thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCmd {
    /// Open the codec, play the start tone, then capture into the file the executor holds.
    StartCapture {
        id: RecordingId,
    },
    /// `User` or `LowBattery`; the other reasons come from the worker itself.
    StopCapture(CaptureEnd),
    StartPlayback {
        id: RecordingId,
        volume: VolumeLevel,
    },
    Pause,
    Resume,
    SetVolume(VolumeLevel),
    /// Stop the playback and close the file. Always answered with `AudioEvent::Stopped`, also
    /// when nothing plays any more (the file may have ended a moment before the press).
    Stop,
    Tone(ToneKind),
}

/// Answers of the `audio` thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEvent {
    /// The tone is over and samples are being kept.
    CaptureStarted,
    /// The capture ended and the file is closed. `samples` is what the file holds; `kept` says
    /// whether the recording is on the card (one under `P_MIN_KEEP` is removed).
    CaptureFinished {
        id: RecordingId,
        samples: u64,
        end: CaptureEnd,
        kept: bool,
    },
    PlaybackStarted,
    PlaybackEnded,
    PlaybackFailed,
    Stopped,
    ToneDone,
}

/// Answers of the `ui` thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayEvent {
    /// The panel is idle again after the frame that was sent last.
    Done,
}

/// Everything that can happen to the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A raw button edge (the application classifies it).
    Level(Button, Level),
    /// A deadline passed (the application reads the time it is given).
    Tick,
    /// Raw ADC readings of a battery measurement, taken before a screen is drawn (empty if the
    /// sensor failed).
    BatterySamples(Vec<u16>),
    Store(StoreEvent),
    Audio(AudioEvent),
    Display(DisplayEvent),
    /// The `net` thread: join and hotspot results, and the end of a time sync
    /// (`NetEvent::Sync`, also the boot sync).
    Net(NetEvent),
    /// The `tx` thread.
    Tx(TxEvent),
    /// The `org` thread.
    Org(OrgEvent),
    /// A request of the page, or the server's activity.
    Web(WebEvent),
    /// The answer to `Effect::PersistSettings`, given in the same work step.
    SettingsWritten(Result<(), SettingsError>),
    /// The answer to `Effect::SetClock`, given in the same work step.
    ClockWritten(Result<(), RtcError>),
    /// The sleep sequence found the wake button held and did not sleep.
    SleepRefused,
    /// The answer to `Effect::Lock`, given in the same work step.
    Lock(LockEvent),
    /// A thread of the update answered.
    Update(UpdateEvent),
    /// The look at a CalDAV server ended; the answer to `Effect::ConnProbe`.
    ConnProbe(Box<Probed>),
    /// The USB drive: a computer is there, or the drive started, ended or was given back (`app/drive.rs`).
    Drive(super::DriveEvent),
    /// The loudest sample (absolute value) the capture kept since the last one, read by the
    /// executor in the same work step as the recording tick that follows it.
    Meter(u16),
}

/// What the application asks the executor to do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Measure the battery (answered with `Event::BatterySamples`), then draw `App::view()`.
    /// At most one per `handle`: the view is read after the whole event was handled.
    Render,
    Store(StoreCmd),
    Audio(AudioCmd),
    /// Store the uptime of this failed time sync (the cool-down gate).
    RecordSyncFailure,
    /// A command to the `net` thread; the boot sync is `Net(NetCmd::SyncClock)`.
    Net(NetCmd),
    /// A command to the `tx` thread; the executor adds the key at `Begin`.
    Tx(TxCmd),
    /// A command to the `org` thread: started by the first `Send` of a session, ended with
    /// `End`.
    Org(OrgCmd),
    /// Remember in the RTC memory that a sync session could not join until this time
    /// (`TX_COOLDOWN_UNTIL`).
    TxCooldown(UnixSecs),
    /// Remember in the RTC memory when a connection was last read without a failure (`None`: the connection is another
    /// one or gone), for the stale rule at a button wake.
    ConnRead(crate::connect::Slot, Option<UnixSecs>),
    /// Set the clock chip's alarm to this instant (`None`: no alarm) and clear its flag; the
    /// executor writes it last in the sleep sequence. No answer.
    SetAlarm(Option<UnixSecs>),
    /// The application's answer to a page request.
    WebReply(Ticket, WebReply),
    /// The application's answer to the page's card switch: it carries the recovery code once, which `WebReply`
    /// (a `Copy` type) cannot.
    WebCard(Ticket, CardReply),
    /// Write a setting (one flash write on the `app` thread); answered with
    /// `Event::SettingsWritten`.
    PersistSettings(SettingsChange),
    /// Read the server's activity; answered with `Event::Web(WebEvent::Activity)`.
    QueryActivity,
    /// Measure the battery without drawing (the web tick); answered with
    /// `Event::BatterySamples`.
    MeasureBattery,
    /// Set the clock chip and the system time to this UTC time (the clock from the browser); answered with `Event::ClockWritten`.
    SetClock(UnixSecs),
    /// Run the sleep sequence (the frame with the sleep mark was just requested).
    EnterDeepSleep(SleepReason),
    /// A button was pressed while the sleep sequence ran: stop it, the device stays awake.
    CancelSleep,
    /// The user chose the reset: the executor writes the request to the
    /// settings storage and restarts after `K_RESET_GRACE`; the wipe is the next boot's. An
    /// answer to the page that asked is queued before this effect, so it leaves first.
    Reset(ResetScope),
    /// The owner's install.
    Update(UpdateCmd),
    /// The update look: the executor starts a thread of its own with its TLS client, the radio is up and the
    /// other clients are gone; answered with `Event::Update(UpdateEvent::Looked)` whatever the outcome.
    UpdateLook(Box<LookJob>),
    /// The page's look at a CalDAV server: the executor starts a thread of its own with its TLS client and
    /// the typed password (a connected row's own, read by the executor, when none was typed), the radio is up and the other
    /// clients are gone; answered with `Event::ConnProbe` whatever the outcome.
    ConnProbe(Box<Probe>),
    /// The check of `NOTA/FIRMWARE.BIN` on the store thread; answered with `Event::Update(UpdateEvent::Scanned)`.
    UpdateScan(Box<ScanJob>),
    /// Store these `upd.*` writes (the executor's flash write); a failed one is logged, the application goes on with what it knows.
    UpdateWrite(Vec<Write>),
    /// A write of the device lock's keys: answered with `Event::Lock`.
    Lock(LockCmd),
    /// Start or end the USB drive (`app/drive.rs`): answered with `Event::Drive`.
    Drive(super::DriveCmd),
}

/// What the lock asks of the executor: the encrypted settings hold its seven `lock.*` keys. Nothing here prints a
/// secret (`Pattern`, `Pin` and the record show lengths only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockCmd {
    /// Write the counter, the wait or both (`lock.fail`, `lock.until`); answered with `LockEvent::Written`. An entry is
    /// checked only after the answer was `Ok`.
    Write(Writes),
    /// The slow compare of an entry whose counter is stored: the executor runs it off the `app` thread and answers
    /// with `LockEvent::Checked`.
    Verify(Box<Check>),
    /// Make the lock from the owner's entries (a random salt for each, PBKDF2 off the `ui` thread) and store all seven keys;
    /// answered with `LockEvent::Made`.
    Make(Box<LockSetup>),
    /// Erase the seven keys; answered with `LockEvent::Removed`.
    Remove,
}

/// The answers to [`LockCmd`], given in the same work step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockEvent {
    Written(Result<(), SettingsError>),
    Checked(Checked),
    Made(Result<Box<LockRecord>, SettingsError>),
    Removed(Result<(), SettingsError>),
}

/// What the owner's update asks of the executor (Check now is the application's, `app/look.rs`; the confirmation and the screens too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCmd {
    /// The install: the owner confirmed and the radio is up when the version comes from a release. The executor starts the
    /// install thread (a TLS client of its own, dropped before it ends), which answers with `UpdateEvent::Run` and one `UpdateEvent::Installed`.
    Install(Box<InstallJob>),
    /// A step of the trial: the executor runs it over the card's files and the slot (`App::update_trial`) and executes the effects
    /// that come back.
    Trial(TrialStep),
}

/// The two moments of a start when the slot may be on trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrialStep {
    /// The card was asked for the first time (readable or not): the plan's leftovers, the trial's timer.
    Boot,
    /// Home (or the lock screen) is drawn, the card mounted, the settings read: the slot is marked valid.
    Healthy,
}

/// Usage to be added to a month (the payload of [`StatsStore::Add`]): the month is the local one of
/// the answer, worked out with the zone in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    pub month: Month,
    pub usage: Usage,
}
