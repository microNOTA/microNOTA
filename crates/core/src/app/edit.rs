// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Edits, undo, drop, `YES`, organise and the delete of an organised memo inside the application.
//!
//! Every request becomes a [`Job`] in one queue and runs when the agenda is in memory. A job that
//! changes the agenda is planned by `agenda::edit` against the agenda as it is *then*, sent as one
//! journal record (`agenda_commit`, one record in flight) and answered **after `Appended`**: "saved"
//! means on the card. What must follow a record (the memo's open copy, the answer
//! recordings of the questions it ended, the questions whose subject it deleted, the recording's own
//! delete) follows `Appended` and never comes before it.
//!
//! **Deleting a memo that has a result** goes through the journal first (`memo.delete`, with the answer
//! to the second question as `keep_items`) and deletes the files when the card has the record: a power
//! cut in between leaves a memo that is still listed and a result that is gone, never a result without
//! its memo's delete being recorded. A memo the index does not list as organised is deleted at once, as
//! before. A delete whose second question was not asked (the agenda was not in memory) keeps the items
//! when there are some: nothing a user made is destroyed unasked.
//!
//! Nothing here prints a title, a name or a question: jobs and edits print ids only.
//!
//! `on_edit_page` takes `WebEvent::{Edit, Undo, DropQuestion, Yes, QuestionPick, OrganiseAll, DeleteMemo}` and
//! `organise_again` is the organising half of `ProcessAgain` (`app/back.rs`); the device calls `edit_task_done`, `undo_change`, `drop_question`, `yes_question`.
//! `edit_settle` runs at the end of every event once the agenda is loaded; the answer
//! (`WebReply::Saved`) is sent from `edit_appended`; `delete_files` follows a `memo.delete` record.
//! The device asks the second delete question (`DialogKind::DeleteItems`: YES / NO keeps / A long
//! leaves); the page answers `HasItems` and then takes `DeleteMemo{keep_items}`. Tests:
//! `app/tests/edit.rs`, `crates/sim/tests/app_edits.rs`.

use std::collections::VecDeque;
use std::sync::Arc;

use super::agenda::CommitError;
use super::command::Settled;
use super::connect::Sent;
use super::page::Deleter;
use super::types::AgendaStore;
use super::{AgendaState, App, Effect, StoreCmd};
use crate::agenda::edit::{
    self, memo_items, plan_delete_memo, plan_drop, plan_edit, plan_pick, plan_reread,
    plan_reread_undo, plan_undo, plan_yes, Edit, Env, MemoItems, Planned, Rejected,
};
use crate::agenda::journal::{command_ref, Op, Src};
use crate::agenda::model::{Agenda, ChangeId, Error, EventId, ProjectId, QuestionId, TaskId};
use crate::agenda::question::Why;
use crate::data::import::{ImportSettings, MergePlan};
use crate::organise::queue::{OrgKind, OrgState, StateFile};
use crate::outlet::command::{applied_refusal, plan as plan_command, Outcome, Valid};
use crate::outlet::undo::{self, Draft, Line};
use crate::outlet::wire::{cmd_id, RefusalClass};
use crate::recording::RecordingId;
use crate::settings::ZoneName;
use crate::time::{Millis, UnixSecs};
use crate::web::{Ticket, WebEvent, WebReply};

/// One request; `who` is the page's ticket, `None` for the device itself.
#[derive(Debug, Clone)]
pub(super) enum Job {
    Edit {
        who: Option<Ticket>,
        edit: Box<Edit>,
    },
    Undo {
        who: Option<Ticket>,
        change: ChangeId,
        anyway: bool,
    },
    Drop {
        who: Option<Ticket>,
        question: QuestionId,
        why: Why,
    },
    Yes {
        who: Option<Ticket>,
        question: QuestionId,
    },
    /// The page's pick of one of the small hours' two days.
    Pick {
        who: Option<Ticket>,
        question: QuestionId,
        n: u8,
    },
    /// The delete of a memo whose result the index lists. `keep` is the answer to the second question
    /// (`None`: not asked); `ask` makes the page's first request answer `HasItems` instead.
    DeleteMemo {
        id: RecordingId,
        who: Deleter,
        keep: Option<bool>,
        ask: bool,
    },
    Organise {
        ticket: Ticket,
        id: RecordingId,
    },
    OrganiseAll {
        ticket: Ticket,
        count: u32,
    },
    /// The first zone was saved: the items still ahead are re-read in it.
    ZoneReread {
        zone: ZoneName,
    },
    /// The page's undo of that re-read.
    ZoneUndo {
        ticket: Ticket,
    },
    /// One command of a pull, checked: planned when it runs, against the
    /// agenda as it is then, and made `src: outlet` with `cmd: "<batch>/<index>"`.
    Command {
        batch: String,
        index: u32,
        valid: Box<Valid>,
    },
    /// The page's Undo of a command's change: the edit is built from the line when it
    /// runs, against the agenda as it is then.
    OutletUndo {
        ticket: Ticket,
        line: Box<Line>,
        anyway: bool,
    },
    /// A data file's plan: the `import` record, then the file's settings when asked.
    Import {
        who: Option<Ticket>,
        plan: Arc<MergePlan>,
        settings: bool,
    },
    /// The batch of a read at the front of `ConnFlow.runs`, item by item.
    Remote,
}

