// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! **Send existing data** in the App.
//!
//! A run puts the past into the outbox in slices of [`SLICE`], one `Append` each, and starts the next
//! slice only when the store has answered the last one: the `app` thread is never busy long and the
//! outbox is never asked for more than it can take at once. First the memos on the card, oldest first
//! (one event each, [`memo_kind`]; the card is asked for what the `app` does not keep: start, length,
//! size and the transcript's size of 50 memos, `OutletStore::Known`), then the open tasks and the
//! events as `snapshot`s (from the agenda in memory, no card).
//!
//! The counts the confirmation names ([`App::outlet_existing`]) are made by the same rule as the lines
//! ([`Counts::tally`]), and the page sends the number it named: a run starts only when the count is
//! still the same (`ChangedSince` otherwise). With the audio box ticked every memo whose recording
//! is not over `P_OUT_AUDIO_MAX` also gets an audio entry (and, where its event is `memo.recorded`,
//! the entry is tied to that line as for a new recording; for any other event the entry names no
//! event). The cap `P_OUT_MAX` is the outbox's own: what does not fit pushes the oldest lines into
//! the gap.
//!
//! A run ends with its last slice, at a failed append, when `OUTLET` is turned off or the outbox is
//! cleared. It adds no timer and no wake: it advances on the store's answers.
//!
//! `App::outlet_existing()` gives the `View`; `WebEvent::OutletExisting { lines, audio }` starts the run:
//! `Known` from the `store`, one `Append` per slice, the next after `Written`.

use super::agenda::AgendaState;
use super::outlet::MemoView;
use super::{App, Effect, OutletStore, StoreCmd};
use crate::app::Known;
use crate::outlet::derive::{self, AudioPlan, Ctx, Memos};
use crate::outlet::existing::{memo_kind, next_slice, Counts, View, SLICE};
use crate::outlet::line::{Entry, Src};
use crate::outlet::wire::{EventKind, MemoFacts, OrganiseState, Source, TranscribeState};
use crate::time::{Millis, UnixSecs};
use crate::transcribe::state::MemoState;
use crate::web::{Ticket, WebReply};

/// A run under way.
#[derive(Debug)]
pub(super) struct Run {
    /// The audio box was ticked (and **send audio** is on while the lines are made).
    audio: bool,
    /// The moment every line of the run reports.
    at: UnixSecs,
    phase: Phase,
    /// The highest memo whose slice was asked for.
    after: u32,
    /// Items (tasks, then events) already cut into slices.
    skip: usize,
    waiting: Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Memos,
    Items,
}

/// What the run waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waiting {
    Nothing,
    /// The card's answer for a slice of memos.
    Known,
    /// The store's answer for an `Append`.
    Written,
}

/// A slice of memos' facts laid over what the `app` knows: the card's start and length, and the
/// transcript's size, for memos outside the list's cached rows.
struct SliceView<'a> {
    base: MemoView<'a>,
    known: &'a [Known],
}

impl SliceView<'_> {
    fn of(&self, memo: u32) -> Option<&Known> {
        self.known.iter().find(|k| k.id.number() == memo)
    }
}

impl Memos for SliceView<'_> {
    fn facts(&self, memo: u32) -> MemoFacts {
        let mut facts = self.base.facts(memo);
        if let Some(known) = self.of(memo) {
            facts.started = known.started;
            facts.length_s = Some(known.length_s);
        }
        facts
    }

    fn transcript_len(&self, memo: u32) -> Option<u32> {
        let known = self.of(memo).and_then(|k| k.text_len);
        known.or_else(|| self.base.transcript_len(memo))
    }
}

