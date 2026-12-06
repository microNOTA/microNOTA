// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Within one format version a schema may only grow: a new optional key,
//! a new value of an enum (a new event kind behind its own switch). A removal, a changed type or a
//! rule that got stricter for the reader is a new version, and the device then names it in every
//! request (`K_OUT_FORMAT`). `breaking` compares the schema on disk (the last version published)
//! with the one the table now generates.

use std::collections::BTreeSet;

use serde_json::{json, Value};

/// Who writes the shape: the device (`Out`, receivers rely on its keys) or n8n (`In`, the device
/// relies on what it need not be sent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dir {
    Out,
    In,
}

const DEEPEST: usize = 64;

/// The node and what its `$ref` points at, so a keyword is found on either.
fn layers<'a>(root: &'a Value, node: &'a Value) -> Vec<&'a Value> {
    let mut found = vec![node];
    let mut at = node;
    while let Some(name) = at
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.strip_prefix("#/$defs/"))
    {
        match root["$defs"].get(name) {
            Some(target) if found.len() < DEEPEST => {
                found.push(target);
                at = target;
            }
            _ => break,
        }
    }
    found
}

fn get<'a>(layers: &[&'a Value], key: &str) -> Option<&'a Value> {
    layers.iter().find_map(|l| l.get(key))
}

fn names(v: Option<&Value>) -> BTreeSet<String> {
    match v {
        Some(Value::String(one)) => BTreeSet::from([one.clone()]),
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => BTreeSet::new(),
    }
}

struct Sides<'a> {
    old: &'a Value,
    new: &'a Value,
    dir: Dir,
}

impl Sides<'_> {
    fn node(&self, old: &Value, new: &Value, path: &str, out: &mut Vec<String>, depth: usize) {
        if depth > DEEPEST {
            return;
        }
        let (o, n) = (layers(self.old, old), layers(self.new, new));
        if names(get(&o, "type")) != names(get(&n, "type")) {
            out.push(format!("{path}: the type changed"));
        }
        if get(&o, "const") != get(&n, "const") {
            out.push(format!("{path}: the only value changed"));
        }
        if get(&o, "format") != get(&n, "format") {
            out.push(format!("{path}: the format changed"));
        }
        self.values(&o, &n, path, out);
        self.keys(&o, &n, path, out, depth);
        if let Some(items) = get(&o, "items") {
            match get(&n, "items") {
                Some(now) => self.node(items, now, &format!("{path}[]"), out, depth + 1),
                None => out.push(format!("{path}: the items are no longer described")),
            }
        }
        for list in ["oneOf", "anyOf", "allOf"] {
            self.options(&o, &n, list, path, out, depth);
        }
        self.conditions(&o, &n, path, out, depth);
    }

    /// Values may be added, never taken away, and a list may not appear where there was none.
    fn values(&self, o: &[&Value], n: &[&Value], path: &str, out: &mut Vec<String>) {
        let list = |l: &[&Value]| -> Option<Vec<Value>> {
            get(l, "enum").and_then(Value::as_array).cloned()
        };
        match (list(o), list(n)) {
            (Some(was), Some(now)) => {
                for v in was.iter().filter(|v| !now.contains(v)) {
                    out.push(format!("{path}: the value {v} is no longer allowed"));
                }
            }
            (None, Some(_)) => out.push(format!("{path}: it is now limited to a list of values")),
            _ => {}
        }
    }

    fn keys(&self, o: &[&Value], n: &[&Value], path: &str, out: &mut Vec<String>, depth: usize) {
        let empty = serde_json::Map::new();
        let props = |l: &[&Value]| {
            get(l, "properties")
                .and_then(Value::as_object)
                .unwrap_or(&empty)
                .clone()
        };
        let (was, now) = (props(o), props(n));
        for (key, old) in &was {
            match now.get(key) {
                Some(new) => self.node(old, new, &format!("{path}.{key}"), out, depth + 1),
                None => out.push(format!("{path}.{key} was removed")),
            }
        }
        let (was_req, now_req) = (names(get(o, "required")), names(get(n, "required")));
        match self.dir {
            Dir::Out => {
                for key in was_req.difference(&now_req) {
                    out.push(format!("{path}.{key} is no longer always there"));
                }
            }
            Dir::In => {
                for key in now_req.difference(&was_req) {
                    out.push(format!("{path}.{key} is now required of what n8n sends"));
                }
            }
        }
    }

    /// Every shape that was allowed is still allowed by some shape.
    fn options(
        &self,
        o: &[&Value],
        n: &[&Value],
        list: &str,
        path: &str,
        out: &mut Vec<String>,
        depth: usize,
    ) {
        let Some(Value::Array(was)) = get(o, list) else {
            return;
        };
        let now = get(n, list)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, old) in was.iter().enumerate() {
            let tried: Vec<Vec<String>> = now
                .iter()
                .map(|new| {
                    let mut found = Vec::new();
                    self.node(old, new, path, &mut found, depth + 1);
                    found
                })
                .collect();
            if tried.iter().any(Vec::is_empty) {
                continue;
            }
            out.push(format!("{path}: {list} shape {i} is no longer allowed"));
            // the nearest shape that remains says what was taken from it
            if let Some(nearest) = tried.iter().min_by_key(|found| found.len()) {
                out.extend(nearest.iter().map(|why| format!("  {why}")));
            }
        }
    }

    /// An `if` / `then` pair of `allOf`: the test is the same and what follows is not stricter.
    fn conditions(
        &self,
        o: &[&Value],
        n: &[&Value],
        path: &str,
        out: &mut Vec<String>,
        depth: usize,
    ) {
        let Some(Value::Array(was)) = get(o, "allOf") else {
            return;
        };
        let now = get(n, "allOf")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for old in was.iter().filter(|p| p.get("if").is_some()) {
            let paired = now.iter().find(|new| new.get("if") == old.get("if"));
            match (old.get("then"), paired.and_then(|p| p.get("then"))) {
                (Some(was_then), Some(now_then)) => {
                    self.node(
                        was_then,
                        now_then,
                        &format!("{path} (then)"),
                        out,
                        depth + 1,
                    );
                }
                _ => out.push(format!(
                    "{path}: a rule of allOf was removed or its test changed"
                )),
            }
        }
    }
}

