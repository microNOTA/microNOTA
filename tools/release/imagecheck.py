#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""What the built firmware carries: its image descriptor, the key digests and the symbols. Standard library only.

    python3 -I tools/release/imagecheck.py descriptor [--profile release] [--kind A|B] [--image FILE]
    python3 -I tools/release/imagecheck.py digests ELF --present project backup --absent dev
    python3 -I tools/release/imagecheck.py symbols ELF --present esp_ota_mark_app_valid_cancel_rollback --absent esp_wifi_init

`descriptor` reads the app image the `size` step padded (`target/check/size/<profile>.bin`, B's `<profile>.updater.bin`; `--image`
names another) and asserts: the ESP image header (magic 0xE9, chip ESP32-S3), `esp_app_desc_t` at 0x20 with the version of
firmware/Cargo.toml (not IDF's `git describe`), and our 96-byte descriptor at file offset 0x120 with the kind, `K_BOARD_ID`,
`K_DATA_GEN`, A's `min_updater` or B's `updater_version` `K_UPDATER_VERSION` and nothing else set. Constants are read from crates/core/src/params.rs, so a change there is followed.

`digests` searches an ELF for the raw 32 bytes of a key's digest (`tools/release/keys/<name>.pub.pem`, computed here as secure boot
v2 does: SHA-256 over n, e, R² mod n, -n⁻¹ mod 2^32, little-endian; `update::keys` is the same in Rust): each `--present` key must be
in it (the control: the search can see a digest), each `--absent` key must not (`dev` in a build without `dev-console`).
`symbols` lists the ELF's symbols with `nm` (`NOTA_NM` names another; the host's reads the Xtensa ELF) and checks that a name is
in one of them (`--present`, the control) or in none (`--absent`): a substring match, so `nota_web` finds the Rust mangling too
(so that B, the updater, links no Wi-Fi, audio, web or USB code).
Exit status 1 and one `imagecheck: …` line per failure.

The same module reads a finished image for `manifest.py`: `read_descriptor` (the version of `esp_app_desc_t` and
the fields of our descriptor), `signature_blocks` (the signature sector of a padded image or bootloader and the SHA-256 of the signed
part) and `signed_by` (the key digests of the blocks whose RSA-PSS signature verifies; the arithmetic is Python's, as `update::check`'s
`Verifier` port is on the device).
"""

import argparse
import base64
import hashlib
import os
import re
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
KEYS = os.path.join(HERE, "keys")

DESC_AT = 0x120
DESC_LEN = 96
APP_DESC_AT = 0x20
APP_DESC_MAGIC = 0xABCD5432
CHIP_ID_ESP32S3 = 9


class CheckError(Exception):
    pass


# ---------------------------------------------------------------- the key digest


SPKI_HEAD = bytes.fromhex(
    "308201a2300d06092a864886f70d01010105000382018f003082018a0282018100"
)
SPKI_TAIL = bytes.fromhex("0203010001")
N_BYTES = 384


def key_digest(pem_text):
    """The secure boot v2 digest of an RSA-3072 public key's PEM (e 65537)."""
    lines = [line.strip() for line in pem_text.splitlines() if line.strip()]
    if (
        len(lines) < 3
        or lines[0] != "-----BEGIN PUBLIC KEY-----"
        or lines[-1] != "-----END PUBLIC KEY-----"
    ):
        raise CheckError("not a PEM public key")
    try:
        der = base64.b64decode("".join(lines[1:-1]), validate=True)
    except ValueError as err:
        raise CheckError(f"damaged base64: {err}") from err
    if (
        len(der) != len(SPKI_HEAD) + N_BYTES + len(SPKI_TAIL)
        or not der.startswith(SPKI_HEAD)
        or not der.endswith(SPKI_TAIL)
    ):
        raise CheckError("not an RSA-3072 public key with e 65537")
    n = int.from_bytes(der[len(SPKI_HEAD) : len(SPKI_HEAD) + N_BYTES], "big")
    if n % 2 == 0 or n >> 3071 == 0:
        raise CheckError("not a secure boot modulus")
    rr = pow(2, 2 * 8 * N_BYTES, n)
    m_prime = -pow(n, -1, 1 << 32) % (1 << 32)
    fields = (
        n.to_bytes(N_BYTES, "little")
        + struct.pack("<I", 65537)
        + rr.to_bytes(N_BYTES, "little")
        + struct.pack("<I", m_prime)
    )
    return hashlib.sha256(fields).digest()