impl App {
    /// What the confirmation names, and whether a run can start (the page asks before it shows
    /// the question).
    pub fn outlet_existing(&self) -> View {
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return View {
                on: self.outlet.form.on,
                audio_on: self.outlet.form.audio,
                ..View::OFF
            };
        };
        let hidden = self.answer_recordings();
        let queue = self.tx.queue();
        let memos = self
            .list
            .ids()
            .iter()
            .filter(|id| hidden.binary_search(id).is_err())
            .map(|id| {
                (
                    agenda.memo(*id).is_some(),
                    queue.state(*id) == MemoState::Done,
                )
            });
        let open = agenda.tasks().filter(|t| !t.done).count();
        let counts = Counts::tally(
            self.outlet.form.switches,
            memos,
            u32::try_from(open).unwrap_or(u32::MAX),
            u32::try_from(agenda.events().count()).unwrap_or(u32::MAX),
        );
        let flow = &self.outlet_flow;
        let running = flow.existing.is_some();
        let clock = self.reminder_utc(self.last_now).is_some();
        View {
            on: self.outlet.form.on,
            ready: self.outlet.form.on && flow.marked() && self.card_ok && clock && !running,
            running,
            audio_on: self.outlet.form.audio,
            counts,
        }
    }

    /// The page's **Send existing data**: a run starts when the count it named is still the count; the answer is `Saved` once it is under way.
    pub(super) fn outlet_existing_asked(
        &mut self,
        now: Millis,
        ticket: Ticket,
        lines: u32,
        audio: bool,
        fx: &mut Vec<Effect>,
    ) {
        let view = self.outlet_existing();
        let at = self.reminder_utc(now);
        let reply = match at {
            Some(at) if view.ready && view.counts.lines() == lines => {
                self.outlet_flow.existing = Some(Run {
                    audio: audio && view.audio_on,
                    at,
                    phase: Phase::Memos,
                    after: 0,
                    skip: 0,
                    waiting: Waiting::Nothing,
                });
                WebReply::Saved
            }
            Some(_) if view.ready => WebReply::ChangedSince,
            _ => WebReply::Failed,
        };
        fx.push(Effect::WebReply(ticket, reply));
        if reply == WebReply::Saved {
            self.existing_step(fx);
        }
    }

    /// The run ends: the lines already in the outbox stay, nothing more is made.
    pub(super) fn existing_stop(&mut self) {
        self.outlet_flow.existing = None;
    }

    /// The store wrote the last slice (or a line of the session): the next slice follows.
    pub(super) fn existing_written(&mut self, fx: &mut Vec<Effect>) {
        if self
            .outlet_flow
            .existing
            .as_ref()
            .is_some_and(|run| run.waiting == Waiting::Written)
        {
            self.existing_step(fx);
        }
    }

    /// The card answered for a slice of memos: their lines, and the audio entries, go to the outbox.
    pub(super) fn existing_known(&mut self, known: Vec<Known>, fx: &mut Vec<Effect>) {
        let Some(mut run) = self.outlet_flow.existing.take() else {
            return;
        };
        if run.waiting != Waiting::Known {
            self.outlet_flow.existing = Some(run);
            return;
        }
        let lines = self.existing_memo_lines(&run, &known);
        run.waiting = Waiting::Nothing;
        self.outlet_flow.existing = Some(run);
        self.existing_send(lines, fx);
    }

    /// Hands the lines to the store, or goes on at once when a slice gave none.
    fn existing_send(&mut self, lines: Vec<Entry>, fx: &mut Vec<Effect>) {
        if lines.is_empty() {
            return self.existing_step(fx);
        }
        if let Some(run) = &mut self.outlet_flow.existing {
            run.waiting = Waiting::Written;
        }
        self.outlet_append(lines, None, None, fx);
    }

    /// The next piece of work: a slice of memos is asked of the card, or a slice of items is made;
    /// the run ends when both are used up.
    fn existing_step(&mut self, fx: &mut Vec<Effect>) {
        loop {
            let Some(mut run) = self.outlet_flow.existing.take() else {
                return;
            };
            match run.phase {
                Phase::Memos => {
                    let mut hidden = self.answer_recordings();
                    hidden.sort_unstable();
                    let ids = next_slice(self.list.ids(), run.after, &hidden);
                    let Some(last) = ids.last() else {
                        run.phase = Phase::Items;
                        self.outlet_flow.existing = Some(run);
                        continue;
                    };
                    run.after = last.number();
                    run.waiting = Waiting::Known;
                    self.outlet_flow.existing = Some(run);
                    fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Known(ids))));
                    return;
                }
                Phase::Items => {
                    let Some(lines) = self.existing_item_lines(&run) else {
                        // the run is over: the status shows the gap the cap may have made
                        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Status)));
                        return;
                    };
                    run.skip += SLICE;
                    run.waiting = Waiting::Nothing;
                    self.outlet_flow.existing = Some(run);
                    if lines.is_empty() {
                        continue;
                    }
                    return self.existing_send(lines, fx);
                }
            }
        }
    }

    /// One slice of the open tasks, then the events, as `snapshot` lines; `None` when there is
    /// none left (the run is over).
    fn existing_item_lines(&self, run: &Run) -> Option<Vec<Entry>> {
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return None;
        };
        let total = agenda.tasks().filter(|t| !t.done).count() + agenda.events().count();
        if run.skip >= total {
            return None;
        }
        let view = MemoView {
            app: self,
            agenda: Some(agenda),
        };
        let ctx = self.outlet_ctx(&view);
        let lines = derive::snapshot(&ctx, run.at, agenda, run.skip, SLICE)
            .into_iter()
            .filter_map(|draft| derive::entry(draft, Src::None))
            .collect();
        Some(lines)
    }

    /// The lines of one slice of memos, in the order the card gave them.
    fn existing_memo_lines(&self, run: &Run, known: &[Known]) -> Vec<Entry> {
        let AgendaState::Loaded(agenda) = &self.agenda else {
            return Vec::new();
        };
        let view = SliceView {
            base: MemoView {
                app: self,
                agenda: Some(agenda),
            },
            known,
        };
        let ctx = Ctx {
            audio: run.audio && self.outlet.form.audio,
            ..self.outlet_ctx(&view)
        };
        let mut lines = Vec::new();
        for item in known {
            let memo = item.id.number();
            let facts = view.facts(memo);
            let organised = facts.states.organise == OrganiseState::Organised;
            let transcribed = facts.states.transcribe == TranscribeState::Done;
            let kind = memo_kind(organised, transcribed);
            let draft = match kind {
                EventKind::MemoOrganised => {
                    derive::memo_organised(&ctx, run.at, Source::Device, agenda, memo)
                }
                EventKind::MemoTranscribed => {
                    derive::memo_transcribed(&ctx, run.at, memo, facts, item.text_len.unwrap_or(0))
                }
                _ => derive::memo_recorded(&ctx, run.at, memo, facts),
            };
            lines.extend(draft.and_then(|draft| derive::entry(draft, Src::None)));
            if ctx.audio_plan(Some(item.length_s)) == AudioPlan::Send {
                let size = u32::try_from(item.bytes).unwrap_or(u32::MAX);
                lines.push(Entry::audio(memo, None, size, run.at));
            }
        }
        lines
    }
}
