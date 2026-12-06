// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! MCP over Streamable HTTP, `POST /mcp`: the API's data as nine read-only tools.
//!
//! Reached only after the gate (a valid bearer token on the home network, the token lockout),
//! so it never looks at a token. JSON answers only: no SSE, no session, `GET` and `DELETE` are 405.
//! A request that names an `Origin` other than the device is 403 (DNS rebinding).
//!
//! * **`2026-07-28`** (stateless): `MCP-Protocol-Version` equal to the `_meta` version, `Mcp-Method`
//!   (and `Mcp-Name` for `tools/call`) equal to the body, else `-32020`; `_meta` carries the
//!   version and the client's capabilities, else `-32602`; `server/discover`, `tools/list` (with
//!   `ttlMs` and `cacheScope`), `tools/call`; every result has `resultType: "complete"`.
//! * **`2025-11-25`**: `initialize` answered without a session id, `notifications/initialized` and
//!   any other notification 202, `ping`, `tools/list`, `tools/call`.
//! * Any other version is `-32022` listing `K_MCP_VERSIONS`.
//!
//! A tool runs the API's own read (`api::*_read`, `api::memos::*_read`) and answers its JSON twice,
//! as `structuredContent` and as the one text item. The JSON is held once (a page of 50 memos or one
//! memo with its transcript) and the answer is written in pieces; the text copy is escaped on the fly.
//! An error of a tool (a bad argument, no such memo, the agenda not in memory) is a result with
//! `isError`; a word of the request is never echoed but the version in `-32022`.
//!
//! `Origin` not the device gives 403 (`guard::origin_is_device`); the nine read-only tools
//! (`TOOLS`) call the API's reads, which return `Read = Result<Body, Failure>`
//! (`api::{status,tasks,events,questions,projects,tags}_read`, `memos::{list_read, one_read,
//! transcript_of}`); `Answer` writes the JSON twice (`structuredContent` and the escaped text) in
//! pieces; `Form::from_pairs`, `routes::filter_in` and `StatusCode::ACCEPTED` come with it.

use std::io;
use std::sync::Arc;

use nota_core::outlet::wire::json::{from_slice, json, to_vec, Value};
use nota_core::params::{K_MCP_VERSIONS, K_OUT_FORMAT};
use nota_core::recording::RecordingId;

use super::api::write::{self as writes, Action, Fail};
use super::api::{self, memos, Failure, Read};
use crate::backend::WebBackend;
use crate::guard::{origin_is_device, parse_id};
use crate::http::{Body, Form, Method, Producer, Request, Response, StatusCode};
use nota_core::auth::Scope;
use nota_core::outlet::wire::{CommandOp, ItemKind};

const PATH: &str = "/mcp";

/// The stateless version and the one with `initialize` (`K_MCP_VERSIONS`, newest first).
const STATELESS: &str = K_MCP_VERSIONS[0];
const LEGACY: &str = K_MCP_VERSIONS[1];

/// How long a client may keep the list of tools and the discovery answer (`ttlMs`).
const LIST_TTL_MS: u64 = 60_000;
/// The longest version the `-32022` answer repeats.
const VERSION_ECHO: usize = 32;

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str = "Read-only access to a microNOTA voice device: its memos with their \
transcripts and results, tasks, events, projects, tags, waiting questions and status. The device \
answers only while its web mode is on.";

const INSTRUCTIONS_WRITE: &str = "Read and write access to a microNOTA voice device: its memos with their \
transcripts and results, tasks, events, projects, tags, waiting questions and status, and tools that \
change them. Read an item first and send back its `changed` value as `seen` when you change or \
delete it; a stale `seen` changes nothing. The device answers only while its web mode is on.";

/// Which protocol the request speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Stateless,
    Legacy,
}

/// A refusal in JSON-RPC's words; `status` is the HTTP status that carries it.
struct Fault {
    status: StatusCode,
    code: i64,
    message: &'static str,
    data: Option<Value>,
}

impl Fault {
    fn new(status: StatusCode, code: i64, message: &'static str) -> Fault {
        Fault {
            status,
            code,
            message,
            data: None,
        }
    }

    /// A malformed envelope or header: HTTP 400.
    fn bad(code: i64, message: &'static str) -> Fault {
        Fault::new(StatusCode::BAD_REQUEST, code, message)
    }

