# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The whole flow in one test, on stand-ins: stub build, flash, board (a pty), card (stub udisksctl and findmnt) and fakes.

Build, fakes, flash, console, steps, the card, the analyser (the real one, on the sim's day fixture), the sweep and the verdict
line. The real port and the real card reader are never opened.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import datetime
import os
import shutil
import socket
import stat
import time
import unittest
from unittest import mock

import support
import test_card
import test_fakes

D = support.load("devrun")
DAY = os.path.join(support.REPO, "tools", "fieldlog", "tests", "day")
TOKEN = "tok-board-9f8e7d"

RUNFILE = """
[run]
name = "e2e"
user_minutes = 5
logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]

[build]
features = ["fieldlog"]

[fakes]
lan = {{ boardset = "tb", args = ["--port", "{port}", "--api-key", "KEYVALUE123"] }}

[[step]]
kind = "flash"

[[step]]
kind = "user"
say = "Wait for Home."

[[step]]
kind = "wait"
seconds = 25

[[step]]
kind = "card"

[[check]]
value = "stk_app.min"
op = ">="
limit = 2048

[[check]]
value = "crash.count"
op = "=="
limit = 0
"""


def read(path):
    with open(path) as fh:
        return fh.read()


class Flow(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = support.make_repo(os.path.join(self.root, "repo"))
        support.write(
            os.path.join(self.repo, "tools/fakeservice/boardsets/tb.py"),
            test_fakes.STUB_BOARDSET,
        )
        support.write(
            os.path.join(self.repo, "tools/fakeservice/fakeservice.py"),
            test_fakes.STUB_FAKE,
        )
        os.makedirs(os.path.join(self.repo, "tools/fieldlog"))
        shutil.copyfile(
            os.path.join(support.REPO, "tools/fieldlog/analyse.py"),
            os.path.join(self.repo, "tools/fieldlog/analyse.py"),
        )
        support.sh(self.repo, "git", "add", ".")
        support.sh(self.repo, "git", "commit", "-q", "-m", "stand-ins")
        self.out_root = os.path.join(self.root, "runs")
        self.board = support.write(
            os.path.join(self.root, "board.local.toml"),
            f'host = "192.168.1.50"\ntoken = "{TOKEN}"\n',
        )
        self.port = test_fakes.free_port()
        # the card: a mount point with the day fixture's files, behind the stub tools
        self.mount = os.path.join(self.root, "media", "asdfg")
        os.makedirs(os.path.join(self.mount, "NOTA", "LOG"))
        shutil.copyfile(
            os.path.join(DAY, "TELEM.TXT"),
            os.path.join(self.mount, "NOTA", "TELEM.TXT"),
        )
        shutil.copyfile(
            os.path.join(DAY, "FLD_0001.LOG"),
            os.path.join(self.mount, "NOTA", "LOG", "FLD_0001.LOG"),
        )
        self.stub = os.path.join(self.root, "stub")
        for name, text in (
            ("udisksctl", test_card.UDISKSCTL),
            ("findmnt", test_card.FINDMNT),
        ):
            path = support.write(os.path.join(self.stub, "bin", name), text)
            os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)
        for name, text in (
            ("mountpoint", self.mount),
            ("mountpoint_raw", self.mount),
            ("options", "ro,nosuid"),
            ("options_rw", "rw,nosuid"),  # what a read-write mount shows: the card is emptied at the last card step
            ("label", "asdfg"),
        ):
            support.write(os.path.join(self.stub, name), text)
        patcher = mock.patch.dict(
            os.environ,
            {
                "PATH": os.path.join(self.stub, "bin")
                + os.pathsep
                + os.environ["PATH"],
                "STUB_DIR": self.stub,
            },
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        # the board's console: a pty behind a symlink, patched in as the port
        self.link = os.path.join(self.root, "ttyACM0")
        self.master, self.slave = os.openpty()
        os.symlink(os.ttyname(self.slave), self.link)
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.hooks = {
            name: D.load_module(name)
            for name in ("console", "fakes", "card", "secrets")
        }
        patch_port = mock.patch.object(self.hooks["console"], "PORT", self.link)
        patch_port.start()
        self.addCleanup(patch_port.stop)
        self.stubs = support.Stubs(self.repo)
        self.console_lines = [b"boot ok\r\n"]

    def wait_console(self, needle):
        path = max(
            (
                os.path.join(self.out_root, d, "console.txt")
                for d in os.listdir(self.out_root)
            ),
            default=None,
        )
        end = time.monotonic() + 3
        while time.monotonic() < end:
            if path and os.path.exists(path) and needle in read(path):
                return
            time.sleep(0.02)
        self.fail(f"{needle!r} never reached console.txt")

    def sleep(self, seconds):
        # the first wait of the run: the board "speaks" while the console listens
        if self.console_lines:
            end = time.monotonic() + 3
            while time.monotonic() < end and not self._console_open():
                time.sleep(0.02)
            for line in self.console_lines:
                os.write(self.master, line)
            self.wait_console(self.console_lines[-1].decode().strip().split()[-1])
            self.console_lines = []

    def _console_open(self):
        for d in os.listdir(self.out_root):
            path = os.path.join(self.out_root, d, "console.txt")
            if os.path.exists(path) and "-- console open" in read(path):
                return True
        return False

    def env(self, **kw):
        stubs = self.stubs
        # the day fixture's first session began at 1759741324 or later: the run's flash comes before it
        kw.setdefault(
            "now",
            lambda: datetime.datetime.fromtimestamp(1759700000, datetime.timezone.utc),
        )
        return D.Env(
            runner=stubs.runner,
            flash_runner=stubs.flash_runner,
            input=stubs.input,
            sleep=self.sleep,
            exists=lambda path: True,
            out=stubs.say,
            hooks=self.hooks,
            **kw,
        )

    def go(self, text=None, *args, env=None):
        path = support.write(
            os.path.join(self.root, "r.toml"), text or RUNFILE.format(port=self.port)
        )
        code = D.main(
            [
                "run",
                path,
                "--root",
                self.out_root,
                "--repo",
                self.repo,
                "--board",
                self.board,
                *args,
            ],
            env or self.env(),
        )
        return code, "\n".join(self.stubs.out)

    def run_dir(self):
        (name,) = os.listdir(self.out_root)
        return os.path.join(self.out_root, name)

    def tree_bytes(self, run_dir):
        blob = b""
        for top, _, names in os.walk(run_dir):
            for n in names:
                with open(os.path.join(top, n), "rb") as fh:
                    blob += fh.read()
        return blob

    # ------------------------------------------------------------------ the flow
    def test_sessions_older_than_the_flash_fail_the_run_naming_the_cause(self):
        later = self.env(
            now=lambda: datetime.datetime.fromtimestamp(
                1800000000, datetime.timezone.utc
            )
        )
        code, out = self.go(env=later)
        self.assertEqual(code, 1, out)
        self.assertRegex(
            out, r"\d+ session\(s\) on the card began before this run's flash"
        )

    def test_a_clean_run_is_a_pass_with_the_whole_folder(self):
        code, out = self.go()
        self.assertEqual(code, 0, out)
        self.assertIn("devrun: PASS", out)
        self.assertEqual(os.listdir(self.mount), [], "the card is empty after its logs were copied")
        run = self.run_dir()
        for f in (
            "runbook.md",
            "runfile.toml",
            "run.log",
            "firmware.elf",
            "bootloader.bin",
            "console.txt",
            "report.md",
            "checks.md",
            "values.json",
            "fakes/lan.log",
            "fakes/lan/cases/911.json",
            "card/NOTA/TELEM.TXT",
            "card/NOTA/LOG/FLD_0001.LOG",
        ):
            self.assertTrue(os.path.isfile(os.path.join(run, f)), f)
        with open(os.path.join(run, "checks.md")) as fh:
            checks = fh.read()
        self.assertIn("Verdict: **PASS** (2 of 2 checks PASS)", checks)
        self.assertRegex(
            checks, r"`stk_app.min` \| >= \| 2048 \| 4000 B \| PASS \| TELEM.TXT:\d+"
        )
        with open(os.path.join(run, "console.txt")) as fh:
            self.assertIn("  boot ok", fh.read())
        log = read(os.path.join(run, "run.log"))
        for kind in ("fake ", "console ", "card ", "analyse ", "sweep ", "verdict "):
            self.assertIn(f"  {kind}", log)
        self.assertIn("deleted 0", log)
        self.assertFalse(test_fakes.F.port_answers(self.port), "the fake is stopped")
        self.assertFalse(
            os.path.exists(os.path.join(self.stub, "mounted")), "the card is unmounted"
        )
        self.assertEqual(len(self.stubs.flashes), 1)

    def test_the_order_is_fakes_then_flash_then_console_then_steps_then_card_then_analysis(
        self,
    ):
        self.go()
        log = read(os.path.join(self.run_dir(), "run.log")).splitlines()
        marks = [
            next(i for i, line in enumerate(log) if needle in line)
            for needle in (
                "fake    start",
                "step    1 flash",
                "step    3 wait",
                "step    4 card",
                "analyse",
                "sweep",
                "verdict",
            )
        ]
        self.assertEqual(marks, sorted(marks), log)
        opened = next(i for i, line in enumerate(log) if "console open" in line)
        self.assertGreater(opened, marks[1], "the console starts after the flash")

    def test_a_check_that_fails_gives_fail_and_shows_the_row(self):
        text = RUNFILE.format(port=self.port).replace("limit = 2048", "limit = 999999")
        code, out = self.go(text)
        self.assertEqual(code, 1)
        self.assertIn("devrun: FAIL", out)
        self.assertIn("a check failed", out)
        self.assertIn("**FAIL**", out)
        self.assertIn("stk_app.min", out)

    def test_a_value_the_logs_lack_is_fail_no_data(self):
        text = (
            RUNFILE.format(port=self.port)
            + '\n[[check]]\nvalue = "tls_heap.max"\nop = "<"\nlimit = 1\n'
        )
        os.remove(os.path.join(self.mount, "NOTA", "LOG", "FLD_0001.LOG"))
        code, out = self.go(text)
        self.assertEqual(code, 1)
        self.assertIn("FAIL no data", read(os.path.join(self.run_dir(), "checks.md")))

    def test_a_planted_secret_in_a_console_line_deletes_the_file_and_fails_naming_it(
        self,
    ):
        self.console_lines = [f"leak {TOKEN}\r\n".encode(), b"boot ok\r\n"]
        code, out = self.go()
        self.assertEqual(code, 1, out)
        self.assertIn("console.txt held a secret and was deleted", out)
        run = self.run_dir()
        self.assertFalse(os.path.exists(os.path.join(run, "console.txt")))
        self.assertIn("devrun: FAIL", out)
        self.assertNotIn(TOKEN, out)
        self.assertNotIn(TOKEN.encode(), self.tree_bytes(run))
        # the checks themselves were fine: only the sweep failed the run
        self.assertIn("Verdict: **PASS**", read(os.path.join(run, "checks.md")))

    def test_a_secret_in_a_copied_card_file_is_swept_too(self):
        with open(os.path.join(self.mount, "NOTA", "LOG", "FLD_0001.LOG"), "a") as fh:
            fh.write(f"note,{TOKEN}\n")
        code, out = self.go()
        self.assertEqual(code, 1)
        self.assertIn("card/NOTA/LOG/FLD_0001.LOG held a secret", out)
        self.assertNotIn(TOKEN.encode(), self.tree_bytes(self.run_dir()))

    def test_a_fake_that_does_not_start_fails_the_run_before_the_flash(self):
        text = RUNFILE.format(port=self.port).replace(
            '"--port", ', '"--exit", "3", "--port", '
        )
        code, out = self.go(text)
        self.assertEqual(code, 1)
        self.assertEqual(self.stubs.flashes, [], "nothing was flashed")
        self.assertEqual(self.stubs.prompts, [], "no step ran")
        self.assertIn("a fake did not start, nothing was flashed", out)
        self.assertFalse(test_fakes.F.port_answers(self.port))

    def test_ctrl_c_stops_the_fakes_and_the_console(self):
        self.stubs.answers = [KeyboardInterrupt()]
        code, out = self.go()
        self.assertEqual(code, 1)
        self.assertIn("interrupted", out)
        self.assertFalse(test_fakes.F.port_answers(self.port))
        self.assertIn("stopped:", read(os.path.join(self.run_dir(), "run.log")))

    def test_a_card_mounted_read_write_fails_the_run(self):
        support.write(os.path.join(self.stub, "options"), "rw,nosuid")
        code, out = self.go()
        self.assertEqual(code, 1)
        self.assertIn("read-write", out)
        self.assertFalse(os.path.isdir(os.path.join(self.run_dir(), "card")))

    def test_the_run_without_card_logs_is_never_a_pass(self):
        text = RUNFILE.format(port=self.port).replace('[[step]]\nkind = "card"\n', "")
        code, out = self.go(text)
        self.assertEqual(code, 1)
        self.assertIn("nothing to read", out)

    def caldav_text(self):
        return RUNFILE.format(port=self.port).replace(
            "[fakes]\n", "[fakes]\ncaldav = true\n", 1
        )

    def caldav_port(self):
        port = test_fakes.free_port()
        patcher = mock.patch.dict(os.environ, {"CALDAV_PORT": str(port)})
        patcher.start()
        self.addCleanup(patcher.stop)
        return port

    def test_caldav_runs_through_the_flash_and_is_stopped_at_the_end(self):
        test_fakes.stub_caldav(self.repo)
        cd = self.caldav_port()
        code, out = self.go(self.caldav_text())
        self.assertEqual(code, 0, out)
        run = self.run_dir()
        self.assertIn("listening", read(os.path.join(run, "fakes", "caldav.log")))
        self.assertFalse(test_fakes.F.port_answers(cd), "CalDAV is stopped")
        log = read(os.path.join(run, "run.log"))
        self.assertIn("the CalDAV server listens on port", log)
        self.assertLess(
            log.index("CalDAV server listens"), log.index("step    1 flash")
        )
        self.assertIn("caldav stopped", log)

    def test_ctrl_c_stops_caldav(self):
        test_fakes.stub_caldav(self.repo)
        cd = self.caldav_port()
        self.stubs.answers = [KeyboardInterrupt()]
        code, out = self.go(self.caldav_text())
        self.assertEqual(code, 1)
        self.assertIn("interrupted", out)
        self.assertFalse(test_fakes.F.port_answers(cd))
        self.assertFalse(test_fakes.F.port_answers(self.port))

    def test_a_caldav_server_that_does_not_start_fails_the_run_before_the_flash(self):
        test_fakes.stub_caldav(self.repo, "exit")
        cd = self.caldav_port()
        code, out = self.go(self.caldav_text())
        self.assertEqual(code, 1)
        self.assertEqual(self.stubs.flashes, [], "nothing was flashed")
        self.assertEqual(self.stubs.prompts, [], "no step ran")
        self.assertIn("a fake did not start, nothing was flashed", out)
        self.assertIn("CalDAV server exited 1", out)
        self.assertFalse(test_fakes.F.port_answers(cd))
        self.assertFalse(
            test_fakes.F.port_answers(self.port), "the LAN fake is stopped"
        )

    def test_the_caldav_secret_in_its_request_log_is_swept(self):
        test_fakes.stub_caldav(self.repo, "leak")
        support.write(
            os.path.join(self.repo, "tools/caldav/config.local/secret"),
            "caldav-secret-77\n",
        )
        self.caldav_port()
        code, out = self.go(self.caldav_text())
        self.assertEqual(code, 1, out)
        self.assertIn("fakes/caldav.log held a secret and was deleted", out)
        run = self.run_dir()
        self.assertFalse(os.path.exists(os.path.join(run, "fakes", "caldav.log")))
        self.assertNotIn(b"caldav-secret-77", self.tree_bytes(run))
        self.assertNotIn("caldav-secret-77", out)

    def test_the_dry_run_names_the_caldav_commands(self):
        code, out = self.go(self.caldav_text(), "--dry-run")
        self.assertEqual(code, 0, out)
        self.assertIn("tools/caldav/reset.sh", out)
        self.assertIn("tools/caldav/start.sh", out)
        self.assertIn("CALDAV_LOG", out)
        self.assertFalse(os.path.exists(self.out_root))

    def test_the_dry_run_hides_the_fakes_key(self):
        code, out = self.go(None, "--dry-run")
        self.assertEqual(code, 0, out)
        self.assertNotIn("KEYVALUE123", out)
        self.assertIn("<hidden>", out)
        self.assertFalse(os.path.exists(self.out_root))


if __name__ == "__main__":
    unittest.main()
