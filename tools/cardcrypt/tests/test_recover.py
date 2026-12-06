# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/cardcrypt/recover.py.

python3 -I -m unittest discover -s tools/cardcrypt/tests -p 'test_*.py'

The image is the committed fixture (crates/core/tests/fixtures/cardcrypt/): the Rust code made it with RustCrypto's `aes`,
the tool decrypts it with OpenSSL (the `cryptography` package), so a pass is two independent implementations agreeing. The
fixture's recovery code is a test code that protects nothing. Where `cryptography` is missing the cases that decrypt print a
`WARN` line and are skipped (never a silent pass: the summary shows the skips); the code, header and refusal cases need only the
standard library.
"""

import contextlib
import hashlib
import importlib.util
import io
import os
import struct
import sys
import tempfile
import unittest
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "recover.py")
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
FIXTURE = os.path.join(ROOT, "crates", "core", "tests", "fixtures", "cardcrypt")

spec = importlib.util.spec_from_file_location("cardcrypt_recover", TOOL)
R = importlib.util.module_from_spec(spec)
sys.modules["cardcrypt_recover"] = R
spec.loader.exec_module(R)

CODE = "000G-40R4-0M30-E209-185G-R38E-1W0"
SECRET = bytes(range(16))
OTHER_SECRET = bytes(range(1, 17))


def have_crypto():
    try:
        R.load_crypto()
    except R.MissingCrypto:
        return False
    return True


HAVE_CRYPTO = have_crypto()
needs_crypto = unittest.skipUnless(HAVE_CRYPTO, "the `cryptography` package is missing")


def setUpModule():
    if not HAVE_CRYPTO:
        print(
            "WARN: the Python package `cryptography` is missing: the decryption cases of tools/cardcrypt are SKIPPED, "
            "not passed (python3 -m pip install --user cryptography)",
            file=sys.stderr,
        )


def read(name):
    with open(os.path.join(FIXTURE, name), "rb") as f:
        return f.read()


def slurp(path):
    with open(path, "rb") as f:
        return f.read()


def code_text(secret):
    """The recovery code of `secret`, written here from the plan's rule (an independent encoder for the typo tests)."""
    bits = "".join(format(b, "08b") for b in secret) + "00"
    syms = [int(bits[i : i + 5], 2) for i in range(0, 130, 5)]
    syms.append(R._crc5(syms))
    text = "".join(R.ALPHABET[s] for s in syms)
    return "-".join(text[i : i + 4] for i in range(0, len(text), 4))


def make_image(secret, volume, data_lba, extra_sectors=0):
    """A card image built with a tweak rule written out here: sector n of the volume has tweak n, 128-bit little endian."""
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

    data_key, tweak_key = R.keys(secret)
    sectors = len(volume) // 512
    header = bytearray(512)
    header[:8] = b"NOTACRYP"
    struct.pack_into("<HH", header, 8, 1, 512)
    header[12:28] = b"AES-128-XTS" + bytes(5)
    struct.pack_into("<IQ", header, 28, data_lba, data_lba + sectors + extra_sectors)
    header[40:56] = R.key_check(secret)
    struct.pack_into("<I", header, 508, zlib.crc32(bytes(header[:508])))
    body = bytearray()
    for n in range(sectors):
        enc = Cipher(
            algorithms.AES(data_key + tweak_key), modes.XTS(n.to_bytes(16, "little"))
        ).encryptor()
        body += enc.update(volume[n * 512 : (n + 1) * 512]) + enc.finalize()
    return (
        bytes(header)
        + bytes(512 * (data_lba - 1))
        + bytes(body)
        + bytes(512 * extra_sectors)
    )


