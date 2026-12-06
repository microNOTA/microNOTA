// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field table of the published format and the schema files generated from it.
//!
//! `docs/outlet/schema/*.json` is JSON Schema 2020-12, written from the table below the way
//! the organiser's schemas are: after changing the table or a description run
//! `UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::` and then the tests again. A file that is not
//! what the table generates fails; so does a table that takes something away from the file on disk
//! (a removed property or value, a changed type, a rule that got stricter for the reader) unless
//! `K_OUT_FORMAT` rose (`compat`): within one version the format only grows.
//!
//! `compat` fails on a removal or a changed type unless `K_OUT_FORMAT` rose, `validate` is our checker of the
//! schema subset, `conforms` checks the encoder and `docs/outlet/examples/` against the files.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::Value;

use super::compat::{self, Dir};
use crate::params::K_OUT_FORMAT;

// --- The table -------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(super) enum Ty {
    Str,
    Int,
    Bool,
    /// Any value.
    Any,
    /// A string in a JSON Schema `format` (`date-time`, `date`).
    Fmt(&'static str),
    /// One string.
    Lit(&'static str),
    /// `K_OUT_FORMAT`.
    Format,
    Enum(&'static [&'static str]),
    Arr(&'static Ty),
    Obj(&'static [Field]),
    /// An object whose other keys depend on one of its strings (`if` / `then`).
    Cond(&'static [Field], &'static [Cond]),
    /// Or `null`.
    Null(&'static Ty),
    /// One of the table's named shapes.
    Ref(&'static str),
    /// Exactly one of the shapes.
    OneOf(&'static [Ty]),
}

#[derive(Clone, Copy)]
pub(super) struct Field {
    pub name: &'static str,
    pub ty: Ty,
    pub required: bool,
    pub desc: &'static str,
}

/// When `prop` is one of `is`, the object also has `then`.
#[derive(Clone, Copy)]
pub(super) struct Cond {
    pub prop: &'static str,
    pub is: &'static [&'static str],
    pub then: &'static [Field],
}

const fn req(name: &'static str, ty: Ty, desc: &'static str) -> Field {
    Field {
        name,
        ty,
        required: true,
        desc,
    }
}

const fn opt(name: &'static str, ty: Ty, desc: &'static str) -> Field {
    Field {
        name,
        ty,
        required: false,
        desc,
    }
}

pub(super) struct Def {
    pub name: &'static str,
    pub desc: &'static str,
    pub ty: Ty,
}

const EVENT_KINDS: &[&str] = &[
    "memo.recorded",
    "memo.transcribed",
    "memo.organised",
    "memo.deleted",
    "task.changed",
    "event.changed",
    "question.settled",
];
const MEMO_KINDS: &[&str] = &[
    "memo.recorded",
    "memo.transcribed",
    "memo.organised",
    "memo.deleted",
];
const OPS: &[&str] = &[
    "created", "changed", "done", "reopened", "deleted", "undone", "snapshot",
];
const SOURCES: &[&str] = &["voice", "device", "page", "outlet", "connector"];
const CONNECTION_WORDS: &[&str] = &["calendar", "tasks"];
const KIND_WORDS: &[&str] = &["caldav", "microsoft", "google"];
const REQUEST_TYPES: &[&str] = &["delivery", "pull", "test"];
const ORIGINS: &[&str] = &["explicit", "relative", "unknown"];
const REMINDER_STATES: &[&str] = &["pending", "snoozed", "dismissed", "alerted", "missed"];
const DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const CHANGE_KINDS: &[&str] = &["done", "reopen", "reschedule", "delete"];
const ITEM_KINDS: &[&str] = &["task", "event"];
const TRANSCRIBE_STATES: &[&str] = &[
    "not_queued",
    "queued",
    "working",
    "done",
    "no_speech",
    "failed",
];
const ORGANISE_STATES: &[&str] = &["not_organised", "queued", "working", "organised", "failed"];
const PENDING_KINDS: &[&str] = &["change", "series", "reminder", "day"];
const QUESTION_OUTCOMES: &[&str] = &["answered", "dropped"];
const AUDIO_NOTES: &[&str] = &["too_long"];
const COMMAND_OPS: &[&str] = &["create", "change", "done", "reopen", "delete", "set_ref"];
const COMMAND_OUTCOMES: &[&str] = &["applied", "unchanged", "stale", "refused"];
const REFUSAL_CLASSES: &[&str] = &["unknown", "ambiguous", "invalid", "limit", "malformed"];

const INSTANT: Ty = Ty::Ref("instant");
const CREATED: &str = "When the item was made (UTC).";
const CHANGED: &str = "When the item last changed (UTC): the stamp a command echoes as `seen`.";
const REFERENCE: &str = "The external reference n8n set with a command; null for none.";
const SOURCE: &str = "Where the item came from: made on the page or by a command, by a memo, or by a memo that was deleted while the item was kept. Not who made this change: that is the event's `source`.";
const PHRASE: &str = "The speaker's words for the date or time; empty for none.";
const ORIGIN: &str = "How sure the date is: `explicit` (day, month and year said), `relative` (worked out from the recording time) or `unknown`.";
const REMINDERS: &str = "The item's reminders, in order.";
const LINKS: &str = "Where the item is kept on the other side of a connection (a calendar or task account); `[]` for none.";

// --- The shared shapes -----------------------------------------------------------------------

const WHEN_FIELDS: &[Field] = &[
    req("date", Ty::Fmt("date"), "Local date, YYYY-MM-DD."),
    req(
        "time",
        Ty::Null(&Ty::Str),
        "Local time, HH:MM (24 hours); null for a whole day.",
    ),
    req(
        "zone",
        Ty::Str,
        "The IANA zone name the date and time were meant in, for example Europe/Berlin.",
    ),
];

const REMINDER_FIELDS: &[Field] = &[
    opt(
        "at",
        Ty::Ref("when"),
        "Its own moment. Exactly one of `at` and `before` is there.",
    ),
    opt(
        "before",
        Ty::Int,
        "Minutes before the item's due time or start.",
    ),
    req("state", Ty::Enum(REMINDER_STATES), "Where the reminder is."),
    opt(
        "until",
        INSTANT,
        "Where `state` is `snoozed`: when it alerts again.",
    ),
];

const RULE: &[Ty] = &[
    Ty::Obj(&[
        req("kind", Ty::Lit("days"), "Every n days."),
        req("n", Ty::Int, "Every how many days."),
    ]),
    Ty::Obj(&[
        req(
            "kind",
            Ty::Lit("weeks"),
            "Every n weeks, on the given weekdays.",
        ),
        req("n", Ty::Int, "Every how many weeks."),
        req(
            "weekdays",
            Ty::Arr(&Ty::Enum(DAYS)),
            "The weekdays it falls on.",
        ),
    ]),
    Ty::Obj(&[
        req("kind", Ty::Lit("month_day"), "On one day of every month."),
        req("day", Ty::Int, "The day of the month, 1 to 31."),
    ]),
];

const SERIES_FIELDS: &[Field] = &[
    req("id", Ty::Int, "The series' number on the device."),
    req("rule", Ty::Ref("rule"), "How it repeats."),
];

const ITEM_SOURCE: &[Ty] = &[
    Ty::Obj(&[req(
        "kind",
        Ty::Lit("page"),
        "Made on the page or by a command.",
    )]),
    Ty::Obj(&[
        req("kind", Ty::Lit("memo"), "Made from a memo."),
        req("memo", Ty::Int, "The memo's recording number."),
    ]),
    Ty::Obj(&[req(
        "kind",
        Ty::Lit("deleted"),
        "Made from a memo that was deleted while the item was kept.",
    )]),
];

const END: &[Ty] = &[
    Ty::Obj(&[req(
        "until",
        Ty::Obj(&[
            req("date", Ty::Fmt("date"), "Local end date, YYYY-MM-DD."),
            req(
                "time",
                Ty::Null(&Ty::Str),
                "Local end time, HH:MM; null for none.",
            ),
        ]),
        "Ends at this local date and time.",
    )]),
    Ty::Obj(&[req(
        "minutes",
        Ty::Int,
        "Lasts this many minutes from the start.",
    )]),
];

const ITEM_REF_FIELDS: &[Field] = &[
    req("kind", Ty::Enum(ITEM_KINDS), "A task or an event."),
    req("id", Ty::Int, "Its number on the device."),
];

const CHANGE_NOTE_FIELDS: &[Field] = &[
    req(
        "id",
        Ty::Str,
        "`ch-12`: what the events of this change name in their `change`.",
    ),
    req(
        "kind",
        Ty::Enum(CHANGE_KINDS),
        "What it did; both kinds of reschedule are `reschedule`.",
    ),
    req(
        "items",
        Ty::Arr(&Ty::Ref("item_ref")),
        "The item and any further items the change took together.",
    ),
    req("title", Ty::Str, "The item's title when it was changed."),
    req("phrase", Ty::Str, "The speaker's words for the item."),
    req("undone", Ty::Bool, "True once the change was undone."),
];

const MEMO_STATES_FIELDS: &[Field] = &[
    req(
        "transcribe",
        Ty::Enum(TRANSCRIBE_STATES),
        "Where the transcript is.",
    ),
    req(
        "organise",
        Ty::Enum(ORGANISE_STATES),
        "Where the organising is.",
    ),
];

const USAGE_FIELDS: &[Field] = &[
    req("tx_s", Ty::Null(&Ty::Int), "Seconds of audio transcribed."),
    req(
        "in",
        Ty::Null(&Ty::Int),
        "Tokens sent to the language model.",
    ),
    req(
        "out",
        Ty::Null(&Ty::Int),
        "Tokens the language model answered.",
    ),
    opt(
        "est",
        Ty::Arr(&Ty::Str),
        "Which of `tx`, `in`, `out` are estimates.",
    ),
];

const PENDING_FIELDS: &[Field] = &[
    req("kind", Ty::Enum(PENDING_KINDS), "What the answer will do."),
    req(
        "change",
        Ty::Null(&Ty::Enum(CHANGE_KINDS)),
        "Of a pending change: its kind.",
    ),
    req(
        "phrase",
        Ty::Str,
        "The speaker's words for the item, or the series task's title.",
    ),
    req(
        "item",
        Ty::Null(&Ty::Ref("item_ref")),
        "Of a pending reminder: the item it is for.",
    ),
];

// --- The records -----------------------------------------------------------------------------

const TASK_FIELDS: &[Field] = &[
    req("id", Ty::Int, "The task's number on the device."),
    req("title", Ty::Str, "What to do."),
    req(
        "description",
        Ty::Str,
        "Details beyond the title; empty for none.",
    ),
    req("done", Ty::Bool, "True when finished."),
    req(
        "done_at",
        Ty::Null(&INSTANT),
        "When it was finished (UTC); null while open.",
    ),
    req(
        "due",
        Ty::Null(&Ty::Ref("when")),
        "The due date and time; null for none.",
    ),
    req("date_phrase", Ty::Str, PHRASE),
    req("date_origin", Ty::Enum(ORIGINS), ORIGIN),
    req(
        "priority",
        Ty::Int,
        "0 unset, then 1 low, 2 medium, 3 high, 4 urgent, 5 do now.",
    ),
    req("project", Ty::Str, "The project's name; `Inbox` for none."),
    opt(
        "project_parent",
        Ty::Str,
        "The name of the project's parent project; the key is absent for a project of the top level and for `Inbox`.",
    ),
    req("tags", Ty::Arr(&Ty::Str), "The tags' names."),
    req("reminders", Ty::Arr(&Ty::Ref("reminder")), REMINDERS),
    req(
        "series",
        Ty::Null(&Ty::Ref("series")),
        "The series the task is an instance of; null for none.",
    ),
    req("source", Ty::Ref("item_source"), SOURCE),
    req("created", INSTANT, CREATED),
    req("changed", INSTANT, CHANGED),
    req("ref", Ty::Null(&Ty::Str), REFERENCE),
    req("links", Ty::Arr(&Ty::Ref("link")), LINKS),
];

const CALENDAR_EVENT_FIELDS: &[Field] = &[
    req("id", Ty::Int, "The event's number on the device."),
    req("title", Ty::Str, "What the appointment is."),
    req(
        "start",
        Ty::Null(&Ty::Ref("when")),
        "The start; null for an undated event.",
    ),
    req(
        "end",
        Ty::Null(&Ty::Ref("end")),
        "How it ends; null for a point in time.",
    ),
    req("all_day", Ty::Bool, "A dated event with no start time."),
    req("place", Ty::Str, "Where it takes place; empty for none."),
    req("people", Ty::Arr(&Ty::Str), "The people who take part."),
    req(
        "notes",
        Ty::Str,
        "Details beyond the title; empty for none.",
    ),
    req("reminders", Ty::Arr(&Ty::Ref("reminder")), REMINDERS),
    req("date_phrase", Ty::Str, PHRASE),
    req("date_origin", Ty::Enum(ORIGINS), ORIGIN),
    req("source", Ty::Ref("item_source"), SOURCE),
    req("created", INSTANT, CREATED),
    req("changed", INSTANT, CHANGED),
    req("ref", Ty::Null(&Ty::Str), REFERENCE),
    req("links", Ty::Arr(&Ty::Ref("link")), LINKS),
];

const LINK_FIELDS: &[Field] = &[
    req(
        "connection",
        Ty::Enum(CONNECTION_WORDS),
        "The connection that holds the item: the calendar connection or the task connection.",
    ),
    req("id", Ty::Str, "The item's id on the other side."),
    req(
        "href",
        Ty::Null(&Ty::Str),
        "Its address within the server where the provider has one (CalDAV); null for none.",
    ),
    req(
        "occurrence",
        Ty::Null(&Ty::Str),
        "Which occurrence of a series it is, where the provider tells them apart; null for none.",
    ),
];

const MEMO_FIELDS: &[Field] = &[
    req("id", Ty::Int, "The recording's number."),
    req("file", Ty::Str, "The recording's file name without the extension, `R0000123`; the audio request names it."),
    req("started", Ty::Null(&INSTANT), "When the recording started (UTC); null where the clock was not set."),
    req("length_s", Ty::Null(&Ty::Int), "The recording's length in seconds."),
    req("states", Ty::Ref("memo_states"), "Where the transcript and the organising are."),
    req("title", Ty::Null(&Ty::Str), "The title the organising gave; null before it."),
    req("summary", Ty::Arr(&Ty::Str), "The summary's bullet points."),
    req("tags", Ty::Arr(&Ty::Str), "The tags' names."),
    req("people", Ty::Arr(&Ty::Str), "The people mentioned."),
    req("projects", Ty::Arr(&Ty::Str), "The projects' names."),
    req("tasks", Ty::Arr(&Ty::Int), "The numbers of the tasks the memo made."),
    req("events", Ty::Arr(&Ty::Int), "The numbers of the events the memo made."),
    req("changes", Ty::Arr(&Ty::Ref("change_note")), "The changes the memo made to existing items."),
    req("notes", Ty::Arr(&Ty::Str), "What the organising cut or did not do."),
    req("model", Ty::Null(&Ty::Str), "The language model that organised it."),
    req("organised_at", Ty::Null(&INSTANT), "When it was organised (UTC)."),
    req("usage", Ty::Null(&Ty::Ref("usage")), "What the memo cost."),
    req("audio", Ty::Null(&Ty::Enum(AUDIO_NOTES)), "`too_long` where the recording is over the audio limit and its audio is not sent; null otherwise."),
    opt("text", Ty::Str, "The transcript, whole or cut; absent without one or with transcripts switched off."),
    opt("text_len", Ty::Int, "The transcript's length in bytes, whenever there is one."),
    opt("text_cut", Ty::Bool, "Present and true when `text` is shorter than the transcript."),
];

const QUESTION_FIELDS: &[Field] = &[
    req("id", Ty::Int, "The question's number on the device."),
    req("memo", Ty::Int, "The memo that raised it."),
    req("text", Ty::Str, "The question as asked."),
    req("pending", Ty::Ref("pending"), "What the answer will do."),
    req(
        "candidates",
        Ty::Arr(&Ty::Ref("item_ref")),
        "The items the answer can mean.",
    ),
    req("asked", INSTANT, "When it was asked (UTC)."),
    req(
        "moment",
        Ty::Null(&INSTANT),
        "The moment the question is about (UTC), after which it drops.",
    ),
    req(
        "outcome",
        Ty::Null(&Ty::Enum(QUESTION_OUTCOMES)),
        "How it ended; null while waiting.",
    ),
    req(
        "change",
        Ty::Null(&Ty::Ref("change_note")),
        "The change its answer made.",
    ),
];

// --- The data file ----------------------------------------------------

const SHORTCUT_WORDS: &[&str] = &[
    "menu",
    "memos",
    "tasks",
    "calendar",
    "projects",
    "questions",
    "settings",
    "web",
    "off",
];
const RAIL_WORDS: &[&str] = &["auto", "slim"];
const DRAW_WORDS: &[&str] = &["normal", "fast", "super_fast"];

const DATA_DEFAULTS_FIELDS: &[Field] = &[
    req(
        "event_minutes",
        Ty::Int,
        "How long an event with a start and no end lasts, in minutes.",
    ),
    req("morning", Ty::Str, "What \"morning\" means, `HH:MM`."),
];

const DATA_REMINDERS_FIELDS: &[Field] = &[
    req("on", Ty::Bool, "Whether reminders alert."),
    req(
        "since",
        Ty::Null(&INSTANT),
        "Reminders due before this moment are not alerted; null for always.",
    ),
];

const DATA_OUTLET_FIELDS: &[Field] = &[
    req(
        "kinds",
        Ty::Arr(&Ty::Enum(EVENT_KINDS)),
        "The kinds of event that are switched on.",
    ),
    req(
        "transcripts",
        Ty::Bool,
        "Include transcripts in the events.",
    ),
    req("audio", Ty::Bool, "Send the audio of new recordings."),
    req("pull", Ty::Bool, "Pull changes from n8n."),
];

const DATA_PRICES_FIELDS: &[Field] = &[
    req(
        "tx",
        Ty::Int,
        "Millionths of a US dollar per audio minute transcribed.",
    ),
    req(
        "in",
        Ty::Int,
        "Millionths of a US dollar per million input tokens.",
    ),
    req(
        "out",
        Ty::Int,
        "Millionths of a US dollar per million output tokens.",
    ),
];

const DATA_SETTINGS_FIELDS: &[Field] = &[
    req(
        "zone",
        Ty::Null(&Ty::Str),
        "The IANA zone name; null for none.",
    ),
    req("volume", Ty::Int, "The volume in percent."),
    req(
        "hold_ms",
        Ty::Int,
        "The hold time of a long press, in milliseconds.",
    ),
    req(
        "sleep_s",
        Ty::Int,
        "Seconds of rest before the device sleeps.",
    ),
    req("invert", Ty::Bool, "Light text on dark."),
    req(
        "refresh",
        Ty::Int,
        "Partial updates between full refreshes.",
    ),
    req("rail", Ty::Enum(RAIL_WORDS), "How the rail shows."),
    req(
        "shortcuts",
        Ty::Arr(&Ty::Enum(SHORTCUT_WORDS)),
        "What A short and B short open on Home.",
    ),
    req(
        "defaults",
        Ty::Obj(DATA_DEFAULTS_FIELDS),
        "The defaults dates are worked out with.",
    ),
    req(
        "reminders",
        Ty::Obj(DATA_REMINDERS_FIELDS),
        "Whether reminders alert.",
    ),
    req("saver", Ty::Bool, "The battery saver."),
    req("draw", Ty::Enum(DRAW_WORDS), "How the panel is driven."),
    req(
        "transcribe",
        Ty::Bool,
        "Whether recordings are transcribed.",
    ),
    req("organise", Ty::Bool, "Whether memos are organised."),
    req(
        "outlet",
        Ty::Obj(DATA_OUTLET_FIELDS),
        "The outlet's choices. Not whether it is on and not its address or token.",
    ),
    req(
        "prices",
        Ty::Obj(DATA_PRICES_FIELDS),
        "The prices the cost overview uses.",
    ),
    req(
        "vocab",
        Ty::Arr(&Ty::Str),
        "The user's vocabulary list: words and names the transcription should spell as written.",
    ),
];

const DATA_PROJECT_FIELDS: &[Field] = &[
    req("name", Ty::Str, "The project's name."),
    req("description", Ty::Str, "Its description; empty for none."),
    req("archived", Ty::Bool, "True once archived."),
    opt(
        "aliases",
        Ty::Arr(&Ty::Str),
        "The other names the project answers to (at most 5); the key is absent for none.",
    ),
    opt(
        "parent",
        Ty::Str,
        "The name of the project this one is a sub-project of (one level, by name like a task's project); the key is absent for a project of the top level.",
    ),
];

const DATA_TAG_FIELDS: &[Field] = &[req("name", Ty::Str, "The tag's name.")];

const DATA_AGENDA_FIELDS: &[Field] = &[
    req(
        "tasks",
        Ty::Arr(&Ty::Ref("task")),
        "Every task, open and done, by number.",
    ),
    req(
        "events",
        Ty::Arr(&Ty::Ref("calendar_event")),
        "Every event, by number.",
    ),
    req(
        "projects",
        Ty::Arr(&Ty::Ref("data_project")),
        "The projects in their order; `Inbox` is not listed.",
    ),
    req("tags", Ty::Arr(&Ty::Ref("data_tag")), "The tags."),
    req(
        "questions",
        Ty::Arr(&Ty::Ref("question")),
        "The waiting questions.",
    ),
];

const DATA_COUNTS_FIELDS: &[Field] = &[
    req("tx_s", Ty::Int, "Audio seconds the service reported."),
    req("tx_s_est", Ty::Int, "Audio seconds the device estimated."),
    req("in", Ty::Int, "Input tokens the model reported."),
    req("in_est", Ty::Int, "Input tokens the device estimated."),
    req("out", Ty::Int, "Output tokens the model reported."),
    req("out_est", Ty::Int, "Output tokens the device estimated."),
];

const DATA_MONTH_FIELDS: &[Field] = &[
    req("m", Ty::Str, "The local month, `YYYY-MM`."),
    req("tx_s", Ty::Int, "Audio seconds the service reported."),
    req("tx_s_est", Ty::Int, "Audio seconds the device estimated."),
    req("in", Ty::Int, "Input tokens the model reported."),
    req("in_est", Ty::Int, "Input tokens the device estimated."),
    req("out", Ty::Int, "Output tokens the model reported."),
    req("out_est", Ty::Int, "Output tokens the device estimated."),
];

const DATA_USAGE_FIELDS: &[Field] = &[
    req(
        "months",
        Ty::Arr(&Ty::Ref("data_month")),
        "The months of use, oldest first.",
    ),
    req(
        "older",
        Ty::Ref("data_counts"),
        "Everything older than the months kept, summed.",
    ),
];

const DATA_CONNECTION_FIELDS: &[Field] = &[
    req(
        "kind",
        Ty::Enum(KIND_WORDS),
        "The provider the connection talks to.",
    ),
    req(
        "url",
        Ty::Str,
        "CalDAV only: the server address without any user info; empty for none.",
    ),
    req(
        "user",
        Ty::Str,
        "CalDAV only: the user name; empty for none. The password is never in the file.",
    ),
    req(
        "label",
        Ty::Str,
        "The account as the device's page shows it.",
    ),
    req(
        "tenant",
        Ty::Str,
        "Microsoft only: the tenant; empty for none.",
    ),
    req(
        "remind",
        Ty::Bool,
        "Reminders of the other side ring on the device.",
    ),
    req(
        "same_account",
        Ty::Bool,
        "The tasks connection signs in with the calendar connection's account.",
    ),
];

const DATA_CONNECTIONS_FIELDS: &[Field] = &[
    req(
        "calendar",
        Ty::Null(&Ty::Ref("data_connection")),
        "The calendar connection; null while there is none.",
    ),
    req(
        "tasks",
        Ty::Null(&Ty::Ref("data_connection")),
        "The task connection; null while there is none.",
    ),
];

const DATA_FIELDS: &[Field] = &[
    req("format", Ty::Format, "The format version."),
    req("kind", Ty::Lit("nota-data"), "What the file is."),
    req(
        "device",
        Ty::Str,
        "The device's name: a merge knows a file from the same device by it.",
    ),
    req(
        "exported",
        Ty::Null(&INSTANT),
        "When the file was made (UTC); null where the clock was not set.",
    ),
    req(
        "settings",
        Ty::Ref("data_settings"),
        "The settings, without any secret and without the outlet's address.",
    ),
    req(
        "connections",
        Ty::Ref("data_connections"),
        "The calendar and task connections' settings: no password, token or client secret, and no user info in an address. An import reads none of it.",
    ),
    req("agenda", Ty::Ref("data_agenda"), "The agenda in full."),
    req(
        "memos",
        Ty::Arr(&Ty::Ref("memo")),
        "Every memo by number, with its whole transcript in `text` where it has one.",
    ),
    req("usage", Ty::Ref("data_usage"), "What the device has used."),
];

// --- What the device sends -------------------------------------------------------------------

const EVENT_FIELDS: &[Field] = &[
    req(
        "id",
        Ty::Str,
        "`<epoch>-<n>`: the same on every retry; drop an id seen before.",
    ),
    req(
        "kind",
        Ty::Enum(EVENT_KINDS),
        "What happened; each kind has its own switch on the device.",
    ),
    req("format", Ty::Format, "The format version."),
    req("at", INSTANT, "When it happened (UTC)."),
    req("zone", Ty::Str, "The device's zone name."),
    req(
        "local",
        Ty::Fmt("date-time"),
        "The same moment on the device's wall clock, with its offset.",
    ),
    req("device", Ty::Str, "The device's name."),
    req(
        "source",
        Ty::Enum(SOURCES),
        "Who made the change: the speaker, the device's buttons, the page or a command.",
    ),
    opt(
        "command",
        Ty::Str,
        "The command, `b-18/2`, that made a change of source `outlet`.",
    ),
    opt(
        "change",
        Ty::Str,
        "The voice change, `ch-12`, this item's event belongs to.",
    ),
    opt(
        "op",
        Ty::Enum(OPS),
        "Of `task.changed` and `event.changed`: what happened to the item.",
    ),
    req(
        "data",
        Ty::OneOf(&[
            Ty::Ref("task"),
            Ty::Ref("calendar_event"),
            Ty::Ref("memo"),
            Ty::Ref("question"),
        ]),
        "The item after the change, in full; its shape follows `kind`.",
    ),
];

const EVENT_CONDS: &[Cond] = &[
    Cond {
        prop: "kind",
        is: &["task.changed"],
        then: &[req("data", Ty::Ref("task"), ""), req("op", Ty::Any, "")],
    },
    Cond {
        prop: "kind",
        is: &["event.changed"],
        then: &[
            req("data", Ty::Ref("calendar_event"), ""),
            req("op", Ty::Any, ""),
        ],
    },
    Cond {
        prop: "kind",
        is: MEMO_KINDS,
        then: &[req("data", Ty::Ref("memo"), "")],
    },
    Cond {
        prop: "kind",
        is: &["question.settled"],
        then: &[req("data", Ty::Ref("question"), "")],
    },
];

const GAP_FIELDS: &[Field] = &[
    req(
        "kind",
        Ty::Lit("gap"),
        "Events were dropped from a full outbox.",
    ),
    req("format", Ty::Format, "The format version."),
    req("dropped", Ty::Int, "How many events were dropped."),
    req("from", INSTANT, "The time of the oldest event dropped."),
    req("to", INSTANT, "The time of the newest event dropped."),
];

const COMMAND_RESULT_FIELDS: &[Field] = &[
    req(
        "cmd",
        Ty::Str,
        "The command, `b-18/2`: the batch and the position in it.",
    ),
    req(
        "outcome",
        Ty::Enum(COMMAND_OUTCOMES),
        "`stale`: the item changed on the device after `seen`, its snapshot follows.",
    ),
    opt(
        "class",
        Ty::Enum(REFUSAL_CLASSES),
        "Only of a `refused` command: why.",
    ),
];

const COMMAND_RESULTS_FIELDS: &[Field] = &[
    req(
        "kind",
        Ty::Lit("command.result"),
        "The results of one command batch.",
    ),
    req("format", Ty::Format, "The format version."),
    req("batch", Ty::Str, "The batch's id as n8n gave it."),
    req(
        "results",
        Ty::Arr(&Ty::Ref("command_result")),
        "One result per item of the batch, in order.",
    ),
];

const PULL_ASK_FIELDS: &[Field] = &[req(
    "after",
    Ty::Null(&Ty::Str),
    "The id of the last command batch the device applied; null before any.",
)];

const REQUEST_FIELDS: &[Field] = &[
    req("format", Ty::Format, "The format version."),
    req("type", Ty::Enum(REQUEST_TYPES), "`delivery`: events; `pull`: only a request for commands; `test`: Send test."),
    req("device", Ty::Str, "The device's name."),
    req("sent", INSTANT, "When the request was made (UTC)."),
    req("pull", Ty::Null(&Ty::Ref("pull_ask")), "Set where this request asks for commands."),
    req(
        "events",
        Ty::Arr(&Ty::OneOf(&[Ty::Ref("event"), Ty::Ref("gap"), Ty::Ref("command_results")])),
        "A gap record and the command results come first, then events in order; empty for a pull alone and a test.",
    ),
];

const AUDIO_META_FIELDS: &[Field] = &[
    req("format", Ty::Format, "The format version."),
    req(
        "type",
        Ty::Lit("audio"),
        "The `meta` part of an audio request.",
    ),
    req("device", Ty::Str, "The device's name."),
    req(
        "memo",
        Ty::Str,
        "The recording's file name without the extension, `R0000123`.",
    ),
    req(
        "event",
        Ty::Str,
        "The id of the memo's `memo.recorded` event; empty where that kind is switched off (no such event is sent).",
    ),
    req("length_s", Ty::Int, "The recording's length in seconds."),
];

// --- What n8n answers ------------------------------------------------------------------------

const LOCAL_FIELDS: &[Field] = &[
    req(
        "date",
        Ty::Fmt("date"),
        "Local date, YYYY-MM-DD, in the device's zone.",
    ),
    opt(
        "time",
        Ty::Null(&Ty::Str),
        "Local time, HH:MM; absent or null for a whole day.",
    ),
];

const NEW_REMINDER_FIELDS: &[Field] = &[
    opt(
        "at",
        Ty::Ref("local"),
        "Its own moment. Exactly one of `at` and `before` is there.",
    ),
    opt(
        "before",
        Ty::Int,
        "Minutes before the item's due time or start.",
    ),
];

const END_IN: &[Ty] = &[
    Ty::Obj(&[req(
        "until",
        Ty::Obj(&[
            req("date", Ty::Fmt("date"), "Local end date, YYYY-MM-DD."),
            opt("time", Ty::Null(&Ty::Str), "Local end time, HH:MM."),
        ]),
        "Ends at this local date and time.",
    )]),
    Ty::Obj(&[req(
        "minutes",
        Ty::Int,
        "Lasts this many minutes from the start.",
    )]),
];

const TARGET_FIELDS: &[Field] = &[
    opt("id", Ty::Int, "The item's number on the device."),
    opt(
        "ref",
        Ty::Str,
        "The external reference. Exactly one of `id` and `ref`.",
    ),
];

const COMMAND_FIELDS: &[Field] = &[
    opt("title", Ty::Str, "What to do, or what the appointment is."),
    opt("description", Ty::Str, "Of a task."),
    opt(
        "due",
        Ty::Null(&Ty::Ref("local")),
        "Of a task: its due date; null clears it.",
    ),
    opt(
        "start",
        Ty::Null(&Ty::Ref("local")),
        "Of an event: its start; null clears it.",
    ),
    opt(
        "end",
        Ty::Null(&Ty::Ref("end_in")),
        "Of an event: how it ends; null clears it.",
    ),
    opt("place", Ty::Str, "Of an event."),
    opt("people", Ty::Arr(&Ty::Str), "Of an event: the whole list."),
    opt("notes", Ty::Str, "Of an event."),
    opt("priority", Ty::Int, "Of a task: 0 to 5."),
    opt("project", Ty::Str, "Of a task: a project by name."),
    opt(
        "tags",
        Ty::Arr(&Ty::Str),
        "Of a task: tags by name, the whole list.",
    ),
    opt(
        "reminders",
        Ty::Arr(&Ty::Ref("new_reminder")),
        "The whole list.",
    ),
];

const COMMAND_ITEM_FIELDS: &[Field] = &[
    opt(
        "id",
        Ty::Str,
        "Your label for the command; the device does not read it.",
    ),
    req(
        "op",
        Ty::Enum(COMMAND_OPS),
        "What to do. `set_ref` sets, or with an empty `ref` clears, the external reference.",
    ),
    req("item", Ty::Enum(ITEM_KINDS), "A task or an event."),
    opt(
        "target",
        Ty::Ref("target"),
        "The item; absent for `create`.",
    ),
    opt(
        "seen",
        INSTANT,
        "The item's `changed` as you last saw it; an item changed since is refused as `stale`.",
    ),
    opt(
        "fields",
        Ty::Ref("command_fields"),
        "What a `create` sets and a `change` lays over the item; absent fields stay as they are.",
    ),
    opt(
        "ref",
        Ty::Str,
        "The external reference of a `create` or a `set_ref`.",
    ),
];

const COMMAND_BATCH_FIELDS: &[Field] = &[
    req(
        "batch",
        Ty::Str,
        "Your id for the batch; the device reports it back in `pull.after`.",
    ),
    req(
        "items",
        Ty::Arr(&Ty::Ref("command")),
        "The commands, applied in order.",
    ),
];

const PULL_ANSWER_FIELDS: &[Field] = &[
    opt(
        "format",
        Ty::Int,
        "The format version; absent reads as the current one.",
    ),
    req(
        "commands",
        Ty::Ref("command_batch"),
        "One batch of commands.",
    ),
];

pub(super) const DEFS: &[Def] = &[
    Def { name: "instant", desc: "A moment in UTC, `2026-11-01T14:02:11Z`.", ty: Ty::Fmt("date-time") },
    Def { name: "when", desc: "A local date with its time of day and the zone they were meant in.", ty: Ty::Obj(WHEN_FIELDS) },
    Def { name: "reminder", desc: "A reminder.", ty: Ty::Obj(REMINDER_FIELDS) },
    Def { name: "rule", desc: "How a series repeats.", ty: Ty::OneOf(RULE) },
    Def { name: "series", desc: "The series a task belongs to.", ty: Ty::Obj(SERIES_FIELDS) },
    Def { name: "item_source", desc: "Where an item came from.", ty: Ty::OneOf(ITEM_SOURCE) },
    Def { name: "end", desc: "How an event ends.", ty: Ty::OneOf(END) },
    Def { name: "item_ref", desc: "A task or an event by its number on the device.", ty: Ty::Obj(ITEM_REF_FIELDS) },
    Def { name: "change_note", desc: "A change a memo or an answer made to existing items.", ty: Ty::Obj(CHANGE_NOTE_FIELDS) },
    Def { name: "memo_states", desc: "Where a memo's transcript and organising are.", ty: Ty::Obj(MEMO_STATES_FIELDS) },
    Def { name: "usage", desc: "What a memo cost.", ty: Ty::Obj(USAGE_FIELDS) },
    Def { name: "pending", desc: "What a question will do once it is answered.", ty: Ty::Obj(PENDING_FIELDS) },
    Def { name: "task", desc: "A task in full: the data of a `task.changed` event and the API's task.", ty: Ty::Obj(TASK_FIELDS) },
    Def { name: "calendar_event", desc: "An event of the calendar in full: the data of an `event.changed` event and the API's event.", ty: Ty::Obj(CALENDAR_EVENT_FIELDS) },
    Def { name: "memo", desc: "A memo: what is known of it when the event is made. `memo.recorded` has the recording's facts only, `memo.transcribed` adds the transcript, `memo.organised` the result, `memo.deleted` is the bare id.", ty: Ty::Obj(MEMO_FIELDS) },
    Def { name: "question", desc: "A question the device asks; in a `question.settled` event `outcome` and `change` tell how it ended.", ty: Ty::Obj(QUESTION_FIELDS) },
    Def { name: "link", desc: "Where an item is kept on the other side of a connection.", ty: Ty::Obj(LINK_FIELDS) },
    Def { name: "data_settings", desc: "The settings in the data file: none of them is a secret, and the outlet's address is left out.", ty: Ty::Obj(DATA_SETTINGS_FIELDS) },
    Def { name: "data_connection", desc: "One connection's settings in the data file; the secrets are never in it.", ty: Ty::Obj(DATA_CONNECTION_FIELDS) },
    Def { name: "data_connections", desc: "The two connections in the data file.", ty: Ty::Obj(DATA_CONNECTIONS_FIELDS) },
    Def { name: "data_project", desc: "A project in the data file.", ty: Ty::Obj(DATA_PROJECT_FIELDS) },
    Def { name: "data_tag", desc: "A tag in the data file.", ty: Ty::Obj(DATA_TAG_FIELDS) },
    Def { name: "data_agenda", desc: "The agenda in the data file.", ty: Ty::Obj(DATA_AGENDA_FIELDS) },
    Def { name: "data_counts", desc: "Counts of use.", ty: Ty::Obj(DATA_COUNTS_FIELDS) },
    Def { name: "data_month", desc: "The use of one local month.", ty: Ty::Obj(DATA_MONTH_FIELDS) },
    Def { name: "data_usage", desc: "What the device has used, by month.", ty: Ty::Obj(DATA_USAGE_FIELDS) },
    Def { name: "data", desc: "The data file (`NOTA <date>.json`): the settings, the connections' settings, the agenda in full, every memo with its transcript, and the usage. A secret is never in it.", ty: Ty::Obj(DATA_FIELDS) },
    Def { name: "event", desc: "One fact the device tells the outlet: the item after the change, in full.", ty: Ty::Cond(EVENT_FIELDS, EVENT_CONDS) },
    Def { name: "gap", desc: "Events were dropped from a full outbox.", ty: Ty::Obj(GAP_FIELDS) },
    Def { name: "command_result", desc: "The outcome of one command.", ty: Ty::Obj(COMMAND_RESULT_FIELDS) },
    Def { name: "command_results", desc: "The outcomes of one command batch, sent at the head of the next delivery.", ty: Ty::Obj(COMMAND_RESULTS_FIELDS) },
    Def { name: "pull_ask", desc: "The pull flag of a request.", ty: Ty::Obj(PULL_ASK_FIELDS) },
    Def { name: "request", desc: "A request to the outlet (`POST <url>`).", ty: Ty::Obj(REQUEST_FIELDS) },
    Def { name: "audio_meta", desc: "The `meta` part of an audio request (`multipart/form-data`; the other part, `audio`, is the WAV).", ty: Ty::Obj(AUDIO_META_FIELDS) },
    Def { name: "local", desc: "A local date and time without a zone: the device's zone is meant.", ty: Ty::Obj(LOCAL_FIELDS) },
    Def { name: "new_reminder", desc: "A reminder a command sets.", ty: Ty::Obj(NEW_REMINDER_FIELDS) },
    Def { name: "end_in", desc: "How an event ends, as a command sets it.", ty: Ty::OneOf(END_IN) },
    Def { name: "target", desc: "The item a command names.", ty: Ty::Obj(TARGET_FIELDS) },
    Def { name: "command_fields", desc: "The fields a `create` sets and a `change` lays over the item. A key that is absent leaves the field alone.", ty: Ty::Obj(COMMAND_FIELDS) },
    Def { name: "command", desc: "One command.", ty: Ty::Obj(COMMAND_ITEM_FIELDS) },
    Def { name: "command_batch", desc: "One batch of commands, applied in order.", ty: Ty::Obj(COMMAND_BATCH_FIELDS) },
    Def { name: "pull_answer", desc: "The body of an answer that carries commands.", ty: Ty::Obj(PULL_ANSWER_FIELDS) },
];

/// A schema file: which shape it holds and who writes that shape.
pub(super) struct File {
    pub file: &'static str,
    pub def: &'static str,
    pub dir: Dir,
}

pub(super) const FILES: &[File] = &[
    File {
        file: "request.json",
        def: "request",
        dir: Dir::Out,
    },
    File {
        file: "event.json",
        def: "event",
        dir: Dir::Out,
    },
    File {
        file: "gap.json",
        def: "gap",
        dir: Dir::Out,
    },
    File {
        file: "command_results.json",
        def: "command_results",
        dir: Dir::Out,
    },
    File {
        file: "audio_meta.json",
        def: "audio_meta",
        dir: Dir::Out,
    },
    File {
        file: "task.json",
        def: "task",
        dir: Dir::Out,
    },
    File {
        file: "calendar_event.json",
        def: "calendar_event",
        dir: Dir::Out,
    },
    File {
        file: "memo.json",
        def: "memo",
        dir: Dir::Out,
    },
    File {
        file: "data.json",
        def: "data",
        dir: Dir::Out,
    },
    File {
        file: "question.json",
        def: "question",
        dir: Dir::Out,
    },
    File {
        file: "pull_answer.json",
        def: "pull_answer",
        dir: Dir::In,
    },
];

// --- The generator ---------------------------------------------------------------------------

/// A JSON value that keeps the order of an object's keys.
enum J {
    N,
    S(String),
    I(u64),
    B(bool),
    A(Vec<J>),
    O(Vec<(String, J)>),
}

fn s(text: &str) -> J {
    J::S(text.to_owned())
}

fn strings(values: &[&str]) -> J {
    J::A(values.iter().map(|v| s(v)).collect())
}

type Pairs = Vec<(String, J)>;

fn put(pairs: &mut Pairs, key: &str, value: J) {
    pairs.push((key.to_owned(), value));
}

impl J {
    fn scalar(&self) -> bool {
        !matches!(self, J::A(_) | J::O(_))
    }

    fn write(&self, out: &mut String, depth: usize) {
        let pad = |out: &mut String, n: usize| out.push_str(&"  ".repeat(n));
        match self {
            J::N => out.push_str("null"),
            J::S(text) => out.push_str(&serde_json::to_string(text).unwrap_or_default()),
            J::I(n) => out.push_str(&n.to_string()),
            J::B(b) => out.push_str(&b.to_string()),
            J::A(items) if items.is_empty() => out.push_str("[]"),
            J::A(items) if items.iter().all(J::scalar) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write(out, depth);
                }
                out.push(']');
            }
            J::A(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    pad(out, depth + 1);
                    item.write(out, depth + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push(']');
            }
            J::O(pairs) if pairs.is_empty() => out.push_str("{}"),
            J::O(pairs) if self.is_short() => {
                out.push('{');
                for (i, (key, value)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&serde_json::to_string(key).unwrap_or_default());
                    out.push_str(": ");
                    value.write(out, depth);
                }
                out.push('}');
            }
            J::O(pairs) => {
                out.push_str("{\n");
                for (i, (key, value)) in pairs.iter().enumerate() {
                    pad(out, depth + 1);
                    out.push_str(&serde_json::to_string(key).unwrap_or_default());
                    out.push_str(": ");
                    value.write(out, depth + 1);
                    out.push_str(if i + 1 < pairs.len() { ",\n" } else { "\n" });
                }
                pad(out, depth);
                out.push('}');
            }
        }
    }

    /// An object of a few scalars and no description sits on one line.
    fn is_short(&self) -> bool {
        match self {
            J::O(pairs) => {
                pairs.len() <= 3 && pairs.iter().all(|(k, v)| v.scalar() && k != "description")
            }
            _ => false,
        }
    }
}

fn properties(fields: &[Field]) -> J {
    J::O(
        fields
            .iter()
            .map(|f| (f.name.to_owned(), node(&f.ty, f.desc)))
            .collect(),
    )
}

/// The keys that say what the value is, and the keys that say what is inside it; the description
/// goes between.
fn parts(ty: &Ty) -> (Pairs, Pairs) {
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    match ty {
        Ty::Str => put(&mut head, "type", s("string")),
        Ty::Int => put(&mut head, "type", s("integer")),
        Ty::Bool => put(&mut head, "type", s("boolean")),
        Ty::Any => {}
        Ty::Fmt(format) => {
            put(&mut head, "type", s("string"));
            put(&mut head, "format", s(format));
        }
        Ty::Lit(text) => {
            put(&mut head, "type", s("string"));
            put(&mut head, "const", s(text));
        }
        Ty::Format => {
            put(&mut head, "type", s("integer"));
            put(&mut head, "const", J::I(u64::from(K_OUT_FORMAT)));
        }
        Ty::Enum(values) => {
            put(&mut head, "type", s("string"));
            put(&mut head, "enum", strings(values));
        }
        Ty::Arr(item) => {
            put(&mut head, "type", s("array"));
            put(&mut tail, "items", node(item, ""));
        }
        Ty::Obj(fields) => object(fields, &[], &mut head, &mut tail),
        Ty::Cond(fields, conds) => object(fields, conds, &mut head, &mut tail),
        Ty::Null(inner) => nullable(inner, &mut head, &mut tail),
        Ty::Ref(name) => put(&mut head, "$ref", J::S(format!("#/$defs/{name}"))),
        Ty::OneOf(options) => put(
            &mut tail,
            "oneOf",
            J::A(options.iter().map(|o| node(o, "")).collect()),
        ),
    }
    (head, tail)
}

fn object(fields: &[Field], conds: &[Cond], head: &mut Pairs, tail: &mut Pairs) {
    put(head, "type", s("object"));
    put(tail, "properties", properties(fields));
    let required: Vec<&str> = fields
        .iter()
        .filter(|f| f.required)
        .map(|f| f.name)
        .collect();
    put(tail, "required", strings(&required));
    put(tail, "additionalProperties", J::B(false));
    if !conds.is_empty() {
        put(tail, "allOf", J::A(conds.iter().map(cond).collect()));
    }
}

fn cond(c: &Cond) -> J {
    let test = J::O(vec![
        (
            "properties".to_owned(),
            J::O(vec![(
                c.prop.to_owned(),
                J::O(vec![("enum".to_owned(), strings(c.is))]),
            )]),
        ),
        ("required".to_owned(), strings(&[c.prop])),
    ]);
    let required: Vec<&str> = c
        .then
        .iter()
        .filter(|f| f.required)
        .map(|f| f.name)
        .collect();
    let then = J::O(vec![
        ("properties".to_owned(), properties(c.then)),
        ("required".to_owned(), strings(&required)),
    ]);
    J::O(vec![("if".to_owned(), test), ("then".to_owned(), then)])
}

fn nullable(inner: &Ty, head: &mut Pairs, tail: &mut Pairs) {
    let with_null = |t: &str| J::A(vec![s(t), s("null")]);
    match inner {
        Ty::Str => put(head, "type", with_null("string")),
        Ty::Int => put(head, "type", with_null("integer")),
        Ty::Bool => put(head, "type", with_null("boolean")),
        Ty::Fmt(format) => {
            put(head, "type", with_null("string"));
            put(head, "format", s(format));
        }
        Ty::Enum(values) => {
            put(head, "type", with_null("string"));
            let mut listed: Vec<J> = values.iter().map(|v| s(v)).collect();
            listed.push(J::N);
            put(head, "enum", J::A(listed));
        }
        other => put(
            tail,
            "anyOf",
            J::A(vec![
                node(other, ""),
                J::O(vec![("type".to_owned(), s("null"))]),
            ]),
        ),
    }
}

fn node(ty: &Ty, desc: &str) -> J {
    let (mut pairs, tail) = parts(ty);
    if !desc.is_empty() {
        put(&mut pairs, "description", s(desc));
    }
    pairs.extend(tail);
    J::O(pairs)
}

fn render(j: &J) -> String {
    let mut out = String::new();
    j.write(&mut out, 0);
    out
}

fn def(name: &str) -> &'static Def {
    DEFS.iter()
        .find(|d| d.name == name)
        .unwrap_or_else(|| panic!("no shape {name}"))
}

fn refs(ty: &Ty, seen: &mut Vec<&'static str>) {
    match ty {
        Ty::Ref(name) => {
            if !seen.contains(name) {
                seen.push(name);
                refs(&def(name).ty, seen);
            }
        }
        Ty::Arr(inner) | Ty::Null(inner) => refs(inner, seen),
        Ty::Obj(fields) | Ty::Cond(fields, _) => {
            fields.iter().for_each(|f| refs(&f.ty, seen));
            if let Ty::Cond(_, conds) = ty {
                for c in *conds {
                    c.then.iter().for_each(|f| refs(&f.ty, seen));
                }
            }
        }
        Ty::OneOf(options) => options.iter().for_each(|o| refs(o, seen)),
        _ => {}
    }
}

/// The text of one schema file.
pub(super) fn schema_text(file: &File) -> String {
    let root = def(file.def);
    let mut used = Vec::new();
    refs(&root.ty, &mut used);
    used.retain(|name| *name != file.def);
    let mut pairs: Pairs = Vec::new();
    put(
        &mut pairs,
        "$schema",
        s("https://json-schema.org/draft/2020-12/schema"),
    );
    put(
        &mut pairs,
        "title",
        J::S(format!("microNOTA outlet: {}", root.name)),
    );
    put(&mut pairs, "x-format", J::I(u64::from(K_OUT_FORMAT)));
    if let J::O(body) = node(&root.ty, root.desc) {
        pairs.extend(body);
    }
    let defs = used
        .iter()
        .map(|name| ((*name).to_owned(), node(&def(name).ty, def(name).desc)))
        .collect();
    put(&mut pairs, "$defs", J::O(defs));
    let mut text = render(&J::O(pairs));
    text.push('\n');
    text
}

// --- The files -------------------------------------------------------------------------------

pub(in crate::outlet) fn outlet_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/outlet")
}

