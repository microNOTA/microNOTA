// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page's Connections group and `SENDING ›` show of a connection (for the toast): not connected; connected with the last read and the changes waiting; or a problem with its cause
//! and the changes it holds back. *Device full* and *not synced* are counts beside it, never a problem: they stop nothing.
//! [`Kinds`] names the providers of a read that changed items.

use super::problem::Problem;
use super::settings::ConnSettings;
use super::slot::Kind;
use super::state::ConnState;
use crate::time::UnixSecs;

/// The first line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    NotConnected,
    /// The time of the last read, none before the first; the changes waiting to go out.
    Connected {
        last_read: Option<UnixSecs>,
        waiting: u32,
    },
    /// The connection makes no requests until the user fixes it; its changes keep waiting and the card
    /// says how many.
    Problem {
        cause: Problem,
        waiting: u32,
    },
}

/// A connection's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub line: Line,
    /// Events the device had no room for at the last read (0: none).
    pub full: u32,
    /// Items the other side or the device refused.
    pub not_synced: u32,
}

impl Status {
    pub const NOT_CONNECTED: Status = Status {
        line: Line::NotConnected,
        full: 0,
        not_synced: 0,
    };

    /// From the settings (`None`: not connected), the state file (`None` or a foreign one: nothing read yet) and the
    /// count of changes waiting.
    pub fn of(settings: Option<&ConnSettings>, state: Option<&ConnState>, waiting: u32) -> Status {
        let Some(settings) = settings else {
            return Status::NOT_CONNECTED;
        };
        let Some(state) = state.filter(|s| s.belongs_to(settings)) else {
            return Status {
                line: Line::Connected {
                    last_read: None,
                    waiting,
                },
                full: 0,
                not_synced: 0,
            };
        };
        let line = match state.problem {
            Some(note) => Line::Problem {
                cause: note.class,
                waiting,
            },
            None => Line::Connected {
                last_read: state.last_read(),
                waiting,
            },
        };
        Status {
            line,
            full: state.full,
            not_synced: state.not_synced(),
        }
    }
}

/// The providers whose reads of one session changed items: one or two, the Calendar row's first, a provider once
/// (`GOOGLE`, `GOOGLE · MICROSOFT`). Never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kinds {
    first: Kind,
    second: Option<Kind>,
}

impl Kinds {
    pub const fn one(kind: Kind) -> Kinds {
        Kinds {
            first: kind,
            second: None,
        }
    }

    /// The two rows' providers; the same provider twice is named once.
    pub fn two(first: Kind, second: Kind) -> Kinds {
        Kinds {
            first,
            second: (first != second).then_some(second),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Kind> {
        [Some(self.first), self.second].into_iter().flatten()
    }
}
