// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts and links of the edit card: the card's own
//! words, and the one link shape every entry uses, `<section>?…&edit=<id>`. Part of [`super`]
//! (re-exported there): the literal test of `pages/mod.rs` reads the files of `pages/` and
//! leaves this directory to the string table.
//!
//! The entry links: `CalView::{link, edit_link}`, `task_edit_link`, `task_card_link`, `event_card_link`, `project_card_link`, `tag_card_link`, `question_card_link`, `Q_EDIT`.

use nota_core::agenda::model::{EventId, ProjectId, QuestionId, TagId, TaskId};

use crate::backend::{IsoWeek, YearMonth};

/// The card's close button, its name for a screen reader, and the question before it closes with
/// something typed.
pub const CARD_CLOSE: &str = "Close";
pub const CARD_LABEL: &str = "Edit entry";
pub const CARD_UNSAVED: &str = "Discard what you typed?";

/// The query key of a link that opens an entry's card.
pub const Q_EDIT: &str = "edit";

/// The view of the calendar a link leads back to: the card opens over it and closes to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalView {
    Week(IsoWeek),
    Month(YearMonth),
    /// No view named: this week, or the event's own week for a card.
    Default,
}

impl CalView {
    /// `/calendar?week=2026-W43`, the view without a card.
    pub fn link(self) -> String {
        match self {
            CalView::Week(week) => format!("/calendar?week={}", week.code()),
            CalView::Month(month) => format!("/calendar?month={}", month.code()),
            CalView::Default => "/calendar".to_string(),
        }
    }

    /// `/calendar?week=2026-W43&edit=7`: the view with the event's card open.
    pub fn edit_link(self, id: EventId) -> String {
        let link = self.link();
        let joiner = if link.contains('?') { '&' } else { '?' };
        format!("{link}{joiner}{Q_EDIT}={}", id.get())
    }
}

/// `/tasks?page=2&edit=5`: the list page, the filter kept, with the task's card open.
pub fn task_edit_link(list: &str, id: TaskId) -> String {
    format!("{list}&{Q_EDIT}={}", id.get())
}

/// `/tasks?edit=5`: the task's card over the default list (from a page that is not the list).
pub fn task_card_link(id: TaskId) -> String {
    format!("/tasks?{Q_EDIT}={}", id.get())
}

/// `/event?edit=…` is not a page: an event's card from outside the calendar opens over the
/// event's own week.
pub fn event_card_link(id: EventId) -> String {
    CalView::Default.edit_link(id)
}

/// `/projects?edit=2`.
pub fn project_card_link(id: ProjectId) -> String {
    format!("/projects?{Q_EDIT}={}", id.get())
}

/// `/tags?edit=3`.
pub fn tag_card_link(id: TagId) -> String {
    format!("/tags?{Q_EDIT}={}", id.get())
}

/// `/questions?edit=4`.
pub fn question_card_link(id: QuestionId) -> String {
    format!("/questions?{Q_EDIT}={}", id.get())
}
