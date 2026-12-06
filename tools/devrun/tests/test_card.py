# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the card step with stub `udisksctl` and `findmnt` on PATH: read-only, copied, never written.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import stat
import unittest
from unittest import mock

import support

K = support.load("card")
D = support.load("devrun")
RF = support.load("runfile")

UDISKSCTL = """#!/bin/sh
PATH=/usr/bin:/bin
echo "udisksctl $*" >> "$STUB_DIR/calls"
case "$1" in
  mount)
    if [ -e "$STUB_DIR/mount_fails" ]; then echo "Error mounting: busy" >&2; exit 1; fi
    case " $* " in *" -o ro "*) ;; *) if [ -e "$STUB_DIR/options_rw" ]; then cp "$STUB_DIR/options_rw" "$STUB_DIR/options"; fi;; esac
    if [ -e "$STUB_DIR/rw_mount_fails" ] && ! case " $* " in *" -o ro "*) true;; *) false;; esac; then echo "Error mounting: read-only filesystem" >&2; exit 1; fi
    touch "$STUB_DIR/mounted"; echo "Mounted /dev/mmcblk0p1 at $(cat "$STUB_DIR/mountpoint")."; exit 0;;
  unmount)
    if [ -e "$STUB_DIR/unmount_fails" ]; then echo "Error unmounting: target is busy" >&2; exit 1; fi
    rm -f "$STUB_DIR/mounted"; exit 0;;
esac
exit 2
"""
FINDMNT = """#!/bin/sh
PATH=/usr/bin:/bin
echo "findmnt $*" >> "$STUB_DIR/calls"
if [ -e "$STUB_DIR/mounted" ] || [ -e "$STUB_DIR/premounted" ]; then
  printf '%s %s %s\\n' "$(cat "$STUB_DIR/mountpoint_raw")" "$(cat "$STUB_DIR/options")" "$(cat "$STUB_DIR/label")"
  exit 0
fi
exit 1
"""
RUNFILE = support.RUNFILE.replace('kind = "note"', 'kind = "card"').replace(
    "[run]\n", "[run]\nkeep_card = true\n", 1
)  # the older tests read a card and leave it as it was
WIPE_RUNFILE = support.RUNFILE.replace('kind = "note"', 'kind = "card"')  # the default: the card is emptied after its logs are copied


