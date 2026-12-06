# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The signed images of crates/core/tests/fixtures/sig/ against `espsecure verify_signature`.

python3 -I -m unittest discover -s tools/release/tests -p 'test_sig_fixtures.py'

The host tests of `nota_core::update::check` drive the RSA step through a fake `Verifier` (no RSA crate); this is
where the fixtures' signatures are judged by the real tool: the good image verifies with its key, every bad one fails with
the key it claims, and each key digest file equals `espsecure digest_sbv2_public_key`. espsecure lives in the IDF python
env under `.embuild/` (a CI host job has none: the tests skip with that reason, the local check set always runs them).
"""

import glob
import os
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
SIG = os.path.join(ROOT, "crates", "core", "tests", "fixtures", "sig")
KEYS = os.path.join(ROOT, "tools", "release", "keys")


def idf_python():
    found = sorted(
        glob.glob(
            os.path.join(
                ROOT, ".embuild", "espressif", "python_env", "*", "bin", "python"
            )
        )
    )
    return found[-1] if found else None


def espsecure(*args):
    return subprocess.run(
        [PYTHON, "-m", "espsecure", *args], capture_output=True, text=True, cwd=ROOT
    )


PYTHON = idf_python()

# (image, public key it is checked with, passes). The private halves of the throwaway keys are deleted; the development key's
# public half is tools/release/keys/dev.pub.pem, its private half git-ignored (`dev.local.pem`).
EXPECTED = [
    ("app-0.1.0-two-keys.bin", "key1.pub.pem", True),
    ("app-0.1.0-two-keys.bin", "key2.pub.pem", True),
    ("app-0.1.0-two-keys.bin", "standin.pub.pem", False),
    ("good.bin", "standin.pub.pem", True),
    ("good.bin", "stranger.pub.pem", False),
    ("flipped.bin", "standin.pub.pem", False),
    ("forged-signature.bin", "standin.pub.pem", False),
    ("unknown-key.bin", "stranger.pub.pem", True),
    ("unknown-key.bin", "standin.pub.pem", False),
    ("stranger-then-standin.bin", "standin.pub.pem", True),
    ("stranger-then-standin.bin", "stranger.pub.pem", True),
    ("dev-key.bin", os.path.join(KEYS, "dev.pub.pem"), True),
    ("dev-key.bin", "standin.pub.pem", False),
]


@unittest.skipIf(
    PYTHON is None, "no .embuild/espressif/python_env: espsecure is not installed here"
)
class SignatureFixtures(unittest.TestCase):
    def verify(self, image, key):
        key = key if os.path.isabs(key) else os.path.join(SIG, key)
        return espsecure(
            "verify_signature",
            "--version",
            "2",
            "--keyfile",
            key,
            os.path.join(SIG, image),
        )

    def test_each_image_verifies_or_fails_as_its_name_says(self):
        for image, key, passes in EXPECTED:
            with self.subTest(image=image, key=os.path.basename(key)):
                run = self.verify(image, key)
                self.assertEqual(
                    run.returncode == 0, passes, run.stdout[-300:] + run.stderr[-300:]
                )

    def test_every_image_in_the_folder_is_in_the_table(self):
        listed = {image for image, _, _ in EXPECTED}
        on_disk = {os.path.basename(p) for p in glob.glob(os.path.join(SIG, "*.bin"))}
        self.assertEqual(listed, on_disk)

    def test_the_digest_files_are_the_ones_secure_boot_burns(self):
        keys = {
            "key1": "key1.pub.pem",
            "key2": "key2.pub.pem",
            "standin": "standin.pub.pem",
            "stranger": "stranger.pub.pem",
            "dev": os.path.join(KEYS, "dev.pub.pem"),
        }
        for name, pem in keys.items():
            with self.subTest(key=name), tempfile.TemporaryDirectory() as tmp:
                pem = pem if os.path.isabs(pem) else os.path.join(SIG, pem)
                out = os.path.join(tmp, "digest")
                run = espsecure(
                    "digest_sbv2_public_key", "--keyfile", pem, "--output", out
                )
                self.assertEqual(run.returncode, 0, run.stderr[-300:])
                with (
                    open(out, "rb") as made,
                    open(os.path.join(SIG, name + ".digest"), "rb") as kept,
                ):
                    self.assertEqual(made.read(), kept.read())

    def test_an_image_holds_one_flipped_bit_not_more(self):
        with open(os.path.join(SIG, "good.bin"), "rb") as f:
            good = f.read()
        with open(os.path.join(SIG, "flipped.bin"), "rb") as f:
            flipped = f.read()
        self.assertEqual(len(good), len(flipped))
        bits = sum(bin(a ^ b).count("1") for a, b in zip(good, flipped))
        self.assertEqual(bits, 1)


class NoPrivateKeyInTheFolder(unittest.TestCase):
    def test_the_folder_holds_no_private_key(self):
        needle = b"-----BEGIN " + b"PRIVATE" + b" KEY-----"
        for path in glob.glob(os.path.join(SIG, "*")):
            with open(path, "rb") as f:
                self.assertNotIn(needle, f.read(), path)


if __name__ == "__main__":
    unittest.main()
