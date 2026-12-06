# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The update runs' harness parts: B built and flashed beside A, the release stand-in as a fake, a fake step that counts,
and the `[[line]]` checks over the console and the fakes' logs. Every process is a stub; the port is never opened.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import types
import unittest

import support
import test_devrun
import test_fakes

D = test_devrun.D
F = support.load("fakes")
FL = support.load("flash")
RF = support.load("runfile")

BASE = """
[run]
name = "m2"
user_minutes = 10
logs = ["NOTA/TELEM.TXT"]

[build]
features = ["fieldlog", "fake-service", "dev-prefill"]
updater = true

[fakes]
lan = { boardset = "f8reg", args = ["--port", "8443"] }
release = { set = "m2", args = [] }

[[step]]
kind = "flash"

[[step]]
kind = "note"
say = "Nothing to do."

[[check]]
value = "stk_app.min"
op = ">="
limit = 2048
"""

CARGO_B = (
    '[features]\ndefault = ["placeholders"]\nplaceholders = []\nfieldlog = []\nfake-service = []\ndev-prefill = []\n'
    'dev-console = []\nupdater = []\n\n[[bin]]\nname = "firmware"\npath = "src/main.rs"\n\n'
    '[[bin]]\nname = "updater"\npath = "src/bin/updater.rs"\nrequired-features = ["updater"]\n'
)


def load(tmp, text):
    return RF.load(support.write(os.path.join(tmp, "r.toml"), text))


def refusal(tmp, text):
    try:
        load(tmp, text)
    except RF.RunFileError as exc:
        return "; ".join(exc.problems)
    raise AssertionError("the run file was accepted")