class Base(unittest.TestCase):
    """The stub card and its helpers; the tests are CardTest's and WipeTest's."""

    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.stub = os.path.join(self.root, "stub")
        self.bin = os.path.join(self.stub, "bin")
        self.mount = os.path.join(self.root, "media", "asdfg")
        self.run_dir = os.path.join(self.root, "run")
        os.makedirs(self.run_dir)
        for name, text in (("udisksctl", UDISKSCTL), ("findmnt", FINDMNT)):
            path = support.write(os.path.join(self.bin, name), text)
            os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)
        support.write(os.path.join(self.mount, "NOTA", "TELEM.TXT"), "T,1\n")
        support.write(os.path.join(self.mount, "NOTA", "LOG", "FLD_0001.LOG"), "S,1\n")
        support.write(os.path.join(self.mount, "NOTA", "LOG", "FLD_0002.LOG"), "S,2\n")
        support.write(os.path.join(self.mount, "NOTA", "REC", "R0000001.WAV"), "RIFF")
        self.set_mount(self.mount)
        self.options, self.label = "ro,nosuid,nodev,relatime", "asdfg"
        self.sleeps, self.out, self.prompts, self.logged = [], [], [], []
        self.device = [True]
        patcher = mock.patch.dict(os.environ, {"PATH": self.bin, "STUB_DIR": self.stub})
        patcher.start()
        self.addCleanup(patcher.stop)
        self.rf = RF.load(support.write(os.path.join(self.root, "r.toml"), RUNFILE))

    # the stub's state
    def set_mount(self, path):
        support.write(os.path.join(self.stub, "mountpoint"), path)
        support.write(
            os.path.join(self.stub, "mountpoint_raw"), path.replace(" ", "\\x20")
        )

    @property
    def options(self):
        return None

    @options.setter
    def options(self, v):
        support.write(os.path.join(self.stub, "options"), v)

    @property
    def label(self):
        return None

    @label.setter
    def label(self, v):
        support.write(os.path.join(self.stub, "label"), v)

    def flag(self, name):
        support.write(os.path.join(self.stub, name), "")

    def calls(self):
        try:
            with open(os.path.join(self.stub, "calls")) as fh:
                return fh.read().splitlines()
        except FileNotFoundError:
            return []

    def env(self, answers=None):
        def exists(path):
            self.assertEqual(path, "/dev/mmcblk0p1")
            return self.device.pop(0) if len(self.device) > 1 else self.device[0]

        def inp(prompt=""):
            self.prompts.append(prompt)
            if answers:
                raise answers

        return D.Env(
            input=inp,
            sleep=self.sleeps.append,
            exists=exists,
            out=self.out.append,
            hooks={},
        )

    def copy(self, rf=None, board=None, answers=None):
        return K.copy_logs(
            rf or self.rf,
            self.run_dir,
            lambda kind, text: self.logged.append((kind, text)),
            board,
            self.env(answers),
        )

    def copied(self):
        names = []
        for top, _, files in os.walk(os.path.join(self.run_dir, "card")):
            names += [
                os.path.relpath(os.path.join(top, f), self.run_dir) for f in files
            ]
        return sorted(names)

    def mount_listing(self):
        return sorted(
            (
                os.path.relpath(os.path.join(t, f), self.mount),
                os.stat(os.path.join(t, f)).st_mtime_ns,
            )
            for t, _, fs in os.walk(self.mount)
            for f in fs
        )



