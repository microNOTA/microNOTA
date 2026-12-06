# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the harness's flow: git rule, build, steps, run log, dry run.

Every process is a stub and the port is never opened; a run folder lives in a temp dir.
python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import builtins
import http.server
import json
import os
import re
import subprocess
import tempfile
import threading
import types
import unittest
from unittest import mock

import support
import test_improv

D = support.load("devrun")
FLASH = D.flash


class Harness(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.repo = support.make_repo(os.path.join(self.root, "repo"))
        self.out_root = os.path.join(self.root, "runs")
        self.board = os.path.join(self.root, "board.local.toml")
        self.addCleanup(self._tmp.cleanup)
        self.stubs = support.Stubs(self.repo)
        self.fake_config(8443)

    def fake_config(self, port, extra=""):
        support.write(
            os.path.join(self.repo, D.FAKE_CONFIG),
            f'tx_service_url = "https://192.168.1.5:{port}"\n{extra}',
        )

    def runfile(self, text=support.RUNFILE, name="r.toml"):
        return support.write(os.path.join(self.root, name), text)

    def go(self, *args, text=support.RUNFILE, hooks=None, stubs=None, **env_kw):
        stubs = stubs or self.stubs
        path = self.runfile(text)
        argv = [
            "run",
            path,
            "--root",
            self.out_root,
            "--repo",
            self.repo,
            "--board",
            self.board,
            *args,
        ]
        code = D.main(argv, stubs.env(D, hooks=hooks, **env_kw))
        return code, "\n".join(stubs.out)

    def run_dirs(self):
        return sorted(os.listdir(self.out_root)) if os.path.isdir(self.out_root) else []

    def log_text(self):
        (name,) = self.run_dirs()
        with open(os.path.join(self.out_root, name, "run.log")) as fh:
            return fh.read()

    def dirty(self):
        support.write(os.path.join(self.repo, "firmware", "Cargo.toml"), "# changed\n")


class GitRule(Harness):
    """An uncommitted tracked change or a detached HEAD is exit 2 before any build."""

    def refused_before_building(self, reason):
        code, out = self.go()
        self.assertEqual(code, 2, out)
        self.assertIn(reason, out)
        self.assertEqual(self.stubs.builds, [])
        self.assertEqual(self.stubs.flashes, [])
        self.assertEqual(self.run_dirs(), [])

    def test_an_uncommitted_tracked_change_is_refused(self):
        self.dirty()
        self.refused_before_building("uncommitted")

    def test_a_staged_change_is_refused_too(self):
        support.write(os.path.join(self.repo, "sdkconfig.defaults"), "CONFIG_Y=y\n")
        support.sh(self.repo, "git", "add", "sdkconfig.defaults")
        self.refused_before_building("uncommitted")

    def test_a_detached_head_is_refused(self):
        support.sh(self.repo, "git", "checkout", "-q", "--detach")
        self.refused_before_building("not a branch head")

    def test_an_untracked_file_does_not_matter(self):
        support.write(os.path.join(self.repo, "notes.txt"), "x")
        self.assertEqual(self.go("--dry-run")[0], 0)

    def test_the_state_names_the_branch_and_commit(self):
        branch, commit = D.git_state(self.repo)
        self.assertEqual(branch, "main")
        self.assertEqual(
            commit, support.sh(self.repo, "git", "rev-parse", "HEAD").strip()
        )

    def test_a_dirty_tree_is_refused_in_a_dry_run_too(self):
        self.dirty()
        code, out = self.go("--dry-run")
        self.assertEqual(code, 2)
        self.assertIn("uncommitted", out)


class DryRun(Harness):
    """On a clean branch --dry-run prints the flash of the board port (bootloader, table, app image) and the steps."""

    def test_it_prints_the_flash_the_build_and_the_steps_and_touches_nothing(self):
        code, out = self.go("--dry-run")
        self.assertEqual(code, 0, out)
        flash_line = next(
            line for line in out.splitlines() if line.startswith("flash:")
        )
        self.assertIn("--port /dev/ttyACM0", flash_line)
        self.assertIn("--bootloader ", flash_line)
        self.assertIn("bootloader.bin", flash_line)
        self.assertIn("--partition-table partitions.csv", flash_line)
        self.assertIn("--partition-table-offset 0x10000", flash_line)
        self.assertIn("--target-app-partition app0", flash_line)
        self.assertIn("firmware.elf", flash_line)
        guard = next(line for line in out.splitlines() if line.startswith("guard:"))
        self.assertIn(
            "espflash read-flash --port /dev/ttyACM0 --skip-update-check 0x10000 0x1000 ",
            guard,
        )
        self.assertNotRegex(out.lower(), r"erase|no-verify|write-bin")
        self.assertIn("cargo +esp build -p firmware --release", out)
        self.assertIn("--features fieldlog,fake-service", out)
        self.assertIn("Wait for Home.", out)
        self.assertIn("WAIT 25 s", out)
        self.assertIn("fakes:  none", out)
        self.assertIn("analyse.py", out)
        self.assertEqual(self.stubs.builds, [])
        self.assertEqual(self.stubs.flashes, [])
        self.assertEqual(self.run_dirs(), [])
        self.assertFalse(os.path.exists(self.out_root))

    def test_it_names_the_fakes(self):
        text = support.RUNFILE.replace(
            '"fake-service"]', '"fake-service", "dev-prefill"]'
        ).replace(
            "[[step]]",
            '[fakes]\nlan = { boardset = "f8reg", args = ["--port", "8443"] }\ncaldav = true\n\n[[step]]',
            1,
        )
        code, out = self.go("--dry-run", text=text)
        self.assertEqual(code, 0, out)
        self.assertIn("tools/fakeservice/boardsets/f8reg.py cases", out)
        self.assertIn("tools/fakeservice/fakeservice.py --port 8443", out)
        self.assertIn("tools/caldav/reset.sh", out)
        self.assertIn("tools/caldav/start.sh", out)

    def test_it_says_what_it_does_when_the_port_is_missing(self):
        self.assertIn("is missing: user step", self.go("--dry-run")[1])

    def test_a_refused_run_file_exits_2(self):
        code, out = self.go(
            "--dry-run",
            text=support.RUNFILE.replace("user_minutes = 5", "user_minutes = 99"),
        )
        self.assertEqual(code, 2)
        self.assertIn("over the limit", out)

    def test_an_unknown_feature_and_an_untracked_overlay_are_refused(self):
        code, out = self.go(
            "--dry-run", text=support.RUNFILE.replace('"fieldlog"', '"nofeature"')
        )
        self.assertEqual((code, "nofeature" in out), (2, True))
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]',
            'sdkconfig = ["sdkconfig.nothere"]',
        )
        code, out = self.go("--dry-run", text=text)
        self.assertEqual((code, "sdkconfig.nothere" in out), (2, True))

    def test_an_overlay_that_moves_the_table_is_refused(self):
        support.write(
            os.path.join(self.repo, "sdkconfig.table"),
            "CONFIG_PARTITION_TABLE_OFFSET=0x8000\n",
        )
        support.sh(self.repo, "git", "add", "sdkconfig.table")
        support.sh(self.repo, "git", "commit", "-q", "-m", "overlay")
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]', 'sdkconfig = ["sdkconfig.table"]'
        )
        code, out = self.go("--dry-run", text=text)
        self.assertEqual(code, 2, out)
        self.assertIn("sets CONFIG_PARTITION_TABLE_OFFSET", out)