    /// An error of the call itself travels in an HTTP 200.
    fn call(code: i64, message: &'static str) -> Fault {
        Fault::new(StatusCode::OK, code, message)
    }

    fn response(self, id: Option<&Value>) -> Response {
        let mut error = json!({"code": self.code, "message": self.message});
        if let Some(data) = self.data {
            error["data"] = data;
        }
        let body =
            json!({"jsonrpc": "2.0", "id": id.cloned().unwrap_or(Value::Null), "error": error});
        reply(self.status, &body)
    }
}

fn reply(status: StatusCode, body: &Value) -> Response {
    api::json_head(status).body(Body::Bytes(to_vec(body).unwrap_or_default()))
}

/// `None` for a path that is not `/mcp`.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    if request.path() != PATH {
        return None;
    }
    Some(if request.method() != Method::Post {
        api::error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed").header("Allow", "POST")
    } else if !origin_is_device(request.head()) {
        api::error(StatusCode::FORBIDDEN, "forbidden")
    } else {
        handle(request, backend)
    })
}

/// One JSON-RPC message of the body.
struct Message {
    /// `None` for a notification.
    id: Option<Value>,
    method: String,
    params: Value,
}

/// What the body is.
enum Parsed {
    Message(Message),
    /// A response of the client to a request of ours: there is none, so nothing to do (202).
    Ignored,
}

fn parse(body: &[u8]) -> Result<Parsed, Fault> {
    let Ok(value) = from_slice::<Value>(body) else {
        return Err(Fault::bad(PARSE_ERROR, "parse error"));
    };
    let Value::Object(mut map) = value else {
        return Err(Fault::bad(INVALID_REQUEST, "one request object expected"));
    };
    if map.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(Fault::bad(INVALID_REQUEST, "not a JSON-RPC 2.0 message"));
    }
    let id = match map.remove("id") {
        None => None,
        Some(id @ Value::String(_)) => Some(id),
        Some(id) if id.is_i64() || id.is_u64() => Some(id),
        Some(_) => {
            return Err(Fault::bad(
                INVALID_REQUEST,
                "the id is a string or an integer",
            ))
        }
    };
    let Some(Value::String(method)) = map.remove("method") else {
        let answer = map.contains_key("result") || map.contains_key("error");
        return if answer {
            Ok(Parsed::Ignored)
        } else {
            Err(Fault::bad(INVALID_REQUEST, "no method"))
        };
    };
    Ok(Parsed::Message(Message {
        id,
        method,
        params: map.remove("params").unwrap_or(Value::Null),
    }))
}

fn handle(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let message = match parse(request.body()) {
        Ok(Parsed::Message(message)) => message,
        Ok(Parsed::Ignored) => return Response::new(StatusCode::ACCEPTED),
        Err(fault) => return fault.response(None),
    };
    let Message { id, method, params } = message;
    let checked = mode_of(request, &params).and_then(|mode| {
        if mode == Mode::Stateless {
            stateless_headers(request, &method, &params)?;
        }
        Ok(mode)
    });
    let mode = match checked {
        Ok(mode) => mode,
        Err(fault) => return fault.response(id.as_ref()),
    };
    let Some(id) = id else {
        return Response::new(StatusCode::ACCEPTED);
    };
    let scope = request.scope();
    dispatch(backend, scope, mode, &id, &method, &params)
        .unwrap_or_else(|fault| fault.response(Some(&id)))
}

// --- the version and the headers ----------------------------------------------------------------

/// The protocol of the request: the `MCP-Protocol-Version` header, which must equal the version in
/// `_meta` when the body names one; no version at all is `2025-11-25` (an `initialize`, or a client
/// that sends no header).
fn mode_of(request: &Request<'_>, params: &Value) -> Result<Mode, Fault> {
    let header = request.header("mcp-protocol-version").map(str::trim);
    let meta = params["_meta"][META_VERSION].as_str();
    if meta.is_some() && header != meta {
        return Err(Fault::bad(
            HEADER_MISMATCH,
            "the version header and the body differ",
        ));
    }
    match header {
        None => Ok(Mode::Legacy),
        Some(STATELESS) => Ok(Mode::Stateless),
        Some(LEGACY) => Ok(Mode::Legacy),
        Some(other) => {
            let mut fault = Fault::bad(UNSUPPORTED_VERSION, "unsupported protocol version");
            let mut data = json!({"supported": K_MCP_VERSIONS});
            if other.len() <= VERSION_ECHO {
                data["requested"] = Value::from(other);
            }
            fault.data = Some(data);
            Err(fault)
        }
    }
}

