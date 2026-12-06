// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's memos: `GET /api/v1/memos`, `/memos/{id}` and `/memos/{id}/audio`.
//!
//! * `memos?page=&from=&to=&tag=&project=&q=`: newest first, `P_API_PAGE` to a page, `next`. `from`
//!   and `to` are local days (`YYYY-MM-DD`, both in) of the recording's start; a memo without a
//!   clock is listed only when both ends are open. `tag` and `project` are names, `q` a text found
//!   in the title, the summary or the tags (never in a transcript).
//! * `memos/{id}`: `{"format":1,"memo":{…}}`, the memo's record with its result and its whole
//!   transcript, written in pieces.
//! * `memos/{id}/audio`: the WAV as `/r/{n}.wav` sends it, with `Range`.
//!
//! The reads ([`list_read`], [`one_read`]) return the body, not a response, and MCP's tools call
//! them too.
//!
//! An id is digits only (`guard::parse_id`) and becomes a file through the store's one function, so
//! no word of a request reaches a path; one the store does not hold as a memo (gone,
//! never there, the answer to a question) is 404 for all three.
//!
//! `GET /api/v1/memos?page=&from=&to=&tag=&project=&q=`, `/memos/{id}` (record and whole
//! transcript, chunked through `data::export::MemoPart`) and `/memos/{id}/audio` (`routes::wav`,
//! `Range`); `MemoFilter.text` is `q` (title, summary, tags; `has_text`); an id is
//! `guard::parse_id` and a memo only when `memo_result` holds it.
//!
//! `Target::{One, Audio}` come from `memos/{id}` and `memos/{id}/audio` by `guard::parse_id`; the
//! list pages the store's list by `list_filtered` and, for `from`/`to`, reads it in rounds of 200;
//! records come from `export_records` with `WebBackend::memo_states`; one memo is
//! `{"format":1,"memo":` + `data::export::MemoPart` + `}`.

use std::io;

use nota_core::data::export::MemoPart;
use nota_core::date::{local_date, CivilDate};
use nota_core::format::is_plausible_time;
use nota_core::outlet::wire::json;
use nota_core::outlet::wire::MemoRecord;
use nota_core::params::P_API_PAGE;
use nota_core::recording::{Meta, RecordingId};
use nota_core::transcribe::state::MemoState;
use nota_core::tz::TzRule;

use super::{date_of, list, respond_with, Failure, Read};
use crate::backend::{ListPage, MemoFilter, OpenError, WebBackend};
use crate::guard::parse_id;
use crate::http::{Body, Form, Producer, Request, Response};
use crate::routes::{filter_in, page_number, wav};

/// The longest `q` in bytes, and `tag` and `project` as the page's filter bounds them.
const TEXT_BYTES: usize = 200;

/// Recordings asked of the list in one round of a dated scan.
const SCAN: usize = 200;

/// What a path under `memos/` asks for.
#[derive(Clone, Copy)]
pub(super) enum Target {
    One(RecordingId),
    Audio(RecordingId),
}

impl Target {
    /// `memos/{id}` and `memos/{id}/audio`; `None` for anything else (a 404).
    pub(super) fn of(name: &str) -> Option<Target> {
        let rest = name.strip_prefix("memos/")?;
        match rest.split_once('/') {
            None => parse_id(rest).map(Target::One),
            Some((id, "audio")) => parse_id(id).map(Target::Audio),
            Some(_) => None,
        }
    }

    pub(super) fn read(self, request: &Request<'_>, backend: &dyn WebBackend) -> Response {
        match self {
            Target::One(id) => respond_with(one_read(backend, id)),
            Target::Audio(id) => audio(request, backend, id),
        }
    }
}

// --- the list ---------------------------------------------------------------------------------

/// `page`, `from`, `to`, `tag`, `project` and `q` of `query`.
pub(in crate::routes) fn list_read(query: &Form, backend: &dyn WebBackend) -> Read {
    let (Ok(page), Ok(mut filter), Some(from), Some(to), Some(text)) = (
        page_number(query.get("page")),
        filter_in(query),
        date_of(query.get("from")),
        date_of(query.get("to")),
        text_of(query.get("q")),
    ) else {
        return Err(Failure::BadRequest);
    };
    filter.text = text;
    let start = (page - 1).saturating_mul(P_API_PAGE);
    let picked = if from.is_none() && to.is_none() {
        undated_page(backend, &filter, start)
    } else {
        let days = Days {
            from,
            to,
            tz: backend.settings().tz(),
        };
        dated_page(backend, &filter, &days, start)
    };
    let (metas, more) = picked.ok_or(Failure::Unavailable)?;
    let ids: Vec<RecordingId> = metas.iter().map(Meta::id).collect();
    let pairs: Vec<(Meta, MemoState)> = metas.into_iter().zip(backend.memo_states(&ids)).collect();
    match backend.export_records(&pairs) {
        Some(records) if records.len() == pairs.len() => Ok(list(
            "memos",
            records,
            more.then(|| page.saturating_add(1)),
            json::write::<MemoRecord>,
        )),
        _ => Err(Failure::Unavailable),
    }
}

