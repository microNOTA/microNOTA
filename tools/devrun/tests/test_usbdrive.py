# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the computer's side of the USB drive runs: the parts that need no board, on a temporary folder standing for the mount.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'

Not tested here (they need the drive): O_DIRECT through a real mount, udisks' eject, the pull's failing write.
"""

import json
import os
import struct
import tempfile
import unittest

import support

U = support.load("usbdrive")


def wav(seconds=1, rate=16000, channels=1, bits=16, fmt=1):
    data = b"\x01\x00" * int(rate * seconds)
    head = (
        b"RIFF"
        + struct.pack("<I", 36 + len(data))
        + b"WAVEfmt "
        + struct.pack("<IHHIIHH", 16, fmt, channels, rate, rate * channels * bits // 8, channels * bits // 8, bits)
        + b"data"
        + struct.pack("<I", len(data))
    )  # fmt: skip
    return head + data


class Card(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.mnt = self.tmp.name

    def put(self, rel, data=b"x"):
        path = os.path.join(self.mnt, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as fh:
            fh.write(data)
        return path


class WavTests(unittest.TestCase):
    def test_the_card_format_is_ok(self):
        data = wav(2)
        self.assertEqual(U.parse_wav(data[:44], len(data)), {"ok": True, "seconds": 2.0})

    def test_other_formats_and_short_files_are_not(self):
        for bad in (wav(1, rate=8000), wav(1, channels=2), wav(1, bits=8), wav(1, fmt=3)):
            self.assertFalse(U.parse_wav(bad[:44], len(bad))["ok"])
        self.assertFalse(U.parse_wav(b"RIFF", 4)["ok"])
        self.assertFalse(U.parse_wav(b"", 0)["ok"])

    def test_a_data_chunk_longer_than_the_file_is_not_ok(self):
        data = wav(2)
        self.assertFalse(U.parse_wav(data[:44], len(data) - 1)["ok"])


class MemoTests(Card):
    def test_memos_are_listed_lowest_first_and_other_names_ignored(self):
        self.put("NOTA/R0000002.WAV", wav(1))
        self.put("NOTA/R0000001.WAV", wav(2))
        self.put("NOTA/R0000003.TXT", b"text")
        self.put("NOTA/NOTES.WAV", wav(1))
        found = U.memos(self.mnt)
        self.assertEqual([m["name"] for m in found], ["R0000001.WAV", "R0000002.WAV"])
        self.assertEqual([m["seconds"] for m in found], [2.0, 1.0])
        self.assertTrue(all(m["wav_ok"] for m in found))

    def test_a_damaged_memo_is_marked(self):
        self.put("NOTA/R0000001.WAV", b"not a wav at all")
        self.assertFalse(U.memos(self.mnt)[0]["wav_ok"])

    def test_no_nota_folder_is_no_memos(self):
        self.assertEqual(U.memos(self.mnt), [])

    def test_the_oldest_memo_goes_with_its_companions_and_only_those(self):
        self.put("NOTA/R0000001.WAV", wav(1))
        self.put("NOTA/R0000002.WAV", wav(1))
        self.put("NOTA/R0000001.TXT", b"a")
        self.put("NOTA/TX/R0000001.TXS", b"1|D|0||")
        self.put("NOTA/ORG/R0000001.OGS", b"1|Q|0||")
        self.put("NOTA/TX/R0000002.TXS", b"1|D|0||")
        self.put("NOTA/R0000010.WAV", wav(1))
        gone = U.delete_oldest_memo(self.mnt)
        self.assertEqual(
            gone,
            sorted(
                os.path.join("NOTA", p)
                for p in ("R0000001.WAV", "R0000001.TXT", "TX/R0000001.TXS", "ORG/R0000001.OGS")
            ),
        )
        self.assertEqual(
            [m["name"] for m in U.memos(self.mnt)], ["R0000002.WAV", "R0000010.WAV"]
        )
        self.assertTrue(os.path.exists(os.path.join(self.mnt, "NOTA/TX/R0000002.TXS")))

    def test_deleting_with_no_memo_removes_nothing(self):
        self.put("NOTA/LOG/FLD_0001.LOG", b"log")
        self.assertEqual(U.delete_oldest_memo(self.mnt), [])
        self.assertTrue(os.path.exists(os.path.join(self.mnt, "NOTA/LOG/FLD_0001.LOG")))


class FileTests(Card):
    def test_tree_lists_relative_paths_with_sizes(self):
        self.put("NOTA/R0000001.WAV", b"12345")
        self.put("NOTA/LOG/FLD_0001.LOG", b"ab")
        self.assertEqual(
            U.tree(self.mnt), {"NOTA/R0000001.WAV": 5, "NOTA/LOG/FLD_0001.LOG": 2}
        )

    def test_leftovers_of_the_rate_test_and_the_pull_are_removed(self):
        self.put("NOTA/USBT.BIN")
        self.put("NOTA/USBP.BIN")
        self.put("NOTA/R0000001.WAV")
        self.assertEqual(
            sorted(U.remove_leftovers(self.mnt)), ["NOTA/USBP.BIN", "NOTA/USBT.BIN"]
        )
        self.assertEqual(U.remove_leftovers(self.mnt), [])
        self.assertTrue(os.path.exists(os.path.join(self.mnt, "NOTA/R0000001.WAV")))

    def test_put_copies_to_the_published_name_and_proves_it(self):
        src = os.path.join(self.mnt, "src.bin")
        with open(src, "wb") as fh:
            fh.write(os.urandom(5000))
        os.makedirs(os.path.join(self.mnt, "NOTA"))
        got = U.put_file(self.mnt, src)
        self.assertEqual(got, {"put": "NOTA/FIRMWARE.BIN", "put_bytes": 5000, "put_equal": True})
        self.assertEqual(
            U.sha256_of(src), U.sha256_of(os.path.join(self.mnt, "NOTA/FIRMWARE.BIN"))
        )


class ScratchTests(Card):
    def test_the_test_files_go_to_nota_when_there_is_one_else_the_root(self):
        self.assertEqual(U.scratch_dir(self.mnt), self.mnt)
        os.makedirs(os.path.join(self.mnt, "NOTA"))
        self.assertEqual(U.scratch_dir(self.mnt), os.path.join(self.mnt, "NOTA"))

    def test_leftovers_are_found_in_the_root_too(self):
        self.put("USBT.BIN")
        self.put("NOTA/USBP.BIN")
        self.assertEqual(
            sorted(U.remove_leftovers(self.mnt)), ["NOTA/USBP.BIN", "USBT.BIN"]
        )

    def test_a_card_with_no_nota_folder_still_gets_the_rate_test_and_the_drive_is_ejected_after_any_error(self):
        import argparse
        from unittest import mock

        args = argparse.Namespace(
            wait=1, mib=1, no_rate=False, delete_oldest_memo=False, put=None, console=0
        )
        calls = []
        with mock.patch.object(U, "find_drive", return_value="/dev/nope"), mock.patch.object(
            U, "mount_point", return_value=(self.mnt, True)
        ), mock.patch.object(
            U, "eject", side_effect=lambda *a: calls.append("eject") or "eject"
        ), mock.patch.object(U, "rate_test", side_effect=OSError("boom")):
            result, code = U.do_drive(args)
        self.assertEqual(code, 1)
        self.assertEqual(calls, ["eject"])
        self.assertIn("boom", result["error"])
        self.assertEqual(result["eject"], "eject")
        self.assertFalse(result["ok"])

    def test_the_rate_test_runs_on_a_card_with_no_nota_folder(self):
        # O_DIRECT needs a real file system (tmpfs refuses it): use the user's cache directory
        base = os.path.expanduser("~/.cache")
        if not os.path.isdir(base):
            self.skipTest("no ~/.cache")
        with tempfile.TemporaryDirectory(dir=base) as mnt:
            got = U.rate_test(mnt, 1)
            self.assertTrue(got["read_back_equal"])
            self.assertEqual(os.listdir(mnt), [])


class DriveFinding(unittest.TestCase):
    def make(self, root, name, vendor, size):
        dev = os.path.join(root, name, "device")
        os.makedirs(dev)
        with open(os.path.join(dev, "vendor"), "w") as fh:
            fh.write(vendor + "\n")
        with open(os.path.join(root, name, "size"), "w") as fh:
            fh.write(f"{size}\n")

    def test_the_board_by_its_scsi_vendor_and_a_size(self):
        with tempfile.TemporaryDirectory() as root:
            self.make(root, "sda", "ATA", 1000)
            self.make(root, "sdb", "NOTA", 0)
            self.make(root, "sdc", "NOTA", 15000000)
            self.assertEqual(U.find_drive(1, sys_block=root), "/dev/sdc")

    def test_none_after_the_wait(self):
        with tempfile.TemporaryDirectory() as root:
            self.make(root, "sda", "ATA", 1000)
            clock = iter([0, 0.5, 2])
            self.assertIsNone(
                U.find_drive(1, sys_block=root, sleep=lambda s: None, now=lambda: next(clock))
            )

    def test_waits_until_it_appears(self):
        with tempfile.TemporaryDirectory() as root:
            ticks = []

            def sleep(_):
                ticks.append(1)
                if len(ticks) == 2:
                    self.make(root, "sdb", "NOTA", 100)

            self.assertEqual(
                U.find_drive(60, sys_block=root, sleep=sleep, now=lambda: len(ticks)),
                "/dev/sdb",
            )


class Result(unittest.TestCase):
    def test_saved_into_the_newest_run_folder_of_the_prefix(self):
        with tempfile.TemporaryDirectory() as runs:
            old = os.path.join(runs, "f10-usb-product-0001")
            new = os.path.join(runs, "f10-usb-product-0002")
            other = os.path.join(runs, "f10-usb-dev-0009")
            for i, d in enumerate((old, new, other)):
                os.makedirs(d)
                os.utime(d, (1000 + i, 1000 + i))
            path = U.save({"ok": True}, "f10-usb-product", "drive", runs=runs)
            self.assertTrue(path.startswith(new + os.sep))
            self.assertTrue(path.endswith("-drive.json"))
            with open(path) as fh:
                self.assertEqual(json.load(fh), {"ok": True})

    def test_no_folder_no_file(self):
        with tempfile.TemporaryDirectory() as runs:
            self.assertIsNone(U.save({}, "f10-usb-product", "drive", runs=runs))


class Eject(unittest.TestCase):
    class Res:
        def __init__(self, code=0, out="", err=""):
            self.returncode, self.stdout, self.stderr = code, out, err

    def test_eject_through_udisks_drive(self):
        calls = []

        def runner(*cmd):
            calls.append(cmd[0])
            if cmd[:2] == ("udisksctl", "info"):
                return self.Res(out="  Drive:  '/org/freedesktop/UDisks2/drives/NOTA_1'\n")
            return self.Res()

        self.assertEqual(U.eject("/dev/sdb", "/dev/sdb1", runner=runner), "eject")
        self.assertEqual(calls, ["udisksctl", "udisksctl", "gdbus"])

    def test_power_off_when_the_eject_is_refused_and_failure_is_named(self):
        def refuse(*cmd):
            if cmd[0] == "gdbus":
                return self.Res(1)
            if cmd[:2] == ("udisksctl", "info"):
                return self.Res(out="Drive: '/org/freedesktop/UDisks2/drives/X'\n")
            return self.Res()

        self.assertEqual(U.eject("/dev/sdb", "/dev/sdb1", runner=refuse), "power-off")

        def nothing_works(*cmd):
            if cmd[:2] == ("udisksctl", "power-off"):
                return self.Res(1, err="busy")
            return self.Res(1)

        self.assertEqual(
            U.eject("/dev/sdb", "/dev/sdb1", runner=nothing_works), "failed: busy"
        )


if __name__ == "__main__":
    unittest.main()
