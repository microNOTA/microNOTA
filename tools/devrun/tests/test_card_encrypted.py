# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the card step for an encrypted card: nothing mounted, `lsblk` sees nothing, `sudo dd` and
`recover.py` are run on the terminal, the logs come out of the plain image.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'

`dd` and the recovery tool are stood in for by the runner (the image is a committed fixture, the plain volume the tool's
own output with the fixture's test code, which protects nothing); `lsblk` and `7z` are stub scripts on PATH, but for one case
that runs the real `7z` on the fixture's FAT volume when it is installed.
"""

import os
import shutil
import stat
import subprocess
import sys
import types
import unittest
from unittest import mock

import support

K = support.load("card")
D = support.load("devrun")
RF = support.load("runfile")

FIXTURES = os.path.join(
    support.REPO, "crates", "core", "tests", "fixtures", "cardcrypt"
)
ENCRYPTED = os.path.join(FIXTURES, "encrypted.img")
PLAIN_VOLUME = os.path.join(FIXTURES, "plain-volume.img")
CODE = "000G-40R4-0M30-E209-185G-R38E-1W0"

LSBLK = """#!/bin/sh
PATH=/usr/bin:/bin
echo "lsblk $*" >> "$STUB_DIR/calls"
cat "$STUB_DIR/lsblk"
"""
SEVENZIP = """#!/bin/sh
PATH=/usr/bin:/bin
echo "7z $*" >> "$STUB_DIR/calls"
for a in "$@"; do case "$a" in -o*) dest="${a#-o}";; esac; done
if [ -e "$STUB_DIR/7z_fails" ]; then echo "ERROR: cannot open" >&2; exit 2; fi
mkdir -p "$dest" && cp -r "$STUB_DIR/fs/." "$dest/"
"""
RUNFILE = support.RUNFILE.replace('kind = "note"', 'kind = "card"\nencrypted = true')

try:
    import cryptography  # noqa: F401

    HAVE_CRYPTO = True
except ImportError:
    HAVE_CRYPTO = False


class Base(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.stub = os.path.join(self.root, "stub")
        self.bin = os.path.join(self.stub, "bin")
        self.run_dir = os.path.join(self.root, "run")
        os.makedirs(self.run_dir)
        for name, text in (("lsblk", LSBLK), ("7z", SEVENZIP)):
            path = support.write(os.path.join(self.bin, name), text)
            os.chmod(path, os.stat(path).st_mode | stat.S_IXUSR)
        support.write(os.path.join(self.stub, "lsblk"), "mmcblk0 disk \n")
        support.write(os.path.join(self.stub, "fs", "NOTA", "TELEM.TXT"), "T,1\n")
        support.write(
            os.path.join(self.stub, "fs", "NOTA", "LOG", "FLD_0001.LOG"), "S,1\n"
        )
        patcher = mock.patch.dict(
            os.environ, {"PATH": f"{self.bin}:/usr/bin:/bin", "STUB_DIR": self.stub}
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        self.rf = RF.load(support.write(os.path.join(self.root, "r.toml"), RUNFILE))
        self.ran, self.out, self.logged = [], [], []
        self.image = ENCRYPTED
        self.dd_rc, self.recover_rc = 0, 0

    def runner(self, argv, check=False):
        self.ran.append(list(argv))
        if argv[:2] == ["sudo", "dd"]:
            if self.dd_rc == 0:
                shutil.copyfile(self.image, argv[3][len("of=") :])
            return types.SimpleNamespace(returncode=self.dd_rc)
        if K.RECOVER in argv:
            if self.recover_rc != 0:
                return types.SimpleNamespace(returncode=self.recover_rc)
            if HAVE_CRYPTO:
                return subprocess.run([*argv, "--code", CODE], capture_output=True)
            shutil.copyfile(PLAIN_VOLUME, argv[-1])
            return types.SimpleNamespace(returncode=0)
        raise AssertionError(f"unexpected command {argv}")

    def env(self):
        return D.Env(
            input=lambda prompt="": None,
            sleep=lambda s: None,
            exists=lambda path: path == K.WHOLE,
            out=self.out.append,
            runner=self.runner,
            hooks={},
        )

    def copy(self, rf=None):
        return K.copy_logs(
            rf or self.rf,
            self.run_dir,
            lambda kind, text: self.logged.append((kind, text)),
            None,
            self.env(),
            encrypted=True,
        )

    def calls(self):
        try:
            with open(os.path.join(self.stub, "calls")) as fh:
                return fh.read().splitlines()
        except FileNotFoundError:
            return []

    def copied(self):
        top = os.path.join(self.run_dir, "card")
        return sorted(
            os.path.relpath(os.path.join(t, f), top)
            for t, _, fs in os.walk(top)
            for f in fs
        )


class EncryptedCardTest(Base):
    def test_nothing_usable_then_the_image_decrypted_and_the_logs_extracted(self):
        self.assertEqual(self.copy(), [])
        self.assertEqual(self.copied(), ["NOTA/LOG/FLD_0001.LOG", "NOTA/TELEM.TXT"])
        self.assertIn("lsblk -n -r -o NAME,TYPE,FSTYPE /dev/mmcblk0", self.calls())
        self.assertIn(
            "The computer finds no partition and no file system on the card.", self.out
        )
        image = os.path.join(self.run_dir, "image")
        dd, recover = self.ran
        self.assertEqual(
            dd,
            [
                "sudo",
                "dd",
                "if=/dev/mmcblk0",
                f"of={image}/card.img",
                "bs=1M",
                "count=512",
                "status=progress",
            ],
        )
        self.assertEqual(
            recover,
            [
                sys.executable,
                "-I",
                K.RECOVER,
                "decrypt",
                f"{image}/card.img",
                f"{image}/plain.img",
            ],
        )
        self.assertFalse(
            any("--code" in a for a in recover), "the code is typed, never passed"
        )

    def test_the_seven_zip_call_names_the_globs_and_the_run_folder(self):
        self.copy()
        sevenzip = [c for c in self.calls() if c.startswith("7z ")]
        card = os.path.join(self.run_dir, "card")
        plain = os.path.join(self.run_dir, "image", "plain.img")
        self.assertEqual(
            sevenzip, [f"7z x -y -o{card} {plain} NOTA/TELEM.TXT NOTA/LOG/FLD_*.LOG"]
        )

    def test_the_plain_image_is_as_long_as_the_volume_for_7z_and_short_again_after(
        self,
    ):
        sizes = []
        original = K.extract

        def spy(rf, plain_img, run_dir, env, log):
            sizes.append(os.path.getsize(plain_img))
            return original(rf, plain_img, run_dir, env, log)

        self.image = self.short_image(40)
        with mock.patch.object(K, "extract", spy):
            self.assertEqual(self.copy(), [])
        self.assertEqual(sizes, [65536], "the header's volume")
        self.assertEqual(
            os.path.getsize(os.path.join(self.run_dir, "image", "plain.img")),
            (40 - 8) * 512 if HAVE_CRYPTO else 65536,
        )

    def short_image(self, sectors):
        path = os.path.join(self.root, "short.img")
        with open(ENCRYPTED, "rb") as src, open(path, "wb") as dst:
            dst.write(src.read(sectors * 512))
        return path

    def test_a_partition_or_a_file_system_the_computer_finds_is_a_problem(self):
        support.write(
            os.path.join(self.stub, "lsblk"), "mmcblk0 disk \nmmcblk0p1 part vfat\n"
        )
        problems = self.copy()
        self.assertEqual(len(problems), 1)
        self.assertIn(
            "finds something on the encrypted card: mmcblk0p1 part vfat", problems[0]
        )

    def test_a_file_system_on_the_whole_card_is_a_problem_too(self):
        support.write(os.path.join(self.stub, "lsblk"), "mmcblk0 disk vfat\n")
        self.assertIn("mmcblk0 disk vfat", self.copy()[0])

    def test_a_card_that_never_appears_is_not_read(self):
        env = self.env()
        env.exists = lambda path: False
        problems = K.copy_logs(
            self.rf, self.run_dir, lambda *a: None, None, env, encrypted=True
        )
        self.assertIn("/dev/mmcblk0 did not appear", problems[0])
        self.assertEqual(self.ran, [])

    def test_a_failed_dd_stops_before_the_code_is_asked(self):
        self.dd_rc = 1
        problems = self.copy()
        self.assertEqual(problems, ["the card's image was not made (dd ended with 1)"])
        self.assertEqual(len(self.ran), 1)

    def test_a_plain_card_is_refused_before_the_code_is_asked(self):
        self.image = PLAIN_VOLUME
        problems = self.copy()
        self.assertEqual(len(problems), 1)
        self.assertIn("not readable as an encrypted card", problems[0])
        self.assertIn("plain card", problems[0])
        self.assertEqual(len(self.ran), 1)

    def test_a_refused_code_is_a_problem_and_nothing_is_extracted(self):
        self.recover_rc = 1
        problems = self.copy()
        self.assertIn(
            "the image was not decrypted (recover.py ended with 1", problems[0]
        )
        self.assertFalse([c for c in self.calls() if c.startswith("7z ")])

    def test_seven_zip_failing_is_a_problem(self):
        support.write(os.path.join(self.stub, "7z_fails"), "")
        self.assertIn("were not extracted", self.copy()[0])

    def test_no_glob_matching_is_a_problem(self):
        shutil.rmtree(os.path.join(self.stub, "fs"))
        os.makedirs(os.path.join(self.stub, "fs"))
        self.assertEqual(
            self.copy(),
            ["none of the run file's logs globs matched a file in the plain image"],
        )

    def test_the_card_is_never_mounted_or_emptied(self):
        self.copy()
        self.assertFalse(
            [c for c in self.calls() if "udisksctl" in c or "findmnt" in c]
        )

    def test_a_card_that_goes_back_says_so(self):
        later = RUNFILE.replace(
            "[[check]]", '[[step]]\nkind = "wait"\nseconds = 5\n\n[[check]]', 1
        )
        rf = RF.load(support.write(os.path.join(self.root, "later.toml"), later))
        self.copy(rf=rf)
        self.assertIn(
            "Put the card back into the board before the next step.", self.out
        )


@unittest.skipUnless(
    shutil.which("7z", path="/usr/bin:/bin:/usr/local/bin"), "7z is not installed"
)
class RealSevenZip(Base):
    """The fixture's plain volume is FAT12 with HELLO.TXT and DATA.BIN: the real 7z takes a file out of it."""

    def setUp(self):
        super().setUp()
        os.remove(os.path.join(self.bin, "7z"))
        text = RUNFILE.replace(
            'logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]', 'logs = ["HEL*.TXT"]'
        )
        self.rf = RF.load(support.write(os.path.join(self.root, "h.toml"), text))

    def test_hello_comes_out_byte_for_byte(self):
        self.assertEqual(self.copy(), [])
        with open(os.path.join(self.run_dir, "card", "HELLO.TXT"), "rb") as fh:
            data = fh.read()
        self.assertEqual(data, bytes((i * 31 + 72) % 256 for i in range(1300)))