/// `Mcp-Method` equals the body's method; `Mcp-Name` equals the tool of a `tools/call` and is
/// absent otherwise; `_meta` holds the version and the client's capabilities.
fn stateless_headers(request: &Request<'_>, method: &str, params: &Value) -> Result<(), Fault> {
    let mismatch = || Fault::bad(HEADER_MISMATCH, "the headers and the body differ");
    if request.header("mcp-method").map(str::trim) != Some(method) {
        return Err(mismatch());
    }
    let name = (method == "tools/call")
        .then(|| params["name"].as_str())
        .flatten();
    if request.header("mcp-name").map(str::trim) != name {
        return Err(mismatch());
    }
    let meta = &params["_meta"];
    if meta[META_VERSION].as_str() != Some(STATELESS) || !meta[META_CAPABILITIES].is_object() {
        return Err(Fault::bad(
            INVALID_PARAMS,
            "_meta needs the protocol version and the client capabilities",
        ));
    }
    Ok(())
}

// --- the methods ----------------------------------------------------------------------------------

fn dispatch(
    backend: &dyn WebBackend,
    scope: Option<Scope>,
    mode: Mode,
    id: &Value,
    method: &str,
    params: &Value,
) -> Result<Response, Fault> {
    let result = match (mode, method) {
        (Mode::Legacy, "initialize") => json!({
            "protocolVersion": LEGACY,
            "capabilities": capabilities(),
            "serverInfo": server_info(),
            "instructions": instructions(scope),
        }),
        (Mode::Legacy, "ping") => json!({}),
        (Mode::Stateless, "server/discover") => json!({
            "supportedVersions": K_MCP_VERSIONS,
            "capabilities": capabilities(),
            "instructions": instructions(scope),
            "ttlMs": LIST_TTL_MS,
            "cacheScope": "private",
            "_meta": {META_SERVER: server_info()},
        }),
        (_, "tools/list") => tools_list(mode, scope),
        (_, "tools/call") => return call(backend, scope, mode, id, params),
        _ => return Err(Fault::call(METHOD_NOT_FOUND, "method not found")),
    };
    Ok(result_reply(mode, id, result))
}

fn instructions(scope: Option<Scope>) -> &'static str {
    if scope == Some(Scope::Write) {
        INSTRUCTIONS_WRITE
    } else {
        INSTRUCTIONS
    }
}

fn capabilities() -> Value {
    json!({"tools": {"listChanged": false}})
}

fn server_info() -> Value {
    json!({"name": "microNOTA", "version": env!("CARGO_PKG_VERSION")})
}

/// A small result in one piece; the stateless version adds `resultType`.
fn result_reply(mode: Mode, id: &Value, mut result: Value) -> Response {
    if mode == Mode::Stateless {
        result["resultType"] = Value::from("complete");
    }
    reply(
        StatusCode::OK,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

// --- the tools --------------------------------------------------------------------------------------

/// The kind of value an argument takes.
#[derive(Clone, Copy)]
enum Kind {
    Text,
    /// A positive whole number.
    Number,
}

/// One argument of a tool, and the name the API's query calls it.
struct Arg {
    name: &'static str,
    query: &'static str,
    kind: Kind,
    required: bool,
    about: &'static str,
    values: &'static [&'static str],
}

impl Arg {
    const fn text(name: &'static str, query: &'static str, about: &'static str) -> Arg {
        Arg {
            name,
            query,
            kind: Kind::Text,
            required: false,
            about,
            values: &[],
        }
    }

    const fn number(name: &'static str, about: &'static str) -> Arg {
        Arg {
            name,
            query: name,
            kind: Kind::Number,
            required: false,
            about,
            values: &[],
        }
    }

    const fn required(mut self) -> Arg {
        self.required = true;
        self
    }

    const fn one_of(mut self, values: &'static [&'static str]) -> Arg {
        self.values = values;
        self
    }

    fn schema(&self) -> Value {
        let mut schema = match self.kind {
            Kind::Text => json!({"type": "string", "description": self.about}),
            Kind::Number => json!({"type": "integer", "minimum": 1, "description": self.about}),
        };
        if !self.values.is_empty() {
            schema["enum"] = json!(self.values);
        }
        schema
    }
}

