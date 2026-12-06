// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /crashes` and `GET /crashes.txt`: the crash records the device keeps in `crash.rec`, listed
//! and offered as a download. Both go through the gate like every page (the password, and the
//! first-run steps before it), so a visitor without a session gets the login. A missing or
//! unreadable blob is an empty list, never a page error (`CrashLog::read`).
//!
//! `GET /crashes` is `pages/crash.rs` (a link on `/status`); the download is a small `text/plain` attachment
//! that is never kept or shown inline.

use super::{page, readouts, TEXT};
use crate::backend::{CrashLog, WebBackend};
use crate::http::{Body, Request, Response, StatusCode};
use crate::pages::{crash, strings};

/// `GET /crashes`.
pub(super) fn show(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let log = CrashLog::read(backend);
    page(
        StatusCode::OK,
        crash::page(&readouts(backend), &log, &backend.settings().tz()),
    )
}

/// `GET /crashes.txt`: the records as a text file, the newest first.
pub(super) fn download(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let log = CrashLog::read(backend);
    let text = crash::file(&log, &backend.status().firmware);
    Response::new(StatusCode::OK)
        .header("Content-Type", TEXT)
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", strings::CRASH_FILE_NAME),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Body::Bytes(text.into_bytes()))
}

#[cfg(test)]
mod tests;