class CardTest(Base):
    # ------------------------------------------------------------------ tests
    def test_it_mounts_read_only_copies_the_globs_and_unmounts(self):
        before = self.mount_listing()
        self.assertEqual(self.copy(), [])
        self.assertEqual(
            self.copied(),
            [
                "card/NOTA/LOG/FLD_0001.LOG",
                "card/NOTA/LOG/FLD_0002.LOG",
                "card/NOTA/TELEM.TXT",
            ],
        )
        calls = self.calls()
        self.assertIn("udisksctl mount -b /dev/mmcblk0p1 -o ro", calls)
        self.assertEqual(calls[-1], "udisksctl unmount -b /dev/mmcblk0p1")
        self.assertFalse(os.path.exists(os.path.join(self.stub, "mounted")))
        self.assertEqual(self.mount_listing(), before, "the card was not touched")
        with open(os.path.join(self.run_dir, "card/NOTA/TELEM.TXT")) as fh:
            self.assertEqual(fh.read(), "T,1\n")
        text = "\n".join(t for _, t in self.logged)
        self.assertRegex(text, r"copied NOTA/TELEM.TXT 4 B sha256 [0-9a-f]{64}")
        self.assertIn("Press Enter", self.prompts[0])

    def test_the_reader_may_take_a_while_to_show_the_card(self):
        self.device = [False, False, False, True]
        self.assertEqual(self.copy(), [])
        self.assertEqual(self.sleeps, [1, 1, 1])

    def test_a_card_that_never_appears_fails_without_touching_udisks(self):
        self.device = [False]
        problems = self.copy()
        self.assertEqual(len(problems), 1)
        self.assertIn("did not appear", problems[0])
        self.assertEqual(self.calls(), [])
        self.assertEqual(len(self.sleeps), K.WAIT_S)

    def test_a_mount_that_is_not_read_only_is_unmounted_and_fails_the_run(self):
        self.options = "rw,nosuid,nodev,relatime"
        problems = self.copy()
        self.assertTrue(any("read-write" in p for p in problems), problems)
        self.assertEqual(self.copied(), [])
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")
        self.assertFalse(os.path.exists(os.path.join(self.stub, "mounted")))

    def test_an_option_that_merely_contains_ro_is_not_read_only(self):
        self.options = "rw,errors=remount-ro,nosuid"
        self.assertTrue(any("read-write" in p for p in self.copy()))
        self.assertEqual(self.copied(), [])

    def test_a_card_someone_else_mounted_read_write_is_not_touched(self):
        self.flag("premounted")
        self.options = "rw,relatime"
        problems = self.copy()
        self.assertTrue(
            any("read-write" in p and "something else" in p for p in problems)
        )
        self.assertFalse(any(c.startswith("udisksctl") for c in self.calls()))
        self.assertEqual(self.copied(), [])

    def test_a_card_someone_else_mounted_read_only_is_used_and_left_mounted(self):
        self.flag("premounted")
        self.assertEqual(self.copy(), [])
        self.assertEqual(len(self.copied()), 3)
        self.assertFalse(any(c.startswith("udisksctl") for c in self.calls()))

    def test_the_label_is_checked_and_a_wrong_card_is_not_read(self):
        self.label = "OTHER"
        problems = self.copy(board={"card_label": "asdfg"})
        self.assertTrue(
            any("'OTHER'" in p and "'asdfg'" in p for p in problems), problems
        )
        self.assertEqual(self.copied(), [])
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")

    def test_a_card_without_a_volume_label_is_read_when_no_label_is_asked_for(self):
        self.label = ""
        self.assertEqual(self.copy(), [])
        self.assertEqual(len(self.copied()), 3)

    def test_the_label_comes_from_the_board_file(self):
        self.label = "MYCARD"
        self.assertEqual(self.copy(board={"card_label": "MYCARD"}), [])
        self.assertEqual(len(self.copied()), 3)

    def test_a_mount_point_with_a_space_is_unescaped(self):
        spaced = os.path.join(self.root, "media", "my card")
        os.rename(self.mount, spaced)
        self.set_mount(spaced)
        self.assertEqual(self.copy(), [])
        self.assertEqual(len(self.copied()), 3)

    def test_a_failed_mount_is_a_problem_with_the_message(self):
        self.flag("mount_fails")
        problems = self.copy()
        self.assertIn("could not mount the card: Error mounting: busy", problems[0])
        self.assertEqual(self.copied(), [])

    def test_a_missing_udisksctl_is_a_problem_not_a_crash(self):
        os.remove(os.path.join(self.bin, "udisksctl"))
        os.remove(os.path.join(self.bin, "findmnt"))
        problems = self.copy()
        self.assertTrue(any("could not mount" in p for p in problems), problems)

    def test_globs_that_match_nothing_fail_the_step(self):
        os.remove(os.path.join(self.mount, "NOTA", "TELEM.TXT"))
        for n in ("FLD_0001.LOG", "FLD_0002.LOG"):
            os.remove(os.path.join(self.mount, "NOTA", "LOG", n))
        problems = self.copy()
        self.assertTrue(any("none of the run file's logs globs" in p for p in problems))
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")

    def test_one_glob_without_a_match_is_logged_and_the_rest_is_copied(self):
        os.remove(os.path.join(self.mount, "NOTA", "TELEM.TXT"))
        self.assertEqual(self.copy(), [])
        self.assertIn("no file matches NOTA/TELEM.TXT", [t for _, t in self.logged])

    def test_an_unmount_that_fails_is_reported(self):
        self.flag("unmount_fails")
        problems = self.copy()
        self.assertTrue(
            any("could not unmount" in p and "busy" in p for p in problems), problems
        )
        self.assertEqual(len(self.copied()), 3)

    def test_input_closed_is_a_problem(self):
        problems = self.copy(answers=EOFError())
        self.assertIn("needs a terminal", problems[0])
        self.assertEqual(self.calls(), [])

    def test_it_says_when_to_put_the_card_back(self):
        later = RUNFILE.replace(
            "[[check]]", '[[step]]\nkind = "wait"\nseconds = 5\n\n[[check]]', 1
        )
        rf = RF.load(support.write(os.path.join(self.root, "later.toml"), later))
        self.copy(rf=rf)
        self.assertIn(
            "Put the card back into the board before the next step.", self.out
        )
        self.out.clear()
        self.copy()  # the card is the last step (only a note after it): nothing to say
        self.assertNotIn(
            "Put the card back into the board before the next step.", self.out
        )

    def test_every_mount_asks_for_read_only_and_nothing_else_writes(self):
        self.copy()
        mounts = [c for c in self.calls() if c.startswith("udisksctl mount")]
        self.assertEqual(mounts, ["udisksctl mount -b /dev/mmcblk0p1 -o ro"])
        self.assertTrue(
            all(
                c.split()[1] in ("mount", "unmount", "-n") or c.startswith("findmnt")
                for c in self.calls()
            )
        )


