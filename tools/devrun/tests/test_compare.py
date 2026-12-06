# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of `devrun compare`: each tolerance kind at both edges, one-sided values, the table.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import json
import os
import unittest

import support

C = support.load("compare")
D = support.load("devrun")


def rec(value, unit, kind, file="card/TELEM.TXT", line=7):
    return {
        "value": value,
        "unit": unit,
        "kind": kind,
        "file": file,
        "line": line,
        "n": 1,
    }


class Edges(unittest.TestCase):
    """judge(kind, unit, before, after) -> (tolerance text, within?): the edge passes, one step beyond fails."""

    def ok(self, kind, unit, before, after):
        return C.judge(kind, unit, before, after)[1]

    def test_time_is_ten_percent_or_fifty_ms_the_larger(self):
        # 1000 ms: 10 % = 100 ms is the larger
        self.assertTrue(self.ok("time", "ms", 1000, 1100))
        self.assertFalse(self.ok("time", "ms", 1000, 1101))
        # 100 ms: 50 ms is the larger
        self.assertTrue(self.ok("time", "ms", 100, 150))
        self.assertFalse(self.ok("time", "ms", 100, 151))
        # faster is within
        self.assertTrue(self.ok("time", "ms", 1000, 10))

    def test_time_edge_is_exact_for_decimals(self):
        self.assertTrue(self.ok("time", "ms", 1234.5, 1357.95))
        self.assertFalse(self.ok("time", "ms", 1234.5, 1357.96))

    def test_time_in_seconds_uses_the_same_fifty_ms(self):
        self.assertTrue(self.ok("time", "s", 0.5, 0.55))
        self.assertFalse(self.ok("time", "s", 0.5, 0.551))
        self.assertTrue(self.ok("time", "s", 100, 110))
        self.assertFalse(self.ok("time", "s", 100, 110.01))

    def test_heap_may_be_two_kib_lower(self):
        self.assertTrue(self.ok("heap", "B", 30000, 30000 - 2048))
        self.assertFalse(self.ok("heap", "B", 30000, 30000 - 2049))
        self.assertTrue(self.ok("heap", "B", 30000, 90000))

    def test_a_heap_use_may_be_two_kib_higher_and_never_judged_by_the_heap_rule(self):
        self.assertTrue(self.ok("heapuse", "B", 8000, 8000 + 2048))
        self.assertFalse(self.ok("heapuse", "B", 8000, 8000 + 2049))
        self.assertTrue(self.ok("heapuse", "B", 8000, 100))
        # the control: the same growth that heapuse refuses is a pass as a "heap" floor
        self.assertTrue(self.ok("heap", "B", 8000, 8000 + 2049))

    def test_stack_may_be_256_b_lower(self):
        self.assertTrue(self.ok("stack", "B", 3000, 3000 - 256))
        self.assertFalse(self.ok("stack", "B", 3000, 3000 - 257))
        self.assertTrue(self.ok("stack", "B", 3000, 9000))

    def test_size_may_be_64_kib_larger(self):
        self.assertTrue(self.ok("size", "B", 5727352, 5727352 + 65536))
        self.assertFalse(self.ok("size", "B", 5727352, 5727352 + 65537))
        self.assertTrue(self.ok("size", "B", 5727352, 5000000))

    def test_awake_is_five_percent(self):
        self.assertTrue(self.ok("awake", "ms", 20000, 21000))
        self.assertFalse(self.ok("awake", "ms", 20000, 21001))
        self.assertTrue(self.ok("awake", "ms", 20000, 100))

    def test_none_must_be_equal(self):
        self.assertTrue(self.ok("none", "count", 0, 0))
        self.assertFalse(self.ok("none", "count", 0, 1))
        self.assertFalse(self.ok("none", "count", 3, 2))

    def test_a_kind_in_the_wrong_unit_or_unknown_is_never_within(self):
        self.assertFalse(self.ok("heap", "ms", 1, 1))
        self.assertFalse(self.ok("time", "B", 1, 1))
        self.assertFalse(self.ok("bogus", "B", 1, 1))