type Run = fn(&dyn WebBackend, &Form) -> Read;

struct Tool {
    name: &'static str,
    about: &'static str,
    args: &'static [Arg],
    run: Run,
}

const PAGE: Arg = Arg::number(
    "page",
    "The page, from 1; a list says the number of the next one.",
);
const FROM: Arg = Arg::text(
    "from",
    "from",
    "First day, YYYY-MM-DD (local days, both ends in).",
);
const TO: Arg = Arg::text("to", "to", "Last day, YYYY-MM-DD.");
const ID: Arg = Arg::number("id", "The memo's number.").required();

/// The nine tools, in the order `tools/list` gives them. None of them changes anything.
const TOOLS: [Tool; 9] = [
    Tool {
        name: "get_status",
        about: "The device: firmware, time, battery, storage, transcription, outlet and the last syncs.",
        args: &[],
        run: |backend, _| api::status_read(backend),
    },
    Tool {
        name: "list_memos",
        about: "Memos, newest first, 50 to a page, with their results.",
        args: &[
            PAGE,
            FROM,
            TO,
            Arg::text("tag", "tag", "Only memos with this tag."),
            Arg::text("project", "project", "Only memos of this project."),
            Arg::text("text", "q", "Only memos whose title, summary or tags hold this text."),
        ],
        run: |backend, query| memos::list_read(query, backend),
    },
    Tool {
        name: "get_memo",
        about: "One memo: its record, result and whole transcript.",
        args: &[ID],
        run: |backend, query| memos::one_read(backend, id_of(query)?),
    },
    Tool {
        name: "get_transcript",
        about: "The words of one memo's transcript; text is null where there is none.",
        args: &[ID],
        run: |backend, query| transcript(backend, id_of(query)?),
    },
    Tool {
        name: "list_tasks",
        about: "Tasks in the order of their numbers, 50 to a page; open ones unless state says else.",
        args: &[
            Arg::text("state", "state", "open (the default), done or all.")
                .one_of(&["open", "done", "all"]),
            Arg::text("project", "project", "Only tasks of this project."),
            Arg::text("tag", "tag", "Only tasks with this tag."),
            PAGE,
        ],
        run: |backend, query| api::tasks_read(query, backend),
    },
    Tool {
        name: "list_events",
        about: "Calendar events on the days from to to, by the time they begin, 50 to a page.",
        args: &[FROM, TO, PAGE],
        run: |backend, query| api::events_read(query, backend),
    },
    Tool {
        name: "list_projects",
        about: "Every project with its counts.",
        args: &[],
        run: |backend, _| api::projects_read(backend),
    },
    Tool {
        name: "list_tags",
        about: "Every tag with its counts.",
        args: &[],
        run: |backend, _| api::tags_read(backend),
    },
    Tool {
        name: "list_questions",
        about: "The questions the device waits to have answered, oldest first.",
        args: &[],
        run: |backend, _| api::questions_read(backend),
    },
];

// --- the write tools (a token with the write scope) -----------------------------------------------

struct WriteTool {
    name: &'static str,
    about: &'static str,
    /// Deletes or merges: the client should ask the user first.
    destructive: bool,
    idempotent: bool,
    schema: fn() -> Value,
    run: fn(&dyn WebBackend, &Value) -> writes::Write,
}

impl WriteTool {
    fn listed(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.about,
            "inputSchema": (self.schema)(),
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": self.destructive,
                "idempotentHint": self.idempotent,
                "openWorldHint": false,
            },
        })
    }
}

const TASK_FIELDS: &str = "Task fields (only the named ones change): title, description, due \
{\"date\":\"YYYY-MM-DD\",\"time\":\"HH:MM\"} (time optional; null clears), priority 0 to 5, project \
(a name that exists), tags (names that exist, the whole list), reminders (the whole list, each \
{\"before\":minutes} or {\"at\":{\"date\":\"…\",\"time\":\"…\"}}). Dates are the device's local time.";
const EVENT_FIELDS: &str = "Event fields (only the named ones change): title, start \
{\"date\":\"YYYY-MM-DD\",\"time\":\"HH:MM\"} (null clears), end {\"until\":{\"date\":\"…\",\"time\":\"…\"}} or \
{\"minutes\":45}, place, people (a list of names), notes, reminders (as for a task). Dates are the \
device's local time.";
const SEEN: &str = "The item's `changed` value exactly as you read it.";

