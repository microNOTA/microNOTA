#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The size report of the firmware image.

    python3 -I tools/size/report.py [--profile release|release-np]      measure, print, record (the `size` steps)
    python3 -I tools/size/report.py --show <commit> [--profile P]       print a recorded report again

Standard library only. It makes the app image with `esptool elf2image --secure-pad-v2` (the .embuild Python environment,
as CI does; padded as secure boot needs it, a few KB larger than `espflash save-image`'s),
reads the ELF's section headers and symbol table for the sections and for the owner of every symbol (a Rust crate by
its legacy `_ZN` or v0 `_R` mangling, an IDF component by the `lib*.a` archives of the esp-idf-sys build, the rest
`other`), prints the top 30 owners with the rest summed, the distance to the limit of A (and of B when the
updater's ELF `updater` is beside the app's), and the change against the nearest recorded first-parent commit of `main`. The
record of a clean tree is `<git common dir>/check-sizes/<commit>.<profile>.json` (README.md names its fields). Exit
status: 1 when A is larger than its limit (6.5 MiB) or B larger than its limit (896 KiB), 2 when nothing could be measured; a WARN never fails.
"""

import argparse
import glob
import hashlib
import json
import os
import re
import struct
import subprocess
import sys

P_SIZE_TOP = 30  # owners listed, the rest summed
P_SIZE_WARN = 32 * 1024  # a growth over this is a WARN row
P_SIZE_A = 6815744  # 6.5 MiB: the app image (A) over it fails
P_SIZE_B = 917504  # 896 KiB of B's 1 MiB slot: the updater image (B) over it fails
UPDATER_BIN = "updater"  # B's [[bin]] in firmware
SUM_TOLERANCE = 0.01  # owners and other against the sections' total
RECORD_FORMAT = 1
TARGET = "xtensa-esp32s3-espidf"
OTHER = "other"
NO_SYMBOL = "(no symbol)"
PSEUDO_OWNERS = (OTHER, NO_SYMBOL)

# (key, label, in the image, section names or a predicate); the order is the report's
SECTION_GROUPS = [
    ("flash_text", "flash code (.flash.text)", True, [".flash.text"]),
    (
        "flash_rodata",
        "flash read-only data (.flash.rodata, appdesc)",
        True,
        [".flash.rodata", ".flash.appdesc"],
    ),
    ("iram", "internal RAM code (.iram0.*)", True, [".iram0.vectors", ".iram0.text"]),
    ("dram_data", "internal RAM data (.dram0.data)", True, [".dram0.data"]),
    ("rtc", "RTC memory (.rtc.*)", True, lambda n: n.startswith(".rtc.")),
    (
        "dram_bss",
        "internal RAM zeroed (.dram0.bss), not in the image",
        False,
        [".dram0.bss", ".noinit"],
    ),
    (
        "ext_bss",
        "PSRAM zeroed (.ext_ram.bss), not in the image",
        False,
        [".ext_ram.bss"],
    ),
]

SHT_SYMTAB = 2
SHT_NOBITS = 8
STT_NOTYPE, STT_OBJECT, STT_FUNC, STT_FILE, STT_TLS = 0, 1, 2, 4, 6
SIZED_TYPES = (STT_NOTYPE, STT_OBJECT, STT_FUNC, STT_TLS)
SHN_LORESERVE = 0xFF00


class SizeError(Exception):
    pass


# ---------------------------------------------------------------- ELF and archive readers


class Section:
    def __init__(self, name, kind, addr, size):
        self.name, self.kind, self.addr, self.size = name, kind, addr, size


class Symbol:
    def __init__(self, name, addr, size, kind, shndx, file=None):
        self.name, self.addr, self.size, self.kind, self.shndx, self.file = (
            name,
            addr,
            size,
            kind,
            shndx,
            file,
        )


def _cstr(blob, off):
    end = blob.find(b"\0", off)
    return blob[off : end if end >= 0 else len(blob)].decode("utf-8", "replace")


def read_elf(data):
    """(sections, symbols) of a 32-bit little-endian ELF; a symbol remembers the STT_FILE entry before it."""
    if data[:4] != b"\x7fELF" or data[4] != 1 or data[5] != 1:
        raise SizeError("not a 32-bit little-endian ELF")
    shoff = struct.unpack_from("<I", data, 0x20)[0]
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
    raw = [
        struct.unpack_from("<10I", data, shoff + i * shentsize) for i in range(shnum)
    ]
    names_off = raw[shstrndx][4]
    sections = [Section(_cstr(data, names_off + r[0]), r[1], r[3], r[5]) for r in raw]
    symbols = []
    for r in raw:
        if r[1] != SHT_SYMTAB:
            continue
        str_off = raw[r[6]][4]
        file = None
        for k in range(r[5] // 16):
            nm, val, size, info, _other, shndx = struct.unpack_from(
                "<IIIBBH", data, r[4] + k * 16
            )
            kind = info & 15
            if kind == STT_FILE:
                file = _cstr(data, str_off + nm)
                continue
            symbols.append(
                Symbol(_cstr(data, str_off + nm), val, size, kind, shndx, file)
            )
    return sections, symbols


def read_archive(data):
    """[(member name, [(symbol name, size)])] of the defined, sized symbols of every ELF member of an `ar` archive."""
    if data[:8] != b"!<arch>\n":
        raise SizeError("not an ar archive")
    members, pos, longnames = [], 8, b""
    while pos + 60 <= len(data):
        name = data[pos : pos + 16].decode("ascii", "replace").strip()
        size = int(data[pos + 48 : pos + 58])
        body = data[pos + 60 : pos + 60 + size]
        pos += 60 + size + (size & 1)
        if name == "//":
            longnames = body
            continue
        if name in ("/", "/SYM64/", "__.SYMDEF"):
            continue
        if name.startswith("/") and name[1:].isdigit():
            name = longnames[int(name[1:]) :].split(b"\n")[0].decode().rstrip("/")
        else:
            name = name.rstrip("/")
        if body[:4] != b"\x7fELF":
            continue
        try:
            _sections, symbols = read_elf(body)
        except (SizeError, struct.error):
            continue
        defined = [
            (s.name, s.size)
            for s in symbols
            if s.shndx and s.shndx < SHN_LORESERVE and s.size and s.kind in SIZED_TYPES
        ]
        members.append((name, defined))
    return members


class CIndex:
    """Which IDF component defines a C symbol: name -> [(size, component, member)] from the lib*.a archives."""

    def __init__(self):
        self.by_name = {}
        self.archives = 0
        self.seen = set()

    def add_archive(self, component, data):
        """Reads one archive; a byte-identical copy under another name is skipped (ESP-IDF 6.0's mbedTLS 4 builds
        `libmbedcrypto.a` three times as `libtfpsacrypto.a`, which would make every symbol of it ambiguous)."""
        digest = hashlib.sha1(data).digest()
        if digest in self.seen:
            return
        self.seen.add(digest)
        self.archives += 1
        for member, defined in read_archive(data):
            for name, size in defined:
                self.by_name.setdefault(name, []).append((size, component, member))

    def add_file(self, path, kind="idf"):
        """One lib<name>.a, owner `<kind>:<name>`."""
        with open(path, "rb") as fh:
            self.add_archive(f"{kind}:{os.path.basename(path)[3:-2]}", fh.read())

    def add_dir(self, directory):
        for path in sorted(
            glob.glob(os.path.join(directory, "**", "lib*.a"), recursive=True)
        ):
            self.add_file(path)

    def owner(self, sym):
        """The component of the symbol, or None when no archive has it or several do and nothing tells them apart."""
        entries = self.by_name.get(sym.name)
        if not entries:
            return None
        for narrow in (
            lambda e: e[0] == sym.size,
            lambda e: sym.file is not None and e[2] == sym.file,
        ):
            if len({e[1] for e in entries}) == 1:
                break
            kept = [e for e in entries if narrow(e)]
            if kept:
                entries = kept
        comps = {e[1] for e in entries}
        return comps.pop() if len(comps) == 1 else None


# ---------------------------------------------------------------- owners of Rust symbols

_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def _legacy_crate(sym):
    """`_ZN` + length-prefixed segments: the first segment's crate (`_$LT$alloc..vec..Vec$GT$` is `alloc`)."""
    m = re.match(r"(\d+)", sym[3:])
    if not m:
        return None
    start = 3 + m.end()
    seg = sym[start : start + int(m.group(1))]
    if seg.startswith("_$LT$"):
        seg = seg[5:]
        while seg.startswith("$") and seg.find("$", 1) > 0:
            seg = seg[seg.index("$", 1) + 1 :]
    m = _IDENT.match(seg)
    if not m or m.group(0)[0].isupper():
        return None
    return m.group(0)


