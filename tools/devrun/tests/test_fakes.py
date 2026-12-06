# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the fakes' start and stop with stand-in programs. The real fakes are not started.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import socket
import unittest
from unittest import mock

import support

F = support.load("fakes")
RF = support.load("runfile")

STUB_BOARDSET = """
import os, sys
out = sys.argv[2]
os.makedirs(os.path.join(out, "cases"), exist_ok=True)
os.makedirs(os.path.join(out, "answers"), exist_ok=True)
open(os.path.join(out, "cases", "911.json"), "w").write("{}")
"""

STUB_FAKE = """
import argparse, socket, sys, time
p = argparse.ArgumentParser()
p.add_argument("--port", type=int, default=8443)
p.add_argument("--api-key")
p.add_argument("--evalset-cases")
p.add_argument("--evalset-answers")
p.add_argument("--exit", type=int)
p.add_argument("--never", action="store_true")
p.add_argument("--delay", type=float, default=0)
a = p.parse_args()
print("cases", a.evalset_cases, "answers", a.evalset_answers, flush=True)
if a.exit is not None:
    sys.exit(a.exit)
time.sleep(a.delay)
if a.never:
    time.sleep(60)
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", a.port))
s.listen()
print("listening", flush=True)
while True:
    c, _ = s.accept()
    c.close()
"""


STUB_CALDAV_RESET = """#!/usr/bin/env bash
here="$(cd "$(dirname "$0")" && pwd)"
[ ! -e "$here/reset-fails" ] || { echo "reset failed" >&2; exit 5; }
echo reset >>"$here/reset.mark"
"""

STUB_CALDAV_START = """#!/usr/bin/env bash
here="$(cd "$(dirname "$0")" && pwd)"
exec python3 "$here/server.py" "$here" >>"$CALDAV_LOG" 2>&1
"""

STUB_CALDAV_SERVER = """
import os, socket, sys, time
here = sys.argv[1]
print("reset-ran", os.path.exists(os.path.join(here, "reset.mark")), flush=True)
mode = open(os.path.join(here, "mode")).read().strip() if os.path.exists(os.path.join(here, "mode")) else ""
if mode == "exit":
    print("Radicale is not installed", flush=True)
    sys.exit(1)
if mode == "never":
    time.sleep(60)
if mode == "leak":
    print("password " + open(os.path.join(here, "config.local", "secret")).read().strip(), flush=True)
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(os.environ["CALDAV_PORT"])))
s.listen()
print("listening", flush=True)
while True:
    c, _ = s.accept()
    print("request", flush=True)
    c.close()
"""