/// `q=`: absent or empty is no text; a text over [`TEXT_BYTES`] or with a control character is
/// refused. The outer `None` is a refusal.
fn text_of(value: Option<&str>) -> Option<Option<String>> {
    let text = value.map(str::trim).filter(|t| !t.is_empty());
    match text {
        None => Some(None),
        Some(t) if t.len() > TEXT_BYTES || t.chars().any(char::is_control) => None,
        Some(t) => Some(Some(t.to_owned())),
    }
}

/// The page by the list's own offset, and whether more follow.
fn undated_page(
    backend: &dyn WebBackend,
    filter: &MemoFilter,
    start: usize,
) -> Option<(Vec<Meta>, bool)> {
    let ListPage { total, rows, .. } = backend.list_filtered(filter, start, P_API_PAGE).ok()?;
    let more = start.saturating_add(rows.len()) < total;
    Some((rows, more))
}

/// The local days a dated query keeps.
struct Days {
    from: Option<CivilDate>,
    to: Option<CivilDate>,
    tz: TzRule,
}

impl Days {
    fn holds(&self, meta: &Meta) -> bool {
        let day = meta
            .recorded_at()
            .filter(|&t| is_plausible_time(t))
            .and_then(|t| local_date(t, &self.tz));
        day.is_some_and(|day| {
            self.from.is_none_or(|from| day >= from) && self.to.is_none_or(|to| day <= to)
        })
    }
}

/// The page of the memos that are in the days, found by reading the list on in rounds until the
/// page is full and one more is seen; at most a page of metas is kept.
fn dated_page(
    backend: &dyn WebBackend,
    filter: &MemoFilter,
    days: &Days,
    start: usize,
) -> Option<(Vec<Meta>, bool)> {
    let mut kept: Vec<Meta> = Vec::new();
    let mut seen = 0usize;
    let mut at = 0usize;
    loop {
        let round = backend.list_filtered(filter, at, SCAN).ok()?;
        if round.rows.is_empty() {
            return Some((kept, false));
        }
        at += round.rows.len();
        for meta in round.rows {
            if !days.holds(&meta) {
                continue;
            }
            if seen >= start {
                if kept.len() == P_API_PAGE {
                    return Some((kept, true));
                }
                kept.push(meta);
            }
            seen += 1;
        }
        if at >= round.total {
            return Some((kept, false));
        }
    }
}

// --- one memo ---------------------------------------------------------------------------------

/// `{"format":1,"memo":` then the memo's part (record and escaped transcript), then `}`.
struct One {
    sent: usize,
    part: MemoPart,
    part_done: bool,
    closed: bool,
}

const OPEN: &[u8] = br#"{"format":1,"memo":"#;

impl Producer for One {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() && self.sent < OPEN.len() {
            buf[n] = OPEN[self.sent];
            self.sent += 1;
            n += 1;
        }
        while n < buf.len() && !self.part_done {
            match self.part.fill(&mut buf[n..]) {
                0 => self.part_done = true,
                got => n += got,
            }
        }
        if self.part_done && !self.closed && n < buf.len() {
            buf[n] = b'}';
            self.closed = true;
            n += 1;
        }
        Ok(n)
    }
}

/// The memo `id` as `{"format":1,"memo":…}`, chunked.
pub(in crate::routes) fn one_read(backend: &dyn WebBackend, id: RecordingId) -> Read {
    let tx = held(backend, id)?;
    let meta = match backend.open(id) {
        Ok(body) => Meta::new(id, body.size(), body.recorded_at()),
        Err(why) => return Err(Failure::of(why)),
    };
    let meta = meta.ok_or(Failure::Unavailable)?;
    let records = backend.export_records(&[(meta, tx.state)]);
    let record = records
        .and_then(|mut all| all.pop())
        .ok_or(Failure::Unavailable)?;
    let text = tx.transcript.map(|t| t.text);
    let part = MemoPart::new(record, text, true).map_err(|_| Failure::Unavailable)?;
    Ok(Body::Chunked(Box::new(One {
        sent: 0,
        part,
        part_done: false,
        closed: false,
    })))
}

/// The memo's transcript state and text when the store holds it as a memo.
fn held(backend: &dyn WebBackend, id: RecordingId) -> Result<crate::backend::MemoTx, Failure> {
    backend.memo_result(id).map_err(Failure::of)?;
    backend.transcript(id).map_err(Failure::of)
}

/// The memo's words, `None` for a memo without a transcript: MCP's `get_transcript`.
pub(in crate::routes) fn transcript_of(
    backend: &dyn WebBackend,
    id: RecordingId,
) -> Result<Option<String>, Failure> {
    Ok(held(backend, id)?.transcript.map(|t| t.text))
}

impl Failure {
    /// Why a memo is not there: gone, never was or an answer recording (404), the device could
    /// not say (503) or the card could not be read (500).
    fn of(why: OpenError) -> Failure {
        match why {
            OpenError::NotFound => Failure::NotFound,
            OpenError::Busy => Failure::Unavailable,
            OpenError::Io => Failure::ReadFailed,
        }
    }
}

// --- the audio --------------------------------------------------------------------------------

fn audio(request: &Request<'_>, backend: &dyn WebBackend, id: RecordingId) -> Response {
    if let Err(why) = backend.memo_result(id) {
        return Failure::of(why).response();
    }
    match backend.open(id) {
        Ok(body) => wav(request, body)
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff"),
        Err(why) => Failure::of(why).response(),
    }
}