def _v0_crate(sym):
    """`_R` v0 mangling: the first crate root (`C`) of the path, which is the crate that defines a generic function,
    the self type of an impl or the trait of a blanket impl (`cargo-bloat` gives a generic instance to the crate that
    instantiated it instead)."""
    i, n = 2, len(sym)
    while i < n:
        c = sym[i]
        if c == "C":
            m = re.compile(r"C(?:s[0-9a-zA-Z]*_)?(\d+)_?").match(sym, i)
            if not m:
                return None
            ident = sym[m.end() : m.end() + int(m.group(1))]
            return ident if _IDENT.fullmatch(ident) else None
        if c == "N":
            i += 2
        elif c in "MX":
            i += 1
            if i < n and sym[i] == "s":
                j = sym.find("_", i)
                if j < 0:
                    return None
                i = j + 1
        elif c == "B":
            j = sym.find("_", i)
            if j < 0:
                return None
            i = j + 1
        else:
            i += 1
    return None


def rust_crate(name):
    """The crate a Rust symbol belongs to, or None when the name is not Rust or cannot be read."""
    if name.startswith("_R"):
        return _v0_crate(name)
    if name.startswith("_ZN"):
        return _legacy_crate(name)
    return None


# ---------------------------------------------------------------- measuring


def _group_of(name):
    for key, _label, _image, match in SECTION_GROUPS:
        if (name in match) if isinstance(match, list) else match(name):
            return key
    return None