fn schema_path(file: &str) -> PathBuf {
    outlet_dir().join("schema").join(file)
}

/// The published schema of `file`, as the examples and the encoder are checked against it.
pub(in crate::outlet) fn published(file: &str) -> Value {
    let text = std::fs::read_to_string(schema_path(file)).unwrap_or_else(|e| {
        panic!("{file}: {e}: UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::")
    });
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{file} is not JSON: {e}"))
}

/// Whether the table may replace what is on disk: a version only grows.
pub(super) fn may_replace(old: &str, new: &Value, dir: Dir) -> Result<(), String> {
    let old: Value = serde_json::from_str(old).map_err(|e| format!("the file is not JSON: {e}"))?;
    compat::gate(&old, new, K_OUT_FORMAT, dir)
}

fn check_file(file: &File) {
    let generated = schema_text(file);
    let path = schema_path(file.file);
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    if on_disk == generated {
        return;
    }
    let new: Value = serde_json::from_str(&generated).expect("the generator writes JSON");
    if !on_disk.is_empty() {
        if let Err(why) = may_replace(&on_disk, &new, file.dir) {
            panic!("{}: {why}", file.file);
        }
    }
    assert!(
        std::env::var_os("UPDATE_SCHEMAS").is_some(),
        "{} is not what the table generates: UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::",
        file.file
    );
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the schema folder");
    std::fs::write(&path, generated).expect("the schema file is written");
}

