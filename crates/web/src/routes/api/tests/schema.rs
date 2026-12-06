// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A checker of the subset of JSON Schema the published files use, enough to hold the API's
//! records to `docs/outlet/schema/*.json`: `type`, `properties`, `required`,
//! `additionalProperties`, `items`, `$ref`, `anyOf`, `oneOf`, `enum`, `const`. A keyword it does
//! not know panics, so a file that grows a rule cannot slip past unchecked.

use nota_core::outlet::wire::json::{from_slice, json, Value};

const KNOWN: &[&str] = &[
    "$schema",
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
];

/// The schema file `name` (for example `task.json`).
pub(in crate::routes) fn load(name: &str) -> Value {
    let path = format!(
        "{}/../../docs/outlet/schema/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    from_slice(text.as_bytes()).expect("a schema file is JSON")
}

/// Panics with the errors where `value` does not fit `root`.
pub(in crate::routes) fn assert_valid(what: &str, root: &Value, value: &Value) {
    let mut errors = Vec::new();
    walk(root, root, value, "$", &mut errors);
    assert!(
        errors.is_empty(),
        "{what}: {}\nin {value}",
        errors.join("; ")
    );
}

fn is_type(v: &Value, name: &str) -> bool {
    match name {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        other => panic!("unknown type {other}"),
    }
}

fn fits(root: &Value, node: &Value, v: &Value) -> bool {
    let mut errors = Vec::new();
    walk(root, node, v, "$", &mut errors);
    errors.is_empty()
}

fn walk(root: &Value, node: &Value, v: &Value, path: &str, errors: &mut Vec<String>) {
    let keys = node.as_object().expect("a schema node is an object");
    for key in keys.keys() {
        assert!(
            KNOWN.contains(&key.as_str()),
            "keyword {key} is not checked"
        );
    }
    if let Some(Value::String(target)) = keys.get("$ref") {
        let name = target.strip_prefix("#/$defs/").expect("a local reference");
        walk(root, &root["$defs"][name], v, path, errors);
    }
    match keys.get("type") {
        Some(Value::String(t)) if !is_type(v, t) => errors.push(format!("{path}: not a {t}")),
        Some(Value::Array(ts)) if !ts.iter().any(|t| is_type(v, t.as_str().unwrap_or(""))) => {
            errors.push(format!("{path}: none of the types"));
        }
        _ => {}
    }
    if let Some(Value::Array(allowed)) = keys.get("enum") {
        if !allowed.contains(v) {
            errors.push(format!("{path}: {v} is not one of the values"));
        }
    }
    if let Some(constant) = keys.get("const") {
        if constant != v {
            errors.push(format!("{path}: {v} is not {constant}"));
        }
    }
    if let (Some(Value::Object(properties)), Value::Object(fields)) = (keys.get("properties"), v) {
        for (name, value) in fields {
            match properties.get(name) {
                Some(schema) => walk(root, schema, value, &format!("{path}.{name}"), errors),
                None if keys.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    errors.push(format!("{path}: unexpected key {name}"));
                }
                None => {}
            }
        }
        for name in keys
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = name.as_str().unwrap_or_default();
            if !fields.contains_key(name) {
                errors.push(format!("{path}: missing key {name}"));
            }
        }
    }
    if let (Some(items), Value::Array(list)) = (keys.get("items"), v) {
        for (i, item) in list.iter().enumerate() {
            walk(root, items, item, &format!("{path}[{i}]"), errors);
        }
    }
    if let Some(Value::Array(any)) = keys.get("anyOf") {
        if !any.iter().any(|part| fits(root, part, v)) {
            errors.push(format!("{path}: fits none of anyOf"));
        }
    }
    if let Some(Value::Array(one)) = keys.get("oneOf") {
        if one.iter().filter(|part| fits(root, part, v)).count() != 1 {
            errors.push(format!("{path}: does not fit exactly one of oneOf"));
        }
    }
}

#[test]
fn the_checker_sees_a_missing_key_an_extra_key_and_a_wrong_type() {
    let schema = json!({
        "type": "object",
        "properties": {"a": {"type": "integer"}, "b": {"type": ["string", "null"]}},
        "required": ["a", "b"],
        "additionalProperties": false,
    });
    let bad =
        |value: Value| std::panic::catch_unwind(|| assert_valid("x", &schema, &value)).is_err();
    assert!(!bad(json!({"a": 1, "b": null})));
    assert!(bad(json!({"a": 1})));
    assert!(bad(json!({"a": 1, "b": "x", "c": 3})));
    assert!(bad(json!({"a": 1.5, "b": "x"})));
}
