// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's organising: results, organise states, the changes with
//! their undo, the answer recordings the list hides, and the numbers of the status. A test puts
//! a memo's result in with [`FakeBackend::set_result`]; the rules of *organise*, *organise all*
//! and *undo* are the application's (`app/edit.rs`), kept small.
//!
//! Setters: `set_result`, `set_org_state`, `set_answer_recording`, `set_item_edited`, `set_org_report`.

use std::collections::{BTreeMap, BTreeSet};

use nota_core::agenda::model::ChangeId;
use nota_core::normalise;
use nota_core::organise::queue::{OrgState, PerState};
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Class;
use nota_core::transcribe::state::MemoState;
use nota_core::web::WebReply;

use super::{FakeBackend, State};
use crate::backend::{
    MemoFilter, MemoOrg, MemoResult, NextReminder, OrgDone, OrgFailure, OrgStatus, RowOrg,
};

/// What a fake device knows of the organising.
#[derive(Debug)]
pub(super) struct OrgFake {
    /// `ORGANISE`: on by default, as on the device.
    on: bool,
    states: BTreeMap<RecordingId, OrgState>,
    /// Why a queued memo will be tried again.
    retry: BTreeMap<RecordingId, Class>,
    results: BTreeMap<RecordingId, MemoResult>,
    /// Recordings that are the answer to a question: not memos.
    answers: BTreeSet<RecordingId>,
    /// Changes whose item was edited since (an undo asks first).
    edited: BTreeSet<ChangeId>,
    /// The undos that reached the device: the change and `anyway`.
    undos: Vec<(ChangeId, bool)>,
    last_done: Option<OrgDone>,
    last_failure: Option<OrgFailure>,
    questions: u32,
    reminder: NextReminder,
    /// Forces the answer of *organise*, *organise all* and *undo*; `None` = the rules.
    reply: Option<WebReply>,
}

impl Default for OrgFake {
    fn default() -> OrgFake {
        OrgFake {
            on: true,
            states: BTreeMap::new(),
            retry: BTreeMap::new(),
            results: BTreeMap::new(),
            answers: BTreeSet::new(),
            edited: BTreeSet::new(),
            undos: Vec::new(),
            last_done: None,
            last_failure: None,
            questions: 0,
            reminder: NextReminder::None,
            reply: None,
        }
    }
}

impl OrgFake {
    /// A tag or a project is renamed, merged (`to` = the target's name) or deleted (`to` = `None`):
    /// the results that name it by `key` follow, no name twice.
    pub(super) fn rename_in_results(&mut self, tags: bool, key: &str, to: Option<&str>) {
        for result in self.results.values_mut() {
            let names = if tags {
                &mut result.tags
            } else {
                &mut result.projects
            };
            let mut kept: Vec<String> = Vec::new();
            for name in names.iter() {
                let name = if normalise::key(name) == key {
                    match to {
                        Some(to) => to,
                        None => continue,
                    }
                } else {
                    name.as_str()
                };
                if !kept
                    .iter()
                    .any(|k| normalise::key(k) == normalise::key(name))
                {
                    kept.push(name.to_string());
                }
            }
            *names = kept;
        }
    }

    /// A memo is gone: its organising goes with it.
    pub(super) fn forget(&mut self, id: RecordingId) {
        self.states.remove(&id);
        self.results.remove(&id);
        self.answers.remove(&id);
    }

    /// Whether the recording is a memo (not the answer to a question).
    pub(super) fn is_memo(&self, id: RecordingId) -> bool {
        !self.answers.contains(&id)
    }

    pub(super) fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    fn state_of(&self, id: RecordingId) -> OrgState {
        self.states
            .get(&id)
            .copied()
            .unwrap_or(OrgState::NotOrganised)
    }