fn item_schema(fields: bool, seen: bool, id: bool, about: &'static str) -> Value {
    let mut properties = json!({});
    let mut required: Vec<&str> = Vec::new();
    if id {
        properties["id"] =
            json!({"type": "integer", "minimum": 1, "description": "The item's number."});
        required.push("id");
    }
    if seen {
        properties["seen"] = json!({"type": "string", "description": SEEN});
        required.push("seen");
    }
    if fields {
        properties["fields"] = json!({"type": "object", "description": about});
        required.push("fields");
    }
    json!({"type": "object", "additionalProperties": false, "properties": properties, "required": required})
}

/// The arguments of a write tool: the item's number goes to the path of the REST call, the rest is the body.
fn item_tool(
    backend: &dyn WebBackend,
    kind: ItemKind,
    op: CommandOp,
    args: &Value,
) -> writes::Write {
    let id = match (&args["id"], op) {
        (Value::Null, CommandOp::Create) => None,
        (number, _) => Some(
            number
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or(Fail::Plain(Failure::BadRequest))?,
        ),
    };
    let mut body = args.clone();
    if let Some(map) = body.as_object_mut() {
        map.remove("id");
        map.remove("done");
    }
    writes::item_write(backend, kind, op, id, &body)
}

fn done_op(args: &Value) -> CommandOp {
    if args["done"].as_bool().unwrap_or(true) {
        CommandOp::Done
    } else {
        CommandOp::Reopen
    }
}