def measure_elf(data, cindex):
    """{sections, owners, sections_total}: bytes per group, and per owner with the bytes without a symbol apart."""
    sections, symbols = read_elf(data)
    group_of = [_group_of(s.name) if s.size else None for s in sections]
    sizes = {key: 0 for key, *_ in SECTION_GROUPS}
    for sec, key in zip(sections, group_of):
        if key:
            sizes[key] += sec.size
    per_section = {}
    for sym in symbols:
        if (
            sym.size
            and sym.kind in SIZED_TYPES
            and sym.shndx < len(sections)
            and group_of[sym.shndx]
        ):
            per_section.setdefault(sym.shndx, []).append(sym)
    owners, named = {}, {key: 0 for key in sizes}
    for idx, syms in per_section.items():
        sec = sections[idx]
        end, limit = 0, sec.addr + sec.size
        for sym in sorted(syms, key=lambda s: (s.addr, -s.size)):
            start, stop = max(sym.addr, end), min(sym.addr + sym.size, limit)
            if stop <= start:
                continue
            end = stop
            owner = _owner(sym, cindex)
            owners[owner] = owners.get(owner, 0) + (stop - start)
            named[group_of[idx]] += stop - start
    gap = sum(sizes[k] - named[k] for k in sizes)
    if gap:
        owners[NO_SYMBOL] = gap
    return {"sections": sizes, "owners": owners, "sections_total": sum(sizes.values())}


def _owner(sym, cindex):
    crate = rust_crate(sym.name)
    if crate:
        return "rust:" + crate
    comp = cindex.owner(sym) if cindex else None
    return comp or OTHER


def sum_check(report):
    """(owners' sum, sections' total, relative difference): the numbers add up."""
    total = report["sections_total"]
    got = sum(report["owners"].values())
    return got, total, (abs(got - total) / total if total else 0.0)


# ---------------------------------------------------------------- the compare


def compare(now, base):
    """Rows (name, before, after, delta, warn) of every change between two records, image first, WARN over the warning threshold (32 KiB)."""
    rows = []

    def add(name, before, after):
        delta = after - before
        if delta:
            rows.append((name, before, after, delta, delta > P_SIZE_WARN))

    add("image", base["image_bytes"], now["image_bytes"])
    for key, label, *_ in SECTION_GROUPS:
        add(
            "section " + label.split(" (")[0],
            base["sections"].get(key, 0),
            now["sections"].get(key, 0),
        )
    for name in sorted(set(now["owners"]) | set(base["owners"])):
        add(name, base["owners"].get(name, 0), now["owners"].get(name, 0))
    return rows


# ---------------------------------------------------------------- git and the records


