#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The screenshots of the docs: chosen snapshot goldens, enlarged 2x, in docs/images/.

python3 -I tools/docs/shots.py            write docs/images/<name>.png for every line of tools/docs/shots.txt
python3 -I tools/docs/shots.py --check    fail when a committed image is not its golden at 2x, is missing, or is not listed

Standard library only: the goldens are 200 x 200 one-bit grayscale PNGs, read and written here (zlib, struct). The list
(tools/docs/shots.txt) has one `<golden name> <image name>` a line; the golden is crates/ui-snapshots/golden/<golden name>.png.
The enlargement is nearest neighbour (each pixel becomes a 2 x 2 block), so the image shows the same pixels the tests check.
The output is byte-reproducible (fixed chunks, fixed zlib level); --check compares pixels, not bytes, so another zlib's
compression of the same picture still passes.

Exit status: 0 all good, 1 a mismatch or a bad list, 2 a usage error.
"""

import argparse
import os
import re
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", ".."))
GOLDEN_DIR = "crates/ui-snapshots/golden"
IMAGE_DIR = "docs/images"
LIST = "tools/docs/shots.txt"
SCALE = 2
SIGNATURE = b"\x89PNG\r\n\x1a\n"
NAME = re.compile(r"[a-z0-9][a-z0-9_-]*\Z")


class PngError(Exception):
    pass


def chunks(data):
    if data[:8] != SIGNATURE:
        raise PngError("not a PNG")
    pos = 8
    while pos + 12 <= len(data):
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + length]
        (crc,) = struct.unpack(">I", data[pos + 8 + length : pos + 12 + length])
        if zlib.crc32(kind + body) != crc:
            raise PngError(f"bad CRC in {kind!r}")
        yield kind, body
        pos += 12 + length
        if kind == b"IEND":
            return
    raise PngError("no IEND")


def paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    return b if pb <= pc else c


def unfilter(raw, width_bytes, height):
    """The rows of a one-byte-per-pixel-group PNG after the five filters (bit depth 1: one byte is the filter unit)."""
    stride = width_bytes + 1
    if len(raw) != stride * height:
        raise PngError("image data has the wrong length")
    rows, prev = [], bytes(width_bytes)
    for y in range(height):
        kind = raw[y * stride]
        cur = bytearray(raw[y * stride + 1 : (y + 1) * stride])
        for x in range(width_bytes):
            left = cur[x - 1] if x else 0
            up = prev[x]
            upleft = prev[x - 1] if x else 0
            if kind == 1:
                cur[x] = (cur[x] + left) & 255
            elif kind == 2:
                cur[x] = (cur[x] + up) & 255
            elif kind == 3:
                cur[x] = (cur[x] + (left + up) // 2) & 255
            elif kind == 4:
                cur[x] = (cur[x] + paeth(left, up, upleft)) & 255
            elif kind != 0:
                raise PngError(f"unknown filter {kind}")
        rows.append(bytes(cur))
        prev = rows[-1]
    return rows


def decode(data):
    """`(width, height, rows)` of a one-bit grayscale PNG: each row a list of 0 (black) and 1 (white)."""
    header, idat = None, []
    for kind, body in chunks(data):
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat.append(body)
    if header is None:
        raise PngError("no IHDR")
    width, height, depth, color, _, _, interlace = header
    if (depth, color, interlace) != (1, 0, 0):
        raise PngError("only non-interlaced 1-bit grayscale PNGs are read")
    raw = zlib.decompress(b"".join(idat))
    packed = unfilter(raw, (width + 7) // 8, height)
    rows = [
        [(row[x >> 3] >> (7 - (x & 7))) & 1 for x in range(width)] for row in packed
    ]
    return width, height, rows


def chunk(kind, body):
    return (
        struct.pack(">I", len(body))
        + kind
        + body
        + struct.pack(">I", zlib.crc32(kind + body))
    )


def encode(width, height, rows):
    """A one-bit grayscale PNG: IHDR, one IDAT (filter 0, zlib level 9), IEND; the same pixels give the same bytes."""
    raw = bytearray()
    for row in rows:
        packed = bytearray((width + 7) // 8)
        for x, bit in enumerate(row):
            if bit:
                packed[x >> 3] |= 0x80 >> (x & 7)
        raw += b"\0" + packed
    return (
        SIGNATURE
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 1, 0, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def scale(width, height, rows, factor=SCALE):
    out = []
    for row in rows:
        wide = [bit for bit in row for _ in range(factor)]
        out += [wide] * factor
    return width * factor, height * factor, out


def read_list(root):
    """`[(golden name, image name)]` from the list file; a bad line raises ValueError naming it."""
    entries, golden_seen, image_seen = [], set(), set()
    with open(os.path.join(root, LIST), encoding="utf-8") as f:
        for number, raw in enumerate(f, 1):
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) != 2 or not all(NAME.match(p) for p in parts):
                raise ValueError(
                    f"{LIST}:{number}: expected `<golden name> <image name>` in plain names"
                )
            golden, image = parts
            if image in image_seen:
                raise ValueError(f"{LIST}:{number}: image name {image} is listed twice")
            if golden in golden_seen:
                raise ValueError(f"{LIST}:{number}: golden {golden} is listed twice")
            golden_seen.add(golden)
            image_seen.add(image)
            entries.append((golden, image))
    if not entries:
        raise ValueError(f"{LIST} lists no screen")
    return entries


def golden_scaled(root, golden):
    path = os.path.join(root, GOLDEN_DIR, golden + ".png")
    with open(path, "rb") as f:
        return scale(*decode(f.read()))


def write_all(root, entries, out):
    os.makedirs(os.path.join(root, IMAGE_DIR), exist_ok=True)
    for golden, image in entries:
        width, height, rows = golden_scaled(root, golden)
        with open(os.path.join(root, IMAGE_DIR, image + ".png"), "wb") as f:
            f.write(encode(width, height, rows))
        print(f"{GOLDEN_DIR}/{golden}.png -> {IMAGE_DIR}/{image}.png", file=out)
    return []


def check_all(root, entries):
    """The mismatches: a missing golden or image, a different picture, an image no line of the list makes."""
    problems = []
    for golden, image in entries:
        target = f"{IMAGE_DIR}/{image}.png"
        try:
            want = golden_scaled(root, golden)
        except (OSError, PngError, zlib.error) as e:
            problems.append(f"{GOLDEN_DIR}/{golden}.png: cannot read the golden ({e})")
            continue
        try:
            with open(os.path.join(root, target), "rb") as f:
                have = decode(f.read())
        except FileNotFoundError:
            problems.append(f"{target}: missing (run tools/docs/shots.py)")
            continue
        except (OSError, PngError, zlib.error) as e:
            problems.append(f"{target}: unreadable ({e})")
            continue
        if have != want:
            problems.append(
                f"{target}: is not {GOLDEN_DIR}/{golden}.png at {SCALE}x (run tools/docs/shots.py)"
            )
    listed = {image + ".png" for _, image in entries}
    folder = os.path.join(root, IMAGE_DIR)
    for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        if name.endswith(".png") and name not in listed:
            problems.append(
                f"{IMAGE_DIR}/{name}: no line of {LIST} makes it (delete it or list it)"
            )
    return problems


def main(argv=None, out=sys.stdout):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare the committed images with the goldens",
    )
    parser.add_argument(
        "--root", default=ROOT, help="the tree to work in (the tests do)"
    )
    args = parser.parse_args(argv)
    try:
        entries = read_list(args.root)
    except (OSError, ValueError) as e:
        print(f"shots: {e}", file=out)
        return 1
    if not args.check:
        try:
            write_all(args.root, entries, out)
        except (OSError, PngError, zlib.error) as e:
            print(f"shots: {e}", file=out)
            return 1
        print(f"shots: wrote {len(entries)} images", file=out)
        return 0
    problems = check_all(args.root, entries)
    for problem in problems:
        print(problem, file=out)
    verdict = "FAILED" if problems else "ok"
    print(f"shots {verdict}: {len(entries)} images, {len(problems)} wrong", file=out)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