const WRITES: [WriteTool; 11] = [
    WriteTool {
        name: "create_task",
        about: "Make a task. Needs fields.title.",
        destructive: false,
        idempotent: false,
        schema: || item_schema(true, false, false, TASK_FIELDS),
        run: |backend, args| item_tool(backend, ItemKind::Task, CommandOp::Create, args),
    },
    WriteTool {
        name: "update_task",
        about: "Change fields of a task; send the id and the task's `changed` value as seen.",
        destructive: false,
        idempotent: true,
        schema: || item_schema(true, true, true, TASK_FIELDS),
        run: |backend, args| item_tool(backend, ItemKind::Task, CommandOp::Change, args),
    },
    WriteTool {
        name: "set_task_done",
        about: "Mark a task done (done true, the default) or open again (done false).",
        destructive: false,
        idempotent: true,
        schema: || {
            let mut schema = item_schema(false, true, true, "");
            schema["properties"]["done"] = json!({"type": "boolean", "description": "true (the default) finishes the task, false reopens it."});
            schema
        },
        run: |backend, args| item_tool(backend, ItemKind::Task, done_op(args), args),
    },
    WriteTool {
        name: "delete_task",
        about: "Delete a task (a task of a series: that instance).",
        destructive: true,
        idempotent: true,
        schema: || item_schema(false, true, true, ""),
        run: |backend, args| item_tool(backend, ItemKind::Task, CommandOp::Delete, args),
    },
    WriteTool {
        name: "create_event",
        about: "Make a calendar event. Needs fields.title.",
        destructive: false,
        idempotent: false,
        schema: || item_schema(true, false, false, EVENT_FIELDS),
        run: |backend, args| item_tool(backend, ItemKind::Event, CommandOp::Create, args),
    },
    WriteTool {
        name: "update_event",
        about: "Change fields of an event; send the id and the event's `changed` value as seen.",
        destructive: false,
        idempotent: true,
        schema: || item_schema(true, true, true, EVENT_FIELDS),
        run: |backend, args| item_tool(backend, ItemKind::Event, CommandOp::Change, args),
    },
    WriteTool {
        name: "delete_event",
        about: "Delete a calendar event.",
        destructive: true,
        idempotent: true,
        schema: || item_schema(false, true, true, ""),
        run: |backend, args| item_tool(backend, ItemKind::Event, CommandOp::Delete, args),
    },
    WriteTool {
        name: "edit_project",
        about: "Make or change a project, named by `project`. op: create (name, description), rename (to), archive (archived, default true), merge (into, alias), delete (its tasks go to Inbox), add_alias or remove_alias (alias), set_parent (parent: a project name, or null).",
        destructive: true,
        idempotent: false,
        schema: || json!({"type": "object", "additionalProperties": false,
            "properties": {
                "op": {"type": "string", "enum": ["create", "rename", "archive", "merge", "delete", "add_alias", "remove_alias", "set_parent"]},
                "project": {"type": "string"}, "name": {"type": "string"}, "to": {"type": "string"},
                "description": {"type": "string"}, "archived": {"type": "boolean"}, "into": {"type": "string"},
                "alias": {}, "parent": {"type": ["string", "null"]},
                "seen": {"type": "string", "description": "Optional: the project's stamp; left out, the current one is used."}},
            "required": ["op"]}),
        run: writes::project_write,
    },
    WriteTool {
        name: "edit_tag",
        about: "Change a tag, named by `tag`. op: rename (to: the new name), merge (to: the tag that takes its place), delete.",
        destructive: true,
        idempotent: false,
        schema: || json!({"type": "object", "additionalProperties": false,
            "properties": {
                "op": {"type": "string", "enum": ["rename", "merge", "delete"]},
                "tag": {"type": "string"}, "to": {"type": "string"},
                "seen": {"type": "string", "description": "Optional: the tag's stamp; left out, the current one is used."}},
            "required": ["op", "tag"]}),
        run: writes::tag_write,
    },
    WriteTool {
        name: "answer_question",
        about: "Answer a waiting question: yes (when it has one candidate), pick (n: 1 or 2, a day), or drop it.",
        destructive: false,
        idempotent: false,
        schema: || json!({"type": "object", "additionalProperties": false,
            "properties": {
                "id": {"type": "integer", "minimum": 1},
                "action": {"type": "string", "enum": ["yes", "pick", "drop"]},
                "n": {"type": "integer", "enum": [1, 2]}},
            "required": ["id", "action"]}),
        run: |backend, args| {
            let id = args["id"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or(Fail::Plain(Failure::BadRequest))?;
            let action = match args["action"].as_str() {
                Some("yes") => Action::Yes,
                Some("pick") => Action::Pick,
                Some("drop") => Action::Drop,
                _ => return Err(Fail::Plain(Failure::BadRequest)),
            };
            writes::question_write(backend, id, action, args)
        },
    },
    WriteTool {
        name: "memo_action",
        about: "Process a memo again (action process_again: its transcription or organising is queued) or delete it with its recording and transcript (action delete; refused when it made tasks or events).",
        destructive: true,
        idempotent: false,
        schema: || json!({"type": "object", "additionalProperties": false,
            "properties": {
                "id": {"type": "integer", "minimum": 1, "description": "The memo's number."},
                "action": {"type": "string", "enum": ["process_again", "delete"]}},
            "required": ["id", "action"]}),
        run: |backend, args| {
            let id = args["id"]
                .as_u64()
                .and_then(|n| parse_id(&n.to_string()))
                .ok_or(Fail::Plain(Failure::BadRequest))?;
            match args["action"].as_str() {
                Some("process_again") => writes::memo_write(backend, id, Action::ProcessAgain),
                Some("delete") => writes::memo_write(backend, id, Action::Delete),
                _ => Err(Fail::Plain(Failure::BadRequest)),
            }
        },
    },
];

/// A write tool's call: refused for a token that may only read, else its answer as a read's.
fn write_call(
    backend: &dyn WebBackend,
    scope: Option<Scope>,
    mode: Mode,
    id: &Value,
    tool: &WriteTool,
    arguments: &Value,
) -> Response {
    let done = if scope == Some(Scope::Write) {
        (tool.run)(backend, arguments)
    } else {
        Err(Fail::Forbidden)
    };
    match done
        .map_err(|fail| fail.json())
        .and_then(|body| drain(body).map_err(|f| f.word().as_bytes().to_vec()))
    {
        Ok(json) => tool_result(mode, id, json),
        Err(text) => {
            let text = String::from_utf8_lossy(&text).into_owned();
            let result = json!({"content": [{"type": "text", "text": text}], "isError": true});
            result_reply(mode, id, result)
        }
    }
}

fn tools_list(mode: Mode, scope: Option<Scope>) -> Value {
    let mut tools: Vec<Value> = TOOLS
        .iter()
        .map(|tool| {
            let properties: Vec<(&str, Value)> = tool
                .args
                .iter()
                .map(|arg| (arg.name, arg.schema()))
                .collect();
            let required: Vec<&str> = tool
                .args
                .iter()
                .filter(|arg| arg.required)
                .map(|arg| arg.name)
                .collect();
            let mut schema = json!({"type": "object", "additionalProperties": false});
            schema["properties"] = properties.into_iter().collect::<Value>();
            if !required.is_empty() {
                schema["required"] = json!(required);
            }
            json!({
                "name": tool.name,
                "description": tool.about,
                "inputSchema": schema,
                "annotations": {
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false,
                },
            })
        })
        .collect();
    if scope == Some(Scope::Write) {
        tools.extend(WRITES.iter().map(WriteTool::listed));
    }
    let mut list = json!({"tools": tools});
    if mode == Mode::Stateless {
        list["ttlMs"] = Value::from(LIST_TTL_MS);
        list["cacheScope"] = Value::from("private");
    }
    list
}

/// The arguments of a call as the query the API's read takes. A name no argument has, a value of
/// the wrong kind or a missing required one is a bad request.
fn arguments(tool: &Tool, given: &Value) -> Result<Form, Failure> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    match given {
        Value::Null => {}
        Value::Object(map) => {
            for (name, value) in map {
                let arg = tool
                    .args
                    .iter()
                    .find(|arg| arg.name == name)
                    .ok_or(Failure::BadRequest)?;
                let text = match (arg.kind, value) {
                    (_, Value::Null) => continue,
                    (Kind::Text, Value::String(text)) => text.clone(),
                    (Kind::Number, number @ Value::Number(_)) => {
                        number.as_u64().ok_or(Failure::BadRequest)?.to_string()
                    }
                    _ => return Err(Failure::BadRequest),
                };
                pairs.push((arg.query.to_owned(), text));
            }
        }
        _ => return Err(Failure::BadRequest),
    }
    let missing = tool
        .args
        .iter()
        .any(|arg| arg.required && !pairs.iter().any(|(name, _)| name == arg.query));
    if missing {
        return Err(Failure::BadRequest);
    }
    Ok(Form::from_pairs(pairs))
}

