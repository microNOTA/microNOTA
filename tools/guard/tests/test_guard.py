# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/guard/guard.py: every pattern with a case it finds and a look-alike it lets pass, names, binary files,
the modes, the allow-list, look-alikes and the licence-header check.

python3 -I -m unittest discover -s tools/guard/tests -p 'test_*.py'

The repositories are made in a temporary directory with the real patterns.toml. The words the guard looks for are written
here in two parts (`j("FR", "-REC-005")`), so this file passes the guard itself.
"""

import contextlib
import importlib.util
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
GUARD_DIR = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(GUARD_DIR))
TOOL = os.path.join(GUARD_DIR, "guard.py")

spec = importlib.util.spec_from_file_location("guard", TOOL)
G = importlib.util.module_from_spec(spec)
sys.modules["guard"] = G
spec.loader.exec_module(G)


def j(*parts):
    return "".join(parts)


# (text, the rule it must hit)
FOUND = [
    (j("FR", "-REC-005"), "requirement"),
    (j("NFR", "-AGT-1501"), "requirement"),
    (j("AC", "-1503"), "scenario"),
    (j("D", "-048"), "decision"),
    (j("B", "-47"), "open-item"),
    (j("F0", "15"), "feature"),
    (j("F0", "15-T0", "02"), "feature"),
    (j("T0", "02"), "task"),
    (j("in M", "2"), "milestone"),
    (j("from m", "3 on"), "milestone"),
    (j("milestone M", "4"), "milestone"),
    (j("M", "5's tasks"), "milestone"),
    (j("S", "3c"), "spike"),
    (j("S", "2B_0001.LOG"), "spike"),
    (j("spi", "ke_s4b"), "spike"),
    (j("Spi", "ke S", "3"), "spike"),
    (j("P", "-SIZE-A"), "parameter"),
    (j("K", "-FADE"), "parameter"),
    (j("fn fr", "_rec_005_holds()"), "requirement"),
    (j("fn a", "c_811_the_chord()"), "scenario"),
    (j("fn the_a", "c609()"), "scenario"),
    (j('"f1', '0_upd_ready"'), "feature"),
    (j("fn F00", "3_wake()"), "feature"),
    (j('"before_t', '062/"'), "task"),
    (j("fn t04", "7_run()"), "task"),
    (j('"m', '3_agenda"'), "milestone"),
    (j("see fea", "tures/003-ui"), "process-word"),
    (j("in sp", "ec/02"), "process-word"),
    (j("pla", "n.md"), "process-word"),
    (j("pla", "n §4"), "process-word"),
    (j("decis", "ions.md"), "process-word"),
    (j("tas", "ks.md"), "process-word"),
    (j("inp", "uts.md"), "process-word"),
    (j("the Hand", "off"), "process-word"),
    (j("a run", "book"), "process-word"),
    (j("the back", "log"), "process-word"),
    (j("ROAD", "MAP"), "process-word"),
    (j(".open", "code/agents"), "process-word"),
    (j("the user's ", "call"), "process-word"),
    (j("the user ", "decided"), "process-word"),
    (j("Pocket", "PLA", "TO"), "old-name"),
]

# Look-alikes the patterns themselves let pass
PASSING = [
    "let v = 0xD048;",
    "GPIO 45",
    "ESP32-S3",
    "ESP-IDF",
    "P_REC_START",
    "K_FADE_MS",
    "D-1 date",
    "an M3 screw",
    "in memory",
    "fn f32_to_db()",
    "0xf012",
    "T1000",
    "the features of the build",
    "a roadmap",
    "specs/ and plans",
    "planned",
    "S100",
]


def hits_in(text):
    config = G.Config.load(os.path.join(REPO, G.PATTERNS), os.devnull)
    return G.line_hits(config, config.content, "x.rs", text)


class Patterns(unittest.TestCase):
    def test_each_pattern_finds_its_case(self):
        for text, rule in FOUND:
            with self.subTest(text=text):
                found = hits_in(text)
                self.assertTrue(found, "no hit")
                self.assertEqual(found[0][1], rule)

    def test_look_alikes_pass(self):
        for text in PASSING:
            with self.subTest(text=text):
                self.assertEqual(hits_in(text), [])

    def test_one_id_is_one_hit(self):
        self.assertEqual(
            hits_in(j("F0", "08-T0", "18")), [(1, "feature", j("F0", "08-T0", "18"))]
        )

    def test_hits_carry_their_line(self):
        text = "a\nb\n" + j("see ", "D-0", "48") + "\n"
        self.assertEqual(hits_in(text), [(3, "decision", j("D-0", "48"))])

    def test_names_get_the_name_patterns(self):
        config = G.Config.load(os.path.join(REPO, G.PATTERNS), os.devnull)
        for name in (
            j("t0", "56"),
            j("before_t", "062"),
            j("m", "3_x.png"),
            j("f", "10_upd.png"),
        ):
            with self.subTest(name=name):
                self.assertTrue(G.line_hits(config, config.names, name, name))
        for name in ("t1000", "font_t", "main.rs", "f32.rs"):
            with self.subTest(name=name):
                self.assertEqual(G.line_hits(config, config.names, name, name), [])


class PathLists(unittest.TestCase):
    def test_last_match_wins_and_default_is_out(self):
        paths = G.PathList(
            [
                "# a comment",
                "crates/",
                "!crates/core/tests/*.rs",
                "crates/core/tests/keep.rs",
                "*.md",
            ]
        )
        self.assertIn("crates/ui/src/lib.rs", paths)
        self.assertNotIn("crates/core/tests/doc.rs", paths)
        self.assertIn("crates/core/tests/keep.rs", paths)
        self.assertIn("README.md", paths)
        self.assertNotIn("docs/x.md", paths)
        self.assertNotIn("tools/check.sh", paths)

    def test_double_star(self):
        paths = G.PathList(["tools/**/README.md"])
        self.assertIn("tools/README.md", paths)
        self.assertIn("tools/size/README.md", paths)
        self.assertNotIn("tools/size/report.py", paths)


class Base(unittest.TestCase):
    """A temporary repository with the real patterns, scanned by main(); the licence check is off unless a test turns it on."""

    spdx = False

    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="guard-")
        self.addCleanup(shutil.rmtree, self.root)
        subprocess.run(["git", "init", "-q", self.root], check=True)
        with open(os.path.join(REPO, G.PATTERNS), encoding="utf-8") as f:
            text = f.read()
        self.assertIn("enabled = true", text)
        self.write(
            G.PATTERNS,
            text if self.spdx else text.replace("enabled = true", "enabled = false"),
        )

    def write(self, path, text, mode="w"):
        full = os.path.join(self.root, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, mode) as f:
            f.write(text)
        subprocess.run(["git", "-C", self.root, "add", path], check=True)

    def run_guard(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stderr(io.StringIO()):
            status = G.main(["--root", self.root, *args], out=out)
        return status, out.getvalue()


class Repo(Base):
    def test_a_reference_in_an_enforced_path_fails_with_file_and_line(self):
        self.write(
            "crates/a/src/lib.rs",
            "//! A module.\n" + j("/// See FR", "-REC-005 (D", "-048).") + "\n",
        )
        self.write(G.ENFORCE, "crates/a/\n")
        status, out = self.run_guard()
        self.assertEqual(status, 1)
        self.assertIn(j("crates/a/src/lib.rs:2: requirement: FR", "-REC-005"), out)
        self.assertIn(j("crates/a/src/lib.rs:2: decision: D", "-048"), out)
        self.assertIn("guard FAIL: 2 hits in enforced paths", out)

    def test_a_report_only_path_prints_a_count_and_passes(self):
        self.write(
            "crates/a/src/lib.rs", j("/// See FR", "-REC-005 (D", "-048).") + "\n"
        )
        self.write("README.md", j("The hand", "off.") + "\n")
        status, out = self.run_guard()
        self.assertEqual(status, 0)
        self.assertIn("report  crates/", out)
        self.assertIn("2 hits in 1 files", out)
        self.assertIn("report  (root files)", out)
        self.assertNotIn("lib.rs:1", out)
        self.assertIn(
            "guard ok: 0 hits in enforced paths, 3 hits in 2 report-only files", out
        )

    def test_all_enforce_fails_every_path(self):
        self.write("crates/a/src/lib.rs", j("// T0", "02") + "\n")
        self.assertEqual(self.run_guard()[0], 0)
        status, out = self.run_guard("--all-enforce")
        self.assertEqual(status, 1)
        self.assertIn("crates/a/src/lib.rs:1: task", out)

    def test_enforce_takes_a_path_back_out(self):
        self.write("crates/a/src/lib.rs", j("// T0", "02") + "\n")
        self.write("crates/a/src/old.rs", j("// T0", "03") + "\n")
        self.write(G.ENFORCE, "crates/\n!crates/a/src/old.rs\n")
        status, out = self.run_guard()
        self.assertEqual(status, 1)
        self.assertIn("lib.rs:1", out)
        self.assertNotIn("old.rs:1", out)

    def test_list_prints_every_hit_under_a_path_and_passes(self):
        self.write("crates/a/src/lib.rs", j("// T0", "02") + "\n")
        self.write("crates/b/src/lib.rs", j("// T0", "03") + "\n")
        self.write(G.ENFORCE, "crates/\n")
        status, out = self.run_guard("--list", "crates/a")
        self.assertEqual(status, 0)
        self.assertIn("crates/a/src/lib.rs:1: task", out)
        self.assertNotIn("crates/b", out)
        self.assertIn("guard: 1 hits under crates/a", out)

    def test_names_are_checked_once_per_folder(self):
        self.write(j("crates/a/tests/before_t", "062/one.json"), "{}\n")
        self.write(j("crates/a/tests/before_t", "062/two.json"), "{}\n")
        status, out = self.run_guard("--list", "crates")
        self.assertEqual(out.count("(name)"), 1)
        self.assertIn(j("crates/a/tests/before_t", "062/ (name): task"), out)

    def test_a_binary_file_has_only_its_name_checked(self):
        self.write(
            "assets/logo.bin", (j("FR", "-REC-005").encode() + b"\0\1\2"), mode="wb"
        )
        status, out = self.run_guard("--all-enforce")
        self.assertEqual(status, 0, out)

    def test_untracked_files_are_not_scanned(self):
        with open(os.path.join(self.root, "notes.txt"), "w") as f:
            f.write(j("T0", "02") + "\n")
        self.assertEqual(self.run_guard("--all-enforce")[0], 0)

    def test_the_allow_list_limits_the_scan_to_public_paths(self):
        self.write("crates/a/src/lib.rs", j("// T0", "02") + "\n")
        self.write("private/notes.md", j("T0", "03") + "\n")
        self.write(G.ALLOW, "crates/\n")
        status, out = self.run_guard("--all-enforce")
        self.assertEqual(status, 1)
        self.assertIn("crates/a/src/lib.rs:1", out)
        self.assertNotIn("private/", out)

    def test_if_public_makes_all_enforce_apply_only_without_an_allow_list(self):
        self.write("crates/a/src/lib.rs", j("// T0", "02") + "\n")
        self.assertEqual(self.run_guard("--all-enforce", "--if-public")[0], 1)
        self.write(G.ALLOW, "crates/\n")
        self.assertEqual(self.run_guard("--all-enforce")[0], 1)
        status, out = self.run_guard("--all-enforce", "--if-public")
        self.assertEqual(status, 0, out)
        self.assertIn("1 hits in 1 report-only files", out)
        self.write(G.ENFORCE, "crates/a/\n")
        self.assertEqual(self.run_guard("--all-enforce", "--if-public")[0], 1)

    def test_a_look_alike_line_lets_only_its_match_pass(self):
        line = j("let r = T1", "00; // T0", "02") + "\n"
        self.write("crates/a/src/reg.rs", line)
        self.write("crates/b/src/reg.rs", line)
        self.write(
            G.LOOKALIKES,
            "# the timer register, not a task\n"
            + j("crates/a/**:\\bT1", "00\\b")
            + "\n",
        )
        status, out = self.run_guard("--all-enforce")
        self.assertEqual(status, 1)
        self.assertNotIn(j("crates/a/src/reg.rs:1: task: T1", "00"), out)
        self.assertIn(j("crates/a/src/reg.rs:1: task: T0", "02"), out)
        self.assertIn(j("crates/b/src/reg.rs:1: task: T1", "00"), out)

    def test_the_guard_data_files_are_not_scanned(self):
        self.write(G.LOOKALIKES, j("crates/**:\\bT1", "00\\b") + "\n")
        self.assertEqual(self.run_guard("--all-enforce")[0], 0)

    def test_a_bad_pattern_is_a_configuration_error(self):
        self.write(G.LOOKALIKES, "crates/**:(\n")
        self.assertEqual(self.run_guard()[0], 2)
        self.write(G.LOOKALIKES, "no colon here\n")
        self.assertEqual(self.run_guard()[0], 2)

    def test_crlf_lines_are_counted_like_lf(self):
        self.write("crates/a/src/lib.rs", "a\r\nb\r\n" + j("// T0", "02") + "\r\n")
        self.assertIn("lib.rs:3: task", self.run_guard("--all-enforce")[1])


class Spdx(Base):
    spdx = True

    def header(self, before="// ", after=""):
        config = G.Config.load(os.path.join(REPO, G.PATTERNS), os.devnull)
        return "".join(before + line + after + "\n" for line in config.spdx_lines)

    def test_the_real_patterns_have_the_check_on(self):
        config = G.Config.load(os.path.join(REPO, G.PATTERNS), os.devnull)
        self.assertTrue(config.spdx_enabled)
        self.assertEqual(len(config.spdx_lines), 2)

    def test_a_missing_header_fails_in_every_path_without_the_flag(self):
        self.write("crates/a/src/lib.rs", "//! A module.\n")
        status, out = self.run_guard()
        self.assertEqual(status, 1)
        self.assertIn("crates/a/src/lib.rs:1: spdx: no licence header", out)

    def test_a_missing_header_fails_with_the_flag_too(self):
        self.write("crates/a/src/lib.rs", "//! A module.\n")
        status, out = self.run_guard("--all-enforce", "--spdx")
        self.assertEqual(status, 1)
        self.assertIn("crates/a/src/lib.rs:1: spdx: no licence header", out)

    def test_a_header_that_differs_or_comes_late_fails(self):
        wrong = self.header().replace("GPL-3.0-or-later", "GPL-3.0-only")
        self.write("crates/a/src/one.rs", wrong + "//! A module.\n")
        self.write("crates/a/src/two.rs", "//! A module.\n" + self.header())
        status, out = self.run_guard()
        self.assertEqual(status, 1)
        self.assertEqual(out.count(": spdx:"), 2, out)

    def test_headers_in_each_comment_form_pass(self):
        self.write("crates/a/src/lib.rs", self.header() + "//! A module.\n")
        self.write(
            "tools/x/run.py",
            "#!/usr/bin/env python3\n" + self.header("# ") + '"""A tool."""\n',
        )
        self.write("tools/x/run.sh", "#!/usr/bin/env bash\n" + self.header("# "))
        self.write("crates/web/assets/page.css", self.header("/* ", " */"))
        self.write("crates/web/assets/page.html", self.header("<!-- ", " -->"))
        self.write("crates/web/assets/page.mjs", self.header())
        self.write(".github/workflows/ci.yml", self.header("# "))
        status, out = self.run_guard("--all-enforce", "--spdx")
        self.assertEqual(status, 0, out)

    def test_the_check_is_off_when_the_patterns_say_so_and_the_flag_forces_it(self):
        with open(os.path.join(self.root, G.PATTERNS), encoding="utf-8") as f:
            text = f.read()
        self.write(G.PATTERNS, text.replace("enabled = true", "enabled = false"))
        self.write("crates/a/src/lib.rs", "//! A module.\n")
        self.assertEqual(self.run_guard("--all-enforce")[0], 0)
        self.assertEqual(self.run_guard("--all-enforce", "--spdx")[0], 1)

    def test_lock_files_other_files_and_reuse_annotations_are_exempt(self):
        self.write("Cargo.lock", "# generated\n")
        self.write("docs/x.json", "{}\n")
        self.write("crates/a/src/gen.rs", "// generated\n")
        self.write(
            "REUSE.toml",
            'version = 1\n[[annotations]]\npath = ["crates/a/src/gen.rs"]\n',
        )
        status, out = self.run_guard("--all-enforce", "--spdx")
        self.assertEqual(status, 1)
        self.assertEqual(out.count(": spdx:"), 1, out)
        self.assertIn("REUSE.toml:1: spdx", out)

    def test_an_aggregate_annotation_exempts_nothing(self):
        self.write("crates/a/src/table.rs", "//! A table.\n")
        self.write("crates/a/src/gen.rs", "// generated\n")
        self.write(
            "REUSE.toml",
            self.header("# ")
            + 'version = 1\n[[annotations]]\npath = ["crates/a/src/table.rs"]\nprecedence = "aggregate"\n'
            + '[[annotations]]\npath = ["crates/a/src/gen.rs"]\nprecedence = "closest"\n',
        )
        status, out = self.run_guard()
        self.assertEqual(status, 1)
        self.assertEqual(out.count(": spdx:"), 1, out)
        self.assertIn("crates/a/src/table.rs:1: spdx", out)


class OwnFiles(unittest.TestCase):
    def test_the_guard_folder_has_no_hit(self):
        out = io.StringIO()
        status = G.main(["--root", REPO, "--list", "tools/guard"], out=out)
        self.assertEqual(status, 0)
        self.assertTrue(
            out.getvalue().endswith("guard: 0 hits under tools/guard\n"), out.getvalue()
        )


if __name__ == "__main__":
    unittest.main()
