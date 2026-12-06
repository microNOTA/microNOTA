// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The field table the schemas are generated from, and the tests that keep the serde types, the table
//! and the schema files from drifting apart.
//!
//! After changing the table or a description: `UPDATE_SCHEMAS=1 cargo test -p nota-core organise::`
//! rewrites the files in `src/organise/schema/`, then run the tests again (the files are compiled in).

use std::collections::BTreeSet;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use crate::organise::schema::*;
use crate::params::P_ORG_TITLE_MAX;

// --- The table -------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Ty {
    Str,
    Int,
    Bool,
    Enum(&'static [&'static str]),
    Arr(&'static Ty),
    Obj(&'static [Field]),
    /// `null` allowed: a string or integer (`"type": [.., "null"]`) or an object (`anyOf`).
    Null(&'static Ty),
}

struct Field {
    name: &'static str,
    ty: Ty,
    desc: &'static str,
}

const fn f(name: &'static str, ty: Ty, desc: &'static str) -> Field {
    Field { name, ty, desc }
}

const ORIGINS: &[&str] = &[
    "explicit",
    "relative",
    "tomorrow",
    "day_after_tomorrow",
    "none",
];
const UNITS: &[&str] = &["day", "week", "month"];
const DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const KINDS: &[&str] = &[
    "done",
    "reopen",
    "reschedule_task",
    "reschedule_event",
    "delete",
];
const DAY_PARTS: &[&str] = &["morning", "midday", "afternoon", "evening"];
const RESOLUTIONS: &[&str] = &["resolve", "drop", "unclear"];

const DAY_PART_DESC: &str = "morning, midday, afternoon or evening when the speaker named a part of the day instead of a clock time ('this morning', 'at noon', 'tonight', 'am Nachmittag'); then the time field is null. Null when no part of the day was said. When the speaker also says a clock time ('früh um acht', 'tonight at nine'), the time field holds that time and this is null: a clock time never goes here.";
const WEEKEND_DESC: &str = "True when the speaker said 'the weekend' ('this weekend', 'am Wochenende') instead of a day; then the date field is null. False otherwise.";

const ORIGIN_DESC: &str = "explicit: the speaker named the day, the month and the year. tomorrow: the speaker said the word for the next day ('tomorrow', 'morgen', 'demain'), at any time of day; 'this morning' is not tomorrow. day_after_tomorrow: the speaker said the word for the day after that ('the day after tomorrow', 'übermorgen'). relative: worked out against Recorded, from any other relative word (Thursday, next week) or from a date without a year ('the third of December'). none: no date, or you are not certain. When unsure use none.";

const REMINDER: &[Field] = &[
    f("at_date", Ty::Null(&Ty::Str), "Local date YYYY-MM-DD of the reminder, or null. Resolve relative words against Recorded (the recording time), never against today. Null when no day was said (a time alone leaves it null) and unless certain."),
    f("at_time", Ty::Null(&Ty::Str), "Local time HH:MM (24 hours) of the reminder, or null when no time was said."),
    f("day_part", Ty::Null(&Ty::Enum(DAY_PARTS)), DAY_PART_DESC),
    f("weekend", Ty::Bool, WEEKEND_DESC),
    f("before_minutes", Ty::Null(&Ty::Int), "Minutes before the due time or the start ('an hour before' is 60), or null."),
    f("phrase", Ty::Null(&Ty::Str), "The words the speaker used for when to remind, or null."),
    f("question", Ty::Null(&Ty::Str), "A short question in the memo's language asking at what time to remind. Give it only when the speaker said neither a day, a clock time, a part of the day nor the weekend for this reminder and it is not minutes before an item that has a time. A day alone ('remind me tomorrow') or a time alone is complete: the app fills in the rest, so null."),
];

const REPEAT: &[Field] = &[
    f("every", Ty::Enum(UNITS), "The unit of the repeat: day, week or month."),
    f("interval", Ty::Int, "Every how many units: 1 for 'every Monday', 2 for 'every two weeks'."),
    f("weekdays", Ty::Arr(&Ty::Enum(DAYS)), "For a weekly repeat the weekdays it falls on; empty otherwise."),
    f("month_day", Ty::Null(&Ty::Int), "For a monthly repeat the day of the month, 1 to 31, or null."),
    f("until_date", Ty::Null(&Ty::Str), "Local date YYYY-MM-DD of the last day the task repeats, only when the speaker named an end ('until Christmas'); resolve against Recorded, never against today. Null when no end was said: never invent one."),
    f("phrase", Ty::Null(&Ty::Str), "The words the speaker used for the repeat and its end, or null."),
    f("until_question", Ty::Str, "A short question in the memo's language asking until when the task repeats. Always give it."),
    f("rule_question", Ty::Null(&Ty::Str), "A short question in the memo's language asking how or from when the task repeats. Give it only when the repeat cannot be turned into dates: it repeats every two or more months, or the words give no way to find a first occurrence. A weekday, a day of the month or 'every day' always give one, and a missing end is not a reason: then null."),
];

const TASK: &[Field] = &[
    f("title", Ty::Str, "What to do, as a short phrase in the memo's language."),
    f("description", Ty::Null(&Ty::Str), "Details the speaker gave beyond the title, or null."),
    f("project", Ty::Null(&Ty::Str), "The name of the project the task belongs to, reusing a name from Projects when it fits, or null."),
    f("tags", Ty::Arr(&Ty::Str), "Tags for this task, reusing names from Tags when they fit; empty when none."),
    f("priority", Ty::Int, "0 when no urgency was said, otherwise 1 low, 2 medium, 3 high, 4 urgent, 5 do now."),
    f("due_date", Ty::Null(&Ty::Str), "Local due date YYYY-MM-DD, or null. Resolve relative words against Recorded (the recording time), never against today. 'Next week' without a weekday is the Monday of next week. For a repeating task it is the first occurrence: the first day on or after the recording day that fits the repeat ('every Monday' is the next Monday, 'the first of every month' the next 1st). Null when no day was said (a time alone leaves it null) and unless the date is certain."),
    f("due_time", Ty::Null(&Ty::Str), "Local due time HH:MM (24 hours), or null when the speaker said no time."),
    f("day_part", Ty::Null(&Ty::Enum(DAY_PARTS)), DAY_PART_DESC),
    f("weekend", Ty::Bool, WEEKEND_DESC),
    f("date_phrase", Ty::Null(&Ty::Str), "The words the speaker used for the date or time, or null when none were said."),
    f("date_origin", Ty::Enum(ORIGINS), ORIGIN_DESC),
    f("reminders", Ty::Arr(&Ty::Obj(REMINDER)), "Only when the speaker asks to be reminded ('remind me'); empty otherwise. Never add a reminder on your own."),
    f("repeat", Ty::Null(&Ty::Obj(REPEAT)), "Only when the speaker says the task repeats ('every Monday'); otherwise null."),
];

const EVENT: &[Field] = &[
    f("title", Ty::Str, "What the appointment is, as a short phrase in the memo's language."),
    f("start_date", Ty::Null(&Ty::Str), "Local start date YYYY-MM-DD, or null. Resolve relative words against Recorded (the recording time), never against today. Null when no day was said (a time alone leaves it null) and unless the date is certain."),
    f("start_time", Ty::Null(&Ty::Str), "Local start time HH:MM (24 hours), or null when no time was said."),
    f("day_part", Ty::Null(&Ty::Enum(DAY_PARTS)), DAY_PART_DESC),
    f("weekend", Ty::Bool, WEEKEND_DESC),
    f("end_date", Ty::Null(&Ty::Str), "Local end date YYYY-MM-DD when the speaker named one, or null. Resolve relative words against Recorded (the recording time), never against today."),
    f("end_time", Ty::Null(&Ty::Str), "Local end time HH:MM (24 hours) when the speaker named one, or null."),
    f("length_minutes", Ty::Null(&Ty::Int), "The length in minutes when the speaker gave one ('for an hour' is 60), or null."),
    f("place", Ty::Null(&Ty::Str), "Where it takes place, or null."),
    f("people", Ty::Arr(&Ty::Str), "Names of the people who take part; empty when none."),
    f("notes", Ty::Null(&Ty::Str), "Details the speaker gave beyond the title, or null."),
    f("date_phrase", Ty::Null(&Ty::Str), "The words the speaker used for the date or time, or null when none were said."),
    f("date_origin", Ty::Enum(ORIGINS), ORIGIN_DESC),
    f("reminders", Ty::Arr(&Ty::Obj(REMINDER)), "Only when the speaker asks to be reminded ('remind me'); empty otherwise. Never add a reminder on your own."),
];

const CHANGE: &[Field] = &[
    f("kind", Ty::Enum(KINDS), "done: the speaker says they finished something ('I have done X'), whether or not you know the item. reopen: a finished task is not finished after all. reschedule_task: something to do (a call, an errand, any to-do) moves to another date or time. reschedule_event: an appointment, meeting or visit moves. delete: the speaker wants an existing item removed ('delete the climbing appointment', 'take X off the list'); not the same as done."),
    f("phrase", Ty::Str, "The words the speaker used for the existing item, such as 'the dentist task'."),
    f("all", Ty::Bool, "True when the speaker means every item that fits the phrase ('both', 'all of them', 'beide', 'alle'); false otherwise."),
    f("new_date", Ty::Null(&Ty::Str), "For a reschedule the new local date YYYY-MM-DD, or null. Resolve relative words against Recorded (the recording time), never against today. Null when no day was said (a time alone leaves it null) and unless certain."),
    f("new_time", Ty::Null(&Ty::Str), "For a reschedule the new local time HH:MM (24 hours), or null."),
    f("day_part", Ty::Null(&Ty::Enum(DAY_PARTS)), DAY_PART_DESC),
    f("weekend", Ty::Bool, WEEKEND_DESC),
    f("date_origin", Ty::Enum(ORIGINS), ORIGIN_DESC),
];

const ROUND1_FIELDS: &[Field] = &[
    f("language", Ty::Str, "The BCP 47 tag of the language the speaker used, for example en or de. Every text you write is in this language."),
    f("title", Ty::Str, "A short title of the memo, a few words and at most 40 characters, no final punctuation."),
    f("summary", Ty::Arr(&Ty::Str), "Short bullet points that sum up the memo, at most the summary number of the Limits line of the user message; empty when it says nothing."),
    f("tags", Ty::Arr(&Ty::Str), "Short topic words for the memo, reusing names from Tags when they fit; empty when none."),
    f("people", Ty::Arr(&Ty::Str), "Names of the people mentioned, as spoken; empty when none."),
    f("projects", Ty::Arr(&Ty::Str), "Names of the projects the memo is about: reuse a name from Projects when one fits, and make a new name only when the speaker names a project; empty when none."),
    f("events", Ty::Arr(&Ty::Obj(EVENT)), "Appointments: something that happens at a time or on a day, with or without other people (a meeting, a visit, a trip). Something the speaker has to do is a task, not an event, even when it has a date. At most the events number of the Limits line of the user message; empty when none."),
    f("tasks", Ty::Arr(&Ty::Obj(TASK)), "To-dos the speaker means to do. An idea, a wish or a possibility is not a task. 'I have done X' is not a new task (see changes). A deadline such as 'by 5 pm' is a task with a due time. At most the tasks number of the Limits line of the user message; empty when none."),
    f("changes", Ty::Arr(&Ty::Obj(CHANGE)), "Requests to change an item that already exists: finish it, reopen it, move it to another date or time, delete it. Always give one when the speaker says they have done something, in any language, even when nothing is known about the item. Never a new item. At most the changes number of the Limits line of the user message; empty when none."),
];

const CHANGE_MATCH: &[Field] = &[
    f("change", Ty::Int, "The number of the change, as numbered in the request."),
    f("matches", Ty::Arr(&Ty::Int), "The numbers of the candidates the phrase certainly means: one number, or several only for a change marked 'all' (the speaker means every one that fits: give all their numbers); empty when none is certain."),
    f("clear", Ty::Bool, "True only when the candidates in matches are certainly the ones meant: exactly one, or every candidate that fits a change marked 'all' (also when they look the same)."),
    f("possible", Ty::Arr(&Ty::Int), "The numbers of all candidates that could be meant; empty when none."),
    f("question", Ty::Null(&Ty::Str), "When several could be meant, a short question in the memo's language asking which one; otherwise null."),
];

const FOLLOW_UP_FIELDS: &[Field] = &[f(
    "changes",
    Ty::Arr(&Ty::Obj(CHANGE_MATCH)),
    "One verdict for each change of the request.",
)];

const ANSWER_FIELDS: &[Field] = &[
    f("resolution", Ty::Enum(RESOLUTIONS), "resolve: the answer settles the question. drop: the speaker says never mind. unclear: the answer does not settle it."),
    f("matches", Ty::Arr(&Ty::Int), "The numbers of the candidates the answer means: one number, or several when the speaker says both or all; empty when none is certain."),
    f("new_date", Ty::Null(&Ty::Str), "A new local date YYYY-MM-DD the answer gives, or null. Resolve relative words against Recorded (the recording time), never against today. Null unless certain."),
    f("new_time", Ty::Null(&Ty::Str), "A new local time HH:MM (24 hours) the answer gives, or null."),
    f("question", Ty::Null(&Ty::Str), "For unclear, one short follow-up question in the memo's language; otherwise null."),
];

// --- The generator ---------------------------------------------------------------------------

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

fn object(fields: &[Field], description: &str) -> String {
    let properties: Vec<String> = fields
        .iter()
        .map(|field| {
            format!(
                "{}:{}",
                quoted(field.name),
                emit(&field.ty, Some(field.desc))
            )
        })
        .collect();
    let required: Vec<String> = fields.iter().map(|field| quoted(field.name)).collect();
    format!(
        "{{\"type\":\"object\"{description},\"properties\":{{{}}},\"required\":[{}],\"additionalProperties\":false}}",
        properties.join(","),
        required.join(",")
    )
}

fn emit(ty: &Ty, desc: Option<&str>) -> String {
    let d = desc.map_or(String::new(), |d| format!(",\"description\":{}", quoted(d)));
    match ty {
        Ty::Str => format!("{{\"type\":\"string\"{d}}}"),
        Ty::Int => format!("{{\"type\":\"integer\"{d}}}"),
        Ty::Bool => format!("{{\"type\":\"boolean\"{d}}}"),
        Ty::Enum(values) => {
            let values: Vec<String> = values.iter().map(|v| quoted(v)).collect();
            format!("{{\"type\":\"string\",\"enum\":[{}]{d}}}", values.join(","))
        }
        Ty::Arr(item) => format!("{{\"type\":\"array\"{d},\"items\":{}}}", emit(item, None)),
        Ty::Obj(fields) => object(fields, &d),
        Ty::Null(Ty::Str) => format!("{{\"type\":[\"string\",\"null\"]{d}}}"),
        Ty::Null(Ty::Int) => format!("{{\"type\":[\"integer\",\"null\"]{d}}}"),
        Ty::Null(Ty::Enum(values)) => {
            let values: Vec<String> = values.iter().map(|v| quoted(v)).collect();
            format!(
                "{{\"type\":[\"string\",\"null\"],\"enum\":[{},null]{d}}}",
                values.join(",")
            )
        }
        Ty::Null(Ty::Obj(fields)) => format!(
            "{{\"anyOf\":[{},{{\"type\":\"null\"}}]{d}}}",
            object(fields, "")
        ),
        Ty::Null(_) => panic!("only a string, an integer, an enum or an object can be null"),
    }
}

fn schema_text(fields: &[Field]) -> String {
    object(fields, "")
}

// --- The generated files ---------------------------------------------------------------------

fn check_file(file: &str, generated: &str, compiled_in: &str) {
    let path = format!("{}/src/organise/schema/{file}", env!("CARGO_MANIFEST_DIR"));
    let updating = std::env::var_os("UPDATE_SCHEMAS").is_some();
    if updating {
        std::fs::write(&path, generated).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        on_disk, generated,
        "{file} is not what the table generates: UPDATE_SCHEMAS=1 cargo test -p nota-core organise::"
    );
    assert!(
        updating || compiled_in == generated,
        "{file} changed: run the tests again so it is compiled in"
    );
}

#[test]
fn the_schema_files_are_what_the_table_generates() {
    check_file("round1.json", &schema_text(ROUND1_FIELDS), ROUND1);
    check_file("follow_up.json", &schema_text(FOLLOW_UP_FIELDS), FOLLOW_UP);
    check_file(
        "answer_round.json",
        &schema_text(ANSWER_FIELDS),
        ANSWER_ROUND,
    );
}

#[test]
fn the_schemas_are_json_in_table_order_without_a_trailing_newline() {
    for (text, fields) in [
        (ROUND1, ROUND1_FIELDS),
        (FOLLOW_UP, FOLLOW_UP_FIELDS),
        (ANSWER_ROUND, ANSWER_FIELDS),
    ] {
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["type"], "object");
        assert!(!text.ends_with('\n'));
        let mut at = 0;
        for field in fields {
            let found = text[at..].find(&format!("{}:{{", quoted(field.name)));
            assert!(found.is_some(), "{} is out of order", field.name);
            at += found.unwrap_or(0);
        }
    }
}

// --- Strictness (what the service's strict mode needs) ---------------------------------------

const ALLOWED_KEYS: [&str; 8] = [
    "type",
    "description",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "anyOf",
];

fn walk_strict(node: &Value, path: &str) {
    let Value::Object(map) = node else {
        panic!("{path}: a schema node is an object");
    };
    for key in map.keys() {
        assert!(
            ALLOWED_KEYS.contains(&key.as_str()),
            "{path}: keyword {key}"
        );
    }
    if let Some(Value::Object(properties)) = map.get("properties") {
        assert_eq!(map["additionalProperties"], Value::Bool(false), "{path}");
        let required: BTreeSet<&str> = map["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let names: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
        assert_eq!(required, names, "{path}: every field is required");
        for (name, child) in properties {
            let described = child["description"].as_str().is_some_and(|d| !d.is_empty());
            assert!(described, "{path}.{name} has no description");
            walk_strict(child, &format!("{path}.{name}"));
        }
    }
    if let Some(items) = map.get("items") {
        walk_strict(items, &format!("{path}[]"));
    }
    if let Some(Value::Array(options)) = map.get("anyOf") {
        for option in options {
            walk_strict(option, &format!("{path}|"));
        }
    }
}

/// Levels of schema nodes (a field, an array, its item, an object), the way the service counts
/// nesting; the `properties` and `items` keywords themselves are not levels.
fn depth(node: &Value) -> usize {
    let children = |nodes: Vec<&Value>| nodes.into_iter().map(depth).max().unwrap_or(0);
    let mut below = Vec::new();
    if let Some(Value::Object(properties)) = node.get("properties") {
        below.extend(properties.values());
    }
    below.extend(node.get("items"));
    if let Some(Value::Array(options)) = node.get("anyOf") {
        below.extend(options);
    }
    1 + children(below)
}

fn properties(node: &Value) -> usize {
    match node {
        Value::Object(map) => {
            let own = map
                .get("properties")
                .and_then(Value::as_object)
                .map_or(0, |p| p.len());
            own + map.values().map(properties).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(properties).sum(),
        _ => 0,
    }
}

#[test]
fn every_object_is_closed_every_field_required_and_described() {
    for (name, text) in [
        ("round1", ROUND1),
        ("follow_up", FOLLOW_UP),
        ("answer_round", ANSWER_ROUND),
    ] {
        walk_strict(&serde_json::from_str::<Value>(text).unwrap(), name);
    }
}

#[test]
fn nesting_and_size_stay_inside_the_service_limits() {
    for text in [ROUND1, FOLLOW_UP, ANSWER_ROUND] {
        let value: Value = serde_json::from_str(text).unwrap();
        assert!(depth(&value) <= 10, "depth {}", depth(&value));
        assert!(properties(&value) <= 5000);
    }
    let round1: Value = serde_json::from_str(ROUND1).unwrap();
    assert!(
        depth(&round1) >= 6,
        "the deepest path is tasks > item > repeat > weekdays"
    );
}

#[test]
fn the_rules_are_in_the_descriptions() {
    for (text, label) in [
        (ROUND1, "round1"),
        (FOLLOW_UP, "follow_up"),
        (ANSWER_ROUND, "answer"),
    ] {
        let value: Value = serde_json::from_str(text).unwrap();
        check_descriptions(&value, label);
    }
    let round1: Value = serde_json::from_str(ROUND1).unwrap();
    let described = |field: &str| -> String {
        round1["properties"][field]["description"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(described("title").contains(&P_ORG_TITLE_MAX.to_string()));
    // the limits are the memo's own: the descriptions point to the Limits line
    for field in ["summary", "tasks", "events", "changes"] {
        let text = described(field);
        assert!(text.contains("Limits line"), "{field}");
        assert!(text.contains(&format!("{field} number")), "{field}");
        assert!(
            !text.contains("At most 3") && !text.contains("At most 10"),
            "{field}"
        );
    }
    let task = described("tasks");
    for rule in ["idea", "I have done", "deadline"] {
        assert!(task.contains(rule), "{rule}");
    }
    assert!(described("changes").contains("Never a new item"));
}

#[test]
fn the_priority_levels_are_named_and_the_questions_are_in_the_memos_language() {
    let round1: Value = serde_json::from_str(ROUND1).unwrap();
    let task = &round1["properties"]["tasks"]["items"]["properties"];
    let priority = task["priority"]["description"].as_str().unwrap();
    for level in ["1 low", "2 medium", "3 high", "4 urgent", "5 do now"] {
        assert!(priority.contains(level), "{level}");
    }
    let reminder = &task["reminders"]["items"]["properties"]["question"];
    let repeat = &task["repeat"]["anyOf"][0]["properties"];
    for (field, nullable) in [
        (reminder, true),
        (&repeat["rule_question"], true),
        (&repeat["until_question"], false),
    ] {
        let description = field["description"].as_str().unwrap();
        assert!(description.contains("memo's language"), "{description}");
        assert_eq!(description.contains("null"), nullable, "{description}");
    }
}

#[test]
fn the_schema_version_is_three() {
    assert_eq!(crate::params::K_ORG_SCHEMA, 3);
}

/// Fail closed on dates: a date field names Recorded and never today and a field that
/// can be null says when it is.
fn check_descriptions(node: &Value, path: &str) {
    if let Some(Value::Object(properties)) = node.get("properties") {
        for (name, child) in properties {
            let description = child["description"].as_str().unwrap();
            let nullable = child["type"]
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t == "null"))
                || child.get("anyOf").is_some();
            if nullable {
                assert!(
                    description.to_lowercase().contains("null"),
                    "{path}.{name}: says when it is null"
                );
            }
            if name.ends_with("_date") {
                assert!(description.contains("Recorded"), "{path}.{name}");
                assert!(description.contains("never against today"), "{path}.{name}");
            }
        }
    }
    match node {
        Value::Object(map) => map
            .values()
            .for_each(|child| check_descriptions(child, path)),
        Value::Array(items) => items
            .iter()
            .for_each(|child| check_descriptions(child, path)),
        _ => {}
    }
}

// --- The serde types against the table -------------------------------------------------------

/// A parsed JSON value that keeps the order of an object's keys.
#[derive(Debug)]
enum Shape {
    Null,
    Str(String),
    Other,
    Seq(Vec<Shape>),
    Map(Vec<(String, Shape)>),
}

impl<'de> Deserialize<'de> for Shape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Shape, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Shape;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Shape, E> {
                Ok(Shape::Null)
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Shape, E> {
                Ok(Shape::Other)
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Shape, E> {
                Ok(Shape::Other)
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Shape, E> {
                Ok(Shape::Other)
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Shape, E> {
                Ok(Shape::Str(v.to_string()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Shape, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Shape::Seq(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Shape, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Shape::Map(entries))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// `full`: every array has an item and nothing nullable is null, so the whole table is reached.
fn matches(shape: &Shape, ty: &Ty, full: bool, path: &str) {
    match (ty, shape) {
        (Ty::Null(_), Shape::Null) => assert!(!full, "{path}: null in the full sample"),
        (Ty::Null(inner), _) => matches(shape, inner, full, path),
        (Ty::Str, Shape::Str(_)) | (Ty::Int | Ty::Bool, Shape::Other) => {}
        (Ty::Enum(values), Shape::Str(v)) => assert!(values.contains(&v.as_str()), "{path}: {v}"),
        (Ty::Arr(item), Shape::Seq(items)) => {
            assert!(
                !full || !items.is_empty(),
                "{path}: empty in the full sample"
            );
            for item_shape in items {
                matches(item_shape, item, full, &format!("{path}[]"));
            }
        }
        (Ty::Obj(fields), Shape::Map(entries)) => {
            let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
            let names: Vec<&str> = fields.iter().map(|field| field.name).collect();
            assert_eq!(keys, names, "{path}: the keys, in order");
            for (field, (_, value)) in fields.iter().zip(entries) {
                matches(value, &field.ty, full, &format!("{path}.{}", field.name));
            }
        }
        (ty, shape) => panic!("{path}: {shape:?} where the table has {}", kind(ty)),
    }
}

fn kind(ty: &Ty) -> &'static str {
    match ty {
        Ty::Str => "a string",
        Ty::Int => "an integer",
        Ty::Bool => "a boolean",
        Ty::Enum(_) => "an enum",
        Ty::Arr(_) => "an array",
        Ty::Obj(_) => "an object",
        Ty::Null(_) => "a nullable",
    }
}

fn shape_of<T: serde::Serialize>(value: &T) -> Shape {
    serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn reminder() -> ReminderDraft {
    ReminderDraft {
        at_date: s("2026-10-23"),
        at_time: s("08:30"),
        day_part: Some(DayPartName::Morning),
        weekend: true,
        before_minutes: Some(60),
        phrase: s("an hour before"),
        question: s("When should I remind you?"),
    }
}

fn full_round1() -> Round1 {
    Round1 {
        language: "en".into(),
        title: "Dentist".into(),
        summary: vec!["a".into()],
        tags: vec!["health".into()],
        people: vec!["Anna".into()],
        projects: vec!["Home".into()],
        events: vec![EventDraft {
            title: "Dentist".into(),
            start_date: s("2026-10-23"),
            start_time: s("09:00"),
            day_part: Some(DayPartName::Evening),
            weekend: true,
            end_date: s("2026-10-23"),
            end_time: s("10:00"),
            length_minutes: Some(60),
            place: s("Main street"),
            people: vec!["Anna".into()],
            notes: s("bring card"),
            date_phrase: s("tomorrow at nine"),
            date_origin: DateOrigin::Relative,
            reminders: vec![reminder()],
        }],
        tasks: vec![TaskDraft {
            title: "Water the plants".into(),
            description: s("the ferns too"),
            project: s("Home"),
            tags: vec!["plants".into()],
            priority: 2,
            due_date: s("2026-10-26"),
            due_time: s("18:00"),
            day_part: Some(DayPartName::Midday),
            weekend: true,
            date_phrase: s("every Monday"),
            date_origin: DateOrigin::Explicit,
            reminders: vec![reminder()],
            repeat: Some(RepeatDraft {
                every: RepeatUnit::Week,
                interval: 1,
                weekdays: vec![DayName::Mon],
                month_day: Some(1),
                until_date: s("2026-12-25"),
                phrase: s("until Christmas"),
                until_question: "Until when?".into(),
                rule_question: s("From which day?"),
            }),
        }],
        changes: vec![ChangeDraft {
            kind: ChangeKind::RescheduleTask,
            phrase: "the dentist task".into(),
            all: true,
            new_date: s("2026-10-27"),
            new_time: s("10:00"),
            day_part: Some(DayPartName::Afternoon),
            weekend: true,
            date_origin: DateOrigin::Unknown,
        }],
    }
}

fn sparse_round1() -> Round1 {
    let full = full_round1();
    Round1 {
        events: vec![],
        tasks: vec![],
        changes: vec![],
        summary: vec![],
        ..full
    }
}

#[test]
fn round1_has_the_tables_fields_in_the_tables_order() {
    let table = Ty::Obj(ROUND1_FIELDS);
    matches(&shape_of(&full_round1()), &table, true, "round1");
    matches(&shape_of(&sparse_round1()), &table, false, "round1");
}

#[test]
fn a_task_without_dates_still_writes_every_key() {
    let mut round1 = full_round1();
    let task = &mut round1.tasks[0];
    task.description = None;
    task.project = None;
    task.due_date = None;
    task.due_time = None;
    task.day_part = None;
    task.weekend = false;
    task.date_phrase = None;
    task.date_origin = DateOrigin::Unknown;
    task.repeat = None;
    task.reminders.clear();
    let Shape::Map(entries) = shape_of(&round1) else {
        panic!("an object");
    };
    let Some((_, Shape::Seq(tasks))) = entries.iter().find(|(k, _)| k == "tasks") else {
        panic!("tasks");
    };
    matches(&tasks[0], &Ty::Obj(TASK), false, "task");
}

#[test]
fn follow_up_and_answer_have_the_tables_fields_in_the_tables_order() {
    let follow_up = FollowUp {
        changes: vec![ChangeMatch {
            change: 0,
            matches: vec![2, 3],
            clear: true,
            possible: vec![2],
            question: s("Which one?"),
        }],
    };
    matches(
        &shape_of(&follow_up),
        &Ty::Obj(FOLLOW_UP_FIELDS),
        true,
        "follow_up",
    );
    let answer = AnswerRound {
        resolution: Resolution::Resolve,
        matches: vec![1, 2],
        new_date: s("2026-10-27"),
        new_time: s("09:00"),
        question: s("Which one?"),
    };
    matches(&shape_of(&answer), &Ty::Obj(ANSWER_FIELDS), true, "answer");
    let sparse = AnswerRound {
        resolution: Resolution::Drop,
        matches: vec![],
        new_date: None,
        new_time: None,
        question: None,
    };
    matches(&shape_of(&sparse), &Ty::Obj(ANSWER_FIELDS), false, "answer");
}

fn names<T: serde::Serialize>(variants: &[T]) -> Vec<String> {
    variants
        .iter()
        .map(|v| {
            serde_json::to_value(v)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn every_enum_writes_exactly_the_values_of_the_schema() {
    use DayName::*;
    assert_eq!(
        names(&[
            DateOrigin::Explicit,
            DateOrigin::Relative,
            DateOrigin::Tomorrow,
            DateOrigin::DayAfterTomorrow,
            DateOrigin::Unknown
        ]),
        ORIGINS
    );
    assert_eq!(
        names(&[RepeatUnit::Day, RepeatUnit::Week, RepeatUnit::Month]),
        UNITS
    );
    assert_eq!(names(&[Mon, Tue, Wed, Thu, Fri, Sat, Sun]), DAYS);
    assert_eq!(
        names(&[
            ChangeKind::Done,
            ChangeKind::Reopen,
            ChangeKind::RescheduleTask,
            ChangeKind::RescheduleEvent,
            ChangeKind::Delete
        ]),
        KINDS
    );
    assert_eq!(
        names(&[
            DayPartName::Morning,
            DayPartName::Midday,
            DayPartName::Afternoon,
            DayPartName::Evening
        ]),
        DAY_PARTS
    );
    assert_eq!(
        names(&[Resolution::Resolve, Resolution::Drop, Resolution::Unclear]),
        RESOLUTIONS
    );
}

#[test]
fn the_weekday_names_map_to_the_calendars_weekdays() {
    use crate::time::Weekday;
    use DayName::*;
    let days = [Mon, Tue, Wed, Thu, Fri, Sat, Sun].map(DayName::weekday);
    assert_eq!(days, Weekday::ALL);
}

// --- Hand-written answers --------------------------------------------------------------------

const ROUND1_ANSWER: &str = r#"{
  "language": "de", "title": "Zahnarzt", "summary": ["Termin morgen", "Karte mitbringen"],
  "tags": ["Gesundheit"], "people": [], "projects": ["Haus"],
  "events": [{"title": "Zahnarzt", "start_date": "2026-10-23", "start_time": "09:00", "end_date": null,
    "end_time": null, "length_minutes": 45, "place": null, "people": [], "notes": null,
    "date_phrase": "morgen um neun", "date_origin": "relative", "reminders": []}],
  "tasks": [{"title": "Pflanzen giessen", "description": null, "project": "Haus", "tags": [],
    "priority": 0, "due_date": "2026-10-26", "due_time": null, "date_phrase": "jeden Montag",
    "date_origin": "explicit",
    "reminders": [{"at_date": null, "at_time": null, "before_minutes": 30, "phrase": "30 Minuten vorher", "question": null}],
    "repeat": {"every": "week", "interval": 1, "weekdays": ["mon"], "month_day": null,
      "until_date": "2026-12-25", "phrase": "bis Weihnachten", "until_question": "Bis wann?",
      "rule_question": null}}],
  "changes": [{"kind": "done", "phrase": "die Steuer", "new_date": null, "new_time": null,
    "date_origin": "none"}]
}"#;

#[test]
fn a_hand_written_round1_answer_parses() {
    let round1: Round1 = serde_json::from_str(ROUND1_ANSWER).unwrap();
    assert_eq!(round1.language, "de");
    assert_eq!(round1.summary.len(), 2);
    assert_eq!(round1.events[0].length_minutes, Some(45));
    assert_eq!(round1.events[0].date_origin, DateOrigin::Relative);
    let task = &round1.tasks[0];
    assert_eq!(task.reminders[0].before_minutes, Some(30));
    let repeat = task.repeat.as_ref().unwrap();
    assert_eq!(repeat.weekdays, [DayName::Mon]);
    assert_eq!(repeat.until_date.as_deref(), Some("2026-12-25"));
    assert_eq!(round1.changes[0].kind, ChangeKind::Done);
    assert_eq!(round1.changes[0].date_origin, DateOrigin::Unknown);
}

#[test]
fn an_absent_nullable_key_reads_as_null_but_an_absent_required_one_fails() {
    let mut value: Value = serde_json::from_str(ROUND1_ANSWER).unwrap();
    let task = &mut value["tasks"][0];
    task.as_object_mut().unwrap().remove("description");
    task.as_object_mut().unwrap().remove("repeat");
    let round1: Round1 = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(round1.tasks[0].description, None);
    assert_eq!(round1.tasks[0].repeat, None);

    for key in ["title", "tasks", "date_origin"] {
        let mut broken = value.clone();
        let object = if key == "date_origin" {
            &mut broken["tasks"][0]
        } else {
            &mut broken
        };
        object.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<Round1>(broken).is_err(), "{key}");
    }
}

#[test]
fn a_wrong_type_or_an_unknown_enum_value_fails() {
    for (from, to) in [
        ("\"date_origin\": \"explicit\"", "\"date_origin\": \"sure\""),
        ("\"priority\": 0", "\"priority\": \"high\""),
        ("\"kind\": \"done\"", "\"kind\": \"remove\""),
        ("\"every\": \"week\"", "\"every\": \"year\""),
        ("\"weekdays\": [\"mon\"]", "\"weekdays\": [\"monday\"]"),
    ] {
        let text = ROUND1_ANSWER.replace(from, to);
        assert_ne!(text, ROUND1_ANSWER, "{from}");
        assert!(serde_json::from_str::<Round1>(&text).is_err(), "{to}");
    }
    assert!(serde_json::from_str::<Round1>("{}").is_err());
    assert!(serde_json::from_str::<Round1>("[]").is_err());
}

#[test]
fn a_hand_written_follow_up_answer_parses() {
    let text = r#"{"changes": [
        {"change": 0, "matches": [3], "clear": true, "possible": [3], "question": null},
        {"change": 1, "matches": [], "clear": false, "possible": [1, 4], "question": "Welchen meinst du?"}]}"#;
    let follow_up: FollowUp = serde_json::from_str(text).unwrap();
    assert_eq!(follow_up.changes[0].matches, [3]);
    assert!(follow_up.changes[0].clear);
    assert!(follow_up.changes[1].matches.is_empty());
    assert_eq!(follow_up.changes[1].possible, [1, 4]);
    assert_eq!(
        follow_up.changes[1].question.as_deref(),
        Some("Welchen meinst du?")
    );
    assert!(serde_json::from_str::<FollowUp>(r#"{"changes": [{"change": 0}]}"#).is_err());
}

#[test]
fn a_hand_written_answer_round_parses() {
    let text = r#"{"resolution": "resolve", "matches": [2, 3], "new_date": "2026-10-27", "new_time": null, "question": null}"#;
    let answer: AnswerRound = serde_json::from_str(text).unwrap();
    assert_eq!(answer.resolution, Resolution::Resolve);
    assert_eq!(answer.matches, [2, 3]);
    assert_eq!(answer.new_date.as_deref(), Some("2026-10-27"));
    let unclear = r#"{"resolution": "unclear", "question": "Which dentist?"}"#;
    let answer: AnswerRound = serde_json::from_str(unclear).unwrap();
    assert_eq!(answer.resolution, Resolution::Unclear);
    assert!(answer.matches.is_empty());
    assert!(serde_json::from_str::<AnswerRound>(r#"{"resolution": "maybe"}"#).is_err());
}

#[test]
fn a_written_answer_reads_back_unchanged() {
    let round1 = full_round1();
    let text = serde_json::to_string(&round1).unwrap();
    assert_eq!(serde_json::from_str::<Round1>(&text).unwrap(), round1);
}

// --- Schema version 3 ------------------------------------------------------------

#[test]
fn the_wire_day_parts_map_to_the_dayparts_of_the_device() {
    use crate::organise::dayparts::DayPart;
    let parts = [
        DayPartName::Morning,
        DayPartName::Midday,
        DayPartName::Afternoon,
        DayPartName::Evening,
    ]
    .map(DayPartName::part);
    assert_eq!(parts, DayPart::ALL);
}

#[test]
fn a_version_2_answer_still_parses_with_nothing_said_for_the_new_keys() {
    let round1: Round1 = serde_json::from_str(ROUND1_ANSWER).unwrap();
    let task = &round1.tasks[0];
    assert_eq!((task.day_part, task.weekend), (None, false));
    assert_eq!(round1.events[0].day_part, None);
    assert!(!task.reminders[0].weekend);
    let change = &round1.changes[0];
    assert_eq!(
        (change.all, change.day_part, change.weekend),
        (false, None, false)
    );
    let follow_up: FollowUp = serde_json::from_str(
        r#"{"changes": [{"change": 0, "match": 3, "clear": true, "possible": [3], "question": null}]}"#,
    )
    .unwrap();
    assert!(
        follow_up.changes[0].matches.is_empty(),
        "the old key is not read"
    );
}

#[test]
fn version_3_answers_read_the_new_keys() {
    let text = ROUND1_ANSWER
        .replace(
            r#""kind": "done", "phrase": "die Steuer", "new_date": null, "new_time": null,"#,
            r#""kind": "delete", "phrase": "beide Termine", "all": true, "new_date": null, "new_time": null,
            "day_part": "evening", "weekend": true,"#,
        )
        .replace(
            r#""start_date": "2026-10-23", "start_time": "09:00","#,
            r#""start_date": null, "start_time": null, "day_part": "morning", "weekend": false,"#,
        );
    let round1: Round1 = serde_json::from_str(&text).unwrap();
    let change = &round1.changes[0];
    assert_eq!(change.kind, ChangeKind::Delete);
    assert_eq!((change.all, change.weekend), (true, true));
    assert_eq!(change.day_part, Some(DayPartName::Evening));
    assert_eq!(round1.events[0].day_part, Some(DayPartName::Morning));
    let bad = text.replace("\"evening\"", "\"night\"");
    assert!(serde_json::from_str::<Round1>(&bad).is_err());
}

#[test]
fn the_new_fields_say_when_they_are_null_and_name_their_partner_field() {
    let round1: Value = serde_json::from_str(ROUND1).unwrap();
    let task = &round1["properties"]["tasks"]["items"]["properties"];
    let part = &task["day_part"];
    assert_eq!(
        part["enum"].as_array().unwrap().len(),
        5,
        "four parts and null"
    );
    assert!(part["enum"].as_array().unwrap().contains(&Value::Null));
    assert!(part["description"]
        .as_str()
        .unwrap()
        .contains("time field is null"));
    assert!(task["weekend"]["description"]
        .as_str()
        .unwrap()
        .contains("date field is null"));
    let follow_up: Value = serde_json::from_str(FOLLOW_UP).unwrap();
    let matches = &follow_up["properties"]["changes"]["items"]["properties"]["matches"];
    assert_eq!(matches["type"], "array");
    assert!(follow_up["properties"]["changes"]["items"]["properties"]
        .get("match")
        .is_none());
}