def key_file_digest(name):
    path = os.path.join(KEYS, f"{name}.pub.pem")
    try:
        with open(path, encoding="ascii") as fh:
            return key_digest(fh.read())
    except OSError as err:
        raise CheckError(f"{path}: {err.strerror}") from err
    except CheckError as err:
        raise CheckError(f"{path}: {err}") from err


def check_digests(elf, present, absent):
    """Problems with the digests in the ELF's bytes (empty when it holds exactly what is wanted)."""
    try:
        with open(elf, "rb") as fh:
            data = fh.read()
    except OSError as err:
        raise CheckError(f"{elf}: {err.strerror}") from err
    problems = []
    for name in present:
        if data.count(key_file_digest(name)) == 0:
            problems.append(
                f"the {name} key's digest is not in {elf}: the search cannot see a digest"
            )
    for name in absent:
        n = data.count(key_file_digest(name))
        if n:
            problems.append(f"the {name} key's digest is in {elf} ({n} time(s))")
    return problems


def elf_symbols(elf):
    """The symbol names of an ELF, from `nm` (the host's reads the Xtensa ELF; NOTA_NM names another)."""
    nm = os.environ.get("NOTA_NM", "nm")
    try:
        out = subprocess.run(
            [nm, elf], check=False, capture_output=True, text=True
        )
    except OSError as err:
        raise CheckError(f"{nm}: {err.strerror}") from err
    if out.returncode != 0:
        raise CheckError(f"{nm} {elf}: {out.stderr.strip() or 'failed'}")
    return [line.split(None, 2)[2] for line in out.stdout.splitlines() if len(line.split(None, 2)) == 3]


def check_symbols(elf, present, absent):
    """Problems with the names in the ELF's symbols (empty when it holds exactly what is wanted)."""
    names = elf_symbols(elf)
    if not names:
        raise CheckError(f"{elf}: no symbols: the search cannot see one")
    problems = []
    for word in present:
        if not any(word in name for name in names):
            problems.append(f"{word} is not in {elf}: the search cannot see a symbol")
    for word in absent:
        found = [name for name in names if word in name]
        if found:
            problems.append(f"{word} is in {elf} ({len(found)} symbol(s), {found[0]})")
    return problems


# ---------------------------------------------------------------- the descriptor


def const(source, name):
    """The value of `pub const NAME: T = value;` in params.rs (a number or a string)."""
    found = re.search(rf"pub const {name}: [\w&]+ = (?:(\d+)|\"([^\"]*)\");", source)
    if not found:
        raise CheckError(f"params.rs has no {name}")
    return int(found.group(1)) if found.group(1) is not None else found.group(2)


def crate_version():
    with open(os.path.join(ROOT, "firmware", "Cargo.toml"), encoding="utf-8") as fh:
        for line in fh:
            found = re.match(r'version = "([^"]+)"', line)
            if found:
                return found.group(1)
    raise CheckError("firmware/Cargo.toml has no version")


def check_descriptor(image, params, version, kind=b"A"):
    """Problems with an app image's header, `esp_app_desc_t` and our descriptor (empty when all is as planned)."""
    problems = []
    if len(image) < DESC_AT + 96:
        return [f"the image is {len(image)} B: too short for the descriptor"]
    if image[0] != 0xE9:
        problems.append(f"the image starts with {image[0]:#04x}, not 0xE9")
    chip = struct.unpack_from("<H", image, 12)[0]
    if chip != CHIP_ID_ESP32S3:
        problems.append(f"chip id {chip}, not the ESP32-S3's {CHIP_ID_ESP32S3}")
    # image header 24 B, then the first segment's 8 B header: its data starts at 0x20
    if struct.unpack_from("<I", image, APP_DESC_AT)[0] != APP_DESC_MAGIC:
        problems.append("esp_app_desc_t is not at 0x20")
    else:
        text = image[APP_DESC_AT + 16 : APP_DESC_AT + 48].split(b"\0")[0].decode()
        if text != version:
            problems.append(
                f"esp_app_desc_t.version is {text!r}, the crate's is {version!r}"
            )
    magic = const(params, "K_IMAGE_MAGIC").encode()
    board = const(params, "K_BOARD_ID").encode()
    want = bytearray(96)
    want[:8] = magic
    want[8:9] = kind
    want[12 : 12 + len(board)] = board
    struct.pack_into("<I", want, 60, const(params, "K_DATA_GEN"))
    # A names the oldest updater it needs (min_updater at 64), B its own version (updater_version at 68)
    struct.pack_into(
        "<I", want, 64 if kind == b"A" else 68, const(params, "K_UPDATER_VERSION")
    )
    if image[DESC_AT : DESC_AT + 96] != bytes(want):
        if image[DESC_AT : DESC_AT + 8] != magic:
            problems.append(f"no descriptor at file offset {DESC_AT:#x}")
        else:
            problems.append(
                f"the descriptor at {DESC_AT:#x} differs from the expected one:\n"
                f"  got  {image[DESC_AT : DESC_AT + 96].hex()}\n  want {bytes(want).hex()}"
            )
    return problems