def git(repo, *args):
    try:
        out = subprocess.run(
            ["git", "-C", repo, *args], capture_output=True, text=True, check=True
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.strip()


def records_dir(repo):
    common = git(repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
    return os.path.join(common, "check-sizes") if common else None


def record_profile(args):
    """The record's profile name: the cargo profile, and for a build in another target dir its name too
    (`release.variant`), so a variant build never overwrites the product's record."""
    if args.target_dir:
        return f"{args.profile}.{os.path.basename(os.path.normpath(args.target_dir))}"
    return args.profile


def record_path(directory, commit, profile):
    return os.path.join(directory, f"{commit}.{profile}.json")


def load_record(path):
    try:
        with open(path, encoding="utf-8") as fh:
            rec = json.load(fh)
    except (OSError, ValueError):
        return None
    return rec if rec.get("format") == RECORD_FORMAT else None


def save_record(path, rec):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(rec, fh, indent=1, sort_keys=True)
        fh.write("\n")
    os.replace(tmp, path)


def find_baseline(repo, directory, commit, profile, mainline="main"):
    """(commit, record) of the nearest first-parent commit of `main` with a record: an ancestor of `commit` first."""
    listing = git(repo, "rev-list", "--first-parent", mainline)
    if not listing or not directory:
        return None
    candidates = [c for c in listing.split() if c != commit]
    ancestors = [
        c
        for c in candidates
        if git(repo, "merge-base", "--is-ancestor", c, commit) is not None
    ]
    for pool in (ancestors, candidates):
        for c in pool:
            rec = load_record(record_path(directory, c, profile))
            if rec:
                return c, rec
    return None


# ---------------------------------------------------------------- the report text


def grouped(n):
    return f"{n:,}".replace(",", " ")


def signed(n):
    return ("+" if n > 0 else "-" if n < 0 else " ") + grouped(abs(n))


def room_text(room):
    return f"{'+' if room >= 0 else '-'}{grouped(abs(room))} B"


def distance_line(label, limit_name, limit, size):
    """One distance row: `A (limit 6 815 744 B): N B free` or `OVER by N B, FAIL`."""
    room = limit - size
    return f"{label} ({limit_name} {grouped(limit)} B): " + (
        f"{grouped(room)} B free" if room >= 0 else f"OVER by {grouped(-room)} B, FAIL"
    )


def distance_lines(rec):
    """The rows for A and for B (`B: not built` when this profile has no updater image)."""
    b = rec.get("updater_image_bytes")
    return (
        distance_line("A", "limit", P_SIZE_A, rec["image_bytes"]),
        "B: no updater image in this build"
        if b is None
        else distance_line("B", "limit", P_SIZE_B, b)
        + f", image {grouped(b)} B",
    )


def over_limits(rec):
    """['A', 'B'] limits the record's images exceed."""
    b = rec.get("updater_image_bytes")
    over = ["A"] if rec["image_bytes"] > P_SIZE_A else []
    return over + (["B"] if b is not None and b > P_SIZE_B else [])


def render(rec, base=None, base_commit=None):
    """The report as text; its last line is the one the check set prints for the step."""
    out = [f"size report {rec['commit'][:9]} {rec['profile']}"]
    image = rec["image_bytes"]
    a_line, b_line = distance_lines(rec)
    out.append(
        f"image {grouped(image)} B (esptool elf2image --secure-pad-v2 of the ELF, {grouped(rec['elf_bytes'])} B)"
    )
    out += [a_line, b_line, "", "sections"]
    for key, label, in_image, _m in SECTION_GROUPS:
        out.append(f"  {label:<56} {grouped(rec['sections'].get(key, 0)):>11} B")
    got, total, off = sum_check(rec)
    owners = rec["owners"]
    named = sorted(
        ((v, k) for k, v in owners.items() if k not in PSEUDO_OWNERS), reverse=True
    )
    out += [
        "",
        f"owners (top {min(P_SIZE_TOP, len(named))} of {len(named)}, by bytes in all sections above)",
    ]
    for value, name in named[:P_SIZE_TOP]:
        out.append(f"  {name:<40} {grouped(value):>11} B {100 * value / total:5.1f} %")
    rest = named[P_SIZE_TOP:]
    if rest:
        out.append(
            f"  {'the rest (' + str(len(rest)) + ' owners)':<40} {grouped(sum(v for v, _ in rest)):>11} B"
        )
    for name, what in (
        (OTHER, "symbols in no crate or component"),
        (NO_SYMBOL, "bytes no symbol covers"),
    ):
        out.append(f"  {name:<40} {grouped(owners.get(name, 0)):>11} B   {what}")
    verdict = "ok" if off <= SUM_TOLERANCE else "OFF, the owner table does not add up"
    out.append(
        f"sum: owners {grouped(got)} B of sections {grouped(total)} B, off by {100 * off:.2f} % ({verdict})"
    )
    warns = 0
    if base is not None:
        rows = compare(rec, base)
        warns = sum(1 for r in rows if r[4])
        head = [r for r in rows if r[0] == "image"]
        rest_rows = [r for r in rows if r[0] != "image" and (r[4] or abs(r[3]) >= 1024)]
        shown = head + sorted(rest_rows, key=lambda r: -abs(r[3]))[:20]
        out += [
            "",
            f"change against {base_commit[:9]} (WARN: growth over {grouped(P_SIZE_WARN)} B)",
        ]
        for name, before, after, delta, warn in shown:
            out.append(
                f"  {name:<40} {signed(delta):>11} B  {grouped(before)} -> {grouped(after)}{'  WARN' if warn else ''}"
            )
        if not rows:
            out.append("  no change")
    else:
        out += ["", "no recorded commit of main to compare with"]
    room_a = P_SIZE_A - image
    b = rec.get("updater_image_bytes")
    b_text = "no B" if b is None else f"B {room_text(P_SIZE_B - b)}"
    out.append(
        f"size {rec['profile']}: image {grouped(image)} B, A {room_text(room_a)}, {b_text}, {warns} WARN"
        + "".join(f", FAIL {k} over its limit" for k in over_limits(rec))
        + ("" if off <= SUM_TOLERANCE else ", sum OFF")
    )
    return "\n".join(out)


# ---------------------------------------------------------------- the command


def repo_root():
    here = os.path.dirname(os.path.abspath(__file__))
    return git(here, "rev-parse", "--show-toplevel") or os.path.dirname(
        os.path.dirname(here)
    )


def idf_line(repo):
    """`6.0` for `ESP_IDF_VERSION = "tag:v6.0.3"` in .cargo/config.toml, else None."""
    try:
        with open(os.path.join(repo, ".cargo", "config.toml"), encoding="utf-8") as fh:
            m = re.search(r'^ESP_IDF_VERSION\s*=\s*"tag:v(\d+\.\d+)\.', fh.read(), re.M)
    except OSError:
        return None
    return m.group(1) if m else None


def make_image(repo, elf, out):
    """The image, padded for secure boot (`--secure-pad-v2`: what the release job signs), with the esptool
    of the IDF line the build used (`.embuild` holds the python env of every line it fetched, 5.5 beside 6.0 while
    the rollback line stays; images of both are byte-identical today)."""
    envs = os.path.join(repo, ".embuild", "espressif", "python_env")
    line = idf_line(repo)
    pythons = sorted(
        glob.glob(os.path.join(envs, f"idf{line}_*", "bin", "python"))
        if line
        else []
    ) or sorted(glob.glob(os.path.join(envs, "*", "bin", "python")))
    if not pythons:
        raise SizeError(
            "no .embuild/espressif/python_env: build the firmware once (esptool lives there)"
        )
    os.makedirs(os.path.dirname(out), exist_ok=True)
    cmd = [
        pythons[0],
        "-m",
        "esptool",
        "--chip",
        "esp32s3",
        "elf2image",
        "--flash_mode",
        "dio",
        "--flash_freq",
        "80m",
    ]
    cmd += ["--flash_size", "8MB", "--secure-pad-v2", "-o", out, elf]
    run = subprocess.run(cmd, capture_output=True, text=True)
    if run.returncode != 0:
        raise SizeError(
            "esptool elf2image failed:\n" + (run.stdout + run.stderr)[-600:]
        )


def newest_sys_dir(target_dir, profile):
    """The esp-idf-sys build directory of the profile that holds the IDF build (the newest one)."""
    found = glob.glob(
        os.path.join(target_dir, TARGET, profile, "build", "esp-idf-sys-*")
    )
    found = [
        d for d in found if os.path.isdir(os.path.join(d, "out", "build", "esp-idf"))
    ]
    return max(found, key=os.path.getmtime) if found else None


def add_linked_archives(cindex, repo, sys_dir):
    """The archives of the IDF build, the prebuilt ones esp-idf-sys hands the linker (Wi-Fi, PHY: the `output` file's
    `cargo:rustc-link-arg=<path>.a` lines) and the toolchain's C library, maths and `libgcc`."""
    cindex.add_dir(os.path.join(sys_dir, "out", "build"))
    try:
        with open(
            os.path.join(sys_dir, "output"), encoding="utf-8", errors="replace"
        ) as fh:
            lines = fh.read().splitlines()
    except OSError:
        lines = []
    for line in lines:
        path = line.split("=", 1)[1] if line.startswith("cargo:rustc-link-arg=") else ""
        base = os.path.basename(path)
        if base.startswith("lib") and base.endswith(".a") and os.path.isfile(path):
            cindex.add_file(path)
    gcc = build_gcc(sys_dir, repo)
    if not gcc:
        return
    for path in toolchain_libraries(gcc, uses_picolibc(sys_dir)):
        cindex.add_file(os.path.realpath(path), "tool")


def build_gcc(sys_dir, repo):
    """The C compiler this esp-idf-sys build used (`esp-idf-build.json`, `compiler`: 5.5 and 6.0 use different
    toolchain versions side by side in `.embuild`), else the first one found."""
    try:
        with open(
            os.path.join(sys_dir, "out", "esp-idf-build.json"), encoding="utf-8"
        ) as fh:
            gcc = json.load(fh).get("compiler")
    except (OSError, ValueError):
        gcc = None
    if gcc and os.path.isfile(gcc):
        return gcc
    found = sorted(
        glob.glob(
            os.path.join(
                repo,
                ".embuild",
                "espressif",
                "tools",
                "xtensa-esp-elf",
                "*",
                "xtensa-esp-elf",
                "bin",
                "xtensa-esp32s3-elf-gcc",
            )
        )
    )
    return found[-1] if found else None


def uses_picolibc(sys_dir):
    """Whether the generated sdkconfig of the build selects picolibc (ESP-IDF 6.0's default C library)."""
    try:
        with open(os.path.join(sys_dir, "out", "sdkconfig"), encoding="utf-8") as fh:
            return "CONFIG_LIBC_PICOLIBC=y" in fh.read().splitlines()
    except OSError:
        return False


def toolchain_libraries(gcc, picolibc):
    """The toolchain's C library, maths and `libgcc` that the image links: newlib's through the compiler's search
    path, picolibc's from the toolchain's `picolibc/` tree (the compiler's own answer is newlib's)."""
    paths = []
    for lib in ("libc.a", "libm.a", "libgcc.a", "libstdc++.a"):
        try:
            path = subprocess.run(
                [gcc, "-print-file-name=" + lib], capture_output=True, text=True
            ).stdout.strip()
        except OSError:
            continue
        paths.append(path)
    if picolibc:
        root = os.path.dirname(os.path.dirname(gcc))
        lib_dir = os.path.join(root, "picolibc", "xtensa-esp-elf", "lib", "esp32s3")
        paths = [p for p in paths if os.path.basename(p) not in ("libc.a", "libm.a")]
        paths += [os.path.join(lib_dir, name) for name in ("libc.a", "libm.a")]
    return [p for p in paths if os.path.isfile(p)]


def measure_updater(args, repo, target_dir):
    """The padded size of B's image, or None when this build has no updater ELF (`--updater-elf`, else `updater` beside
    the app's ELF in the profile's directory; with `--elf` only the explicit one); `--updater-image` skips esptool."""
    elf = args.updater_elf
    if elf is None and not args.elf:
        elf = os.path.join(target_dir, TARGET, args.profile, UPDATER_BIN)
        elf = elf if os.path.isfile(elf) else None
    if elf is None:
        return None
    if not os.path.isfile(elf):
        raise SizeError(f"no {elf}: build the updater first")
    image = args.updater_image
    if image is None:
        image = os.path.join(repo, "target", "check", "size", record_profile(args) + ".updater.bin")
        make_image(repo, elf, image)
    elif not os.path.isfile(image):
        raise SizeError(f"no image {image}")
    return os.path.getsize(image)


def measure(args, repo):
    target_dir = os.path.abspath(args.target_dir or os.path.join(repo, "target"))
    elf = args.elf or os.path.join(target_dir, TARGET, args.profile, "firmware")
    if not os.path.isfile(elf):
        raise SizeError(
            f"no {elf}: build it first (tools/check.sh --list shows the command)"
        )
    image = args.image
    if image is None:
        image = os.path.join(repo, "target", "check", "size", record_profile(args) + ".bin")
        make_image(repo, elf, image)
    elif not os.path.isfile(image):
        raise SizeError(f"no image {image}")
    updater = measure_updater(args, repo, target_dir)
    cindex = CIndex()
    sys_dir = None if args.archives else newest_sys_dir(target_dir, args.profile)
    if args.archives:
        cindex.add_dir(args.archives)
    elif sys_dir:
        add_linked_archives(cindex, repo, sys_dir)
    else:
        print(
            "note: no esp-idf-sys build output: every C symbol is `other`",
            file=sys.stderr,
        )
    with open(elf, "rb") as fh:
        data = fh.read()
    rec = measure_elf(data, cindex)
    rec.update(
        {
            "format": RECORD_FORMAT,
            "profile": record_profile(args),
            "image_bytes": os.path.getsize(image),
            "elf_bytes": len(data),
            "size_a_bytes": P_SIZE_A,
            "size_b_bytes": P_SIZE_B,
            "archives": cindex.archives,
        }
    )
    if updater is not None:
        rec["updater_image_bytes"] = updater
    return rec


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument(
        "--profile",
        default="release",
        help="cargo profile of the build: release or release-np",
    )
    ap.add_argument(
        "--show", metavar="COMMIT", help="print the recorded report of a commit"
    )
    ap.add_argument(
        "--elf", help="the ELF (default target/%s/<profile>/firmware)" % TARGET
    )
    ap.add_argument(
        "--target-dir",
        help="another cargo target directory (a variant build's target dir; default <repo>/target)",
    )
    ap.add_argument(
        "--image", help="an existing app image instead of running esptool elf2image"
    )
    ap.add_argument(
        "--updater-elf",
        help="B's ELF (default: `updater` beside the app's, when built)",
    )
    ap.add_argument(
        "--updater-image", help="an existing padded B image instead of running esptool"
    )
    ap.add_argument(
        "--archives",
        help="directory of the lib*.a archives (default: the esp-idf-sys build output)",
    )
    ap.add_argument(
        "--records", help="record directory (default <git common dir>/check-sizes)"
    )
    ap.add_argument(
        "--repo", help="the repository (default: the one this script is in)"
    )
    ap.add_argument(
        "--baseline",
        metavar="COMMIT",
        help="compare with this commit's record, not main's nearest",
    )
    ap.add_argument("--no-record", action="store_true", help="do not write the record")
    args = ap.parse_args(argv)
    repo = os.path.abspath(args.repo) if args.repo else repo_root()
    directory = args.records or records_dir(repo)
    try:
        if args.show:
            commit = (
                git(repo, "rev-parse", "--verify", args.show + "^{commit}") or args.show
            )
            rec = load_record(record_path(directory, commit, record_profile(args)))
            if rec is None:
                raise SizeError(
                    f"no {record_profile(args)} size record of {args.show} in {directory}"
                )
        else:
            commit = git(repo, "rev-parse", "HEAD") or "unknown"
            rec = measure(args, repo)
            rec["commit"] = commit
    except SizeError as err:
        print(f"size report: {err}", file=sys.stderr)
        return 2
    rec["commit"] = commit
    base = None
    if args.baseline:
        full = (
            git(repo, "rev-parse", "--verify", args.baseline + "^{commit}")
            or args.baseline
        )
        loaded = load_record(record_path(directory, full, record_profile(args)))
        base = (full, loaded) if loaded else None
    else:
        base = find_baseline(repo, directory, commit, record_profile(args))
    if not args.show and not args.no_record and directory:
        if git(repo, "status", "--porcelain") == "":
            save_record(record_path(directory, commit, record_profile(args)), rec)
        else:
            print(
                "note: the tree has uncommitted changes, no record written",
                file=sys.stderr,
            )
    print(render(rec, base[1] if base else None, base[0] if base else None))
    return 1 if over_limits(rec) else 0


if __name__ == "__main__":
    sys.exit(main())
