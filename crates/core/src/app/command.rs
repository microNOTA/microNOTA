// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The commands of a pull applied and reported.
//!
//! The machine hands over the batch of an answer to a request that asked for the pull
//! (`OutletOut::Commands`). [`App::command_batch`] checks it (`outlet::command::check`, with the
//! mark `STATE.cmd` the store told at the list load), settles what needs no agenda (a command at or
//! below the mark is `applied`, a malformed one `refused`) and queues the others in the edit queue
//! (`app/edit.rs`, one record in flight), each planned when it runs. A command is one journal record
//! with `src: outlet` and `cmd: "<batch>/<index>"`; **after `Appended`** the store moves `STATE.cmd`
//! up to it (`CommandStore::Applied`), so a power cut between two commands resumes without applying
//! the first again. When the last command is settled one `CommandStore::Done` writes the batch's
//! `command.result` line (a priority line, the head of the next delivery) with the `snapshot` of
//! every stale command's item, and sets `STATE.done_batch`, which the next request's `pull.after`
//! names. A batch with commands beyond `P_PULL_MAX` is reported but not marked done.
//!
//! A card that refuses a record gives the batch up: nothing is reported, the batch comes again, the
//! commands already applied resume. Nothing here prints a command's words.
//!
//! `command_batch` runs `check`, then `Job::Command` in the edit queue (`src: outlet` and `cmd`);
//! `command_applied` and `command_settled`; `CommandStore::{Applied, Done}` (the mark `STATE.cmd`, the
//! `command.result` line, `done_batch`) and `OutletEvent::Loaded.cmd`. The toast: `ToastKind::Pulled(n)` is raised by `command_finish` from `Run.applied`, not on
//! `Boot`, `Standby`, `Hello`, `Unsupported` or a recording; `Strings::toast_message`; `TaskDetail.reference`
//! and `EventDetail.reference` are shown read-only on the page's edit cards.

use super::{App, Effect, OutletStore, StoreCmd};
use crate::outlet::command::{check, deferred, Outcome, Step, Valid};
use crate::outlet::line::Entry;
use crate::outlet::wire::{cmd_id, CommandBatch, CommandOutcome, CommandResult, CommandResults};
use crate::time::UnixSecs;
use crate::view::ToastKind;

use super::CommandStore;

/// How one command ended.
pub(super) enum Settled {
    /// Its record is on the card.
    Applied,
    /// No record: unchanged, stale or refused.
    Outcome(Outcome),
}

/// The batch being applied: the results by position, the lines they bring, and what is open.
pub(super) struct Run {
    batch: String,
    results: Vec<(u32, CommandResult)>,
    lines: Vec<Entry>,
    /// Commands queued or in flight.
    open: u32,
    /// Commands whose record is on the card now (not the ones resumed after a power cut).
    applied: u32,
    /// The batch has commands beyond `P_PULL_MAX`: not marked done.
    deferred: bool,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Run({} results, {} open, deferred {})",
            self.results.len(),
            self.open,
            self.deferred
        )
    }
}

impl App {
    /// The commands of a pull (`OutletOut::Commands`). A batch that comes while another is being
    /// applied is dropped: it is sent again at the next pull.
    pub(super) fn command_batch(&mut self, batch: CommandBatch, fx: &mut Vec<Effect>) {
        if self.outlet_flow.run.is_some() {
            return;
        }
        let checked = check(&batch, &self.outlet_flow.ledger());
        let mut run = Run {
            batch: batch.batch.clone(),
            results: Vec::new(),
            lines: Vec::new(),
            open: 0,
            applied: 0,
            deferred: deferred(&batch) > 0,
        };
        let mut queued: Vec<(u32, Box<Valid>)> = Vec::new();
        for command in checked {
            match command.settled(&batch.batch) {
                Some(result) => run.results.push((command.index, result)),
                None => {
                    if let Step::Run(valid) = command.step {
                        queued.push((command.index, valid));
                    }
                }
            }
        }
        run.open = u32::try_from(queued.len()).unwrap_or(u32::MAX);
        let none = queued.is_empty();
        self.outlet_flow.run = Some(run);
        if none {
            return self.command_finish(fx);
        }
        self.queue_commands(&batch.batch, queued);
    }

    /// Command `index` has its record on the card (the hook of `Appended`): `STATE.cmd` moves up
    /// to it before anything else is done for it.
    pub(super) fn command_applied(&mut self, index: u32, fx: &mut Vec<Effect>) {
        let Some(batch) = self.outlet_flow.run.as_ref().map(|run| run.batch.clone()) else {
            return;
        };
        self.outlet_flow
            .with_ledger(|state| state.command_applied(&batch, index));
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Command(
            CommandStore::Applied { batch, index },
        ))));
        self.command_settled(index, Settled::Applied, fx);
    }

    /// Command `index` is settled: its word joins the results, a stale one queues the item's
    /// `snapshot`, and the last one finishes the batch.
    pub(super) fn command_settled(&mut self, index: u32, how: Settled, fx: &mut Vec<Effect>) {
        let Some(batch) = self.outlet_flow.run.as_ref().map(|run| run.batch.clone()) else {
            return;
        };
        let cmd = cmd_id(&batch, index);
        let snapshot = match &how {
            Settled::Outcome(Outcome::Stale(item)) => self.outlet_snapshot_line(*item, &cmd),
            _ => None,
        };
        let applied = matches!(how, Settled::Applied);
        let result = match how {
            Settled::Applied => CommandResult {
                cmd,
                outcome: CommandOutcome::Applied,
                class: None,
            },
            Settled::Outcome(outcome) => outcome.result(cmd),
        };
        let Some(run) = self.outlet_flow.run.as_mut() else {
            return;
        };
        run.applied += u32::from(applied);
        run.results.push((index, result));
        run.lines.extend(snapshot);
        run.open = run.open.saturating_sub(1);
        if run.open == 0 {
            self.command_finish(fx);
        }
    }

    /// The pull changed `applied` items: one toast names the count when the screen is on. Asleep, over a capture or on a screen that is going away nothing is shown, no
    /// frame is drawn and no wake is made for it.
    fn command_toast(&mut self, applied: u32, fx: &mut Vec<Effect>) {
        if applied == 0 || self.quiet_screen() {
            return;
        }
        self.show_toast(self.last_now, ToastKind::Pulled(applied), fx);
    }

    /// The batch is settled: the results and the snapshots go to the outbox in one write.
    fn command_finish(&mut self, fx: &mut Vec<Effect>) {
        let Some(mut run) = self.outlet_flow.run.take() else {
            return;
        };
        crate::sorted::by_key(&mut run.results, |(index, _)| *index);
        let results: Vec<CommandResult> = run.results.into_iter().map(|(_, r)| r).collect();
        let at = self.tx_clock(self.last_now).utc.unwrap_or(UnixSecs::new(0));
        let json = serde_json::to_string(&CommandResults::new(&run.batch, results));
        let mut lines = run.lines;
        lines.extend(json.ok().map(|json| Entry::results(at, json)));
        self.command_toast(run.applied, fx);
        let done = !run.deferred;
        if done {
            self.outlet_flow
                .with_ledger(|state| state.batch_done(&run.batch));
        }
        fx.push(Effect::Store(StoreCmd::Outlet(OutletStore::Command(
            CommandStore::Done {
                batch: run.batch,
                lines,
                done,
            },
        ))));
    }
}
