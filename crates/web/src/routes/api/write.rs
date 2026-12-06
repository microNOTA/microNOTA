// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's writes, for a token with the write scope: `POST /api/v1/tasks`, `/tasks/{n}`,
//! `/tasks/{n}/done|reopen|delete`, the same for `/events`, `POST /projects`, `/tags`,
//! `/questions/{n}/yes|pick|drop` and `/memos/{id}/process-again|delete`.
//!
//! A task or an event is the pull's command (`{"fields":{…},"seen":"…"}`, checked by
//! `outlet::command` and applied as the page's edit), so n8n and an agent share one vocabulary and
//! one set of rules; projects, tags, questions and memos use the page's own edits. The scope is
//! checked first: a read token is 403 before its body is looked at. Every write is a function of
//! its arguments that returns the body or a [`Fail`], so the MCP tools answer with the same JSON.
//! A word of the request is never echoed.

use nota_core::agenda::model::QuestionId;
use nota_core::normalise::key;
use nota_core::outlet::wire::json::{from_slice, json, to_vec, Value};
use nota_core::outlet::wire::text::parse_utc;
use nota_core::outlet::wire::{Command, CommandOp, ItemKind, RefusalClass};
use nota_core::recording::RecordingId;
use nota_core::web::WebReply;

use super::{error, json_head, Failure};
use crate::backend::{ApiWrite, EditOutcome, ProjectEdit, TagEdit, WebBackend};
use crate::guard::{parse_id, parse_number};
use crate::http::{Body, Method, Request, Response, StatusCode};
use nota_core::auth::Scope;

/// Why a write has no answer to give.
pub(crate) enum Fail {
    Plain(Failure),
    /// The request is wrong: a body that does not parse, a field that is missing or unknown.
    Invalid(String),
    /// The device's rules refused it.
    Refused(String),
    /// The item changed since the caller read it; the item as it is now, if there is a record.
    Stale(Vec<u8>),
    /// The token has no right to write.
    Forbidden,
}

impl From<Failure> for Fail {
    fn from(failure: Failure) -> Fail {
        Fail::Plain(failure)
    }
}

impl Fail {
    fn status(&self) -> StatusCode {
        match self {
            Fail::Plain(failure) => failure.status(),
            Fail::Invalid(_) => StatusCode::BAD_REQUEST,
            Fail::Refused(_) | Fail::Stale(_) => StatusCode::CONFLICT,
            Fail::Forbidden => StatusCode::FORBIDDEN,
        }
    }

    /// `{"error":"<word>"}`, with the reason or the current item where there is one.
    pub(crate) fn json(&self) -> Vec<u8> {
        match self {
            Fail::Plain(failure) => json!({"error": failure.word()}).to_string().into_bytes(),
            Fail::Invalid(why) => json!({"error": "invalid", "reason": why})
                .to_string()
                .into_bytes(),
            Fail::Refused(why) => json!({"error": "refused", "reason": why})
                .to_string()
                .into_bytes(),
            Fail::Forbidden => json!({"error": "forbidden"}).to_string().into_bytes(),
            Fail::Stale(current) if current.is_empty() => {
                json!({"error": "stale"}).to_string().into_bytes()
            }
            Fail::Stale(current) => {
                let mut out = br#"{"error":"stale","current":"#.to_vec();
                out.extend_from_slice(current);
                out.push(b'}');
                out
            }
        }
    }

    fn response(self) -> Response {
        let status = self.status();
        json_head(status).body(Body::Bytes(self.json()))
    }
}

pub(crate) type Write = Result<Body, Fail>;

fn invalid(why: &str) -> Fail {
    Fail::Invalid(why.to_owned())
}

/// The path of a write, once the method is known not to be a read.
pub(super) enum Target {
    Item(ItemKind, CommandOp, Option<u32>),
    Project,
    Tag,
    Question(u32, Action),
    Memo(RecordingId, Action),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Yes,
    Pick,
    Drop,
    ProcessAgain,
    Delete,
}