#[test]
fn the_schema_files_are_what_the_table_generates() {
    for file in FILES {
        check_file(file);
    }
}

#[test]
fn every_file_has_a_table_shape_and_no_file_is_left_over() {
    let dir = outlet_dir().join("schema");
    let on_disk: BTreeSet<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let table: BTreeSet<String> = FILES.iter().map(|f| f.file.to_owned()).collect();
    assert_eq!(
        on_disk, table,
        "docs/outlet/schema/ holds exactly the table's files"
    );
}

#[test]
fn a_file_is_json_with_the_draft_the_format_and_every_reference_defined() {
    for file in FILES {
        let v = published(file.file);
        assert_eq!(v["$schema"], "https://json-schema.org/draft/2020-12/schema");
        assert_eq!(v["x-format"], K_OUT_FORMAT, "{}", file.file);
        assert!(!v["description"].as_str().unwrap_or_default().is_empty());
        let text = v.to_string();
        let defs = v["$defs"].as_object().expect("defs");
        for name in text.split("#/$defs/").skip(1) {
            let name = name.split('"').next().unwrap_or_default();
            assert!(
                defs.contains_key(name),
                "{}: {name} is not defined",
                file.file
            );
        }
        for name in defs.keys() {
            assert!(
                text.contains(&format!("#/$defs/{name}")),
                "{}: {name} is never used",
                file.file
            );
        }
    }
}

