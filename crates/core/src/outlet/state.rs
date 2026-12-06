// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet's state: `NOTA/OUT/STATE.JSN` and what the page and `SENDING ›` show of it.
//!
//! Pure: the store keeps the file ([`OutletState::encode`] / [`OutletState::decode`], temp + sync +
//! rename on its side) and the outbox's lines; this holds the counters that tell which lines were
//! delivered, the gap to report, the problem that stops deliveries, the last result and the
//! command batch in progress. Times are UTC seconds, recordings are their numbers.
//!
//! `OutletState` is `STATE.JSN` (`encode`/`decode`; counters, gap, problem, last result, command mark,
//! withdrawn memos); `status` gives a `Status{line, note}`, and `note` and `status_of` feed the page's status.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::answer::{Class, Problem};
use super::wire::Gap;
use crate::time::UnixSecs;

/// The version of `STATE.JSN` this reads and writes.
const VERSION: u32 = 1;

/// The outbox's identity, drawn at random when the first line is written: 8 hex digits on disk.
/// A zero epoch is not drawn yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Epoch(pub u32);

impl Epoch {
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// The epoch for 64 random bits, or none yet (zero) while the generator is not a true one,
    /// which is before the radio has run. The drawn epoch is never zero: that would
    /// read as "not drawn" and be drawn again at the first delivery.
    pub const fn drawn(radio_has_run: bool, bits: u64) -> Epoch {
        if !radio_has_run {
            return Epoch(0);
        }
        let epoch = (bits ^ (bits >> 32)) as u32;
        Epoch(if epoch == 0 { 1 } else { epoch })
    }
}

impl Serialize for Epoch {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&format_args!("{:08x}", self.0))
    }
}

impl<'de> Deserialize<'de> for Epoch {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Epoch, D::Error> {
        let text = String::deserialize(d)?;
        let ok = (1..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit());
        match u32::from_str_radix(&text, 16) {
            Ok(value) if ok => Ok(Epoch(value)),
            _ => Err(serde::de::Error::custom("epoch is not hex")),
        }
    }
}

/// A class as it is stored: its word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word(pub Class);

impl Serialize for Word {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0.name())
    }
}

impl<'de> Deserialize<'de> for Word {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Word, D::Error> {
        let text = String::deserialize(d)?;
        Class::from_name(&text)
            .map(Word)
            .ok_or_else(|| serde::de::Error::custom("unknown class"))
    }
}

/// The command batch in progress: the batch and the index of the last command applied. A command
/// at or below it was applied before a power cut and is reported `applied`, not applied again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CmdMark {
    pub batch: String,
    pub i: u32,
}

/// The batch id is n8n's own word: the trace and the logs print the position only.
impl std::fmt::Debug for CmdMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CmdMark(#{})", self.i)
    }
}

/// Events were dropped from a full outbox, or the state was lost: a gap record is the head of the
/// next delivery until one carried it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GapNote {
    /// How many; `None` when it is not known (a damaged line, a lost state).
    pub dropped: Option<u32>,
    pub from: i64,
    pub to: i64,
    /// The state file was lost and rebuilt: the page says so.
    #[serde(default)]
    pub lost: bool,
}

impl GapNote {
    /// The record that goes into the request. A count that is not known is written as 0.
    pub fn record(&self) -> Gap {
        Gap::new(
            self.dropped.unwrap_or(0),
            UnixSecs::new(self.from),
            UnixSecs::new(self.to),
        )
    }
}

/// The problem that stops deliveries until the URL or the token changes or a test succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemNote {
    pub class: ProblemWord,
    /// The HTTP status, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<u16>,
    pub at: i64,
}

/// A problem as it is stored: its word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProblemWord(pub Problem);

impl Serialize for ProblemWord {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0.name())
    }
}