class TheRunFile(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.tmp = self._tmp.name
        self.addCleanup(self._tmp.cleanup)

    def test_a_run_file_that_builds_b_and_starts_the_stand_in_loads(self):
        rf = load(self.tmp, BASE)
        self.assertTrue(rf.updater)
        self.assertEqual(
            rf.release, {"set": "m2", "images": "", "make_args": [], "args": []}
        )
        self.assertTrue(rf.has_fakes())

    def test_a_stand_in_alone_is_a_fake(self):
        rf = load(
            self.tmp,
            BASE.replace(
                'lan = { boardset = "f8reg", args = ["--port", "8443"] }\n', ""
            ),
        )
        self.assertIsNone(rf.lan)
        self.assertTrue(rf.has_fakes())

    def test_b_is_not_built_beside_a_spike_or_the_field_image(self):
        self.assertIn(
            "updater = true",
            refusal(
                self.tmp,
                BASE.replace("updater = true", 'updater = true\nbin = "spike_x"'),
            ),
        )
        self.assertIn(
            "updater = true",
            refusal(
                self.tmp,
                BASE.replace("updater = true", 'updater = true\nimage = "field"'),
            ),
        )
        self.assertIn(
            "true or false",
            refusal(self.tmp, BASE.replace("updater = true", 'updater = "yes"')),
        )

    def test_the_stand_in_takes_a_known_set_and_absolute_images(self):
        self.assertIn("release.set", refusal(self.tmp, BASE.replace('"m2"', '"other"')))
        self.assertIn(
            "absolute",
            refusal(
                self.tmp,
                BASE.replace("args = [] }", 'images = "relative/dir", args = [] }'),
            ),
        )
        self.assertIn(
            "unknown key",
            refusal(self.tmp, BASE.replace("args = [] }", "args = [], port = 1 }")),
        )
        load(
            self.tmp,
            BASE.replace(
                "args = [] }",
                'images = "/tmp/x", make_args = ["--a-size", "4400000"], args = [] }',
            ),
        )

    def test_a_fake_step_names_the_log_it_reads_and_may_count(self):
        step = (
            '[[step]]\nkind = "fake"\nlog = "release"\nexpect = ["GET /repos/o/r/releases 200"]\n'
            'exactly = ["GET /repos/o/r/releases 200 x1"]\nwithin = 20\n\n[[step]]\nkind = "note"'
        )
        rf = load(self.tmp, BASE.replace('[[step]]\nkind = "note"', step))
        self.assertEqual(rf.steps[1]["exactly"], ["GET /repos/o/r/releases 200 x1"])

    def test_a_fake_step_needs_expect_or_exactly_and_the_fake_it_reads(self):
        bare = '[[step]]\nkind = "fake"\n\n[[step]]\nkind = "note"'
        self.assertIn(
            "expect or exactly",
            refusal(self.tmp, BASE.replace('[[step]]\nkind = "note"', bare)),
        )
        bad = '[[step]]\nkind = "fake"\nexactly = ["GET /x 200"]\n\n[[step]]\nkind = "note"'
        self.assertIn(
            "xN", refusal(self.tmp, BASE.replace('[[step]]\nkind = "note"', bad))
        )
        other = '[[step]]\nkind = "fake"\nlog = "other"\nexpect = ["GET /x 200"]\n\n[[step]]\nkind = "note"'
        self.assertIn(
            "log must be one of",
            refusal(self.tmp, BASE.replace('[[step]]\nkind = "note"', other)),
        )
        text = BASE.replace('release = { set = "m2", args = [] }\n', "").replace(
            '[[step]]\nkind = "note"',
            '[[step]]\nkind = "fake"\nlog = "release"\nexpect = ["GET /x 200"]\n\n[[step]]\nkind = "note"',
        )
        self.assertIn("needs [fakes] release", refusal(self.tmp, text))

    def line(self, body):
        return load(self.tmp, BASE + "\n[[line]]\n" + body)

    def test_a_line_check_reads_a_number_with_a_limit(self):
        rf = self.line(
            'name = "selftest"\npattern = "selftest ok good \\\\((\\\\d+) ms\\\\)"\nmax = 1\nop = "<="\nlimit = 500\n'
        )
        self.assertEqual(rf.lines[0]["name"], "selftest")
        self.assertIn("`selftest` (console)", RF.runbook(rf))

    def test_a_bad_line_check_is_refused_with_every_reason(self):
        for body, word in (
            ('name = "a"\npattern = "("\n', "regular expression"),
            ('name = "a"\npattern = "x"\nsource = "tape"\n', "source must be one of"),
            ('name = "a"\npattern = "x"\nmin = 3\nmax = 2\n', "max is below min"),
            ('name = "a"\npattern = "x"\nop = "<="\n', "come together"),
            ('name = "a"\npattern = "x"\nop = "<="\nlimit = 3\n', "needs a group"),
            ('name = "a"\npattern = "(x)"\nop = "~"\nlimit = 3\n', "op must be one of"),
            ('name = "A b"\npattern = "x"\n', "name must be"),
            ('name = "a"\npattern = "x"\nflag = 1\n', "unknown key"),
            ('pattern = "x"\n', "name must be"),
        ):
            self.assertIn(word, refusal(self.tmp, BASE + "\n[[line]]\n" + body), body)

    def test_two_line_checks_may_not_share_a_name(self):
        text = (
            BASE
            + '\n[[line]]\nname = "a"\npattern = "x"\n\n[[line]]\nname = "a"\npattern = "y"\n'
        )
        self.assertIn("used twice", refusal(self.tmp, text))


class TheFlashOfB(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = support.make_repo(os.path.join(self.root, "repo"))
        self.run = os.path.join(self.root, "run-0001")
        for name in ("firmware.elf", "updater.elf", "bootloader.bin"):
            support.write(os.path.join(self.run, name), name)
        self.calls = []

    def a(self):
        return FL.flash_command(self.run, repo=self.repo)

    def b(self):
        return FL.flash_command(self.run, repo=self.repo, slot="updater")

    def runner(self, rc_for=None):
        board = support.Stubs(self.repo)

        def run(argv, cwd=None, check=False):
            self.calls.append(list(argv))
            if argv[1] == "read-flash":
                return board.flash_runner(argv, cwd, check)
            slot = argv[argv.index("--target-app-partition") + 1]
            return types.SimpleNamespace(returncode=(rc_for or {}).get(slot, 0))

        return run

    def logged(self):
        lines = []
        return lines, lambda kind, text: lines.append((kind, text))

    def test_b_goes_to_the_updater_slot_from_its_own_elf(self):
        argv = self.b()
        self.assertEqual(argv[-2:], ["updater", os.path.join(self.run, "updater.elf")])
        self.assertEqual(argv[:-2], self.a()[:-2])

    def test_b_flashes_first_a_last_and_the_guard_reads_once(self):
        _, log = self.logged()
        rc = FL.run_flash(
            self.a(), self.run, self.repo, log, self.runner(), updater_argv=self.b()
        )
        self.assertEqual(rc, 0)
        slots = [
            c[c.index("--target-app-partition") + 1]
            for c in self.calls
            if c[1] == "flash"
        ]
        self.assertEqual(slots, ["updater", "app0"])
        self.assertEqual(sum(1 for c in self.calls if c[1] == "read-flash"), 1)
        self.assertEqual(self.calls[0][1], "read-flash")

    def test_a_failed_b_stops_before_a(self):
        _, log = self.logged()
        rc = FL.run_flash(
            self.a(),
            self.run,
            self.repo,
            log,
            self.runner({"updater": 3}),
            updater_argv=self.b(),
        )
        self.assertEqual(rc, 3)
        self.assertEqual([c[1] for c in self.calls].count("flash"), 1)

    def test_without_b_the_flash_is_as_before(self):
        _, log = self.logged()
        self.assertEqual(
            FL.run_flash(self.a(), self.run, self.repo, log, self.runner()), 0
        )
        self.assertEqual([c[1] for c in self.calls].count("flash"), 1)

    def test_each_slot_takes_only_its_own_elf(self):
        with self.assertRaises(FL.FlashRefused):
            FL.flash_command(
                self.run,
                repo=self.repo,
                slot="updater",
                elf=os.path.join(self.run, "firmware.elf"),
            )
        with self.assertRaises(FL.FlashRefused):
            FL.flash_command(
                self.run,
                repo=self.repo,
                slot="app0",
                elf=os.path.join(self.run, "updater.elf"),
            )

    def test_no_other_slot_is_refused_by_the_check(self):
        for slot in (
            "nvs",
            "otadata",
            "ota_1",
            "reserve",
            "coredump",
            "Updater",
            "updater ",
        ):
            with self.assertRaises(FL.FlashRefused, msg=slot):
                FL.flash_command(
                    self.run,
                    repo=self.repo,
                    slot=slot,
                    elf=os.path.join(self.run, "updater.elf"),
                )

    def test_the_commands_cannot_be_swapped_or_doubled(self):
        _, log = self.logged()
        with self.assertRaises(FL.FlashRefused):
            FL.run_flash(self.b(), self.run, self.repo, log, self.runner())
        with self.assertRaises(FL.FlashRefused):
            FL.run_flash(
                self.a(), self.run, self.repo, log, self.runner(), updater_argv=self.a()
            )
        self.assertEqual(self.calls, [])

    def test_a_missing_elf_of_b_is_refused_before_the_board_is_read(self):
        os.remove(os.path.join(self.run, "updater.elf"))
        _, log = self.logged()
        with self.assertRaises(FL.FlashRefused):
            FL.run_flash(
                self.a(), self.run, self.repo, log, self.runner(), updater_argv=self.b()
            )
        self.assertEqual(self.calls, [])

    def test_b_gets_the_same_forbidden_words_and_layout_guard(self):
        argv = self.b()
        for word in ("erase-flash", "write-bin", "--no-verify"):
            with self.assertRaises(FL.FlashRefused):
                FL.check_command(argv[:1] + [word] + argv[2:], self.run, self.repo)


class BuildingB(test_devrun.Harness):
    TEXT = (
        BASE.replace(
            'lan = { boardset = "f8reg", args = ["--port", "8443"] }\nrelease = { set = "m2", args = [] }\n',
            "",
        )
        .replace("[fakes]\n", "")
        .replace(
            'features = ["fieldlog", "fake-service", "dev-prefill"]',
            'features = ["fieldlog"]',
        )
    )

    def setUp(self):
        super().setUp()
        support.write(os.path.join(self.repo, "firmware", "Cargo.toml"), CARGO_B)
        support.sh(self.repo, "git", "add", ".")
        support.sh(self.repo, "git", "commit", "-q", "-m", "b")

    def test_b_is_the_updater_bin_without_defaults_or_the_runs_features(self):
        rf = load(self.root, self.TEXT)
        plan = D.build_plan(rf, self.repo, updater=True)
        self.assertIn("--bin updater", plan.script)
        self.assertIn("--no-default-features", plan.script)
        self.assertIn("--features updater,dev-console", plan.script)
        self.assertNotIn("fieldlog", plan.script)
        self.assertEqual(plan.elf, "updater")
        a = D.build_plan(rf, self.repo)
        self.assertNotIn("updater", a.script.split("--features")[1])
        self.assertEqual(a.env[D.SDKCONFIG_VAR], plan.env[D.SDKCONFIG_VAR])

    def test_b_gets_no_build_config(self):
        rf = load(
            self.root,
            self.TEXT.replace(
                "[build]", '[fakes]\nlan = { boardset = "f8reg" }\n\n[build]'
            ),
        )
        self.fake_config(8443)
        rf.features.append("dev-prefill")
        self.assertIn("NOTA_CONFIG", D.build_plan(rf, self.repo).env)
        self.assertNotIn("NOTA_CONFIG", D.build_plan(rf, self.repo, updater=True).env)

    def test_a_tree_without_the_updater_is_refused(self):
        support.write(
            os.path.join(self.repo, "firmware", "Cargo.toml"),
            CARGO_B.replace("updater = []\n", ""),
        )
        rf = load(self.root, self.TEXT)
        with self.assertRaises(D.Refused):
            D.build_plan(rf, self.repo, updater=True)

    def test_the_dry_run_shows_both_builds_and_both_flashes(self):
        code, out = self.go("--dry-run", text=self.TEXT)
        self.assertEqual(code, 0, out)
        self.assertIn("build B: ", out)
        self.assertIn(
            "then copy target/xtensa-esp32s3-espidf/release/updater as updater.elf", out
        )
        self.assertRegex(
            out,
            r"flash B: espflash flash .*--target-app-partition updater .*updater\.elf",
        )
        self.assertRegex(
            out, r"flash:  espflash flash .*--target-app-partition app0 .*firmware\.elf"
        )
        self.assertEqual(self.stubs.builds, [])

    def test_a_run_builds_a_then_b_and_flashes_b_then_a(self):
        code, out = self.go(text=self.TEXT)
        self.assertNotIn("build failed", out)
        self.assertNotIn("flash refused", out)
        self.assertEqual(len(self.stubs.builds), 2)
        self.assertIn("--bin updater", self.stubs.builds[1]["argv"][-1])
        self.assertNotIn("--bin", self.stubs.builds[0]["argv"][-1])
        (name,) = self.run_dirs()
        run = os.path.join(self.out_root, name)
        for kept in ("firmware.elf", "updater.elf", "bootloader.bin"):
            self.assertTrue(os.path.isfile(os.path.join(run, kept)), kept)
        slots = [
            f["argv"][f["argv"].index("--target-app-partition") + 1]
            for f in self.stubs.flashes
        ]
        self.assertEqual(slots, ["updater", "app0"])

    def test_a_failed_build_of_b_flashes_nothing(self):
        stubs = self.stubs
        original = stubs.runner

        def runner(argv, cwd=None, env=None, check=False):
            res = original(argv, cwd, env, check)
            if "--bin updater" in argv[-1]:
                return types.SimpleNamespace(returncode=101)
            return res

        stubs.runner = runner
        code, out = self.go(text=self.TEXT)
        self.assertEqual(code, 1)
        self.assertEqual(stubs.flashes, [])
        self.assertIn("the build failed", out)

    def test_a_run_without_b_builds_once_and_flashes_once(self):
        self.go(text=self.TEXT.replace("updater = true\n", ""))
        self.assertEqual((len(self.stubs.builds), len(self.stubs.flashes)), (1, 1))
        (name,) = self.run_dirs()
        self.assertFalse(
            os.path.exists(os.path.join(self.out_root, name, "updater.elf"))
        )


STUB_RELEASES = """
import os, sys
out = sys.argv[2]
open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "cases-argv.txt"), "w").write("\\n".join(sys.argv[1:]))
os.makedirs(os.path.join(out, "releases", "v0.2.0"), exist_ok=True)
"""

STUB_SERVER = """
import argparse, socket, sys
p = argparse.ArgumentParser()
p.add_argument("--port", type=int, default=8444)
p.add_argument("--dir")
p.add_argument("--files-host")
p.add_argument("--only")
a = p.parse_args()
print("dir", a.dir, "files-host", a.files_host, flush=True)
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", a.port))
s.listen()
while True:
    c, _ = s.accept()
    c.close()
"""


class TheStandIn(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = os.path.join(self.root, "repo")
        for name, text in (
            ("tools/fakeservice/boardsets/f10_releases.py", STUB_RELEASES),
            ("tools/fakeservice/releasefake.py", STUB_SERVER),
        ):
            support.write(os.path.join(self.repo, name), text)
        support.write(
            os.path.join(self.repo, F.FAKE_CONFIG),
            'release_url = "https://192.168.1.5:8444"\n',
        )
        self.run_dir = os.path.join(self.root, "run")
        os.makedirs(self.run_dir)
        self.images = os.path.join(self.root, "images")
        self.logged = []
        self.started = []
        self.addCleanup(lambda: [f.stop() for f in self.started])

    def rf(self, release='{ set = "m2", args = ["--port", "%d"] }', port=None):
        port = port or test_fakes.free_port()
        text = BASE.replace(
            'lan = { boardset = "f8reg", args = ["--port", "8443"] }\nrelease = { set = "m2", args = [] }',
            "release = " + release % port
            if "%d" in release
            else "release = " + release,
        )
        return RF.load(support.write(os.path.join(self.root, "r.toml"), text)), port

    def start(self, rf):
        fakes = F.start(
            rf, self.repo, self.run_dir, lambda k, t: self.logged.append((k, t))
        )
        self.started.append(fakes)
        return fakes

    def test_the_commands_make_the_releases_then_serve_them(self):
        rf, _ = self.rf()
        (cases, _, none), (server, _, logfile) = F.release_commands(
            rf, self.repo, self.run_dir
        )
        rel = os.path.join(self.run_dir, "fakes", "release")
        self.assertEqual(
            cases,
            [
                "python3",
                "-I",
                "tools/fakeservice/boardsets/f10_releases.py",
                "cases",
                rel,
                "--set",
                "m2",
            ],
        )
        self.assertIsNone(none)
        self.assertEqual(server[:2], ["python3", "tools/fakeservice/releasefake.py"])
        self.assertEqual(
            server[server.index("--dir") + 1], os.path.join(rel, "releases")
        )
        self.assertEqual(server[server.index("--files-host") + 1], "192.168.1.5")
        self.assertEqual(logfile, os.path.join(self.run_dir, "fakes", "release.log"))

    def test_the_files_host_of_the_run_file_stays(self):
        rf, _ = self.rf('{ set = "m2", args = ["--files-host", "10.0.0.9"] }')
        _, (server, _, _) = F.release_commands(rf, self.repo, self.run_dir)
        self.assertEqual(server.count("--files-host"), 1)
        self.assertIn("10.0.0.9", server)

    def test_the_host_comes_from_the_build_config(self):
        self.assertEqual(F.config_host(self.repo), "192.168.1.5")
        support.write(
            os.path.join(self.repo, F.FAKE_CONFIG),
            'tx_service_url = "https://192.168.1.7:8443"\n',
        )
        self.assertEqual(F.config_host(self.repo), "192.168.1.7")
        support.write(os.path.join(self.repo, F.FAKE_CONFIG), 'tz = "x"\n')
        with self.assertRaises(F.FakeError):
            F.config_host(self.repo)
        os.remove(os.path.join(self.repo, F.FAKE_CONFIG))
        with self.assertRaises(F.FakeError):
            F.config_host(self.repo)

    def test_the_real_images_of_a_folder_are_handed_over_by_tag(self):
        for name in (
            "v0.2.0-a.bin",
            "v0.2.0-b.bin",
            "v0.1.0-a.bin",
            "notes.txt",
            "-a.bin",
            "x.bin",
        ):
            support.write(os.path.join(self.images, name), "x")
        self.assertEqual(
            F.image_flags(self.images),
            [
                "--app-image", f"v0.1.0={os.path.join(self.images, 'v0.1.0-a.bin')}",
                "--app-image", f"v0.2.0={os.path.join(self.images, 'v0.2.0-a.bin')}",
                "--updater-image", f"v0.2.0={os.path.join(self.images, 'v0.2.0-b.bin')}",
            ],
        )  # fmt: skip
        self.assertEqual(F.image_flags(os.path.join(self.root, "nowhere")), [])
        self.assertEqual(F.image_flags(""), [])

    def test_start_makes_the_releases_serves_them_and_stop_ends_the_server(self):
        support.write(os.path.join(self.images, "v0.2.0-a.bin"), "A")
        rf, port = self.rf(
            '{ set = "m2", images = "%s", args = ["--port", "%%d"] }' % self.images
        )
        fakes = self.start(rf)
        self.assertTrue(F.port_answers(port))
        with open(
            os.path.join(self.repo, "tools/fakeservice/boardsets/cases-argv.txt")
        ) as fh:
            argv = fh.read().split("\n")
        self.assertIn("--app-image", argv)
        self.assertIn(f"v0.2.0={os.path.join(self.images, 'v0.2.0-a.bin')}", argv)
        self.assertIn(
            "releases", os.listdir(os.path.join(self.run_dir, "fakes", "release"))
        )
        with open(os.path.join(self.run_dir, "fakes", "release.log")) as fh:
            self.assertIn("files-host 192.168.1.5", fh.read())
        ((_, proc),) = fakes.procs
        fakes.stop()
        self.assertIsNotNone(proc.poll())
        self.assertFalse(F.port_answers(port))

    def test_an_images_folder_with_no_images_fails_before_anything_runs(self):
        os.makedirs(self.images)
        rf, port = self.rf(
            '{ set = "m2", images = "%s", args = ["--port", "%%d"] }' % self.images
        )
        with self.assertRaises(F.FakeError) as ctx:
            self.start(rf)
        self.assertIn("holds no <tag>-a.bin", str(ctx.exception))
        self.assertFalse(F.port_answers(port))

    def test_a_port_that_already_answers_is_another_stand_in(self):
        import socket

        with socket.socket() as busy:
            busy.bind(("127.0.0.1", 0))
            busy.listen()
            port = busy.getsockname()[1]
            rf, _ = self.rf(port=port)
            with self.assertRaises(F.FakeError) as ctx:
                self.start(rf)
        self.assertIn("already answers", str(ctx.exception))

    def test_a_missing_script_is_named(self):
        os.remove(os.path.join(self.repo, "tools/fakeservice/releasefake.py"))
        rf, _ = self.rf()
        with self.assertRaises(F.FakeError) as ctx:
            self.start(rf)
        self.assertIn("releasefake.py", str(ctx.exception))

    def test_the_release_port_is_the_stand_ins_own_default(self):
        self.assertEqual(F.release_port([]), 8444)
        self.assertEqual(F.release_port(["--port", "9100"]), 9100)
        self.assertEqual(F.lan_port([]), 8443)


class TheBuildConfig(test_devrun.Harness):
    TEXT = BASE.replace("updater = true\n", "")

    def runs(self, text=None):
        return self.go("--dry-run", text=text or self.TEXT)

    def write(self, body):
        support.write(os.path.join(self.repo, D.FAKE_CONFIG), body)

    def test_the_stand_in_needs_the_release_url_beside_the_service_url(self):
        self.write('tx_service_url = "https://192.168.1.5:8443"\n')
        code, out = self.runs()
        self.assertEqual(code, 2, out)
        self.assertIn("release_url", out)

    def test_both_urls_with_their_ports_pass(self):
        self.write(
            'tx_service_url = "https://192.168.1.5:8443"\nrelease_url = "https://192.168.1.5:8444"\n'
        )
        code, out = self.runs()
        self.assertEqual(code, 0, out)
        self.assertIn("NOTA_CONFIG=<hidden>", out)

    def test_a_release_port_the_stand_in_does_not_serve_is_refused(self):
        self.write(
            'tx_service_url = "https://192.168.1.5:8443"\nrelease_url = "https://192.168.1.5:9000"\n'
        )
        code, out = self.runs()
        self.assertEqual(code, 2)
        self.assertIn("release_url has port 9000, the fake listens on 8444", out)

    def test_a_release_url_that_is_no_https_address_is_refused(self):
        self.write(
            'tx_service_url = "https://192.168.1.5:8443"\nrelease_url = "http://192.168.1.5:8444"\n'
        )
        code, out = self.runs()
        self.assertEqual(code, 2)
        self.assertIn("release_url", out)

    def test_the_stand_in_alone_needs_no_service_url(self):
        text = self.TEXT.replace(
            'lan = { boardset = "f8reg", args = ["--port", "8443"] }\n', ""
        )
        self.write('release_url = "https://192.168.1.5:8444"\n')
        code, out = self.runs(text)
        self.assertEqual(code, 0, out)

    def test_the_release_url_is_no_secret_but_a_key_beside_it_is(self):
        self.write(
            'tx_service_url = "https://192.168.1.5:8443"\nrelease_url = "https://192.168.1.5:8444"\ntx_api_key = "sk-real-looking"\n'
        )
        code, out = self.runs()
        self.assertEqual(code, 2)
        self.assertIn("tx_api_key", out)
        self.assertNotIn("release_url,", out)


class CountingFakeStep(test_devrun.Harness):
    LIST = "01:00:00 request role=api method=GET path=/repos/microNOTA/microNOTA/releases range=- status=200 ms=4 per_page=10 page=1 count=5\n"
    FILE = "01:00:09 request role=files method=GET path=/files/microNOTA/microNOTA/v0.2.0/FIRMWARE.BIN range=bytes=0- status=206 ms=900\n"
    STEP = '[[step]]\nkind = "fake"\nlog = "release"\n%s\nwithin = %d\nhint = "The look did not come."\n\n[[step]]\nkind = "note"'

    def text(self, body, within=4):
        return BASE.replace("updater = true\n", "").replace(
            '[[step]]\nkind = "note"', self.STEP % (body, within)
        )

    def hooks(self, written, late=None):
        stubs = self.stubs

        def start(rf, repo, run_dir, log):
            os.makedirs(os.path.join(run_dir, "fakes"), exist_ok=True)
            path = os.path.join(run_dir, "fakes", "release.log")
            support.write(path, written)
            if late:

                def more(count):
                    if count == late[0]:
                        with open(path, "a") as fh:
                            fh.write(late[1])

                stubs.on_sleep = more
            return types.SimpleNamespace(stop=lambda: None)

        return {"fakes": types.SimpleNamespace(start=start)}

    def config(self):
        support.write(
            os.path.join(self.repo, D.FAKE_CONFIG),
            'tx_service_url = "https://192.168.1.5:8443"\nrelease_url = "https://192.168.1.5:8444"\n',
        )

    def go_with(self, body, written, **kw):
        self.config()
        late = kw.pop("late", None)
        return self.go(text=self.text(body, **kw), hooks=self.hooks(written, late))

    def test_a_request_of_the_stand_in_is_seen_in_its_own_log(self):
        code, out = self.go_with(
            'expect = ["GET /repos/microNOTA/microNOTA/releases 200"]', self.LIST
        )
        self.assertNotIn("log has", out)
        self.assertIn(
            "saw GET /repos/microNOTA/microNOTA/releases 200", self.log_text()
        )

    def test_the_lan_fakes_log_is_not_the_stand_ins(self):
        code, out = self.go_with(
            'expect = ["POST /v1/responses 200"]', self.LIST, within=2
        )
        self.assertEqual(code, 1)
        self.assertIn("the release stand-in's log has no POST /v1/responses 200", out)
        self.assertIn("The look did not come.", out)

    def test_exactly_one_look_holds_and_a_second_one_fails(self):
        exactly = 'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x1"]'
        code, out = self.go_with(exactly, self.LIST, within=0)
        self.assertNotIn("log has", out)
        code, out = self.go_with(
            exactly, self.LIST + self.LIST.replace("01:00:00", "01:00:30"), within=0
        )
        self.assertEqual(code, 1)
        self.assertIn(
            "GET /repos/microNOTA/microNOTA/releases 200 2 time(s), not 1", out
        )

    def test_no_look_at_all_fails_exactly_one_and_exactly_zero_passes(self):
        code, out = self.go_with(
            'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x1"]', "", within=0
        )
        self.assertIn("0 time(s), not 1", out)
        self.stubs.out.clear()
        code, out = self.go_with(
            'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x0"]', "", within=0
        )
        self.assertNotIn("log has", out)

    def test_a_count_that_is_reached_late_is_waited_for(self):
        self.go_with(
            'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x1"]',
            "",
            within=6,
            late=(2, self.LIST),
        )
        self.assertRegex(self.log_text(), r"saw .* after 4 s")

    def test_a_request_with_a_status_or_a_path_of_its_own_counts_separately(self):
        written = self.LIST.replace("status=200", "status=403") + self.FILE
        code, out = self.go_with(
            'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x1"]',
            written,
            within=0,
        )
        self.assertIn("0 time(s), not 1", out)

    def test_the_runbook_says_which_log_and_how_often(self):
        self.config()
        code, out = self.go(
            "--dry-run",
            text=self.text(
                'exactly = ["GET /repos/microNOTA/microNOTA/releases 200 x1"]'
            ),
        )
        self.assertIn(
            "in the release stand-in's log for GET /repos/microNOTA/microNOTA/releases 200 exactly 1 time(s)",
            out,
        )


class TheLineChecks(test_devrun.Harness):
    CONSOLE = (
        "2026-11-19T10:00:00.100+01:00  I (1200) fw: dev-console: an image check trusts 3 key digests\n"
        "2026-11-19T10:00:00.900+01:00  imagecheck selftest ok good (210 ms)\n"
        "2026-11-19T10:00:01.000+01:00  imagecheck selftest ok flipped (190 ms)\n"
        "2026-11-19T10:00:01.100+01:00  \x1b[0;32mI (3412) update: look ended (Offered), stack never below 6112 B free\x1b[0m\n"
    )

    def ctx(self, lines, console=None, release=None):
        run = os.path.join(self.root, "run")
        os.makedirs(os.path.join(run, "fakes"), exist_ok=True)
        if console is not None:
            support.write(os.path.join(run, "console.txt"), console)
        if release is not None:
            support.write(os.path.join(run, "fakes", "release.log"), release)
        text = BASE + "".join("\n[[line]]\n" + body for body in lines)
        rf = RF.load(support.write(os.path.join(self.root, "r.toml"), text))
        failures = []
        ctx = types.SimpleNamespace(
            rf=rf,
            run_dir=run,
            fail=failures.append,
            failures=failures,
            log=lambda *a: None,
        )
        return ctx

    def table(self, ctx):
        D.run_line_checks(ctx)
        with open(os.path.join(ctx.run_dir, "checks.md")) as fh:
            return fh.read()

    def test_matching_lines_are_counted_and_numbers_kept_to_their_limit(self):
        ctx = self.ctx(
            [
                'name = "digests"\npattern = "an image check trusts 3 key digests"\nmax = 1\n',
                'name = "selftest-ms"\npattern = "selftest ok \\\\S+ \\\\((\\\\d+) ms\\\\)"\nmin = 2\nmax = 6\nop = "<="\nlimit = 500\n',
                'name = "look-stack"\npattern = "look ended \\\\(\\\\w+\\\\), stack never below (\\\\d+) B"\nop = ">="\nlimit = 4096\n',
            ],
            console=self.CONSOLE,
        )
        text = self.table(ctx)
        self.assertEqual(ctx.failures, [])
        self.assertIn("| digests | console | 1 | - | PASS |", text)
        self.assertIn("| selftest-ms | console | 2 | 210, 190 | PASS |", text)
        self.assertIn("| look-stack | console | 1 | 6112 | PASS |", text)

    def test_a_missing_line_fails_and_the_zero_minimum_allows_it(self):
        ctx = self.ctx(['name = "never"\npattern = "FAIL"\n'], console=self.CONSOLE)
        self.assertIn("**FAIL** 0 line(s), wanted 1", self.table(ctx))
        self.assertEqual(len(ctx.failures), 1)
        ctx = self.ctx(
            ['name = "no-fail"\npattern = "FAIL"\nmin = 0\nmax = 0\n'],
            console=self.CONSOLE,
        )
        self.assertIn("| no-fail | console | 0 | - | PASS |", self.table(ctx))
        self.assertEqual(ctx.failures, [])

    def test_too_many_lines_and_a_number_over_the_limit_fail(self):
        ctx = self.ctx(
            [
                'name = "once"\npattern = "selftest ok"\nmax = 1\n',
                'name = "fast"\npattern = "selftest ok \\\\S+ \\\\((\\\\d+) ms\\\\)"\nop = "<"\nlimit = 200\n',
            ],
            console=self.CONSOLE,
        )
        text = self.table(ctx)
        self.assertIn("2 line(s), wanted 1", text)
        self.assertIn("210 is not < 200", text)
        self.assertEqual(len(ctx.failures), 2)

    def test_the_console_time_is_not_part_of_a_line(self):
        ctx = self.ctx(
            ['name = "t"\npattern = "^2026"\nmin = 0\nmax = 0\n'], console=self.CONSOLE
        )
        self.table(ctx)
        self.assertEqual(ctx.failures, [])

    def test_colour_codes_do_not_hide_a_line(self):
        ctx = self.ctx(
            ['name = "c"\npattern = "^I \\\\(3412\\\\) update: look ended"\n'],
            console=self.CONSOLE,
        )
        self.table(ctx)
        self.assertEqual(ctx.failures, [])

    def test_a_fakes_log_is_a_source(self):
        release = "10:00:00 request role=api method=GET path=/repos/o/r/releases range=- status=200 ms=412\n"
        ctx = self.ctx(
            [
                'name = "list-ms"\nsource = "release"\npattern = "releases range=- status=200 ms=(\\\\d+)"\nop = "<="\nlimit = 3000\n'
            ],
            release=release,
        )
        self.assertIn("| list-ms | release | 1 | 412 | PASS |", self.table(ctx))

    def test_the_cards_copied_files_are_a_source_with_their_sizes_and_small_texts(self):
        run = os.path.join(self.root, "run")
        support.write(os.path.join(run, "card", "NOTA", "UPD", "OLD.BIN"), "x" * 10)
        support.write(os.path.join(run, "card", "NOTA", "UPD", "PLAN.TXT"), "done\n")
        support.write(os.path.join(run, "card", "NOTA", "TELEM.TXT"), "T,1\n")
        ctx = self.ctx(
            [
                'name = "old-kept"\nsource = "card"\npattern = "^NOTA/UPD/OLD\\\\.BIN (\\\\d+)$"\nop = ">="\nlimit = 10\n',
                'name = "new-gone"\nsource = "card"\npattern = "NOTA/UPD/NEW\\\\.(BIN|TMP)"\nmin = 0\nmax = 0\n',
                'name = "plan-done"\nsource = "card"\npattern = "^NOTA/UPD/PLAN\\\\.TXT: done$"\n',
            ],
            console=self.CONSOLE,
        )
        text = self.table(ctx)
        self.assertEqual(ctx.failures, [])
        self.assertIn("| old-kept | card | 1 | 10 | PASS |", text)
        self.assertIn("| new-gone | card | 0 | - | PASS |", text)
        support.write(os.path.join(run, "card", "NOTA", "UPD", "NEW.BIN"), "y")
        ctx = self.ctx(
            [
                'name = "new-gone"\nsource = "card"\npattern = "NOTA/UPD/NEW\\\\.(BIN|TMP)"\nmin = 0\nmax = 0\n'
            ]
        )
        self.assertIn("**FAIL** 1 line(s)", self.table(ctx))

    def test_a_big_text_file_gives_its_size_only(self):
        run = os.path.join(self.root, "run")
        support.write(os.path.join(run, "card", "BIG.TXT"), "line\n" * 2000)
        lines = D.card_lines(run)
        self.assertEqual(lines, ["BIG.TXT 10000"])
        self.assertIsNone(D.card_lines(os.path.join(self.root, "no-run")))

    def test_no_log_at_all_is_a_failure_not_a_pass(self):
        ctx = self.ctx(['name = "x"\npattern = "y"\nmin = 0\n'])
        self.assertIn("no data", self.table(ctx))
        self.assertEqual(len(ctx.failures), 1)

    def test_a_group_that_is_no_number_fails(self):
        ctx = self.ctx(
            ['name = "n"\npattern = "selftest ok (\\\\w+) "\nop = "<="\nlimit = 3\n'],
            console=self.CONSOLE,
        )
        self.table(ctx)
        self.assertTrue(any("no number" in f for f in ctx.failures))

    def test_a_run_without_line_checks_writes_nothing(self):
        ctx = self.ctx([], console=self.CONSOLE)
        D.run_line_checks(ctx)
        self.assertFalse(os.path.exists(os.path.join(ctx.run_dir, "checks.md")))

    def test_the_verdict_of_a_whole_run_follows_the_line_checks(self):
        stubs = self.stubs
        stubs.answers = []
        console = types.SimpleNamespace(
            start=lambda run_dir, log: (
                support.write(
                    os.path.join(run_dir, "console.txt"), TheLineChecks.CONSOLE
                )
                and types.SimpleNamespace(stop=lambda: None)
            )
        )
        text = support.RUNFILE.replace(
            "[[check]]",
            '[[line]]\nname = "digests"\npattern = "trusts 3 key digests"\n\n[[check]]',
        )
        self.go(text=text, hooks={"console": console})
        (name,) = self.run_dirs()
        with open(os.path.join(self.out_root, name, "checks.md")) as fh:
            self.assertIn("| digests | console | 1 | - | PASS |", fh.read())
        text = text.replace("trusts 3 key digests", "trusts 4 key digests")
        self.go(text=text, hooks={"console": console})
        code, out = self.go(text=text, hooks={"console": console})
        self.assertEqual(code, 1)
        self.assertIn("line check digests: 0 line(s), wanted 1", out)


if __name__ == "__main__":
    unittest.main()


class TheSignedAFlash(unittest.TestCase):
    """`write-bin` only for A's signed image over app0 (the user's yes of 2026-11-19)."""

    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = support.make_repo(os.path.join(self.root, "repo"))
        self.run = os.path.join(self.root, "run-0001")
        for name in ("firmware.elf", "updater.elf", "bootloader.bin", "firmware.signed.bin"):
            support.write(os.path.join(self.run, name), name)
        self.calls = []

    def write(self, **kw):
        return FL.write_command(self.run, repo=self.repo, **kw)

    def refuses(self, argv):
        with self.assertRaises(FL.FlashRefused, msg=argv):
            FL.check_write_command(argv, self.run, self.repo)

    def runner(self, rc_for=None):
        board = support.Stubs(self.repo)

        def run(argv, cwd=None, check=False):
            self.calls.append(list(argv))
            if argv[1] == "read-flash":
                return board.flash_runner(argv, cwd, check)
            key = "write" if argv[1] == "write-bin" else argv[argv.index("--target-app-partition") + 1]
            return types.SimpleNamespace(returncode=(rc_for or {}).get(key, 0))

        return run

    def test_the_command_is_write_bin_of_the_signed_image_at_the_app0_offset(self):
        self.assertEqual(
            self.write(),
            ["espflash", "write-bin", "--port", "/dev/ttyACM0", "--skip-update-check", "0x30000",
             os.path.join(self.run, "firmware.signed.bin")],
        )  # fmt: skip

    def test_the_offset_is_the_tracked_tables_app0_row(self):
        self.assertEqual(FL.app0_row(self.repo), (0x30000, 6 * 1024 * 1024))
        support.write(
            os.path.join(self.repo, "partitions.csv"),
            "nvs, data, nvs, 0x11000, 0x10000\napp0, app, ota_0, 0x40000, 0x6C0000\n",
        )
        self.assertEqual(self.write()[5], "0x40000")
        self.assertEqual(FL.app0_row(self.repo)[1], 0x6C0000)
        support.write(os.path.join(self.repo, "partitions.csv"), "nvs, data, nvs, 0x11000, 0x10000\n")
        with self.assertRaises(FL.FlashRefused):
            self.write()

    def test_no_other_region_is_ever_written(self):
        for offset in (0x0, 0x8000, 0x10000, 0x11000, 0x21000, 0x23000, 0x6F0000, 0x7F0000, 0x2F000, 0x30001):
            with self.assertRaises(FL.FlashRefused, msg=hex(offset)):
                self.write(offset=offset)

    def test_only_the_signed_image_of_the_run_folder(self):
        outside = support.write(os.path.join(self.root, "firmware.signed.bin"), "x")
        link_dir = os.path.join(self.run, "sub")
        os.symlink(os.path.dirname(support.write(os.path.join(self.root, "evil", "firmware.signed.bin"), "x")), link_dir)
        for image in (
            outside,
            os.path.join(self.run, "firmware.elf"),
            os.path.join(self.run, "updater.elf"),
            os.path.join(self.run, "bootloader.bin"),
            os.path.join(self.run, "..", "firmware.signed.bin"),
            os.path.join(link_dir, "firmware.signed.bin"),
            self.run,
            "/dev/ttyACM0",
        ):
            with self.assertRaises(FL.FlashRefused, msg=image):
                self.write(image=image)

    def test_the_port_the_shape_and_the_words(self):
        good = self.write()
        for port in ("/dev/ttyUSB0", "/dev/ttyACM1", ""):
            with self.assertRaises(FL.FlashRefused):
                self.write(port=port)
        self.refuses(good + ["--partition-table", "partitions.csv"])
        self.refuses(good[:-1])
        self.refuses(good[:4] + good[5:])
        self.refuses([good[0], "write", *good[2:]])
        self.refuses(good[:2] + ["--port", "/dev/ttyACM0", "--no-verify", "0x30000", good[-1]])
        self.refuses(good[:1] + ["erase-flash"] + good[2:])
        self.refuses(good[:4] + ["--erase-parts", good[5], good[6]])
        self.refuses(good[:6] + [good[6] + "-write-bin"])
        self.refuses(["write-bin"] + good)

    def test_the_flash_command_still_refuses_write_bin_anywhere(self):
        argv = FL.flash_command(self.run, repo=self.repo)
        with self.assertRaises(FL.FlashRefused):
            FL.check_command(argv[:1] + ["write-bin"] + argv[2:], self.run, self.repo)
        with self.assertRaises(FL.FlashRefused):
            FL.check_command(self.write(), self.run, self.repo)

    def test_b_then_a_then_the_signed_image_with_one_guard_read(self):
        a = FL.flash_command(self.run, repo=self.repo)
        b = FL.flash_command(self.run, repo=self.repo, slot="updater")
        rc = FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner(), updater_argv=b, signed_argv=self.write())
        self.assertEqual(rc, 0)
        self.assertEqual(
            [c[1] for c in self.calls], ["read-flash", "flash", "flash", "write-bin"]
        )
        slots = [c[c.index("--target-app-partition") + 1] for c in self.calls if c[1] == "flash"]
        self.assertEqual(slots, ["updater", "app0"])

    def test_a_failed_flash_of_a_writes_nothing(self):
        a = FL.flash_command(self.run, repo=self.repo)
        rc = FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner({"app0": 4}), signed_argv=self.write())
        self.assertEqual(rc, 4)
        self.assertNotIn("write-bin", [c[1] for c in self.calls])

    def test_a_failed_write_is_the_runs_exit_code(self):
        a = FL.flash_command(self.run, repo=self.repo)
        rc = FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner({"write": 7}), signed_argv=self.write())
        self.assertEqual(rc, 7)

    def test_a_missing_or_oversized_image_is_refused_before_the_board_is_read(self):
        a = FL.flash_command(self.run, repo=self.repo)
        argv = self.write()
        support.write(argv[-1], "x" * (6 * 1024 * 1024 + 1))
        with self.assertRaises(FL.FlashRefused):
            FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner(), signed_argv=argv)
        os.remove(argv[-1])
        with self.assertRaises(FL.FlashRefused):
            FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner(), signed_argv=argv)
        self.assertEqual(self.calls, [])

    def test_the_image_that_fits_exactly_is_written(self):
        a = FL.flash_command(self.run, repo=self.repo)
        argv = self.write()
        support.write(argv[-1], "x" * (6 * 1024 * 1024))
        self.assertEqual(FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner(), signed_argv=argv), 0)

    def test_a_run_without_the_signed_image_writes_nothing_with_write_bin(self):
        a = FL.flash_command(self.run, repo=self.repo)
        FL.run_flash(a, self.run, self.repo, lambda k, t: None, self.runner())
        self.assertNotIn("write-bin", [c[1] for c in self.calls])