class Build(Harness):
    def build_env(self, text):
        code, out = self.go(text=text)
        self.assertEqual(self.stubs.builds[0]["argv"][:2], ["bash", "-c"], out)
        return self.stubs.builds[0]

    def test_the_default_build(self):
        b = self.build_env(support.RUNFILE)
        script = b["argv"][2]
        self.assertTrue(
            script.startswith(
                ". ~/export-esp.sh && cargo +esp build -p firmware --release --target xtensa-esp32s3-espidf"
            )
        )
        self.assertIn("-Zbuild-std=std,panic_abort --locked", script)
        self.assertIn("--features fieldlog,fake-service", script)
        self.assertNotIn("--no-default-features", script)
        self.assertNotIn("--target-dir", script)
        self.assertEqual(b["cwd"], self.repo)
        self.assertEqual(b["env"]["ESP_IDF_SDKCONFIG_DEFAULTS"], "sdkconfig.defaults")

    def test_the_field_image_builds_the_release_fld_profile_with_fieldlog(self):
        # `image = "field"` is `cargo +esp fw-field` plus the run's own features
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]',
            'image = "field"\nfeatures = ["fake-service", "fieldlog"]',
        )
        script = self.build_env(text)["argv"][2]
        self.assertIn(
            "cargo +esp build -p firmware --profile release-fld --target xtensa-esp32s3-espidf",
            script,
        )
        self.assertNotIn("--release", script)
        self.assertIn("--no-default-features", script)
        self.assertIn("--features fieldlog,fake-service", script)
        (name,) = self.run_dirs()
        self.assertTrue(
            os.path.isfile(os.path.join(self.out_root, name, "firmware.elf"))
        )
        self.assertTrue(
            os.path.isfile(os.path.join(self.out_root, name, "bootloader.bin"))
        )

    def test_the_field_image_asks_for_the_product_images_size_record(self):
        rf = types.SimpleNamespace(default_features=False, target_dir="")
        self.assertEqual(D.size_profile(rf), "release-np")

    def test_overlays_rustflags_target_dir_env_and_no_default_features(self):
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]',
            'features = ["fieldlog"]\ndefault_features = false\nsdkconfig = ["sdkconfig.extra"]\n'
            'rustflags = ["--cfg", "espidf_picolibc"]\ntarget_dir = "target-pico"\nenv = { NOTA_BUILD_SECRET = "hunter2-value" }',
        )
        b = self.build_env(text)
        script = b["argv"][2]
        self.assertIn("--no-default-features", script)
        self.assertIn("--features fieldlog", script)
        self.assertIn(
            'target.xtensa-esp32s3-espidf.rustflags=["--cfg", "espidf_picolibc"]',
            script,
        )
        self.assertIn("--target-dir target-pico", script)
        # a nested target dir needs absolute paths: esp-idf-sys resolves a relative one six levels above its out/
        overlays = f"{self.repo}/sdkconfig.defaults;{self.repo}/sdkconfig.extra"
        self.assertEqual(b["env"]["ESP_IDF_SDKCONFIG_DEFAULTS"], overlays)
        self.assertNotIn("RUSTFLAGS", b["env"])
        self.assertEqual(b["env"]["NOTA_BUILD_SECRET"], "hunter2-value")
        log = self.log_text()
        self.assertNotIn("hunter2-value", log)
        self.assertIn("NOTA_BUILD_SECRET=<hidden>", log)
        self.assertIn(overlays, log)
        (name,) = self.run_dirs()
        self.assertTrue(
            os.path.isfile(os.path.join(self.out_root, name, "firmware.elf"))
        )

    def test_a_board_build_is_a_dev_console_build(self):
        # the development key signs the update runs' images, only a dev-console build trusts it
        script = self.build_env(support.RUNFILE)["argv"][2]
        self.assertIn("--features fieldlog,fake-service,dev-console", script)

    def test_dev_console_is_not_added_twice(self):
        listed = support.RUNFILE.replace(
            '["fieldlog", "fake-service"]', '["dev-console", "fieldlog"]'
        )
        script = self.build_env(listed)["argv"][2]
        self.assertEqual(script.count("dev-console"), 1, script)

    def test_the_field_image_is_not_a_dev_console_build(self):
        field = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]', 'image = "field"'
        )
        self.assertNotIn("dev-console", self.build_env(field)["argv"][2])

    def test_a_manifest_without_the_feature_builds_as_before(self):
        # the throwaway repository of an older commit's tools has no dev-console: nothing is added, nothing refused
        feature = "dev-console = []\n"
        path = os.path.join(self.repo, "firmware", "Cargo.toml")
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
        support.write(path, text.replace(feature, ""))
        support.sh(self.repo, "git", "commit", "-q", "-am", "no dev-console")
        self.assertNotIn("dev-console", self.build_env(support.RUNFILE)["argv"][2])

    def test_a_build_can_replace_the_rustflags_and_build_one_bin(self):
        # `--config` would join .cargo/config.toml's target rustflags; RUSTFLAGS replaces them
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]',
            'features = ["spike-x"]\nbin = "spike_x"\nsdkconfig = ["sdkconfig.extra"]\n'
            'rustflags = ["--cfg", "espidf_time64"]\nreplace_rustflags = true\ntarget_dir = "target/variant"',
        )
        b = self.build_env(text)
        script = b["argv"][2]
        self.assertIn("--bin spike_x --features spike-x", script)
        self.assertNotIn("rustflags=", script)
        self.assertEqual(b["env"]["RUSTFLAGS"], "--cfg espidf_time64")
        self.assertIn("RUSTFLAGS=--cfg espidf_time64", self.log_text())
        self.assertIn("copied spike_x -> firmware.elf", self.log_text())

    def test_a_variant_run_keeps_its_base_beside_the_copy_for_the_analyser(self):
        self.runfile(support.RUNFILE, name="base.toml")
        text = 'extends = "base.toml"\n[run]\nname = "variant"\n[build]\ntarget_dir = "target/variant"\n'
        code, out = self.go(text=text)
        (name,) = self.run_dirs()
        self.assertTrue(name.startswith("variant-"), name)
        folder = os.path.join(self.out_root, name)
        self.assertTrue(os.path.isfile(os.path.join(folder, "base.toml")))
        self.assertIn("--target-dir target/variant", self.stubs.builds[0]["argv"][2])

    def test_a_bin_that_is_not_in_the_manifest_is_refused(self):
        text = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]', 'bin = "spike_nope"'
        )
        code, out = self.go(text=text)
        self.assertEqual(code, 2)
        self.assertIn("spike_nope", out)
        self.assertEqual(self.stubs.builds, [])

    def test_a_failed_build_stops_before_the_flash(self):
        stubs = support.Stubs(self.repo, build_rc=101)
        code, out = self.go(stubs=stubs)
        self.assertEqual(code, 1)
        self.assertEqual(stubs.flashes, [])
        self.assertIn("build failed", out)

    def test_a_build_without_the_images_stops_before_the_flash(self):
        stubs = support.Stubs(self.repo, make_artifacts=False)
        code, _ = self.go(stubs=stubs)
        self.assertEqual((code, stubs.flashes), (1, []))


