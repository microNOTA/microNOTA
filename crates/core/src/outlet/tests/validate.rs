// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A checker for the subset of JSON Schema 2020-12 the format's files use (no
//! validator crate). A keyword it does not know panics, so the generator cannot start
//! writing something that is then silently not checked.

use serde_json::{json, Value};

const KNOWN: &[&str] = &[
    "$schema",
    "$comment",
    "$defs",
    "$ref",
    "title",
    "description",
    "x-format",
    "type",
    "format",
    "const",
    "enum",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "oneOf",
    "anyOf",
    "allOf",
    "if",
    "then",
];

/// Checks `value` against the schema `root`; the errors, each with the path it is at.
pub(super) fn check(root: &Value, value: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    walk(root, root, value, "$", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Panics with the errors where `value` does not fit `root`.
pub(in crate::outlet) fn assert_valid(what: &str, root: &Value, value: &Value) {
    if let Err(errors) = check(root, value) {
        panic!("{what}:\n  {}\nin {value}", errors.join("\n  "));
    }
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(v: &Value, name: &str) -> bool {
    match name {
        "number" => matches!(v, Value::Number(_)),
        "integer" => type_of(v) == "integer",
        other => type_of(v) == other,
    }
}

fn digits(text: &str, from: usize, n: usize) -> Option<u32> {
    let part = text.get(from..from + n)?;
    part.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| part.parse().ok())?
}

fn is_date(text: &str) -> bool {
    let ok = text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-';
    let (Some(_), Some(month), Some(day)) =
        (digits(text, 0, 4), digits(text, 5, 2), digits(text, 8, 2))
    else {
        return false;
    };
    ok && (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// RFC 3339: `2026-11-01T14:02:11Z` or `2026-11-01T15:02:11+01:00`.
fn is_date_time(text: &str) -> bool {
    let b = text.as_bytes();
    let date_ok = text.get(..10).is_some_and(is_date);
    if b.len() < 20 || !date_ok || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return false;
    }
    let clock = [(11, 24), (14, 60), (17, 61)];
    if !clock
        .iter()
        .all(|&(at, below)| digits(text, at, 2).is_some_and(|n| n < below))
    {
        return false;
    }
    match text.get(19..).unwrap_or_default() {
        "Z" => true,
        zone => {
            zone.len() == 6
                && matches!(zone.as_bytes()[0], b'+' | b'-')
                && zone.as_bytes()[3] == b':'
                && digits(zone, 1, 2).is_some_and(|h| h < 24)
                && digits(zone, 4, 2).is_some_and(|m| m < 60)
        }
    }
}

fn fits(root: &Value, node: &Value, v: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    walk(root, node, v, "$", &mut errors);
    errors
}

fn walk(root: &Value, node: &Value, v: &Value, path: &str, errors: &mut Vec<String>) {
    let Value::Object(keys) = node else {
        panic!("{path}: a schema node is an object");
    };
    for key in keys.keys() {
        assert!(KNOWN.contains(&key.as_str()), "{path}: keyword {key}");
    }
    if let Some(r) = keys.get("$ref") {
        let name = r
            .as_str()
            .and_then(|r| r.strip_prefix("#/$defs/"))
            .unwrap_or_else(|| panic!("{path}: reference {r}"));
        let target = root["$defs"]
            .get(name)
            .unwrap_or_else(|| panic!("{path}: {name} is not defined"));
        walk(root, target, v, path, errors);
    }
    if let Some(t) = keys.get("type") {
        let names: Vec<&str> = match t {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            other => panic!("{path}: type {other}"),
        };
        if !names.iter().any(|n| is_type(v, n)) {
            errors.push(format!(
                "{path}: {} where {}",
                type_of(v),
                names.join(" or ")
            ));
            return;
        }
    }
    if let Some(c) = keys.get("const") {
        if c != v {
            errors.push(format!("{path}: {v} where the only value is {c}"));
        }
    }
    if let Some(Value::Array(values)) = keys.get("enum") {
        if !values.contains(v) {
            errors.push(format!(
                "{path}: {v} is none of {}",
                Value::Array(values.clone())
            ));
        }
    }
    if let (Some(Value::String(f)), Value::String(text)) = (keys.get("format"), v) {
        let ok = match f.as_str() {
            "date" => is_date(text),
            "date-time" => is_date_time(text),
            other => panic!("{path}: format {other}"),
        };
        if !ok {
            errors.push(format!("{path}: {text:?} is not a {f}"));
        }
    }
    object(root, keys, v, path, errors);
    if let (Some(items), Value::Array(list)) = (keys.get("items"), v) {
        for (i, item) in list.iter().enumerate() {
            walk(root, items, item, &format!("{path}[{i}]"), errors);
        }
    }
    combinators(root, keys, v, path, errors);
}

fn object(
    root: &Value,
    keys: &serde_json::Map<String, Value>,
    v: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    let Value::Object(map) = v else { return };
    if let Some(Value::Array(required)) = keys.get("required") {
        for name in required.iter().filter_map(Value::as_str) {
            if !map.contains_key(name) {
                errors.push(format!("{path}: {name} is missing"));
            }
        }
    }
    let properties = keys.get("properties").and_then(Value::as_object);
    for (name, value) in map {
        match properties.and_then(|p| p.get(name)) {
            Some(child) => walk(root, child, value, &format!("{path}.{name}"), errors),
            None => match keys.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    errors.push(format!("{path}: {name} is not in the schema"))
                }
                None => {}
                Some(other) => panic!("{path}: additionalProperties {other}"),
            },
        }
    }
}

fn combinators(
    root: &Value,
    keys: &serde_json::Map<String, Value>,
    v: &Value,
    path: &str,
    errors: &mut Vec<String>,
) {
    if let Some(Value::Array(options)) = keys.get("oneOf") {
        let results: Vec<Vec<String>> = options.iter().map(|o| fits(root, o, v)).collect();
        let matching = results.iter().filter(|r| r.is_empty()).count();
        if matching != 1 {
            errors.push(format!(
                "{path}: {matching} of {} shapes fit, exactly one must",
                options.len()
            ));
            if matching == 0 {
                if let Some(best) = results.iter().min_by_key(|r| r.len()) {
                    errors.extend(best.iter().map(|e| format!("{path} (closest shape) {e}")));
                }
            }
        }
    }
    if let Some(Value::Array(options)) = keys.get("anyOf") {
        if !options.iter().any(|o| fits(root, o, v).is_empty()) {
            errors.push(format!("{path}: none of {} shapes fit", options.len()));
        }
    }
    if let Some(Value::Array(all)) = keys.get("allOf") {
        for part in all {
            walk(root, part, v, path, errors);
        }
    }
    if let (Some(test), Some(then)) = (keys.get("if"), keys.get("then")) {
        if fits(root, test, v).is_empty() {
            walk(root, then, v, path, errors);
        }
    }
}

// --- The checker itself ----------------------------------------------------------------------

fn errors_of(schema: Value, value: Value) -> Vec<String> {
    check(&schema, &value).err().unwrap_or_default()
}

fn mentions(errors: &[String], text: &str) -> bool {
    errors.iter().any(|e| e.contains(text))
}

#[test]
fn types_are_checked_and_an_integer_is_not_a_fraction() {
    let schema = json!({"type": "integer"});
    assert!(errors_of(schema.clone(), json!(3)).is_empty());
    assert!(mentions(
        &errors_of(schema.clone(), json!("3")),
        "string where integer"
    ));
    assert!(mentions(
        &errors_of(schema, json!(3.5)),
        "number where integer"
    ));
    let nullable = json!({"type": ["string", "null"]});
    assert!(errors_of(nullable.clone(), json!(null)).is_empty());
    assert!(!errors_of(nullable, json!(1)).is_empty());
    assert!(errors_of(json!({"type": "boolean"}), json!(true)).is_empty());
    assert!(!errors_of(json!({"type": "array"}), json!({})).is_empty());
}

#[test]
fn a_missing_required_key_and_an_extra_key_are_errors() {
    let schema = json!({
        "type": "object",
        "properties": {"a": {"type": "string"}, "b": {"type": "integer"}},
        "required": ["a"],
        "additionalProperties": false
    });
    assert!(errors_of(schema.clone(), json!({"a": "x"})).is_empty());
    assert!(errors_of(schema.clone(), json!({"a": "x", "b": 1})).is_empty());
    assert!(mentions(
        &errors_of(schema.clone(), json!({})),
        "a is missing"
    ));
    assert!(mentions(
        &errors_of(schema.clone(), json!({"a": "x", "c": 1})),
        "c is not in the schema"
    ));
    assert!(mentions(
        &errors_of(schema, json!({"a": "x", "b": "1"})),
        "$.b: string where integer"
    ));
}

#[test]
fn const_and_enum_take_null_as_a_value() {
    assert!(errors_of(json!({"const": 1}), json!(1)).is_empty());
    assert!(!errors_of(json!({"const": 1}), json!(2)).is_empty());
    let e = json!({"type": ["string", "null"], "enum": ["a", null]});
    assert!(errors_of(e.clone(), json!(null)).is_empty());
    assert!(errors_of(e.clone(), json!("a")).is_empty());
    assert!(mentions(&errors_of(e, json!("b")), "is none of"));
}

#[test]
fn arrays_check_each_item_and_say_which() {
    let schema = json!({"type": "array", "items": {"type": "integer"}});
    assert!(errors_of(schema.clone(), json!([1, 2])).is_empty());
    assert!(mentions(&errors_of(schema, json!([1, "x"])), "$[1]"));
}

#[test]
fn one_of_needs_exactly_one_and_any_of_at_least_one() {
    let one = json!({"oneOf": [{"type": "integer"}, {"type": "number"}]});
    assert!(mentions(&errors_of(one.clone(), json!(1)), "2 of 2"));
    assert!(errors_of(one.clone(), json!(1.5)).is_empty());
    assert!(mentions(&errors_of(one, json!("x")), "0 of 2"));
    let any = json!({"anyOf": [{"type": "integer"}, {"type": "number"}]});
    assert!(errors_of(any.clone(), json!(1)).is_empty());
    assert!(!errors_of(any, json!("x")).is_empty());
}

#[test]
fn if_then_applies_only_where_the_test_fits() {
    let schema = json!({
        "type": "object",
        "allOf": [{
            "if": {"properties": {"k": {"enum": ["a"]}}, "required": ["k"]},
            "then": {"properties": {"v": {"type": "integer"}}, "required": ["v"]}
        }]
    });
    assert!(errors_of(schema.clone(), json!({"k": "b"})).is_empty());
    assert!(errors_of(schema.clone(), json!({"k": "a", "v": 1})).is_empty());
    assert!(mentions(
        &errors_of(schema.clone(), json!({"k": "a"})),
        "v is missing"
    ));
    assert!(!errors_of(schema, json!({"k": "a", "v": "x"})).is_empty());
}

#[test]
fn references_are_followed_and_their_siblings_still_apply() {
    let schema = json!({
        "$defs": {"n": {"type": "integer"}},
        "type": "object",
        "properties": {"a": {"$ref": "#/$defs/n", "const": 3}}
    });
    assert!(errors_of(schema.clone(), json!({"a": 3})).is_empty());
    assert!(!errors_of(schema.clone(), json!({"a": 4})).is_empty());
    assert!(!errors_of(schema, json!({"a": "3"})).is_empty());
}

#[test]
fn dates_and_instants_are_checked_for_their_form_and_range() {
    let date = json!({"type": "string", "format": "date"});
    assert!(errors_of(date.clone(), json!("2026-10-23")).is_empty());
    for bad in [
        "2026-13-01",
        "2026-10-32",
        "26-10-23",
        "2026-10-2x",
        "2026/10/23",
        "",
    ] {
        assert!(!errors_of(date.clone(), json!(bad)).is_empty(), "{bad}");
    }
    let instant = json!({"type": "string", "format": "date-time"});
    for good in [
        "2026-11-01T14:02:11Z",
        "2026-11-01T15:02:11+01:00",
        "2026-11-01T09:32:11-04:30",
    ] {
        assert!(errors_of(instant.clone(), json!(good)).is_empty(), "{good}");
    }
    for bad in [
        "2026-11-01T14:02:11",
        "2026-11-01 14:02:11Z",
        "2026-11-01T24:02:11Z",
        "2026-11-01T14:60:11Z",
        "2026-11-01T14:02:11+0100",
        "2026-11-01",
        "yesterday",
    ] {
        assert!(!errors_of(instant.clone(), json!(bad)).is_empty(), "{bad}");
    }
}

#[test]
#[should_panic(expected = "keyword pattern")]
fn a_keyword_the_checker_does_not_know_is_not_ignored() {
    let _ = check(&json!({"pattern": "x"}), &json!("x"));
}
