// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's outlet: the settings the page saves, the token (kept so a
//! test can search every page for it), the outbox's count and status note a test puts in, and
//! the order of what reached the device (a changed URL empties the outbox before it is saved).
//!
//! Hooks: `set_outbox`, `outlet_ops`, `outlet_token_text`, `set_outlet_clear_reply`.

use nota_core::outlet::existing::View as ExistingView;
use nota_core::outlet::sendtest::SendTest;
use nota_core::outlet::settings::{OutletForm, OutletSettings};
use nota_core::outlet::state::{status_of, Note};
use nota_core::outlet::undo::Head;
use nota_core::settings::{Secret, SettingsChange};
use nota_core::web::WebReply;

use super::{FakeBackend, State};
use crate::backend::OutletView;

/// What reached the fake's outlet, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutletOp {
    /// A save of the group.
    Saved(OutletForm),
    TokenSet,
    TokenRemoved,
    Cleared,
    /// **Send test** was pressed.
    Tested,
    /// **Send existing data** was confirmed with this count, and the audio box as given.
    SentExisting {
        lines: u32,
        audio: bool,
    },
    /// **Undo** of change `n` was done; `anyway` as the post gave it.
    Undid {
        n: u32,
        anyway: bool,
    },
}

/// What a fake device knows of the outlet.
#[derive(Debug)]
pub(super) struct OutletFake {
    settings: OutletSettings,
    token: Option<Secret<String>>,
    waiting: u32,
    note: Note,
    ops: Vec<OutletOp>,
    /// Forces the answer of a clear.
    clear_reply: Option<WebReply>,
    test: SendTest,
    /// Forces the answer of a test.
    test_reply: Option<WebReply>,
    /// What **Send existing data** would put in, and the answer to it when forced.
    existing: ExistingView,
    existing_reply: Option<WebReply>,
    /// The changes the page lists (oldest first) and the answer to an undo when forced.
    changes: Vec<Head>,
    undo_reply: Option<WebReply>,
}

impl Default for OutletFake {
    fn default() -> OutletFake {
        OutletFake {
            settings: OutletSettings::DEFAULT,
            token: None,
            waiting: 0,
            note: Note::None,
            ops: Vec::new(),
            clear_reply: None,
            test: SendTest::Idle,
            test_reply: None,
            existing: ExistingView::OFF,
            existing_reply: None,
            changes: Vec::new(),
            undo_reply: None,
        }
    }
}

impl State {
    /// An outlet change as the application takes it, including the rule that a changed URL or
    /// token forgets an outlet problem.
    pub(super) fn outlet_change(&mut self, change: SettingsChange) {
        let outlet = &mut self.outlet;
        let forgets_problem = match change {
            SettingsChange::Outlet(form) => {
                let moved = outlet.settings.form.url != form.url;
                outlet.settings.form = form.clone();
                outlet.ops.push(OutletOp::Saved(form));
                moved
            }
            SettingsChange::SetOutletToken(token) => {
                outlet.token = Some(token);
                outlet.settings.token_set = true;
                outlet.ops.push(OutletOp::TokenSet);
                true
            }
            SettingsChange::RemoveOutletToken => {
                outlet.token = None;
                outlet.settings.token_set = false;
                outlet.ops.push(OutletOp::TokenRemoved);
                true
            }
            _ => false,
        };
        if forgets_problem && matches!(outlet.note, Note::Problem(_)) {
            outlet.note = Note::None;
        }
    }
}

impl FakeBackend {
    /// The outbox holds `waiting` lines and the status shows `note`.
    pub fn set_outbox(&self, waiting: u32, note: Note) {
        let mut state = self.state();
        state.outlet.waiting = waiting;
        state.outlet.note = note;
    }

    /// The settings as saved (no token).
    pub fn outlet_settings(&self) -> OutletSettings {
        self.state().outlet.settings.clone()
    }

    /// The token as saved: the text a test must never find in a page.
    pub fn outlet_token_text(&self) -> Option<String> {
        let state = self.state();
        state.outlet.token.as_ref().map(|t| t.expose().clone())
    }