    fn matches(&self, id: RecordingId, filter: &MemoFilter) -> bool {
        let Some(result) = self.results.get(&id) else {
            return filter.is_empty();
        };
        let has = |names: &[String], wanted: &Option<String>| {
            wanted.as_ref().is_none_or(|wanted| {
                let wanted = normalise::key(wanted);
                names.iter().any(|name| normalise::key(name) == wanted)
            })
        };
        has(&result.tags, &filter.tag)
            && has(&result.projects, &filter.project)
            && filter.has_text(
                std::iter::once(result.title.as_str())
                    .chain(result.summary.iter().map(String::as_str))
                    .chain(result.tags.iter().map(String::as_str)),
            )
    }
}

impl State {
    /// The listed memos that match the filter, newest first.
    pub(super) fn filtered(&self, filter: &MemoFilter) -> Vec<RecordingId> {
        self.visible()
            .filter(|&id| self.org.matches(id, filter))
            .collect()
    }

    pub(super) fn row_org(&self, id: RecordingId) -> RowOrg {
        let state = self.org.state_of(id);
        let title = match (state, self.org.results.get(&id)) {
            (OrgState::Organised, Some(result)) => Some(result.title.clone()),
            _ => None,
        };
        RowOrg { title, state }
    }

    pub(super) fn memo_org(&self, id: RecordingId) -> Option<MemoOrg> {
        if !self.card || !self.has(id) || self.capturing == Some(id) || !self.org.is_memo(id) {
            return None;
        }
        let state = self.org.state_of(id);
        let result = (state == OrgState::Organised)
            .then(|| self.org.results.get(&id).cloned())
            .flatten();
        let retry = (state == OrgState::Queued)
            .then(|| self.org.retry.get(&id).copied())
            .flatten();
        Some(MemoOrg {
            state,
            result,
            retry,
        })
    }

    /// The listed memos that *organise all* would queue: a transcript, no organise state.
    fn waiting(&self) -> Vec<RecordingId> {
        self.visible()
            .filter(|&id| {
                self.org.state_of(id) == OrgState::NotOrganised
                    && self.memo_state(id) == MemoState::Done
            })
            .collect()
    }

    pub(super) fn org_status(&self) -> OrgStatus {
        let mut counts = PerState::default();
        for id in self.visible() {
            match self.org.state_of(id) {
                OrgState::Queued => counts.queued += 1,
                OrgState::Working => counts.working += 1,
                OrgState::Organised => counts.organised += 1,
                OrgState::Failed(_) => counts.failed += 1,
                OrgState::SetAside(_) => counts.set_aside += 1,
                OrgState::NotOrganised => {}
            }
        }
        OrgStatus {
            on: self.org.on,
            not_organised: u32::try_from(self.waiting().len()).unwrap_or(u32::MAX),
            counts,
            last_done: self.org.last_done.clone(),
            last_failure: self.org.last_failure,
            questions: self.org.questions,
            reminder: self.org.reminder,
        }
    }

    /// Whether the application would run organising: `ORGANISE` and `TRANSCRIBE` on, a key.
    fn organise_allowed(&self) -> bool {
        self.org.on && self.tx_on && self.key.is_some()
    }

    pub(super) fn organise(&mut self, id: RecordingId) -> WebReply {
        if let Some(reply) = self.org.reply {
            return reply;
        }
        if !self.has(id) || self.capturing == Some(id) || !self.org.is_memo(id) {
            return WebReply::AlreadyGone;
        }
        if !self.organise_allowed() {
            return WebReply::Failed;
        }
        match self.org.state_of(id) {
            OrgState::Queued | OrgState::Working => WebReply::Saved,
            OrgState::Organised => WebReply::Failed,
            OrgState::NotOrganised | OrgState::Failed(_) | OrgState::SetAside(_) => {
                if self.memo_state(id) != MemoState::Done {
                    return WebReply::Failed;
                }
                self.org.states.insert(id, OrgState::Queued);
                WebReply::Saved
            }
        }
    }