def read_descriptor(image, params):
    """The version of `esp_app_desc_t` and our descriptor's fields of an app image (what the manifest names).

    A descriptor that is missing, of an unknown kind or with the other kind's field set is a `CheckError`."""
    if len(image) < DESC_AT + DESC_LEN:
        raise CheckError(f"the image is {len(image)} B: too short for the descriptor")
    if struct.unpack_from("<I", image, APP_DESC_AT)[0] != APP_DESC_MAGIC:
        raise CheckError("esp_app_desc_t is not at 0x20")
    desc = image[DESC_AT : DESC_AT + DESC_LEN]
    if desc[:8] != const(params, "K_IMAGE_MAGIC").encode():
        raise CheckError(f"no descriptor at file offset {DESC_AT:#x}")
    kind = chr(desc[8])
    data_gen, min_updater, updater_version = struct.unpack_from("<III", desc, 60)
    if kind not in "AB":
        raise CheckError(f"the descriptor's kind is {desc[8]:#04x}, not A or B")
    if (kind == "A" and updater_version) or (kind == "B" and min_updater):
        raise CheckError(f"a kind {kind} descriptor holds the other kind's field")
    return {
        "version": image[APP_DESC_AT + 16 : APP_DESC_AT + 48].split(b"\0")[0].decode(),
        "kind": kind,
        "board": desc[12:60].split(b"\0")[0].decode(),
        "data_gen": data_gen,
        "min_updater": min_updater,
        "updater_version": updater_version,
    }


# ---------------------------------------------------------------- the signature sector

SECTOR = 4096
SIG_BLOCK_LEN = 1216
MAX_SIG_BLOCKS = 3
SIG_MAGIC, SIG_VERSION_RSA = 0xE7, 2
SIG_CRC_AT, KEY_AT, KEY_END = 1196, 36, 812


def image_len(data):
    """Where the ESP image ends (segments, checksum padded to 16, the appended hash): the signature sector may not start before it."""
    if len(data) < 24 or data[0] != 0xE9:
        raise CheckError("not an ESP image (the first byte is not 0xE9)")
    if struct.unpack_from("<H", data, 12)[0] != CHIP_ID_ESP32S3:
        raise CheckError("not an ESP32-S3 image")
    if not 1 <= data[1] <= 16:
        raise CheckError(f"{data[1]} segments")
    pos = 24
    for _ in range(data[1]):
        if pos + 8 > len(data):
            raise CheckError("the image ends inside a segment header")
        pos += 8 + struct.unpack_from("<I", data, pos + 4)[0]
    end = (pos + 16) & ~15
    if data[23] == 1:
        end += 32
    if end > len(data):
        raise CheckError("the image ends inside its segments")
    return end


def parse_block(raw):
    """One secure boot v2 RSA block's fields, or None when it is no valid block (magic, version, CRC-32)."""
    if (
        raw[0] != SIG_MAGIC
        or raw[1] != SIG_VERSION_RSA
        or zlib.crc32(raw[:SIG_CRC_AT]) != struct.unpack_from("<I", raw, SIG_CRC_AT)[0]
    ):
        return None
    n = raw[KEY_AT : KEY_AT + N_BYTES]
    return {
        "image_digest": raw[4:36],
        "key_digest": hashlib.sha256(raw[KEY_AT:KEY_END]).digest(),
        "n": int.from_bytes(n, "little"),
        "e": struct.unpack_from("<I", raw, KEY_AT + N_BYTES)[0],
        "signature": int.from_bytes(raw[KEY_END : KEY_END + N_BYTES], "little"),
    }


