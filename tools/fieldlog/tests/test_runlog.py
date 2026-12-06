# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of a spike's run log among the analyser's files: the `run.<key>` values of its `RESULT` lines.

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

spec = importlib.util.spec_from_file_location("fieldlog_analyse_runlog", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_runlog"] = A
spec.loader.exec_module(A)

LOG = """# spike=USB
# build=0123456789
USB| step=1 sof computer: usj_connected=true frames_per_s=1000
RESULT sof_computer_connected=1
RESULT read_kbps=812
RESULT ratio=0.5
RESULT flag=true
RESULT note=fast
RESULT read_kbps=820
"""

CHECKS = """
[[check]]
value = "run.read_kbps"
op = ">="
limit = 500

[[check]]
value = "run.sof_computer_connected"
op = "=="
limit = 1
"""


class RunLogTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = self._tmp.name

    def write(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)
        return path

    def found(self, paths, build_id=None):
        res = A.analyse(paths)
        res.build_id = build_id
        return A.find_values(res)

    def test_result_lines_become_run_values_with_their_line(self):
        found = self.found([self.write("USB_0001.LOG", LOG)])
        self.assertEqual(found["run.read_kbps"].value, 820)  # the later line wins
        self.assertEqual(found["run.read_kbps"].where(), "USB_0001.LOG:9")
        self.assertEqual(found["run.ratio"].value, 0.5)
        self.assertEqual(found["run.flag"].value, 1)
        self.assertNotIn("run.note", found)  # not a number

    def test_its_lines_are_not_field_log_lines(self):
        res = A.analyse([self.write("USB_0001.LOG", LOG)])
        self.assertEqual(res.data.bad, [])
        self.assertIn("## ", res.text)
        self.assertIn("`USB_0001.LOG`: build `0123456789`, 4 `RESULT` values", res.text)

    def test_the_last_log_by_name_and_only_of_the_named_build(self):
        old = self.write(
            "USB_0002.LOG",
            LOG.replace("0123456789", "aaaaaaaaaa").replace("=820", "=1"),
        )
        new = self.write("USB_0001.LOG", LOG)
        self.assertEqual(self.found([new, old])["run.read_kbps"].value, 1)
        self.assertEqual(
            self.found([new, old], "0123456789")["run.read_kbps"].value, 820
        )
        self.assertNotIn("run.read_kbps", self.found([new, old], "bbbbbbbbbb"))

    def test_field_log_names_are_not_run_logs(self):
        for name in ("FLD_0001.LOG", "TELEM.TXT", "USB_01.LOG", "LONG_0001.LOG"):
            self.assertIsNone(A.RUNLOG_NAME_RE.match(name), name)
        self.assertIsNotNone(A.RUNLOG_NAME_RE.match("RUN_0007.LOG"))

    def test_run_values_pass_the_check_loader_and_others_do_not(self):
        path = self.write("run.toml", CHECKS)
        self.assertEqual(len(A.load_checks(path)), 2)
        bad = self.write(
            "bad.toml", '[[check]]\nvalue = "run.Bad-Key"\nop = "=="\nlimit = 1\n'
        )
        with self.assertRaises(A.CheckError):
            A.load_checks(bad)

    def test_assert_writes_checks_and_values_from_a_run_log_alone(self):
        log = self.write("USB_0001.LOG", LOG)
        run = self.write("run.toml", CHECKS)
        out = os.path.join(self.dir, "out", "report.md")
        p = subprocess.run(
            [
                sys.executable,
                "-I",
                TOOL,
                log,
                "-o",
                out,
                "--assert",
                run,
                "--build-id",
                "0123456789",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(p.returncode, 0, p.stderr)
        with open(os.path.join(self.dir, "out", "checks.md"), encoding="utf-8") as fh:
            text = fh.read()
        self.assertIn(
            "| `run.read_kbps` | >= | 500 | 820 | PASS | USB_0001.LOG:9 |", text
        )
        with open(os.path.join(self.dir, "out", "values.json"), encoding="utf-8") as fh:
            values = json.load(fh)["values"]
        self.assertEqual(values["run.sof_computer_connected"]["kind"], "none")


if __name__ == "__main__":
    unittest.main()