/// What the new schema takes away from, or demands more of, the old one.
pub(super) fn breaking(old: &Value, new: &Value, dir: Dir) -> Vec<String> {
    let mut out = Vec::new();
    Sides { old, new, dir }.node(old, new, "$", &mut out, 0);
    out
}

/// Whether the schema `new`, made for format `now`, may replace `old`.
pub(super) fn gate(old: &Value, new: &Value, now: u32, dir: Dir) -> Result<(), String> {
    let was = old["x-format"].as_u64().unwrap_or(0);
    let now_format = u64::from(now);
    if now_format < was {
        return Err(format!("K_OUT_FORMAT went down from {was} to {now}"));
    }
    if now_format > was {
        return Ok(());
    }
    let found = breaking(old, new, dir);
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "format {now} may only grow, but:\n  {}\nRaise K_OUT_FORMAT or restore what was published.",
        found.join("\n  ")
    ))
}

// --- The rule itself -------------------------------------------------------------------------

fn base() -> Value {
    json!({
        "x-format": 1,
        "$defs": {"when": {"type": "object", "properties": {"d": {"type": "string"}}, "required": ["d"]}},
        "type": "object",
        "properties": {
            "a": {"type": "integer"},
            "k": {"type": "string", "enum": ["x", "y"]},
            "w": {"$ref": "#/$defs/when"},
            "l": {"type": "array", "items": {"type": "object", "properties": {"q": {"type": "string"}}, "required": ["q"]}},
            "n": {"type": ["string", "null"]},
            "o": {"oneOf": [
                {"type": "object", "properties": {"kind": {"const": "p"}}, "required": ["kind"]},
                {"type": "object", "properties": {"kind": {"const": "q"}}, "required": ["kind"]}
            ]}
        },
        "required": ["a", "k", "w", "l", "n", "o"],
        "additionalProperties": false,
        "allOf": [{
            "if": {"properties": {"k": {"enum": ["x"]}}, "required": ["k"]},
            "then": {"properties": {"a": {"type": "integer"}}, "required": ["a"]}
        }]
    })
}

fn mutated(f: impl FnOnce(&mut Value)) -> Value {
    let mut v = base();
    f(&mut v);
    v
}

fn changes(new: &Value, dir: Dir) -> Vec<String> {
    breaking(&base(), new, dir)
}

#[test]
fn a_schema_is_not_breaking_itself() {
    assert!(changes(&base(), Dir::Out).is_empty());
    assert!(changes(&base(), Dir::In).is_empty());
}

