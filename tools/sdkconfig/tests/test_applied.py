# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/sdkconfig/applied.py.

python3 -I -m unittest discover -s tools/sdkconfig/tests -p 'test_*.py'

The defaults and the generated sdkconfig are written by the tests (a few lines each) and, for the --profile path, a fake
target directory shaped like esp-idf-sys's; nothing here needs a build.
"""

import contextlib
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "applied.py")

spec = importlib.util.spec_from_file_location("sdkconfig_applied", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["sdkconfig_applied"] = A
spec.loader.exec_module(A)

DEFAULTS = """# a comment
CONFIG_SPIRAM=y
CONFIG_ESP_MAIN_TASK_STACK_SIZE=8192
CONFIG_ESP_CONSOLE_UART_BAUDRATE=0x1c200
CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions.csv"
CONFIG_BT_ENABLED=n
# CONFIG_ESP_TLS_INSECURE is not set
"""

GENERATED = """#
# Automatically generated file. DO NOT EDIT.
#
CONFIG_SPIRAM=y
CONFIG_ESP_MAIN_TASK_STACK_SIZE=8192
CONFIG_ESP_CONSOLE_UART_BAUDRATE=115200
CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="partitions.csv"
# CONFIG_BT_ENABLED is not set
# CONFIG_ESP_TLS_INSECURE is not set
CONFIG_OTHER=y
"""


class Workdir(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def write(self, name, text):
        path = os.path.join(self.tmp.name, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(text)
        return path

    def run_main(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            status = A.main(list(argv))
        return status, out.getvalue(), err.getvalue()

    def run_pair(self, defaults, generated, *more):
        d = self.write("sdkconfig.defaults", defaults)
        g = self.write("sdkconfig", generated)
        return self.run_main("--sdkconfig", g, "--defaults", d, *more)


class Pair(Workdir):
    def test_matching_pair_passes(self):
        status, out, _ = self.run_pair(DEFAULTS, GENERATED)
        self.assertEqual(status, 0, out)
        self.assertIn("6 options of sdkconfig.defaults, 0 findings", out)

    def test_a_different_value_fails_and_names_the_line(self):
        wrong = GENERATED.replace("=8192", "=4096")
        status, out, _ = self.run_pair(DEFAULTS, wrong)
        self.assertEqual(status, 1)
        self.assertIn(
            ":3: CONFIG_ESP_MAIN_TASK_STACK_SIZE=8192: the sdkconfig has CONFIG_ESP_MAIN_TASK_STACK_SIZE=4096",
            out,
        )
        self.assertIn("1 findings", out)

    def test_a_missing_option_fails(self):
        gone = GENERATED.replace("CONFIG_SPIRAM=y\n", "")
        status, out, _ = self.run_pair(DEFAULTS, gone)
        self.assertEqual(status, 1)
        self.assertIn(":2: CONFIG_SPIRAM=y: missing in the sdkconfig", out)

    def test_an_option_that_is_not_set_fails_when_wanted_on(self):
        off = GENERATED.replace("CONFIG_SPIRAM=y", "# CONFIG_SPIRAM is not set")
        status, out, _ = self.run_pair(DEFAULTS, off)
        self.assertEqual(status, 1)
        self.assertIn("CONFIG_SPIRAM=y: not set in the sdkconfig", out)

    def test_not_set_direction_is_checked(self):
        # `# ... is not set` and `=n` in the defaults must stay unset in the generated file
        on = GENERATED.replace(
            "# CONFIG_ESP_TLS_INSECURE is not set", "CONFIG_ESP_TLS_INSECURE=y"
        )
        status, out, _ = self.run_pair(DEFAULTS, on)
        self.assertEqual(status, 1)
        self.assertIn(
            "# CONFIG_ESP_TLS_INSECURE is not set: the sdkconfig has CONFIG_ESP_TLS_INSECURE=y",
            out,
        )
        on = GENERATED.replace("# CONFIG_BT_ENABLED is not set", "CONFIG_BT_ENABLED=y")
        status, out, _ = self.run_pair(DEFAULTS, on)
        self.assertEqual(status, 1)
        self.assertIn(
            "# CONFIG_BT_ENABLED is not set: the sdkconfig has CONFIG_BT_ENABLED=y", out
        )

    def test_an_unset_option_may_be_absent(self):
        # Kconfig drops an option whose dependency is off
        absent = GENERATED.replace("# CONFIG_BT_ENABLED is not set\n", "")
        status, out, _ = self.run_pair(DEFAULTS, absent)
        self.assertEqual(status, 0, out)

    def test_numbers_compare_as_numbers_and_strings_as_text(self):
        status, out, _ = self.run_pair(
            'CONFIG_X=0x10\nCONFIG_S="a"\n', 'CONFIG_X=16\nCONFIG_S="a"\n'
        )
        self.assertEqual(status, 0, out)
        status, out, _ = self.run_pair('CONFIG_S="a"\n', 'CONFIG_S="b"\n')
        self.assertEqual(status, 1)

    def test_every_finding_is_named(self):
        bad = GENERATED.replace("=8192", "=1").replace("CONFIG_SPIRAM=y\n", "")
        status, out, _ = self.run_pair(DEFAULTS, bad)
        self.assertEqual(status, 1)
        self.assertEqual(
            len([l for l in out.splitlines() if "CONFIG_" in l and l.count(":") >= 2]),
            2,
            out,
        )
        self.assertIn("2 findings", out)

    def test_an_overlay_wins_and_is_checked(self):
        base = self.write("sdkconfig.defaults", "CONFIG_SPIRAM=y\nCONFIG_X=1\n")
        overlay = self.write("overlay", "CONFIG_X=2\nCONFIG_Y=y\n")
        g = self.write("sdkconfig", "CONFIG_SPIRAM=y\nCONFIG_X=2\nCONFIG_Y=y\n")
        status, out, _ = self.run_main("--sdkconfig", g, "--defaults", base, overlay)
        self.assertEqual(status, 0, out)
        self.assertIn("3 options of sdkconfig.defaults, overlay", out)
        # the overlay's line is the one that is missing from a sdkconfig that ignored the overlay
        g = self.write("sdkconfig", "CONFIG_SPIRAM=y\nCONFIG_X=1\n")
        status, out, _ = self.run_main("--sdkconfig", g, "--defaults", base, overlay)
        self.assertEqual(status, 1)
        self.assertIn("overlay:1: CONFIG_X=2: the sdkconfig has CONFIG_X=1", out)
        self.assertIn("overlay:2: CONFIG_Y=y: missing", out)
        self.assertNotIn("sdkconfig.defaults:2", out)

    def test_unreadable_input_is_status_2(self):
        status, _, err = self.run_main(
            "--sdkconfig", "/nonexistent/x", "--defaults", "/nonexistent/y"
        )
        self.assertEqual(status, 2)
        self.assertIn("cannot read", err)

    def test_one_of_the_two_options_alone_is_status_2(self):
        status, _, err = self.run_main("--sdkconfig", "x")
        self.assertEqual(status, 2)


class Profile(Workdir):
    """--profile finds the newest build and the defaults files its build script loaded."""

    def build(self, profile, hash_, loaded, generated, mtime, as_log=False):
        """`loaded` as 6.0 and 5.5 both list it (project_description.json), or as 5.5's log lines (`as_log`)."""
        base = f"target/{A.TARGET}/{profile}/build/esp-idf-sys-{hash_}"
        sdk = self.write(f"{base}/out/sdkconfig", generated)
        log = "".join(f"Loading defaults file {p}...\n" for p in loaded) if as_log else ""
        self.write(f"{base}/output", "cargo:rerun-if-changed=x\n" + log)
        if not as_log:
            listed = json.dumps({"config_defaults": ";".join(loaded)})
            self.write(f"{base}/out/build/project_description.json", listed)
        os.utime(sdk, (mtime, mtime))
        return sdk

    def test_the_newest_build_and_its_loaded_files_are_used(self):
        defaults = self.write("sdkconfig.defaults", "CONFIG_X=1\n")
        overlay = self.write("fake.cfg", "CONFIG_Y=y\n")
        gen = self.write(
            "gen-sdkconfig.defaults", "CONFIG_COMPILER_OPTIMIZATION_DEFAULT=n\n"
        )
        self.build("release", "old", [defaults], "CONFIG_X=0\n", 100)
        self.build(
            "release", "new", [gen, defaults, overlay], "CONFIG_X=1\nCONFIG_Y=y\n", 200
        )
        status, out, _ = self.run_main(
            "--profile",
            "release",
            "--target-dir",
            os.path.join(self.tmp.name, "target"),
        )
        self.assertEqual(status, 0, out)
        self.assertIn("2 options of sdkconfig.defaults, fake.cfg", out)
        self.assertIn("sdkconfig-applied release:", out)

    def test_the_log_lines_of_5_5_are_the_fallback(self):
        defaults = self.write("sdkconfig.defaults", "CONFIG_X=1\n")
        self.build("release", "h", [defaults], "CONFIG_X=2\n", 100, as_log=True)
        status, out, _ = self.run_main(
            "--profile",
            "release",
            "--target-dir",
            os.path.join(self.tmp.name, "target"),
        )
        self.assertEqual(status, 1)
        self.assertIn("sdkconfig.defaults:1: CONFIG_X=1", out)

    def test_a_dropped_overlay_line_is_found(self):
        defaults = self.write("sdkconfig.defaults", "CONFIG_X=1\n")
        overlay = self.write("fake.cfg", "CONFIG_Y=y\n")
        self.build("release-np", "h", [defaults, overlay], "CONFIG_X=1\n", 100)
        status, out, _ = self.run_main(
            "--profile",
            "release-np",
            "--target-dir",
            os.path.join(self.tmp.name, "target"),
        )
        self.assertEqual(status, 1)
        self.assertIn("fake.cfg:1: CONFIG_Y=y: missing", out)

    def test_no_build_is_status_2(self):
        status, _, err = self.run_main(
            "--profile",
            "release",
            "--target-dir",
            os.path.join(self.tmp.name, "target"),
        )
        self.assertEqual(status, 2)
        self.assertIn("build the firmware first", err)

    def test_a_log_without_the_defaults_is_status_2(self):
        self.build("release", "h", [], "CONFIG_X=1\n", 100)
        status, _, err = self.run_main(
            "--profile",
            "release",
            "--target-dir",
            os.path.join(self.tmp.name, "target"),
        )
        self.assertEqual(status, 2)
        self.assertIn("do not include sdkconfig.defaults", err)


if __name__ == "__main__":
    unittest.main()