impl Target {
    pub(super) fn of(name: &str) -> Option<Target> {
        let (head, rest) = name
            .split_once('/')
            .map_or((name, None), |(h, r)| (h, Some(r)));
        match head {
            "tasks" => Target::item(ItemKind::Task, rest),
            "events" => Target::item(ItemKind::Event, rest),
            "projects" if rest.is_none() => Some(Target::Project),
            "tags" if rest.is_none() => Some(Target::Tag),
            "questions" => {
                let (number, verb) = rest?.split_once('/')?;
                let action = match verb {
                    "yes" => Action::Yes,
                    "pick" => Action::Pick,
                    "drop" => Action::Drop,
                    _ => return None,
                };
                Some(Target::Question(parse_number(number)?, action))
            }
            "memos" => {
                let (id, verb) = rest?.split_once('/')?;
                let action = match verb {
                    "process-again" => Action::ProcessAgain,
                    "delete" => Action::Delete,
                    _ => return None,
                };
                Some(Target::Memo(parse_id(id)?, action))
            }
            _ => None,
        }
    }

    fn item(kind: ItemKind, rest: Option<&str>) -> Option<Target> {
        let Some(rest) = rest else {
            return Some(Target::Item(kind, CommandOp::Create, None));
        };
        let (number, verb) = rest
            .split_once('/')
            .map_or((rest, None), |(n, v)| (n, Some(v)));
        let id = parse_number(number)?;
        let op = match verb {
            None => CommandOp::Change,
            Some("done") if kind == ItemKind::Task => CommandOp::Done,
            Some("reopen") if kind == ItemKind::Task => CommandOp::Reopen,
            Some("delete") => CommandOp::Delete,
            Some(_) => return None,
        };
        Some(Target::Item(kind, op, Some(id)))
    }

    /// The answer: the scope first, then the method, then the body.
    pub(super) fn respond(self, request: &Request<'_>, backend: &dyn WebBackend) -> Response {
        if request.scope() != Some(Scope::Write) {
            return Fail::Forbidden.response();
        }
        if request.method() != Method::Post {
            return error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
                .header("Allow", "GET, POST");
        }
        let body = match body_of(request) {
            Ok(body) => body,
            Err(fail) => return fail.response(),
        };
        let done = match self {
            Target::Item(kind, op, id) => item_write(backend, kind, op, id, &body),
            Target::Project => project_write(backend, &body),
            Target::Tag => tag_write(backend, &body),
            Target::Question(id, action) => question_write(backend, id, action, &body),
            Target::Memo(id, action) => memo_write(backend, id, action),
        };
        match done {
            Ok(body) => json_head(StatusCode::OK).body(body),
            Err(fail) => fail.response(),
        }
    }
}

/// The JSON object of the body; no body is `null`, which the writes read as no fields.
fn body_of(request: &Request<'_>) -> Result<Value, Fail> {
    let bytes = request.body();
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    let typed = request.header("content-type").is_some_and(|t| {
        t.trim()
            .to_ascii_lowercase()
            .starts_with("application/json")
    });
    if !typed {
        return Err(Fail::Invalid("content_type".to_owned()));
    }
    from_slice(bytes).map_err(|_| invalid("json"))
}

fn ok(extra: Value) -> Write {
    let mut body = json!({"format": 1, "ok": true});
    if let (Some(map), Value::Object(more)) = (body.as_object_mut(), extra) {
        map.extend(more);
    }
    Ok(Body::Bytes(to_vec(&body).map_err(|_| Failure::ReadFailed)?))
}

// --- tasks and events ---------------------------------------------------------------------------

