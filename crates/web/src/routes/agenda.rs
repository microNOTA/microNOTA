// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The routes of the agenda: one handler per area, asked in turn before the table of the
//! recordings, the transcription and the settings. A handler answers a path it owns, with every
//! method it takes and a 405 for the others, and `None` for any other path, so an area is added in
//! its own file with one line here.

use super::{Request, Response, WebBackend};

mod calendar;
mod moves;
pub(in crate::routes) mod organise;
mod projects;
mod questions;
mod tags;
mod tasks;

/// A handler of one area: `None` = not my path.
type Handler = fn(&Request<'_>, &dyn WebBackend) -> Option<Response>;

/// One line per area: the organising and the memos' actions;
/// the tasks, the calendar, projects and tags, and the questions follow.
const HANDLERS: &[Handler] = &[
    organise::respond,
    tasks::respond,
    calendar::respond,
    moves::respond,
    projects::respond,
    tags::respond,
    questions::respond,
];

/// The answer of the area that owns the path, if there is one.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    HANDLERS
        .iter()
        .find_map(|handler| handler(request, backend))
}
