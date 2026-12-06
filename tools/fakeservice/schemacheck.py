# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The JSON Schema subset checker of the LAN fakes.

A port of `crates/core/src/outlet/tests/validate.rs`: the keywords the outlet's schema files and the organiser's
strict `json_schema` formats use (`type`, `enum`, `const`, `properties`, `required`, `additionalProperties: false`,
`items`, `anyOf`/`oneOf`/`allOf`, `if`/`then`, `$ref` into `$defs`, the formats `date` and `date-time`). A keyword
outside that subset raises `SchemaError` (`lint` finds it up front), so the checker never ignores one silently.
`check(root, value)` returns the errors, each with the path it is at (`$.tasks[0].title: string where integer`);
`outletfake.py` checks the outlet's requests with it and `orgfake.py` the model's answers. Python 3 standard library only.
"""

import json


class SchemaError(Exception):
    pass


KNOWN = frozenset(
    (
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
    )
)
TYPES = ("null", "boolean", "integer", "number", "string", "array", "object")
DIGITS = "0123456789"


def type_of(v):
    if v is None:
        return "null"
    if isinstance(v, bool):
        return "boolean"
    if isinstance(v, int):
        return "integer"
    if isinstance(v, float):
        return "number"
    if isinstance(v, str):
        return "string"
    if isinstance(v, list):
        return "array"
    return "object"


def is_type(v, name):
    if name == "number":
        return type_of(v) in ("integer", "number")
    return type_of(v) == name


def same(a, b):
    """JSON equality where 1, 1.0 and true differ (as `serde_json::Value`'s does)."""
    kind = type_of(a)
    if kind != type_of(b):
        return False
    if kind == "array":
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    if kind == "object":
        return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    return a == b


def digits(text, start, n):
    part = text[start : start + n]
    if len(part) != n or not all(c in DIGITS for c in part):
        return None
    return int(part)


def is_date(text):
    if len(text) != 10 or text[4] != "-" or text[7] != "-":
        return False
    year, month, day = digits(text, 0, 4), digits(text, 5, 2), digits(text, 8, 2)
    if year is None or month is None or day is None:
        return False
    return 1 <= month <= 12 and 1 <= day <= 31


def is_date_time(text):
    """RFC 3339: `2026-11-01T14:02:11Z` or `2026-11-01T15:02:11+01:00`."""
    if len(text) < 20 or not is_date(text[:10]):
        return False
    if text[10] != "T" or text[13] != ":" or text[16] != ":":
        return False
    for start, below in ((11, 24), (14, 60), (17, 61)):
        n = digits(text, start, 2)
        if n is None or n >= below:
            return False
    zone = text[19:]
    if zone == "Z":
        return True
    if len(zone) != 6 or zone[0] not in "+-" or zone[3] != ":":
        return False
    hours, minutes = digits(zone, 1, 2), digits(zone, 4, 2)
    return hours is not None and hours < 24 and minutes is not None and minutes < 60


def resolve(root, ref, path):
    name = (
        ref[len("#/$defs/") :]
        if isinstance(ref, str) and ref.startswith("#/$defs/")
        else None
    )
    if name is None:
        raise SchemaError(f"{path}: reference {ref!r}")
    target = root.get("$defs", {}).get(name)
    if target is None:
        raise SchemaError(f"{path}: {name} is not defined")
    return target


def fits(root, node, v):
    errors = []
    walk(root, node, v, "$", errors)
    return errors


def walk(root, node, v, path, errors):
    if not isinstance(node, dict):
        raise SchemaError(f"{path}: a schema node is an object")
    for key in node:
        if key not in KNOWN:
            raise SchemaError(f"{path}: keyword {key}")
    if "$ref" in node:
        walk(root, resolve(root, node["$ref"], path), v, path, errors)
    if "type" in node:
        t = node["type"]
        names = [t] if isinstance(t, str) else t
        if not any(is_type(v, n) for n in names):
            errors.append(f"{path}: {type_of(v)} where {' or '.join(names)}")
            return
    if "const" in node and not same(node["const"], v):
        errors.append(
            f"{path}: {json.dumps(v)} where the only value is {json.dumps(node['const'])}"
        )
    if isinstance(node.get("enum"), list) and not any(same(e, v) for e in node["enum"]):
        errors.append(f"{path}: {json.dumps(v)} is none of {json.dumps(node['enum'])}")
    if isinstance(node.get("format"), str) and isinstance(v, str):
        check_format = {"date": is_date, "date-time": is_date_time}.get(node["format"])
        if check_format is None:
            raise SchemaError(f"{path}: format {node['format']}")
        if not check_format(v):
            errors.append(f"{path}: {json.dumps(v)} is not a {node['format']}")
    if isinstance(v, dict):
        walk_object(root, node, v, path, errors)
    if "items" in node and isinstance(v, list):
        for i, item in enumerate(v):
            walk(root, node["items"], item, f"{path}[{i}]", errors)
    walk_combinators(root, node, v, path, errors)


def walk_object(root, node, v, path, errors):
    for name in node.get("required") or []:
        if name not in v:
            errors.append(f"{path}: {name} is missing")
    properties = node.get("properties") or {}
    for name, value in v.items():
        if name in properties:
            walk(root, properties[name], value, f"{path}.{name}", errors)
        elif "additionalProperties" in node:
            if node["additionalProperties"] is not False:
                raise SchemaError(
                    f"{path}: additionalProperties {node['additionalProperties']!r}"
                )
            errors.append(f"{path}: {name} is not in the schema")


def walk_combinators(root, node, v, path, errors):
    if isinstance(node.get("oneOf"), list):
        options = node["oneOf"]
        results = [fits(root, o, v) for o in options]
        matching = sum(1 for r in results if not r)
        if matching != 1:
            errors.append(
                f"{path}: {matching} of {len(options)} shapes fit, exactly one must"
            )
            if matching == 0 and results:
                best = min(results, key=len)
                errors.extend(f"{path} (closest shape) {e}" for e in best)
    if isinstance(node.get("anyOf"), list):
        if not any(not fits(root, o, v) for o in node["anyOf"]):
            errors.append(f"{path}: none of {len(node['anyOf'])} shapes fit")
    if isinstance(node.get("allOf"), list):
        for part in node["allOf"]:
            walk(root, part, v, path, errors)
    if "if" in node and "then" in node and not fits(root, node["if"], v):
        walk(root, node["then"], v, path, errors)


def check(root, value):
    """The errors of `value` against the schema `root`, each with the path it is at; [] when it fits."""
    errors = []
    walk(root, root, value, "$", errors)
    return errors


def lint(root):
    """Raises SchemaError for a keyword, reference, type or format the checker does not know."""

    def node(n, path):
        if not isinstance(n, dict):
            raise SchemaError(f"{path}: a schema node is an object")
        for key in n:
            if key not in KNOWN:
                raise SchemaError(f"{path}: keyword {key}")
        if "$ref" in n:
            resolve(root, n["$ref"], path)
        t = n.get("type")
        for name in [t] if isinstance(t, str) else (t or []):
            if name not in TYPES:
                raise SchemaError(f"{path}: type {name!r}")
        if "format" in n and n["format"] not in ("date", "date-time"):
            raise SchemaError(f"{path}: format {n['format']}")
        if "additionalProperties" in n and n["additionalProperties"] is not False:
            raise SchemaError(
                f"{path}: additionalProperties {n['additionalProperties']!r}"
            )
        for group in ("$defs", "properties"):
            for name, child in (n.get(group) or {}).items():
                node(child, f"{path}.{name}")
        for group in ("oneOf", "anyOf", "allOf"):
            for i, child in enumerate(n.get(group) or []):
                node(child, f"{path}.{group}[{i}]")
        for key in ("items", "if", "then"):
            if key in n:
                node(n[key], f"{path}.{key}")

    node(root, "$")