impl<'de> Deserialize<'de> for ProblemWord {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ProblemWord, D::Error> {
        let text = String::deserialize(d)?;
        match Class::from_name(&text) {
            Some(Class::Problem(p)) => Ok(ProblemWord(p)),
            _ => Err(serde::de::Error::custom("unknown problem")),
        }
    }
}

/// The last delivery's time and class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub at: i64,
    pub result: Word,
}

/// The last pull's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullAt {
    pub at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<PullAt>,
}

/// The content of `STATE.JSN`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutletState {
    pub epoch: Epoch,
    /// The number of the last line written to the outbox; the next is `n + 1`.
    pub n: u32,
    /// The number of the last line delivered or skipped: every line up to it is done.
    pub sent: u32,
    /// The journal records up to this `seq` were derived into lines.
    pub jseq: u64,
    /// The highest recording number whose `memo.recorded` was derived.
    pub rec: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<CmdMark>,
    /// The id of the last command batch fully applied: the next request's `pull.after`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_batch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<GapNote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<ProblemNote>,
    #[serde(default)]
    pub last: Last,
    /// The memos deleted while lines of theirs were undelivered, in the order they were
    /// withdrawn: their lines and audio are never sent.
    #[serde(default)]
    pub gone: Vec<u32>,
    /// The highest line number the store knows to be absent from the file (delivered out of
    /// order, withdrawn, dropped for audio, or found lost and put into the gap): the load does
    /// not count a missing line at or below it as a loss.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub absent: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// `STATE.JSN` does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The first line of what the page and `SENDING ›` show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// `OUTLET` is off.
    Off,
    /// On and nothing waits.
    Idle,
    /// This many lines (and audio entries) wait for a delivery.
    Waiting(u32),
}

/// The second line: the one thing that matters most.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Note {
    #[default]
    None,
    /// The last delivery's time (UTC) and class.
    Last { at: UnixSecs, class: Class },
    /// Deliveries are stopped by this problem.
    Problem(Problem),
    /// Events were dropped; `None` when the count is not known.
    Gap(Option<u32>),
}

/// The outlet's state as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub line: Line,
    pub note: Note,
}

impl OutletState {
    /// The state of an outbox that starts now: nothing derived before `jseq` and `rec` (turning
    /// the outlet on does not send the past).
    pub fn new(epoch: Epoch, jseq: u64, rec: u32) -> OutletState {
        OutletState {
            epoch,
            n: 0,
            sent: 0,
            jseq,
            rec,
            cmd: None,
            done_batch: None,
            gap: None,
            problem: None,
            last: Last::default(),
            gone: Vec::new(),
            absent: 0,
        }
    }