    /// What reached the outlet, oldest first.
    pub fn outlet_ops(&self) -> Vec<OutletOp> {
        self.state().outlet.ops.clone()
    }

    /// Forces the answer of the next clears.
    pub fn set_outlet_clear_reply(&self, reply: Option<WebReply>) {
        self.state().outlet.clear_reply = reply;
    }

    /// Where the test stands (a test puts the result the device would keep).
    pub fn set_outlet_test(&self, test: SendTest) {
        self.state().outlet.test = test;
    }

    /// Forces the answer of the next tests.
    pub fn set_outlet_test_reply(&self, reply: Option<WebReply>) {
        self.state().outlet.test_reply = reply;
    }

    /// What **Send existing data** would put into the outbox (the counts of the confirmation).
    pub fn set_outlet_existing(&self, view: ExistingView) {
        self.state().outlet.existing = view;
    }

    /// Forces the answer of the next **Send existing data**.
    pub fn set_outlet_existing_reply(&self, reply: Option<WebReply>) {
        self.state().outlet.existing_reply = reply;
    }

    /// The changes n8n made, oldest first (the page lists them newest first).
    pub fn set_outlet_changes(&self, changes: Vec<Head>) {
        self.state().outlet.changes = changes;
    }

    /// Forces the answer of the next undos.
    pub fn set_outlet_undo_reply(&self, reply: Option<WebReply>) {
        self.state().outlet.undo_reply = reply;
    }

    pub(super) fn outlet_view(&self) -> OutletView {
        let state = self.state();
        let outlet = &state.outlet;
        OutletView {
            settings: outlet.settings.clone(),
            status: status_of(outlet.settings.form.on, outlet.waiting, outlet.note),
            waiting: outlet.waiting,
            test: outlet.test,
            changes: outlet.changes.iter().rev().cloned().collect(),
        }
    }

    pub(super) fn outlet_cleared(&self) -> WebReply {
        let mut state = self.state();
        if let Some(reply) = state.outlet.clear_reply {
            return reply;
        }
        state.outlet.waiting = 0;
        if matches!(state.outlet.note, Note::Gap(_)) {
            state.outlet.note = Note::None;
        }
        state.outlet.ops.push(OutletOp::Cleared);
        WebReply::Saved
    }
}

impl FakeBackend {
    pub(super) fn outlet_tested(&self) -> WebReply {
        let mut state = self.state();
        let reply = state.outlet.test_reply.unwrap_or(WebReply::Saved);
        if reply == WebReply::Saved {
            state.outlet.test = SendTest::Waiting;
            state.outlet.ops.push(OutletOp::Tested);
        }
        reply
    }
}

impl FakeBackend {
    pub(super) fn outlet_existing_view(&self) -> ExistingView {
        self.state().outlet.existing
    }

    /// The device refuses a count that is not the one it has (`ChangedSince`), as the real one.
    pub(super) fn outlet_existing_sent(&self, lines: u32, audio: bool) -> WebReply {
        let mut state = self.state();
        let outlet = &mut state.outlet;
        let reply = outlet.existing_reply.unwrap_or_else(|| {
            if !outlet.existing.ready {
                WebReply::Failed
            } else if outlet.existing.counts.lines() != lines {
                WebReply::ChangedSince
            } else {
                WebReply::Saved
            }
        });
        if reply == WebReply::Saved {
            outlet.ops.push(OutletOp::SentExisting { lines, audio });
        }
        reply
    }
}

impl FakeBackend {
    /// The device undoes a change it lists and has not undone, and marks it so, as the real one.
    pub(super) fn outlet_undid(&self, n: u32, anyway: bool) -> WebReply {
        let mut state = self.state();
        let outlet = &mut state.outlet;
        let listed = outlet.changes.iter().position(|head| head.n == n);
        let reply = outlet.undo_reply.unwrap_or_else(|| match listed {
            Some(at) if !outlet.changes[at].undone => WebReply::Saved,
            _ => WebReply::AlreadyGone,
        });
        if reply == WebReply::Saved {
            if let Some(at) = listed {
                outlet.changes[at].undone = true;
            }
            outlet.ops.push(OutletOp::Undid { n, anyway });
        }
        reply
    }
}
