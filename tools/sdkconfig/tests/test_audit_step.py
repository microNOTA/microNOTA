# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of `tools/check.sh --audit` and `--audit-update`.

python3 -I -m unittest discover -s tools/sdkconfig/tests -p 'test_*.py'

A fake `cargo-audit` (a shell script that records its arguments) stands in for the real one and a directory with a
FETCH_HEAD of a chosen age for the advisory database, so no test touches the network or the developer's database. The
control cases (a vulnerability, a missing tool or database, a stale database) must each answer differently.
"""

import os
import stat
import subprocess
import tempfile
import time
import unittest

ROOT = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
)

CLEAN = "Loaded 3 security advisories\\nScanning Cargo.lock for vulnerabilities (9 crate dependencies)\\n"
WARNING = (
    "Crate:     chrono\\nVersion:   0.4.45\\nWarning:   unmaintained\\nTitle:     chrono is unmaintained\\n"
    "ID:        RUSTSEC-2026-0543\\n\\nwarning: 1 allowed warnings found\\n"
)
VULNERABILITY = (
    "Crate:     rsa\\nVersion:   0.9.0\\nTitle:     Marvin Attack\\nID:        RUSTSEC-2023-0071\\n"
    "Solution:  No fixed upgrade is available!\\n\\nerror: 1 vulnerability found!\\n"
)


class AuditStep(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.bin = os.path.join(self.tmp.name, "bin")
        self.db = os.path.join(self.tmp.name, "db")
        self.args = os.path.join(self.tmp.name, "args")
        os.mkdir(self.bin)

    def fake_tool(self, output, status):
        path = os.path.join(self.bin, "cargo-audit")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(
                f'#!/bin/sh\necho "$@" >> "{self.args}"\nprintf "{output}"\nexit {status}\n'
            )
        os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)

    def make_db(self, age_seconds):
        os.makedirs(os.path.join(self.db, ".git"))
        fetch_head = os.path.join(self.db, ".git", "FETCH_HEAD")
        open(fetch_head, "w", encoding="utf-8").close()
        then = time.time() - age_seconds
        os.utime(fetch_head, (then, then))

    def run_check(self, *options):
        env = dict(os.environ, PATH=self.bin + ":/usr/bin:/bin", NOTA_AUDIT_DB=self.db)
        done = subprocess.run(
            [os.path.join(ROOT, "tools", "check.sh"), *options],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        return done.returncode, done.stdout + done.stderr

    def recorded(self):
        if not os.path.exists(self.args):
            return ""
        with open(self.args, encoding="utf-8") as handle:
            return handle.read()

    def test_a_clean_lock_with_a_fresh_database_passes_without_network(self):
        self.fake_tool(CLEAN, 0)
        self.make_db(3600)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 0, out)
        self.assertTrue(
            out.rstrip().endswith("no vulnerabilities, 0 warnings (database 1 h old)"),
            out,
        )
        self.assertNotIn("WARN", out)
        for flag in ("--no-fetch", "--no-yanked", "--stale"):
            self.assertIn(flag, self.recorded())

    def test_a_warning_crate_is_listed_and_passes(self):
        self.fake_tool(CLEAN + WARNING, 0)
        self.make_db(60)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 0, out)
        self.assertIn("RUSTSEC-2026-0543", out)
        self.assertIn("no vulnerabilities, 1 warnings", out)

    def test_a_vulnerability_fails(self):
        self.fake_tool(CLEAN + VULNERABILITY, 1)
        self.make_db(60)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 1)
        self.assertIn("RUSTSEC-2023-0071", out)
        self.assertIn("1 vulnerabilities, 0 warnings", out)

    def test_a_stale_database_is_a_warn_with_its_age(self):
        self.fake_tool(CLEAN, 0)
        self.make_db(3 * 86400 + 100)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 0, out)
        self.assertIn("WARN  database 3 d old", out)

    def test_a_missing_database_is_a_warn_and_nothing_runs(self):
        self.fake_tool(CLEAN, 0)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 0, out)
        self.assertIn("WARN  no advisory database", out)
        self.assertEqual(self.recorded(), "")

    def test_a_missing_tool_is_a_warn(self):
        self.make_db(60)
        status, out = self.run_check("--audit")
        self.assertEqual(status, 0, out)
        self.assertIn("WARN  cargo-audit is not installed", out)

    def test_the_step_is_in_the_list_and_the_update_is_not(self):
        status, out = self.run_check("--list")
        self.assertEqual(status, 0, out)
        self.assertIn("quick  audit: tools/check.sh --audit\n", out)
        self.assertNotIn("audit-update", out)

    def test_the_update_fetches_a_missing_or_old_database(self):
        self.fake_tool("", 0)
        status, out = self.run_check("--audit-update")
        self.assertEqual(status, 0, out)
        self.assertIn("audit update-db", self.recorded())

    def test_the_update_leaves_a_fresh_database_alone_unless_forced(self):
        self.fake_tool("", 0)
        self.make_db(3600)
        status, out = self.run_check("--audit-update")
        self.assertEqual(status, 0, out)
        self.assertIn("not fetched", out)
        self.assertEqual(self.recorded(), "")
        status, out = self.run_check("--audit-update", "--force")
        self.assertEqual(status, 0, out)
        self.assertIn("update-db", self.recorded())


if __name__ == "__main__":
    unittest.main()
