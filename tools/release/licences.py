#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The licence check of the firmware image's dependencies, and the third-party notices file.

    python3 -I tools/release/licences.py [--out THIRD-PARTY.md] [--root firmware] [--metadata FILE] [--idf-dir DIR]

Standard library only, offline (`cargo metadata --offline --locked`). It lists the normal-dependency closure of the firmware
package for the ESP32-S3 target (build and dev dependencies never reach the image), checks every package's `license`
expression against the allow-list below (`OR` takes any allowed side, `AND` needs every side, `WITH` an allowed exception),
adds the ESP-IDF registry components of `components_esp32s3.lock`, ESP-IDF itself with its prebuilt radio libraries, and the
Rust standard library built with the firmware, and writes the notices file (name, version, licence, source), which also carries the hand-written tables of the other
third-party material (fonts, time-zone data, bootloaders, artwork, code written again, test data).

Exit status: 1 when a licence is unknown (none, or an expression that does not parse) or disallowed (not on the allow-list,
including a component whose version moved past the one this file knows), 2 when nothing could be measured. The file is
written only when every licence passes. A component's licence is also read from its cached `LICENSE` (and ESP-IDF's from
its checkout, when present) and must agree with the table here.
"""

import argparse
import json
import os
import re
import subprocess
import sys

TARGET = "xtensa-esp32s3-espidf"
ROOT_PACKAGE = "firmware"
OWN_LICENCE = "GPL-3.0-or-later"  # the licence of the project's own crates (workspace members), the only place it is allowed

ALLOWED = {
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "MPL-2.0",
    "CC0-1.0",
    "Unlicense",
}
# `Apache-2.0 WITH LLVM-exception` only loosens Apache-2.0's patent and attribution terms for compiled output.
ALLOWED_EXCEPTIONS = {"LLVM-exception"}

# The ESP-IDF registry components in the lock file: name -> (version, licence). A new component or a moved version is
# unknown until its licence is read and written here.
COMPONENTS = {
    "espressif/esp_codec_dev": ("1.6.2", "Apache-2.0"),
    "espressif/esp_tinyusb": ("3.0.1", "Apache-2.0"),
    "espressif/mdns": ("1.14.0", "Apache-2.0"),
}
# Third-party code a component carries inside itself: component -> (name, licence, what it is).
BUNDLED = {
    "espressif/esp_tinyusb": (
        "TinyUSB",
        "MIT",
        "the USB device stack, a copy inside esp_tinyusb 3.x",
    ),
}
IDF_VERSION_LOCK_KEY = "idf"
IDF_LICENCE = "Apache-2.0"
# Espressif's prebuilt, binary-only radio libraries linked from ESP-IDF: (component, libraries). Their README states the
# licence of ESP-IDF, Apache-2.0 ("Object" form).
PREBUILT = [
    (
        "esp_wifi",
        [
            "libcore",
            "libnet80211",
            "libpp",
            "libwapi",
            "libmesh",
            "libespnow",
            "libsmartconfig",
        ],
    ),
    ("esp_phy", ["libphy", "librftest", "libbtbb", "libbttestmode"]),
]
PREBUILT_LICENCE = "Apache-2.0"
# What the toolchain's `build-std` links besides the crates cargo resolves (read from the rust-src `Cargo.toml` files).
RUST_STD = [
    ("Rust standard library (core, alloc, std, panic_abort)", "MIT OR Apache-2.0"),
    (
        "compiler_builtins",
        "MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0)",
    ),
    (
        "the standard library's vendored crates (libc, hashbrown, addr2line, gimli, miniz_oxide, object, rustc-demangle, "
        "cfg-if, memchr, adler2, foldhash; each offers MIT or Apache-2.0, foldhash is Zlib)",
        "MIT OR Apache-2.0 OR Zlib",
    ),
]

# Licences the notice tables below may name besides the allow-list's: each has its text in `LICENSES/` (`CC0-1.0` and `MIT` only
# name a sampled lettering and a handful of register values, no text of theirs is copied).
NOTICE_LICENCES = {
    "GPL-3.0-or-later",
    "OFL-1.1",
    "WTFPL",
    "CC-BY-4.0",
    "LicenseRef-tzdata-public-domain",
    "BSD-3-Clause",
    "Apache-2.0",
    "CC0-1.0",
    "MIT",
}
# What is in the repository and the release besides the Rust and ESP-IDF code: (heading, introduction, rows of
# (what, author, licence, source)). Written by hand; a new third-party asset gets its row here.
OTHER_NOTICES = [
    (
        "Fonts",
        "The glyph tables compiled into the firmware are rasterised from these fonts, and the device's page serves two WOFF2 "
        "subsets of the first and fourth. Each font's licence text travels with its files (`crates/ui/fonts/`, "
        "`crates/web/assets/fonts/`). None of the licences declares a Reserved Font Name.",
        [
            (
                "Space Grotesk (display, number and title glyph tables; the page's content face: an instance of the variable "
                "font at weight 500 to 700, subset to Latin)",
                "2020 The Space Grotesk Project Authors",
                "OFL-1.1",
                "https://github.com/floriankarsten/space-grotesk",
            ),
            (
                "Fusion Bold Pixel Font 12 px (body glyph table; trimmed to U+0020 to U+007E, U+00B7 and U+2026)",
                "2026 TakWolf",
                "OFL-1.1",
                "https://github.com/pixel-font-studio/fusion-bold-pixel-font",
            ),
            (
                "JetBrains Mono Bold (timer glyph table)",
                "2020 The JetBrains Mono Project Authors",
                "OFL-1.1",
                "https://github.com/JetBrains/JetBrainsMono",
            ),
            (
                "Silkscreen Regular (label glyph table; the page's label face, subset to Latin)",
                "2001 The Silkscreen Project Authors",
                "OFL-1.1",
                "https://github.com/googlefonts/silkscreen",
            ),
            (
                "GohuFont uni 11 (row glyph table)",
                "Hugo Chargois",
                "WTFPL",
                "https://font.gohu.org",
            ),
        ],
    ),
    (
        "Data",
        "",
        [
            (
                "Time-zone table (zone names, POSIX rules, aliases) generated from the IANA time zone database, release 2026e",
                "The tz database contributors",
                "LicenseRef-tzdata-public-domain",
                "https://www.iana.org/time-zones",
            ),
        ],
    ),
    (
        "Bootloaders",
        "`bootloader.bin` and `bootloader-locked.bin` of a release are ESP-IDF's second-stage bootloader, built from this "
        "repository's configuration (`sdkconfig.defaults`, `sdkconfig.locked`). The locked one is built once, signed by the "
        "project's two keys and committed (`tools/release/locked/bootloader.bin`); its build record `SOURCE.txt` is "
        "GPL-3.0-or-later like the rest of the repository.",
        [
            (
                "ESP-IDF bootloader (`tools/release/locked/bootloader.bin`, built with ESP-IDF 6.0.3)",
                "Espressif Systems (Shanghai) CO LTD",
                "Apache-2.0",
                "https://github.com/espressif/esp-idf",
            ),
        ],
    ),
    (
        "Artwork",
        "The logo, the favicon and the icons are the project's own files under GPL-3.0-or-later. Their lettering and their "
        "drafts come from:",
        [
            (
                "The lowercase `micro` of the logo and the favicon is sampled from the Not Jam Pixel font (5 px)",
                "Not Jam",
                "CC0-1.0",
                "https://not-jam.itch.io/not-jam-font-pack",
            ),
            (
                "The 1-bit icons (calendar, check, clock not set, no entry) were reduced from draft sheets made with an image "
                "generator (GPT-5.4 Image 2, through OpenRouter) and corrected by hand; the drafts are not published",
                "the project",
                "GPL-3.0-or-later",
                "this repository (`crates/ui/src/icons.rs`)",
            ),
        ],
    ),
    (
        "Code written again from other projects",
        "A handful of register values and one idea, in `crates/platform/src/panel.rs` and `crates/core/src/ink.rs`. No file or "
        "text of these projects is copied into this repository.",
        [
            (
                "The partial-refresh values of the 1.54 inch V2 panel (`END_OPTION`, `GATE_VOLTAGE`, `SOURCE_VOLTAGE`, `VCOM`), "
                "as in `EPD_1in54_V2.c`",
                "Waveshare",
                "MIT",
                "https://github.com/waveshareteam/e-Paper",
            ),
            (
                "The fast refresh's one-frame waveform (the idea, written again)",
                "InkBoy's author",
                "MIT",
                "https://github.com/kuslota/InkBoy",
            ),
        ],
    ),
    (
        "Test data in the source repository",
        "Not part of the firmware image. These files were changed (shortened, values made up) from the sources named; the "
        "CC-BY-4.0 ones are credited to their authors as that licence asks (https://creativecommons.org/licenses/by/4.0/).",
        [
            (
                "Protocol examples adapted and shortened from RFC 4791, RFC 5545 and RFC 6578 (code components of the RFCs) "
                "(`crates/core/src/text/tests/fixtures/{rfc,ical/rfc,rrule}`, `.../ical/zones/rfc_new_york.ics`)",
                "the RFCs' authors and the IETF Trust",
                "BSD-3-Clause",
                "https://trustee.ietf.org/license-info",
            ),
            (
                "Response examples of the Microsoft Graph reference pages, shortened (`crates/core/src/connect/graph/tests/fixtures`); "
                "the licence is that of the pages' repository (content CC-BY-4.0, code samples MIT)",
                "Microsoft Corporation",
                "CC-BY-4.0",
                "https://learn.microsoft.com/en-us/graph/ (repository: https://github.com/microsoftgraph/microsoft-graph-docs-contrib)",
            ),
            (
                "Response shapes and error bodies of the Google Calendar and Tasks reference pages, with made-up values "
                "(`crates/core/src/connect/google/tests/fixtures`); the pages' footer states CC-BY-4.0 for the content "
                "and Apache-2.0 for code samples",
                "Google LLC",
                "CC-BY-4.0",
                "https://developers.google.com/workspace/calendar/api/v3/reference",
            ),
        ],
    ),
]


class LicenceError(ValueError):
    """An expression that is not SPDX (or cargo's old `A/B`)."""


_TOKEN = re.compile(r"\s*(\(|\)|[A-Za-z0-9.+\-]+)")


def tokenize(expr):
    expr = expr.replace("/", " OR ")
    out, pos = [], 0
    while pos < len(expr):
        m = _TOKEN.match(expr, pos)
        if not m:
            if expr[pos:].strip() == "":
                break
            raise LicenceError(f"cannot read {expr!r} at {expr[pos:]!r}")
        out.append(m.group(1))
        pos = m.end()
    if not out:
        raise LicenceError("empty expression")
    return out


def parse(expr):
    """The expression as a tree: ('id', name, exception|None), ('or', [..]) or ('and', [..])."""
    toks = tokenize(expr)
    pos = 0

    def peek():
        return toks[pos] if pos < len(toks) else None

    def take():
        nonlocal pos
        pos += 1
        return toks[pos - 1]

    def operand():
        t = peek()
        if t is None or t in (")", "AND", "OR", "WITH"):
            raise LicenceError(f"expected a licence in {expr!r}")
        if t == "(":
            take()
            node = disjunction()
            if peek() != ")":
                raise LicenceError(f"missing ) in {expr!r}")
            take()
            return node
        take()
        exc = None
        if peek() == "WITH":
            take()
            exc = peek()
            if exc is None or exc in ("(", ")", "AND", "OR", "WITH"):
                raise LicenceError(f"WITH without an exception in {expr!r}")
            take()
        return ("id", t, exc)

    def conjunction():
        parts = [operand()]
        while peek() == "AND":
            take()
            parts.append(operand())
        return parts[0] if len(parts) == 1 else ("and", parts)

    def disjunction():
        parts = [conjunction()]
        while peek() == "OR":
            take()
            parts.append(conjunction())
        return parts[0] if len(parts) == 1 else ("or", parts)

    tree = disjunction()
    if pos != len(toks):
        raise LicenceError(f"unexpected {toks[pos]!r} in {expr!r}")
    return tree


def satisfied(node, allowed=ALLOWED, exceptions=ALLOWED_EXCEPTIONS):
    """True when the expression can be met using only allowed licences."""
    kind = node[0]
    if kind == "id":
        return node[1] in allowed and (node[2] is None or node[2] in exceptions)
    results = [satisfied(n, allowed, exceptions) for n in node[1]]
    return any(results) if kind == "or" else all(results)


def verdict(expr, own=False):
    """`ok`, `unknown` (nothing, or unreadable) or `disallowed`, with a reason."""
    if not expr or not expr.strip():
        return "unknown", "no licence stated"
    try:
        tree = parse(expr)
    except LicenceError as e:
        return "unknown", str(e)
    if own and expr.strip() == OWN_LICENCE:
        return "ok", ""
    if satisfied(tree):
        return "ok", ""
    return "disallowed", f"{expr!r} is not met by the allow-list"


def source_url(pkg):
    src = pkg.get("source")
    name, version = pkg["name"], pkg["version"]
    if src is None:
        return "this repository"
    if src.startswith("registry+") and "crates.io" in src:
        return f"https://crates.io/crates/{name}/{version}"
    if src.startswith("git+"):
        return src[4:]
    return src


def closure(meta, root_name):
    """The packages of the normal-dependency closure (the image's crates), the root included."""
    pk = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    roots = [
        p["id"] for p in meta["packages"] if p["name"] == root_name and p["id"] in nodes
    ]
    if not roots:
        raise SystemExit(f"licences: no package {root_name!r} in the metadata")
    seen, stack = set(), list(roots)
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            if any(k.get("kind") is None for k in d["dep_kinds"]):
                stack.append(d["pkg"])
    return sorted((pk[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def cargo_metadata(root_dir):
    cmd = [
        "cargo",
        "metadata",
        "--offline",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        TARGET,
    ]
    r = subprocess.run(cmd, cwd=root_dir, capture_output=True, text=True)
    if r.returncode != 0:
        sys.stderr.write(r.stderr)
        raise SystemExit("licences: `cargo metadata` failed (offline, locked)")
    return json.loads(r.stdout)


def parse_lock(text):
    """name -> version of the entries under `dependencies:` of components_esp32s3.lock (the lines are two- and four-space)."""
    out, name, inside = {}, None, False
    for line in text.splitlines():
        if re.match(r"^\S", line):
            inside = line.startswith("dependencies:")
            name = None
            continue
        if not inside:
            continue
        m = re.match(r"^  (\S+):\s*$", line)
        if m:
            name = m.group(1)
            continue
        m = re.match(r"^    version:\s*['\"]?([^'\"\s]+)['\"]?\s*$", line)
        if m and name:
            out[name] = m.group(1)
    return out


def licence_of_text(text):
    """The SPDX id of a licence text this tool knows (Apache 2.0 and MIT), else None."""
    if "Apache License" in text and "Version 2.0" in text:
        return "Apache-2.0"
    if (
        re.search(r"\bMIT License\b", text)
        and "Permission is hereby granted, free of charge" in text
    ):
        return "MIT"
    return None


def cache_dirs():
    base = os.environ.get("IDF_COMPONENT_CACHE_PATH") or os.path.expanduser(
        "~/.cache/Espressif/ComponentManager"
    )
    if not os.path.isdir(base):
        return []
    return [os.path.join(base, d) for d in sorted(os.listdir(base))]


def cached_licence(name, version, sub=""):
    """The cached LICENSE of a component (or of a folder inside it), when the registry cache holds it."""
    folder = name.replace("/", "__") + "_" + version + "_"
    for d in cache_dirs():
        for e in sorted(os.listdir(d)):
            path = os.path.join(d, e, sub, "LICENSE")
            if e.startswith(folder) and os.path.isfile(path):
                with open(path, encoding="utf-8", errors="replace") as f:
                    return f.read()
    return None


def read_text(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return None


def component_rows(lock_text):
    """(rows, problems): the lock's components and what is bundled in them; a row is (name, version, licence, source)."""
    rows, problems = [], []
    lock = parse_lock(lock_text)
    for name, version in sorted(lock.items()):
        if name == IDF_VERSION_LOCK_KEY:
            continue
        known = COMPONENTS.get(name)
        if known is None:
            problems.append(
                f"component {name} {version}: unknown (not in the table of known components)"
            )
            continue
        if known[0] != version:
            problems.append(
                f"component {name}: the lock says {version}, the table knows {known[0]}; read its LICENSE and update"
            )
            continue
        found = cached_licence(name, version)
        if found is not None and licence_of_text(found) != known[1]:
            problems.append(
                f"component {name} {version}: its LICENSE reads {licence_of_text(found)!r}, the table says {known[1]!r}"
            )
            continue
        rows.append(
            (
                name,
                version,
                known[1],
                f"https://components.espressif.com/components/{name}/versions/{version}",
            )
        )
        if name in BUNDLED:
            b_name, b_licence, what = BUNDLED[name]
            found = cached_licence(name, version, "tinyusb")
            if found is not None and licence_of_text(found) != b_licence:
                problems.append(
                    f"{b_name} (in {name}): its LICENSE reads {licence_of_text(found)!r}, the table says {b_licence!r}"
                )
                continue
            rows.append((b_name, f"in {name} {version}", b_licence, what))
    for name in COMPONENTS:
        if name not in lock:
            problems.append(
                f"component {name} is in the table but not in the lock: remove it from the table"
            )
    return rows, problems


def idf_rows(lock_text, idf_dir):
    """ESP-IDF itself and its prebuilt libraries, checked against the checkout when there is one."""
    version = parse_lock(lock_text).get(IDF_VERSION_LOCK_KEY)
    problems, rows = [], []
    if not version:
        return rows, ["ESP-IDF: no version in the lock file"]
    root = os.path.join(idf_dir, "v" + version) if idf_dir else None
    if root and os.path.isdir(root):
        text = read_text(os.path.join(root, "LICENSE"))
        if text is None or licence_of_text(text) != IDF_LICENCE:
            problems.append(
                f"ESP-IDF {version}: its LICENSE does not read {IDF_LICENCE}"
            )
        for comp, libs in PREBUILT:
            readme = (
                read_text(os.path.join(root, "components", comp, "lib", "README.rst"))
                or ""
            )
            present = os.path.isdir(
                os.path.join(root, "components", comp, "lib", "esp32s3")
            )
            if not present:
                problems.append(
                    f"ESP-IDF {version}: components/{comp}/lib/esp32s3 is missing"
                )
            if readme and "Apache License 2.0" not in readme:
                problems.append(
                    f"ESP-IDF {version}: the README of {comp}'s libraries no longer states Apache 2.0"
                )
    rows.append(
        ("ESP-IDF", version, IDF_LICENCE, "https://github.com/espressif/esp-idf")
    )
    for comp, libs in PREBUILT:
        rows.append(
            (
                f"ESP-IDF prebuilt libraries of {comp} (binary only)",
                version,
                PREBUILT_LICENCE,
                f"components/{comp}/lib/esp32s3: " + ", ".join(libs),
            )
        )
    return rows, problems


def evaluate(rows, own_names=()):
    """Verdict for each (name, version, licence-expression, source) row: (row, verdict, reason)."""
    out = []
    for name, version, expr, source in rows:
        v, why = verdict(expr, own=name in own_names)
        out.append(((name, version, expr, source), v, why))
    return out


def notices(crate_rows, own_rows, other_rows, std_rows):
    def table(rows):
        lines = ["| Name | Version | Licence | Source |", "| --- | --- | --- | --- |"]
        for n, v, l, s in rows:
            lines.append(f"| {n} | {v} | {l} | {s} |")
        return lines

    lines = [
        "# Third-party notices",
        "",
        "Every dependency the firmware image contains, with its licence, and the other third-party material of the project. "
        "Generated by `tools/release/licences.py`; do not edit.",
        "The project's own crates are GPL-3.0-or-later (`LICENSE`). Where a crate offers a choice (`OR`), any allowed side is taken.",
        "",
        "## Rust crates",
        "",
        *table(crate_rows),
        "",
        "## The project's own crates",
        "",
        *table(own_rows),
        "",
        "## ESP-IDF and its components",
        "",
        "ESP-IDF's prebuilt Wi-Fi and PHY libraries are binary-only; Espressif provides them under the licence of ESP-IDF "
        "(Apache-2.0).",
        "",
        *table(other_rows),
        "",
        "## Rust standard library",
        "",
        *table(std_rows),
        "",
    ]
    for heading, intro, rows in OTHER_NOTICES:
        lines += [f"## {heading}", ""]
        if intro:
            lines += [intro, ""]
        lines += [
            "| What | Author | Licence | Source |",
            "| --- | --- | --- | --- |",
            *[f"| {w} | {a} | {l} | {s} |" for w, a, l, s in rows],
            "",
        ]
    return "\n".join(lines)


def other_notice_problems(sections=None):
    """A row of the hand-written notice tables that names a licence this file does not know."""
    problems = []
    for heading, _intro, rows in OTHER_NOTICES if sections is None else sections:
        for what, _author, licence, _source in rows:
            if licence not in NOTICE_LICENCES:
                problems.append(
                    f"{heading}: {what[:40]!r}: licence {licence!r} is not a known notice licence"
                )
    return problems


def run(meta, lock_text, idf_dir, root_name=ROOT_PACKAGE):
    """(notices text or None, problems, counts per licence expression)."""
    pkgs = closure(meta, root_name)
    own = [p for p in pkgs if p.get("source") is None]
    third = [p for p in pkgs if p.get("source") is not None]
    rows = {
        "crate": [
            (p["name"], p["version"], p.get("license"), source_url(p)) for p in third
        ],
        "own": [
            (p["name"], p["version"], p.get("license"), "this repository") for p in own
        ],
    }
    comp_rows, problems = component_rows(lock_text)
    idf, idf_problems = idf_rows(lock_text, idf_dir)
    problems += idf_problems
    problems += other_notice_problems()
    std = [
        (
            n,
            "the toolchain's",
            expr,
            "rust-src of the toolchain that builds the firmware",
        )
        for n, expr in RUST_STD
    ]
    counts = {}
    shown = {"crate": [], "own": [], "other": [], "std": []}
    groups = [
        ("crate", rows["crate"]),
        ("own", rows["own"]),
        ("other", comp_rows + idf),
        ("std", std),
    ]
    own_names = {r[0] for r in rows["own"]}
    for key, group in groups:
        for (n, v, expr, s), ok, why in evaluate(
            group, own_names if key == "own" else ()
        ):
            label = expr or "(none)"
            counts[label] = counts.get(label, 0) + 1
            if ok != "ok":
                problems.append(f"{n} {v}: {ok}: {why}")
            shown[key].append((n, v, label, s))
    text = (
        notices(shown["crate"], shown["own"], shown["other"], shown["std"])
        if not problems
        else None
    )
    return text, problems, counts


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument(
        "--out", help="write the notices file here (only when every licence passes)"
    )
    ap.add_argument(
        "--root", default=ROOT_PACKAGE, help="the package whose closure is checked"
    )
    ap.add_argument(
        "--metadata",
        help="read `cargo metadata` JSON from this file instead of running cargo",
    )
    ap.add_argument(
        "--lock",
        help="the ESP-IDF component lock file (default: components_esp32s3.lock)",
    )
    ap.add_argument(
        "--idf-dir",
        help="folder holding the ESP-IDF checkouts (default: .embuild/espressif/esp-idf)",
    )
    args = ap.parse_args(argv)
    here = os.path.dirname(os.path.abspath(__file__))
    repo = os.path.dirname(os.path.dirname(here))
    lock_path = args.lock or os.path.join(repo, "components_esp32s3.lock")
    idf_dir = args.idf_dir or os.path.join(repo, ".embuild", "espressif", "esp-idf")
    lock_text = read_text(lock_path)
    if lock_text is None:
        print(f"licences: cannot read {lock_path}", file=sys.stderr)
        return 2
    if args.metadata:
        with open(args.metadata, encoding="utf-8") as f:
            meta = json.load(f)
    else:
        meta = cargo_metadata(repo)
    text, problems, counts = run(meta, lock_text, idf_dir, args.root)
    for expr, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
        print(f"{n:4d}  {expr}")
    print(f"{sum(counts.values()):4d}  entries in all")
    for p in problems:
        print(f"licences: {p}", file=sys.stderr)
    if problems:
        return 1
    if args.out:
        os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text)
        print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
