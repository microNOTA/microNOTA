// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's reads: `GET /api/v1/status`, `/tasks`, `/events`, `/projects`, `/tags` and
//! `/questions`, JSON with `{"format":1,…}`, and `/export`: the data file.
//!
//! A route here is reached only after the gate let the request through (a valid bearer token on the
//! home network; the hotspot never gets here), so it never looks at a token. Any method but `GET`
//! is 405 and the body of a request is never looked at. Every request counted as a visitor when the
//! service took it in. The records are `outlet::wire`'s, the shapes of the events; a list is
//! written in pieces; a value is escaped by `serde_json` behind core's `outlet::wire::json`.
//! `/usage` is the statistics page's numbers. The memos (`memos`, `memos/{id}`, `memos/{id}/audio`)
//! are in `memos.rs`.
//!
//! Every read is a function of its arguments that returns the body or a [`Failure`], not a
//! response, so the MCP tools answer with the same JSON.
//!
//! * `tasks?state=open|done|all&project=&tag=&page=` (open by default, in the order of the
//!   numbers), `events?from=YYYY-MM-DD&to=YYYY-MM-DD&page=` (the days, both ends in, by the time
//!   they begin, undated last), `questions` (oldest first), `projects` (with `aliases` and, for a
//!   sub-project, `parent`: its parent's name), `tags`. A list says
//!   `next`: the number of the next page or `null`. A query that does not parse is 400; an agenda
//!   that is not in memory or does not answer in `K_WEB_REPLY` is 503.
//!
//! `api/records.rs` writes a list in pieces, `api/status.rs` the status object; the reads are `GET
//! /api/v1/status|tasks|events|projects|tags|questions`, 405 for any method but GET, JSON errors.
//!
//! The reads are `status_read`, `tasks_read`, `events_read`, `questions_read`, `projects_read`,
//! `tags_read` and `respond_with` (`Read = Result<Body, Failure>`); `memos.rs` has `list_read`,
//! `one_read`, `transcript_of`.

use std::io;

use nota_core::outlet::wire::json::{self, json};

use nota_core::date::CivilDate;
use nota_core::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};

use super::{filter_in, page_number};
use crate::backend::{ApiEvents, ApiPage, ApiTasks, ProjectCard, TagChip, TaskState, WebBackend};
use crate::http::{Body, Form, Method, Request, Response, StatusCode};

pub(super) mod memos;
mod records;
mod status;
mod usage;
pub(super) mod write;

use records::Records;

const JSON: &str = "application/json";
const ROOT: &str = "/api/v1/";

/// The longest date in a query (`YYYY-MM-DD`).
const DATE_BYTES: usize = 10;

/// `None` for a path that is not the API's.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let path = request.path();
    if path != "/api" && !path.starts_with("/api/") {
        return None;
    }
    let Some(name) = path.strip_prefix(ROOT) else {
        return Some(error(StatusCode::NOT_FOUND, "not_found"));
    };
    if request.method() != Method::Get {
        if let Some(target) = write::Target::of(name) {
            return Some(target.respond(request, backend));
        }
    }
    let route: Route = match name {
        "status" => Route::Plain(status),
        "tasks" => Route::Plain(tasks),
        "events" => Route::Plain(events),
        "projects" => Route::Plain(projects),
        "tags" => Route::Plain(tags),
        "questions" => Route::Plain(questions),
        "memos" => Route::Plain(memos),
        "export" => Route::Plain(export),
        "usage" => Route::Plain(usage),
        _ => match memos::Target::of(name) {
            Some(target) => Route::Memo(target),
            None => return Some(error(StatusCode::NOT_FOUND, "not_found")),
        },
    };
    Some(if request.method() == Method::Get {
        match route {
            Route::Plain(read) => read(request, backend),
            Route::Memo(target) => target.read(request, backend),
        }
    } else {
        error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed").header("Allow", "GET")
    })
}

/// What a known path reads.
enum Route {
    Plain(fn(&Request<'_>, &dyn WebBackend) -> Response),
    Memo(memos::Target),
}

/// What a read answers: the JSON body, or why there is none.
pub(super) type Read = Result<Body, Failure>;

/// Why a read has no answer: the API says it as a status and a word, MCP as a tool's error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    BadRequest,
    NotFound,
    Unavailable,
    ReadFailed,
}

impl Failure {
    pub(super) fn word(self) -> &'static str {
        match self {
            Failure::BadRequest => "bad_request",
            Failure::NotFound => "not_found",
            Failure::Unavailable => "unavailable",
            Failure::ReadFailed => "read_failed",
        }
    }

    fn status(self) -> StatusCode {
        match self {
            Failure::BadRequest => StatusCode::BAD_REQUEST,
            Failure::NotFound => StatusCode::NOT_FOUND,
            Failure::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Failure::ReadFailed => StatusCode::INTERNAL_ERROR,
        }
    }

    pub(super) fn response(self) -> Response {
        error(self.status(), self.word())
    }
}

/// The headers of every JSON answer of the API.
pub(super) fn json_head(status: StatusCode) -> Response {
    Response::new(status)
        .header("Content-Type", JSON)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
}

/// A small answer in one piece.
fn answer(status: StatusCode, body: Vec<u8>) -> Response {
    json_head(status).body(Body::Bytes(body))
}

/// A read as the API's response.
pub(super) fn respond_with(read: Read) -> Response {
    match read {
        Ok(body) => json_head(StatusCode::OK).body(body),
        Err(failure) => failure.response(),
    }
}

