#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The recovery tool of an encrypted microNOTA card.

    python3 -I tools/cardcrypt/recover.py info IMAGE
    python3 -I tools/cardcrypt/recover.py check IMAGE [--code-file FILE]
    python3 -I tools/cardcrypt/recover.py decrypt IMAGE OUT [--code-file FILE] [--force]

IMAGE is a file made from the card (`dd`) or the card's block device, opened **read-only**; nothing is ever written to it.
The recovery code is asked for on the terminal (not echoed), read from `--code-file`, or taken from `--code` (which shows in
the process list: for tests). `info` prints the header (it holds no secret); `check` proves the code belongs to the card;
`decrypt` writes the plain volume (the card's sectors from the header's `data_lba` on) to OUT, a new file a computer mounts
(`mount -o loop`, a file manager, `fsck.fat`). OUT is written as `OUT.part` and renamed when whole, so a failed run leaves no
half image; it never overwrites without `--force`, never is the input and never is a device.

The layout: sector 0 (`NOTACRYP`, format 1, sector size 512, cipher `AES-128-XTS`, `data_lba`, sector
count, key check, CRC-32); the code is 26 Crockford base32 symbols (128 bits) and a CRC-5 symbol; keys and check are HMAC-SHA-256
of the secret; each sector is AES-128-XTS with the sector's number counted from `data_lba` as a 128-bit little-endian tweak.
Standard library only, but the decryption needs the `cryptography` package (OpenSSL's XTS): without it the tool prints a
`WARN` line and exits with 2. The code is never echoed in a message, a log or an error. Exit status: 0 done, 1 refused or
failed, 2 `cryptography` missing.
"""

import argparse
import getpass
import hashlib
import hmac
import os
import stat
import struct
import sys
import zlib

SECTOR = 512
MAGIC = b"NOTACRYP"
FORMAT = 1
CIPHER = b"AES-128-XTS" + bytes(5)
ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
DATA_SYMBOLS = 26
CODE_SYMBOLS = DATA_SYMBOLS + 1
KEYS_LABEL = b"nota-card-xts-1"
CHECK_LABEL = b"nota-card-check"
CHUNK_SECTORS = 2048  # 1 MiB a read
PROGRESS_SECTORS = 512 * 1024  # a line on stderr each 256 MiB

PLAIN_FAT_TYPES = (0x01, 0x04, 0x06, 0x0B, 0x0C, 0x0E)


class Refused(Exception):
    """A message for the owner; never carries the code."""


class MissingCrypto(Exception):
    pass


def load_crypto():
    """The pieces of `cryptography` the decryption uses, or MissingCrypto."""
    try:
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
    except ImportError as err:
        raise MissingCrypto from err
    return Cipher, algorithms, modes


# ---- the recovery code ----------------------------------------------------------------------------------------------


def _crc5(symbols):
    crc = 0b11111
    for s in symbols:
        for b in range(4, -1, -1):
            top = ((crc >> 4) & 1) ^ ((s >> b) & 1)
            crc = (crc << 1) & 0b11111
            if top:
                crc ^= 0b00101
    return crc


def secret_from_code(text):
    """The 16 secret bytes of a typed code.

    Reading follows Crockford: lower case, `O` for 0, `I` and `L` for 1, `-` and white space skipped. Raises Refused
    ("does not check" for a wrong length, character, spare bits or check symbol).
    """
    symbols = []
    for ch in text:
        ch = ch.upper()
        if ch == "-" or ch.isspace():
            continue
        ch = {"O": "0", "I": "1", "L": "1"}.get(ch, ch)
        at = ALPHABET.find(ch)
        if at < 0 or len(symbols) > CODE_SYMBOLS:
            raise Refused("the recovery code does not check: type it again")
        symbols.append(at)
    if len(symbols) != CODE_SYMBOLS:
        raise Refused("the recovery code does not check: type it again")
    data, check = symbols[:DATA_SYMBOLS], symbols[DATA_SYMBOLS]
    if data[-1] & 0b11 or _crc5(data) != check:
        raise Refused("the recovery code does not check: type it again")
    bits = "".join(format(s, "05b") for s in data)[:128]
    return int(bits, 2).to_bytes(16, "big")


def key_check(secret):
    return hmac.new(secret, CHECK_LABEL, hashlib.sha256).digest()[:16]


def keys(secret):
    """(data key, tweak key), 16 bytes each."""
    mac = hmac.new(secret, KEYS_LABEL, hashlib.sha256).digest()
    return mac[:16], mac[16:]


# ---- sector 0 ---------------------------------------------------------------------------------------------------------


class Header:
    def __init__(self, data_lba, sector_count, check):
        self.data_lba = data_lba
        self.sector_count = sector_count
        self.key_check = check


def parse_header(sector):
    """The header of sector 0, or Refused (with what the sector looks like instead)."""
    if len(sector) < SECTOR:
        raise Refused("the image is shorter than one sector")
    sector = sector[:SECTOR]
    if sector[:8] != MAGIC:
        if _is_plain_fat(sector):
            raise Refused(
                "this is a plain card (a FAT boot sector), not an encrypted one: mount it as it is"
            )
        raise Refused(
            "this is not an encrypted microNOTA card (the first sector is not ours)"
        )
    if (
        zlib.crc32(sector[: SECTOR - 4])
        != struct.unpack_from("<I", sector, SECTOR - 4)[0]
    ):
        raise Refused("the card's header is damaged (its checksum fails)")
    format_, size = struct.unpack_from("<HH", sector, 8)
    if format_ != FORMAT:
        raise Refused(
            f"the card's format is {format_}: this tool reads format {FORMAT}; look for a newer tool"
        )
    if size != SECTOR:
        raise Refused(f"the card's sector size is {size}, not {SECTOR}")
    if sector[12:28] != CIPHER:
        raise Refused("the card's cipher is not AES-128-XTS")
    data_lba, count = struct.unpack_from("<IQ", sector, 28)
    if data_lba == 0 or data_lba >= count:
        raise Refused("the card's header describes an impossible layout")
    return Header(data_lba, count, bytes(sector[40:56]))


def _is_plain_fat(s):
    if s[510] != 0x55 or s[511] != 0xAA:
        return False
    per_sector = struct.unpack_from("<H", s, 11)[0]
    boot = (
        s[0] in (0xEB, 0xE9)
        and per_sector in (512, 1024, 2048, 4096)
        and s[13]
        and s[13] & (s[13] - 1) == 0
    )
    mbr = (
        s[446] in (0x00, 0x80)
        and s[450] in PLAIN_FAT_TYPES
        and struct.unpack_from("<I", s, 458)[0] > 0
    )
    return bool(boot or mbr)


def check_code(header, text):
    """The secret of `text` when it belongs to this card; Refused otherwise."""
    secret = secret_from_code(text)
    if not hmac.compare_digest(key_check(secret), header.key_check):
        raise Refused("this recovery code belongs to another card")
    return secret


# ---- decryption -------------------------------------------------------------------------------------------------------


def sector_decryptor(secret):
    """A function (volume sector number, 512 bytes) -> plain bytes; MissingCrypto without `cryptography`."""
    Cipher, algorithms, modes = load_crypto()
    data_key, tweak_key = keys(secret)
    aes = algorithms.AES(data_key + tweak_key)

    def decrypt(number, ciphertext):
        d = Cipher(aes, modes.XTS(number.to_bytes(16, "little"))).decryptor()
        return d.update(ciphertext) + d.finalize()

    return decrypt


def source_sectors(f):
    size = f.seek(0, os.SEEK_END)
    f.seek(0)
    return size // SECTOR


def decrypt_image(src, out, header, secret, progress=None):
    """Writes the plain volume to `out`; returns the number of sectors written."""
    decrypt = sector_decryptor(secret)
    have = min(source_sectors(src), header.sector_count)
    if have < header.sector_count:
        print(
            f"WARN: the image holds {have} of the {header.sector_count} sectors its header names: "
            "the files near the end may be missing",
            file=sys.stderr,
        )
    src.seek(header.data_lba * SECTOR)
    written = 0
    lba = header.data_lba
    while lba < have:
        want = min(CHUNK_SECTORS, have - lba)
        chunk = src.read(want * SECTOR)
        whole = len(chunk) // SECTOR
        if whole == 0:
            break
        out.write(
            b"".join(
                decrypt(lba - header.data_lba + i, chunk[i * SECTOR : (i + 1) * SECTOR])
                for i in range(whole)
            )
        )
        lba += whole
        written += whole
        if (
            progress
            and written // PROGRESS_SECTORS != (written - whole) // PROGRESS_SECTORS
        ):
            progress(written)
    return written


# ---- the command line -------------------------------------------------------------------------------------------------


def ask_code(args):
    if args.code is not None:
        return args.code
    if args.code_file is not None:
        with open(args.code_file, encoding="utf-8") as f:
            return f.read()
    if not sys.stdin.isatty():
        raise Refused(
            "no recovery code: use --code-file, or run the tool in a terminal to be asked"
        )
    return getpass.getpass("Recovery code (not shown): ")


def open_source(path):
    try:
        return open(path, "rb")
    except OSError as err:
        raise Refused(f"cannot read {path}: {err.strerror}") from err


def read_header(src):
    return parse_header(src.read(SECTOR))


def cmd_info(args):
    with open_source(args.image) as src:
        h = read_header(src)
    print(
        f"encrypted microNOTA card: AES-128-XTS, {h.sector_count} sectors ({h.sector_count * SECTOR} bytes)"
    )
    print(
        f"first encrypted sector (data_lba): {h.data_lba}, volume {(h.sector_count - h.data_lba) * SECTOR} bytes"
    )
    return 0


def cmd_check(args):
    with open_source(args.image) as src:
        h = read_header(src)
    check_code(h, ask_code(args))
    print("the recovery code belongs to this card")
    return 0


def _output_path(args):
    out = args.out
    if os.path.exists(out):
        if stat.S_ISBLK(os.stat(out).st_mode) or out.startswith("/dev/"):
            raise Refused("the output must be a new file, never a device")
        if os.path.samefile(out, args.image):
            raise Refused("the output is the input")
        if not args.force:
            raise Refused(f"{out} exists: choose another name, or add --force")
    elif out.startswith("/dev/"):
        raise Refused("the output must be a new file, never a device")
    return out


def cmd_decrypt(args):
    out_path = _output_path(args)
    with open_source(args.image) as src:
        h = read_header(src)
        secret = check_code(h, ask_code(args))
        sector_decryptor(secret)  # MissingCrypto before any file exists
        part = out_path + ".part"
        try:
            with open(part, "wb") as out:
                n = decrypt_image(
                    src,
                    out,
                    h,
                    secret,
                    lambda w: print(f"{w * SECTOR >> 20} MiB done", file=sys.stderr),
                )
            os.replace(part, out_path)
        except BaseException:
            if os.path.exists(part):
                os.remove(part)
            raise
    print(
        f"wrote {out_path}: {n * SECTOR} bytes, the card's plain volume; mount it, e.g. `mount -o loop,ro {out_path} DIR`"
    )
    return 0


def parser():
    p = argparse.ArgumentParser(
        prog="recover.py",
        description="Recover the files of an encrypted microNOTA card.",
    )
    sub = p.add_subparsers(dest="command", required=True)
    for name, helptext in (
        ("info", "show the header (no code needed)"),
        ("check", "check that the code belongs to the card"),
        ("decrypt", "write the card's plain volume"),
    ):
        s = sub.add_parser(name, help=helptext)
        s.add_argument(
            "image",
            help="a file made from the card, or the card's block device (read only)",
        )
        if name != "info":
            s.add_argument(
                "--code-file",
                help="a file holding the code (default: asked on the terminal)",
            )
            s.add_argument(
                "--code", help="the code itself (shows in the process list: for tests)"
            )
        if name == "decrypt":
            s.add_argument("out", help="the new plain image")
            s.add_argument("--force", action="store_true", help="overwrite OUT")
    return p


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        return {"info": cmd_info, "check": cmd_check, "decrypt": cmd_decrypt}[
            args.command
        ](args)
    except Refused as err:
        print(f"recover: {err}", file=sys.stderr)
        return 1
    except MissingCrypto:
        print(
            "WARN: the Python package `cryptography` is missing, so nothing can be decrypted: "
            "install it with `python3 -m pip install --user cryptography`",
            file=sys.stderr,
        )
        return 2
    except OSError as err:
        print(f"recover: {err.strerror or err}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