def stub_caldav(repo, mode=None):
    """The stand-ins for tools/caldav/{reset,start}.sh in a throwaway repository; `mode` is what the server does."""
    for name, text in (
        ("reset.sh", STUB_CALDAV_RESET),
        ("start.sh", STUB_CALDAV_START),
        ("server.py", STUB_CALDAV_SERVER),
    ):
        path = support.write(os.path.join(repo, "tools/caldav", name), text)
        os.chmod(path, 0o755)
    if mode:
        support.write(os.path.join(repo, "tools/caldav/mode"), mode)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class FakesTest(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = os.path.join(self.root, "repo")
        support.write(
            os.path.join(self.repo, "tools/fakeservice/boardsets/tb.py"), STUB_BOARDSET
        )
        support.write(
            os.path.join(self.repo, "tools/fakeservice/fakeservice.py"), STUB_FAKE
        )
        self.run_dir = os.path.join(self.root, "run")
        os.makedirs(self.run_dir)
        self.logged = []
        self.log = lambda kind, text: self.logged.append((kind, text))
        self.started = []
        self.addCleanup(self.reap)

    def reap(self):
        for fakes in self.started:
            fakes.stop()

    def rf(self, args, caldav=False, boardset="tb"):
        args_toml = ", ".join(f'"{a}"' for a in args)
        fakes = f'[fakes]\nlan = {{ boardset = "{boardset}", args = [{args_toml}] }}\ncaldav = {str(caldav).lower()}\n'
        text = support.RUNFILE.replace("[[step]]", fakes + "\n[[step]]", 1)
        return RF.load(support.write(os.path.join(self.root, "r.toml"), text))

    def start(self, rf, **kw):
        fakes = F.start(rf, self.repo, self.run_dir, self.log, **kw)
        self.started.append(fakes)
        return fakes

    def log_text(self):
        return "\n".join(f"{k} {t}" for k, t in self.logged)

    def test_the_commands_name_the_board_set_and_give_the_fake_its_cases(self):
        rf = self.rf(["--port", "8443", "--seq", "a,b"])
        (cases, _, none), (argv, _, logfile) = F.fake_commands(
            rf, self.repo, self.run_dir
        )
        self.assertEqual(
            cases,
            [
                "python3",
                "-I",
                "tools/fakeservice/boardsets/tb.py",
                "cases",
                os.path.join(self.run_dir, "fakes", "lan"),
            ],
        )
        self.assertIsNone(none)
        self.assertEqual(
            argv[:3], ["python3", "tools/fakeservice/fakeservice.py", "--port"]
        )
        self.assertIn("--evalset-cases", argv)
        self.assertEqual(
            argv[argv.index("--evalset-cases") + 1],
            os.path.join(self.run_dir, "fakes", "lan", "cases"),
        )
        self.assertEqual(
            argv[argv.index("--evalset-answers") + 1],
            os.path.join(self.run_dir, "fakes", "lan", "answers"),
        )
        self.assertEqual(logfile, os.path.join(self.run_dir, "fakes", "lan.log"))

    def test_the_run_files_own_evalset_arguments_stay(self):
        rf = self.rf(["--evalset-cases", "mine"])
        _, (argv, _, _) = F.fake_commands(rf, self.repo, self.run_dir)
        self.assertEqual(argv.count("--evalset-cases"), 1)
        self.assertIn("mine", argv)

    def test_the_port_comes_from_the_arguments(self):
        self.assertEqual(F.lan_port([]), 8443)
        self.assertEqual(F.lan_port(["--port", "9001"]), 9001)
        self.assertEqual(F.lan_port(["--port=9002"]), 9002)
        with self.assertRaises(F.FakeError):
            F.lan_port(["--port", "x"])
        with self.assertRaises(F.FakeError):
            F.lan_port(["--port", "0"])

    def test_start_writes_the_cases_waits_for_the_port_and_stop_ends_the_process(self):
        port = free_port()
        fakes = self.start(self.rf(["--port", str(port), "--api-key", "KEYVALUE123"]))
        self.assertTrue(F.port_answers(port))
        self.assertTrue(
            os.path.isfile(
                os.path.join(self.run_dir, "fakes", "lan", "cases", "911.json")
            )
        )
        ((_, proc),) = fakes.procs
        fakes.stop()
        self.assertIsNotNone(proc.poll())
        self.assertFalse(F.port_answers(port))
        with open(os.path.join(self.run_dir, "fakes", "lan.log")) as fh:
            text = fh.read()
        self.assertIn("listening", text)
        self.assertIn(os.path.join(self.run_dir, "fakes", "lan", "answers"), text)
        log = self.log_text()
        self.assertIn(f"the LAN fake listens on port {port}", log)
        self.assertIn("lan fake stopped", log)

    def test_a_key_in_the_arguments_is_hidden_in_the_log_and_the_masked_command(self):
        port = free_port()
        self.start(self.rf(["--port", str(port), "--api-key", "KEYVALUE123"]))
        self.assertNotIn("KEYVALUE123", self.log_text())
        self.assertIn("--api-key '<hidden>'", self.log_text())
        self.assertEqual(
            F.mask(["x", "--outlet-token=T0KEN123", "--api-key", "K"]),
            ["x", "--outlet-token=<hidden>", "--api-key", "<hidden>"],
        )

    def test_a_fake_that_exits_before_it_listens_fails_the_start(self):
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.rf(["--port", str(free_port()), "--exit", "3"]))
        self.assertIn("exited 3", str(cm.exception))
        self.assertIn("lan.log", str(cm.exception))

    def test_a_fake_that_never_listens_fails_the_start_and_is_killed(self):
        procs = []
        real_spawn = F.spawn

        def spy(*a, **k):
            procs.append(real_spawn(*a, **k))
            return procs[-1]

        with mock.patch.object(F, "spawn", spy):
            with self.assertRaises(F.FakeError) as cm:
                self.start(
                    self.rf(["--port", str(free_port()), "--never"]),
                    timeout_s=0.6,
                    poll_s=0.05,
                )
        self.assertIn("did not listen", str(cm.exception))
        self.assertIsNotNone(procs[0].poll())  # no process is left behind

    def test_a_port_that_already_answers_is_refused(self):
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            port = busy.getsockname()[1]
            with self.assertRaises(F.FakeError) as cm:
                self.start(self.rf(["--port", str(port)]))
        self.assertIn("already answers", str(cm.exception))

    def test_an_unknown_board_set_is_refused(self):
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.rf([], boardset="nothere"))
        self.assertIn("nothere", str(cm.exception))

    def test_a_board_set_that_fails_is_refused(self):
        support.write(
            os.path.join(self.repo, "tools/fakeservice/boardsets/tb.py"),
            "import sys\nsys.exit(4)\n",
        )
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.rf(["--port", str(free_port())]))
        self.assertIn("exited 4", str(cm.exception))

    def caldav_rf(self, lan_port=None, seed=None):
        lan = (
            f'lan = {{ boardset = "tb", args = ["--port", "{lan_port}"] }}\n'
            if lan_port
            else ""
        )
        if seed is not None:
            lan += "caldav_seed = [" + ", ".join(f'"{a}"' for a in seed) + "]\n"
        text = support.RUNFILE.replace(
            "[[step]]", f"[fakes]\n{lan}caldav = true\n\n[[step]]", 1
        )
        return RF.load(support.write(os.path.join(self.root, "c.toml"), text))

    def stub_seed(self, code=0):
        """tools/caldav/seed.py's stand-in: notes its arguments and whether the server listened, exits `code`."""
        support.write(
            os.path.join(self.repo, "tools/caldav/seed.py"),
            "import os, socket, sys\n"
            "port = int(os.environ['CALDAV_PORT'])\n"
            "up = socket.socket().connect_ex(('127.0.0.1', port)) == 0\n"
            "open(os.path.join(os.path.dirname(__file__), 'seeded'), 'w').write(repr((sys.argv[1:], up)))\n"
            f"sys.exit({code})\n",
        )

    def seeded(self):
        with open(os.path.join(self.repo, "tools/caldav/seeded")) as fh:
            return eval(fh.read())  # noqa: S307 (the stub's own repr)

    def test_caldav_seed_runs_after_the_server_listens_with_its_port(self):
        stub_caldav(self.repo)
        self.stub_seed()
        self.caldav_env()
        fakes = self.start(self.caldav_rf(seed=["--events", "3", "--tasks", "2"]))
        args, up = self.seeded()
        self.assertTrue(up, "seed.py ran while the server listened")
        self.assertEqual(
            args,
            [
                "--events",
                "3",
                "--tasks",
                "2",
                "--base-url",
                f"https://127.0.0.1:{self.cd_port}",
            ],
        )
        self.assertIn("the CalDAV server is seeded after", self.log_text())
        self.assertEqual([n for n, _ in fakes.procs], ["caldav"])

    def test_a_base_url_of_the_run_file_is_kept(self):
        stub_caldav(self.repo)
        self.stub_seed()
        self.caldav_env()
        self.start(self.caldav_rf(seed=["--base-url", "https://127.0.0.1:1"]))
        self.assertEqual(self.seeded()[0], ["--base-url", "https://127.0.0.1:1"])

    def test_a_failing_seed_fails_the_run_and_stops_the_server(self):
        stub_caldav(self.repo)
        self.stub_seed(code=1)
        self.caldav_env()
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.caldav_rf(seed=["--events", "1"]))
        self.assertIn("tools/caldav/seed.py --events 1", str(cm.exception))
        self.assertIn("exited 1", str(cm.exception))
        self.assertFalse(F.port_answers(self.cd_port))

    def test_a_missing_seed_script_is_refused_before_the_reset(self):
        stub_caldav(self.repo)
        self.caldav_env()
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.caldav_rf(seed=["--events", "1"]))
        self.assertIn("no file tools/caldav/seed.py", str(cm.exception))
        self.assertNotIn("run tools/caldav/reset.sh", self.log_text())

    def caldav_env(self):
        self.cd_port = free_port()
        patcher = mock.patch.dict(os.environ, {"CALDAV_PORT": str(self.cd_port)})
        patcher.start()
        self.addCleanup(patcher.stop)

    def caldav_log(self):
        with open(os.path.join(self.run_dir, "fakes", "caldav.log")) as fh:
            return fh.read()

    def test_caldav_is_reset_then_started_and_its_request_log_stays_in_the_run_folder(
        self,
    ):
        stub_caldav(self.repo)
        self.caldav_env()
        fakes = self.start(self.caldav_rf())
        self.assertTrue(F.port_answers(self.cd_port))
        ((name, proc),) = fakes.procs
        self.assertEqual(name, "caldav")
        with socket.create_connection(("127.0.0.1", self.cd_port)):
            pass
        fakes.stop()
        self.assertIsNotNone(proc.poll())
        self.assertFalse(F.port_answers(self.cd_port))
        text = self.caldav_log()
        self.assertIn("reset-ran True", text, "reset.sh ran before start.sh")
        self.assertIn("listening", text)
        self.assertIn("run tools/caldav/reset.sh", self.log_text())
        self.assertIn("start tools/caldav/start.sh > fakes/caldav.log", self.log_text())
        self.assertIn("caldav stopped", self.log_text())

    def test_the_lan_fake_and_caldav_both_run_and_both_stop(self):
        stub_caldav(self.repo)
        self.caldav_env()
        port = free_port()
        fakes = self.start(self.caldav_rf(port))
        self.assertEqual([n for n, _ in fakes.procs], ["lan fake", "caldav"])
        self.assertTrue(F.port_answers(port) and F.port_answers(self.cd_port))
        fakes.stop()
        self.assertFalse(F.port_answers(port) or F.port_answers(self.cd_port))

    def test_a_caldav_server_that_exits_is_refused_and_the_lan_fake_is_stopped(self):
        stub_caldav(self.repo, "exit")
        self.caldav_env()
        port = free_port()
        procs = []
        real_spawn = F.spawn

        def spy(*a, **k):
            procs.append(real_spawn(*a, **k))
            return procs[-1]

        with mock.patch.object(F, "spawn", spy):
            with self.assertRaises(F.FakeError) as cm:
                self.start(self.caldav_rf(port))
        self.assertIn("CalDAV server exited 1 before it listened", str(cm.exception))
        self.assertIn("Radicale is not installed", self.caldav_log())
        self.assertEqual(len(procs), 2)
        self.assertTrue(all(p.poll() is not None for p in procs))
        self.assertFalse(F.port_answers(port))

    def test_a_caldav_server_that_never_listens_is_stopped_after_the_timeout(self):
        stub_caldav(self.repo, "never")
        self.caldav_env()
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.caldav_rf(), timeout_s=0.5)
        self.assertIn("did not listen on port", str(cm.exception))

    def test_a_failing_reset_means_the_server_is_not_started(self):
        stub_caldav(self.repo)
        support.write(os.path.join(self.repo, "tools/caldav/reset-fails"), "")
        self.caldav_env()
        with self.assertRaises(F.FakeError) as cm:
            self.start(self.caldav_rf())
        self.assertIn("tools/caldav/reset.sh exited 5", str(cm.exception))
        self.assertFalse(
            os.path.exists(os.path.join(self.run_dir, "fakes", "caldav.log"))
        )

    def test_a_port_that_answers_after_the_reset_is_another_server(self):
        stub_caldav(self.repo)
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            port = busy.getsockname()[1]
            with mock.patch.dict(os.environ, {"CALDAV_PORT": str(port)}):
                with self.assertRaises(F.FakeError) as cm:
                    self.start(self.caldav_rf())
        self.assertIn("already answers", str(cm.exception))

    def test_a_missing_caldav_script_is_refused(self):
        self.caldav_env()
        with self.assertRaises(F.FakeError):
            self.start(self.caldav_rf())

    def test_the_port_of_the_environment_must_be_a_port(self):
        for bad in ("abc", "0", "70000"):
            with self.assertRaises(F.FakeError, msg=bad):
                F.caldav_port({"CALDAV_PORT": bad})
        self.assertEqual(F.caldav_port({}), 5232)
        self.assertEqual(F.caldav_port({"CALDAV_PORT": "5240"}), 5240)

    def test_an_interrupt_while_waiting_stops_caldav(self):
        stub_caldav(self.repo)
        self.caldav_env()
        procs = []
        real_spawn = F.spawn

        def spy(*a, **k):
            procs.append(real_spawn(*a, **k))
            return procs[-1]

        with (
            mock.patch.object(F, "spawn", spy),
            mock.patch.object(F, "wait_for_port", side_effect=KeyboardInterrupt),
        ):
            with self.assertRaises(KeyboardInterrupt):
                self.start(self.caldav_rf())
        self.assertIsNotNone(procs[0].poll())
        self.assertFalse(F.port_answers(self.cd_port))

    def test_an_interrupt_while_waiting_stops_the_fake(self):
        port = free_port()
        procs = []
        real_spawn = F.spawn

        def spy(*a, **k):
            procs.append(real_spawn(*a, **k))
            return procs[-1]

        with (
            mock.patch.object(F, "spawn", spy),
            mock.patch.object(F, "wait_for_port", side_effect=KeyboardInterrupt),
        ):
            with self.assertRaises(KeyboardInterrupt):
                self.start(self.rf(["--port", str(port)]))
        self.assertIsNotNone(procs[0].poll())


if __name__ == "__main__":
    unittest.main()
