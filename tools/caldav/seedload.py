#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Writes Radicale's file storage from the seed: `seedload.py SEED_DIR COLLECTIONS_DIR`.

Each `seed/<name>.ics` becomes the collection `nota/<name>` (user `nota`), one `<uid>.ics` item per UID with the file's
VTIMEZONE and header copied into it; components with the same UID (a series and its exceptions) stay in one item.
Standard library only; the target is wiped first, so it must be `config.local/collections`.
"""
import json
import re
import shutil
import sys
from pathlib import Path

USER = "nota"
KINDS = {"calendar": ("VEVENT", "Seed calendar"), "tasks": ("VTODO", "Seed tasks")}


def split_blocks(lines):
    """The header lines, the VTIMEZONE blocks and the other components of one VCALENDAR (no folded lines in a seed)."""
    header, zones, comps = [], [], []
    block = None
    for line in lines:
        if block is not None:
            block.append(line)
            if line == "END:" + block[0][6:]:
                (zones if block[0] == "BEGIN:VTIMEZONE" else comps).append(block)
                block = None
        elif line.startswith("BEGIN:V") and line != "BEGIN:VCALENDAR":
            block = [line]
        elif line not in ("BEGIN:VCALENDAR", "END:VCALENDAR"):
            header.append(line)
    return header, zones, comps


def items_of(path):
    header, zones, comps = split_blocks(path.read_text().splitlines())
    by_uid = {}
    for comp in comps:
        uid = next(line[4:] for line in comp if line.startswith("UID:"))
        by_uid.setdefault(uid, []).append(comp)
    for uid, group in by_uid.items():
        lines = ["BEGIN:VCALENDAR", *header, *sum(zones, []), *sum(group, []), "END:VCALENDAR"]
        yield re.sub(r"[^A-Za-z0-9._-]", "_", uid) + ".ics", "\r\n".join(lines) + "\r\n"


def main(seed, target):
    seed, target = Path(seed), Path(target)
    if target.name != "collections" or target.parent.name != "config.local":
        sys.exit(f"refusing to wipe {target}: not a config.local/collections folder")
    shutil.rmtree(target, ignore_errors=True)
    for ics in sorted(seed.glob("*.ics")):
        component, title = KINDS[ics.stem]
        folder = target / "collection-root" / USER / ics.stem
        folder.mkdir(parents=True)
        props = {"tag": "VCALENDAR", "C:supported-calendar-component-set": component, "D:displayname": title}
        (folder / ".Radicale.props").write_text(json.dumps(props))
        count = 0
        for name, text in items_of(ics):
            (folder / name).write_text(text, newline="")
            count += 1
        print(f"seeded {USER}/{ics.stem}: {count} items")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
