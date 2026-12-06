# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the analyser's value registry, `--values` and `--assert`.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'
"""

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")
DAY = os.path.join(HERE, "day")
OLD = os.path.join(HERE, "old")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_values", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_values"] = A
spec.loader.exec_module(A)

DAY_FILES = [os.path.join(DAY, "TELEM.TXT"), os.path.join(DAY, "FLD_0001.LOG")]

# The checks: every one holds on the sim's day.
HOLDING = """
[run]
name = "day-checks"

[[check]]
value = "stk_app.min"
op = ">="
limit = 2048

[[check]]
value = "heapmin.min"
op = ">="
limit = 40960

[[check]]
value = "heap_session.min"
op = ">="
limit = 41500

[[check]]
value = "first_frame_ms.max"
op = "<"
limit = 2500

[[check]]
value = "crash.count"
op = "=="
limit = 0

[[check]]
value = "alarm_off_s.max"
op = "<="
limit = 5
"""

IMPOSSIBLE = """
[[check]]
value = "stk_app.min"
op = ">="
limit = 4001
"""

NO_DATA_CHECK = """
[[check]]
value = "heap_web.min"
op = ">="
limit = 32768
"""


class Case(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = self._tmp.name

    def write(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)
        return path

    def cli(self, files, *args):
        out = os.path.join(self.dir, "out", "report.md")
        p = subprocess.run(
            [sys.executable, "-I", TOOL, *files, "-o", out, *args],
            capture_output=True,
            text=True,
            check=False,
        )
        return p, os.path.dirname(out)

    def values(self, text_t="", text_fld=""):
        files = []
        if text_t:
            files.append(self.write("TELEM.TXT", text_t))
        if text_fld:
            files.append(self.write("FLD_0001.LOG", text_fld))
        return A.find_values(A.analyse(files))


def slurp(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read()


def heap_line(boot, up, at, free, low):
    return f"E,boot={boot},up={up},k=heap,at={at},free={free},largest=1000,min={low}\n"


class RegistryTest(unittest.TestCase):
    def test_every_entry_has_its_shape(self):
        self.assertTrue(A.REGISTRY)
        for name, v in A.REGISTRY.items():
            self.assertEqual(v.name, name)
            self.assertIn(v.kind, A.KINDS, name)
            self.assertTrue(v.unit and v.source, name)
            self.assertTrue(v.extract is None or callable(v.extract), name)
        self.assertEqual(
            [n for n, v in A.REGISTRY.items() if v.extract is None], ["image_bytes"]
        )

    def test_the_values_of_plan_4_4_are_there(self):
        want = {f"stk_{t}.min" for t in A.THREADS}
        want |= {
            "heap_boot.min",
            "heapmin.min",
            "heap_session.min",
            "heap_web.min",
            "first_frame_ms.max",
            "wake_to_home_ms.max",
            "join_ms.max",
            "tls_heap.max",
            "idle_to_sleep_ms.max",
            "alarm_off_s.max",
            "crash.count",
            "refused.count",
            "unexp.count",
            "fld_lost.sum",
            "image_bytes",
        }
        want |= {f"awake_ms.{w}.sum" for w in A.WAKES}
        self.assertLessEqual(want, set(A.REGISTRY))

    def test_a_name_is_registered_once(self):
        with self.assertRaises(ValueError):
            A.register("stk_app.min", "B", "stack", "again", None)

    def test_the_kinds_follow_the_tolerances_of_spec_00(self):
        kinds = {n: v.kind for n, v in A.REGISTRY.items()}
        self.assertEqual(kinds["stk_app.min"], "stack")
        self.assertEqual(kinds["heap_web.min"], "heap")
        self.assertEqual(kinds["join_ms.max"], "time")
        self.assertEqual(kinds["image_bytes"], "size")
        self.assertEqual(kinds["awake_ms.alarm.sum"], "awake")
        self.assertEqual(kinds["crash.count"], "none")


class DayValuesTest(unittest.TestCase):
    """Each value read from the day fixture, with the line it names (checked against the raw lines)."""

    @classmethod
    def setUpClass(cls):
        cls.res = A.analyse(DAY_FILES)
        cls.found = A.find_values(cls.res)

    def at(self, name):
        f = self.found[name]
        return f.value, f.where()

    def test_t_values_name_the_line_that_holds_them(self):
        self.assertEqual(self.at("stk_app.min"), (4000, "TELEM.TXT:2"))
        self.assertEqual(self.at("stk_tx.min"), (6800, "TELEM.TXT:1"))
        self.assertEqual(self.at("heap_boot.min"), (148000, "TELEM.TXT:1"))
        self.assertEqual(self.at("heapmin.min"), (41500, "TELEM.TXT:1"))
        self.assertEqual(self.at("alarm_off_s.max"), (1, "TELEM.TXT:2"))
        self.assertEqual(self.at("idle_to_sleep_ms.max"), (565, "TELEM.TXT:2"))

    def test_sums_per_wake_and_counts(self):
        self.assertEqual(self.at("awake_ms.power_on.sum"), (104095, "TELEM.TXT:1"))
        self.assertEqual(self.at("awake_ms.alarm.sum"), (22295, "TELEM.TXT:2"))
        self.assertEqual(self.at("refused.count"), (2, "TELEM.TXT:3"))
        self.assertEqual(self.at("unexp.count")[0], 0)
        self.assertEqual(self.at("fld_lost.sum")[0], 0)
        self.assertEqual(self.at("crash.count"), (0, "-"))

    def test_event_values(self):
        self.assertEqual(self.at("first_frame_ms.max"), (2118, "FLD_0001.LOG:16"))
        self.assertEqual(self.at("join_ms.max"), (3100, "FLD_0001.LOG:10"))

    def test_the_session_floor_is_a_fall_inside_the_window(self):
        # org_end's `min` fell from 52000 to 41500 between two steps of the join..end window
        self.assertEqual(self.at("heap_session.min"), (41500, "FLD_0001.LOG:21"))

    def test_tls_heap_is_the_fall_into_conn_open(self):
        # the steps are not in file order: sess_end (up 14800, free 131000) comes before conn_open (up 21000, free 70000)
        self.assertEqual(self.at("tls_heap.max"), (61000, "FLD_0001.LOG:23"))

    def test_what_the_day_lacks_is_absent_not_zero(self):
        for name in (
            "heap_web.min",
            "wake_to_home_ms.max",
            "awake_ms.timer.sum",
            "stk_web.min",
            "image_bytes",
        ):
            self.assertNotIn(name, self.found)

    def test_old_fixtures_give_only_what_they_carry(self):
        old = A.find_values(A.analyse([os.path.join(OLD, "TELEM.TXT")]))
        self.assertEqual(old["awake_ms.timer.sum"].value, 140 + 150)
        for name in (
            "stk_app.min",
            "heapmin.min",
            "crash.count",
            "refused.count",
            "first_frame_ms.max",
        ):
            self.assertNotIn(name, old)


class WindowTest(Case):
    def test_web_window_takes_free_and_only_the_lows_that_fell_inside(self):
        s = "S,boot=1,utc=1000,wake=button_a,awake_ms=90000\n"
        s += heap_line(
            1, 1000, "tx_begin", 90000, 20000
        )  # a low from before web mode: not charged to it
        s += heap_line(1, 2000, "web_open", 60000, 20000)
        s += heap_line(1, 3000, "conn_open", 50000, 20000)
        s += heap_line(1, 4000, "conn_open", 45000, 20000)
        s += heap_line(1, 5000, "web_close", 55000, 20000)
        s += heap_line(1, 6000, "sess_end", 10000, 20000)  # after the window
        f = self.values(text_fld=s)["heap_web.min"]
        self.assertEqual((f.value, f.line, f.n), (45000, 5, 4))

    def test_a_fall_inside_the_window_counts(self):
        s = "S,boot=1,utc=1000,wake=button_a,awake_ms=90000\n"
        s += heap_line(1, 2000, "web_open", 60000, 60000)
        s += heap_line(1, 3000, "conn_open", 50000, 31000)
        s += heap_line(1, 4000, "web_close", 55000, 31000)
        f = self.values(text_fld=s)["heap_web.min"]
        self.assertEqual((f.value, f.line), (31000, 3))

    def test_a_window_without_close_runs_to_the_end_and_a_missing_open_is_no_data(self):
        s = "S,boot=1,utc=1000,wake=button_a,awake_ms=90000\n"
        s += heap_line(1, 2000, "web_open", 60000, 60000)
        s += heap_line(1, 3000, "conn_open", 40000, 60000)
        self.assertEqual(self.values(text_fld=s)["heap_web.min"].value, 40000)
        s2 = "S,boot=1,utc=1000,wake=button_a,awake_ms=90000\n" + heap_line(
            1, 3000, "conn_open", 40000, 60000
        )
        self.assertNotIn("heap_web.min", self.values(text_fld=s2))

    def test_windows_do_not_cross_sessions(self):
        s = "S,boot=1,utc=1000,wake=button_a,awake_ms=90000\n" + heap_line(
            1, 2000, "web_open", 60000, 60000
        )
        s += "S,boot=2,utc=2000,wake=button_a,awake_ms=90000\n" + heap_line(
            2, 100, "conn_open", 1000, 1000
        )
        self.assertEqual(self.values(text_fld=s)["heap_web.min"].value, 60000)

    def test_crash_count_needs_an_fld_file_and_counts_crash_blocks(self):
        t = "T,boot=1,wake=power_on,utc=1000,awake_ms=500,vbat_start=4000,vbat_end=4000\n"
        self.assertNotIn("crash.count", self.values(text_t=t))
        crash = "CRASH|boot=2,rst=panic,ring=valid,total=3\nCRUMBS|1:a 2:b\n"
        s = crash + "S,boot=2,utc=1000,wake=reset,awake_ms=500\n"
        f = self.values(text_fld=s)["crash.count"]
        self.assertEqual((f.value, f.where()), (1, "FLD_0001.LOG:1"))


class AssertTest(Case):
    """The checks on the sim's day fixture, through the command line."""

    def assert_run(self, toml, *args):
        run = self.write("run.toml", toml)
        return self.cli(DAY_FILES, "--assert", run, *args)

    def test_checks_that_hold_pass_with_value_limit_and_line(self):
        p, out = self.assert_run(HOLDING)
        self.assertEqual(p.returncode, 0, p.stderr)
        text = slurp(os.path.join(out, "checks.md"))
        self.assertIn(
            "| `stk_app.min` | >= | 2048 | 4000 B | PASS | TELEM.TXT:2 |", text
        )
        self.assertIn(
            "| `heap_session.min` | >= | 41500 | 41500 B | PASS | FLD_0001.LOG:21 |",
            text,
        )
        self.assertIn("| `crash.count` | == | 0 | 0 | PASS | - |", text)
        self.assertIn("Verdict: **PASS** (6 of 6 checks PASS)", text)
        self.assertNotIn("FAIL", text.replace("is `FAIL no data`", ""))
        self.assertIn("fieldlog: checks PASS (6 of 6 PASS)", p.stdout)

    def test_one_impossible_limit_fails(self):
        p, out = self.assert_run(HOLDING + IMPOSSIBLE)
        self.assertEqual(p.returncode, 1)
        text = slurp(os.path.join(out, "checks.md"))
        self.assertIn(
            "| `stk_app.min` | >= | 4001 | 4000 B | **FAIL** | TELEM.TXT:2 |", text
        )
        self.assertIn("Verdict: **FAIL** (6 of 7 checks PASS)", text)

    def test_a_value_the_day_lacks_is_fail_no_data(self):
        p, out = self.assert_run(HOLDING + NO_DATA_CHECK)
        self.assertEqual(p.returncode, 1)
        text = slurp(os.path.join(out, "checks.md"))
        self.assertIn(
            "| `heap_web.min` | >= | 32768 | no data | **FAIL no data** | - |", text
        )
        self.assertIn("Verdict: **FAIL** (6 of 7 checks PASS)", text)

    def test_both_failures_together_give_the_verdict_fail(self):
        p, out = self.assert_run(HOLDING + IMPOSSIBLE + NO_DATA_CHECK)
        self.assertEqual(p.returncode, 1)
        text = slurp(os.path.join(out, "checks.md"))
        self.assertEqual(text.count("**FAIL**"), 2)  # the impossible row and the verdict
        self.assertIn("**FAIL no data**", text)
        self.assertIn("Verdict: **FAIL** (6 of 8 checks PASS)", text)

    def test_a_no_data_value_never_passes_whatever_the_op_and_limit(self):
        for op, limit in ((">=", 0), ("<", 10**9), ("==", 0), ("<=", 10**9), (">", -1)):
            toml = f'[[check]]\nvalue = "heap_web.min"\nop = "{op}"\nlimit = {limit}\n'
            p, _ = self.assert_run(toml)
            self.assertEqual(p.returncode, 1, op)

    def test_values_json_holds_every_found_value_with_file_and_line(self):
        _, out = self.assert_run(HOLDING)
        doc = json.loads(slurp(os.path.join(out, "values.json")))
        self.assertEqual(doc["files"], ["TELEM.TXT", "FLD_0001.LOG"])
        v = doc["values"]["stk_app.min"]
        self.assertEqual(
            v,
            {
                "value": 4000,
                "unit": "B",
                "kind": "stack",
                "file": "TELEM.TXT",
                "line": 2,
                "n": 3,
            },
        )
        self.assertEqual(doc["values"]["crash.count"]["file"], None)
        self.assertNotIn("heap_web.min", doc["values"])
        res = A.analyse(DAY_FILES)
        self.assertEqual(list(doc["values"]), list(A.find_values(res)))

    def test_values_alone_writes_values_json_and_no_checks(self):
        p, out = self.cli(DAY_FILES, "--values")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertTrue(os.path.exists(os.path.join(out, "values.json")))
        self.assertFalse(os.path.exists(os.path.join(out, "checks.md")))

    def test_without_the_options_nothing_but_the_report_is_written(self):
        p, out = self.cli(DAY_FILES)
        self.assertEqual(p.returncode, 0)
        self.assertEqual(os.listdir(out), ["report.md"])

    def test_the_report_is_the_same_with_and_without_assert_mode(self):
        old = [os.path.join(OLD, "TELEM.TXT")]  # older lines and fl=2
        for files in (DAY_FILES, old):  # the day is fl=3
            _, plain = self.cli(files)
            want = slurp(os.path.join(plain, "report.md"))
            _, out = self.cli(files, "--values")
            got = slurp(os.path.join(out, "report.md"))
            self.assertEqual(got, want)
        _, out = self.assert_run(HOLDING)
        got = slurp(os.path.join(out, "report.md"))
        _, plain = self.cli(DAY_FILES)
        want = slurp(os.path.join(plain, "report.md"))
        self.assertEqual(got, want)

    def test_extra_supplies_image_bytes(self):
        toml = '[[check]]\nvalue = "image_bytes"\nop = "<="\nlimit = 6000000\n'
        p, out = self.assert_run(toml)
        self.assertEqual(p.returncode, 1)  # not supplied: no data
        p, out = self.assert_run(toml, "--extra", "image_bytes=5727352@size/SIZE.json")
        self.assertEqual(p.returncode, 0, p.stderr)
        text = slurp(os.path.join(out, "checks.md"))
        self.assertIn(
            "| `image_bytes` | <= | 6000000 | 5727352 B | PASS | size/SIZE.json |", text
        )

    def test_extra_refuses_a_value_the_logs_give_and_a_non_number(self):
        for extra in ("stk_app.min=5", "image_bytes=big", "nothing=1", "image_bytes"):
            p, _ = self.assert_run(HOLDING, "--extra", extra)
            self.assertEqual(p.returncode, 2, extra)
            self.assertIn("refused", p.stderr)