class SigningInTheRun(test_devrun.Harness):
    TEXT = BASE.replace('lan = { boardset = "f8reg", args = ["--port", "8443"] }\nrelease = { set = "m2", args = [] }\n', "").replace(
        "[fakes]\n", ""
    ).replace('features = ["fieldlog", "fake-service", "dev-prefill"]', 'features = ["fieldlog"]').replace(
        "updater = true", "updater = true\nsign_app = true"
    )

    def setUp(self):
        super().setUp()
        support.write(os.path.join(self.repo, "firmware", "Cargo.toml"), CARGO_B)
        support.sh(self.repo, "git", "add", ".")
        support.sh(self.repo, "git", "commit", "-q", "-m", "b")
        support.write(os.path.join(self.repo, D.SIGNING_KEY), "KEY")  # git-ignored in the real tree: untracked here
        self.signed = []

    def signer(self, ok=True):
        def sign(repo, run_dir, log, env):
            self.signed.append(run_dir)
            if ok:
                support.write(os.path.join(run_dir, "firmware.signed.bin"), "SIGNED")
            return ok

        return sign

    def go_signed(self, ok=True, text=None):
        return self.go(text=text or self.TEXT, signer=self.signer(ok))

    def test_the_run_file_key_loads(self):
        rf = load(self.root, self.TEXT)
        self.assertTrue(rf.sign_app)
        for bad in ('bin = "spike_x"', 'image = "field"'):
            self.assertIn("sign_app", refusal(self.root, self.TEXT.replace("sign_app = true", f"sign_app = true\n{bad}")))
        self.assertIn("true or false", refusal(self.root, self.TEXT.replace("sign_app = true", 'sign_app = "yes"')))

    def test_a_run_signs_after_a_builds_and_writes_after_the_flash_of_a(self):
        self.go_signed()
        self.assertEqual(len(self.signed), 1)
        kinds = [f["argv"][1] for f in self.stubs.flashes]
        self.assertEqual(kinds, ["flash", "flash", "write-bin"])
        last = self.stubs.flashes[-1]["argv"]
        (name,) = self.run_dirs()
        self.assertEqual(last[-1], os.path.join(self.out_root, name, "firmware.signed.bin"))
        self.assertEqual(last[5], "0x30000")

    def test_a_signer_that_fails_stops_the_run_before_the_flash(self):
        code, out = self.go_signed(ok=False)
        self.assertEqual(code, 1)
        self.assertEqual(self.stubs.flashes, [])
        self.assertIn("the build failed", out)

    def test_without_the_key_the_run_is_refused_before_a_build(self):
        os.remove(os.path.join(self.repo, D.SIGNING_KEY))
        code, out = self.go_signed()
        self.assertEqual(code, 2)
        self.assertIn("development signing key", out)
        self.assertEqual(self.stubs.builds, [])

    def test_the_dry_run_shows_the_write_and_why(self):
        code, out = self.go("--dry-run", text=self.TEXT)
        self.assertEqual(code, 0, out)
        self.assertRegex(out, r"write:  espflash write-bin --port /dev/ttyACM0 --skip-update-check 0x30000 .*firmware\.signed\.bin")
        self.assertIn("pad and sign it with the development key", out)
        self.assertEqual(self.stubs.builds, [])
        self.assertEqual(self.stubs.flashes, [])

    def test_a_run_without_sign_app_never_signs_or_writes(self):
        self.go_signed(text=self.TEXT.replace("sign_app = true\n", ""))
        self.assertEqual(self.signed, [])
        self.assertNotIn("write-bin", [f["argv"][1] for f in self.stubs.flashes])
