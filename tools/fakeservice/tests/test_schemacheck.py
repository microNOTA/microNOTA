# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fakeservice/schemacheck.py.

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import json
import os
import sys
import unittest
from pathlib import Path

HERE = Path(os.path.abspath(__file__)).parent
TOOL = HERE.parent
REPO = TOOL.parent.parent
sys.path.insert(0, str(TOOL))

import outletfake  # noqa: E402
import schemacheck as sc  # noqa: E402

DEVICE_SCHEMAS = {
    "round1": "round1.json",
    "follow_up": "follow_up.json",
    "answer": "answer_round.json",
}
ANSWERS = REPO / "tools/evalset/answers/gpt-6-luna-none"


def device_schema(round_name):
    path = REPO / "crates/core/src/organise/schema" / DEVICE_SCHEMAS[round_name]
    return json.loads(path.read_text(encoding="utf-8"))


def answer_text(path):
    parts = json.loads(path.read_text(encoding="utf-8"))["output"][0]["content"]
    return next(p["text"] for p in parts if p["type"] == "output_text")


OBJ = {
    "type": "object",
    "properties": {"a": {"type": "string"}, "b": {"type": "integer"}},
    "required": ["a"],
    "additionalProperties": False,
}


class Rules(unittest.TestCase):
    def test_type_names_the_path_and_both_types(self):
        self.assertEqual(sc.check({"type": "integer"}, 3), [])
        self.assertEqual(
            sc.check({"type": "integer"}, "3"), ["$: string where integer"]
        )
        self.assertEqual(
            sc.check({"type": "integer"}, 3.5), ["$: number where integer"]
        )
        self.assertEqual(
            sc.check({"type": "integer"}, True), ["$: boolean where integer"]
        )
        self.assertEqual(sc.check({"type": ["string", "null"]}, None), [])
        self.assertEqual(
            sc.check({"type": ["string", "null"]}, 1),
            ["$: integer where string or null"],
        )

    def test_required_and_additional_properties(self):
        self.assertEqual(sc.check(OBJ, {"a": "x"}), [])
        self.assertEqual(sc.check(OBJ, {}), ["$: a is missing"])
        self.assertEqual(
            sc.check(OBJ, {"a": "x", "c": 1}), ["$: c is not in the schema"]
        )

    def test_the_path_runs_through_properties_and_items(self):
        schema = {
            "type": "object",
            "properties": {"list": {"type": "array", "items": OBJ}},
        }
        self.assertEqual(
            sc.check(schema, {"list": [{"a": "x"}, {"a": 2}]}),
            ["$.list[1].a: integer where string"],
        )
        self.assertEqual(sc.check(schema, {"list": [{}]}), ["$.list[0]: a is missing"])

    def test_enum_and_const_tell_the_types_apart(self):
        nullable = {"type": ["string", "null"], "enum": ["a", None]}
        self.assertEqual(sc.check(nullable, None), [])
        self.assertEqual(sc.check(nullable, "a"), [])
        self.assertEqual(sc.check(nullable, "b"), ['$: "b" is none of ["a", null]'])
        self.assertEqual(sc.check({"const": 1}, 1), [])
        self.assertTrue(sc.check({"const": 1}, True))
        self.assertTrue(sc.check({"const": 1}, 1.0))

    def test_combinators(self):
        one = {"oneOf": [{"type": "integer"}, {"type": "number"}]}
        self.assertEqual(sc.check(one, 1), ["$: 2 of 2 shapes fit, exactly one must"])
        self.assertEqual(sc.check(one, 1.5), [])
        any_of = {"anyOf": [{"type": "integer"}, {"type": "null"}]}
        self.assertEqual(sc.check(any_of, None), [])
        self.assertEqual(sc.check(any_of, "x"), ["$: none of 2 shapes fit"])
        cond = {
            "allOf": [
                {
                    "if": {"properties": {"k": {"enum": ["a"]}}, "required": ["k"]},
                    "then": {"required": ["v"]},
                }
            ]
        }
        self.assertEqual(sc.check(cond, {"k": "b"}), [])
        self.assertEqual(sc.check(cond, {"k": "a"}), ["$: v is missing"])

    def test_ref_into_defs_keeps_its_siblings(self):
        schema = {
            "$defs": {"n": {"type": "integer"}},
            "type": "object",
            "properties": {"a": {"$ref": "#/$defs/n", "const": 3}},
        }
        self.assertEqual(sc.check(schema, {"a": 3}), [])
        self.assertTrue(sc.check(schema, {"a": 4}))
        self.assertTrue(sc.check(schema, {"a": "3"}))

    def test_formats(self):
        date = {"type": "string", "format": "date"}
        self.assertEqual(sc.check(date, "2026-10-23"), [])
        for bad in ("2026-13-01", "2026-10-32", "26-10-23", "2026/10/23", ""):
            self.assertTrue(sc.check(date, bad), bad)
        instant = {"type": "string", "format": "date-time"}
        for good in ("2026-11-01T14:02:11Z", "2026-11-01T15:02:11+01:00"):
            self.assertEqual(sc.check(instant, good), [], good)
        for bad in ("2026-11-01T14:02:11", "2026-11-01T24:02:11Z", "yesterday"):
            self.assertTrue(sc.check(instant, bad), bad)

    def test_an_unknown_keyword_stops_the_checker(self):
        with self.assertRaisesRegex(sc.SchemaError, "keyword minItems"):
            sc.lint({"type": "array", "minItems": 1})
        with self.assertRaisesRegex(sc.SchemaError, "keyword pattern"):
            sc.check({"type": "string", "pattern": "x"}, "x")
        with self.assertRaisesRegex(sc.SchemaError, "format uuid"):
            sc.lint({"type": "string", "format": "uuid"})
        with self.assertRaisesRegex(sc.SchemaError, "additionalProperties"):
            sc.lint({"type": "object", "additionalProperties": True})
        with self.assertRaisesRegex(sc.SchemaError, "is not defined"):
            sc.lint({"$ref": "#/$defs/none"})