class Tmp(unittest.TestCase):
    def setUp(self):
        self._dir = tempfile.TemporaryDirectory()
        self.addCleanup(self._dir.cleanup)
        self.dir = self._dir.name

    def path(self, name):
        return os.path.join(self.dir, name)

    def put(self, name, data):
        p = self.path(name)
        with open(p, "wb") as f:
            f.write(data)
        return p

    def run_tool(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            status = R.main(list(argv))
        return status, out.getvalue(), err.getvalue()


class RecoveryCode(unittest.TestCase):
    def test_the_fixture_code_is_secret_bytes_0_to_15(self):
        self.assertEqual(R.secret_from_code(CODE), SECRET)

    def test_the_independent_encoder_agrees_with_the_fixture(self):
        self.assertEqual(code_text(SECRET), CODE)

    def test_reading_is_forgiving_like_crockford(self):
        self.assertEqual(R.secret_from_code(CODE.lower()), SECRET)
        self.assertEqual(R.secret_from_code(CODE.replace("-", "")), SECRET)
        self.assertEqual(
            R.secret_from_code("  " + CODE.replace("-", " ") + "\n"), SECRET
        )
        self.assertEqual(R.secret_from_code(CODE.replace("0", "O")), SECRET)
        other = code_text(bytes([0x11] * 16))
        self.assertEqual(
            R.secret_from_code(other.replace("1", "l")), bytes([0x11] * 16)
        )
        self.assertEqual(
            R.secret_from_code(other.replace("1", "I")), bytes([0x11] * 16)
        )

    def test_every_single_mistyped_symbol_is_refused(self):
        plain = CODE.replace("-", "")
        for at in range(len(plain)):
            for sym in R.ALPHABET:
                if sym == plain[at]:
                    continue
                typo = plain[:at] + sym + plain[at + 1 :]
                with self.assertRaises(R.Refused, msg=f"position {at} symbol {sym}"):
                    R.secret_from_code(typo)

    def test_wrong_lengths_characters_and_padding_are_refused(self):
        plain = CODE.replace("-", "")
        for bad in (
            "",
            plain[:-1],
            plain + "0",
            plain + "000",
            plain[:5] + "U" + plain[6:],
            plain[:5] + "*" + plain[6:],
        ):
            with self.assertRaises(R.Refused):
                R.secret_from_code(bad)
        # Nonzero spare bits with a matching check symbol are still refused.
        syms = [R.ALPHABET.index(c) for c in plain[:26]]
        syms[25] |= 1
        forged = "".join(R.ALPHABET[s] for s in syms) + R.ALPHABET[R._crc5(syms)]
        with self.assertRaises(R.Refused):
            R.secret_from_code(forged)

    def test_a_refusal_never_echoes_the_code(self):
        for text in (CODE[:-1], CODE.replace("G", "G*"), CODE[:-1] + "Z"):
            with self.assertRaises(R.Refused) as ctx:
                R.secret_from_code(text)
            self.assertNotIn(text.replace("-", ""), str(ctx.exception))
            self.assertNotIn("000G", str(ctx.exception))

    def test_the_key_check_is_the_fixtures(self):
        header = R.parse_header(read("encrypted.img")[:512])
        self.assertEqual(R.key_check(SECRET), header.key_check)
        self.assertNotEqual(R.key_check(OTHER_SECRET), header.key_check)

    def test_the_keys_are_hmac_halves(self):
        data_key, tweak_key = R.keys(SECRET)
        self.assertEqual(len(data_key), 16)
        self.assertEqual(len(tweak_key), 16)
        self.assertNotEqual(data_key, tweak_key)


class HeaderSector(unittest.TestCase):
    def test_the_fixture_header(self):
        h = R.parse_header(read("encrypted.img")[:512])
        self.assertEqual((h.data_lba, h.sector_count), (8, 136))

    def corrupt(self, at, value):
        sector = bytearray(read("encrypted.img")[:512])
        sector[at] = value
        return bytes(sector)

    def refuse(self, sector):
        with self.assertRaises(R.Refused) as ctx:
            R.parse_header(sector)
        return str(ctx.exception)

    def test_a_damaged_header_is_refused_by_its_crc(self):
        self.assertIn("damaged", self.refuse(self.corrupt(20, 0x55)))
        self.assertIn("damaged", self.refuse(self.corrupt(40, 0)))

    def test_other_formats_are_named(self):
        def reseal(sector):
            sector = bytearray(sector)
            struct.pack_into("<I", sector, 508, zlib.crc32(bytes(sector[:508])))
            return bytes(sector)

        newer = bytearray(read("encrypted.img")[:512])
        struct.pack_into("<H", newer, 8, 2)
        self.assertIn("format is 2", self.refuse(reseal(newer)))
        size = bytearray(read("encrypted.img")[:512])
        struct.pack_into("<H", size, 10, 4096)
        self.assertIn("sector size", self.refuse(reseal(size)))
        lba = bytearray(read("encrypted.img")[:512])
        struct.pack_into("<I", lba, 28, 0)
        self.assertIn("impossible", self.refuse(reseal(lba)))
        struct.pack_into("<I", lba, 28, 136)
        self.assertIn("impossible", self.refuse(reseal(lba)))

    def test_plain_zero_and_short_sectors(self):
        self.assertIn("shorter", self.refuse(b"\0" * 100))
        self.assertIn("not an encrypted", self.refuse(bytes(512)))
        boot = bytearray(512)
        boot[0], boot[11:13], boot[13] = 0xEB, (512).to_bytes(2, "little"), 4
        boot[510:512] = b"\x55\xaa"
        self.assertIn("plain card", self.refuse(bytes(boot)))


class Decrypt(Tmp):
    @needs_crypto
    def test_the_fixture_comes_back_byte_equal(self):
        out = self.path("plain.img")
        status, _, err = self.run_tool(
            "decrypt", os.path.join(FIXTURE, "encrypted.img"), out, "--code", CODE
        )
        self.assertEqual((status, err), (0, ""))
        with open(out, "rb") as f:
            plain = f.read()
        self.assertEqual(plain, read("plain-volume.img"))
        self.assertEqual(sorted(os.listdir(self.dir)), ["plain.img"])

    @needs_crypto
    def test_the_files_inside_follow_the_readmes_byte_rule(self):
        plain = read("plain-volume.img")
        hello = bytes((i * 31 + 72) % 256 for i in range(1300))
        data = bytes((i * 31 + 68) % 256 for i in range(700))
        self.assertIn(hello[:200], plain)
        self.assertIn(data[:200], plain)

    @needs_crypto
    def test_the_code_comes_from_a_file_too(self):
        code_file = self.put("code.txt", (CODE.lower() + "\n").encode())
        out = self.path("plain.img")
        status, _, _ = self.run_tool(
            "decrypt",
            os.path.join(FIXTURE, "encrypted.img"),
            out,
            "--code-file",
            code_file,
        )
        self.assertEqual(status, 0)
        self.assertEqual(slurp(out), read("plain-volume.img"))

    @needs_crypto
    def test_a_wrong_code_is_refused_and_no_file_appears(self):
        out = self.path("plain.img")
        for code in (code_text(OTHER_SECRET), CODE[:-1] + "1", "nonsense", ""):
            status, stdout, err = self.run_tool(
                "decrypt", os.path.join(FIXTURE, "encrypted.img"), out, "--code", code
            )
            self.assertEqual(status, 1, code)
            self.assertEqual(stdout, "")
            self.assertEqual(os.listdir(self.dir), [], code)
            self.assertNotIn(code.replace("-", "") or "x", err.replace("-", ""))

    def test_a_valid_code_of_another_card_says_so(self):
        status, _, err = self.run_tool(
            "check",
            os.path.join(FIXTURE, "encrypted.img"),
            "--code",
            code_text(OTHER_SECRET),
        )
        self.assertEqual(status, 1)
        self.assertIn("another card", err)
        self.assertNotIn(code_text(OTHER_SECRET), err)

    def test_check_accepts_the_right_code(self):
        status, out, _ = self.run_tool(
            "check", os.path.join(FIXTURE, "encrypted.img"), "--code", CODE
        )
        self.assertEqual(status, 0)
        self.assertIn("belongs to this card", out)

    def test_info_needs_no_code(self):
        status, out, _ = self.run_tool("info", os.path.join(FIXTURE, "encrypted.img"))
        self.assertEqual(status, 0)
        self.assertIn("136 sectors", out)
        self.assertIn("data_lba): 8", out)

    @needs_crypto
    def test_the_image_is_read_only(self):
        image = self.put("card.img", read("encrypted.img"))
        os.chmod(image, 0o444)
        before = hashlib.sha256(read("encrypted.img")).hexdigest()
        stamp = os.stat(image).st_mtime_ns
        status, _, _ = self.run_tool(
            "decrypt", image, self.path("plain.img"), "--code", CODE
        )
        self.assertEqual(status, 0)
        self.assertEqual(hashlib.sha256(slurp(image)).hexdigest(), before)
        self.assertEqual(os.stat(image).st_mtime_ns, stamp)

    @needs_crypto
    def test_the_output_is_never_overwritten_the_input_or_a_device(self):
        image = self.put("card.img", read("encrypted.img"))
        existing = self.put("plain.img", b"mine")
        status, _, err = self.run_tool("decrypt", image, existing, "--code", CODE)
        self.assertEqual(status, 1)
        self.assertIn("exists", err)
        self.assertEqual(slurp(existing), b"mine")
        status, _, err = self.run_tool(
            "decrypt", image, image, "--code", CODE, "--force"
        )
        self.assertEqual(status, 1)
        self.assertIn("input", err)
        self.assertEqual(slurp(image), read("encrypted.img"))
        status, _, err = self.run_tool(
            "decrypt", image, "/dev/null", "--code", CODE, "--force"
        )
        self.assertEqual(status, 1)
        self.assertIn("device", err)
        status, _, _ = self.run_tool(
            "decrypt", image, existing, "--code", CODE, "--force"
        )
        self.assertEqual(status, 0)
        self.assertEqual(slurp(existing), read("plain-volume.img"))

    @needs_crypto
    def test_the_headers_data_lba_is_honoured(self):
        volume = read("plain-volume.img")
        for data_lba in (1, 8, 2048):
            image = self.put(
                f"card{data_lba}.img", make_image(SECRET, volume, data_lba)
            )
            out = self.path(f"plain{data_lba}.img")
            status, _, err = self.run_tool("decrypt", image, out, "--code", CODE)
            self.assertEqual((status, err), (0, ""), data_lba)
            self.assertEqual(slurp(out), volume, data_lba)

    @needs_crypto
    def test_sector_numbers_count_from_data_lba(self):
        # The same volume at two data_lbas has the same ciphertext: the tweak is relative.
        volume = read("plain-volume.img")
        a, b = make_image(SECRET, volume, 8), make_image(SECRET, volume, 64)
        self.assertEqual(a[8 * 512 :], b[64 * 512 :])
        self.assertNotEqual(a[8 * 512 : 8 * 512 + 512], a[9 * 512 : 9 * 512 + 512])

    @needs_crypto
    def test_a_short_image_warns_and_converts_what_it_holds(self):
        full = read("encrypted.img")
        cut = self.put("cut.img", full[: 512 * (8 + 100) + 100])
        out = self.path("plain.img")
        status, _, err = self.run_tool("decrypt", cut, out, "--code", CODE)
        self.assertEqual(status, 0)
        self.assertIn("WARN", err)
        self.assertEqual(slurp(out), read("plain-volume.img")[: 512 * 100])

    @needs_crypto
    def test_the_conversion_stops_at_the_headers_sector_count(self):
        volume = read("plain-volume.img")
        image = self.put(
            "big.img", make_image(SECRET, volume, 8, extra_sectors=4) + bytes(512 * 3)
        )
        out = self.path("plain.img")
        status, _, _ = self.run_tool("decrypt", image, out, "--code", CODE)
        self.assertEqual(status, 0)
        self.assertEqual(os.path.getsize(out), len(volume) + 4 * 512)

    def test_without_the_cryptography_package_it_warns_and_exits_2(self):
        saved = R.load_crypto

        def missing():
            raise R.MissingCrypto

        R.load_crypto = missing
        try:
            out = self.path("plain.img")
            status, _, err = self.run_tool(
                "decrypt", os.path.join(FIXTURE, "encrypted.img"), out, "--code", CODE
            )
        finally:
            R.load_crypto = saved
        self.assertEqual(status, 2)
        self.assertIn("WARN", err)
        self.assertIn("cryptography", err)
        self.assertEqual(os.listdir(self.dir), [])

    def test_a_plain_or_foreign_image_is_refused(self):
        zeros = self.put("zeros.img", bytes(4096))
        status, _, err = self.run_tool("check", zeros, "--code", CODE)
        self.assertEqual(status, 1)
        self.assertIn("not an encrypted", err)
        status, _, err = self.run_tool("info", self.path("missing.img"))
        self.assertEqual(status, 1)
        self.assertIn("cannot read", err)


if __name__ == "__main__":
    unittest.main()