class Table(unittest.TestCase):
    def rows(self, before, after):
        return {r[0]: r for r in C.compare(before, after)}

    def test_a_value_on_one_side_only_is_a_fail(self):
        rows = self.rows(
            {"a": rec(1, "count", "none"), "b": rec(5, "ms", "time")},
            {"a": rec(1, "count", "none"), "c": rec(9, "ms", "time")},
        )
        self.assertEqual(rows["a"][-1], "PASS")
        self.assertEqual(rows["b"][-1], "**FAIL**")
        self.assertIn("before only", rows["b"][5])
        self.assertEqual(rows["c"][-1], "**FAIL**")
        self.assertIn("after only", rows["c"][5])

    def test_a_changed_kind_or_unit_is_a_fail(self):
        rows = self.rows({"a": rec(1, "ms", "time")}, {"a": rec(1, "s", "time")})
        self.assertEqual(rows["a"][-1], "**FAIL**")
        self.assertIn("differs", rows["a"][5])

    def test_the_row_has_before_after_delta_tolerance_and_where(self):
        (r,) = C.compare(
            {"x": rec(1000, "ms", "time")},
            {"x": rec(1090, "ms", "time", "card/FLD_0001.LOG", 12)},
        )
        self.assertEqual(
            r,
            [
                "x",
                "ms",
                "1000",
                "1090",
                "+90",
                "+10 % or +50 ms, the larger (+100 ms)",
                "card/FLD_0001.LOG:12",
                "PASS",
            ],
        )

    def test_the_before_values_come_first_in_their_order(self):
        names = [
            r[0]
            for r in C.compare(
                {"z": rec(1, "B", "heap"), "a": rec(1, "B", "heap")},
                {"m": rec(1, "B", "heap"), "z": rec(1, "B", "heap")},
            )
        ]
        self.assertEqual(names, ["z", "a", "m"])

    def test_the_verdict_names_the_values_outside(self):
        text, verdict = C.render(
            C.compare(
                {"h": rec(30000, "B", "heap"), "t": rec(100, "ms", "time")},
                {"h": rec(20000, "B", "heap"), "t": rec(120, "ms", "time")},
            ),
            "A/values.json",
            "B/values.json",
        )
        self.assertEqual(verdict, "FAIL")
        self.assertIn("Verdict: **FAIL** (1 of 2 values within their tolerance)", text)
        self.assertIn("`h`", text.split("Outside the tolerance")[1])
        self.assertNotIn("`t`", text.split("Outside the tolerance")[1])

    def test_no_values_at_all_is_not_a_pass(self):
        self.assertEqual(C.render([], "A", "B")[1], "FAIL")


class Command(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.stubs = support.Stubs(self.root)

    def run_folder(self, name, values, runname="regression"):
        path = os.path.join(self.root, name)
        os.makedirs(path)
        with open(os.path.join(path, "values.json"), "w") as fh:
            json.dump({"format": 1, "files": [], "values": values}, fh)
        support.write(
            os.path.join(path, "runfile.toml"), f'[run]\nname = "{runname}"\n'
        )
        return path

    def go(self, *args):
        code = D.main(["compare", *args], self.stubs.env(D, hooks={"compare": C}))
        return code, "\n".join(self.stubs.out)

    def test_it_is_a_subcommand_and_writes_before_after_md_into_the_after_folder(self):
        a = self.run_folder("a", {"x": rec(1000, "ms", "time")})
        b = self.run_folder("b", {"x": rec(1050, "ms", "time")})
        parser = D.build_parser(self.stubs.env(D))
        args = parser.parse_args(["compare", a, b])
        self.assertEqual(args.func.__name__, "cmd_compare")
        code, out = self.go(a, b)
        self.assertEqual(code, 0, out)
        with open(os.path.join(b, "before-after.md")) as fh:
            text = fh.read()
        self.assertIn("| x | ms | 1000 | 1050 | +50 |", text)
        self.assertIn("Verdict: **PASS**", text)

    def test_exit_1_when_a_value_is_outside_and_2_when_a_file_is_missing(self):
        a = self.run_folder("a", {"x": rec(30000, "B", "heap")})
        b = self.run_folder("b", {"x": rec(1000, "B", "heap")})
        self.assertEqual(self.go(a, b)[0], 1)
        code, out = self.go(a, os.path.join(self.root, "nothere"))
        self.assertEqual(code, 2)
        self.assertIn("refused", out)

    def test_runs_of_different_run_files_are_refused(self):
        a = self.run_folder("a", {"x": rec(1, "count", "none")}, "regression")
        b = self.run_folder("b", {"x": rec(1, "count", "none")}, "short")
        code, out = self.go(a, b)
        self.assertEqual(code, 2)
        self.assertIn("different run files", out)

    def test_a_values_json_that_is_not_the_analysers_is_refused(self):
        a = self.run_folder("a", {})
        bad = support.write(os.path.join(self.root, "bad.json"), "[1, 2]")
        self.assertEqual(self.go(a, bad)[0], 2)
        self.assertEqual(
            self.go(a, support.write(os.path.join(self.root, "nojson.json"), "{"))[0], 2
        )

    def test_the_output_option(self):
        a = self.run_folder("a", {"x": rec(1, "count", "none")})
        b = self.run_folder("b", {"x": rec(1, "count", "none")})
        out = os.path.join(self.root, "table.md")
        self.assertEqual(self.go(a, b, "-o", out)[0], 0)
        self.assertTrue(os.path.isfile(out))

    def test_it_reads_the_analysers_real_values_json(self):
        day = os.path.join(support.REPO, "tools", "fieldlog", "tests", "day")
        analyse = os.path.join(support.REPO, "tools", "fieldlog", "analyse.py")
        import subprocess

        folders = []
        for name in ("a", "b"):
            out = os.path.join(self.root, name)
            os.makedirs(out)
            support.write(os.path.join(out, "runfile.toml"), '[run]\nname = "day"\n')
            res = subprocess.run(
                [
                    "python3",
                    "-I",
                    analyse,
                    os.path.join(day, "TELEM.TXT"),
                    os.path.join(day, "FLD_0001.LOG"),
                    "-o",
                    os.path.join(out, "report.md"),
                    "--values",
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            folders.append(out)
        code, out = self.go(*folders)
        self.assertEqual(code, 0, out)
        with open(os.path.join(folders[1], "before-after.md")) as fh:
            self.assertNotIn("**FAIL**", fh.read())


if __name__ == "__main__":
    unittest.main()
