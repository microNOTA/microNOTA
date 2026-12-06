// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /stats`: the statistics page. The usage comes
//! from `STATS.JSN` through the `store`, the memos from the list and the tasks from one read of
//! the agenda; a device that cannot say one of them answers 503 and not a page of zeros.
//!
//! `GET /stats` is `pages/stats.rs`: the table, a card on Settings and a link on `/status`; the
//! page loads `more.css` only.

use super::{page, readouts, unavailable};
use crate::backend::{Statistics, WebBackend};
use crate::http::{Request, Response, StatusCode};
use crate::pages::stats;

/// `GET /stats`.
pub(super) fn show(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match Statistics::read(backend) {
        Some(statistics) => page(StatusCode::OK, stats::page(&readouts(backend), &statistics)),
        None => unavailable(),
    }
}

#[cfg(test)]
mod tests;