#[test]
fn a_removed_key_is_breaking_in_a_shape_and_in_a_shape_it_refers_to() {
    let top = mutated(|v| {
        v["properties"].as_object_mut().unwrap().remove("a");
        v["required"] = json!(["k", "w", "l", "n", "o"]);
    });
    assert!(changes(&top, Dir::Out)
        .iter()
        .any(|c| c.contains("$.a was removed")));
    let deep = mutated(|v| {
        v["$defs"]["when"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("d");
        v["$defs"]["when"]["required"] = json!([]);
    });
    assert!(changes(&deep, Dir::Out)
        .iter()
        .any(|c| c.contains("$.w.d was removed")));
    let item = mutated(|v| {
        v["properties"]["l"]["items"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("q");
    });
    assert!(changes(&item, Dir::Out)
        .iter()
        .any(|c| c.contains("$.l[].q was removed")));
}

#[test]
fn a_changed_type_is_breaking_wherever_it_is() {
    for (path, new) in [
        (
            "$.a: the type changed",
            mutated(|v| v["properties"]["a"]["type"] = json!("string")),
        ),
        (
            "$.n: the type changed",
            mutated(|v| v["properties"]["n"]["type"] = json!("string")),
        ),
        (
            "$.w.d: the type changed",
            mutated(|v| v["$defs"]["when"]["properties"]["d"]["type"] = json!("integer")),
        ),
        (
            "$.l[].q: the type changed",
            mutated(|v| {
                v["properties"]["l"]["items"]["properties"]["q"]["type"] = json!("integer")
            }),
        ),
    ] {
        assert!(
            changes(&new, Dir::Out).iter().any(|c| c.contains(path)),
            "{path}"
        );
    }
}

#[test]
fn a_value_taken_from_an_enum_or_a_changed_constant_is_breaking_but_an_added_one_is_not() {
    let fewer = mutated(|v| v["properties"]["k"]["enum"] = json!(["x"]));
    assert!(changes(&fewer, Dir::Out)
        .iter()
        .any(|c| c.contains("\"y\" is no longer allowed")));
    let more = mutated(|v| v["properties"]["k"]["enum"] = json!(["x", "y", "z"]));
    assert!(changes(&more, Dir::Out).is_empty());
    let constant =
        mutated(|v| v["properties"]["o"]["oneOf"][0]["properties"]["kind"]["const"] = json!("r"));
    assert!(!changes(&constant, Dir::Out).is_empty());
}

#[test]
fn a_shape_taken_from_a_one_of_is_breaking_but_an_added_one_is_not() {
    let fewer = mutated(|v| {
        v["properties"]["o"]["oneOf"].as_array_mut().unwrap().pop();
    });
    assert!(changes(&fewer, Dir::Out)
        .iter()
        .any(|c| c.contains("oneOf shape 1")));
    let more = mutated(|v| {
        v["properties"]["o"]["oneOf"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "null"}));
    });
    assert!(changes(&more, Dir::Out).is_empty());
}

#[test]
fn a_new_optional_key_is_an_addition_in_both_directions() {
    let new = mutated(|v| v["properties"]["extra"] = json!({"type": "string"}));
    assert!(changes(&new, Dir::Out).is_empty());
    assert!(changes(&new, Dir::In).is_empty());
}

#[test]
fn a_new_required_key_is_an_addition_of_the_device_but_not_of_n8n() {
    let new = mutated(|v| {
        v["properties"]["extra"] = json!({"type": "string"});
        v["required"] = json!(["a", "k", "w", "l", "n", "o", "extra"]);
    });
    assert!(changes(&new, Dir::Out).is_empty());
    assert!(changes(&new, Dir::In)
        .iter()
        .any(|c| c.contains("extra is now required")));
}

#[test]
fn a_key_that_stops_being_always_there_is_breaking_for_receivers_only() {
    let new = mutated(|v| v["required"] = json!(["k", "w", "l", "n", "o"]));
    assert!(changes(&new, Dir::Out)
        .iter()
        .any(|c| c.contains("$.a is no longer always there")));
    assert!(changes(&new, Dir::In).is_empty());
}

#[test]
fn a_rule_of_all_of_that_got_stricter_or_went_is_breaking() {
    let stricter = mutated(|v| v["allOf"][0]["then"]["properties"]["a"]["type"] = json!("string"));
    assert!(!changes(&stricter, Dir::Out).is_empty());
    let gone = mutated(|v| v["allOf"] = json!([]));
    assert!(changes(&gone, Dir::Out)
        .iter()
        .any(|c| c.contains("allOf was removed")));
    let other_test = mutated(|v| v["allOf"][0]["if"]["properties"]["k"]["enum"] = json!(["y"]));
    assert!(!changes(&other_test, Dir::Out).is_empty());
}

#[test]
fn a_removal_fails_unless_the_format_rose() {
    let removed = mutated(|v| {
        v["properties"].as_object_mut().unwrap().remove("a");
        v["required"] = json!(["k", "w", "l", "n", "o"]);
    });
    let why = gate(&base(), &removed, 1, Dir::Out).unwrap_err();
    assert!(
        why.contains("$.a was removed") && why.contains("K_OUT_FORMAT"),
        "{why}"
    );
    assert!(gate(&base(), &removed, 2, Dir::Out).is_ok());
    let changed_type = mutated(|v| v["properties"]["a"]["type"] = json!("string"));
    assert!(gate(&base(), &changed_type, 1, Dir::Out).is_err());
    assert!(gate(&base(), &changed_type, 2, Dir::Out).is_ok());
}

#[test]
fn an_addition_passes_within_the_version_and_a_lower_format_never_does() {
    let added = mutated(|v| v["properties"]["extra"] = json!({"type": "string"}));
    assert!(gate(&base(), &added, 1, Dir::Out).is_ok());
    assert!(gate(&base(), &base(), 1, Dir::Out).is_ok());
    let old = mutated(|v| v["x-format"] = json!(3));
    assert!(gate(&old, &base(), 2, Dir::Out)
        .unwrap_err()
        .contains("went down"));
}
