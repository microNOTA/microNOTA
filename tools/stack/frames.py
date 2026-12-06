#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The largest stack frames of a firmware ELF built with `-Z emit-stack-sizes`.

    python3 -I tools/stack/frames.py ELF [--top N] [--min BYTES] [--first SUBSTR]... [--json]

LLVM writes a `.stack_sizes` section: pairs of (function address, frame size as a ULEB128). The linked ELF of the
Xtensa target keeps it (checked on the esp 1.98.1.0 toolchain), so the frames are read from the final image and named
by its symbol table. A frame is one function's own `sub sp`, not a call chain: the depth of a path is the sum of the
frames along it, which the field log's `k=stk` lines (event and view) tell. Functions whose frame is not
known (assembly, C without the flag) are absent, not zero. Standard library only.
"""

import argparse
import json
import re
import shutil
import struct
import subprocess
import sys

DEFAULT_FIRST = ("nota_core::app", "executor")
FUNC = 2
SHT_SYMTAB = 2


class FramesError(Exception):
    pass


def _cstr(blob, off):
    end = blob.find(b"\0", off)
    return blob[off : end if end >= 0 else len(blob)].decode("utf-8", "replace")


def read_sections(data):
    """{name: (type, offset, size)} and the raw section headers of a 32-bit little-endian ELF."""
    if data[:4] != b"\x7fELF" or data[4] != 1 or data[5] != 1:
        raise FramesError("not a 32-bit little-endian ELF")
    shoff = struct.unpack_from("<I", data, 0x20)[0]
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    raw = [
        struct.unpack_from("<10I", data, shoff + i * shentsize) for i in range(shnum)
    ]
    names_off = raw[shstrndx][4]
    sections = {}
    for r in raw:
        sections.setdefault(_cstr(data, names_off + r[0]), (r[1], r[4], r[5]))
    return sections, raw


def function_names(data, raw):
    """{address: name} of the FUNC symbols; the first symbol of an address wins."""
    names = {}
    for r in raw:
        if r[1] != SHT_SYMTAB:
            continue
        str_off = raw[r[6]][4]
        for k in range(r[5] // 16):
            nm, val, _size, info, _other, _shndx = struct.unpack_from(
                "<IIIBBH", data, r[4] + k * 16
            )
            if info & 15 == FUNC and val and val not in names:
                names[val] = _cstr(data, str_off + nm)
    return names


def uleb128(blob, pos):
    value = shift = 0
    while True:
        if pos >= len(blob):
            raise FramesError(".stack_sizes ends inside a frame size")
        byte = blob[pos]
        pos += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return value, pos


def read_entries(blob):
    """[(address, frame bytes)] of a `.stack_sizes` section (4-byte little-endian addresses)."""
    entries, pos = [], 0
    while pos < len(blob):
        if pos + 4 > len(blob):
            raise FramesError(".stack_sizes ends inside an address")
        (addr,) = struct.unpack_from("<I", blob, pos)
        size, pos = uleb128(blob, pos + 4)
        entries.append((addr, size))
    return entries


_ESCAPES = {
    "SP": "@", "BP": "*", "RF": "&", "LT": "<", "GT": ">", "LP": "(", "RP": ")", "C": ",",
}  # fmt: skip


def _unescape(part):
    if part.startswith("_$"):
        part = part[1:]
    part = re.sub(
        r"\$([A-Z]{1,2})\$", lambda m: _ESCAPES.get(m.group(1), m.group(0)), part
    )
    part = re.sub(r"\$u([0-9a-f]+)\$", lambda m: chr(int(m.group(1), 16)), part)
    return part.replace("..", "::")


def demangle(name):
    """A legacy Rust symbol (`_ZN4core3fmt5write17h<hash>E`) as a path; anything else as it is."""
    if not (name.startswith("_ZN") and name.endswith("E")):
        return name
    parts, pos = [], 3
    while pos < len(name) - 1:
        m = re.match(r"\d+", name[pos:])
        if not m:
            return name
        n = int(m.group(0))
        start = pos + len(m.group(0))
        parts.append(name[start : start + n])
        pos = start + n
    if parts and re.fullmatch(r"h[0-9a-f]{16}", parts[-1]):
        parts.pop()
    return "::".join(_unescape(p) for p in parts) or name


_CRATE_ID = re.compile(r"\[[0-9a-f]{8,16}\]")


def demangle_all(names, use_rustfilt=True):
    """The names demangled: by `rustfilt` when it is installed (the firmware's symbols are v0), else by `demangle`,
    which reads only the legacy scheme and leaves a v0 name as it is."""
    exe = shutil.which("rustfilt") if use_rustfilt else None
    if exe and names:
        done = subprocess.run(
            [exe],
            input="\n".join(names) + "\n",
            capture_output=True,
            text=True,
            check=False,
        )
        lines = [_CRATE_ID.sub("", n) for n in done.stdout.splitlines()]
        if done.returncode == 0 and len(lines) == len(names):
            return lines
    return [demangle(n) for n in names]


def frames(data, use_rustfilt=True):
    """[(frame bytes, name)] of every function with a recorded frame, largest first."""
    sections, raw = read_sections(data)
    if ".stack_sizes" not in sections:
        raise FramesError(
            "no .stack_sizes section: build with -Z emit-stack-sizes (tools/stack/README.md)"
        )
    _kind, off, size = sections[".stack_sizes"]
    names = function_names(data, raw)
    entries = read_entries(data[off : off + size])
    shown = demangle_all(
        [names.get(a, f"<{a:#010x}>") for a, _s in entries], use_rustfilt
    )
    out = [(s, n) for (_a, s), n in zip(entries, shown)]
    return sorted(out, key=lambda e: (-e[0], e[1]))


def select(found, firsts, top, minimum):
    """(the frames whose name holds one of `firsts`, the largest frames overall), each cut at `top`."""
    chosen = [e for e in found if e[0] >= minimum]
    first = [e for e in chosen if any(f in e[1] for f in firsts)]
    return first[:top], chosen[:top]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("elf")
    ap.add_argument("--top", type=int, default=25, help="lines per list (default 25)")
    ap.add_argument(
        "--min", type=int, default=0, help="ignore frames below this many bytes"
    )
    ap.add_argument(
        "--first",
        action="append",
        help="names to list first (default nota_core::app, executor)",
    )
    ap.add_argument(
        "--no-rustfilt",
        action="store_true",
        help="do not call rustfilt (legacy names only)",
    )
    ap.add_argument("--json", action="store_true", help="the same two lists as JSON")
    args = ap.parse_args(argv)
    try:
        with open(args.elf, "rb") as f:
            found = frames(f.read(), not args.no_rustfilt)
    except (OSError, FramesError) as e:
        print(f"frames: {e}", file=sys.stderr)
        return 2
    first, overall = select(
        found, tuple(args.first or DEFAULT_FIRST), args.top, args.min
    )
    if args.json:
        json.dump(
            {"first": first, "largest": overall, "functions": len(found)},
            sys.stdout,
            indent=1,
        )
        print()
        return 0
    print(f"{len(found)} functions with a frame")
    print(f"-- {', '.join(args.first or DEFAULT_FIRST)} --")
    for size, name in first:
        print(f"{size:7d}  {name}")
    print("-- largest overall --")
    for size, name in overall:
        print(f"{size:7d}  {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