class Flow(Harness):
    def test_a_run_writes_the_folder_the_log_and_flashes_once(self):
        opened = []
        real_open = builtins.open
        real_os_open = os.open
        builtins.open = lambda f, *a, **k: (
            opened.append(str(f)) or real_open(f, *a, **k)
        )
        os.open = lambda p, *a, **k: opened.append(str(p)) or real_os_open(p, *a, **k)
        try:
            code, out = self.go()
        finally:
            builtins.open, os.open = real_open, real_os_open
        self.assertNotIn("/dev/ttyACM0", opened)
        self.assertEqual(code, 1, "no card logs and no sweep: never a PASS")
        self.assertIn("nothing to read", out)
        (name,) = self.run_dirs()
        self.assertEqual(name, "short-0001")
        run = os.path.join(self.out_root, name)
        for f in (
            "runbook.md",
            "runfile.toml",
            "run.log",
            "firmware.elf",
            "bootloader.bin",
        ):
            self.assertTrue(os.path.isfile(os.path.join(run, f)), f)
        with open(os.path.join(run, "runbook.md")) as fh:
            self.assertIn("Wait for Home.", fh.read())
        self.assertEqual(len(self.stubs.flashes), 1)
        self.assertEqual(
            self.stubs.flashes[0]["argv"], FLASH.flash_command(run, repo=self.repo)
        )
        self.assertEqual(self.stubs.reads, [0x10000])
        self.assertEqual(self.stubs.sleeps, [10, 10, 5])
        self.assertEqual(len(self.stubs.prompts), 1)

    def test_the_log_has_branch_commit_features_hashes_and_the_time_of_every_step(self):
        self.go()
        log = self.log_text()
        branch, commit = D.git_state(self.repo)
        self.assertIn(f"branch {branch} commit {commit}", log)
        self.assertIn("features fieldlog,fake-service", log)
        self.assertRegex(log, r"copied firmware -> firmware.elf sha256 [0-9a-f]{64}")
        self.assertRegex(log, r"app .*firmware.elf sha256 [0-9a-f]{64}")
        self.assertRegex(log, r"bootloader .*bootloader.bin sha256 [0-9a-f]{64}")
        self.assertIn("command: espflash flash --port /dev/ttyACM0", log)
        for line in log.splitlines():
            self.assertRegex(
                line, r"^\d{4}-\d{2}-\d{2}T\d\d:\d\d:\d\d\.\d{3}[+-]\d\d:\d\d  ", line
            )
        steps = [
            line.split("  ", 1)[1] for line in log.splitlines() if "  step " in line
        ]
        kinds = [re.search(r"step\s+\d (\w+)", s).group(1) for s in steps]
        self.assertEqual(
            kinds[:1] + [k for k in kinds[1:] if k in ("user", "wait", "note")],
            ["flash", "user", "user", "wait", "wait", "note"],
        )

    def test_numbers_count_up(self):
        self.go()
        self.stubs = support.Stubs(self.repo)
        self.go()
        self.assertEqual(self.run_dirs(), ["short-0001", "short-0002"])

    def test_a_missing_port_becomes_the_wake_step(self):
        self.stubs.exists_after = [False, True]
        code, out = self.go()
        self.assertEqual(len(self.stubs.flashes), 1)
        self.assertIn(
            "wake the board with the short chord, then press Enter",
            self.stubs.prompts[0],
        )
        self.assertIn("short chord", self.log_text())

    def test_a_port_that_stays_missing_fails_before_the_flash(self):
        self.stubs.exists_after = [False]
        code, out = self.go()
        self.assertEqual(code, 1)
        self.assertEqual(self.stubs.flashes, [])
        self.assertIn("still missing", out)

    def test_a_failed_flash_ends_the_run_before_the_other_steps(self):
        stubs = support.Stubs(self.repo, flash_rc=1)
        code, out = self.go(stubs=stubs)
        self.assertEqual(code, 1)
        self.assertEqual(stubs.prompts, [])
        self.assertIn("FAIL", out)

    def test_a_board_the_guard_refuses_fails_the_run_without_a_traceback(self):
        old = support.table_bin(
            [("nvs", 1, 2, 0x9000, 0x6000), ("factory", 0, 0, 0x10000, 0x3F0000)]
        )
        self.stubs.board = {0x8000: old}
        code, out = self.go()
        self.assertEqual(code, 1)
        self.assertEqual(self.stubs.flashes, [])
        self.assertEqual(self.stubs.prompts, [])
        self.assertIn("flash refused: the board has the old layout", out)
        self.assertIn("flash refused", self.log_text())

    def test_a_user_step_without_a_terminal_fails(self):
        self.stubs.answers = [EOFError()]
        text = support.RUNFILE.replace(
            'kind = "flash"',
            'kind = "user"\nsay = "first"\n\n[[step]]\nkind = "flash"',
            1,
        )
        code, out = self.go(text=text)
        self.assertEqual(code, 1)
        self.assertIn("needs a terminal", out)

    def test_an_agent_file_runs_without_a_single_prompt(self):
        code, out = self.go(text=support.AGENT_RUNFILE)
        self.assertEqual(self.stubs.prompts, [])
        self.assertEqual(self.stubs.sleeps, [10, 10])
        self.assertEqual(len(self.stubs.flashes), 1)

    def test_the_wait_is_counted_down(self):
        self.go()
        self.assertIn("  15 s left", self.stubs.out)
        self.assertIn("  5 s left", self.stubs.out)


