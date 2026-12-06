// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `store` thread's part of the outlet's events: what a list load does with the outbox and what each
//! [`OutletStore`] command does to it. The sim's store stand-in and the firmware's `store` thread
//! both call these two functions, so the card sees the same steps in both.
//!
//! * [`open`] loads the outbox at a list load, then finishes what a power cut left between a line
//!   and its change: a pending `memo.transcribed` whose transcript is not on the card and a
//!   pending `memo.deleted` whose recording still is are dropped (the line goes **before** the
//!   change, so the change did not happen); a pending `memo.deleted` whose recording is gone has
//!   its memo's other lines withdrawn (the withdrawal follows the removal). Only the **last**
//!   line can be such a leftover (nothing is appended between a line and its change), and only a
//!   line of a memo fact, not of a journal record, so an older line of a recording number that
//!   has been used again is never taken for one. It also lists the recordings above `rec` that
//!   have no `memo.recorded` line, with what the event needs of them.
//! * [`run`] does one command: `Append` (the lines in one sync, then the state with the marks),
//!   `Withdraw` (after the file was deleted; `rec` follows the highest recording left), `Start`
//!   (`OUTLET` was turned on: the marks become now) and, for the session's outlet phase,
//!   `Build` (the next request's body, remembering what its answer marks), `Settle` (the
//!   answer: lines delivered, the last result, a problem) and `Tidy`.
//!
//! `open` is the list load: it finishes what a cut left between a line and its change, lists the `Fresh`
//! recordings and has `fold_to`; `run` does `Append`, `Withdraw` and `Start`, shared by the sim's store and
//! the `store` thread; `agenda::{load_folded_to, last_seq}` and `Outbox::{exists, discard}` serve it.
//! Phase: `run` also does `Build` (the next request from the outbox,
//! kept in `Outbox.flight`), `Settle` (the answer: lines delivered, last result, problem, pull) and `Tidy`;
//! `Loaded`, `Built` and `Settled` carry `blocked`. Audio: `Build { ask: Audio }` goes
//! through `build_audio`, the oldest entry whose memo is not withdrawn and whose `memo.recorded` is
//! delivered, its `meta` from `Outbox::{next_audio, audio_meta}`, kept in `flight`; `Settle` of an audio
//! request removes the entry when delivered; `DropAudio`. `Outbox::append` ties an audio entry to the
//! `memo.recorded` line before it (its JSON is that line's number). Known: `Known(ids)`
//! answers `OutletEvent::Known` with start, length and size from the scan, the `.TXT`'s size by one `stat`; a
//! memo the card lost is left out. Status: `Clear { outbox, problem }` and `Status` (a
//! missing outbox writes nothing) answer `OutletEvent::Status`.

use std::io;

use nota_core::app::{CommandStore, Fresh, Known, OutletEvent, OutletStore, UndoStore};
use nota_core::outlet::answer::Class;
use nota_core::outlet::line::Kind;
use nota_core::outlet::phase::{Ask, AudioRequest, Body, Request, Sent, Settle};
use nota_core::outlet::state::Epoch;
use nota_core::outlet::undo::Src;
use nota_core::{RecordingId, UnixSecs};

use super::body::{Delivery, Flight};
use super::undo;
use super::{LoadCtx, Loaded, Marks, Outbox};
use crate::agenda;
use crate::library::Library;
use crate::transcript::transcript_path;
use crate::vfs::Vfs;

/// The outbox as a list load left it.
#[derive(Debug)]
pub struct Opened {
    pub outbox: Outbox,
    /// For `StoreEvent::Outlet`, sent right before `ListLoaded`.
    pub event: OutletEvent,
    /// The agenda's load folds the journal up to here and hands the rest to the `app` (`None`
    /// while the outbox was never written: nothing to derive again).
    pub fold_to: Option<u64>,
}

/// The highest recording number, the one `except` aside (a deleted file the last scan still lists).
fn highest<V: Vfs>(lib: &Library<V>, except: Option<RecordingId>) -> u32 {
    lib.ids()
        .iter()
        .filter(|id| Some(**id) != except)
        .map(|id| id.number())
        .max()
        .unwrap_or(0)
}