    /// The file's bytes.
    pub fn encode(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Disk<'a> {
            v: u32,
            #[serde(flatten)]
            state: &'a OutletState,
        }
        let disk = Disk {
            v: VERSION,
            state: self,
        };
        // A struct of numbers and strings: serialising it cannot fail.
        serde_json::to_vec(&disk).unwrap_or_default()
    }

    /// Reads the file; a damaged one, one of another version or one with a key out of range is
    /// `Err` (the store rebuilds it). Lines past `n` or a `sent` past `n` are damage.
    pub fn decode(bytes: &[u8]) -> Result<OutletState, Unreadable> {
        #[derive(Deserialize)]
        struct Version {
            v: u32,
        }
        let version: Version = serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
        if version.v != VERSION {
            return Err(Unreadable);
        }
        let state: OutletState = serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
        (state.sent <= state.n).then_some(state).ok_or(Unreadable)
    }

    /// The state when the file is lost: the counters start over at `last_n` (the last line the
    /// outbox holds, all of them undelivered unless `sent` says otherwise), `jseq` is the
    /// journal's current `seq` and `rec` the highest recording, so that the past is not derived
    /// and sent again, and a gap says so.
    pub fn rebuilt(epoch: Epoch, last_n: u32, jseq: u64, rec: u32, at: UnixSecs) -> OutletState {
        let mut state = OutletState::new(epoch, jseq, rec);
        state.n = last_n;
        state.state_lost(at);
        state
    }

    /// Replaces a zero epoch while nothing was sent; `true` when it did.
    pub fn draw_epoch(&mut self, epoch: Epoch) -> bool {
        let fresh = self.epoch.is_zero() && self.sent == 0 && !epoch.is_zero();
        if fresh {
            self.epoch = epoch;
        }
        fresh
    }

    /// The number of the next line to write.
    pub fn take_n(&mut self) -> u32 {
        self.n = self.n.saturating_add(1);
        self.n
    }

    /// Lines written and not yet delivered or skipped (an upper bound of what waits: lines of
    /// withdrawn memos still count until the store's index drops them).
    pub fn behind(&self) -> u32 {
        self.n.saturating_sub(self.sent)
    }

    /// Every line up to `last_n` is done (delivered or skipped). Never moves back, never past `n`.
    pub fn advance_sent(&mut self, last_n: u32) {
        self.sent = self.sent.max(last_n.min(self.n));
    }

    // --- derivation marks ---------------------------------------------------------------

    pub fn set_jseq(&mut self, jseq: u64) {
        self.jseq = self.jseq.max(jseq);
    }

    /// The highest recording derived; lowered when the highest recording is deleted
    /// (`library.rs:240`), so it is set, not raised.
    pub fn set_rec(&mut self, rec: u32) {
        self.rec = rec;
    }

    // --- withdrawn memos ----------------------------------------------------------------

    /// A deleted memo's undelivered lines and audio are never sent.
    pub fn withdraw(&mut self, memo: u32) {
        if !self.gone.contains(&memo) {
            self.gone.push(memo);
        }
    }

    pub fn is_withdrawn(&self, memo: u32) -> bool {
        self.gone.contains(&memo)
    }

    /// `sent` has passed the last line of this memo: it needs no entry any more.
    pub fn forget(&mut self, memo: u32) {
        self.gone.retain(|m| *m != memo);
    }

    // --- the gap ------------------------------------------------------------------------

    /// The oldest lines were skipped, `dropped` of them, from `from` to `to`. Adds to
    /// a gap that no delivery carried yet and widens its span.
    pub fn add_gap(&mut self, dropped: u32, from: UnixSecs, to: UnixSecs) {
        self.merge_gap(Some(dropped), from, to, false);
    }

    /// Lines were lost whose number is not known (a damaged line).
    pub fn add_gap_unknown(&mut self, from: UnixSecs, to: UnixSecs) {
        self.merge_gap(None, from, to, false);
    }

    /// The state file was lost and rebuilt.
    pub fn state_lost(&mut self, at: UnixSecs) {
        self.merge_gap(None, at, at, true);
    }

    fn merge_gap(&mut self, dropped: Option<u32>, from: UnixSecs, to: UnixSecs, lost: bool) {
        let new = GapNote {
            dropped,
            from: from.get().min(to.get()),
            to: from.get().max(to.get()),
            lost,
        };
        self.gap = Some(match self.gap {
            None => new,
            Some(old) => GapNote {
                dropped: old
                    .dropped
                    .zip(new.dropped)
                    .map(|(a, b)| a.saturating_add(b)),
                from: old.from.min(new.from),
                to: old.to.max(new.to),
                lost: old.lost || new.lost,
            },
        });
    }

    /// The gap record that heads the next delivery.
    pub fn gap_record(&self) -> Option<Gap> {
        self.gap.as_ref().map(GapNote::record)
    }

    /// A delivery carried the gap record.
    pub fn gap_delivered(&mut self) {
        self.gap = None;
    }

    // --- results and problems -----------------------------------------------------------

    /// The result of a delivery at `at`: kept as the last delivery; a problem is kept until the
    /// URL or the token changes or a test succeeds (deliveries stop meanwhile).
    /// `http` is the status, when there was one.
    pub fn delivery_result(&mut self, at: UnixSecs, class: Class, http: Option<u16>) {
        self.last.delivery = Some(Delivery {
            at: at.get(),
            result: Word(class),
        });
        if let Class::Problem(problem) = class {
            self.problem_found(at, problem, http);
        }
    }

    /// A request of any kind met a problem (a pull's `401`, an audio request's `413`).
    pub fn problem_found(&mut self, at: UnixSecs, problem: Problem, http: Option<u16>) {
        self.problem = Some(ProblemNote {
            class: ProblemWord(problem),
            http,
            at: at.get(),
        });
    }

    /// The result of the page's test: a success clears the problem, a problem
    /// replaces it, a try-again changes nothing. The test is not a delivery.
    pub fn test_result(&mut self, at: UnixSecs, class: Class, http: Option<u16>) {
        match class {
            Class::Delivered => self.clear_problem(),
            Class::Problem(problem) => self.problem_found(at, problem, http),
            Class::TryAgain => {}
        }
    }

    pub fn pulled(&mut self, at: UnixSecs) {
        self.last.pull = Some(PullAt { at: at.get() });
    }

    /// The user changed the URL or the token.
    pub fn clear_problem(&mut self) {
        self.problem = None;
    }

    /// Deliveries are stopped.
    pub fn is_blocked(&self) -> bool {
        self.problem.is_some()
    }

    // --- command batches ----------------------------------------------------------------

    /// The last batch applied, for `pull.after`.
    pub fn pull_after(&self) -> Option<&str> {
        self.done_batch.as_deref()
    }

    /// Command `i` of `batch` was applied.
    pub fn command_applied(&mut self, batch: &str, i: u32) {
        match &mut self.cmd {
            Some(mark) if mark.batch == batch => mark.i = mark.i.max(i),
            _ => {
                self.cmd = Some(CmdMark {
                    batch: batch.to_owned(),
                    i,
                })
            }
        }
    }

    /// Whether command `i` of `batch` was applied before a power cut.
    pub fn was_applied(&self, batch: &str, i: u32) -> bool {
        self.cmd
            .as_ref()
            .is_some_and(|mark| mark.batch == batch && i <= mark.i)
    }

    /// The batch is done and its results recorded.
    pub fn batch_done(&mut self, batch: &str) {
        self.done_batch = Some(batch.to_owned());
        self.cmd = None;
    }

    // --- status -------------------------------------------------------------------------

    /// What the page and `SENDING ›` show. `waiting` is the store's count of lines and audio
    /// entries that wait (the index, not [`OutletState::behind`]); `on` is the `OUTLET` switch.
    /// A problem, then a gap, then the last delivery fill the second line; an `Off` outlet shows
    /// nothing else.
    pub fn status(&self, on: bool, waiting: u32) -> Status {
        status_of(on, waiting, self.note())
    }

    /// The second line without the switch: a problem, then a gap, then the last delivery. The
    /// `app` thread keeps it as the store last said.
    pub fn note(&self) -> Note {
        if let Some(problem) = &self.problem {
            Note::Problem(problem.class.0)
        } else if let Some(gap) = &self.gap {
            Note::Gap(gap.dropped)
        } else if let Some(last) = &self.last.delivery {
            Note::Last {
                at: UnixSecs::new(last.at),
                class: last.result.0,
            }
        } else {
            Note::None
        }
    }
}

/// The two lines from the switch, the store's count and [`OutletState::note`]; an `Off` outlet
/// shows no note (a stored problem is kept for when it is on again).
pub fn status_of(on: bool, waiting: u32, note: Note) -> Status {
    if !on {
        return Status {
            line: Line::Off,
            note: Note::None,
        };
    }
    let line = if waiting == 0 {
        Line::Idle
    } else {
        Line::Waiting(waiting)
    };
    Status { line, note }
}

#[cfg(test)]
mod tests;