class RunFileAndStep(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.addCleanup(self._tmp.cleanup)

    def load(self, text):
        return RF.load(support.write(os.path.join(self._tmp.name, "r.toml"), text))

    def test_encrypted_must_be_true_or_false(self):
        with self.assertRaises(RF.RunFileError) as ctx:
            self.load(RUNFILE.replace("encrypted = true", 'encrypted = "yes"'))
        self.assertIn("encrypted must be true or false", str(ctx.exception))

    def test_the_runbook_says_what_the_user_does(self):
        text = RF.runbook(self.load(RUNFILE))
        self.assertIn("CARD (encrypted)", text)
        self.assertIn("sudo dd", text)
        self.assertIn("recovery code", text)

    def test_the_step_hands_the_mode_to_the_hook_and_only_then(self):
        seen = []
        hook = types.SimpleNamespace(copy_logs=lambda *a, **kw: seen.append(kw) or [])
        ctx = types.SimpleNamespace(
            env=types.SimpleNamespace(hooks={"card": hook}),
            rf=None,
            run_dir="",
            log=lambda *a: None,
            board=None,
            fail=lambda text: None,
        )
        D.step_card(ctx, 1, {"kind": "card", "encrypted": True})
        D.step_card(ctx, 2, {"kind": "card"})
        self.assertEqual(seen, [{"encrypted": True}, {}])


if __name__ == "__main__":
    unittest.main()
