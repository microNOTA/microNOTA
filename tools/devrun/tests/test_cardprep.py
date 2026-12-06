# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of `cardprep.py`: the actions on a folder that stands for the card, and the mount around them with a stand-in for
`card.py`'s helpers. Nothing mounts a device and nothing allocates a card's worth of bytes.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import argparse
import contextlib
import io
import os
import unittest
import unittest.mock

import support

P = support.load("cardprep")
MIB = 1024 * 1024


def args(**kw):
    base = dict(init=False, firmware=None, fill=False, unfill=False, clear_upd=False)
    return argparse.Namespace(**{**base, **kw})


class OnAFolder(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.addCleanup(self._tmp.cleanup)
        self.mount = os.path.join(self._tmp.name, "card")
        for rel in (
            "UPD/NEW.BIN",
            "UPD/NEW.TMP",
            "UPD/OLD.BIN",
            "UPD/PLAN.TXT",
            "FIRMWARE.BIN",
            "TELEM.TXT",
        ):
            support.write(os.path.join(self.mount, "NOTA", rel), rel)
        self.said = []
        self.image = support.write(
            os.path.join(self._tmp.name, "v0.2.0-a.bin"), "x" * 1000
        )

    def has(self, rel):
        return os.path.exists(os.path.join(self.mount, rel))

    def test_clear_upd_removes_the_images_and_keeps_the_plan_and_the_rest(self):
        P.apply(self.mount, args(clear_upd=True), self.said.append)
        for rel in ("UPD/NEW.BIN", "UPD/NEW.TMP", "UPD/OLD.BIN", "FIRMWARE.BIN"):
            self.assertFalse(self.has(f"NOTA/{rel}"), rel)
        for rel in ("UPD/PLAN.TXT", "TELEM.TXT"):
            self.assertTrue(self.has(f"NOTA/{rel}"), rel)
        self.assertEqual(self.said, ["update files deleted: 4"])

    def test_firmware_replaces_the_file_with_the_images_bytes(self):
        P.apply(self.mount, args(firmware=self.image), self.said.append)
        with open(
            os.path.join(self.mount, "NOTA", "FIRMWARE.BIN"), encoding="utf-8"
        ) as fh:
            self.assertEqual(fh.read(), "x" * 1000)
        self.assertEqual(self.said, ["NOTA/FIRMWARE.BIN written: 1000 bytes"])

    def test_firmware_refuses_an_empty_or_a_huge_file(self):
        empty = support.write(os.path.join(self._tmp.name, "empty.bin"), "")
        with self.assertRaises(OSError):
            P.apply(self.mount, args(firmware=empty), self.said.append)
        huge = os.path.join(self._tmp.name, "huge.bin")
        with open(huge, "wb") as fh:
            fh.truncate(P.FIRMWARE_MAX + 1)
        with self.assertRaises(OSError):
            P.apply(self.mount, args(firmware=huge), self.said.append)

    def test_a_folder_without_nota_is_not_a_microNOTA_card_and_nothing_changes(self):
        other = os.path.join(self._tmp.name, "other")
        support.write(os.path.join(other, "photos", "a.jpg"), "x")
        with self.assertRaises(OSError) as ctx:
            P.apply(other, args(clear_upd=True, fill=True), self.said.append)
        self.assertIn("no NOTA folder", str(ctx.exception))
        self.assertEqual(os.listdir(other), ["photos"])

    def test_init_makes_the_nota_folder_on_an_empty_card_only(self):
        empty = os.path.join(self._tmp.name, "empty")
        support.write(os.path.join(empty, ".Trash-1000", "x"), "x")
        os.makedirs(os.path.join(empty, "System Volume Information"))
        P.apply(empty, args(init=True, firmware=self.image), self.said.append)
        self.assertTrue(os.path.isfile(os.path.join(empty, "NOTA", "FIRMWARE.BIN")))
        used = os.path.join(self._tmp.name, "used")
        support.write(os.path.join(used, "photos", "a.jpg"), "x")
        with self.assertRaises(OSError):
            P.apply(used, args(init=True, firmware=self.image), self.said.append)
        self.assertEqual(os.listdir(used), ["photos"])

    def test_without_init_an_empty_card_is_still_refused(self):
        empty = os.path.join(self._tmp.name, "empty")
        os.makedirs(empty)
        with self.assertRaises(OSError):
            P.apply(empty, args(firmware=self.image), self.said.append)
        self.assertEqual(os.listdir(empty), [])

    def test_fill_allocates_pieces_of_two_gibibytes_and_leaves_eight_mebibytes(self):
        free = [7 * 1024 * MIB + 100 * MIB]
        calls = []

        def allocate(fd, offset, size):
            calls.append((offset, size))
            free[0] -= size

        left = P.fill(
            self.mount, self.said.append, free=lambda _: free[0], allocate=allocate
        )
        self.assertEqual(left, 8 * MIB)
        self.assertEqual([c[1] for c in calls], [2048 * MIB] * 3 + [1116 * MIB])
        self.assertEqual(sum(c[1] for c in calls), 7 * 1024 * MIB + 100 * MIB - 8 * MIB)
        self.assertTrue(
            all(c[1] < 4 * 1024 * MIB for c in calls),
            "FAT32 holds 4 GiB less one byte in a file",
        )
        self.assertEqual(
            sorted(P.fill_names(self.mount)),
            [f"FILL{n:04d}.BIN" for n in range(len(calls))],
        )

    def test_fill_on_a_card_that_is_already_nearly_full_makes_nothing(self):
        left = P.fill(
            self.mount,
            self.said.append,
            free=lambda _: 4 * MIB,
            allocate=lambda *a: self.fail("allocated"),
        )
        self.assertEqual(left, 4 * MIB)
        self.assertEqual(P.fill_names(self.mount), [])

    def test_fill_leaves_less_than_the_updates_room(self):
        self.assertLess(P.FILL_LEAVE, 16 * MIB)

    def test_unfill_removes_only_the_filler_files(self):
        for n in range(2):
            support.write(os.path.join(self.mount, f"FILL{n:04d}.BIN"), "")
        support.write(os.path.join(self.mount, "FILLED.TXT"), "keep")
        P.apply(self.mount, args(unfill=True), self.said.append)
        self.assertEqual(P.fill_names(self.mount), [])
        self.assertTrue(self.has("FILLED.TXT"))
        self.assertTrue(self.has("NOTA/UPD/PLAN.TXT"))
        self.assertEqual(self.said, ["filler files deleted: 2"])

    def test_the_actions_run_in_the_order_clear_unfill_firmware_fill(self):
        order = []
        with unittest.mock.patch.multiple(
            P,
            clear_upd=lambda m, s: order.append("clear"),
            unfill=lambda m, s: order.append("unfill"),
            put_firmware=lambda m, f, s: order.append("firmware"),
            fill=lambda m, s: order.append("fill"),
        ):
            P.apply(
                self.mount,
                args(clear_upd=True, unfill=True, firmware="f", fill=True),
                print,
            )
        self.assertEqual(order, ["clear", "unfill", "firmware", "fill"])


class TheMount(unittest.TestCase):
    """`run` over a stand-in for `card.py`: the card is mounted read-write when nobody mounted it, and unmounted again."""

    class Card:
        DEVICE = "/dev/mmcblk0p1"
        WAIT_S = 1

        def __init__(self, mount, options, premounted=False, device=True, mount_rc=0):
            self.mount, self.options, self.premounted = mount, options, premounted
            self.device, self.mount_rc = device, mount_rc
            self.mounted, self.calls = premounted, []

        def wait_for_device(self, env):
            return self.device

        def mount_info(self, env):
            return (self.mount, self.options.split(","), "") if self.mounted else None

        def run_tool(self, env, argv):
            self.calls.append(argv[:2])
            if argv[:2] == ["udisksctl", "mount"] and self.mount_rc == 0:
                self.mounted = True
            return self.mount_rc, "", "busy" if self.mount_rc else ""

        def first_line(self, text):
            return text

        def unmount(self, env, log):
            self.calls.append(["unmount"])
            self.mounted = False
            return []

    def setUp(self):
        self._tmp = support.tmpdir()
        self.addCleanup(self._tmp.cleanup)
        self.mount = os.path.join(self._tmp.name, "card")
        support.write(os.path.join(self.mount, "NOTA", "UPD", "OLD.BIN"), "old")

    def go(self, card, **kw):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = P.run(args(clear_upd=True, **kw), card, None)
        return code, out.getvalue()

    def test_it_mounts_read_write_acts_and_unmounts(self):
        card = self.Card(self.mount, "rw,nosuid")
        code, out = self.go(card)
        self.assertEqual(code, 0, out)
        self.assertEqual(card.calls, [["udisksctl", "mount"], ["unmount"]])
        self.assertFalse(
            os.path.exists(os.path.join(self.mount, "NOTA", "UPD", "OLD.BIN"))
        )
        self.assertIn("done: the card can go back into the board", out)

    def test_a_read_only_mount_changes_nothing_and_is_unmounted(self):
        card = self.Card(self.mount, "ro,nosuid")
        code, out = self.go(card)
        self.assertEqual(code, 1)
        self.assertTrue(
            os.path.exists(os.path.join(self.mount, "NOTA", "UPD", "OLD.BIN"))
        )
        self.assertEqual(card.calls[-1], ["unmount"])
        self.assertIn("not mounted read-write", out)

    def test_a_card_someone_else_mounted_read_write_is_used_and_left_mounted(self):
        card = self.Card(self.mount, "rw", premounted=True)
        code, _ = self.go(card)
        self.assertEqual((code, card.calls, card.mounted), (0, [], True))

    def test_no_device_and_a_failing_mount_are_said_in_words(self):
        code, out = self.go(self.Card(self.mount, "rw", device=False))
        self.assertEqual(code, 1)
        self.assertIn("did not appear", out)
        code, out = self.go(self.Card(self.mount, "rw", mount_rc=1))
        self.assertEqual(code, 1)
        self.assertIn("could not mount the card: busy", out)

    def test_a_card_without_nota_is_left_alone_and_unmounted(self):
        other = os.path.join(self._tmp.name, "other")
        support.write(os.path.join(other, "a.txt"), "x")
        card = self.Card(other, "rw")
        code, out = self.go(card)
        self.assertEqual(code, 1)
        self.assertIn("no NOTA folder", out)
        self.assertEqual(card.calls[-1], ["unmount"])
        self.assertEqual(os.listdir(other), ["a.txt"])


class TheCommandLine(unittest.TestCase):
    def test_no_action_and_fill_with_unfill_are_refused(self):
        for argv in ([], ["--fill", "--unfill"], ["--firmware", "/no/such/file"]):
            with (
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as ctx,
            ):
                P.main(argv)
            self.assertEqual(ctx.exception.code, 2, argv)


if __name__ == "__main__":
    unittest.main()