if __name__ == "__main__":
    unittest.main()


class WipeTest(Base):
    """The card is emptied after its logs are copied (the user's decision of 2026-11-19), and only then."""

    def setUp(self):
        super().setUp()
        self.rf = RF.load(support.write(os.path.join(self.root, "w.toml"), WIPE_RUNFILE))
        support.write(os.path.join(self.stub, "options_rw"), "rw,nosuid,nodev,relatime")
        support.write(os.path.join(self.mount, "FIRMWARE.BIN"), "x")
        os.makedirs(os.path.join(self.mount, "OTHER", "DEEP"))
        support.write(os.path.join(self.mount, "OTHER", "DEEP", "f.bin"), "y")

    def remaining(self):
        return sorted(os.listdir(self.mount))

    def mounts(self):
        return [c for c in self.calls() if c.startswith("udisksctl mount")]

    def test_the_logs_are_copied_first_then_everything_is_deleted(self):
        self.assertEqual(self.copy(), [])
        self.assertEqual(len(self.copied()), 3)
        self.assertEqual(self.remaining(), [])
        self.assertEqual(
            self.mounts(),
            ["udisksctl mount -b /dev/mmcblk0p1 -o ro", "udisksctl mount -b /dev/mmcblk0p1"],
        )
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")
        self.assertIn("The card is empty now", " ".join(self.out))
        text = "\n".join(t for _, t in self.logged)
        self.assertRegex(text, r"deleted 3 entries of the card's root")
        copy_at = text.index("copied NOTA/TELEM.TXT")
        self.assertLess(copy_at, text.index("deleted 3 entries"))

    def test_the_first_mount_is_still_read_only_and_nothing_is_deleted_before_the_copy(self):
        seen = []
        original = K.copy_files

        def spy(rf, mount, run_dir, log):
            seen.append(sorted(os.listdir(mount)))
            return original(rf, mount, run_dir, log)

        with mock.patch.object(K, "copy_files", spy):
            self.copy()
        self.assertEqual(seen, [["FIRMWARE.BIN", "NOTA", "OTHER"]])

    def test_keep_card_keeps_everything(self):
        rf = RF.load(support.write(os.path.join(self.root, "k.toml"), RUNFILE))
        self.assertEqual(self.copy(rf=rf), [])
        self.assertEqual(self.remaining(), ["FIRMWARE.BIN", "NOTA", "OTHER"])
        self.assertEqual(self.mounts(), ["udisksctl mount -b /dev/mmcblk0p1 -o ro"])

    def test_a_card_that_goes_back_to_the_board_for_more_steps_is_not_emptied(self):
        later = WIPE_RUNFILE.replace("[[check]]", '[[step]]\nkind = "wait"\nseconds = 5\n\n[[check]]', 1)
        rf = RF.load(support.write(os.path.join(self.root, "later.toml"), later))
        self.assertEqual(self.copy(rf=rf), [])
        self.assertEqual(self.remaining(), ["FIRMWARE.BIN", "NOTA", "OTHER"])
        self.assertEqual(len(self.mounts()), 1)

    def test_a_copy_that_failed_leaves_the_card_alone(self):
        for n in ("FLD_0001.LOG", "FLD_0002.LOG"):
            os.remove(os.path.join(self.mount, "NOTA", "LOG", n))
        os.remove(os.path.join(self.mount, "NOTA", "TELEM.TXT"))
        problems = self.copy()
        self.assertTrue(any("none of the run file's logs globs" in p for p in problems))
        self.assertIn("FIRMWARE.BIN", self.remaining())
        self.assertEqual(len(self.mounts()), 1)

    def test_a_wrong_label_leaves_the_card_alone(self):
        self.label = "OTHER"
        problems = self.copy(board={"card_label": "asdfg"})
        self.assertTrue(problems)
        self.assertIn("NOTA", self.remaining())
        self.assertEqual(len(self.mounts()), 1)

    def test_a_card_mounted_by_something_else_is_not_emptied(self):
        self.flag("premounted")
        self.assertEqual(self.copy(), [])
        self.assertIn("NOTA", self.remaining())
        self.assertFalse(any(c.startswith("udisksctl") for c in self.calls()))
        self.assertIn("mounted by something else", "\n".join(t for _, t in self.logged))

    def test_a_card_without_a_nota_folder_is_left_alone_and_the_run_does_not_fail(self):
        import shutil

        # the logs must still be found to get as far as the wipe: keep them in another place the globs match
        os.rename(os.path.join(self.mount, "NOTA"), os.path.join(self.mount, "NOTA-X"))
        rf = RF.load(
            support.write(
                os.path.join(self.root, "x.toml"),
                WIPE_RUNFILE.replace('logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]', 'logs = ["NOTA-X/TELEM.TXT"]'),
            )
        )
        self.assertEqual(self.copy(rf=rf), [])
        self.assertIn("NOTA-X", self.remaining())
        self.assertIn("no NOTA folder", " ".join(self.out))
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")
        shutil.rmtree(os.path.join(self.mount, "NOTA-X"))

    def test_a_read_write_mount_that_fails_is_a_problem_and_nothing_is_deleted(self):
        self.flag("rw_mount_fails")
        problems = self.copy()
        self.assertTrue(any("could not be emptied" in p for p in problems), problems)
        self.assertIn("NOTA", self.remaining())

    def test_a_mount_that_is_not_rw_is_not_touched(self):
        support.write(os.path.join(self.stub, "options_rw"), "ro,nosuid")
        problems = self.copy()
        self.assertTrue(any("not rw" in p for p in problems), problems)
        self.assertIn("NOTA", self.remaining())
        self.assertEqual(self.calls()[-1], "udisksctl unmount -b /dev/mmcblk0p1")

    def test_a_symlink_on_the_card_is_unlinked_never_followed(self):
        outside = support.write(os.path.join(self.root, "precious", "keep.txt"), "mine")
        os.symlink(os.path.dirname(outside), os.path.join(self.mount, "LINK"))
        os.symlink(outside, os.path.join(self.mount, "FILELINK"))
        self.assertEqual(self.copy(), [])
        self.assertEqual(self.remaining(), [])
        self.assertTrue(os.path.isfile(outside), "what a link pointed at is still there")

    def test_the_wipe_refuses_a_mount_point_that_is_no_card_path(self):
        for path in ("/", "/tmp", "/home"):
            with self.assertRaises(OSError, msg=path):
                K.empty_folder(path, lambda *a: None)

    def test_an_unmount_that_fails_after_the_wipe_is_reported(self):
        self.flag("unmount_fails")
        problems = self.copy()
        self.assertTrue(any("could not unmount" in p for p in problems), problems)
        self.assertIn("NOTA", self.remaining(), "no wipe after a first unmount that failed")

    def test_the_run_file_key(self):
        self.assertFalse(self.rf.keep_card)
        bad = WIPE_RUNFILE.replace("[run]\n", '[run]\nkeep_card = "yes"\n', 1)
        with self.assertRaises(RF.RunFileError):
            RF.load(support.write(os.path.join(self.root, "b.toml"), bad))