/// Loads the outbox after the library was scanned. `epoch` is zero until the radio has run.
/// A card with no outbox gives an empty one that writes nothing until its first
/// append.
pub fn open<V: Vfs>(
    lib: &mut Library<V>,
    now: UnixSecs,
    epoch: Epoch,
    tick: &mut dyn FnMut(),
) -> io::Result<Opened> {
    let ctx = LoadCtx {
        journal_seq: 0,
        rec: highest(lib, None),
        now,
        epoch,
    };
    let Loaded { mut outbox, notes } = Outbox::load(lib.vfs_mut(), &ctx, tick)?;
    if notes.state_lost {
        let seq = agenda::last_seq(lib.vfs_mut())?;
        outbox.update_state(lib.vfs_mut(), |state| state.set_jseq(seq))?;
    }
    let mut fresh = Vec::new();
    if outbox.exists() {
        finish_cut_changes(&mut outbox, lib)?;
        fresh = fresh_recordings(&outbox, lib);
    }
    let state = outbox.state();
    let event = OutletEvent::Loaded {
        jseq: state.jseq,
        rec: state.rec,
        waiting: outbox.waiting(),
        blocked: state.is_blocked(),
        fresh,
        cmd: state.cmd.clone(),
        undo: if outbox.exists() {
            undo::heads(lib.vfs_mut())
        } else {
            Vec::new()
        },
    };
    let fold_to = outbox.exists().then_some(state.jseq);
    Ok(Opened {
        outbox,
        event,
        fold_to,
    })
}

fn finish_cut_changes<V: Vfs>(outbox: &mut Outbox, lib: &mut Library<V>) -> io::Result<()> {
    let leftover = outbox.index().items().last().copied().filter(|item| {
        let memo = item.memo().and_then(RecordingId::new);
        item.jseq() == 0
            && match (item.kind(), memo) {
                (Kind::MemoTranscribed, Some(id)) => !lib.has_transcript(id),
                (Kind::MemoDeleted, Some(id)) => lib.find(id).is_some(),
                _ => false,
            }
    });
    if let Some(item) = leftover {
        outbox.discard(lib.vfs_mut(), |i| i.n() == item.n())?;
    }
    let gone: Vec<u32> = outbox
        .index()
        .iter()
        .filter(|i| i.kind() == Kind::MemoDeleted)
        .filter_map(|i| i.memo())
        .filter(|memo| RecordingId::new(*memo).is_some_and(|id| lib.find(id).is_none()))
        .collect();
    for memo in gone {
        outbox.withdraw(lib.vfs_mut(), memo)?;
    }
    Ok(())
}

fn fresh_recordings<V: Vfs>(outbox: &Outbox, lib: &Library<V>) -> Vec<Fresh> {
    let rec = outbox.state().rec;
    let ids: Vec<RecordingId> = lib
        .ids()
        .iter()
        .copied()
        .filter(|id| id.number() > rec && !outbox.index().has(id.number(), Kind::MemoRecorded))
        .collect();
    lib.meta(&ids)
        .found
        .iter()
        .map(|meta| Fresh {
            id: meta.id(),
            started: meta.recorded_at(),
            length_s: u32::try_from(meta.length_secs()).unwrap_or(u32::MAX),
            bytes: meta.size_bytes(),
        })
        .collect()
}

fn written(outbox: &Outbox) -> OutletEvent {
    let state = outbox.state();
    OutletEvent::Written {
        jseq: state.jseq,
        rec: state.rec,
        waiting: outbox.waiting(),
    }
}

