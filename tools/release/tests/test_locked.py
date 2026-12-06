# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/release/locked.sh.

python3 -I -m unittest discover -s tools/release/tests -p 'test_locked.py'

The script is run on a synthetic bootloader (`--bootloader`, so nothing is built) with three throwaway RSA-3072 keys made in a
temporary folder (espsecure of the IDF python env under `.embuild`; the cases are skipped where it is absent, as on CI's host
job). The public halves of the throwaway keys stand in for `keys/*.pub.pem` (`--project-pub`, `--backup-pub`), so the result is
judged against keys that exist only for the test, and no real key is read.
"""

import glob
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(RELEASE))
SCRIPT = os.path.join(RELEASE, "locked.sh")


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


IC = load("locked_imagecheck", os.path.join(RELEASE, "imagecheck.py"))
FIXTURES = load("locked_fixtures", os.path.join(HERE, "fixtures", "make_fixtures.py"))


def esp_python():
    found = sorted(
        glob.glob(
            os.path.join(
                ROOT, ".embuild", "espressif", "python_env", "*", "bin", "python"
            )
        )
    )
    return found[-1] if found else None


@unittest.skipUnless(esp_python(), "espsecure is not in .embuild")
class LockedScript(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.py = esp_python()
        for name in ("proj", "back", "other"):
            key = os.path.join(cls.dir.name, name + ".pem")
            cls.espsecure(
                "generate-signing-key", "--version", "2", "--scheme", "rsa3072", key
            )
            cls.espsecure(
                "extract-public-key",
                "--version",
                "2",
                "--keyfile",
                key,
                os.path.join(cls.dir.name, name + ".pub.pem"),
            )

    @classmethod
    def tearDownClass(cls):
        cls.dir.cleanup()

    @classmethod
    def espsecure(cls, *args):
        subprocess.run(
            [cls.py, "-m", "espsecure", *args], check=True, capture_output=True
        )

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def key(self, name):
        return os.path.join(self.dir.name, name + ".pem")

    def pub(self, name):
        return os.path.join(self.dir.name, name + ".pub.pem")

    def bootloader(self, size=24000, name="boot.bin"):
        path = os.path.join(self.tmp.name, name)
        with open(path, "wb") as f:
            f.write(FIXTURES.image(bytes(range(256)) * (size // 256)))
        return path

    def run_script(self, *args, root=None):
        env = dict(os.environ, NOTA_ESP_PYTHON=self.py)
        extra = ["--root", root] if root else []
        run = subprocess.run(
            ["bash", SCRIPT, *args, *extra],
            capture_output=True,
            text=True,
            env=env,
            cwd=self.tmp.name,
        )
        return run.returncode, run.stdout, run.stderr

    def sign(self, out, project="proj", backup="back", boot=None, **keys):
        return self.run_script(
            "sign",
            "--project-key", keys.get("project_key", self.key(project)),
            "--backup-key", keys.get("backup_key", self.key(backup)),
            "--project-pub", self.pub("proj"),
            "--backup-pub", self.pub("back"),
            "--bootloader", boot or self.bootloader(),
            "--out", out,
        )  # fmt: skip

    def test_sign_writes_a_bootloader_with_both_blocks_and_its_source(self):
        out = os.path.join(self.tmp.name, "locked")
        code, stdout, err = self.sign(out)
        self.assertEqual((code, err), (0, "")) if False else self.assertEqual(
            code, 0, err
        )
        with open(os.path.join(out, "bootloader.bin"), "rb") as f:
            data = f.read()
        keys = IC.signed_by(data)
        for name in ("proj", "back"):
            with open(self.pub(name), encoding="ascii") as f:
                self.assertIn(IC.key_digest(f.read()), keys, name)
        self.assertEqual(len(keys), 2)
        self.assertEqual(len(data) % 4096, 0)
        with open(os.path.join(out, "SOURCE.txt"), encoding="utf-8") as f:
            source = f.read()
        for line in (
            "commit: ",
            "idf: ",
            "profile: release-lk",
            "sdkconfig.locked sha256: ",
            "project key digest: ",
            "backup key digest: ",
        ):
            self.assertIn(line, source)
        self.assertIn("wrote", stdout)

    def test_the_result_passes_check_locked_and_one_block_less_does_not(self):
        out = os.path.join(self.tmp.name, "locked")
        self.assertEqual(self.sign(out)[0], 0)
        manifest = os.path.join(RELEASE, "manifest.py")
        keys = ["--project-key", self.pub("proj"), "--backup-key", self.pub("back")]
        ok = subprocess.run(
            [
                sys.executable,
                "-I",
                manifest,
                "check-locked",
                os.path.join(out, "bootloader.bin"),
                *keys,
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(ok.returncode, 0, ok.stderr)
        one = os.path.join(self.tmp.name, "one.bin")
        self.espsecure(
            "sign-data",
            "--version",
            "2",
            "--keyfile",
            self.key("proj"),
            "--output",
            one,
            self.bootloader(),
        )
        bad = subprocess.run(
            [sys.executable, "-I", manifest, "check-locked", one, *keys],
            capture_output=True,
            text=True,
        )
        self.assertEqual(bad.returncode, 1)
        self.assertIn("backup key", bad.stderr)

    def refused(self, *, message, **kw):
        out = os.path.join(self.tmp.name, "locked")
        os.makedirs(out)
        for name in ("bootloader.bin", "SOURCE.txt"):
            with open(os.path.join(out, name), "wb") as f:
                f.write(b"old " + name.encode())
        code, _, err = self.sign(out, **kw)
        self.assertEqual(code, 1, err)
        self.assertIn(message, err)
        for name in ("bootloader.bin", "SOURCE.txt"):
            with open(os.path.join(out, name), "rb") as f:
                self.assertEqual(
                    f.read(),
                    b"old " + name.encode(),
                    "a refusal leaves the committed files alone",
                )

    def test_a_project_key_that_is_not_the_committed_one_is_refused(self):
        self.refused(message="project key is not the one", project="other")

    def test_a_backup_key_that_is_not_the_committed_one_is_refused(self):
        self.refused(message="backup key is not the one", backup="other")

    def test_the_two_keys_swapped_are_refused(self):
        self.refused(
            message="project key is not the one", project="back", backup="proj"
        )

    def test_one_key_given_twice_is_refused(self):
        self.refused(message="same file", backup_key=self.key("proj"))

    def test_a_missing_key_is_refused(self):
        self.refused(
            message="no such file", backup_key=os.path.join(self.tmp.name, "nope.pem")
        )

    def test_a_public_key_is_no_signing_key(self):
        self.refused(message="cannot read it", project_key=self.pub("proj"))

    def test_a_key_inside_the_checkout_is_refused(self):
        root = os.path.join(self.tmp.name, "checkout")
        os.makedirs(root)
        inside = os.path.join(root, "backup.pem")
        with open(self.key("back"), "rb") as src, open(inside, "wb") as dst:
            dst.write(src.read())
        out = os.path.join(self.tmp.name, "locked")
        code, _, err = self.run_script(
            "sign", "--project-key", self.key("proj"), "--backup-key", inside,
            "--project-pub", self.pub("proj"), "--backup-pub", self.pub("back"),
            "--bootloader", self.bootloader(), "--out", out, root=root,
        )  # fmt: skip
        self.assertEqual(code, 1)
        self.assertIn("outside this checkout", err)
        self.assertFalse(os.path.exists(out))

    def test_a_bootloader_over_the_room_is_refused_by_both_modes(self):
        big = self.bootloader(size=61440 + 4096, name="big.bin")
        code, _, err = self.run_script("--check", "--bootloader", big)
        self.assertEqual(code, 1)
        self.assertIn("over the 61440 B", err)
        self.refused(message="over the 61440 B", boot=big)

    def test_check_reports_the_size_and_warns_from_48_kib(self):
        code, out, err = self.run_script(
            "--check", "--bootloader", self.bootloader(size=24000)
        )
        self.assertEqual(code, 0, err)
        self.assertRegex(out, r"bootloader: \d+ B \(limit 61440 B\)")
        self.assertNotIn("warning", err)
        code, _, err = self.run_script(
            "--check", "--bootloader", self.bootloader(size=50000, name="mid.bin")
        )
        self.assertEqual(code, 0, err)
        self.assertIn("warning", err)

    def test_an_unknown_option_and_no_command_are_usage_errors(self):
        self.assertEqual(self.run_script()[0], 2)
        self.assertEqual(self.run_script("--check", "--nonsense", "x")[0], 1)
        self.assertEqual(self.run_script("sign", "--out", self.tmp.name)[0], 1)


if __name__ == "__main__":
    unittest.main()
