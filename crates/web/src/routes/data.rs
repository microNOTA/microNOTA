// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data file's routes: `GET /data` (the page and its button), `GET /data/export` (the download
//! `NOTA <date>.json`), `GET /data/export.tar` (**Export everything**: a sized
//! body, see `archive`) and, through [`body`], `GET /api/v1/export`. The file is a chunked body
//! (`file::File`): the front is built in one read of the agenda, the memos follow a few at a
//! time with their transcripts, so none of it is held whole beyond the agenda's own size. A
//! device that cannot export now (the agenda is not in memory, no card, no answer in time) says
//! 503; a failure after the first byte ends the download without its final chunk.
//!
//! `GET /data` is `pages/data.rs` (the page and its button; a card on Settings and a link on
//! `/status`); `GET /data/export` (`NOTA <date>.json`) and `GET /api/v1/export` go over
//! `routes/data/file.rs`, a `Body::Chunked` producer: front, memos a few at a time with their
//! transcripts, tail.

use nota_core::date::local_date;

use super::{page, readouts, unavailable};
use crate::backend::{archive_size, WebBackend};
use crate::http::{Body, Request, Response, StatusCode};
use crate::pages::{data, strings};

mod archive;
mod file;
mod import;

pub(super) use import::{apply, preview, upload};

const JSON: &str = "application/json";
const TAR: &str = "application/x-tar";

/// The file as a body; `None` when the device cannot export now.
pub(super) fn body(backend: &dyn WebBackend) -> Option<Body> {
    file::open(backend)
}

/// `GET /data`.
pub(super) fn show(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let size = archive_size(backend);
    page(
        StatusCode::OK,
        data::page(&readouts(backend), size.as_ref()),
    )
}

/// `GET /data/export`: a download named by the day (`NOTA 2026-11-02.json`), or `NOTA.json` while
/// the clock is not set. Never kept by the browser and never shown inline: the file is the
/// user's content.
pub(super) fn export(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Some(body) = body(backend) else {
        return unavailable();
    };
    let today = backend
        .status()
        .clock
        .and_then(|now| local_date(now, &backend.settings().tz()));
    let name = strings::data_download_name(today);
    Response::new(StatusCode::OK)
        .header("Content-Type", JSON)
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(body)
}

/// `GET /data/export.tar`: the archive named by the day (`NOTA 2026-11-02.tar`), with its exact
/// `Content-Length`. The size pass runs before the head, so a long list of memos waits here; a
/// device that cannot read what it needs says 503 and no archive starts.
pub(super) fn export_all(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let clock = backend.status().clock;
    let Some(body) = archive::open(backend, clock) else {
        return unavailable();
    };
    let today = clock.and_then(|now| local_date(now, &backend.settings().tz()));
    let name = strings::data_archive_name(today);
    Response::new(StatusCode::OK)
        .header("Content-Type", TAR)
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(body)
}

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod tests;