/// A task's or an event's command. `body` holds `fields` and `seen`; a change, done, reopen and
/// delete need `seen`, the item's `changed` as it was read.
pub(crate) fn item_write(
    backend: &dyn WebBackend,
    kind: ItemKind,
    op: CommandOp,
    id: Option<u32>,
    body: &Value,
) -> Write {
    if !(body.is_null() || body.is_object()) {
        return Err(invalid("body"));
    }
    if body
        .as_object()
        .is_some_and(|map| map.keys().any(|k| k != "fields" && k != "seen"))
    {
        return Err(invalid("unknown_key"));
    }
    let seen = match &body["seen"] {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        _ => return Err(invalid("seen")),
    };
    if op != CommandOp::Create && seen.is_none() {
        return Err(invalid("seen_needed"));
    }
    let mut command = json!({
        "op": op_word(op),
        "item": match kind { ItemKind::Task => "task", ItemKind::Event => "event" },
    });
    if let Some(id) = id {
        command["target"] = json!({"id": id});
    }
    if let Some(seen) = seen {
        command["seen"] = Value::from(seen);
    }
    if !body["fields"].is_null() {
        command["fields"] = body["fields"].clone();
    }
    let command: Command = to_vec(&command)
        .ok()
        .and_then(|bytes| from_slice(&bytes).ok())
        .ok_or_else(|| invalid("fields"))?;
    match backend.api_write_item(command) {
        ApiWrite::Done(Some(record)) => Ok(Body::Bytes(record)),
        ApiWrite::Done(None) => ok(json!({"deleted": true})),
        ApiWrite::Stale(current) => Err(Fail::Stale(current)),
        ApiWrite::Refused(RefusalClass::Unknown) => Err(Failure::NotFound.into()),
        ApiWrite::Refused(
            RefusalClass::Malformed | RefusalClass::Limit | RefusalClass::Invalid,
        ) => Err(invalid("fields")),
        ApiWrite::Refused(_) => Err(Fail::Refused("refused".to_owned())),
        ApiWrite::Unavailable => Err(Failure::Unavailable.into()),
    }
}

fn op_word(op: CommandOp) -> &'static str {
    match op {
        CommandOp::Create => "create",
        CommandOp::Change => "change",
        CommandOp::Done => "done",
        CommandOp::Reopen => "reopen",
        CommandOp::Delete => "delete",
        CommandOp::SetRef => "set_ref",
    }
}

// --- projects and tags ----------------------------------------------------------------------------

fn text_of<'a>(body: &'a Value, name: &str) -> Result<&'a str, Fail> {
    body[name].as_str().ok_or_else(|| invalid(name))
}

fn outcome(done: EditOutcome) -> Write {
    match done {
        EditOutcome::Saved => ok(Value::Null),
        EditOutcome::ChangedSince => Err(Fail::Stale(Vec::new())),
        EditOutcome::Invalid(reason) => {
            let word = format!("{reason:?}");
            let word: String = word
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            Err(Fail::Refused(word))
        }
        EditOutcome::Gone => Err(Failure::NotFound.into()),
        EditOutcome::Full => Err(Fail::Refused("full".to_owned())),
        EditOutcome::Failed => Err(Failure::Unavailable.into()),
    }
}

fn seen_of(
    body: &Value,
    now: nota_core::time::UnixSecs,
) -> Result<nota_core::time::UnixSecs, Fail> {
    match &body["seen"] {
        Value::Null => Ok(now),
        Value::String(text) => parse_utc(text).ok_or_else(|| invalid("seen")),
        _ => Err(invalid("seen")),
    }
}

