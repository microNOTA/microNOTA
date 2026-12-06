# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/release/imagecheck.py.

python3 -I -m unittest discover -s tools/release/tests -p 'test_imagecheck.py'

The key digest equals espsecure's (the fixture `.digest` files of crates/core/tests/fixtures/sig/ and the committed keys' digests
of keys/README.md); the descriptor check passes the real espsecure-signed fixture image (whose descriptor `update::image` wrote at
0x120) and names each way an image can be wrong; the digest search needs its control. The signature sector reader and the
RSA-PSS step agree with `espsecure verify_signature` on every fixture of `test_sig_fixtures.py` (no espsecure needed here), and the
descriptor reader names what it cannot read.
"""

import importlib.util
import os
import struct
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(RELEASE))
SIG = os.path.join(ROOT, "crates", "core", "tests", "fixtures", "sig")

spec = importlib.util.spec_from_file_location(
    "imagecheck", os.path.join(RELEASE, "imagecheck.py")
)
imagecheck = importlib.util.module_from_spec(spec)
spec.loader.exec_module(imagecheck)

with open(
    os.path.join(ROOT, "crates", "core", "src", "params.rs"), encoding="utf-8"
) as fh:
    PARAMS = fh.read()


def read(directory, name, mode="rb"):
    with open(os.path.join(directory, name), mode) as fh:
        return fh.read()


GOOD = read(
    SIG, "good.bin"
)  # version 0.1.0, descriptor kind A, min_updater 1, K_BOARD_ID, K_DATA_GEN


class KeyDigest(unittest.TestCase):
    def test_the_fixture_keys_have_espsecures_digests(self):
        for name in ("key1", "key2", "standin", "stranger"):
            with self.subTest(name):
                pem = read(SIG, f"{name}.pub.pem", "r")
                self.assertEqual(
                    imagecheck.key_digest(pem), read(SIG, f"{name}.digest")
                )

    def test_the_committed_keys_have_the_digests_of_their_readme(self):
        want = {
            "project": "b7eb82e46c3302202a64bfb267d40bd817e262e5f86c1cf0333632f7990f9cb3",
            "backup": "c0fe3119c73168b84e1037f4ed23f80db9a03bae0c07ebebac52fa54858c0920",
            "dev": "f22e7eb61761bf5141aa207b48a3d760bead3b4e2c85d8ae45027666e14af5b9",
        }
        for name, digest in want.items():
            with self.subTest(name):
                self.assertEqual(imagecheck.key_file_digest(name).hex(), digest)
        self.assertEqual(imagecheck.key_file_digest("dev"), read(SIG, "dev.digest"))

    def test_damaged_and_foreign_keys_are_refused(self):
        good = read(SIG, "key1.pub.pem", "r")
        for text in (
            "",
            "hello",
            good.replace("PUBLIC", "PRIVATE"),
            good.replace("MIIB", "MI!B", 1),
            "\n".join(good.splitlines()[:5]) + "\n-----END PUBLIC KEY-----\n",
        ):
            with self.subTest(text[:30]):
                with self.assertRaises(imagecheck.CheckError):
                    imagecheck.key_digest(text)


class Descriptor(unittest.TestCase):
    def problems(self, image, kind=b"A", version="0.1.0"):
        return imagecheck.check_descriptor(image, PARAMS, version, kind)

    def test_the_espsecure_fixture_passes(self):
        self.assertEqual(self.problems(GOOD), [])

    def mutated(self, at, value):
        image = bytearray(GOOD)
        image[at : at + len(value)] = value
        return bytes(image)

    def test_each_wrong_field_is_named(self):
        cases = {
            "version": (self.problems(GOOD, version="0.1.1"), "version"),
            "git describe": (
                self.problems(self.mutated(0x30, b"v6.0.3-12-gabcdef\0")),
                "version",
            ),
            "kind": (self.problems(self.mutated(0x128, b"B")), "differs"),
            "board": (self.problems(self.mutated(0x12C, b"x")), "differs"),
            "data_gen": (self.problems(self.mutated(0x120 + 60, b"\x09")), "differs"),
            "min_updater": (
                self.problems(self.mutated(0x120 + 64, b"\x00")),
                "differs",
            ),
            "no descriptor": (
                self.problems(self.mutated(0x120, b"\0" * 8)),
                "no descriptor",
            ),
            "chip": (self.problems(self.mutated(12, struct.pack("<H", 5))), "chip id"),
            "magic": (self.problems(self.mutated(0, b"\x00")), "0xE9"),
            "app desc": (self.problems(self.mutated(0x20, b"\0\0\0\0")), "0x20"),
            "short": (self.problems(GOOD[:0x100]), "too short"),
        }
        for name, (found, word) in cases.items():
            with self.subTest(name):
                self.assertTrue(found, f"{name} passed")
                self.assertTrue(any(word in p for p in found), found)

    def test_an_updater_image_is_not_an_application(self):
        self.assertTrue(self.problems(GOOD, kind=b"B"))

    def updater(self):
        """The fixture as B would carry it: kind B, no `min_updater`, `updater_version` 1 at 0x120 + 68."""
        image = self.mutated(0x128, b"B")
        image = image[: 0x120 + 64] + struct.pack("<II", 0, 1) + image[0x120 + 72 :]
        return image

    def test_an_updater_image_passes_as_b_and_fails_as_a(self):
        self.assertEqual(self.problems(self.updater(), kind=b"B"), [])
        self.assertTrue(self.problems(self.updater()))

    def test_bs_version_must_be_at_68_and_min_updater_zero(self):
        for at, value in ((0x120 + 68, b"\x02"), (0x120 + 64, b"\x01")):
            image = bytearray(self.updater())
            image[at : at + 1] = value
            with self.subTest(at=hex(at)):
                self.assertTrue(self.problems(bytes(image), kind=b"B"))

    def test_the_kind_picks_the_default_image(self):
        self.assertTrue(imagecheck.default_image("release").endswith("release.bin"))
        self.assertTrue(
            imagecheck.default_image("release", "B").endswith("release.updater.bin")
        )

    def test_the_descriptor_must_sit_at_0x120(self):
        moved = GOOD[:0x120] + b"\0" * 96 + GOOD[0x120:]
        self.assertTrue(self.problems(moved))

    def test_the_crates_version_is_read_from_firmware_cargo_toml(self):
        self.assertRegex(imagecheck.crate_version(), r"^\d+\.\d+\.\d+")

    def test_a_params_file_without_the_constant_is_a_clear_error(self):
        with self.assertRaises(imagecheck.CheckError):
            imagecheck.const("", "K_DATA_GEN")


class Digests(unittest.TestCase):
    def elf(self, *names, junk=b"\x00\x01" * 100):
        handle, path = tempfile.mkstemp()
        self.addCleanup(os.unlink, path)
        with os.fdopen(handle, "wb") as fh:
            fh.write(junk)
            for name in names:
                fh.write(imagecheck.key_file_digest(name))
                fh.write(junk)
        return path

    def test_a_build_without_the_dev_key_passes(self):
        path = self.elf("project", "backup")
        self.assertEqual(
            imagecheck.check_digests(path, ["project", "backup"], ["dev"]), []
        )

    def test_the_dev_key_in_the_image_fails_the_absent_check(self):
        path = self.elf("project", "backup", "dev")
        found = imagecheck.check_digests(path, ["project"], ["dev"])
        self.assertEqual(len(found), 1)
        self.assertIn("dev key's digest is in", found[0])

    def test_without_the_control_the_search_is_blind(self):
        path = self.elf()
        found = imagecheck.check_digests(path, ["project"], ["dev"])
        self.assertEqual(len(found), 1)
        self.assertIn("cannot see", found[0])

    def test_a_missing_file_is_an_error_not_a_pass(self):
        with self.assertRaises(imagecheck.CheckError):
            imagecheck.check_digests("/nonexistent/elf", [], ["dev"])


class Command(unittest.TestCase):
    def test_the_exit_status_follows_the_problems(self):
        handle, path = tempfile.mkstemp()
        self.addCleanup(os.unlink, path)
        with os.fdopen(handle, "wb") as fh:
            fh.write(b"nothing here")
        self.assertEqual(imagecheck.main(["digests", path, "--absent", "dev"]), 0)
        self.assertEqual(imagecheck.main(["digests", path, "--present", "project"]), 1)
        self.assertEqual(imagecheck.main(["descriptor", "--image", path]), 1)
        self.assertEqual(imagecheck.main(["descriptor", "--image", "/nonexistent"]), 1)


class Symbols(unittest.TestCase):
    """`symbols` asks `nm`; a fake `nm` prints a fixed table, so the cases need no Xtensa ELF."""

    TABLE = (
        "40005c40 A coex_wifi_release\n"
        "42010000 T esp_ota_mark_app_valid_cancel_rollback\n"
        "42010100 t _ZN8nota_web6server5start17h0123E\n"
        "         U undefined_one\n"
    )

    def fake_nm(self, table, status=0):
        handle, path = tempfile.mkstemp(suffix=".sh")
        self.addCleanup(os.unlink, path)
        with os.fdopen(handle, "w") as fh:
            fh.write(f"#!/bin/sh\ncat <<'EOF'\n{table}EOF\nexit {status}\n")
        os.chmod(path, 0o755)
        saved = os.environ.get("NOTA_NM")
        os.environ["NOTA_NM"] = path
        self.addCleanup(
            lambda: os.environ.pop("NOTA_NM")
            if saved is None
            else os.environ.__setitem__("NOTA_NM", saved)
        )

    def test_a_clean_image_with_its_control_passes(self):
        self.fake_nm(self.TABLE)
        found = imagecheck.check_symbols(
            "elf", ["esp_ota_mark_app_valid_cancel_rollback"], ["esp_wifi_init", "i2s_"]
        )
        self.assertEqual(found, [])

    def test_a_symbol_that_must_be_absent_is_found_by_substring(self):
        self.fake_nm(self.TABLE)
        found = imagecheck.check_symbols("elf", [], ["nota_web"])
        self.assertEqual(len(found), 1)
        self.assertIn("nota_web is in elf", found[0])

    def test_without_the_control_the_search_is_blind(self):
        self.fake_nm(self.TABLE)
        found = imagecheck.check_symbols("elf", ["esp_wifi_init"], [])
        self.assertEqual(len(found), 1)
        self.assertIn("cannot see", found[0])

    def test_an_empty_or_failing_nm_is_an_error_not_a_pass(self):
        self.fake_nm("")
        with self.assertRaises(imagecheck.CheckError):
            imagecheck.check_symbols("elf", [], ["esp_wifi_init"])
        self.fake_nm("x\n", status=1)
        with self.assertRaises(imagecheck.CheckError):
            imagecheck.check_symbols("elf", [], ["esp_wifi_init"])

    def test_the_exit_status_follows_the_problems(self):
        self.fake_nm(self.TABLE)
        self.assertEqual(
            imagecheck.main(["symbols", "elf", "--absent", "esp_wifi_init"]), 0
        )
        self.assertEqual(
            imagecheck.main(["symbols", "elf", "--absent", "coex_wifi"]), 1
        )

    def test_the_check_set_runs_it_on_b_after_the_build_and_names_the_forbidden_code(self):
        out = subprocess.run(
            ["bash", os.path.join(ROOT, "tools", "check.sh"), "--list"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.splitlines()
        steps = [line.split(None, 2)[1].rstrip(":") for line in out if line.startswith("esp")]
        self.assertLess(steps.index("updater"), steps.index("symbols-updater"))
        line = next(l for l in out if "symbols-updater:" in l)
        for word in ("esp_wifi_init", "i2s_channel_enable", "httpd_start", "nota_web", "nota_audio"):
            self.assertIn(word, line.split("--absent")[1])
        self.assertIn("esp_ota_mark_app_valid_cancel_rollback", line.split("--absent")[0])


SIG_VERDICTS = {
    # (image, digest file of the key) -> whether that key signed it: the table of test_sig_fixtures.py as digests
    ("app-0.1.0-two-keys.bin", "key1"): True,
    ("app-0.1.0-two-keys.bin", "key2"): True,
    ("app-0.1.0-two-keys.bin", "standin"): False,
    ("good.bin", "standin"): True,
    ("good.bin", "stranger"): False,
    ("flipped.bin", "standin"): False,
    ("forged-signature.bin", "standin"): False,
    ("unknown-key.bin", "stranger"): True,
    ("unknown-key.bin", "standin"): False,
    ("stranger-then-standin.bin", "standin"): True,
    ("stranger-then-standin.bin", "stranger"): True,
    ("dev-key.bin", "dev"): True,
    ("dev-key.bin", "standin"): False,
}


class SignatureSector(unittest.TestCase):
    def test_signed_by_agrees_with_espsecure_on_every_fixture(self):
        for (image, key), passes in SIG_VERDICTS.items():
            with self.subTest(image=image, key=key):
                digest = read(SIG, key + ".digest")
                signers = imagecheck.signed_by(read(SIG, image))
                self.assertEqual(digest in signers, passes)

    def test_the_blocks_are_listed_in_order(self):
        keys = imagecheck.signed_by(read(SIG, "stranger-then-standin.bin"))
        self.assertEqual(keys, [read(SIG, "stranger.digest"), read(SIG, "standin.digest")])

    def test_the_forged_signature_has_a_block_and_fails_only_the_rsa_step(self):
        digest, blocks = imagecheck.signature_blocks(read(SIG, "forged-signature.bin"))
        self.assertEqual(len(blocks), 1)
        self.assertEqual(blocks[0]["image_digest"], digest)
        self.assertFalse(imagecheck.pss_valid(blocks[0], digest))

    def test_a_block_that_names_another_digest_fails(self):
        digest, blocks = imagecheck.signature_blocks(GOOD)
        self.assertTrue(imagecheck.pss_valid(blocks[0], digest))
        self.assertFalse(imagecheck.pss_valid(blocks[0], bytes(32)))

    def test_a_signature_over_the_modulus_or_zero_fails(self):
        digest, blocks = imagecheck.signature_blocks(GOOD)
        for signature in (0, blocks[0]["n"], blocks[0]["n"] + 1):
            self.assertFalse(imagecheck.pss_valid({**blocks[0], "signature": signature}, digest))

    def test_a_block_with_a_bad_crc_ends_the_list(self):
        data = bytearray(GOOD)
        data[len(data) - 4096 + 1196] ^= 1
        with self.assertRaises(imagecheck.CheckError) as e:
            imagecheck.signed_by(bytes(data))
        self.assertIn("no signature block", str(e.exception))

    def test_a_wrong_magic_or_version_is_no_block(self):
        raw = bytearray(GOOD[-4096 : -4096 + imagecheck.SIG_BLOCK_LEN])
        self.assertIsNotNone(imagecheck.parse_block(bytes(raw)))
        for at in (0, 1):
            damaged = bytearray(raw)
            damaged[at] ^= 0xFF
            self.assertIsNone(imagecheck.parse_block(bytes(damaged)))

    def test_an_image_that_is_not_sector_aligned_is_named(self):
        for data in (GOOD[:-1], GOOD + b"\xff", b""):
            with self.assertRaises(imagecheck.CheckError) as e:
                imagecheck.signature_blocks(data)
            self.assertIn("no padded image with a signature sector", str(e.exception))

    def test_a_sector_inside_the_image_is_named(self):
        with self.assertRaises(imagecheck.CheckError) as e:
            imagecheck.signature_blocks(GOOD[:-4096])
        self.assertIn("starts inside the image", str(e.exception))

    def test_a_sector_of_padding_is_no_signature(self):
        with self.assertRaises(imagecheck.CheckError) as e:
            imagecheck.signature_blocks(GOOD[:-4096] + b"\xff" * 4096)
        self.assertIn("no signature block", str(e.exception))

    def test_the_image_length_is_where_the_hash_ends(self):
        end = imagecheck.image_len(GOOD)
        self.assertEqual(end, 688)  # the length of the unsigned image `dump_fixture_image` wrote
        self.assertEqual(GOOD[end:-4096], b"\xff" * (len(GOOD) - 4096 - end))

    def test_a_chip_other_than_the_s3_or_no_segment_is_named(self):
        for at, value, what in ((12, 5, "not an ESP32-S3"), (1, 0, "0 segments"), (0, 0, "not an ESP image")):
            data = bytearray(GOOD)
            data[at] = value
            with self.assertRaises(imagecheck.CheckError) as e:
                imagecheck.image_len(bytes(data))
            self.assertIn(what, str(e.exception))

    def test_segments_that_run_past_the_file_are_named(self):
        data = bytearray(GOOD[:300])
        with self.assertRaises(imagecheck.CheckError):
            imagecheck.image_len(bytes(data))


class ReadDescriptor(unittest.TestCase):
    def test_the_fixture_has_the_fields_of_its_kind(self):
        got = imagecheck.read_descriptor(GOOD, PARAMS)
        self.assertEqual(
            got,
            {"version": "0.1.0", "kind": "A", "board": "waveshare-esp32-s3-epaper-1.54-v2",
             "data_gen": 1, "min_updater": 1, "updater_version": 0},
        )  # fmt: skip

    def test_the_other_kinds_field_may_not_be_set(self):
        data = bytearray(GOOD)
        struct.pack_into("<I", data, 0x120 + 68, 1)
        with self.assertRaises(imagecheck.CheckError) as e:
            imagecheck.read_descriptor(bytes(data), PARAMS)
        self.assertIn("other kind's field", str(e.exception))

    def test_an_unknown_kind_a_missing_descriptor_and_a_short_image_are_named(self):
        data = bytearray(GOOD)
        data[0x120 + 8] = ord("C")
        for image, what in ((bytes(data), "not A or B"), (bytes(GOOD[:0x120]) + bytes(96), "no descriptor"),
                            (GOOD[:100], "too short"), (bytes(len(GOOD)), "esp_app_desc_t")):  # fmt: skip
            with self.assertRaises(imagecheck.CheckError) as e:
                imagecheck.read_descriptor(image, PARAMS)
            self.assertIn(what, str(e.exception))


if __name__ == "__main__":
    unittest.main()
