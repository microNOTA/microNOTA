// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `POST /data/import`: the data file is read from the connection while it arrives and
//! checked whole. It is the one route that reads a body above `K_WEB_BODY_MAX` (the service
//! gives it the connection's body as a reader: the JSON media type only, at most `K_IMP_MAX`
//! by `Content-Length`). The answer is JSON for `more.js`: `{"ok":true,…}` with the counts and
//! `next`, the preview's address, or `{"ok":false,"message":…}`. Nothing is changed by this route.
//!
//! The checked file is planned against the agenda and the plan is kept
//! for `K_IMP_HOLD`: `GET /data/import/preview` shows it and `POST /data/import/apply` (the
//! cross-site rule first, `plan`, `settings=1`) applies it as one record, or says "The list
//! changed. Preview again." for a plan that is stale, expired or not the one held. A page that
//! has no plan to show says the same.
//!
//! `POST /data/import`: the service reads the body in pieces into `nota_core::data::import::read`
//! after the host check and the gate and drops what is left before it answers; `routes::import`;
//! the answer is JSON `{ok, message, …counts}` (400 unreadable or cut, 422 refused); the Data
//! page's Import box and its `more.js` `fetch`; `server::STACK_SIZE` is 20 KiB. Preview: `POST
//! /data/import` plans the checked file and answers `next: /data/import/preview`; `GET
//! /data/import/preview` is `pages::import::preview`; `POST /data/import/apply` takes `plan` and
//! `settings=1`: 200 `done` asking for the key, token and passwords, 409 "The list changed. Preview
//! again.", 503; `Web::request_within`.

use std::io::Read;

use nota_core::data::import::{self, Checked, ImportError};
use nota_core::outlet::wire::json::{json, to_vec};
use nota_core::web::WebReply;

use crate::backend::{PreviewError, WebBackend};
use crate::guard::may_change;
use crate::http::{Body, Request, Response, StatusCode};
use crate::pages::{import as pages, strings};
use crate::routes::settings::changing_form;
use crate::routes::{forbidden, page, readouts};

/// Where `more.js` goes once the file is accepted.
const PREVIEW: &str = "/data/import/preview";

const JSON: &str = "application/json";

fn answer(status: StatusCode, value: &nota_core::outlet::wire::json::Value) -> Response {
    // a `Value` always serialises
    let bytes = to_vec(value).unwrap_or_default();
    Response::new(status)
        .header("Content-Type", JSON)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::Bytes(bytes))
}

fn accepted(checked: &Checked) -> Response {
    let counts = checked.counts();
    answer(
        StatusCode::OK,
        &json!({
            "ok": true,
            "message": strings::import_checked(&counts, !checked.settings.changes.is_empty()),
            "tasks": counts.tasks,
            "events": counts.events,
            "projects": counts.projects,
            "tags": counts.tags,
            "questions": counts.questions,
            "next": PREVIEW,
        }),
    )
}

/// A file that cannot be read is the sender's fault (400); one that reads and is not allowed is
/// 422.
fn refused(error: ImportError) -> Response {
    let status = match error {
        ImportError::Unreadable | ImportError::Cut | ImportError::Stalled => {
            StatusCode::BAD_REQUEST
        }
        _ => StatusCode::UNPROCESSABLE,
    };
    answer(status, &json!({"ok": false, "message": error.to_string()}))
}

/// The file is good, but the device cannot plan it: 422 for a list that would overflow, 503 while
/// the agenda is still being read.
fn unplanned(error: PreviewError) -> Response {
    match error {
        PreviewError::Refused(error) => answer(
            StatusCode::UNPROCESSABLE,
            &json!({"ok": false, "message": error.to_string()}),
        ),
        PreviewError::Busy => answer(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({"ok": false, "message": strings::IMPORT_BUSY}),
        ),
    }
}

/// `POST /data/import`, after the cross-site rule: read, check, plan and keep.
pub(in crate::routes) fn upload(
    request: &Request<'_>,
    body: &mut dyn Read,
    backend: &dyn WebBackend,
) -> Response {
    if !may_change(request.head()) {
        return forbidden();
    }
    #[cfg(any(test, feature = "probe"))]
    if request.query().get("probe") == Some("sink") {
        return probe::sink(request, body, backend);
    }
    let checked = match import::read(body) {
        Ok(checked) => checked,
        Err(error) => return refused(error),
    };
    let reply = accepted(&checked);
    match backend.import_preview(checked) {
        Ok(_) => reply,
        Err(error) => unplanned(error),
    }
}

/// `GET /data/import/preview`: the plan kept, or the sentence that says to start again.
pub(in crate::routes) fn preview(_: &Request<'_>, backend: &dyn WebBackend) -> Response {
    match backend.import_kept() {
        Some(kept) => page(StatusCode::OK, pages::preview(&kept, &readouts(backend))),
        None => page(StatusCode::OK, pages::changed(&readouts(backend))),
    }
}

/// `POST /data/import/apply` (`plan`, and `settings=1` when the box is ticked).
pub(in crate::routes) fn apply(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let settings = form.get(strings::F_IMPORT_SETTINGS) == Some("1");
    let number = form
        .get(strings::F_IMPORT_PLAN)
        .and_then(|text| text.parse::<u32>().ok());
    let reply = match number {
        Some(number) => backend.import_apply(number, settings),
        None => WebReply::ChangedSince,
    };
    let readouts = readouts(backend);
    match reply {
        WebReply::Saved => page(StatusCode::OK, pages::done(settings, &readouts)),
        WebReply::ChangedSince => page(StatusCode::CONFLICT, pages::changed(&readouts)),
        _ => page(StatusCode::SERVICE_UNAVAILABLE, pages::not_saved(&readouts)),
    }
}

/// The upload probe (the `probe` feature, the field log build): `POST
/// /data/import?probe=sink[&ps=none|min|max]` reads and drops the body and says how it arrived,
/// so that the link's rate (this) can be told from the parser's (the import). `ps` sets the Wi-Fi
/// power-save mode for the request and puts it back.
#[cfg(any(test, feature = "probe"))]
mod probe {
    use std::io::Read;
    use std::time::Instant;

    use super::{answer, json, Request, Response, StatusCode, WebBackend};

    fn millis(since: Instant) -> u64 {
        u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub(super) fn sink(
        request: &Request<'_>,
        body: &mut dyn Read,
        backend: &dyn WebBackend,
    ) -> Response {
        let mode = request.query().get("ps").unwrap_or("keep");
        let before = backend.probe_power_save(mode);
        let began = Instant::now();
        let (mut bytes, mut reads, mut waited, mut longest) = (0u64, 0u32, 0u64, 0u64);
        let mut stopped = None;
        let mut buf = [0u8; 4096];
        loop {
            let read_at = Instant::now();
            let got = body.read(&mut buf);
            let ms = millis(read_at);
            reads += 1;
            waited += ms;
            longest = longest.max(ms);
            match got {
                Ok(0) => break,
                Ok(n) => bytes += n as u64,
                Err(error) => {
                    stopped = Some(format!("{:?}", error.kind()));
                    break;
                }
            }
        }
        let ms = millis(began);
        if let Some(before) = &before {
            backend.probe_power_save(before);
        }
        answer(
            StatusCode::OK,
            &json!({
                "ok": stopped.is_none(),
                "message": "probe",
                "bytes": bytes,
                "ms": ms,
                "reads": reads,
                "wait_ms": waited,
                "gap_ms": longest,
                "ps_before": before,
                "ps_set": mode,
                "stopped": stopped,
            }),
        )
    }
}