fn id_of(query: &Form) -> Result<RecordingId, Failure> {
    query
        .get("id")
        .and_then(parse_id)
        .ok_or(Failure::BadRequest)
}

/// `{"format":1,"id":n,"text":"…"|null}`.
fn transcript(backend: &dyn WebBackend, id: RecordingId) -> Read {
    let text = memos::transcript_of(backend, id)?;
    let mut body = format!(
        "{{\"format\":{K_OUT_FORMAT},\"id\":{},\"text\":",
        id.number()
    )
    .into_bytes();
    match text {
        Some(text) => body.extend(to_vec(&text).map_err(|_| Failure::ReadFailed)?),
        None => body.extend_from_slice(b"null"),
    }
    body.push(b'}');
    Ok(Body::Bytes(body))
}

fn call(
    backend: &dyn WebBackend,
    scope: Option<Scope>,
    mode: Mode,
    id: &Value,
    params: &Value,
) -> Result<Response, Fault> {
    let Some(name) = params["name"].as_str() else {
        return Err(Fault::call(INVALID_PARAMS, "a tool name is needed"));
    };
    if let Some(tool) = WRITES.iter().find(|tool| tool.name == name) {
        return Ok(write_call(
            backend,
            scope,
            mode,
            id,
            tool,
            &params["arguments"],
        ));
    }
    let Some(tool) = TOOLS.iter().find(|tool| tool.name == name) else {
        return Err(Fault::call(INVALID_PARAMS, "unknown tool"));
    };
    let read = arguments(tool, &params["arguments"]).and_then(|query| (tool.run)(backend, &query));
    Ok(match read.and_then(drain) {
        Ok(json) => tool_result(mode, id, json),
        Err(failure) => {
            let text = json!({"error": failure.word()}).to_string();
            let result = json!({"content": [{"type": "text", "text": text}], "isError": true});
            result_reply(mode, id, result)
        }
    })
}