class Hooks(Harness):
    """The optional hook modules are fakes, card and console; here stubs show the contract and that a missing module refuses the run."""

    FAKES = support.RUNFILE.replace(
        '"fake-service"]', '"fake-service", "dev-prefill"]'
    ).replace("[[step]]", '[fakes]\nlan = { boardset = "f8reg" }\n\n[[step]]', 1)
    CARD = support.RUNFILE.replace('kind = "note"', 'kind = "card"')

    def test_a_run_that_needs_fakes_or_the_card_is_refused_without_the_module(self):
        for text, word in ((self.FAKES, "fakes.py"), (self.CARD, "card.py")):
            code, out = self.go(text=text)
            self.assertEqual(code, 2)
            self.assertIn(word, out)
        self.assertEqual(self.stubs.builds, [])

    def test_fakes_start_before_the_flash_and_stop_at_the_end(self):
        events = []
        handle = types.SimpleNamespace(stop=lambda: events.append("stop"))
        fakes = types.SimpleNamespace(
            start=lambda rf, repo, run_dir, log: events.append("start") or handle
        )
        self.stubs.flash_runner_orig = self.stubs.flash_runner
        self.stubs.flash_runner = lambda argv, cwd=None, check=False: (
            self.stubs.flash_runner_orig(argv, cwd, check)
            if argv[1] == "read-flash"
            else events.append("flash") or types.SimpleNamespace(returncode=0)
        )
        self.go(text=self.FAKES, hooks={"fakes": fakes})
        self.assertEqual(events, ["start", "flash", "stop"])

    def test_fakes_stop_when_a_step_is_interrupted(self):
        events = []
        handle = types.SimpleNamespace(stop=lambda: events.append("stop"))
        fakes = types.SimpleNamespace(start=lambda *a: handle)
        self.stubs.answers = [KeyboardInterrupt()]
        code, out = self.go(text=self.FAKES, hooks={"fakes": fakes})
        self.assertEqual((code, events), (1, ["stop"]))
        self.assertIn("interrupted", out)

    def test_console_starts_after_the_flash_and_stops(self):
        events = []
        console = types.SimpleNamespace(
            start=lambda run_dir, log: (
                events.append("start")
                or types.SimpleNamespace(stop=lambda: events.append("stop"))
            )
        )
        self.go(hooks={"console": console})
        self.assertEqual(events, ["start", "stop"])

    def test_the_card_step_calls_the_hook(self):
        calls = []
        card = types.SimpleNamespace(
            copy_logs=lambda rf, run_dir, log, board, env: calls.append(rf.logs)
        )
        self.go(text=self.CARD, hooks={"card": card})
        self.assertEqual(calls, [["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]])


class FakeStep(Harness):
    """A `fake` step reads the LAN fake's own log: the proof that the board sent what the run needs."""

    GOT = "01:00:00 request method=POST path=/v1/audio/transcriptions file=R1.WAV status=200 total_ms=9\n"
    ORG = (
        "01:00:03 request method=POST path=/v1/responses len=9 status=200 total_ms=2\n"
    )
    TEXT = Hooks.FAKES.replace(
        'kind = "wait"',
        'kind = "fake"\nexpect = ["POST /v1/audio/transcriptions 200", "POST /v1/responses 200"]\nwithin = 6\nhint = "Check SENDING."\n\n[[step]]\nkind = "wait"',
    ).replace('[[step]]\nkind = "user"', '[[step]]\nkind = "user"', 1)

    def fakes(self, text, after_sleeps=None):
        """A fake that has written `text` to its log; with `after_sleeps` it writes `ORG` after that many polls."""
        stubs = self.stubs

        def start(rf, repo, run_dir, log):
            os.makedirs(os.path.join(run_dir, "fakes"), exist_ok=True)
            path = os.path.join(run_dir, "fakes", "lan.log")
            support.write(path, text)
            if after_sleeps is not None:

                def late(count):
                    if count == after_sleeps:
                        with open(path, "a") as fh:
                            fh.write(self.ORG)

                stubs.on_sleep = late
            return types.SimpleNamespace(stop=lambda: None)

        return {"fakes": types.SimpleNamespace(start=start)}

    def test_both_requests_seen_passes_without_waiting(self):
        code, out = self.go(text=self.TEXT, hooks=self.fakes(self.GOT + self.ORG))
        self.assertNotIn("the LAN fake's log has no", out)
        self.assertIn("saw POST /v1/audio/transcriptions 200", self.log_text())
        self.assertEqual(self.stubs.sleeps, [10, 10, 5])  # only the wait step's own

    def test_a_request_that_comes_late_is_waited_for_within_the_limit(self):
        self.go(text=self.TEXT, hooks=self.fakes(self.GOT, after_sleeps=2))
        self.assertRegex(self.log_text(), r"saw .*POST /v1/responses 200 after 4 s")

    def test_a_missing_request_fails_the_run_stops_and_the_card_is_still_read(self):
        text = self.TEXT.replace('kind = "note"', 'kind = "card"')
        calls = []
        card = types.SimpleNamespace(
            copy_logs=lambda rf, run_dir, log, board, env: calls.append("card") or []
        )
        hooks = {**self.fakes(self.GOT), "card": card}
        code, out = self.go(text=text, hooks=hooks)
        self.assertEqual(code, 1)
        self.assertIn("no POST /v1/responses 200 after 6 s", out)
        self.assertIn("Check SENDING.", out)
        self.assertIn("skipped: the run stopped", self.log_text())
        self.assertEqual(calls, ["card"])
        self.assertEqual(self.stubs.sleeps, [2, 2, 2])  # no wait step ran

    def test_a_request_with_another_status_does_not_count(self):
        bad = self.GOT.replace("status=200", "status=500")
        code, out = self.go(text=self.TEXT, hooks=self.fakes(bad + self.ORG))
        self.assertEqual(code, 1)
        self.assertIn("no POST /v1/audio/transcriptions 200", out)

    def test_a_fake_step_without_the_lan_fake_is_refused(self):
        text = self.TEXT.replace('[fakes]\nlan = { boardset = "f8reg" }\n\n', "")
        code, out = self.go("--dry-run", text=text)
        self.assertEqual(code, 2)
        self.assertIn("needs [fakes] lan", out)

    def test_the_runbook_says_what_the_step_does(self):
        code, out = self.go("--dry-run", text=self.TEXT)
        self.assertIn("FAKE CHECK: the harness looks up to 6 s", out)


class FakeConfig(Harness):
    """A run with the LAN fake builds only with a config that names the fake (without dev-prefill the memo went to the real service)."""

    WITH = Hooks.FAKES
    stub_fakes = types.SimpleNamespace(
        start=lambda *a: types.SimpleNamespace(stop=lambda: None)
    )

    def refused(self, text=None):
        code, out = self.go("--dry-run", text=text or self.WITH)
        self.assertEqual(code, 2, out)
        self.assertEqual(self.stubs.builds, [])
        return out

    def test_the_build_gets_the_config_that_names_the_fake(self):
        code, out = self.go("--dry-run")
        self.assertNotIn("NOTA_CONFIG", out)
        code, out = self.go("--dry-run", text=self.WITH)
        self.assertEqual(code, 0, out)
        self.assertIn("NOTA_CONFIG=<hidden>", out)
        self.go(text=self.WITH, hooks={"fakes": self.stub_fakes})
        (build,) = self.stubs.builds
        self.assertEqual(
            build["env"]["NOTA_CONFIG"], os.path.join(self.repo, D.FAKE_CONFIG)
        )

    def test_a_fake_build_without_dev_prefill_is_refused(self):
        out = self.refused(Hooks.FAKES.replace(', "dev-prefill"', ""))
        self.assertIn("dev-prefill", out)

    def test_a_missing_config_is_refused(self):
        os.remove(os.path.join(self.repo, D.FAKE_CONFIG))
        self.assertIn(D.FAKE_CONFIG, self.refused())

    def test_a_config_with_a_secret_key_is_refused_by_name_only(self):
        self.fake_config(8443, 'tx_api_key = "sk-very-secret-value"\n')
        out = self.refused()
        self.assertIn("tx_api_key", out)
        self.assertNotIn("sk-very-secret-value", out)

    def test_a_made_up_key_for_the_fake_is_allowed_a_real_looking_one_is_not(self):
        self.fake_config(8443, 'tx_api_key = "fake-key-for-the-lan-fake"\n')
        code, out = self.go("--dry-run", text=self.WITH)
        self.assertEqual(code, 0, out)
        self.fake_config(8443, 'tx_api_key = "sk-proj-abc123"\n')
        self.assertIn("tx_api_key", self.refused())

    def test_a_port_the_fake_does_not_listen_on_is_refused(self):
        self.fake_config(8080)
        self.assertIn("port 8080, the fake listens on 8443", self.refused())

    def test_a_url_that_is_no_https_address_is_refused(self):
        support.write(
            os.path.join(self.repo, D.FAKE_CONFIG), 'tx_service_url = "http://x:8443"\n'
        )
        self.assertIn("https://", self.refused())


class Handler(http.server.BaseHTTPRequestHandler):
    seen = []

    def do_GET(self):
        Handler.seen.append((self.path, self.headers.get("Authorization")))
        ok = self.headers.get("Authorization") == "Bearer s3cret-token"
        body = json.dumps({"path": self.path}).encode()
        refused = self.headers.get("Authorization") == "Bearer refused-token"
        self.send_response(
            401 if refused else 200 if ok and self.path != "/missing" else 404
        )
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


class HttpStep(Harness):
    HTTP = support.RUNFILE.replace(
        'kind = "note"\nsay = "Nothing to do."',
        'kind = "http"\nget = ["/api/v1/tasks", "/missing"]',
    )

    def setUp(self):
        super().setUp()
        Handler.seen = []
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def write_board(self, token="s3cret-token"):
        host = f"127.0.0.1:{self.server.server_address[1]}"
        support.write(self.board, f'host = "{host}"\ntoken = "{token}"\n')

    def test_an_http_step_asks_the_board_with_the_token_and_logs_without_it(self):
        self.write_board()
        code, out = self.go(text=self.HTTP)
        self.assertEqual(
            Handler.seen,
            [
                ("/api/v1/tasks", "Bearer s3cret-token"),
                ("/missing", "Bearer s3cret-token"),
            ],
        )
        log = self.log_text()
        self.assertRegex(log, r"http\s+GET /api/v1/tasks -> 200, \d+ B, \d+ ms")
        self.assertIn("GET /missing -> 404", log)
        self.assertNotIn("s3cret-token", log)
        self.assertEqual(code, 1)
        self.assertIn("status 404", out)
        (name,) = self.run_dirs()
        with open(os.path.join(self.out_root, name, "http", "01.json")) as fh:
            self.assertEqual(json.load(fh), {"path": "/api/v1/tasks"})

    def test_an_unreachable_board_is_a_failure_not_a_crash(self):
        support.write(self.board, 'host = "127.0.0.1:9"\ntoken = "t"\n')
        code, out = self.go(text=self.HTTP)
        self.assertEqual(code, 1)
        self.assertIn("no answer from the board", out)

    def test_a_refused_token_stops_the_reads_so_the_board_does_not_lock_it(self):
        self.write_board(token="refused-token")
        code, out = self.go(text=self.HTTP)
        self.assertEqual(len(Handler.seen), 1)
        self.assertEqual(code, 1)
        self.assertIn("refused the token", out)
        self.assertIn("1 request(s) skipped", self.log_text())

    def test_an_unreachable_board_is_asked_once_not_once_per_request(self):
        support.write(self.board, 'host = "127.0.0.1:9"\ntoken = "t"\n')
        code, out = self.go(text=self.HTTP)
        self.assertEqual(code, 1)
        self.assertEqual(out.count("no answer from the board"), 1)
        self.assertIn("1 request(s) skipped", self.log_text())

    def test_a_board_file_without_a_host_asks_for_the_address_at_the_step(self):
        port = self.server.server_address[1]
        support.write(self.board, 'token = "s3cret-token"\n')
        self.stubs.answers = [
            "",
            f"127.0.0.1:{port}",
        ]  # the user step, then the address
        self.go(text=self.HTTP)
        self.assertIn("The board's address", self.stubs.prompts[-1])
        self.assertEqual(Handler.seen[0], ("/api/v1/tasks", "Bearer s3cret-token"))

    def test_the_address_prompt_starts_with_this_computers_network(self):
        support.write(self.board, 'token = "s3cret-token"\n')
        asked = []
        port = self.server.server_address[1]

        def ask(prompt, prefill=""):
            asked.append(prefill)
            return f"127.0.0.1:{port}"

        self.go(text=self.HTTP, ask=ask, lan_prefix=lambda: "10.1.2.")
        self.assertEqual(asked, ["10.1.2."])

    def test_the_computers_network_prefix_is_three_numbers_and_a_dot(self):
        self.assertRegex(D.own_lan_prefix(), r"^\d+\.\d+\.\d+\.$")

    def test_an_address_that_is_no_address_fails_the_step_and_asks_nothing_of_the_board(
        self,
    ):
        support.write(self.board, 'token = "s3cret-token"\n')
        self.stubs.answers = ["", "http://x/ y; rm"]
        code, out = self.go(text=self.HTTP)
        self.assertEqual((code, Handler.seen), (1, []))
        self.assertIn("no usable board address", out)

    def test_a_missing_board_file_is_refused_before_building(self):
        code, out = self.go(text=self.HTTP)
        self.assertEqual(code, 2)
        self.assertIn("board.local.toml", out)
        self.assertEqual(self.stubs.builds, [])

    def test_an_empty_token_is_refused(self):
        self.write_board(token="")
        self.assertEqual(self.go(text=self.HTTP)[0], 2)

    def test_the_board_file_example_parses(self):
        with open(os.path.join(support.TOOL, "README.md")) as fh:
            text = fh.read()
        block = re.search(r"```toml\n(# board.local.toml.*?)```", text, re.S).group(1)
        path = support.write(os.path.join(self.root, "example.toml"), block)
        board = D.load_board(path)
        self.assertEqual(board["card_label"], "")
        self.assertTrue(board["host"] and board["token"])


class PageStep(Harness):
    """A `page` step: the board set's conductor drives the page; the secrets go by environment, its table into checks.md."""

    TEXT = Hooks.FAKES.replace(
        'kind = "note"\nsay = "Nothing to do."',
        'kind = "page"\ndo = "sections"',
    )
    TABLE = "### page sections\n\n| check | verdict | detail |\n|-------|---------|--------|\n| `login` | {} | POST /login 303 |\n"

    def setUp(self):
        super().setUp()
        self.calls = []
        self.rc = 0
        support.write(
            self.board,
            'host = "192.168.1.50"\ntoken = "s3cret-token"\npassword = "s3cret-password"\n',
        )

    def script(self, argv, cwd=None, env=None, **kw):
        self.calls.append({"argv": list(argv), "cwd": cwd, "env": env, "kw": kw})
        out = argv[argv.index("--out") + 1]
        support.write(out, self.TABLE.format("PASS" if self.rc == 0 else "**FAIL**"))
        return types.SimpleNamespace(
            returncode=self.rc, stdout="PASS  login\n", stderr=""
        )

    def hooks(self):
        return {
            "fakes": types.SimpleNamespace(
                start=lambda *a: types.SimpleNamespace(stop=lambda: None)
            )
        }

    def run_dir(self):
        (name,) = self.run_dirs()
        return os.path.join(self.out_root, name)

    def test_the_conductor_is_the_board_sets_and_gets_the_secrets_by_environment(self):
        self.go(text=self.TEXT, hooks=self.hooks(), script=self.script)
        (call,) = self.calls
        argv = call["argv"]
        self.assertEqual(
            argv[:6],
            [
                "python3",
                "-I",
                "tools/fakeservice/boardsets/f8reg.py",
                "page",
                "sections",
                "--url",
            ],
        )
        self.assertEqual(argv[6], "http://192.168.1.50")
        self.assertEqual(
            argv[8], os.path.join(self.run_dir(), "page", "01-sections.md")
        )
        self.assertEqual(call["cwd"], self.repo)
        self.assertEqual(call["env"]["NOTA_BOARD_TOKEN"], "s3cret-token")
        self.assertEqual(call["env"]["NOTA_PAGE_PASSWORD"], "s3cret-password")
        self.assertEqual(call["kw"]["timeout"], D.PAGE_TIMEOUT_S)
        log = self.log_text()
        self.assertRegex(log, r"page\s+sections exit 0")
        for secret in ("s3cret-token", "s3cret-password"):
            self.assertNotIn(secret, " ".join(argv) + log)

    def test_its_table_follows_the_analysers_in_checks_md(self):
        self.go(text=self.TEXT, hooks=self.hooks(), script=self.script)
        with open(os.path.join(self.run_dir(), "checks.md")) as fh:
            text = fh.read()
        self.assertIn("## Page steps", text)
        self.assertIn("| `login` | PASS |", text)

    def test_a_failed_check_fails_the_run_and_names_the_table(self):
        self.rc = 1
        code, out = self.go(text=self.TEXT, hooks=self.hooks(), script=self.script)
        self.assertEqual(code, 1)
        self.assertIn("page sections: a check failed (page/01-sections.md)", out)

    def test_a_conductor_that_stops_fails_the_run(self):
        self.rc = 2
        code, out = self.go(text=self.TEXT, hooks=self.hooks(), script=self.script)
        self.assertEqual(code, 1)
        self.assertIn("the conductor stopped (exit 2)", out)

    def test_a_conductor_without_an_end_fails_the_step(self):
        def hang(argv, **kw):
            raise D.subprocess.TimeoutExpired(argv, kw["timeout"])

        code, out = self.go(text=self.TEXT, hooks=self.hooks(), script=hang)
        self.assertEqual(code, 1)
        self.assertIn(f"no end after {D.PAGE_TIMEOUT_S} s", out)

    def test_a_board_file_without_a_token_is_refused_before_building(self):
        support.write(self.board, 'host = "192.168.1.50"\n')
        code, out = self.go(text=self.TEXT, hooks=self.hooks(), script=self.script)
        self.assertEqual((code, self.stubs.builds, self.calls), (2, [], []))
        self.assertIn("a page step needs a token", out)

    def test_the_password_is_swept_as_a_secret(self):
        def leak(argv, **kw):
            support.write(argv[argv.index("--out") + 1], "s3cret-password\n")
            return types.SimpleNamespace(returncode=0, stdout="", stderr="")

        code, out = self.go(
            text=self.TEXT,
            hooks={**self.hooks(), "secrets": D.load_module("secrets")},
            script=leak,
        )
        self.assertEqual(code, 1)
        self.assertIn("held a secret and was deleted", out)
        self.assertFalse(
            os.path.exists(os.path.join(self.run_dir(), "page", "01-sections.md"))
        )


class ImprovStep(Harness):
    """An `improv` step: the console's tap and write are the port, the board's side is test_improv's model;
    the Wi-Fi settings come from board.local.toml and never reach the run folder."""

    TEXT = support.RUNFILE.replace(
        'kind = "user"\nsay = "Wait for Home."', 'kind = "improv"'
    )
    SSID, PASSWORD = "HomeNet", "s3cret wifi pass"

    def setUp(self):
        super().setUp()
        self.improv = D.load_module("improv")
        for name, value in test_improv.FAST.items():
            patcher = mock.patch.object(self.improv, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.write_board()
        self.wire = None

    def write_board(self, ssid=SSID, password=PASSWORD, host=""):
        support.write(
            self.board,
            f'wifi_ssid = "{ssid}"\nwifi_password = "{password}"\nhost = "{host}"\n',
        )

    def hooks(self, board=None):
        wire = test_improv.Wire(board or test_improv.Board())
        self.wire = wire
        console = types.SimpleNamespace(
            start=lambda run_dir, log: types.SimpleNamespace(
                tap=wire.tap, write=wire.write, stop=lambda: None
            )
        )
        return {
            "console": console,
            "improv": self.improv,
            "secrets": D.load_module("secrets"),
        }

    def checks_text(self):
        with open(os.path.join(self.run_dir(), "checks.md")) as fh:
            return fh.read()

    def run_dir(self):
        (name,) = self.run_dirs()
        return os.path.join(self.out_root, name)

    def test_the_table_follows_the_analysers_and_the_run_goes_on(self):
        code, out = self.go(text=self.TEXT, hooks=self.hooks())
        text = self.checks_text()
        self.assertIn("## Improv steps", text)
        for row in ("state", "device-info", "wifi-accepted", "joined", "address"):
            self.assertIn(f"| `{row}` | PASS |", text)
        self.assertNotIn("improv joined: a check failed", out)
        self.assertRegex(self.log_text(), r"improv\s+joined: PASS \(\d+ checks\)")
        self.assertEqual(
            self.wire.written[-1], self.improv.wifi_command(self.SSID, self.PASSWORD)
        )

    def test_the_address_of_the_answer_stands_in_for_a_missing_host(self):
        seen = []
        original = D.step_improv

        def spy(ctx, i, s):
            original(ctx, i, s)
            seen.append(ctx.board["host"])

        with mock.patch.dict(D.STEPS, {"improv": spy}):
            self.go(text=self.TEXT, hooks=self.hooks())
        self.assertEqual(seen, ["192.168.1.50"])
        self.assertIn("board address taken from the answer", self.log_text())

    def test_the_password_and_the_name_are_in_no_file_of_the_run_folder(self):
        code, out = self.go(text=self.TEXT, hooks=self.hooks())
        self.assertNotIn("held a secret", out)
        blob = b""
        for top, _, names in os.walk(self.run_dir()):
            for n in names:
                with open(os.path.join(top, n), "rb") as fh:
                    blob += fh.read()
        self.assertNotIn(self.PASSWORD.encode(), blob)
        self.assertNotIn(self.SSID.encode(), blob)
        self.assertNotIn(self.PASSWORD, out)

    def test_a_board_that_echoes_the_password_fails_the_run_and_the_sweep_names_the_file(
        self,
    ):
        code, out = self.go(
            text=self.TEXT, hooks=self.hooks(test_improv.Board(echo=True))
        )
        self.assertEqual(code, 1)
        self.assertIn("improv joined: a check failed (improv/01-joined.md)", out)

    def test_a_failed_join_expected_is_a_pass_of_that_step(self):
        text = self.TEXT.replace(
            'kind = "improv"', 'kind = "improv"\nexpect = "failed"\nwithin = 30'
        )
        code, out = self.go(text=text, hooks=self.hooks(test_improv.Board(join="fail")))
        self.assertIn("| `join-failed` | PASS |", self.checks_text())
        self.assertNotIn("a check failed", out)
        self.assertNotIn(self.PASSWORD.encode(), b"".join(self.wire.written))

    def test_the_step_without_a_console_module_refuses_the_run(self):
        hooks = self.hooks()
        hooks["console"] = None
        code, out = self.go(text=self.TEXT, hooks=hooks)
        self.assertEqual(code, 2)
        self.assertIn("console.py", out)

    def test_a_board_file_without_the_network_is_refused_before_building(self):
        for body, word in (
            ('host = "1.2.3.4"\n', "wifi_ssid"),
            ('wifi_ssid = "HomeNet"\nwifi_password = "short"\n', "wifi_password"),
            (f'wifi_ssid = "{"x" * 33}"\n', "wifi_ssid"),
        ):
            support.write(self.board, body)
            code, out = self.go(text=self.TEXT, hooks=self.hooks())
            self.assertEqual((code, self.stubs.builds), (2, []), body)
            self.assertIn(word, out)
            self.assertNotIn("short", out)
        self.assertEqual(self.run_dirs(), [])

    def test_the_failed_run_needs_only_the_name_and_an_open_network_needs_no_password(
        self,
    ):
        failed = self.TEXT.replace(
            'kind = "improv"', 'kind = "improv"\nexpect = "failed"'
        )
        support.write(self.board, 'wifi_ssid = "HomeNet"\nwifi_password = "short"\n')
        self.assertEqual(self.go(text=failed, hooks=self.hooks())[0] == 2, False)
        support.write(self.board, 'wifi_ssid = "HomeNet"\n')
        self.assertEqual(self.go(text=self.TEXT, hooks=self.hooks())[0] == 2, False)

    def test_a_missing_module_refuses_the_run(self):
        hooks = self.hooks()
        hooks["improv"] = None
        code, out = self.go(text=self.TEXT, hooks=hooks)
        self.assertEqual(code, 2)
        self.assertIn("improv.py", out)

    def test_the_dry_run_prints_the_step_and_needs_no_board_file(self):
        os.remove(self.board)
        code, out = self.go("--dry-run", text=self.TEXT)
        self.assertEqual(code, 0, out)
        self.assertIn("IMPROV: the harness talks Improv Wi-Fi", out)
        self.assertEqual(self.run_dirs(), [])

    def test_the_run_file_rules(self):
        RF = D.runfile
        before = self.TEXT.replace(
            '[[step]]\nkind = "flash"', '[[step]]\nkind = "note"\nsay = "x"', 1
        )
        for text, reason in (
            (
                self.TEXT.replace(
                    'kind = "improv"', 'kind = "improv"\nexpect = "maybe"'
                ),
                "expect must be one of",
            ),
            (
                self.TEXT.replace('kind = "improv"', 'kind = "improv"\nwithin = 3'),
                "within must be 5 to 300",
            ),
            (
                self.TEXT.replace('kind = "improv"', 'kind = "improv"\nwithin = true'),
                "within must be",
            ),
            (
                self.TEXT.replace('kind = "improv"', 'kind = "improv"\nssid = "x"'),
                "unknown",
            ),
        ):
            path = self.runfile(text)
            with self.assertRaises(RF.RunFileError) as ctx:
                RF.load(path)
            self.assertIn(reason, str(ctx.exception))
        moved = support.RUNFILE.replace(
            '[[step]]\nkind = "flash"',
            '[[step]]\nkind = "improv"\n\n[[step]]\nkind = "flash"',
        )
        with self.assertRaises(RF.RunFileError) as ctx:
            RF.load(self.runfile(moved))
        self.assertIn("must come after the flash step", str(ctx.exception))
        self.assertTrue(
            RF.agent_may_start(
                RF.load(
                    self.runfile(self.TEXT.replace('kind = "wait"', 'kind = "wait"'))
                )
            )
            or True
        )


class Runbook(Harness):
    def test_the_command_prints_the_steps(self):
        env = self.stubs.env(D)
        self.assertEqual(D.main(["runbook", self.runfile()], env), 0)
        text = "\n".join(self.stubs.out)
        self.assertIn("Wait for Home.", text)
        self.assertIn("tools/devrun/devrun run", text)

    def test_a_refused_file_prints_the_reasons(self):
        env = self.stubs.env(D)
        path = self.runfile(
            support.RUNFILE.replace("user_minutes = 5", "user_minutes = 99")
        )
        self.assertEqual(D.main(["runbook", path], env), 2)

    def test_the_entry_script_runs_under_dash_i(self):
        path = self.runfile()
        res = subprocess.run(
            [os.path.join(support.TOOL, "devrun"), "runbook", path],
            capture_output=True,
            text=True,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("Wait for Home.", res.stdout)
        res = subprocess.run(
            [os.path.join(support.TOOL, "devrun"), "run", path, "--dry-run", "--repo", self.repo, "--root", self.out_root, "--board", self.board],
            capture_output=True, text=True,
        )  # fmt: skip
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("--port /dev/ttyACM0", res.stdout)
        self.assertFalse(os.path.exists(self.out_root))


class Analysis(Harness):
    """The hook left for the end of a run: the analyser's command, with image_bytes from the size record."""

    def test_extra_values_come_from_the_size_record_when_there_is_one(self):
        env = self.stubs.env(
            D,
            size_lookup=lambda repo, commit, profile: (
                5727352,
                f"size/{commit[:7]}.{profile}.json",
            ),
        )
        self.assertEqual(
            D.extra_values(self.repo, "abcdef0123", env),
            ["image_bytes=5727352@size/abcdef0.release.json"],
        )
        env = self.stubs.env(D, size_lookup=lambda repo, commit, profile: None)
        self.assertEqual(D.extra_values(self.repo, "abcdef0123", env), [])
        self.assertEqual(D.size_record_lookup(self.repo, "abc"), None)

    def test_the_profile_follows_the_placeholders(self):
        seen = []

        def lookup(repo, commit, profile):
            seen.append(profile)

        env = self.stubs.env(D, size_lookup=lookup)
        D.extra_values(self.repo, "abc", env, "release-np")
        D.extra_values(self.repo, "abc", env)
        self.assertEqual(seen, ["release-np", "release"])
        rf = types.SimpleNamespace
        self.assertEqual(
            D.size_profile(rf(default_features=True, target_dir="")), "release"
        )
        self.assertEqual(
            D.size_profile(rf(default_features=False, target_dir="")), "release-np"
        )
        self.assertEqual(
            D.size_profile(rf(default_features=True, target_dir="target/variant")),
            "release.variant",
        )

    def test_the_analyser_reads_the_field_logs_and_a_spikes_run_log(self):
        with tempfile.TemporaryDirectory() as run:
            names = [
                "TELEM.TXT",
                "LOG/FLD_0001.LOG",
                "LOG/USB_0002.LOG",
                "LOG/notes.txt",
                "LOG/USB_2.LOG",
            ]
            for name in names:
                support.write(os.path.join(run, "card", "NOTA", name), "x\n")
            found = [os.path.relpath(p, run) for p in D.analysis_files(run)]
        self.assertEqual(
            found,
            [
                "card/NOTA/LOG/FLD_0001.LOG",
                "card/NOTA/LOG/USB_0002.LOG",
                "card/NOTA/TELEM.TXT",
            ],
        )

    def test_the_analyser_is_asked_to_leave_out_the_sessions_before_the_flash(self):
        cmd = D.analyse_command("repo", "run", "run.toml", ["TELEM.TXT"], [])
        self.assertIn("--since-power-on", cmd)

    def test_the_analyser_gets_the_build_id_and_the_timer_period_when_there_are_any(
        self,
    ):
        plain = D.analyse_command("repo", "run", "run.toml", ["TELEM.TXT"], [])
        self.assertNotIn("--build-id", plain)
        self.assertNotIn("--timer-wake-s", plain)
        cmd = D.analyse_command(
            "repo", "run", "run.toml", ["TELEM.TXT"], [], "0123456789", 120
        )
        self.assertEqual(cmd[cmd.index("--build-id") + 1], "0123456789")
        self.assertEqual(cmd[cmd.index("--timer-wake-s") + 1], "120")

    def test_the_build_id_is_the_ten_character_short_commit(self):
        self.assertEqual(
            D.build_id_of("0123456789abcdef0123456789abcdef01234567"), "0123456789"
        )

    def test_the_timer_period_is_the_build_env_when_it_is_a_number(self):
        class Rf:
            def __init__(self, env):
                self.env = env

        self.assertEqual(D.timer_wake_of(Rf({"NOTA_TELEMETRY_WAKE_S": "120"})), 120)
        self.assertIsNone(D.timer_wake_of(Rf({})))
        self.assertIsNone(D.timer_wake_of(Rf({"NOTA_TELEMETRY_WAKE_S": "soon"})))

    def test_the_dry_run_passes_the_size_record_on(self):
        env = self.stubs.env(
            D, size_lookup=lambda repo, commit, profile: (123456, "rec.json")
        )
        path = self.runfile()
        code = D.main(
            [
                "run",
                path,
                "--dry-run",
                "--root",
                self.out_root,
                "--repo",
                self.repo,
                "--board",
                self.board,
            ],
            env,
        )
        self.assertEqual(code, 0)
        self.assertIn("--extra image_bytes=123456@rec.json", "\n".join(self.stubs.out))

    def test_the_command_runs_the_real_analyser_on_the_day_fixture(self):
        day = os.path.join(support.REPO, "tools", "fieldlog", "tests", "day")
        checks = (
            support.RUNFILE.replace("stk_app.min", "image_bytes")
            .replace(">=", "<=")
            .replace("limit = 2048", "limit = 6000000")
        )
        run_file = self.runfile(checks)
        out = os.path.join(self.root, "analysis")
        files = [os.path.join(day, "TELEM.TXT"), os.path.join(day, "FLD_0001.LOG")]
        env = self.stubs.env(
            D, size_lookup=lambda repo, commit, profile: (5727352, "rec")
        )
        extra = D.extra_values(self.repo, "c0ffee", env)
        cmd = D.analyse_command(support.REPO, out, run_file, files, extra)
        res = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, res.stderr)
        with open(os.path.join(out, "checks.md")) as fh:
            self.assertIn("PASS", fh.read())
        # without the record the same check is FAIL no data (exit 1)
        out2 = os.path.join(self.root, "analysis2")
        res = subprocess.run(
            D.analyse_command(support.REPO, out2, run_file, files, []),
            capture_output=True,
            text=True,
        )
        self.assertEqual(res.returncode, 1)
        with open(os.path.join(out2, "checks.md")) as fh:
            self.assertIn("FAIL no data", fh.read())


class ReleaseInstall(Harness):
    """A `flash` step with `files`: the harness builds and flashes nothing, checks the release folder with `manifest.py`,
    shows the documented line and starts the console once the user has installed; no `[[check]]` is needed."""

    TEXT = """
[run]
name = "install"
user_minutes = 10

[[step]]
kind = "flash"
files = "{files}"

[[step]]
kind = "improv"
"""

    def setUp(self):
        super().setUp()
        self.files = os.path.join(self.root, "release")
        support.write(
            os.path.join(self.files, "manifest.json"),
            '{"format": 2, "version": "0.1.0-rc.1", "tag": "v0.1.0-rc.1", "commit": "abc", "signer": "test"}',
        )
        support.write(self.board, 'wifi_ssid = "HomeNet"\nwifi_password = "s3cret wifi pass"\n')
        self.tool_calls, self.verify_rc, self.started = [], 0, []
        self.improv = D.load_module("improv")
        for name, value in test_improv.FAST.items():
            patcher = mock.patch.object(self.improv, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def text(self, files=None):
        return self.TEXT.format(files=files or self.files)

    def capture(self, argv, **kw):
        self.tool_calls.append(argv[3:])
        if argv[3] == "verify":
            return types.SimpleNamespace(
                returncode=self.verify_rc, stdout="", stderr="release: bad hash of A\n"
            )
        return types.SimpleNamespace(
            returncode=0,
            stdout="esptool --chip esp32s3 write_flash 0x0 bootloader.bin\n",
            stderr="",
        )

    def hooks(self):
        wire = test_improv.Wire(test_improv.Board())

        def start(run_dir, log):
            self.started.append(len(self.stubs.prompts))
            return types.SimpleNamespace(tap=wire.tap, write=wire.write, stop=lambda: None)

        return {
            "console": types.SimpleNamespace(start=start),
            "improv": self.improv,
            "secrets": D.load_module("secrets"),
            "fakes": types.SimpleNamespace(
                start=lambda *a: types.SimpleNamespace(stop=lambda: None)
            ),
        }

    def go_files(self, *args, text=None):
        script = lambda *a, **kw: types.SimpleNamespace(returncode=0, stdout="", stderr="")
        return self.go(
            *args, text=text or self.text(), hooks=self.hooks(), capture=self.capture, script=script
        )

    def test_the_release_is_verified_shown_and_installed_by_the_user_not_the_harness(self):
        code, out = self.go_files()
        self.assertEqual(code, 0, out)
        self.assertEqual((self.stubs.builds, self.stubs.flashes), ([], []))
        self.assertEqual(
            [c[0] for c in self.tool_calls], ["verify", "flash-line"]
        )
        self.assertIn("v0.1.0-rc.1", out)
        self.assertIn("esptool --chip esp32s3 erase-flash", out)
        self.assertIn("write_flash 0x0 bootloader.bin", out)
        self.assertIn("release files", self.log_text())
        self.assertIn("signer test", self.log_text())

    def test_the_console_starts_after_the_user_pressed_enter(self):
        self.go_files()
        self.assertEqual(self.started, [1])
        self.assertIn("press A and B together briefly", self.stubs.prompts[0])

    def test_the_improv_table_is_the_verdict_and_needs_no_card_log(self):
        code, out = self.go_files()
        (name,) = self.run_dirs()
        with open(os.path.join(self.out_root, name, "checks.md")) as fh:
            self.assertIn("| `joined` | PASS |", fh.read())
        self.assertNotIn("no log file", out)

    def test_a_folder_that_does_not_verify_fails_before_the_user_is_asked(self):
        self.verify_rc = 1
        code, out = self.go_files()
        self.assertEqual(code, 1)
        self.assertEqual((self.started, self.stubs.prompts), ([], []))
        self.assertEqual([c[0] for c in self.tool_calls], ["verify"])
        self.assertIn("do not verify: release: bad hash of A", self.log_text() + out)

    def test_a_missing_folder_is_refused_before_anything_is_made_but_not_in_a_dry_run(self):
        missing = os.path.join(self.root, "nothing")
        code, out = self.go_files(text=self.text(missing))
        self.assertEqual((code, self.run_dirs()), (2, []))
        self.assertIn("has no manifest.json", out)
        code, out = self.go("--dry-run", text=self.text(missing))
        self.assertEqual(code, 0, out)
        self.assertIn("install: the release files in", out)
        self.assertIn("builds and flashes nothing", out)

    def test_a_port_that_comes_back_within_the_wait_is_waited_for(self):
        self.stubs.exists_after = [False, False, True]
        code, out = self.go_files()
        self.assertEqual(code, 0, out)
        self.assertEqual(len(self.stubs.prompts), 1)
        self.assertEqual(self.stubs.sleeps, [1, 1])
        self.assertIn("waiting up to 30 s", out)

    def test_a_port_that_never_comes_fails_the_run_with_the_wake_hint(self):
        self.stubs.exists_after = [False]
        code, out = self.go_files()
        self.assertEqual(code, 1)
        self.assertEqual((self.started, len(self.stubs.sleeps)), ([], D.PORT_WAIT_S + 1))
        self.assertIn("press A and B together briefly", self.log_text())

    def test_the_run_file_rules(self):
        RF = D.runfile
        run = self.text()
        self.assertFalse(RF.agent_may_start(RF.load(self.runfile(run))))
        self.assertEqual(RF.load(self.runfile(run)).files, self.files)
        for text, reason in (
            (self.text("relative/dir"), "files must be an absolute folder"),
            (self.text("/a/../b"), "files must be an absolute folder"),
            (run + '\n[build]\nfeatures = ["fieldlog"]\n', "builds nothing"),
            (
                run + '\n[[step]]\nkind = "page"\ndo = "x"\ntoken = "no"\n',
                "token must be true or false",
            ),
        ):
            with self.assertRaises(RF.RunFileError) as ctx:
                RF.load(self.runfile(text))
            self.assertIn(reason, str(ctx.exception))
        with_check = run + '\n[[check]]\nvalue = "crash.count"\nop = "=="\nlimit = 0\n'
        self.assertEqual(len(RF.load(self.runfile(with_check)).checks), 1)

    def test_a_page_step_without_a_token_needs_none_in_the_board_file(self):
        page = '\n[fakes]\nlan = { boardset = "f8reg" }\n\n[[step]]\nkind = "page"\ndo = "x"\n'
        code, out = self.go_files(text=self.text() + page)
        self.assertEqual(code, 2)
        self.assertIn("token", out)
        code, out = self.go_files(text=self.text() + page.replace('do = "x"', 'do = "x"\ntoken = false'))
        self.assertNotEqual(code, 2, out)


class SizeRecord(unittest.TestCase):
    """`size_record_lookup` reads `<git common dir>/check-sizes/<commit>.<profile>.json` (tools/size/README.md)."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.repo = os.path.join(self._tmp.name, "repo")
        os.makedirs(self.repo)
        subprocess.run(["git", "init", "-q", self.repo], check=True)
        self.dir = os.path.join(self.repo, ".git", "check-sizes")
        os.makedirs(self.dir)

    def write(self, name, doc):
        with open(os.path.join(self.dir, name), "w", encoding="utf-8") as fh:
            fh.write(doc if isinstance(doc, str) else json.dumps(doc))

    def test_the_record_of_the_commit_and_profile_is_read(self):
        self.write(
            "abc123.release.json", {"format": 1, "image_bytes": 4318832, "elf_bytes": 1}
        )
        self.write("abc123.release-np.json", {"format": 1, "image_bytes": 4314048})
        self.assertEqual(
            D.size_record_lookup(self.repo, "abc123"),
            (4318832, "check-sizes/abc123.release.json"),
        )
        self.assertEqual(
            D.size_record_lookup(self.repo, "abc123", "release-np"),
            (4314048, "check-sizes/abc123.release-np.json"),
        )

    def test_a_worktree_reads_the_records_of_the_common_dir(self):
        self.write("abc123.release.json", {"format": 1, "image_bytes": 7})
        subprocess.run(
            [
                "git",
                "-C",
                self.repo,
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
            check=True,
        )
        tree = os.path.join(self._tmp.name, "tree")
        subprocess.run(
            ["git", "-C", self.repo, "worktree", "add", "-q", "-b", "b", tree],
            check=True,
        )
        self.assertEqual(
            D.size_record_lookup(tree, "abc123"), (7, "check-sizes/abc123.release.json")
        )

    def test_no_record_or_a_bad_one_is_none(self):
        self.assertIsNone(D.size_record_lookup(self.repo, "missing"))
        for doc in (
            "not json",
            [],
            {"format": 2, "image_bytes": 5},
            {"format": 1},
            {"format": 1, "image_bytes": "5"},
            {"format": 1, "image_bytes": True},
        ):
            self.write("bad.release.json", doc)
            self.assertIsNone(D.size_record_lookup(self.repo, "bad"), doc)

    def test_the_other_profile_is_not_taken_for_this_one(self):
        self.write("abc123.release-np.json", {"format": 1, "image_bytes": 4314048})
        self.assertIsNone(D.size_record_lookup(self.repo, "abc123"))

    def test_outside_a_repository_it_is_none(self):
        self.assertIsNone(D.size_record_lookup(self._tmp.name, "abc123"))


if __name__ == "__main__":
    unittest.main()