/// `{"error":"<word>"}`: the word is one of ours, never the caller's text.
pub(super) fn error(status: StatusCode, word: &str) -> Response {
    answer(status, json!({ "error": word }).to_string().into_bytes())
}

/// A list written in pieces; `key` names the array.
fn list<T: Send + 'static>(
    key: &str,
    items: Vec<T>,
    next: Option<usize>,
    render: records::Render<T>,
) -> Body {
    Body::Chunked(Box::new(Records::new(key, items, next, render)))
}

fn page_of<T: Send + 'static>(
    key: &str,
    page: Option<ApiPage<T>>,
    render: records::Render<T>,
) -> Read {
    match page {
        Some(ApiPage { items, next }) => Ok(list(key, items, next, render)),
        None => Err(Failure::Unavailable),
    }
}

// --- the reads --------------------------------------------------------------------------------

fn status(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(status_read(backend))
}

pub(super) fn status_read(backend: &dyn WebBackend) -> Read {
    Ok(Body::Bytes(status::body(
        &backend.status(),
        &backend.tx_status(),
        &backend.outlet(),
    )))
}

fn tasks(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(tasks_read(request.query(), backend))
}

/// `state`, `project`, `tag` and `page` of `query`.
pub(super) fn tasks_read(query: &Form, backend: &dyn WebBackend) -> Read {
    let (Ok(page), Ok(names), Some(state)) = (
        page_number(query.get("page")),
        filter_in(query),
        state_of(query.get("state")),
    ) else {
        return Err(Failure::BadRequest);
    };
    let query = ApiTasks {
        state,
        project: names.project,
        tag: names.tag,
        page,
    };
    page_of(
        "tasks",
        backend.api_tasks(&query),
        json::write::<TaskRecord>,
    )
}

fn events(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(events_read(request.query(), backend))
}

/// `from`, `to` and `page` of `query`.
pub(super) fn events_read(query: &Form, backend: &dyn WebBackend) -> Read {
    let (Ok(page), Some(from), Some(to)) = (
        page_number(query.get("page")),
        date_of(query.get("from")),
        date_of(query.get("to")),
    ) else {
        return Err(Failure::BadRequest);
    };
    let query = ApiEvents { from, to, page };
    page_of(
        "events",
        backend.api_events(&query),
        json::write::<EventRecord>,
    )
}

fn questions(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(questions_read(backend))
}

pub(super) fn questions_read(backend: &dyn WebBackend) -> Read {
    let all = backend.api_questions().ok_or(Failure::Unavailable)?;
    Ok(list("questions", all, None, json::write::<QuestionRecord>))
}

fn projects(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(projects_read(backend))
}

pub(super) fn projects_read(backend: &dyn WebBackend) -> Read {
    let all = backend.api_projects().ok_or(Failure::Unavailable)?;
    let parent_of = |card: &ProjectCard| {
        let parent = card.parent?;
        all.iter().find(|p| p.id == parent).map(|p| p.title.clone())
    };
    let listed: Vec<Listed> = all
        .iter()
        .map(|card| Listed {
            parent: parent_of(card),
            card: card.clone(),
        })
        .collect();
    Ok(list("projects", listed, None, project))
}

/// A project of the list with its parent's name: the file and the API name
/// projects, they never number them.
struct Listed {
    card: ProjectCard,
    parent: Option<String>,
}

fn tags(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(tags_read(backend))
}

pub(super) fn tags_read(backend: &dyn WebBackend) -> Read {
    let all = backend.api_tags().ok_or(Failure::Unavailable)?;
    Ok(list("tags", all, None, tag))
}

fn memos(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(memos::list_read(request.query(), backend))
}

/// The data file of `GET /data/export`, chunked; the same bytes, as the API's.
fn export(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(super::data::body(backend).ok_or(Failure::Unavailable))
}

/// The statistics of `GET /stats` as JSON.
fn usage(_request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    respond_with(usage::read(backend))
}

fn project(listed: &Listed, out: &mut Vec<u8>) -> io::Result<()> {
    let card = &listed.card;
    let mut record = json!({
        "name": card.title,
        "description": card.description,
        "archived": card.archived,
        "aliases": card.aliases,
        "open": card.open,
        "done": card.done,
        "memos": card.memos,
    });
    if let (Some(parent), Some(fields)) = (&listed.parent, record.as_object_mut()) {
        fields.insert("parent".to_owned(), json!(parent));
    }
    json::write(&record, out)
}

fn tag(chip: &TagChip, out: &mut Vec<u8>) -> io::Result<()> {
    json::write(
        &json!({"name": chip.title, "tasks": chip.tasks, "memos": chip.memos}),
        out,
    )
}

// --- the query --------------------------------------------------------------------------------

/// `state=`: absent is `open`; anything else but the three words is refused.
fn state_of(value: Option<&str>) -> Option<TaskState> {
    match value {
        None | Some("open") => Some(TaskState::Open),
        Some("done") => Some(TaskState::Done),
        Some("all") => Some(TaskState::All),
        Some(_) => None,
    }
}

/// `from=` and `to=`: absent or empty is an open end; else exactly `YYYY-MM-DD`. The outer
/// `None` is a refusal.
fn date_of(value: Option<&str>) -> Option<Option<CivilDate>> {
    match value {
        None | Some("") => Some(None),
        Some(text) if text.len() == DATE_BYTES => CivilDate::parse(text).map(Some),
        Some(_) => None,
    }
}

#[cfg(test)]
pub(super) mod tests;