impl Job {
    fn who(&self) -> Option<Ticket> {
        match self {
            Job::Edit { who, .. }
            | Job::Undo { who, .. }
            | Job::Drop { who, .. }
            | Job::Yes { who, .. }
            | Job::Pick { who, .. }
            | Job::Import { who, .. } => *who,
            Job::Organise { ticket, .. }
            | Job::OrganiseAll { ticket, .. }
            | Job::OutletUndo { ticket, .. }
            | Job::ZoneUndo { ticket } => Some(*ticket),
            Job::ZoneReread { .. } | Job::Command { .. } | Job::Remote => None,
            Job::DeleteMemo { who, .. } => match who {
                Deleter::Page(ticket, _) => Some(*ticket),
                Deleter::Device | Deleter::Quiet => None,
            },
        }
    }

    /// Whether the record deletes items, so questions about them may have lost their subject (a
    /// `YES` may be the answer to a delete).
    fn deletes_items(&self) -> bool {
        matches!(
            self,
            Job::Edit { edit, .. }
                if matches!(
                    **edit,
                    Edit::TaskDelete { .. } | Edit::EventDelete { .. } | Edit::ChangeSeries { .. }
                )
        ) || matches!(self, Job::Yes { .. })
    }
}

/// The record on its way to the card and what follows it.
#[derive(Debug)]
struct Inflight {
    seq: u64,
    who: Option<Ticket>,
    memos: Vec<RecordingId>,
    answers: Vec<RecordingId>,
    sweep: bool,
    /// A memo delete: the files go once the record is on the card.
    delete: Option<(RecordingId, Deleter)>,
    /// A zone record: the id the storage then holds (`None` after the undo).
    zre: Option<Option<u32>>,
    /// A command's record: its place in the batch.
    command: Option<u32>,
    /// The line a command's record leaves for the page's undo, with the command's id.
    undo: Option<(Draft, String)>,
    /// An import's settings, applied once the card has the record.
    import: Option<Box<ImportSettings>>,
    /// The page's undo of this change: the line is marked undone once the record is on the card.
    undone: Option<u32>,
    /// A connector's record: what it did and the undo line it leaves.
    conn: Option<Sent>,
    /// The number of the task, event or project the record makes; the page's answer says it.
    made: Option<u32>,
}

/// What the application keeps for edits.
#[derive(Debug, Default)]
pub(super) struct EditFlow {
    jobs: VecDeque<Job>,
    inflight: Option<Inflight>,
    /// The answer to the second delete question of the device's delete in progress.
    keep: Option<bool>,
}

pub(super) enum Step {
    Done,
    Wait,
}

/// The number of the task, event or project a record makes (one the agenda does not hold yet).
fn made_by(agenda: &Agenda, op: &Op) -> Option<u32> {
    match op {
        Op::TaskSet { task } => TaskId::new(task.id)
            .filter(|id| agenda.task(*id).is_none())
            .map(|_| task.id),
        Op::EventSet { event } => EventId::new(event.id)
            .filter(|id| agenda.event(*id).is_none())
            .map(|_| event.id),
        Op::ProjectSet { project } => ProjectId::new(project.id)
            .filter(|id| agenda.project(*id).is_none())
            .map(|_| project.id),
        _ => None,
    }
}

fn reply_of(rejected: Rejected) -> WebReply {
    match rejected {
        Rejected::Invalid(reason) => WebReply::Invalid(reason),
        Rejected::Gone => WebReply::AlreadyGone,
        Rejected::ChangedSince => WebReply::ChangedSince,
        Rejected::Unchanged => WebReply::Saved,
        Rejected::Refused(Error::Full(_)) => WebReply::Full,
        Rejected::NotOffered | Rejected::Refused(_) | Rejected::Cap(_) => WebReply::Failed,
    }
}

impl App {
    // --- the device's calls ----------------------------------------------------------------

    /// Marks a task done or open from the Tasks screen. `Err` says why
    /// nothing will change; `Ok` means the record is queued and the agenda changes when the card has it.
    pub fn edit_task_done(&mut self, id: TaskId, done: bool) -> Result<(), Rejected> {
        let seen = self
            .agenda()
            .and_then(|agenda| agenda.task(id))
            .map(|task| task.changed)
            .ok_or(Rejected::Gone)?;
        let edit = Box::new(Edit::TaskDone { id, seen, done });
        self.edit_device(Job::Edit { who: None, edit })
    }

