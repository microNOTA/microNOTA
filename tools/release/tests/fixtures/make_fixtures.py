#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Makes the signed images of this folder; run by hand, never by a check: the signatures are random (PSS salt).

    python3 -I tools/release/tests/fixtures/make_fixtures.py

Needs espsecure (the IDF python env under `.embuild/`). Three throwaway RSA-3072 keys are made in a temporary folder and deleted
with it, so the private halves exist nowhere; the public halves stay as `proj.pub.pem` (the stand-in for the project key),
`back.pub.pem` (the backup key) and `stranger.pub.pem` (any other key). The images are synthetic ESP32-S3 app images (one segment:
`esp_app_desc_t` and our 96-byte descriptor, the checksum byte and the appended SHA-256), padded and signed as
`espsecure sign_data --version 2` does:

    a-0.1.0-rc.1.bin, a-0.1.0.bin     kind A (data_gen 1, min_updater 1), signed by proj
    b-0.1.0-rc.1.bin, b-0.1.0.bin     kind B (updater_version 1), signed by proj
    a-stranger.bin, b-stranger.bin    version 0.1.0-rc.1, signed by stranger only (a `signer: "test"` release)
    boot-locked.bin                   a bootloader-like image with two blocks, proj then back (the locked kind's bootloader)
    boot-project-only.bin             the same, signed by proj alone
"""

import glob
import hashlib
import os
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(HERE))))
BOARD = b"waveshare-esp32-s3-epaper-1.54-v2"
MAGIC = b"NOTAIMG1"


def image(segment):
    """An ESP32-S3 image with one segment (`segment` is its data), the checksum byte and the appended SHA-256."""
    header = bytearray(24)
    header[0], header[1] = 0xE9, 1
    struct.pack_into("<I", header, 4, 0x40380000)
    struct.pack_into("<H", header, 12, 9)
    header[23] = 1
    body = struct.pack("<II", 0x3C020020, len(segment)) + segment
    data = bytes(header) + body
    pad = 15 - (len(data) % 16)
    checksum = 0xEF
    for b in segment:
        checksum ^= b
    data += b"\0" * pad + bytes([checksum])
    return data + hashlib.sha256(data).digest()


def app(version, kind):
    desc = bytearray(256)
    struct.pack_into("<I", desc, 0, 0xABCD5432)
    desc[16 : 16 + len(version)] = version.encode()
    ours = bytearray(96)
    ours[:8] = MAGIC
    ours[8] = ord(kind)
    ours[12 : 12 + len(BOARD)] = BOARD
    struct.pack_into("<I", ours, 60, 1)  # data_gen
    struct.pack_into(
        "<I", ours, 64 if kind == "A" else 68, 1
    )  # min_updater / updater_version
    return image(bytes(desc) + bytes(ours) + b"\xa5" * 64)


def bootloader():
    return image(bytes(range(256)) * 2)


def python():
    found = sorted(
        glob.glob(
            os.path.join(
                ROOT, ".embuild", "espressif", "python_env", "*", "bin", "python"
            )
        )
    )
    if not found:
        sys.exit("no .embuild/espressif/python_env: espsecure is not installed here")
    return found[-1]


def main():
    py = python()

    def run(*args):
        subprocess.run(
            [py, "-m", "espsecure", *args], check=True, cwd=ROOT, capture_output=True
        )

    with tempfile.TemporaryDirectory() as tmp:
        for name in ("proj", "back", "stranger"):
            run(
                "generate_signing_key",
                "--version",
                "2",
                "--scheme",
                "rsa3072",
                os.path.join(tmp, name + ".pem"),
            )
            run("extract_public_key", "--version", "2", "--keyfile", os.path.join(tmp, name + ".pem"),
                os.path.join(HERE, name + ".pub.pem"))  # fmt: skip

        def sign(out, data, *keys):
            raw = os.path.join(tmp, "unsigned.bin")
            with open(raw, "wb") as f:
                f.write(data)
            args = [
                a for k in keys for a in ("--keyfile", os.path.join(tmp, k + ".pem"))
            ]
            run(
                "sign_data",
                "--version",
                "2",
                *args,
                "--output",
                os.path.join(HERE, out),
                raw,
            )

        for version in ("0.1.0-rc.1", "0.1.0"):
            sign(f"a-{version}.bin", app(version, "A"), "proj")
            sign(f"b-{version}.bin", app(version, "B"), "proj")
        sign("a-stranger.bin", app("0.1.0-rc.1", "A"), "stranger")
        sign("b-stranger.bin", app("0.1.0-rc.1", "B"), "stranger")
        sign("boot-locked.bin", bootloader(), "proj", "back")
        sign("boot-project-only.bin", bootloader(), "proj")


if __name__ == "__main__":
    main()
