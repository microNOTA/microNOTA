// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's calendar: a real agenda in memory. A page edit goes
//! through the application's own rules (`agenda::edit::plan_edit`, then the journal's `apply`),
//! so the fake refuses what the device refuses (an invalid field, a stale stamp, a deleted event)
//! and shows the weeks with the device's Calendar rule. A test puts an event in with
//! [`FakeBackend::add_event`] and plays "edited by voice meanwhile" with
//! [`FakeBackend::touch_event`].
//!
//! Also `set_edit_reply` and `edit_count`.

use std::fmt;

use nota_core::agenda::edit::{plan_edit, Edit, Env, EventForm, Rejected};
use nota_core::agenda::journal::{apply, Record, Src};
use nota_core::agenda::model::{Agenda, Error, EventId};
use nota_core::date::CivilDate;
use nota_core::params::K_WEB_ROWS;
use nota_core::settings::ZoneName;

use super::{FakeBackend, State};
use crate::backend::{
    BackendError, EditOutcome, EventDetail, IsoWeek, MonthView, WeekView, YearMonth,
};

/// What a fake device knows of the agenda.
pub(super) struct CalFake {
    agenda: Agenda,
    seq: u64,
    /// The edits that reached the device, in order.
    edits: Vec<Edit>,
    /// Forces the answer of every edit; `None` = the rules.
    reply: Option<EditOutcome>,
}

impl Default for CalFake {
    fn default() -> CalFake {
        CalFake {
            agenda: Agenda::new(),
            seq: 0,
            edits: Vec::new(),
            reply: None,
        }
    }
}

impl fmt::Debug for CalFake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalFake")
            .field("seq", &self.seq)
            .field("edits", &self.edits.len())
            .finish_non_exhaustive()
    }
}

impl State {
    pub(super) fn week(&self, week: IsoWeek) -> Result<WeekView, BackendError> {
        if !self.card {
            return Err(BackendError::NoCard);
        }
        let mut view = WeekView::build(&self.cal.agenda, week, K_WEB_ROWS);
        view.due = self.due_in(week);
        Ok(view)
    }

    pub(super) fn month(&self, month: YearMonth) -> Result<MonthView, BackendError> {
        if !self.card {
            return Err(BackendError::NoCard);
        }
        Ok(MonthView::build(&self.cal.agenda, month, K_WEB_ROWS))
    }

    pub(super) fn calendar_events(
        &self,
        from: CivilDate,
        to: CivilDate,
    ) -> Result<Vec<EventDetail>, BackendError> {
        if !self.card {
            return Err(BackendError::NoCard);
        }
        Ok(EventDetail::in_range(&self.cal.agenda, from, to))
    }

    pub(super) fn event(&self, id: EventId) -> Result<Option<EventDetail>, BackendError> {
        if !self.card {
            return Err(BackendError::NoCard);
        }
        Ok(self
            .cal
            .agenda
            .event(id)
            .map(|event| EventDetail::of(&self.cal.agenda, event)))
    }

    /// An edit of the agenda: planned by the application's rules and applied when it plans.
    pub(super) fn edit_agenda(&mut self, edit: Edit) -> EditOutcome {
        self.cal.edits.push(edit.clone());
        if let Some(reply) = self.cal.reply {
            return reply;
        }
        if !self.card {
            return EditOutcome::Failed;
        }
        let env = Env {
            now: self.clock,
            zone: self.zone.map_or("UTC", ZoneName::as_str),
        };
        match plan_edit(&self.cal.agenda, &edit, &env) {
            Ok(planned) => {
                let record = Record {
                    src: Some(Src::Page),
                    cmd: None,
                    seq: self.cal.seq + 1,
                    at: planned.at.get(),
                    op: planned.op,
                };
                if apply(&mut self.cal.agenda, &record).is_err() {
                    return EditOutcome::Failed;
                }
                self.cal.seq = record.seq;
                EditOutcome::Saved
            }
            Err(Rejected::Invalid(reason)) => EditOutcome::Invalid(reason),
            Err(Rejected::Gone) => EditOutcome::Gone,
            Err(Rejected::ChangedSince) => EditOutcome::ChangedSince,
            Err(Rejected::Unchanged) => EditOutcome::Saved,
            Err(Rejected::Refused(Error::Full(_))) => EditOutcome::Full,
            Err(Rejected::NotOffered | Rejected::Refused(_) | Rejected::Cap(_)) => {
                EditOutcome::Failed
            }
        }
    }
}

impl FakeBackend {
    /// An event of the agenda, as if made on the page; `None` when the application refuses it.
    pub fn add_event(&self, form: EventForm) -> Option<EventId> {
        let mut state = self.state();
        let first = state.cal.agenda.next_ids().event;
        match state.edit(Edit::NewEvent(form)) {
            EditOutcome::Saved => EventId::new(first),
            _ => None,
        }
    }

    /// An event that carries n8n's external reference `reference`, made as a
    /// pull's `create` makes it.
    pub fn add_event_with_reference(&self, form: EventForm, reference: &str) -> Option<EventId> {
        let mut state = self.state();
        let first = state.cal.agenda.next_ids().event;
        let edit = Edit::Referenced {
            edit: Box::new(Edit::NewEvent(form)),
            reference: reference.to_owned(),
        };
        match state.edit(edit) {
            EditOutcome::Saved => EventId::new(first),
            _ => None,
        }
    }

    /// The event as the agenda holds it.
    pub fn event_detail(&self, id: EventId) -> Option<EventDetail> {
        self.state().event(id).ok().flatten()
    }

    /// The event was edited by voice, on the device or in another tab: its stamp rises and
    /// nothing else changes.
    pub fn touch_event(&self, id: EventId) {
        let mut state = self.state();
        let Ok(Some(detail)) = state.event(id) else {
            return;
        };
        let edit = Edit::Event {
            id,
            seen: detail.changed,
            form: detail.form,
        };
        let outcome = state.edit(edit);
        debug_assert_eq!(outcome, EditOutcome::Saved);
        state.cal.edits.pop();
    }

    /// How many events the agenda holds.
    pub fn event_count(&self) -> usize {
        self.state().cal.agenda.events().count()
    }

    /// How many edits reached the device (a refused request must not).
    pub fn edit_count(&self) -> usize {
        self.state().cal.edits.len()
    }

    /// Makes every edit answer this; `None` = the rules.
    pub fn set_edit_reply(&self, reply: Option<EditOutcome>) {
        self.state().cal.reply = reply;
    }
}