    /// Undo of a change. `Err(ChangedSince)` is the device's cue for
    /// `Changed since. Undo anyway?`; ask again with `anyway`. A deleted item is `Gone`.
    pub fn undo_change(&mut self, change: ChangeId, anyway: bool) -> Result<(), Rejected> {
        self.edit_device(Job::Undo {
            who: None,
            change,
            anyway,
        })
    }

    /// The `DROP` dialog's YES.
    pub fn drop_question(&mut self, question: QuestionId) -> Result<(), Rejected> {
        let why = Why::Dropped;
        self.edit_device(Job::Drop {
            who: None,
            question,
            why,
        })
    }

    /// `YES` on a question with one candidate.
    pub fn yes_question(&mut self, question: QuestionId) -> Result<(), Rejected> {
        self.edit_device(Job::Yes {
            who: None,
            question,
        })
    }

    /// Checks the request against the agenda in memory (when it is) and queues it.
    fn edit_device(&mut self, job: Job) -> Result<(), Rejected> {
        if let AgendaState::Loaded(_) = self.agenda {
            self.edit_plan(&job, self.last_now)?;
        }
        self.edit_flow.jobs.push_back(job);
        self.want_agenda();
        Ok(())
    }

    // --- the page's requests ---------------------------------------------------------------

    /// The organising half of the page's process again: the memo's transcript is
    /// done, so the job runs once the agenda is in memory and answers `ticket`.
    pub(super) fn organise_again(&mut self, ticket: Ticket, id: RecordingId) {
        self.edit_flow.jobs.push_back(Job::Organise { ticket, id });
        self.want_agenda();
    }

    /// The requests of the page that change the agenda or the organise queue.
    pub(super) fn on_edit_page(&mut self, now: Millis, event: WebEvent, fx: &mut Vec<Effect>) {
        let job = match event {
            WebEvent::Edit { ticket, edit } => Job::Edit {
                who: Some(ticket),
                edit,
            },
            WebEvent::Undo {
                ticket,
                change,
                anyway,
            } => Job::Undo {
                who: Some(ticket),
                change,
                anyway,
            },
            WebEvent::DropQuestion { ticket, question } => Job::Drop {
                who: Some(ticket),
                question,
                why: Why::Dropped,
            },
            WebEvent::Yes { ticket, question } => Job::Yes {
                who: Some(ticket),
                question,
            },
            WebEvent::QuestionPick {
                ticket,
                question,
                n,
            } => Job::Pick {
                who: Some(ticket),
                question,
                n,
            },
            WebEvent::ZoneUndo { ticket } => Job::ZoneUndo { ticket },
            WebEvent::OrganiseAll { ticket, count } => Job::OrganiseAll { ticket, count },
            WebEvent::DeleteMemo {
                ticket,
                id,
                keep_items,
            } => return self.page_delete(now, ticket, id, Some(keep_items), fx),
            _ => return,
        };
        self.edit_flow.jobs.push_back(job);
        self.want_agenda();
    }

    // --- the delete of a memo --------------------------------------------------------------

    /// Whether the memo has a result the delete must record: from the agenda when it is in memory,
    /// else from the index (an index that is missing says no; the agenda that loads later holds an
    /// orphan result at worst).
    fn memo_has_result(&self, id: RecordingId) -> bool {
        match &self.agenda {
            AgendaState::Loaded(agenda) => agenda.memo(id).is_some(),
            AgendaState::Index(index) | AgendaState::Loading(index) => index
                .as_ref()
                .is_some_and(|index| index.memos().iter().any(|m| m.memo == id.number())),
        }
    }

    /// The tasks and events the memo made, when the agenda says so (the second question).
    pub(super) fn delete_items_of(&self, id: RecordingId) -> Option<MemoItems> {
        let agenda = self.agenda()?;
        agenda.memo(id)?;
        Some(memo_items(agenda, id)).filter(|items| !items.is_empty())
    }

    /// The device answered the second question (or the memo has no items).
    pub(super) fn set_delete_keep(&mut self, keep: Option<bool>) {
        self.edit_flow.keep = keep;
    }

    /// Deletes the recording's files the way `who` asked; a memo with a result goes through the
    /// journal first.
    pub(super) fn delete_files(
        &mut self,
        id: RecordingId,
        who: Deleter,
        keep: Option<bool>,
        fx: &mut Vec<Effect>,
    ) {
        if !self.memo_has_result(id) {
            return self.delete_unorganised(id, who, fx);
        }
        let ask = matches!(who, Deleter::Page(..)) && keep.is_none();
        self.edit_flow
            .jobs
            .push_back(Job::DeleteMemo { id, who, keep, ask });
        self.want_agenda();
    }

    /// The device's delete takes the answer to its second question once.
    pub(super) fn take_delete_keep(&mut self) -> Option<bool> {
        self.edit_flow.keep.take()
    }