class RefusalTest(Case):
    def refused(self, toml, *words):
        p, out = self.cli(DAY_FILES, "--assert", self.write("run.toml", toml))
        self.assertEqual(p.returncode, 2, p.stdout + p.stderr)
        self.assertIn("refused", p.stderr)
        for w in words:
            self.assertIn(w, p.stderr)
        self.assertFalse(
            os.path.exists(out), "nothing is written when the run file is refused"
        )

    def test_a_value_outside_the_registry(self):
        self.refused(
            '[[check]]\nvalue = "stk_nothing.min"\nop = ">="\nlimit = 1\n',
            "not in the registry",
        )

    def test_an_unknown_op(self):
        for op in ("!=", "=>", "=", "approx", ""):
            self.refused(
                f'[[check]]\nvalue = "stk_app.min"\nop = "{op}"\nlimit = 1\n', "op"
            )

    def test_an_unknown_or_missing_key(self):
        self.refused(
            '[[check]]\nvalue = "stk_app.min"\nop = ">="\nlimit = 1\nwhy = "x"\n',
            "unknown key 'why'",
        )
        self.refused('[[check]]\nvalue = "stk_app.min"\nop = ">="\n', "missing 'limit'")

    def test_a_limit_that_is_not_a_number(self):
        for lim in ('"2048"', "true", "[1]"):
            self.refused(
                f'[[check]]\nvalue = "stk_app.min"\nop = ">="\nlimit = {lim}\n',
                "not a number",
            )

    def test_a_run_file_with_no_checks_cannot_pass(self):
        self.refused('[run]\nname = "x"\n', "no [[check]]")

    def test_one_bad_check_among_good_ones_refuses_all(self):
        self.refused(
            HOLDING + '[[check]]\nvalue = "nope"\nop = ">="\nlimit = 1\n', "check 7"
        )

    def test_unreadable_and_malformed_run_files(self):
        p, _ = self.cli(DAY_FILES, "--assert", os.path.join(self.dir, "missing.toml"))
        self.assertEqual(p.returncode, 2)
        self.refused("[[check]\n")

    def test_every_op_decides_as_written(self):
        found = {"stk_app.min": A.Found(10, file="f", line=1)}
        for op, limit, want in (
            ("<", 10, A.FAIL),
            ("<", 11, A.PASS),
            ("<=", 10, A.PASS),
            ("<=", 9, A.FAIL),
            ("==", 10, A.PASS),
            ("==", 11, A.FAIL),
            (">=", 10, A.PASS),
            (">=", 11, A.FAIL),
            (">", 10, A.FAIL),
            (">", 9, A.PASS),
        ):
            rows = A.run_checks(
                [{"value": "stk_app.min", "op": op, "limit": limit}], found
            )
            self.assertEqual(rows[0][2], want, f"10 {op} {limit}")


if __name__ == "__main__":
    unittest.main()