class SharedWithTheOutlet(unittest.TestCase):
    def test_the_outlet_fake_uses_this_checker(self):
        self.assertIs(outletfake.check, sc.check)
        self.assertIs(outletfake.lint, sc.lint)
        self.assertIs(outletfake.SchemaError, sc.SchemaError)

    def test_the_outlet_reports_a_body_that_is_no_object(self):
        errors = []
        outletfake.inspect_json({}, b"[1,2]", "delivery", {}, errors)
        self.assertEqual(errors, ["body is array where object"])

    def test_the_published_examples_fit_their_schemas(self):
        schemas = outletfake.load_schemas(outletfake.SCHEMA_DIR)
        checked = 0
        for path in sorted((REPO / "docs/outlet/examples").glob("*.json")):
            name = path.name.split(".")[0]
            if name not in schemas:
                continue
            found = sc.check(
                schemas[name], json.loads(path.read_text(encoding="utf-8"))
            )
            self.assertEqual(found, [], path.name)
            checked += 1
        self.assertGreater(checked, 10)


class DeviceSchemas(unittest.TestCase):
    """The organiser's strict schemas (crates/core/src/organise/schema/) are inside the checker's subset."""

    def test_the_checker_knows_every_keyword_of_the_three_schemas(self):
        for name in DEVICE_SCHEMAS:
            sc.lint(device_schema(name))

    def test_every_stored_answer_fits_the_schema_of_its_round(self):
        checked = 0
        for path in sorted(ANSWERS.glob("*.json")):
            round_name = path.name.split(".")[1]
            found = sc.check(device_schema(round_name), json.loads(answer_text(path)))
            self.assertEqual(found, [], path.name)
            checked += 1
        self.assertGreater(checked, 80)

    def test_a_broken_answer_names_the_first_failing_path(self):
        answer = json.loads(answer_text(ANSWERS / "032.round1.json"))
        answer["title"] = 7
        self.assertEqual(
            sc.check(device_schema("round1"), answer), ["$.title: integer where string"]
        )
        answer["title"] = "Memo"
        del answer["tasks"][0]["due_date"]
        found = sc.check(device_schema("round1"), answer)
        self.assertEqual(found, ["$.tasks[0]: due_date is missing"])
        answer["extra"] = []
        self.assertIn(
            "$: extra is not in the schema", sc.check(device_schema("round1"), answer)
        )


if __name__ == "__main__":
    unittest.main()