    /// A delete that no journal record reports: the outlet's `memo.deleted` goes to the outbox
    /// before the file is removed.
    fn delete_unorganised(&mut self, id: RecordingId, who: Deleter, fx: &mut Vec<Effect>) {
        self.outlet_memo_deleting(id, who, fx);
        self.delete_recording(id, who, fx);
    }

    pub(super) fn delete_recording(&mut self, id: RecordingId, who: Deleter, fx: &mut Vec<Effect>) {
        self.store_deletes.push_back(who);
        if who == Deleter::Quiet {
            // an answer recording leaves no organise state behind
            fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::ClearOrg(id))));
        }
        self.tx_deleted(id, fx);
        fx.push(Effect::Store(StoreCmd::Delete(id)));
    }

    /// Whether a delete of the memo is queued or waits for its record.
    pub(super) fn edit_deleting(&self, id: RecordingId) -> bool {
        let queued = self
            .edit_flow
            .jobs
            .iter()
            .any(|job| matches!(job, Job::DeleteMemo { id: held, .. } if *held == id));
        let sent = self
            .edit_flow
            .inflight
            .as_ref()
            .and_then(|f| f.delete)
            .is_some_and(|(held, _)| held == id);
        queued || sent
    }

    // --- the queue -------------------------------------------------------------------------

    /// Runs at the end of every event: the jobs that can run now.
    pub(super) fn edit_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        while self.edit_step(now, fx) {}
    }

    /// Runs the front job; `true` when it is finished and the next may run.
    fn edit_step(&mut self, now: Millis, fx: &mut Vec<Effect>) -> bool {
        let Some(job) = self.edit_flow.jobs.front().cloned() else {
            return false;
        };
        if !matches!(self.agenda, AgendaState::Loaded(_)) {
            if self.card_ok && self.agenda_books.failure.is_none() {
                self.want_agenda();
                return false;
            }
            self.edit_flow.jobs.pop_front();
            self.edit_unavailable(job, fx);
            return true;
        }
        let step = match &job {
            Job::Organise { ticket, id } => {
                let reply = self.page_organise(now, *id, fx);
                fx.push(Effect::WebReply(*ticket, reply));
                Step::Done
            }
            Job::OrganiseAll { ticket, count } => {
                let reply = self.page_organise_all(now, *count, fx);
                fx.push(Effect::WebReply(*ticket, reply));
                Step::Done
            }
            Job::DeleteMemo { id, who, keep, ask } => {
                self.run_delete_memo(now, *id, *who, *keep, *ask, fx)
            }
            Job::ZoneReread { .. } | Job::ZoneUndo { .. } => self.run_zone(now, &job, fx),
            Job::Command { .. } => self.run_command(now, &job, fx),
            Job::OutletUndo { .. } => self.run_outlet_undo(now, &job, fx),
            Job::Import { .. } => self.run_import(now, &job, fx),
            Job::Remote => self.run_remote(now, fx),
            _ => self.run_record(now, &job, fx),
        };
        match step {
            Step::Done => {
                self.edit_flow.jobs.pop_front();
                true
            }
            Step::Wait => false,
        }
    }

    /// The agenda cannot be had (no card, a failed load): the job is answered as failed; a delete
    /// goes on without its record.
    fn edit_unavailable(&mut self, job: Job, fx: &mut Vec<Effect>) {
        match job {
            Job::DeleteMemo { id, who, .. } => self.delete_recording(id, who, fx),
            Job::Command { .. } => self.edit_abort_commands(),
            Job::Remote => self.conn_give_up(),
            other => {
                if let Some(ticket) = other.who() {
                    fx.push(Effect::WebReply(ticket, WebReply::Failed));
                }
            }
        }
    }

    fn edit_env(&self, now: Millis) -> Env<'static> {
        Env {
            now: self.tx_clock(now).utc,
            zone: self.zone_name,
        }
    }

    fn edit_plan(&self, job: &Job, now: Millis) -> Result<Planned, Rejected> {
        let agenda = self.agenda().ok_or(Rejected::Gone)?;
        let env = self.edit_env(now);
        match job {
            Job::Edit { edit, .. } => plan_edit(agenda, edit, &env),
            Job::Undo { change, anyway, .. } => plan_undo(agenda, *change, *anyway, &env),
            Job::Drop { question, why, .. } => plan_drop(agenda, *question, *why, &env),
            Job::Yes { question, .. } => plan_yes(agenda, *question, &env),
            Job::Pick { question, n, .. } => plan_pick(agenda, *question, *n, &env),
            Job::DeleteMemo { .. }
            | Job::Organise { .. }
            | Job::OrganiseAll { .. }
            | Job::ZoneReread { .. }
            | Job::ZoneUndo { .. }
            | Job::OutletUndo { .. }
            | Job::Import { .. }
            | Job::Remote
            | Job::Command { .. } => Err(Rejected::Gone),
        }
    }

    fn run_record(&mut self, now: Millis, job: &Job, fx: &mut Vec<Effect>) -> Step {
        let planned = match self.edit_plan(job, now) {
            Ok(planned) => planned,
            Err(rejected) => {
                if let Some(ticket) = job.who() {
                    fx.push(Effect::WebReply(ticket, reply_of(rejected)));
                }
                return Step::Done;
            }
        };
        self.send_planned(planned, job.who(), job.deletes_items(), None, None, fx)
    }

    /// The batch of a read waits in the queue for the agenda.
    pub(super) fn queue_remote(&mut self) {
        self.edit_flow.jobs.push_back(Job::Remote);
        self.want_agenda();
    }

    pub(super) fn queue_import(&mut self, job: Job) {
        self.edit_flow.jobs.push_back(job);
        self.want_agenda();
    }

    /// The plan of a data file as its one record: refused as changed when
    /// the agenda has moved since the plan was made; a plan that changes no row only applies the
    /// settings. The settings follow `Appended`.
    fn run_import(&mut self, now: Millis, job: &Job, fx: &mut Vec<Effect>) -> Step {
        let Job::Import {
            who,
            plan,
            settings,
        } = job
        else {
            return Step::Done;
        };
        if plan.seq() != self.agenda_seq() {
            if let Some(ticket) = who {
                fx.push(Effect::WebReply(*ticket, WebReply::ChangedSince));
            }
            return Step::Done;
        }
        if !plan.changes_agenda() {
            if *settings {
                self.import_settings(now, plan.settings(), fx);
            }
            if let Some(ticket) = who {
                fx.push(Effect::WebReply(*ticket, WebReply::Saved));
            }
            return Step::Done;
        }
        let planned = Planned {
            op: plan.op().clone(),
            at: self.edit_env(now).now.unwrap_or(UnixSecs::new(0)),
            memos: Vec::new(),
            answers: Vec::new(),
        };
        let step = self.send_planned(planned, *who, false, None, None, fx);
        if let (Step::Done, Some(sent)) = (&step, self.edit_flow.inflight.as_mut()) {
            sent.import = settings.then(|| Box::new(plan.settings().clone()));
        }
        step
    }

    /// The commands of a pull wait in the queue for the agenda.
    pub(super) fn queue_commands(&mut self, batch: &str, commands: Vec<(u32, Box<Valid>)>) {
        for (index, valid) in commands {
            self.edit_flow.jobs.push_back(Job::Command {
                batch: batch.to_owned(),
                index,
                valid,
            });
        }
        self.want_agenda();
    }

    /// The batch is given up (the card refused a record, the agenda cannot be had): its other
    /// commands leave the queue and nothing is reported, so the batch comes again at the next pull
    /// and the commands already applied resume (`STATE.cmd`).
    fn edit_abort_commands(&mut self) {
        self.edit_flow
            .jobs
            .retain(|job| !matches!(job, Job::Command { .. }));
        self.outlet_flow.run = None;
    }

    /// One command, planned against the agenda as it is now and sent as one
    /// record; a command that changes nothing or is refused is settled without one.
    fn run_command(&mut self, now: Millis, job: &Job, fx: &mut Vec<Effect>) -> Step {
        let Job::Command {
            batch,
            index,
            valid,
        } = job
        else {
            return Step::Done;
        };
        let env = self.edit_env(now);
        let Some(agenda) = self.agenda() else {
            self.edit_abort_commands();
            return Step::Done;
        };
        let planned = plan_command(agenda, valid, &env).and_then(|edit| {
            plan_edit(agenda, &edit, &env)
                .map(|planned| (planned, edit))
                .map_err(|why| applied_refusal(agenda, valid, why))
        });
        match planned {
            Err(outcome) => {
                self.command_settled(*index, Settled::Outcome(outcome), fx);
                Step::Done
            }
            Ok((planned, edit)) => {
                let sweep = matches!(edit, Edit::TaskDelete { .. } | Edit::EventDelete { .. });
                let draft = Draft::of(agenda, valid.op, &planned);
                let step = self.send_planned(planned, None, sweep, None, Some((batch, *index)), fx);
                if let (Step::Done, Some(sent)) = (&step, self.edit_flow.inflight.as_mut()) {
                    if sent.command == Some(*index) {
                        sent.undo = draft.map(|draft| (draft, cmd_id(batch, *index)));
                    }
                }
                step
            }
        }
    }

    /// Whether a record is on its way to the card: a batch of a read sends its next item after `Appended`.
    pub(super) fn edit_busy(&self) -> bool {
        self.edit_flow.inflight.is_some()
    }

    /// Sends a connector's record (`src: connector`); `Busy` while another is in flight.
    pub(super) fn edit_send_connector(
        &mut self,
        op: Op,
        at: UnixSecs,
        sent: Sent,
        fx: &mut Vec<Effect>,
    ) -> Result<(), CommitError> {
        let seq = self.agenda_commit_cmd(at, Src::Connector, None, op, fx)?;
        self.edit_flow.inflight = Some(Inflight {
            seq,
            who: None,
            memos: Vec::new(),
            answers: Vec::new(),
            sweep: sent.deletes(),
            delete: None,
            zre: None,
            command: None,
            undo: None,
            undone: None,
            import: None,
            conn: Some(sent),
            made: None,
        });
        Ok(())
    }

    /// The batch of a read is given up: its job leaves the queue (the one in flight, if it was the last, is gone already).
    pub(super) fn edit_drop_remote(&mut self) {
        if let Some(at) = self
            .edit_flow
            .jobs
            .iter()
            .position(|job| matches!(job, Job::Remote))
        {
            self.edit_flow.jobs.remove(at);
        }
    }

    /// The page's undo of a command's change, queued from the line the store read.
    pub(super) fn queue_outlet_undo(&mut self, ticket: Ticket, line: Box<Line>, anyway: bool) {
        self.edit_flow.jobs.push_back(Job::OutletUndo {
            ticket,
            line,
            anyway,
        });
        self.want_agenda();
    }

    /// Whether an undo of change `n` is queued or waits for its record.
    pub(super) fn edit_undoing(&self, n: u32) -> bool {
        let queued = self
            .edit_flow
            .jobs
            .iter()
            .any(|job| matches!(job, Job::OutletUndo { line, .. } if line.n == n));
        let sent = self
            .edit_flow
            .inflight
            .as_ref()
            .is_some_and(|f| f.undone == Some(n));
        queued || sent
    }

    /// The undo as a page edit: the before-row as the form with `seen` = the stamp the command gave
    /// (a create is deleted); an item changed since answers `ChangedSince` (`Undo anyway?`).
    fn run_outlet_undo(&mut self, now: Millis, job: &Job, fx: &mut Vec<Effect>) -> Step {
        let Job::OutletUndo {
            ticket,
            line,
            anyway,
        } = job
        else {
            return Step::Done;
        };
        let env = self.edit_env(now);
        let planned = self.agenda().ok_or(Rejected::Gone).and_then(|agenda| {
            let edit = undo::edit(agenda, line, *anyway)?;
            plan_edit(agenda, &edit, &env).map(|planned| (planned, edit))
        });
        match planned {
            Err(rejected) => {
                fx.push(Effect::WebReply(*ticket, reply_of(rejected)));
                Step::Done
            }
            Ok((planned, edit)) => {
                let sweep = matches!(edit, Edit::TaskDelete { .. } | Edit::EventDelete { .. });
                let step = self.send_planned(planned, Some(*ticket), sweep, None, None, fx);
                if let (Step::Done, Some(sent)) = (&step, self.edit_flow.inflight.as_mut()) {
                    if sent.who == Some(*ticket) && sent.undone.is_none() {
                        sent.undone = Some(line.n);
                    }
                }
                step
            }
        }
    }

    fn send_planned(
        &mut self,
        planned: Planned,
        who: Option<Ticket>,
        sweep: bool,
        delete: Option<(RecordingId, Deleter)>,
        command: Option<(&str, u32)>,
        fx: &mut Vec<Effect>,
    ) -> Step {
        let (src, cmd) = match command {
            Some((batch, index)) => (Src::Outlet, Some(command_ref(batch, index))),
            None if who.is_some() => (Src::Page, None),
            None => (Src::Device, None),
        };
        let made = self
            .agenda()
            .and_then(|agenda| made_by(agenda, &planned.op));
        match self.agenda_commit_cmd(planned.at, src, cmd, planned.op, fx) {
            Ok(seq) => {
                self.edit_flow.inflight = Some(Inflight {
                    seq,
                    who,
                    memos: planned.memos,
                    answers: planned.answers,
                    sweep,
                    delete,
                    zre: None,
                    command: command.map(|(_, index)| index),
                    undo: None,
                    undone: None,
                    import: None,
                    conn: None,
                    made,
                });
                Step::Done
            }
            Err(CommitError::Busy) => Step::Wait,
            Err(refused) if command.is_some() => {
                let class = if refused.is_full() {
                    RefusalClass::Limit
                } else {
                    RefusalClass::Invalid
                };
                if let Some((_, index)) = command {
                    self.command_settled(index, Settled::Outcome(Outcome::Refused(class)), fx);
                }
                Step::Done
            }
            Err(refused) => {
                let reply = if refused.is_full() {
                    WebReply::Full
                } else {
                    WebReply::Failed
                };
                self.edit_failed(who, delete, reply, fx);
                Step::Done
            }
        }
    }

    /// The re-read of the first zone, or its undo: one record. Nothing to move, or
    /// nothing left to put back, is no record; an undo that finds nothing forgets the offer.
    fn run_zone(&mut self, now: Millis, job: &Job, fx: &mut Vec<Effect>) -> Step {
        let Some(at) = self.tx_clock(now).utc else {
            if let Some(ticket) = job.who() {
                fx.push(Effect::WebReply(ticket, WebReply::Failed));
            }
            return Step::Done;
        };
        let planned = self.agenda().and_then(|agenda| match job {
            Job::ZoneReread { zone } => plan_reread(agenda, zone.as_str(), &zone.rule(), at),
            Job::ZoneUndo { .. } => {
                let (zone, id) = self.saved_zone.zip(self.zone_reread)?;
                plan_reread_undo(agenda, zone.as_str(), id, at)
            }
            _ => None,
        });
        let Some(planned) = planned else {
            if matches!(job, Job::ZoneUndo { .. }) {
                if self.zone_reread.is_some() {
                    self.zone_persist(None, fx);
                }
                if let Some(ticket) = job.who() {
                    fx.push(Effect::WebReply(ticket, WebReply::AlreadyGone));
                }
            }
            return Step::Done;
        };
        let id = match &planned.op {
            Op::ZoneReread { id, .. } => Some(*id),
            _ => None,
        };
        let step = self.send_planned(planned, job.who(), false, None, None, fx);
        if let (Step::Done, Some(sent)) = (&step, self.edit_flow.inflight.as_mut()) {
            sent.zre = Some(id);
        }
        step
    }

    /// The first zone was saved: the re-read waits in the queue for the agenda.
    pub(super) fn queue_zone_reread(&mut self, zone: ZoneName) {
        self.edit_flow.jobs.push_back(Job::ZoneReread { zone });
        self.want_agenda();
    }

    fn run_delete_memo(
        &mut self,
        now: Millis,
        id: RecordingId,
        who: Deleter,
        keep: Option<bool>,
        ask: bool,
        fx: &mut Vec<Effect>,
    ) -> Step {
        let Some(items) = self
            .agenda()
            .and_then(|agenda| agenda.memo(id).map(|_| memo_items(agenda, id)))
        else {
            self.delete_unorganised(id, who, fx);
            return Step::Done;
        };
        if let (true, false, Deleter::Page(ticket, _)) = (ask, items.is_empty(), who) {
            fx.push(Effect::WebReply(
                ticket,
                WebReply::HasItems {
                    tasks: items.tasks,
                    events: items.events,
                },
            ));
            return Step::Done;
        }
        let keep_items = keep.unwrap_or(!items.is_empty());
        let env = self.edit_env(now);
        let planned = self
            .agenda()
            .ok_or(Rejected::Gone)
            .and_then(|agenda| plan_delete_memo(agenda, id, keep_items, &env));
        match planned {
            Ok(planned) => {
                let ticket = if let Deleter::Page(ticket, _) = who {
                    Some(ticket)
                } else {
                    None
                };
                self.send_planned(planned, ticket, !keep_items, Some((id, who)), None, fx)
            }
            Err(_) => {
                self.delete_unorganised(id, who, fx);
                Step::Done
            }
        }
    }

    // --- after the card ---------------------------------------------------------------------

    /// The record is on the card and applied (the hook of `Appended`).
    pub(super) fn edit_appended(&mut self, now: Millis, seq: u64, fx: &mut Vec<Effect>) {
        if self.edit_flow.inflight.as_ref().map(|f| f.seq) != Some(seq) {
            return;
        }
        let Some(done) = self.edit_flow.inflight.take() else {
            return;
        };
        if self.agenda_seq() < seq {
            if done.command.is_some() {
                self.edit_abort_commands();
            }
            if done.conn.is_some() {
                self.conn_abort();
            }
            return self.edit_failed(done.who, done.delete, WebReply::Failed, fx);
        }
        for memo in &done.memos {
            self.agenda_write_result(*memo, fx);
        }
        for answer in done.answers {
            self.delete_recording(answer, Deleter::Quiet, fx);
        }
        if done.sweep {
            self.edit_sweep();
        }
        if let Some(id) = done.zre {
            self.zone_persist(id, fx);
        }
        if let Some((draft, cmd)) = done.undo {
            self.undo_added(draft, &cmd, fx);
        }
        if let Some(index) = done.command {
            self.command_applied(index, fx);
        }
        if let Some(n) = done.undone {
            self.undo_done(n, fx);
        }
        if let Some(sent) = done.conn {
            self.conn_appended(sent, fx);
        }
        if let Some(settings) = done.import {
            self.import_settings(now, &settings, fx);
        }
        match done.delete {
            Some((id, who)) => self.delete_recording(id, who, fx),
            None => {
                if let Some(ticket) = done.who {
                    let reply = done.made.map_or(WebReply::Saved, WebReply::SavedAs);
                    fx.push(Effect::WebReply(ticket, reply));
                }
            }
        }
        self.edit_redraw(now, fx);
    }

    /// The card refused the record (the hook of `AgendaFailed(Append)`).
    pub(super) fn edit_append_failed(&mut self, fx: &mut Vec<Effect>) {
        if let Some(done) = self.edit_flow.inflight.take() {
            if done.command.is_some() {
                self.edit_abort_commands();
            }
            if done.conn.is_some() {
                self.conn_abort();
            }
            self.edit_failed(done.who, done.delete, WebReply::Failed, fx);
        }
    }

    fn edit_failed(
        &mut self,
        who: Option<Ticket>,
        delete: Option<(RecordingId, Deleter)>,
        reply: WebReply,
        fx: &mut Vec<Effect>,
    ) {
        if let Some(ticket) = who {
            fx.push(Effect::WebReply(ticket, reply));
        }
        if let Some((_, Deleter::Device)) = delete {
            self.delete_aborted(self.last_now, fx);
        }
    }

    /// Questions whose subject the record deleted are dropped with a note, each as its own
    /// record, before the other jobs.
    pub(super) fn edit_sweep(&mut self) {
        let Some(agenda) = self.agenda() else {
            return;
        };
        let orphans = edit::orphans(agenda);
        for question in orphans {
            let queued = self
                .edit_flow
                .jobs
                .iter()
                .any(|job| matches!(job, Job::Drop { question: q, .. } if *q == question));
            if !queued {
                self.edit_flow.jobs.push_front(Job::Drop {
                    who: None,
                    question,
                    why: Why::ItemDeleted,
                });
            }
        }
    }

    /// An edit reaches the screens that list the agenda within `P_WEB_SYNC`: the memo list here,
    /// the agenda's own screens in `nav_settle` (`app/agenda_nav.rs`), and the Home counts follow
    /// the index (rewritten with every record).
    fn edit_redraw(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.shows_list() {
            self.render_if_ready(now, fx);
        }
    }

    // --- organise ----------------------------------------------------------------------------

    pub(super) fn has_transcript(&self, id: RecordingId) -> bool {
        self.agenda_books
            .entries
            .iter()
            .any(|entry| entry.id == id && entry.has_transcript)
    }

    pub(super) fn organise_allowed(&self) -> bool {
        self.organise && self.tx_cfg.transcribe && self.tx_cfg.key_set
    }

    /// The organising half of the page's **process again**: a not organised,
    /// failed or set aside memo with a transcript joins the queue (a set aside one is `put_back`); an
    /// organised memo offers nothing new.
    fn page_organise(&mut self, now: Millis, id: RecordingId, fx: &mut Vec<Effect>) -> WebReply {
        if !self.list.contains(id) {
            return WebReply::AlreadyGone;
        }
        if !self.organise_allowed() {
            return WebReply::Failed;
        }
        match self.org.state(id) {
            OrgState::Queued | OrgState::Working => WebReply::Saved,
            OrgState::Organised => WebReply::Failed,
            OrgState::NotOrganised | OrgState::Failed(_) | OrgState::SetAside(_) => {
                if !self.has_transcript(id) {
                    return WebReply::Failed;
                }
                if matches!(self.org.state(id), OrgState::SetAside(_)) {
                    return self.org_put_back(now, id, fx);
                }
                self.org_queue_up(now, &[id], fx);
                WebReply::Saved
            }
        }
    }

    /// **Organise all not yet organised**: when the count the confirmation named is
    /// another now, nothing is queued.
    fn page_organise_all(&mut self, now: Millis, count: u32, fx: &mut Vec<Effect>) -> WebReply {
        let waiting: Vec<RecordingId> = self
            .list
            .ids()
            .iter()
            .copied()
            .filter(|id| {
                self.org.kind(*id) == OrgKind::Memo
                    && self.org.state(*id) == OrgState::NotOrganised
                    && self.has_transcript(*id)
            })
            .collect();
        if !self.organise_allowed() || u32::try_from(waiting.len()) != Ok(count) {
            return WebReply::Failed;
        }
        self.org_queue_up(now, &waiting, fx);
        WebReply::Saved
    }

    fn org_queue_up(&mut self, now: Millis, ids: &[RecordingId], fx: &mut Vec<Effect>) {
        self.org_enqueue(now, ids, fx);
        if !ids.is_empty() {
            self.tx_trigger(now, self.tx_resume_kind(), fx);
        }
    }

    /// The memos join the organise queue (a recording already there keeps its kind) and the session's
    /// hold is told; no session is asked for.
    pub(super) fn org_enqueue(&mut self, now: Millis, ids: &[RecordingId], fx: &mut Vec<Effect>) {
        let at = self.tx_clock(now).utc;
        for &id in ids {
            if let Some(stored) = self.org.enqueue(id, OrgKind::Memo) {
                self.org_patch(id, StateFile::Queued, true);
                fx.push(Effect::Store(StoreCmd::Agenda(AgendaStore::MarkOrg {
                    id,
                    state: stored,
                    at,
                })));
            }
        }
        if !ids.is_empty() {
            self.org_hold_now(now, fx);
        }
    }
}