// --- The table against itself ----------------------------------------------------------------

fn walk_fields(ty: &Ty, path: &str, visit: &mut impl FnMut(&str, &Field)) {
    match ty {
        Ty::Obj(fields) | Ty::Cond(fields, _) => {
            for f in *fields {
                let here = format!("{path}.{}", f.name);
                visit(&here, f);
                walk_fields(&f.ty, &here, visit);
            }
        }
        Ty::Arr(inner) | Ty::Null(inner) => walk_fields(inner, path, visit),
        Ty::OneOf(options) => options.iter().for_each(|o| walk_fields(o, path, visit)),
        _ => {}
    }
}

#[test]
fn every_shape_and_every_field_is_described() {
    for d in DEFS {
        assert!(!d.desc.is_empty(), "{}", d.name);
        walk_fields(&d.ty, d.name, &mut |path, f| {
            assert!(!f.desc.is_empty(), "{path} has no description");
        });
    }
}

#[test]
fn names_are_unique_and_every_reference_is_to_a_shape() {
    let names: BTreeSet<&str> = DEFS.iter().map(|d| d.name).collect();
    assert_eq!(names.len(), DEFS.len(), "a shape is listed twice");
    for d in DEFS {
        let mut seen = Vec::new();
        refs(&d.ty, &mut seen);
        assert!(seen.iter().all(|r| names.contains(r)), "{}", d.name);
    }
    for file in FILES {
        assert!(names.contains(file.def), "{}", file.file);
    }
}

#[test]
fn every_object_lists_each_key_once() {
    for d in DEFS {
        let check = |fields: &[Field]| {
            let keys: BTreeSet<&str> = fields.iter().map(|f| f.name).collect();
            assert_eq!(keys.len(), fields.len(), "{}", d.name);
        };
        if let Ty::Obj(fields) | Ty::Cond(fields, _) = d.ty {
            check(fields);
        }
    }
}

#[test]
fn only_the_shapes_n8n_writes_are_read_from_it() {
    let writes: Vec<&str> = FILES
        .iter()
        .filter(|f| matches!(f.dir, Dir::In))
        .map(|f| f.def)
        .collect();
    assert_eq!(writes, ["pull_answer"]);
}

#[test]
fn the_format_version_is_one() {
    assert_eq!(K_OUT_FORMAT, 1);
}