/// Does `cmd`. `Append` and `Start` are answered (`Written`, or `Failed` with nothing counted);
/// `Withdraw` has no answer: a card error leaves the lines to be withdrawn by the next load's
/// recovery, which finds the `memo.deleted` line. `Build` is answered with `Built` or
/// `BuildFailed` (a card error: the outbox is unchanged), `Settle` with `Settled` (a card error
/// loses the answer: the lines are sent again, at-least-once), `Tidy` not at all.
pub fn run<V: Vfs>(
    outbox: &mut Outbox,
    lib: &mut Library<V>,
    cmd: &OutletStore,
    epoch: Epoch,
) -> Option<OutletEvent> {
    match cmd {
        OutletStore::Append { lines, jseq, rec } => {
            let marks = Marks {
                jseq: *jseq,
                rec: *rec,
            };
            let done = outbox.append(lib.vfs_mut(), lines, marks, epoch);
            Some(done.map_or(OutletEvent::Failed, |_| written(outbox)))
        }
        OutletStore::Start { jseq } => {
            let marks = Marks {
                jseq: Some(*jseq),
                rec: Some(highest(lib, None)),
            };
            let done = outbox.append(lib.vfs_mut(), &[], marks, epoch);
            Some(done.map_or(OutletEvent::Failed, |_| written(outbox)))
        }
        OutletStore::Withdraw(id) => {
            if outbox.exists() {
                let top = highest(lib, Some(*id));
                let vfs = lib.vfs_mut();
                let _ = outbox.withdraw(vfs, id.number()).and_then(|_| {
                    outbox.update_state(vfs, |state| state.set_rec(state.rec.min(top)))
                });
            }
            None
        }
        OutletStore::Build {
            ask: Ask::Audio,
            device,
            ..
        } => Some(build_audio(outbox, lib, device, epoch)),
        OutletStore::Build { ask, device, sent } => {
            Some(build(outbox, lib.vfs_mut(), *ask, device, *sent, epoch))
        }
        OutletStore::DropAudio => {
            if outbox.exists() {
                let _ = outbox.drop_audio(lib.vfs_mut());
            }
            Some(OutletEvent::Settled {
                waiting: outbox.waiting(),
                blocked: outbox.state().is_blocked(),
            })
        }
        OutletStore::Settle { settle, at } => settle_answer(outbox, lib.vfs_mut(), settle, *at),
        OutletStore::Tidy => {
            let _ = outbox.tidy(lib.vfs_mut());
            None
        }
        OutletStore::Clear {
            outbox: all,
            problem,
        } => {
            clear(outbox, lib.vfs_mut(), *all, *problem);
            Some(status(outbox))
        }
        OutletStore::Status => Some(status(outbox)),
        OutletStore::Command(command) => command_step(outbox, lib.vfs_mut(), command, epoch),
        OutletStore::Known(ids) => Some(OutletEvent::Known(known_memos(lib, ids))),
        OutletStore::Undo(undo) => undo_step(outbox, lib.vfs_mut(), undo),
    }
}

/// The undo file: a convenience, so a card error loses the line and nothing
/// else. `Add` and `Mark` have no answer and write nothing for an outbox the card does not have (a connector's line excepted);
/// `Read` is answered with the line, or `None`.
fn undo_step<V: Vfs>(outbox: &Outbox, vfs: &mut V, cmd: &UndoStore) -> Option<OutletEvent> {
    match cmd {
        UndoStore::Add(line) => {
            // a connector's line is written whether or not the outlet was ever used
            if outbox.exists() || line.src == Src::Connector {
                let _ = undo::add(vfs, line);
            }
            None
        }
        UndoStore::Mark(n) => {
            let _ = undo::mark(vfs, *n);
            None
        }
        UndoStore::Read(n) => {
            let line = undo::read(vfs, *n).ok().flatten().map(Box::new);
            Some(OutletEvent::UndoRead { n: *n, line })
        }
    }
}

/// What **Send existing data** needs of a slice of memos: the scan's start, length
/// and size, and the transcript file's size (`text_len`, one `stat`). A memo the card no longer has
/// is left out.
fn known_memos<V: Vfs>(lib: &mut Library<V>, ids: &[RecordingId]) -> Vec<Known> {
    let mut known = Vec::with_capacity(ids.len());
    for &id in ids {
        let Some(meta) = lib.find(id) else {
            continue;
        };
        let text_len = lib
            .has_transcript(id)
            .then(|| lib.vfs_mut().stat(&transcript_path(id)).ok())
            .flatten()
            .map(|stat| u32::try_from(stat.size).unwrap_or(u32::MAX));
        known.push(Known {
            id,
            started: meta.recorded_at(),
            length_s: u32::try_from(meta.length_secs()).unwrap_or(u32::MAX),
            bytes: meta.size_bytes(),
            text_len,
        });
    }
    known
}

