// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The outlet as the page's Outlet group sees it: the settings and the two lines of the status. No
//! type here can hold the token:
//! [`OutletSettings`] has only whether one is set.
//!
//! `WebBackend::{outlet, outlet_clear}`.

use nota_core::outlet::sendtest::SendTest;
use nota_core::outlet::settings::OutletSettings;
use nota_core::outlet::state::{Line, Note, Status};
use nota_core::outlet::undo::Head;

/// What the group shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutletView {
    pub settings: OutletSettings,
    /// The switch and the count, then the one thing that matters most (`OutletState::status`).
    pub status: Status,
    /// The lines and audio entries that wait in the outbox, also while `OUTLET` is off (the
    /// status line shows no count then): what Clear and a changed URL would empty.
    pub waiting: u32,
    /// Where the page's Send test stands and how it ended (RAM only).
    pub test: SendTest,
    /// The changes n8n's commands made that the page can undo, newest first.
    pub changes: Vec<Head>,
}

impl OutletView {
    /// A device without the outlet, or one that never had it on.
    pub fn off() -> OutletView {
        OutletView {
            settings: OutletSettings::DEFAULT,
            status: Status {
                line: Line::Off,
                note: Note::None,
            },
            waiting: 0,
            test: SendTest::Idle,
            changes: Vec::new(),
        }
    }
}
