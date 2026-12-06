# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The limits on the flash command, each refusal a test that must fail.

Nothing here runs espflash or opens the port: the runner is a stub, the port check a callable.
python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import types
import unittest

import support

F = support.load("flash")


class Setup(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.repo = support.make_repo(os.path.join(self.root, "repo"))
        self.run = os.path.join(self.root, "run-0001")
        os.makedirs(self.run)
        support.write(os.path.join(self.run, "firmware.elf"), "ELF")
        support.write(os.path.join(self.run, "bootloader.bin"), "BOOT")
        self.addCleanup(self._tmp.cleanup)

    def cmd(self, **kw):
        return F.flash_command(self.run, repo=self.repo, **kw)

    def refuses(self, argv):
        with self.assertRaises(F.FlashRefused):
            F.check_command(argv, self.run, self.repo)


class TheCommand(Setup):
    def test_it_is_the_runner_of_cargo_config_without_monitor(self):
        self.assertEqual(
            self.cmd(),
            ["espflash", "flash", "--port", "/dev/ttyACM0", "--skip-update-check",
             "--flash-mode", "dio", "--flash-freq", "80mhz", "--flash-size", "8mb",
             "--bootloader", os.path.join(self.run, "bootloader.bin"),
             "--partition-table", "partitions.csv", "--partition-table-offset", "0x10000",
             "--target-app-partition", "app0", os.path.join(self.run, "firmware.elf")],
        )  # fmt: skip

    def test_the_fixed_options_match_the_tracked_runner(self):
        with open(os.path.join(support.REPO, ".cargo", "config.toml")) as fh:
            runner = next(line for line in fh if line.startswith("runner"))
        for token in F.FIXED:
            self.assertIn(token, runner)
        self.assertIn(F.PORT, "/dev/ttyACM0")
        offset = f"--partition-table-offset {F.table_offset(support.REPO):#x} "
        self.assertIn(offset + "--target-app-partition app0", runner)

    def test_every_runner_of_the_cargo_config_names_the_table_offset_and_app0(self):
        with open(os.path.join(support.REPO, ".cargo", "config.toml")) as fh:
            lines = [l for l in fh if "espflash flash" in l]
        self.assertGreaterEqual(len(lines), 2)  # the runner and fw-field-run's
        for line in lines:
            self.assertIn("--partition-table-offset 0x10000 --target-app-partition app0", line)

    def test_the_table_offset_comes_from_the_tracked_defaults_never_a_default(self):
        self.assertEqual(F.table_offset(self.repo), 0x10000)
        support.write(os.path.join(self.repo, "sdkconfig.defaults"), "CONFIG_X=y\n")
        with self.assertRaises(F.FlashRefused):
            F.table_offset(self.repo)
        with self.assertRaises(F.FlashRefused):
            self.cmd()

    def test_the_board_is_only_asked_whether_the_port_exists(self):
        asked = []
        self.assertTrue(F.port_present(exists=lambda p: asked.append(p) or True))
        self.assertFalse(F.port_present(exists=lambda p: False))
        self.assertEqual(asked, ["/dev/ttyACM0"])


class RefusedPort(Setup):
    def test_another_port_is_refused(self):
        for port in ("/dev/ttyUSB0", "/dev/ttyACM1", "/dev/ttyACM0 ", "COM3", ""):
            with self.assertRaises(F.FlashRefused):
                self.cmd(port=port)


class RefusedPaths(Setup):
    def test_an_image_outside_the_run_folder(self):
        for elf in (
            "/tmp/firmware.elf",
            os.path.join(self.root, "firmware.elf"),
            os.path.join(self.run, "..", "firmware.elf"),
        ):
            with self.assertRaises(F.FlashRefused):
                self.cmd(elf=elf)
        with self.assertRaises(F.FlashRefused):
            self.cmd(bootloader=os.path.join(self.root, "bootloader.bin"))

    def test_a_symlink_out_of_the_folder(self):
        outside = support.write(os.path.join(self.root, "evil", "firmware.elf"), "x")
        link = os.path.join(self.run, "sub")
        os.symlink(os.path.dirname(outside), link)
        with self.assertRaises(F.FlashRefused):
            self.cmd(elf=os.path.join(link, "firmware.elf"))

    def test_the_folder_itself_and_other_names(self):
        with self.assertRaises(F.FlashRefused):
            self.cmd(elf=self.run)
        with self.assertRaises(F.FlashRefused):
            self.cmd(elf=os.path.join(self.run, "other.elf"))
        with self.assertRaises(F.FlashRefused):
            self.cmd(bootloader=os.path.join(self.run, "evil.bin"))

    def test_only_the_tracked_partition_table(self):
        for table in (
            "other.csv",
            "/etc/passwd",
            "../partitions.csv",
            os.path.join(self.repo, "partitions.csv"),
        ):
            with self.assertRaises(F.FlashRefused):
                self.cmd(partitions=table)

    def test_an_untracked_or_missing_table_is_refused(self):
        os.makedirs(os.path.join(self.root, "bare"))
        support.write(os.path.join(self.root, "bare", "partitions.csv"), "x")
        support.sh(os.path.join(self.root, "bare"), "git", "init", "-q")
        with self.assertRaises(F.FlashRefused):
            F.flash_command(self.run, repo=os.path.join(self.root, "bare"))
        with self.assertRaises(F.FlashRefused):
            F.flash_command(self.run, repo=None)


class RefusedWords(Setup):
    def test_no_erase_write_bin_or_no_verify_anywhere(self):
        good = self.cmd()
        for word in (
            "erase-flash",
            "erase-region",
            "--erase-parts",
            "--erase-data-parts",
            "--erase-all",
            "write-bin",
            "--no-verify",
            "ERASE",
            "--Erase-Parts",
        ):
            with self.subTest(word=word):
                self.refuses(good + [word])
                self.refuses([good[0], word, *good[2:]])
                self.refuses(good[:-1] + [os.path.join(self.run, word, "firmware.elf")])

    def test_a_forbidden_word_in_a_path_is_refused_too(self):
        run = os.path.join(self.root, "erase-0001")
        os.makedirs(run)
        with self.assertRaises(F.FlashRefused):
            F.flash_command(run, repo=self.repo)

    def test_another_offset_or_slot_is_refused(self):
        good = self.cmd()
        for flag, value in (("--partition-table-offset", "0x8000"), ("--target-app-partition", "updater"),
                            ("--target-app-partition", "nvs")):  # fmt: skip
            changed = list(good)
            changed[changed.index(flag) + 1] = value
            with self.subTest(value=value):
                self.refuses(changed)
        self.refuses([a for a in good if a not in ("--target-app-partition", "app0")])

    def test_any_other_shape_is_refused(self):
        good = self.cmd()
        self.refuses(good + ["--monitor"])
        self.refuses(good[:-1])
        self.refuses(["esptool", *good[1:]])
        self.refuses(["espflash", "write", *good[2:]])
        self.refuses(good[:4] + ["--chip", "esp32"] + good[4:])
        changed = list(good)
        changed[changed.index("dio")] = "qio"
        self.refuses(changed)
        swapped = list(good)
        swapped[-1], swapped[-4] = swapped[-4], swapped[-1]
        self.refuses(swapped)


MOVED = support.table_bin([("nvs", 1, 2, 0x11000, 0x10000), ("app0", 0, 0x10, 0x30000, 0x6C0000)])
OLD = support.table_bin([("nvs", 1, 2, 0x9000, 0x6000), ("app0", 0, 0x10, 0x20000, 0x6C0000)])


class RunFlash(Setup):
    board = {0x10000: MOVED}

    def runner(self, calls, rc=0, read_rc=0):
        def run(a, cwd=None, check=False):
            calls.append((a, cwd))
            if a[1] == "read-flash":
                if read_rc == 0:
                    support.write(a[-1], "")
                    with open(a[-1], "wb") as fh:
                        fh.write(self.board.get(int(a[5], 16), b"\xff" * 0x1000))
                return types.SimpleNamespace(returncode=read_rc)
            return types.SimpleNamespace(returncode=rc)

        return run

    def run_it(self, argv, rc=0, read_rc=0):
        calls, lines = [], []
        res = F.run_flash(
            argv, self.run, self.repo, lambda k, t: lines.append((k, t)), self.runner(calls, rc, read_rc)
        )  # fmt: skip
        return res, calls, lines

    def test_it_logs_the_files_with_sha256_and_runs_the_command_in_the_repo(self):
        argv = self.cmd()
        rc, calls, lines = self.run_it(argv)
        self.assertEqual(rc, 0)
        self.assertEqual(calls, [(F.read_command(self.run, 0x10000), self.repo), (argv, self.repo)])
        text = "\n".join(t for _, t in lines)
        self.assertIn(F.sha256_file(os.path.join(self.run, "firmware.elf")), text)
        self.assertIn(F.sha256_file(os.path.join(self.run, "bootloader.bin")), text)
        self.assertIn("/dev/ttyACM0", text)
        self.assertIn("partitions.csv", text)
        self.assertIn("exit 0", text)

    def test_the_exit_code_is_returned(self):
        self.assertEqual(self.run_it(self.cmd(), rc=3)[0], 3)

    def test_a_tampered_command_is_not_run(self):
        argv = self.cmd()
        argv[3] = "/dev/ttyUSB0"
        calls = []
        with self.assertRaises(F.FlashRefused):
            F.run_flash(
                argv,
                self.run,
                self.repo,
                lambda k, t: None,
                lambda *a, **k: calls.append(a),
            )
        self.assertEqual(calls, [])

    def test_a_missing_image_is_not_run(self):
        os.remove(os.path.join(self.run, "firmware.elf"))
        with self.assertRaises(F.FlashRefused):
            self.run_it(self.cmd())


class Guard(RunFlash):
    """The layout guard: read-only reads of the board's table before the flash."""

    def flashed(self, board, read_rc=0):
        self.board = board
        calls = []
        try:
            F.run_flash(self.cmd(), self.run, self.repo, lambda k, t: None, self.runner(calls, 0, read_rc))
        except F.FlashRefused as exc:
            return [c[0][1] for c in calls], str(exc)
        return [c[0][1] for c in calls], None

    def test_a_moved_board_is_flashed_after_one_read(self):
        self.assertEqual(self.flashed({0x10000: MOVED}), (["read-flash", "flash"], None))

    def test_an_old_layout_board_is_refused_and_nothing_is_flashed(self):
        verbs, why = self.flashed({0x8000: OLD})
        self.assertEqual(verbs, ["read-flash", "read-flash"])
        self.assertIn("old layout", why)

    def test_a_blank_board_is_flashed(self):
        self.assertEqual(self.flashed({}), (["read-flash", "read-flash", "flash"], None))

    def test_a_table_that_moves_nvs_is_refused(self):
        for rows in ([("nvs", 1, 2, 0x11000, 0x6000)], [("app0", 0, 0x10, 0x30000, 0x6C0000)]):
            verbs, why = self.flashed({0x10000: support.table_bin(rows)})
            self.assertEqual(verbs, ["read-flash"])
            self.assertIn("would lose the settings", why)

    def test_a_failed_read_flashes_nothing(self):
        verbs, why = self.flashed({0x10000: MOVED}, read_rc=2)
        self.assertEqual(verbs, ["read-flash"])
        self.assertIn("could not read", why)

    def test_the_reads_are_one_sector_into_the_run_folder_and_never_write(self):
        argv = F.read_command(self.run, 0x10000)
        self.assertEqual(argv[:5], ["espflash", "read-flash", "--port", "/dev/ttyACM0", "--skip-update-check"])
        self.assertEqual(argv[5:7], ["0x10000", "0x1000"])
        self.assertEqual(argv[7], os.path.join(self.run, "board-0x10000.bin"))
        F.check_read_command(argv, self.run)
        for bad in (
            argv[:1] + ["write-bin"] + argv[2:],
            argv[:1] + ["erase-region"] + argv[2:],
            argv[:5] + ["0x10000", "0x2000", argv[7]],
            argv[:5] + ["0x10800", "0x1000", os.path.join(self.run, "board-0x10800.bin")],
            argv[:3] + ["/dev/ttyUSB0"] + argv[4:],
            argv[:7] + [os.path.join(self.root, "board-0x10000.bin")],
            argv + ["--no-verify"],
        ):
            with self.subTest(bad=bad), self.assertRaises(F.FlashRefused):
                F.check_read_command(bad, self.run)

    def test_table_rows_reads_entries_until_the_first_without_magic(self):
        self.assertEqual(F.table_rows(MOVED)[0], ("nvs", 1, 2, 0x11000, 0x10000))
        self.assertEqual(len(F.table_rows(MOVED)), 2)
        self.assertEqual(F.table_rows(b"\xff" * 0x1000), [])


if __name__ == "__main__":
    unittest.main()
