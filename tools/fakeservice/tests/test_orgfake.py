# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fakeservice/orgfake.py: the schema judgement and the transcript-only fallback.

The judge (`judge`) and the fallback (`Organiser.identify`); the HTTP side is in selftest.sh.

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

import orgfake  # noqa: E402

SCHEMAS = REPO / "crates/core/src/organise/schema"
NAMES = {
    "round1": ("memo_round1", "round1.json"),
    "follow_up": ("memo_follow_up", "follow_up.json"),
    "answer": ("memo_answer", "answer_round.json"),
}
EVALSET = orgfake.Evalset()


def schema_of(round_name):
    return json.loads((SCHEMAS / NAMES[round_name][1]).read_text(encoding="utf-8"))


def request(round_name, user, schema=None):
    """The `info` of a well-formed request of that round, through `parse_request`."""
    body = {
        "model": orgfake.ORG_MODEL,
        "store": False,
        "reasoning": {"effort": "none"},
        "max_output_tokens": 500,
        "input": [
            {"role": "developer", "content": "Rules."},
            {"role": "user", "content": user},
        ],
        "text": {
            "format": {
                "type": "json_schema",
                "name": NAMES[round_name][0],
                "strict": True,
                "schema": schema or schema_of(round_name),
            }
        },
    }
    info, problem = orgfake.parse_request(json.dumps(body), orgfake.ORG_MODEL)
    assert problem is None, problem
    return info


def round1_user(case_id, recorded=None, projects=None):
    case = EVALSET_CASES[case_id]
    recorded = recorded or case["recorded"]
    projects = projects if projects is not None else case["projects"]
    return (
        f"Recorded: Thu {recorded} ({case['zone']})\nCalendar:\nThu {recorded[:10]} (+0)\n"
        f"Projects: {', '.join(projects) or '(none)'}\nTags: (none)\n\n{case['transcript']}"
    )


EVALSET_CASES = {
    p.stem: json.loads(p.read_text(encoding="utf-8"))
    for p in (REPO / "tools/evalset/cases").glob("*.json")
}


class Judge(unittest.TestCase):
    def info(self):
        return request("round1", round1_user("032"))

    def stored(self, case_id, round_name):
        info = request(round_name, round1_user(case_id))
        return info, orgfake.build("recorded", info, case_id, EVALSET)[1]

    def test_a_recorded_answer_fits_the_schema_the_device_sent(self):
        info, body = self.stored("032", "round1")
        self.assertEqual(orgfake.judge("recorded", info, body), ("ok", None, 0))

    def test_the_generic_answer_fits_every_round(self):
        for round_name in NAMES:
            info = request(round_name, 'Changes:\n0. done · "milk" · open tasks\n\nx')
            body = orgfake.build("generic", info, None, EVALSET)[1]
            self.assertEqual(orgfake.judge("generic", info, body)[0], "ok", round_name)

    def test_an_answer_that_breaks_the_schema_names_the_first_failing_path(self):
        info, body = self.stored("032", "round1")
        schema = schema_of("round1")
        schema["properties"]["title"]["type"] = "integer"
        broken = dict(info, schema=schema)
        self.assertEqual(
            orgfake.judge("recorded", broken, body), ("mismatch", "$.title", 1)
        )

    def test_a_missing_required_key_is_a_mismatch_at_its_object(self):
        info, body = self.stored("032", "round1")
        schema = schema_of("round1")
        schema["properties"]["mood"] = {"type": "string"}
        schema["required"].append("mood")
        self.assertEqual(
            orgfake.judge("recorded", dict(info, schema=schema), body),
            ("mismatch", "$", 1),
        )

    def test_a_schema_with_a_keyword_outside_the_subset_is_not_judged(self):
        info, body = self.stored("032", "round1")
        schema = schema_of("round1")
        schema["properties"]["summary"]["minItems"] = 1
        self.assertEqual(
            orgfake.judge("recorded", dict(info, schema=schema), body),
            ("unsupported", None, 0),
        )

    def test_a_script_that_is_broken_on_purpose_is_not_judged(self):
        info = self.info()
        for script in ("wrong-shape", "bad-json", "incomplete", "refusal"):
            body = orgfake.build(script, info, None, EVALSET)[1]
            self.assertEqual(orgfake.judge(script, info, body), (None, None, 0), script)

    def test_an_answer_round_script_is_judged_against_its_own_round(self):
        answer = request("answer", "Question: ?\n\nAnswer:\nx")
        body = orgfake.build("answer-resolve", answer, None, EVALSET)[1]
        self.assertEqual(orgfake.judge("answer-resolve", answer, body)[0], "ok")
        other = self.info()
        body = orgfake.build("answer-resolve", other, None, EVALSET)[1]
        self.assertEqual(orgfake.judge("answer-resolve", other, body)[0], "mismatch")

    def test_the_path_never_holds_a_value_of_the_answer(self):
        info, body = self.stored("032", "round1")
        schema = schema_of("round1")
        schema["properties"]["language"]["enum"] = ["xx"]
        found = orgfake.judge("recorded", dict(info, schema=schema), body)
        self.assertEqual(found, ("mismatch", "$.language", 1))

    def test_parse_request_keeps_the_schema_the_device_sent(self):
        self.assertEqual(self.info()["schema"], schema_of("round1"))


class Fallback(unittest.TestCase):
    """A transcript of a case with other projects and another recording time is still that case."""

    def identify(self, user):
        organiser = orgfake.Organiser(EVALSET)
        return organiser.identify(request("round1", user))[0]

    def test_the_cases_own_request_is_found_by_its_context(self):
        self.assertEqual(self.identify(round1_user("032")), "032")

    def test_other_projects_and_another_time_fall_back_to_the_transcript(self):
        user = round1_user(
            "032", recorded="2026-12-24 08:00", projects=["Zeta", "Omega"]
        )
        key = (
            orgfake.norm(EVALSET_CASES["032"]["transcript"]),
            "2026-12-24 08:00",
            ("Zeta", "Omega"),
            (),
        )
        self.assertNotIn(key, EVALSET.by_context)
        self.assertEqual(self.identify(user), "032")

    def test_a_transcript_in_no_case_is_no_case(self):
        user = round1_user("032").replace(
            EVALSET_CASES["032"]["transcript"], "In no case at all."
        )
        self.assertIsNone(self.identify(user))

    def test_case_032_is_the_first_with_its_transcript(self):
        text = orgfake.norm(EVALSET_CASES["032"]["transcript"])
        self.assertEqual(EVALSET.by_transcript[text], "032")


if __name__ == "__main__":
    unittest.main()