/// A read's body, whole.
fn drain(body: Body) -> Result<Vec<u8>, Failure> {
    match body {
        Body::Bytes(bytes) => Ok(bytes),
        Body::Empty => Ok(Vec::new()),
        Body::Chunked(mut producer) => {
            let mut all = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match producer.fill(&mut buf) {
                    Ok(0) => return Ok(all),
                    Ok(n) => all.extend_from_slice(&buf[..n]),
                    Err(_) => return Err(Failure::ReadFailed),
                }
            }
        }
        Body::Static(_) | Body::Stream { .. } | Body::Sized { .. } => Err(Failure::ReadFailed),
    }
}

// --- the answer in pieces -----------------------------------------------------------------------------

/// A piece of the answer.
enum Part {
    Raw(Vec<u8>),
    /// The tool's JSON as it is.
    Json(Arc<Vec<u8>>),
    /// The same JSON as the contents of a JSON string.
    Quoted(Arc<Vec<u8>>),
}

impl Part {
    fn bytes(&self) -> &[u8] {
        match self {
            Part::Raw(bytes) => bytes,
            Part::Json(bytes) | Part::Quoted(bytes) => bytes,
        }
    }
}

/// `{"jsonrpc":"2.0","id":…,"result":{…"content":[{"type":"text","text":"<json>"}],
/// "structuredContent":<json>,"isError":false}}`, written as the buffer has room.
struct Answer {
    parts: Vec<Part>,
    part: usize,
    at: usize,
    escape: [u8; 6],
    escape_len: usize,
    escape_at: usize,
}

fn tool_result(mode: Mode, id: &Value, json: Vec<u8>) -> Response {
    let json = Arc::new(json);
    let kind = if mode == Mode::Stateless {
        r#""resultType":"complete","#
    } else {
        ""
    };
    let mut head = br#"{"jsonrpc":"2.0","id":"#.to_vec();
    head.extend(to_vec(id).unwrap_or_default());
    head.extend_from_slice(
        format!(r#","result":{{{kind}"content":[{{"type":"text","text":""#).as_bytes(),
    );
    let answer = Answer {
        parts: vec![
            Part::Raw(head),
            Part::Quoted(Arc::clone(&json)),
            Part::Raw(br#""}],"structuredContent":"#.to_vec()),
            Part::Json(json),
            Part::Raw(br#","isError":false}}"#.to_vec()),
        ],
        part: 0,
        at: 0,
        escape: [0; 6],
        escape_len: 0,
        escape_at: 0,
    };
    api::json_head(StatusCode::OK).body(Body::Chunked(Box::new(answer)))
}

/// The escape of a byte inside a JSON string, if it needs one.
fn escaped(byte: u8) -> Option<([u8; 6], usize)> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let short = match byte {
        b'"' => b'"',
        b'\\' => b'\\',
        b'\n' => b'n',
        b'\r' => b'r',
        b'\t' => b't',
        0x20.. => return None,
        _ => {
            let digits = [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]];
            return Some(([b'\\', b'u', b'0', b'0', digits[0], digits[1]], 6));
        }
    };
    Some(([b'\\', short, 0, 0, 0, 0], 2))
}

impl Producer for Answer {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            if self.escape_at < self.escape_len {
                buf[n] = self.escape[self.escape_at];
                self.escape_at += 1;
                n += 1;
                continue;
            }
            let Some(part) = self.parts.get(self.part) else {
                break;
            };
            let bytes = part.bytes();
            let Some(&next) = bytes.get(self.at) else {
                self.part += 1;
                self.at = 0;
                continue;
            };
            if matches!(part, Part::Quoted(_)) {
                if let Some((escape, len)) = escaped(next) {
                    self.escape = escape;
                    self.escape_len = len;
                    self.escape_at = 0;
                    self.at += 1;
                    continue;
                }
                let run = bytes[self.at..]
                    .iter()
                    .take(buf.len() - n)
                    .take_while(|b| escaped(**b).is_none())
                    .count();
                buf[n..n + run].copy_from_slice(&bytes[self.at..self.at + run]);
                self.at += run;
                n += run;
            } else {
                let run = (bytes.len() - self.at).min(buf.len() - n);
                buf[n..n + run].copy_from_slice(&bytes[self.at..self.at + run]);
                self.at += run;
                n += run;
            }
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests;