def signature_blocks(data):
    """(SHA-256 of the signed part, the valid blocks) of a padded image or bootloader: the last 4 KiB sector holds up to three blocks."""
    if len(data) % SECTOR or len(data) < SECTOR:
        raise CheckError(f"{len(data)} B: no padded image with a signature sector")
    signed = len(data) - SECTOR
    if signed < image_len(data):
        raise CheckError("the signature sector starts inside the image")
    blocks = []
    for i in range(MAX_SIG_BLOCKS):
        block = parse_block(
            data[signed + i * SIG_BLOCK_LEN : signed + (i + 1) * SIG_BLOCK_LEN]
        )
        if block is None:
            break
        blocks.append(block)
    if not blocks:
        raise CheckError("the last sector holds no signature block")
    return hashlib.sha256(data[:signed]).digest(), blocks


def pss_valid(block, digest):
    """RSASSA-PSS (SHA-256, MGF1, 32 B salt: what `espsecure sign_data --version 2` makes) of `digest` under the block's own key."""
    n, e = block["n"], block["e"]
    if (
        block["image_digest"] != digest
        or n.bit_length() != 8 * N_BYTES
        or not 0 < block["signature"] < n
    ):
        return False
    em = pow(block["signature"], e, n).to_bytes(N_BYTES, "big")
    db_len = N_BYTES - 32 - 1
    masked, h = em[:db_len], em[db_len : db_len + 32]
    if em[-1] != 0xBC or em[0] & 0x80:
        return False
    mask = b"".join(
        hashlib.sha256(h + struct.pack(">I", c)).digest()
        for c in range(-(-db_len // 32))
    )
    db = bytearray(a ^ b for a, b in zip(masked, mask))
    db[0] &= 0x7F
    zeros = db_len - 32 - 1
    if any(db[:zeros]) or db[zeros] != 1:
        return False
    return hashlib.sha256(bytes(8) + digest + bytes(db[-32:])).digest() == h


def signed_by(data):
    """The key digests of the blocks whose RSA signature verifies for this image's own signed part (a bad block is left out)."""
    digest, blocks = signature_blocks(data)
    return [b["key_digest"] for b in blocks if pss_valid(b, digest)]


def default_image(profile, kind="A"):
    """The padded image the `size` step made: A's `<profile>.bin`, B's `<profile>.updater.bin`."""
    name = f"{profile}.bin" if kind == "A" else f"{profile}.updater.bin"
    return os.path.join(ROOT, "target", "check", "size", name)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    d = sub.add_parser("descriptor", help="the descriptor and version of an app image")
    d.add_argument("--profile", default="release")
    d.add_argument("--image")
    d.add_argument(
        "--kind",
        choices=["A", "B"],
        default="A",
        help="the application (A) or the updater (B)",
    )
    g = sub.add_parser("digests", help="key digests in an ELF")
    g.add_argument("elf")
    g.add_argument("--present", nargs="*", default=[])
    g.add_argument("--absent", nargs="*", default=[])
    y = sub.add_parser("symbols", help="symbol names in an ELF")
    y.add_argument("elf")
    y.add_argument("--present", nargs="*", default=[])
    y.add_argument("--absent", nargs="*", default=[])
    args = parser.parse_args(argv)
    try:
        if args.command == "descriptor":
            path = args.image or default_image(args.profile, args.kind)
            try:
                with open(path, "rb") as fh:
                    image = fh.read()
            except OSError as err:
                raise CheckError(
                    f"{path}: {err.strerror} (the size step makes it)"
                ) from err
            with open(
                os.path.join(ROOT, "crates", "core", "src", "params.rs"),
                encoding="utf-8",
            ) as fh:
                params = fh.read()
            version = crate_version()
            problems = check_descriptor(image, params, version, args.kind.encode())
            ok = f"descriptor ok: {path}: version {version}, kind {args.kind} at {DESC_AT:#x}"
        elif args.command == "symbols":
            problems = check_symbols(args.elf, args.present, args.absent)
            ok = f"symbols ok: present {','.join(args.present) or '-'}, absent {','.join(args.absent) or '-'}"
        else:
            problems = check_digests(args.elf, args.present, args.absent)
            ok = f"digests ok: present {','.join(args.present) or '-'}, absent {','.join(args.absent) or '-'}"
    except CheckError as err:
        problems = [str(err)]
    for line in problems:
        print(f"imagecheck: {line}", file=sys.stderr)
    if problems:
        return 1
    print(ok)
    return 0


if __name__ == "__main__":
    sys.exit(main())
