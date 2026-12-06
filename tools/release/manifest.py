#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The release files of the website's flasher (manifest format 2; docs/release.md).

    python3 -I tools/release/manifest.py check-tag --tag vX.Y.Z[-rc.N]
    python3 -I tools/release/manifest.py make --out DIR --bootloader F --app F --updater F \\
        --elf F --updater-elf F --third-party F --commit SHA [--tag T] [--signer project|test] \\
        [--with-locked-install [--bootloader-locked F]]
    python3 -I tools/release/manifest.py verify DIR
    python3 -I tools/release/manifest.py flash-line DIR [--locked]
    python3 -I tools/release/manifest.py locked-csv [--out FILE]
    python3 -I tools/release/manifest.py check-locked FILE        # the signed locked bootloader alone (tools/release/locked.sh)

`make` writes the ten files of a release into DIR (twelve with `--with-locked-install`, which is off: a release offers the open
install kind only until the locked kind's spare-board run has passed): it copies the open `bootloader.bin`, with the flag the
signed locked bootloader (`bootloader-locked.bin`, by default `tools/release/locked/bootloader.bin`, signed once by the user), A's signed image
(`FIRMWARE.BIN`, which the card and the over-the-air update also take), B's signed image (`UPDATER.BIN`), both ELFs and the
notices file (`THIRD-PARTY.md`, made by `tools/release/licences.py`; listed, never flashed), builds
`partition-table.bin` from `partitions.csv` and, with the flag, `partition-table-locked.bin` from `partitions-locked.csv` (made here from it: the
`coredump` row becomes `nodump`, data, undefined) with ESP-IDF's `gen_esp32part.py` (found in `.embuild`, or `--gen-tool`: the one that
exists on CI after the build) at the table offset of the build's generated sdkconfig (`CONFIG_PARTITION_TABLE_OFFSET`,
`--sdkconfig`, else the newest of any profile's; never a default), writes `ota_data_initial.bin` (the `otadata` partition's
size of 0xFF) and then `SHA256SUMS` and `manifest.json` (format 2: `parts` and, with the flag, `locked_parts`, `ota`, `updater`, `debug`, `notices`, `signer`).
Before anything is written it checks, for each kind the release has: no part overlaps the `nvs` partition or another part, none is
larger than its partition or ends beyond the 8 MB flash; both ELFs are product images (none of the words that tools/check.sh's
`--grep-image absent` looks for); A and B are padded images with a signature sector whose RSA signature verifies (`--signer project`:
by the project key of `tools/release/keys/`; `test`: by any key, a run by hand with a throwaway key), A's descriptor is kind A, B's
kind B, both name this board and the version of `firmware/Cargo.toml`, and A's `min_updater` is not above B's own version; the locked
bootloader, when there is one, carries valid signatures by the project key and the backup key; no input holds a private key. `--tag` must
equal `v` + the version of `firmware/Cargo.toml`. `verify` re-reads a finished folder (the artifact) against `partitions.csv`, the
hashes and the same rules, at the table offset of `--sdkconfig` when given, else the manifest's own (which must still fit the
layout); the release has the locked kind exactly when its manifest has `locked_parts`, and then every file of it. Every problem is one line on stderr, the exit status is 1; standard library only.
"""

import argparse
import glob
import hashlib
import importlib.util
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def _imagecheck():
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "imagecheck.py")
    spec = importlib.util.spec_from_file_location("release_imagecheck", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


IC = _imagecheck()

FLASH_SIZE = 8 * 1024 * 1024  # the board's 8 MB; also manifest "flash_size"
BOOTLOADER_OFFSET = 0x0  # ESP32-S3: the second-stage bootloader (not in partitions.csv)
TABLE_OPTION = "CONFIG_PARTITION_TABLE_OFFSET"  # read from the build's sdkconfig, never assumed
TARGET = "xtensa-esp32s3-espidf"
TABLE_SECTOR = 0x1000  # the flash sector the table owns
TABLE_FILE_SIZE = 0xC00  # gen_esp32part.py's table: 96 entries of 32 bytes
FORMAT = 2
CHIP = "esp32s3"
FLASH_MODE = "dio"
FLASH_FREQ = "80m"
BOARD = "waveshare-esp32-s3-epaper-1.54-v2"
TAG_RE = re.compile(r"^v(\d+\.\d+\.\d+(-rc\.(\d+))?)$")
SIGNERS = ("project", "test")
KINDS = ("open", "locked")
KEYS = os.path.join(ROOT, "tools", "release", "keys")
LOCKED_BOOTLOADER = os.path.join(ROOT, "tools", "release", "locked", "bootloader.bin")
# A PEM private key: the header, a line break and the body's first line (or the legacy encrypted header). The header alone is no
# key: the TLS library in every image holds it as a string constant to parse keys with.
PRIVATE_KEY = re.compile(
    rb"-----BEGIN [A-Z0-9 ]*" + b"PRIVATE" + rb" KEY-----\r?\n(?:[A-Za-z0-9+/=]{60,}|Proc-Type:)"
)

# The parts to flash, in offset order, by the name the manifest gives them (both kinds), and the other files.
BOOTLOADER, TABLE, OTADATA, APP, UPDATER = (
    "bootloader",
    "partition-table",
    "ota_data_initial",
    "app",
    "updater",
)
ELF, UPDATER_ELF, LOCKED = "elf", "updater-elf", "locked-bootloader"
FLASHED = (BOOTLOADER, TABLE, OTADATA, APP, UPDATER)
KIND_FILES = {
    "open": {
        BOOTLOADER: "bootloader.bin",
        TABLE: "partition-table.bin",
        OTADATA: "ota_data_initial.bin",
        APP: "FIRMWARE.BIN",
        UPDATER: "UPDATER.BIN",
    },
    "locked": {
        BOOTLOADER: "bootloader-locked.bin",
        TABLE: "partition-table-locked.bin",
        OTADATA: "ota_data_initial.bin",
        APP: "FIRMWARE.BIN",
        UPDATER: "UPDATER.BIN",
    },
}
MANIFEST_LISTS = {"open": "parts", "locked": "locked_parts"}
DEBUG_FILES = {ELF: "firmware.elf", UPDATER_ELF: "updater.elf"}
NOTICES = "notices"
NOTICES_FILE = "THIRD-PARTY.md"  # listed in the manifest and in SHA256SUMS like the ELFs, never flashed
# The images `make` takes and `verify` re-reads, by the name they have in a release.
INPUT_FILES = {
    BOOTLOADER: KIND_FILES["open"][BOOTLOADER],
    LOCKED: KIND_FILES["locked"][BOOTLOADER],
    APP: KIND_FILES["open"][APP],
    UPDATER: KIND_FILES["open"][UPDATER],
    ELF: DEBUG_FILES[ELF],
    UPDATER_ELF: DEBUG_FILES[UPDATER_ELF],
    NOTICES: NOTICES_FILE,
}


def all_files(kinds=KINDS):
    """The files of a release that has `kinds`, besides `SHA256SUMS` and the manifest."""
    return sorted(
        {f for kind in kinds for f in KIND_FILES[kind].values()}
        | set(DEBUG_FILES.values())
        | {NOTICES_FILE}
    )


SUMS, MANIFEST = "SHA256SUMS", "manifest.json"
TYPE_CODES = {"app": 0, "data": 1}


class Failure(Exception):
    """One or more problems; `args[0]` is the list of lines."""


def fail(lines):
    raise Failure(list(lines))


def parse_size(text):
    text = text.strip()
    scale = {"K": 1024, "M": 1024 * 1024}.get(text[-1:].upper(), 1)
    return int(text[:-1] if scale > 1 else text, 0) * scale


def read_partitions(path):
    """The rows of partitions.csv as dicts with name, type, subtype, offset and size (all explicit)."""
    rows, errors = [], []
    with open(path, encoding="utf-8") as f:
        for number, line in enumerate(f, 1):
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            cells = [c.strip() for c in line.split(",")]
            try:
                if len(cells) < 5 or "" in cells[3:5]:
                    raise ValueError("a row needs name, type, subtype, offset and size")
                rows.append(
                    {
                        "name": cells[0],
                        "type": cells[1],
                        "subtype": cells[2],
                        "offset": parse_size(cells[3]),
                        "size": parse_size(cells[4]),
                    }
                )
            except ValueError as e:
                errors.append(f"{path}:{number}: {e}")
    if errors:
        fail(errors)
    return rows


def locked_partitions(partitions):
    """The table of the locked kind the same rows, the `coredump` row a `nodump` data/undefined row."""
    if not any(p["name"] == "coredump" for p in partitions):
        fail(["partitions.csv has no coredump partition to lock"])
    return [
        {**p, "name": "nodump", "type": "data", "subtype": "undefined"}
        if p["name"] == "coredump"
        else dict(p)
        for p in partitions
    ]


def partitions_csv_text(partitions):
    lines = ["# Name, Type, SubType, Offset, Size"]
    lines += [
        f"{p['name']}, {p['type']}, {p['subtype']}, {p['offset']:#x}, {p['size']:#x}"
        for p in partitions
    ]
    return "\n".join(lines) + "\n"


def read_table_offset(sdkconfig):
    """CONFIG_PARTITION_TABLE_OFFSET of a generated sdkconfig; a missing file or line is a failure, never 0x8000."""
    try:
        with open(sdkconfig, encoding="utf-8") as f:
            for line in f:
                if line.startswith(TABLE_OPTION + "="):
                    return int(line.split("=", 1)[1].strip(), 16)
    except (OSError, ValueError) as e:
        fail([f"cannot read {TABLE_OPTION} of {sdkconfig}: {e}"])
    fail([f"{sdkconfig} has no {TABLE_OPTION}"])


def newest_sdkconfig(root=ROOT):
    """The generated sdkconfig of the newest esp-idf-sys build of any profile (all read sdkconfig.defaults' offset)."""
    found = glob.glob(
        os.path.join(
            root, "target", TARGET, "*", "build", "esp-idf-sys-*", "out", "sdkconfig"
        )
    )
    if not found:
        fail(
            [
                f"no generated sdkconfig under target/{TARGET}: build the firmware first, or --sdkconfig"
            ]
        )
    return max(found, key=os.path.getmtime)


def find_partition(partitions, name=None, subtype=None):
    for p in partitions:
        if (name is None or p["name"] == name) and (
            subtype is None or p["subtype"] == subtype
        ):
            return p
    fail(
        [
            f"partitions.csv has no {'partition ' + name if name else subtype + ' partition'}"
        ]
    )


def plan_parts(partitions, sizes, table_offset):
    """The parts to flash: name, offset, size (the file's) and limit (what its region holds). `sizes` maps part to file size."""
    otadata = find_partition(partitions, name="otadata")
    app = find_partition(partitions, subtype="ota_0")
    updater = find_partition(partitions, subtype="ota_1")
    return [
        {
            "name": BOOTLOADER,
            "offset": BOOTLOADER_OFFSET,
            "size": sizes[BOOTLOADER],
            "limit": table_offset - BOOTLOADER_OFFSET,
        },
        {
            "name": TABLE,
            "offset": table_offset,
            "size": sizes[TABLE],
            "limit": TABLE_SECTOR,
        },
        {
            "name": OTADATA,
            "offset": otadata["offset"],
            "size": sizes[OTADATA],
            "limit": otadata["size"],
        },
        {
            "name": APP,
            "offset": app["offset"],
            "size": sizes[APP],
            "limit": app["size"],
        },
        {
            "name": UPDATER,
            "offset": updater["offset"],
            "size": sizes[UPDATER],
            "limit": updater["size"],
        },
    ]


def overlaps(a_off, a_size, b_off, b_size):
    return a_off < b_off + b_size and b_off < a_off + a_size


def check_layout(partitions, parts, flash_size=FLASH_SIZE):
    """On numbers: the problems as lines, none when the layout is fine."""
    errors = []
    nvs = find_partition(partitions, name="nvs")
    table = next(p["offset"] for p in parts if p["name"] == TABLE)
    regions = [("the partition table", table, TABLE_SECTOR)]
    if table % TABLE_SECTOR:
        errors.append(
            f"the partition table at {table:#x} is not on a {TABLE_SECTOR:#x} sector"
        )
    for i, p in enumerate(partitions):
        if p["offset"] < table:
            errors.append(
                f"partition {p['name']} starts at {p['offset']:#x}, before the partition table at {table:#x}"
            )
        if p["offset"] + p["size"] > flash_size:
            errors.append(
                f"partition {p['name']} ends at {p['offset'] + p['size']:#x}, beyond the {flash_size:#x} B flash"
            )
        for name, off, size in regions:
            if overlaps(p["offset"], p["size"], off, size):
                errors.append(f"partition {p['name']} overlaps {name}")
        for q in partitions[i + 1 :]:
            if overlaps(p["offset"], p["size"], q["offset"], q["size"]):
                errors.append(f"partitions {p['name']} and {q['name']} overlap")
    for i, part in enumerate(parts):
        name, off, size = part["name"], part["offset"], part["size"]
        if size > part["limit"]:
            errors.append(
                f"{name} is {size} B, larger than its partition ({part['limit']} B)"
            )
        if off + size > flash_size:
            errors.append(
                f"{name} ends at {off + size:#x}, beyond the {flash_size:#x} B flash"
            )
        if overlaps(off, size, nvs["offset"], nvs["size"]):
            errors.append(
                f"{name} overlaps the nvs partition ({nvs['offset']:#x}+{nvs['size']:#x}): a flash must never touch it"
            )
        for other in parts[i + 1 :]:
            if overlaps(off, size, other["offset"], other["size"]):
                errors.append(f"{name} and {other['name']} overlap")
    return errors


def check_kinds(partitions, table_offset, sizes_of, offsets=None, kinds=KINDS):
    """`check_layout` for each of `kinds`; `sizes_of(kind)` the file sizes, `offsets(kind)` the manifest's. A fault of the locked kind that the
    open kind has too is reported once; the locked kind's own are marked."""
    errors = []
    for kind in kinds:
        rows = partitions if kind == "open" else locked_partitions(partitions)
        planned = plan_parts(rows, sizes_of(kind), table_offset)
        if offsets:
            planned = [{**p, "offset": offsets(kind).get(p["name"], p["offset"])} for p in planned]
        found = [e for e in sorted(set(check_layout(rows, planned))) if e not in errors]
        errors += found if kind == "open" else [f"locked kind: {e}" for e in found]
    return errors


def product_words(root=ROOT):
    """The words a product image must not hold: tools/check.sh's lists (single source) and crates/core/src/sample.rs."""
    with open(os.path.join(root, "tools", "check.sh"), encoding="utf-8") as f:
        script = f.read()
    with open(
        os.path.join(root, "crates", "core", "src", "sample.rs"), encoding="utf-8"
    ) as f:
        titles = re.findall(r'^ *title: "(.*)",$', f.read(), re.M)
    field = re.search(r"^field_words=\((.*)\)$", script, re.M)
    subject = re.search(r'^test_ca_subject="([^"]*)"$', script, re.M)
    if len(titles) <= 5 or not field or not subject:
        fail(
            [
                f"cannot read the product words ({len(titles)} sample titles, field_words {bool(field)}, test CA {bool(subject)})"
            ]
        )
    words = (
        titles
        + ["TODO", "NOT YET", subject.group(1)]
        + re.findall(r'"([^"]+)"', field.group(1))
    )
    return words


NOTICES_HEAD = b"# Third-party notices"


def notices_problems(data):
    """The notices file is the one `tools/release/licences.py` writes (an empty or other file is no notice)."""
    if not data.startswith(NOTICES_HEAD):
        return [f"{NOTICES_FILE} is not the notices file of tools/release/licences.py"]
    return []


def check_product(elf_path, root=ROOT):
    """The ELF is no placeholders, fieldlog or fake-service build."""
    with open(elf_path, "rb") as f:
        data = f.read()

    def found(word):
        n = data.count(word.encode())
        # iCalendar's component name `VTODO` holds the marker, as in check.sh's grep
        return n - data.count(b"VTODO") if word == "TODO" else n

    return [
        f"{os.path.basename(elf_path)} holds '{w}': not a product image (placeholders, fieldlog or fake features)"
        for w in product_words(root)
        if found(w) > 0
    ]


def read_version(cargo_toml):
    with open(cargo_toml, "rb") as f:
        return tomllib.load(f)["package"]["version"]


def release_info(version, tag=None):
    """The version, channel and pre-release flag; with a tag, the tag must be `v` + the version."""
    if tag is not None:
        m = TAG_RE.match(tag)
        if not m:
            fail([f"tag '{tag}' is not vX.Y.Z or vX.Y.Z-rc.N"])
        if m.group(1) != version:
            fail(
                [
                    f"tag '{tag}' differs from the version {version} of firmware/Cargo.toml"
                ]
            )
    elif not re.match(r"^\d+\.\d+\.\d+(-rc\.\d+)?$", version):
        fail([f"version '{version}' is not X.Y.Z or X.Y.Z-rc.N"])
    rc = "-rc." in version
    return {
        "version": version,
        "tag": tag,
        "channel": "preview" if rc else "stable",
        "prerelease": rc,
    }


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def find_gen_tool(root=ROOT):
    for pattern in (
        os.path.join(
            os.environ.get("IDF_PATH", "\0"),
            "components",
            "partition_table",
            "gen_esp32part.py",
        ),
        os.path.join(
            root,
            ".embuild",
            "espressif",
            "esp-idf",
            "*",
            "components",
            "partition_table",
            "gen_esp32part.py",
        ),
    ):
        found = sorted(glob.glob(pattern))
        if found:
            return found[-1]
    fail(
        [
            "gen_esp32part.py not found (.embuild/espressif/esp-idf/*/components/partition_table, or --gen-tool)"
        ]
    )


def write_sums(out):
    names = sorted(n for n in os.listdir(out) if n not in (SUMS,))
    with open(os.path.join(out, SUMS), "w", encoding="utf-8") as f:
        for n in names:
            f.write(f"{sha256_file(os.path.join(out, n))}  {n}\n")


# ---------------------------------------------------------------- the images


def params_text():
    with open(
        os.path.join(ROOT, "crates", "core", "src", "params.rs"), encoding="utf-8"
    ) as f:
        return f.read()


def trusted_digests(project_key, backup_key):
    """The secure boot digests of the project's and the backup key's public halves."""
    out = {}
    for name, path in (("project", project_key), ("backup", backup_key)):
        try:
            with open(path, encoding="ascii") as f:
                out[name] = IC.key_digest(f.read())
        except (OSError, IC.CheckError) as e:
            fail([f"{path}: {getattr(e, 'strerror', None) or e}"])
    return out


def app_problems(label, data, kind, version, signer, trusted):
    """Problems of a signed A (`kind` "A") or B ("B"), and its descriptor (None when it cannot be read)."""
    try:
        desc = IC.read_descriptor(data, params_text())
    except IC.CheckError as e:
        return [f"{label}: {e}"], None
    errors = []
    for what, got, want in (
        ("kind", desc["kind"], kind),
        ("board", desc["board"], BOARD),
        ("version", desc["version"], version),
    ):
        if got != want:
            errors.append(
                f"{label}: the descriptor's {what} is {got!r}, expected {want!r}"
            )
    try:
        keys = IC.signed_by(data)
    except IC.CheckError as e:
        return errors + [f"{label}: {e}"], desc
    if not keys:
        errors.append(f"{label}: no signature block verifies")
    elif signer == "project" and trusted["project"] not in keys:
        errors.append(f"{label}: not signed by the project key (signer is 'project')")
    return errors, desc


def locked_bootloader_problems(label, data, trusted):
    """The locked bootloader carries a valid signature of the project key and of the backup key."""
    try:
        keys = IC.signed_by(data)
    except IC.CheckError as e:
        return [f"{label}: {e}"]
    return [
        f"{label}: no valid signature block by the {name} key"
        for name in ("project", "backup")
        if trusted[name] not in keys
    ]


def check_locked(path, project_key, backup_key):
    """The committed locked bootloader alone, before it is part of a release."""
    trusted = trusted_digests(project_key, backup_key)
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError as e:
        fail([f"{path}: {e.strerror}"])
    errors = check_magic_bytes(data, path) + locked_bootloader_problems(path, data, trusted)
    errors += private_key_problems({path: data})
    if errors:
        fail(errors)


def images_problems(images, version, signer, trusted):
    """All the checks of the bootloaders, A and B; the problems and A's and B's descriptors."""
    errors = check_magic_bytes(images[BOOTLOADER], INPUT_FILES[BOOTLOADER])
    if LOCKED in images:
        errors += locked_bootloader_problems(INPUT_FILES[LOCKED], images[LOCKED], trusted)
    a_errors, a = app_problems(INPUT_FILES[APP], images[APP], "A", version, signer, trusted)
    b_errors, b = app_problems(INPUT_FILES[UPDATER], images[UPDATER], "B", version, signer, trusted)
    errors += a_errors + b_errors
    if a and b and a["min_updater"] > b["updater_version"]:
        errors.append(
            f"{INPUT_FILES[APP]} needs updater {a['min_updater']}, {INPUT_FILES[UPDATER]} is {b['updater_version']}"
        )
    return errors, a, b


def check_magic_bytes(data, label, magic=0xE9):
    return (
        []
        if data[:1] == bytes([magic])
        else [f"{label}: does not start with the image magic {magic:#x}"]
    )


def private_key_problems(files):
    """`files` maps a name to its bytes; no private key PEM may be in any."""
    return [
        f"{name} holds a private key"
        for name, data in files.items()
        if PRIVATE_KEY.search(data)
    ]


# ---------------------------------------------------------------- make


def read_files(paths):
    data = {}
    for key, path in paths.items():
        try:
            with open(path, "rb") as f:
                data[key] = f.read()
        except OSError as e:
            fail([f"cannot read {path}: {e.strerror}"])
    return data


def make(args):
    info = release_info(read_version(args.cargo_toml), args.tag)
    table_offset = read_table_offset(args.sdkconfig or newest_sdkconfig(args.root))
    partitions = read_partitions(args.partitions)
    otadata = find_partition(partitions, name="otadata")
    trusted = trusted_digests(args.project_key, args.backup_key)
    kinds = KINDS if args.with_locked_install else ("open",)
    paths = {
        BOOTLOADER: args.bootloader,
        APP: args.app,
        UPDATER: args.updater,
        ELF: args.elf,
        UPDATER_ELF: args.updater_elf,
        NOTICES: args.third_party,
    }
    if "locked" in kinds:
        paths[LOCKED] = args.bootloader_locked
    inputs = read_files(paths)
    sizes = {"open": {BOOTLOADER: len(inputs[BOOTLOADER])}}
    if "locked" in kinds:
        sizes["locked"] = {BOOTLOADER: len(inputs[LOCKED])}
    for kind in kinds:
        sizes[kind].update(
            {
                TABLE: TABLE_FILE_SIZE,
                OTADATA: otadata["size"],
                APP: len(inputs[APP]),
                UPDATER: len(inputs[UPDATER]),
            }
        )
    errors = check_kinds(partitions, table_offset, lambda kind: sizes[kind], kinds=kinds)
    errors += check_product(args.elf, args.root) + check_product(
        args.updater_elf, args.root
    )
    image_errors, a, b = images_problems(inputs, info["version"], args.signer, trusted)
    errors += image_errors
    errors += notices_problems(inputs[NOTICES])
    errors += private_key_problems({INPUT_FILES[k]: d for k, d in inputs.items()})
    if errors:
        fail(errors)
    gen_tool = args.gen_tool or find_gen_tool(args.root)
    if os.path.isdir(args.out) and os.listdir(args.out):
        fail([f"{args.out} is not empty"])
    os.makedirs(args.out, exist_ok=True)
    for key, data in inputs.items():
        with open(os.path.join(args.out, INPUT_FILES[key]), "wb") as f:
            f.write(data)
    write_tables(args.out, gen_tool, args.partitions, partitions, table_offset, kinds)
    with open(os.path.join(args.out, KIND_FILES["open"][OTADATA]), "wb") as f:
        f.write(b"\xff" * otadata["size"])
    manifest = {
        "format": FORMAT,
        **info,
        "commit": args.commit,
        "chip": CHIP,
        "board": BOARD,
        "flash_size": "8MB",
        "flash_mode": FLASH_MODE,
        "flash_freq": FLASH_FREQ,
        "signer": args.signer,
        MANIFEST_LISTS["open"]: part_entries(
            args.out, "open", partitions, table_offset
        ),
        **(
            {
                MANIFEST_LISTS["locked"]: part_entries(
                    args.out, "locked", locked_partitions(partitions), table_offset
                )
            }
            if "locked" in kinds
            else {}
        ),
        "ota": {
            "file": KIND_FILES["open"][APP],
            "size": len(inputs[APP]),
            "sha256": hashlib.sha256(inputs[APP]).hexdigest(),
            "data_generation": a["data_gen"],
            "min_updater": a["min_updater"],
        },
        "updater": {
            "file": KIND_FILES["open"][UPDATER],
            "version": b["updater_version"],
        },
        "debug": debug_entries(args.out),
        "notices": notices_entries(args.out),
    }
    with open(os.path.join(args.out, MANIFEST), "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
        f.write("\n")
    write_sums(args.out)
    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as f:
            f.write(
                f"version={info['version']}\nchannel={info['channel']}\nprerelease={str(info['prerelease']).lower()}\n"
            )
    print(
        f"{info['version']} ({info['channel']}, signer {args.signer}): {', '.join(sorted(os.listdir(args.out)))}"
    )


def write_tables(out, gen_tool, partitions_csv, partitions, table_offset, kinds=KINDS):
    """`partition-table.bin` from partitions.csv itself, `partition-table-locked.bin` (when `kinds` has it) from the locked table made from it."""
    with tempfile.TemporaryDirectory() as tmp:
        locked_csv = os.path.join(tmp, "partitions-locked.csv")
        with open(locked_csv, "w", encoding="utf-8") as f:
            f.write(partitions_csv_text(locked_partitions(partitions)))
        for kind, csv in (("open", partitions_csv), ("locked", locked_csv)):
            if kind not in kinds:
                continue
            table = os.path.join(out, KIND_FILES[kind][TABLE])
            run = subprocess.run(
                [
                    sys.executable,
                    "-I",
                    gen_tool,
                    "--offset",
                    f"{table_offset:#x}",
                    csv,
                    table,
                ],
                capture_output=True,
                text=True,
            )
            if run.returncode != 0:
                fail(
                    [
                        f"{os.path.basename(gen_tool)} failed: {(run.stderr or run.stdout).strip()}"
                    ]
                )


def part_entries(out, kind, partitions, table_offset):
    sizes = {
        name: os.path.getsize(os.path.join(out, file))
        for name, file in KIND_FILES[kind].items()
    }
    return [
        {
            "name": p["name"],
            "file": KIND_FILES[kind][p["name"]],
            "offset": p["offset"],
            "size": sizes[p["name"]],
            "sha256": sha256_file(os.path.join(out, KIND_FILES[kind][p["name"]])),
        }
        for p in plan_parts(partitions, sizes, table_offset)
    ]


def file_entries(out, names):
    return [
        {
            "file": name,
            "size": os.path.getsize(os.path.join(out, name)),
            "sha256": sha256_file(os.path.join(out, name)),
        }
        for name in names
    ]


def debug_entries(out):
    return file_entries(out, (DEBUG_FILES[ELF], DEBUG_FILES[UPDATER_ELF]))


def notices_entries(out):
    return file_entries(out, (NOTICES_FILE,))


# ---------------------------------------------------------------- verify


def has_locked_kind(manifest, present):
    """The manifest lists the locked kind, or a file only that kind has is in the folder."""
    only_locked = {
        KIND_FILES["locked"][name]
        for name in (BOOTLOADER, TABLE)
    }
    return MANIFEST_LISTS["locked"] in manifest or bool(only_locked & set(present))


def table_entries(data):
    """(name, type code, offset, size) of the entries of a binary partition table."""
    entries = []
    for i in range(0, len(data) - 31, 32):
        magic, kind, _sub, offset, size, name, _flags = struct.unpack(
            "<HBBII16sI", data[i : i + 32]
        )
        if magic != 0x50AA:
            break
        entries.append((name.rstrip(b"\0").decode("ascii"), kind, offset, size))
    return entries


def verify(out, partitions_csv, table_offset=None, project_key=None, backup_key=None):
    """A finished folder: the ten files (twelve with the locked kind), the manifest against partitions.csv and the files, every hash, the images.

    The release has the locked kind exactly when its manifest has `locked_parts` (or a file of the kind is there, which then
    shows up as a missing list); `table_offset` is the build's (`--sdkconfig`); without it the manifest's own table offset is checked by the layout rules."""
    errors = []
    present = sorted(os.listdir(out)) if os.path.isdir(out) else []
    if MANIFEST not in present:
        return [f"missing file {MANIFEST}"]
    with open(os.path.join(out, MANIFEST), encoding="utf-8") as f:
        manifest = json.load(f)
    kinds = KINDS if has_locked_kind(manifest, present) else ("open",)
    if "locked" in kinds and MANIFEST_LISTS["locked"] not in manifest:
        errors.append(f"the folder has files of the locked kind but the manifest has no {MANIFEST_LISTS['locked']}")
    expected = sorted([*all_files(kinds), SUMS, MANIFEST])
    errors += [f"missing file {n}" for n in expected if n not in present]
    errors += [f"unexpected file {n}" for n in present if n not in expected]
    if errors:
        return errors
    partitions = read_partitions(partitions_csv)
    errors += manifest_header_problems(manifest)
    version = manifest.get("version", "")
    try:
        want = release_info(version, manifest.get("tag"))
    except Failure as e:
        return errors + e.args[0]
    for key in ("channel", "prerelease"):
        if manifest.get(key) != want[key]:
            errors.append(
                f"manifest {key} is {manifest.get(key)!r}, expected {want[key]!r}"
            )
    if not re.fullmatch(r"[0-9a-f]{7,40}", str(manifest.get("commit", ""))):
        errors.append(
            f"manifest commit {manifest.get('commit')!r} is not a hex commit id"
        )
    lists = {
        kind: {p.get("name"): p for p in manifest.get(MANIFEST_LISTS[kind], [])}
        for kind in kinds
    }
    if table_offset is None:
        table_offset = lists["open"].get(TABLE, {}).get("offset")
        if not isinstance(table_offset, int):
            return errors + [f"manifest part {TABLE} has no offset"]
    sizes = {
        kind: {
            name: os.path.getsize(os.path.join(out, file))
            for name, file in KIND_FILES[kind].items()
        }
        for kind in kinds
    }
    rows = {"open": partitions, "locked": locked_partitions(partitions)}
    for kind in kinds:
        errors += kind_list_problems(
            out, kind, manifest, lists[kind], rows[kind], sizes[kind], table_offset
        )
    claimed = {
        kind: {n: p["offset"] for n, p in lists[kind].items() if isinstance(p.get("offset"), int)}
        for kind in kinds
    }
    errors += check_kinds(
        partitions,
        table_offset,
        lambda kind: sizes[kind],
        lambda kind: claimed[kind],
        kinds,
    )
    errors += verify_manifest_files(out, manifest)
    errors += verify_files(out, partitions, kinds)
    errors += verify_images(
        out,
        manifest,
        project_key or os.path.join(KEYS, "project.pub.pem"),
        backup_key or os.path.join(KEYS, "backup.pub.pem"),
        kinds,
    )
    return errors


def manifest_header_problems(manifest):
    errors = []
    for key, want in (
        ("format", FORMAT),
        ("chip", CHIP),
        ("board", BOARD),
        ("flash_size", "8MB"),
        ("flash_mode", FLASH_MODE),
        ("flash_freq", FLASH_FREQ),
    ):
        if manifest.get(key) != want:
            errors.append(f"manifest {key} is {manifest.get(key)!r}, expected {want!r}")
    if manifest.get("signer") not in SIGNERS:
        errors.append(
            f"manifest signer is {manifest.get('signer')!r}, expected one of {SIGNERS}"
        )
    return errors


def kind_list_problems(out, kind, manifest, by_name, rows, sizes, table_offset):
    """`parts` or `locked_parts` against the files, in offset order, at the planned offsets."""
    label = MANIFEST_LISTS[kind]
    errors = []
    if [p.get("name") for p in manifest.get(label, [])] != list(FLASHED):
        errors.append(
            f"manifest {label} are {[p.get('name') for p in manifest.get(label, [])]}, expected {list(FLASHED)}"
        )
    for p in plan_parts(rows, sizes, table_offset):
        got = by_name.get(p["name"], {})
        path = os.path.join(out, KIND_FILES[kind][p["name"]])
        for key, want_value in (
            ("file", KIND_FILES[kind][p["name"]]),
            ("offset", p["offset"]),
            ("size", sizes[p["name"]]),
            ("sha256", sha256_file(path)),
        ):
            if got.get(key) != want_value:
                errors.append(
                    f"manifest {label} {p['name']}: {key} is {got.get(key)!r}, expected {want_value!r}"
                )
    return errors


def verify_manifest_files(out, manifest):
    """`debug` and `notices`, and the sizes and hashes of `ota` (the image the device downloads is the part A is flashed from)."""
    errors = []
    debug = manifest.get("debug", [])
    want = debug_entries(out)
    if debug != want:
        errors.append(
            "manifest debug entries do not match firmware.elf and updater.elf"
        )
    if manifest.get("notices", []) != notices_entries(out):
        errors.append(f"manifest notices entries do not match {NOTICES_FILE}")
    path = os.path.join(out, KIND_FILES["open"][APP])
    ota = manifest.get("ota", {})
    for key, want_value in (
        ("file", KIND_FILES["open"][APP]),
        ("size", os.path.getsize(path)),
        ("sha256", sha256_file(path)),
    ):
        if ota.get(key) != want_value:
            errors.append(
                f"manifest ota: {key} is {ota.get(key)!r}, expected {want_value!r}"
            )
    return errors


def verify_images(out, manifest, project_key, backup_key, kinds=KINDS):
    """The signatures and descriptors of the images against the manifest."""
    trusted = trusted_digests(project_key, backup_key)
    wanted = (BOOTLOADER, *((LOCKED,) if "locked" in kinds else ()), APP, UPDATER)
    data = read_files({key: os.path.join(out, INPUT_FILES[key]) for key in wanted})
    errors, a, b = images_problems(
        data, manifest.get("version"), manifest.get("signer"), trusted
    )
    ota, updater = manifest.get("ota", {}), manifest.get("updater", {})
    if a:
        for key, got in (
            ("data_generation", a["data_gen"]),
            ("min_updater", a["min_updater"]),
        ):
            if ota.get(key) != got:
                errors.append(
                    f"manifest ota: {key} is {ota.get(key)!r}, the descriptor of FIRMWARE.BIN says {got}"
                )
    if b and updater != {
        "file": KIND_FILES["open"][UPDATER],
        "version": b["updater_version"],
    }:
        errors.append(
            f"manifest updater is {updater!r}, UPDATER.BIN says version {b['updater_version']}"
        )
    everything = read_files({n: os.path.join(out, n) for n in os.listdir(out)})
    return errors + private_key_problems(everything)


def verify_files(out, partitions, kinds=KINDS):
    errors = []
    with open(os.path.join(out, SUMS), encoding="utf-8") as f:
        listed = dict(
            line.rstrip("\n").split("  ", 1)[::-1] for line in f if line.strip()
        )
    others = sorted(n for n in os.listdir(out) if n != SUMS)
    if sorted(listed) != others:
        errors.append(f"SHA256SUMS lists {sorted(listed)}, expected {others}")
    errors += [
        f"SHA256SUMS: {n} does not match"
        for n in others
        if n in listed and listed[n] != sha256_file(os.path.join(out, n))
    ]
    otadata = find_partition(partitions, name="otadata")
    with open(os.path.join(out, KIND_FILES["open"][OTADATA]), "rb") as f:
        if f.read() != b"\xff" * otadata["size"]:
            errors.append(
                f"{KIND_FILES['open'][OTADATA]} is not {otadata['size']} B of 0xFF"
            )
    for kind in kinds:
        rows = partitions if kind == "open" else locked_partitions(partitions)
        name = KIND_FILES[kind][TABLE]
        with open(os.path.join(out, name), "rb") as f:
            table = f.read()
        if len(table) != TABLE_FILE_SIZE:
            errors.append(f"{name} is {len(table)} B, expected {TABLE_FILE_SIZE}")
        want = [
            (p["name"], TYPE_CODES[p["type"]], p["offset"], p["size"]) for p in rows
        ]
        if table_entries(table) != want:
            errors.append(
                f"{name} does not hold the rows of {'partitions.csv' if kind == 'open' else 'partitions-locked.csv'}"
            )
    for name in (DEBUG_FILES[ELF], DEBUG_FILES[UPDATER_ELF]):
        with open(os.path.join(out, name), "rb") as f:
            if f.read(4) != b"\x7fELF":
                errors.append(f"{name} is not an ELF")
    with open(os.path.join(out, NOTICES_FILE), "rb") as f:
        errors += notices_problems(f.read())
    return errors


def flash_line(out, kind="open"):
    with open(os.path.join(out, MANIFEST), encoding="utf-8") as f:
        m = json.load(f)
    if MANIFEST_LISTS[kind] not in m:
        fail([f"{out} has no {kind} install kind: its manifest has no {MANIFEST_LISTS[kind]}"])
    pairs = " ".join(
        f"{p['offset']:#x} {p['file']}"
        for p in sorted(m[MANIFEST_LISTS[kind]], key=lambda p: p["offset"])
    )
    return (
        f"esptool --chip {m['chip']} write_flash --flash_mode {m['flash_mode']} --flash_freq {m['flash_freq']} "
        f"--flash_size {m['flash_size']} {pairs}"
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("check-tag")
    p.add_argument("--tag", required=True)
    p.add_argument("--cargo-toml", default=os.path.join(ROOT, "firmware", "Cargo.toml"))
    p = sub.add_parser("make")
    p.add_argument("--out", required=True)
    p.add_argument("--bootloader", required=True)
    p.add_argument(
        "--with-locked-install",
        action="store_true",
        help="also release the locked install kind (off: the release offers the open kind only)",
    )
    p.add_argument(
        "--bootloader-locked",
        default=LOCKED_BOOTLOADER,
        help="the signed locked bootloader, read only with --with-locked-install",
    )
    p.add_argument(
        "--app", required=True, help="A's signed, padded image (FIRMWARE.BIN)"
    )
    p.add_argument(
        "--updater", required=True, help="B's signed, padded image (UPDATER.BIN)"
    )
    p.add_argument("--elf", required=True)
    p.add_argument("--updater-elf", required=True)
    p.add_argument(
        "--third-party",
        required=True,
        help="the notices file (THIRD-PARTY.md of tools/release/licences.py)",
    )
    p.add_argument("--commit", required=True)
    p.add_argument("--tag")
    p.add_argument("--signer", choices=SIGNERS, default="project")
    p.add_argument("--partitions", default=os.path.join(ROOT, "partitions.csv"))
    p.add_argument("--cargo-toml", default=os.path.join(ROOT, "firmware", "Cargo.toml"))
    p.add_argument("--gen-tool")
    p.add_argument(
        "--sdkconfig",
        help="the build's generated sdkconfig (default: the newest under target/xtensa-esp32s3-espidf)",
    )
    p.add_argument(
        "--root",
        default=ROOT,
        help="where tools/check.sh, crates/core/src/sample.rs and .embuild are",
    )
    p.add_argument("--project-key", default=os.path.join(KEYS, "project.pub.pem"))
    p.add_argument("--backup-key", default=os.path.join(KEYS, "backup.pub.pem"))
    p.add_argument("--github-output")
    p = sub.add_parser("verify")
    p.add_argument("out")
    p.add_argument("--partitions", default=os.path.join(ROOT, "partitions.csv"))
    p.add_argument(
        "--sdkconfig",
        help="the build's generated sdkconfig: its table offset must be the manifest's",
    )
    p.add_argument("--project-key", default=os.path.join(KEYS, "project.pub.pem"))
    p.add_argument("--backup-key", default=os.path.join(KEYS, "backup.pub.pem"))
    p = sub.add_parser("check-locked")
    p.add_argument("file", help="the signed locked bootloader (tools/release/locked/bootloader.bin)")
    p.add_argument("--project-key", default=os.path.join(KEYS, "project.pub.pem"))
    p.add_argument("--backup-key", default=os.path.join(KEYS, "backup.pub.pem"))
    p = sub.add_parser("flash-line")
    p.add_argument("out")
    p.add_argument("--locked", action="store_true", help="the locked kind's files")
    p = sub.add_parser("locked-csv")
    p.add_argument("--partitions", default=os.path.join(ROOT, "partitions.csv"))
    p.add_argument("--out", help="the file to write (default: standard output)")
    args = parser.parse_args(argv)
    try:
        if args.command == "check-tag":
            info = release_info(read_version(args.cargo_toml), args.tag)
            print(f"{args.tag}: {info['channel']}, matches firmware/Cargo.toml")
        elif args.command == "make":
            make(args)
        elif args.command == "verify":
            offset = read_table_offset(args.sdkconfig) if args.sdkconfig else None
            errors = verify(
                args.out, args.partitions, offset, args.project_key, args.backup_key
            )
            if errors:
                fail(errors)
            print(
                f"{args.out}: the {len(os.listdir(args.out))} files agree with the manifest, its hashes, partitions.csv and the signatures"
            )
        elif args.command == "check-locked":
            check_locked(args.file, args.project_key, args.backup_key)
            print(f"{args.file}: signed by the project key and the backup key")
        elif args.command == "locked-csv":
            text = partitions_csv_text(
                locked_partitions(read_partitions(args.partitions))
            )
            if args.out:
                with open(args.out, "w", encoding="utf-8") as f:
                    f.write(text)
            else:
                print(text, end="")
        else:
            print(flash_line(args.out, "locked" if args.locked else "open"))
    except Failure as e:
        for line in e.args[0]:
            print(f"release: {line}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