    pub(super) fn organise_all(&mut self, count: u32) -> WebReply {
        if let Some(reply) = self.org.reply {
            return reply;
        }
        let waiting = self.waiting();
        if !self.organise_allowed() || u32::try_from(waiting.len()) != Ok(count) {
            return WebReply::Failed;
        }
        for id in waiting {
            self.org.states.insert(id, OrgState::Queued);
        }
        WebReply::Saved
    }

    pub(super) fn undo(&mut self, change: ChangeId, anyway: bool) -> WebReply {
        self.org.undos.push((change, anyway));
        if let Some(reply) = self.org.reply {
            return reply;
        }
        let line = self
            .org
            .results
            .values_mut()
            .flat_map(|result| result.changes.iter_mut())
            .find(|line| line.id == change);
        let Some(line) = line else {
            return WebReply::AlreadyGone;
        };
        if line.undone {
            return WebReply::Saved;
        }
        if self.org.edited.contains(&change) && !anyway {
            return WebReply::ChangedSince;
        }
        line.undone = true;
        WebReply::Saved
    }
}

impl FakeBackend {
    /// `ORGANISE`; a new fake has it on.
    pub fn set_organise_on(&self, on: bool) {
        self.state().org.set_on(on);
    }

    pub fn organise_on(&self) -> bool {
        self.state().org.on
    }

    /// An organised memo with its result.
    pub fn set_result(&self, id: RecordingId, result: MemoResult) {
        let mut state = self.state();
        state.org.states.insert(id, OrgState::Organised);
        state.org.results.insert(id, result);
    }

    /// A memo's organise state without a result (*queued*, *working*, *failed*, or
    /// *not organised* to clear it).
    pub fn set_org_state(&self, id: RecordingId, org: OrgState) {
        let mut state = self.state();
        state.org.results.remove(&id);
        if org == OrgState::NotOrganised {
            state.org.states.remove(&id);
        } else {
            state.org.states.insert(id, org);
        }
    }

    /// A *queued* memo whose organising failed a try for `class`.
    pub fn set_org_retry(&self, id: RecordingId, class: Class) {
        let mut state = self.state();
        state.org.results.remove(&id);
        state.org.states.insert(id, OrgState::Queued);
        state.org.retry.insert(id, class);
    }

    pub fn org_state(&self, id: RecordingId) -> OrgState {
        self.state().org.state_of(id)
    }

    /// The recording is the answer to a question: not listed, not a memo, not deletable from the
    /// page; its audio can still be played.
    pub fn set_answer_recording(&self, id: RecordingId) {
        self.state().org.answers.insert(id);
    }

    /// The item of a change was edited after it: an undo asks first.
    pub fn set_item_edited(&self, change: ChangeId) {
        self.state().org.edited.insert(change);
    }

    /// Whether a change of a result is undone.
    pub fn is_undone(&self, change: ChangeId) -> bool {
        self.state()
            .org
            .results
            .values()
            .flat_map(|result| result.changes.iter())
            .any(|line| line.id == change && line.undone)
    }

    /// The undos that reached the device, in order: the change and whether `anyway` was set.
    pub fn undos(&self) -> Vec<(ChangeId, bool)> {
        self.state().org.undos.clone()
    }

    /// The rest of the status: the last organising and failure, the waiting questions and the next
    /// reminder.
    pub fn set_org_report(
        &self,
        last_done: Option<OrgDone>,
        last_failure: Option<OrgFailure>,
        questions: u32,
        reminder: NextReminder,
    ) {
        let org = &mut self.state().org;
        org.last_done = last_done;
        org.last_failure = last_failure;
        org.questions = questions;
        org.reminder = reminder;
    }

    /// Makes *organise*, *organise all* and *undo* answer this; `None` = the rules.
    pub fn set_org_reply(&self, reply: Option<WebReply>) {
        self.state().org.reply = reply;
    }

    /// The time of the clock now, for results made "now" in a test.
    pub fn now(&self) -> Option<UnixSecs> {
        self.state().clock
    }
}