/// What a pull's commands leave in the outbox. `Applied` moves `STATE.cmd` (no
/// answer; a card error leaves it, and the command may be applied again after a power cut, which
/// the plan's own checks make harmless). `Done` writes the batch's lines in one sync and then the
/// state that names the batch done, the second step last: a cut between them leaves the results
/// line and a batch that is applied again at the next pull, its results sent once more. An outbox
/// the card does not have is left alone.
fn command_step<V: Vfs>(
    outbox: &mut Outbox,
    vfs: &mut V,
    command: &CommandStore,
    epoch: Epoch,
) -> Option<OutletEvent> {
    if !outbox.exists() {
        return None;
    }
    match command {
        CommandStore::Applied { batch, index } => {
            let _ = outbox.update_state(vfs, |state| state.command_applied(batch, *index));
            None
        }
        CommandStore::Done { batch, lines, done } => {
            outbox.append(vfs, lines, Marks::default(), epoch).ok()?;
            if *done {
                outbox
                    .update_state(vfs, |state| state.batch_done(batch))
                    .ok()?;
            }
            Some(OutletEvent::Settled {
                waiting: outbox.waiting(),
                blocked: outbox.state().is_blocked(),
            })
        }
    }
}

/// The page's Clear and a changed URL or token. An outbox the card does not
/// have is left alone: nothing is written for it. A card error leaves the outbox as it was; the
/// status that answers says so.
fn clear<V: Vfs>(outbox: &mut Outbox, vfs: &mut V, all: bool, problem: bool) {
    if !outbox.exists() {
        return;
    }
    if all {
        let _ = outbox.clear(vfs);
    }
    if problem && outbox.state().is_blocked() {
        let _ = outbox.update_state(vfs, |state| state.clear_problem());
    }
}

fn status(outbox: &Outbox) -> OutletEvent {
    OutletEvent::Status {
        waiting: outbox.waiting(),
        blocked: outbox.state().is_blocked(),
        note: outbox.state().note(),
    }
}

fn built(outbox: &Outbox, request: Option<Request>) -> OutletEvent {
    OutletEvent::Built {
        request,
        waiting: outbox.waiting(),
        blocked: outbox.state().is_blocked(),
    }
}

fn built_audio(outbox: &Outbox, audio: Option<AudioRequest>) -> OutletEvent {
    OutletEvent::BuiltAudio {
        audio,
        waiting: outbox.waiting(),
        blocked: outbox.state().is_blocked(),
    }
}

/// The next audio request: the oldest entry that may go, with its `meta`
/// part. Nothing is built while a problem is kept. An entry whose recording is not on the card
/// any more is taken out and the next one looked at (the deleting `Withdraw` normally does that
/// first). The entry stays in the outbox, in `flight`, until `Settle` says it was delivered:
/// a failure builds it again, whole.
fn build_audio<V: Vfs>(
    outbox: &mut Outbox,
    lib: &mut Library<V>,
    device: &str,
    epoch: Epoch,
) -> OutletEvent {
    outbox.flight = None;
    if outbox.state().is_blocked() {
        return built_audio(outbox, None);
    }
    while let Some(item) = outbox.next_audio() {
        let Some(id) = item.memo().and_then(RecordingId::new) else {
            return OutletEvent::BuildFailed;
        };
        let Some(found) = lib.find(id) else {
            let gone = |other: &nota_core::outlet::index::Item| other.n() == item.n();
            if !matches!(outbox.discard(lib.vfs_mut(), gone), Ok(count) if count > 0) {
                return OutletEvent::BuildFailed;
            }
            continue;
        };
        let length_s = u32::try_from(found.length_secs()).unwrap_or(u32::MAX);
        let Ok(meta) = outbox.audio_meta(lib.vfs_mut(), &item, device, epoch, length_s) else {
            return OutletEvent::BuildFailed;
        };
        outbox.flight = Some(Flight {
            ns: vec![item.n()],
            ..Flight::default()
        });
        let audio = AudioRequest {
            id,
            meta: Body::new(meta),
        };
        return built_audio(outbox, Some(audio));
    }
    built_audio(outbox, None)
}

