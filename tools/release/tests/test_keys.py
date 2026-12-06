# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/release/keys/.

python3 -I -m unittest discover -s tools/release/tests -p 'test_keys.py'

No file that git tracks under tools/release/ may hold a PEM private key or be a `*.local.*` file; the development key's
private half stays ignored; the three public halves are distinct RSA-3072 public keys (secure boot v2's scheme). Needs git
(CI's host job has it); reads only public files and the index, never `dev.local.pem`'s contents.
"""

import base64
import os
import re
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(RELEASE))
KEYS = os.path.join(RELEASE, "keys")
PUBLIC = ("project.pub.pem", "backup.pub.pem", "dev.pub.pem")

# Built from parts so that this file, tracked under tools/release/, does not match itself.
PRIVATE_PEM = re.compile(rb"-----BEGIN [A-Z0-9 ]*" + b"PRIVATE" + rb" KEY-----")
PUBLIC_PEM = re.compile(
    rb"-----BEGIN PUBLIC KEY-----\r?\n([A-Za-z0-9+/=\r\n]+)-----END PUBLIC KEY-----\r?\n?\Z"
)
RSA_OID = bytes.fromhex("06092a864886f70d010101")


def git(*args):
    return subprocess.run(
        ["git", "-C", ROOT, *args], capture_output=True, check=True
    ).stdout


def tracked(prefix):
    return [p for p in git("ls-files", "-z", "--", prefix).decode().split("\0") if p]


def private_key_files(paths):
    """The paths whose contents hold a PEM private key block (any kind: PKCS#1, PKCS#8, encrypted, OpenSSH, EC)."""
    found = []
    for path in paths:
        with open(path, "rb") as f:
            if PRIVATE_PEM.search(f.read()):
                found.append(path)
    return found


def der(buf, at):
    """One DER element at `at`: (tag, content start, content end)."""
    tag, n = buf[at], buf[at + 1]
    at += 2
    if n & 0x80:
        width = n & 0x7F
        n = int.from_bytes(buf[at : at + width], "big")
        at += width
    if at + n > len(buf):
        raise ValueError("DER element runs past the end")
    return tag, at, at + n


def rsa_modulus_bits(pem):
    """The modulus size of a PEM SubjectPublicKeyInfo holding an RSA key; ValueError for anything else."""
    m = PUBLIC_PEM.fullmatch(pem)
    if not m:
        raise ValueError("not one PEM public key block")
    spki = base64.b64decode(m.group(1), validate=False)
    tag, s, e = der(spki, 0)
    if tag != 0x30 or e != len(spki):
        raise ValueError("not a SubjectPublicKeyInfo")
    tag, a, b = der(spki, s)
    if tag != 0x30 or RSA_OID not in spki[a:b]:
        raise ValueError("not an RSA key")
    tag, bs, be = der(spki, b)
    if tag != 0x03 or spki[bs] != 0:
        raise ValueError("no key bit string")
    rsa = spki[bs + 1 : be]
    tag, rs, _ = der(rsa, 0)
    tag, ns, ne = der(rsa, rs)
    if tag != 0x02:
        raise ValueError("no modulus")
    return int.from_bytes(rsa[ns:ne], "big").bit_length()


class PrivateKeyScan(unittest.TestCase):
    def test_finds_every_private_kind_and_passes_public_ones(self):
        with tempfile.TemporaryDirectory() as d:
            kinds = ["RSA ", "", "ENCRYPTED ", "EC ", "OPENSSH "]
            bad = []
            for i, kind in enumerate(kinds):
                p = os.path.join(d, f"k{i}.pem")
                with open(p, "wb") as f:
                    f.write(
                        b"x\n-----BEGIN "
                        + kind.encode()
                        + b"PRIVATE"
                        + b" KEY-----\nAAAA\n"
                    )
                bad.append(p)
            good = os.path.join(d, "ok.pub.pem")
            with open(good, "wb") as f:
                f.write(b"-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n")
            self.assertEqual(private_key_files(bad + [good]), bad)

    def test_no_tracked_file_under_tools_release_holds_a_private_key(self):
        paths = [os.path.join(ROOT, p) for p in tracked("tools/release")]
        self.assertIn(os.path.join(KEYS, "dev.pub.pem"), paths)
        self.assertEqual(
            private_key_files(paths),
            [],
            "a private key is tracked: git rm --cached it and replace the key",
        )

    def test_no_tracked_local_file_under_tools_release(self):
        self.assertEqual(
            [p for p in tracked("tools/release") if ".local." in os.path.basename(p)],
            [],
        )

    def test_the_development_key_is_ignored(self):
        out = subprocess.run(
            [
                "git",
                "-C",
                ROOT,
                "check-ignore",
                "-q",
                "tools/release/keys/dev.local.pem",
            ]
        )
        self.assertEqual(
            out.returncode, 0, "tools/release/keys/dev.local.pem is not git-ignored"
        )


class PublicKeys(unittest.TestCase):
    def test_modulus_reader_refuses_other_input(self):
        for pem in (
            b"",
            b"-----BEGIN PUBLIC KEY-----\nMAA=\n-----END PUBLIC KEY-----\n",
            b"x" * 40,
        ):
            with self.assertRaises((ValueError, IndexError)):
                rsa_modulus_bits(pem)

    def test_the_three_public_halves_are_distinct_rsa3072_keys(self):
        seen = {}
        for name in PUBLIC:
            path = os.path.join(KEYS, name)
            self.assertTrue(
                os.path.isfile(path), f"{name} is missing (the README's steps make it)"
            )
            self.assertIn(
                f"tools/release/keys/{name}",
                tracked(f"tools/release/keys/{name}"),
                f"{name} is not committed",
            )
            with open(path, "rb") as f:
                pem = f.read()
            self.assertEqual(rsa_modulus_bits(pem), 3072, name)
            self.assertNotIn(pem, seen, f"{name} is the same key as {seen.get(pem)}")
            seen[pem] = name


if __name__ == "__main__":
    unittest.main()