/// `{"op":"create","name":…,"description":…}` or, for a project that exists, `{"op":"rename"|
/// "archive"|"merge"|"delete"|"add_alias"|"remove_alias"|"set_parent","project":<name>,…}`.
/// The projects are named, not numbered, as in the API's list; `seen` is optional and, left out,
/// is the stamp the project has now.
pub(crate) fn project_write(backend: &dyn WebBackend, body: &Value) -> Write {
    let op = text_of(body, "op")?;
    if op == "create" {
        let title = text_of(body, "name")?.to_owned();
        let description = body["description"].as_str().unwrap_or_default().to_owned();
        return outcome(backend.edit_project(ProjectEdit::New { title, description }));
    }
    let cards = backend.projects();
    let find = |name: &str| {
        cards
            .iter()
            .find(|c| key(&c.title) == key(name) || c.answers_to(&key(name)))
    };
    let card = find(text_of(body, "project")?).ok_or(Failure::NotFound)?;
    let (id, seen) = (card.id, seen_of(body, card.changed)?);
    let edit = match op {
        "rename" => ProjectEdit::Rename {
            id,
            seen,
            title: text_of(body, "to")?.to_owned(),
            description: body["description"]
                .as_str()
                .map_or_else(|| card.description.clone(), str::to_owned),
        },
        "archive" => ProjectEdit::Archive {
            id,
            seen,
            archived: body["archived"].as_bool().unwrap_or(true),
        },
        "merge" => {
            let into = find(text_of(body, "into")?).ok_or(Failure::NotFound)?.id;
            ProjectEdit::Merge {
                id,
                seen,
                into,
                alias: body["alias"].as_bool().unwrap_or(false),
            }
        }
        "delete" => ProjectEdit::Delete { id, seen },
        "add_alias" => ProjectEdit::AddAlias {
            id,
            seen,
            alias: text_of(body, "alias")?.to_owned(),
        },
        "remove_alias" => ProjectEdit::RemoveAlias {
            id,
            seen,
            alias: text_of(body, "alias")?.to_owned(),
        },
        "set_parent" => {
            let parent = match &body["parent"] {
                Value::Null => None,
                Value::String(name) => Some(find(name).ok_or(Failure::NotFound)?.id),
                _ => return Err(invalid("parent")),
            };
            ProjectEdit::SetParent { id, seen, parent }
        }
        _ => return Err(invalid("op")),
    };
    outcome(backend.edit_project(edit))
}

/// `{"op":"rename"|"merge"|"delete","tag":<name>,"to":<name>}` (`to` is the new name, or the tag
/// that takes the other's place).
pub(crate) fn tag_write(backend: &dyn WebBackend, body: &Value) -> Write {
    let op = text_of(body, "op")?;
    let chips = backend.tags();
    let find = |name: &str| chips.iter().find(|c| key(&c.title) == key(name));
    let chip = find(text_of(body, "tag")?).ok_or(Failure::NotFound)?;
    let (id, seen) = (chip.id, seen_of(body, chip.changed)?);
    let edit = match op {
        "rename" => TagEdit::Rename {
            id,
            seen,
            title: text_of(body, "to")?.to_owned(),
        },
        "merge" => TagEdit::Merge {
            id,
            seen,
            into: find(text_of(body, "to")?).ok_or(Failure::NotFound)?.id,
        },
        "delete" => TagEdit::Delete { id, seen },
        _ => return Err(invalid("op")),
    };
    outcome(backend.edit_tag(edit))
}

// --- questions and memos --------------------------------------------------------------------------

fn reply(done: WebReply) -> Write {
    match done {
        WebReply::Saved | WebReply::SavedAs(_) | WebReply::Deleted => ok(Value::Null),
        WebReply::AlreadyGone => Err(Failure::NotFound.into()),
        WebReply::InUse => Err(Fail::Refused("in_use".to_owned())),
        WebReply::HasItems { .. } => Err(Fail::Refused("has_items".to_owned())),
        WebReply::Full => Err(Fail::Refused("full".to_owned())),
        WebReply::ChangedSince => Err(Fail::Stale(Vec::new())),
        WebReply::Invalid(_) => Err(invalid("invalid")),
        WebReply::Failed => Err(Failure::Unavailable.into()),
    }
}

/// A waiting question: `yes`, `pick` (`{"n":1}` or `2`, the small hours' two days) or `drop`.
pub(crate) fn question_write(
    backend: &dyn WebBackend,
    number: u32,
    action: Action,
    body: &Value,
) -> Write {
    let id = QuestionId::new(number).ok_or(Failure::NotFound)?;
    reply(match action {
        Action::Yes => backend.yes_question(id),
        Action::Drop => backend.drop_question(id),
        Action::Pick => {
            let n = body["n"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| invalid("n"))?;
            backend.pick_question(id, n)
        }
        _ => return Err(invalid("action")),
    })
}

/// A memo: `process-again` or `delete` (with its recording and transcript; a memo that made tasks
/// or events is refused as the page's delete is, `has_items`).
pub(crate) fn memo_write(backend: &dyn WebBackend, id: RecordingId, action: Action) -> Write {
    reply(match action {
        Action::ProcessAgain => backend.process_again(id),
        Action::Delete => backend.delete(id),
        _ => return Err(invalid("action")),
    })
}