/// The next request. A problem stops the deliveries: nothing is built while one is
/// kept. A batch whose lines turn out to hold no event is taken out of the outbox and the next
/// one is built.
fn build<V: Vfs>(
    outbox: &mut Outbox,
    vfs: &mut V,
    ask: Ask,
    device: &str,
    sent: UnixSecs,
    epoch: Epoch,
) -> OutletEvent {
    outbox.flight = None;
    if outbox.state().is_blocked() {
        return built(outbox, None);
    }
    let pull = match ask {
        Ask::Pull => {
            let body = Body::new(outbox.pull_request(device, sent));
            outbox.flight = Some(Flight {
                pull: true,
                ..Flight::default()
            });
            let request = Request {
                body,
                events: 0,
                pull: true,
            };
            return built(outbox, Some(request));
        }
        Ask::Delivery { pull } => pull,
        // the `app` builds the test's request itself: nothing to read from the card
        Ask::Test => return built(outbox, None),
        Ask::Audio => return built_audio(outbox, None),
    };
    loop {
        let delivery = Delivery {
            device,
            sent,
            pull,
            epoch,
        };
        match outbox.build_next(vfs, &delivery) {
            Err(_) => return OutletEvent::BuildFailed,
            Ok(None) => return built(outbox, None),
            Ok(Some(b)) if b.is_empty() => {
                let gone = |item: &nota_core::outlet::index::Item| b.left_out.contains(&item.n());
                if !matches!(outbox.discard(vfs, gone), Ok(count) if count > 0) {
                    return OutletEvent::BuildFailed;
                }
            }
            Ok(Some(b)) => {
                let events = u32::try_from(b.events()).unwrap_or(u32::MAX);
                outbox.flight = Some(Flight {
                    ns: b.carried.iter().chain(&b.left_out).copied().collect(),
                    gap: b.gap,
                    pull: b.pull,
                });
                let request = Request {
                    body: Body::new(b.body),
                    events,
                    pull: b.pull,
                };
                return built(outbox, Some(request));
            }
        }
    }
}

/// The answer to the request just built: a delivery's lines leave the outbox
/// and the gap is cleared; the last delivery's class is kept; a problem stops the deliveries; a
/// pull that was answered is noted. A failed pull or audio request that is only to be tried again
/// changes nothing.
fn settle_answer<V: Vfs>(
    outbox: &mut Outbox,
    vfs: &mut V,
    settle: &Settle,
    at: UnixSecs,
) -> Option<OutletEvent> {
    if settle.sent == Sent::Test {
        return settle_test(outbox, vfs, settle, at);
    }
    let flight = outbox.flight.take().unwrap_or_default();
    let status = settle.status;
    let done = match (settle.sent, settle.class) {
        (Sent::Delivery, Class::Delivered) => outbox
            .delivered(vfs, &flight.ns, at, flight.gap)
            .map(|_| ())
            .and_then(|()| {
                let pulled = flight.pull;
                outbox.update_state(vfs, |state| {
                    if pulled {
                        state.pulled(at);
                    }
                })
            }),
        (Sent::Delivery, class) => {
            outbox.update_state(vfs, |state| state.delivery_result(at, class, status))
        }
        (Sent::Pull, Class::Delivered) => outbox.update_state(vfs, |state| state.pulled(at)),
        // the audio arrived: its entry leaves the outbox (a switch turned off meanwhile has
        // dropped it already: nothing is left to remove)
        (Sent::Audio(_), Class::Delivered) => {
            outbox.delivered(vfs, &flight.ns, at, false).map(|_| ())
        }
        (Sent::Pull | Sent::Audio(_), Class::Problem(problem)) => {
            outbox.update_state(vfs, |state| state.problem_found(at, problem, status))
        }
        // a request to try again changes nothing
        (Sent::Pull | Sent::Audio(_), _) | (Sent::Test, _) => Ok(()),
    };
    done.ok()?;
    Some(OutletEvent::Settled {
        waiting: outbox.waiting(),
        blocked: outbox.state().is_blocked(),
    })
}

/// The page's test: never a delivery, so the request in flight (if any)
/// stays. A pass lifts an outlet problem, a problem replaces it, a try-again changes nothing.
/// An outbox the card does not have is left alone (it holds no problem to lift).
fn settle_test<V: Vfs>(
    outbox: &mut Outbox,
    vfs: &mut V,
    settle: &Settle,
    at: UnixSecs,
) -> Option<OutletEvent> {
    let changes = match settle.class {
        Class::TryAgain => false,
        Class::Problem(_) => true,
        Class::Delivered => outbox.state().is_blocked(),
    };
    if outbox.exists() && changes {
        outbox
            .update_state(vfs, |state| {
                state.test_result(at, settle.class, settle.status);
            })
            .ok()?;
    }
    Some(OutletEvent::Settled {
        waiting: outbox.waiting(),
        blocked: outbox.state().is_blocked(),
    })
}

#[cfg(test)]
mod tests;
