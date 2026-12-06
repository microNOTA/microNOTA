#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""One-off: turn the stored answers of schema version 2 into version 3.

Schema 3 adds `day_part` and `weekend` to reminders, tasks and events, `all`, `day_part` and
`weekend` to changes, and turns the follow-up's and the answer round's `match` into the list `matches`.
The conversion adds each new key with its "nothing said" value (null, false) and wraps the old match
(`null` -> `[]`, `n` -> `[n]`), so a converted answer says what the recorded one said and no more. Nothing is
sent anywhere; no credits are spent. The echoed request schema in a recorded envelope is left as recorded.

    python3 tools/evalset/convert_schema3.py tools/evalset/answers/gpt-6-luna-none

A file that already is schema 3 is left alone, so a second run changes nothing.
"""

import json
import sys
from pathlib import Path


def after(obj, key, new):
    """`obj` with the `new` (key, value) pairs inserted right after `key`; the order is the schema's."""
    out = {}
    for k, v in obj.items():
        out[k] = v
        if k == key:
            for nk, nv in new:
                out.setdefault(nk, nv)
    return out


PART = [("day_part", None), ("weekend", False)]


def reminder(r):
    return after(r, "at_time", PART)


def round1(a):
    for task in a["tasks"]:
        task["reminders"] = [reminder(r) for r in task["reminders"]]
    for event in a["events"]:
        event["reminders"] = [reminder(r) for r in event["reminders"]]
    a["tasks"] = [after(t, "due_time", PART) for t in a["tasks"]]
    a["events"] = [after(e, "start_time", PART) for e in a["events"]]
    a["changes"] = [
        after(after(c, "phrase", [("all", False)]), "new_time", PART)
        for c in a["changes"]
    ]
    return a


def matches(m):
    if "matches" in m:
        return m
    out = {}
    for k, v in m.items():
        if k == "match":
            out["matches"] = [] if v is None else [v]
        else:
            out[k] = v
    return out


def inner(a):
    if "tasks" in a:
        return round1(a)
    if "changes" in a:
        a["changes"] = [matches(c) for c in a["changes"]]
        return a
    return matches(a)


def convert(path):
    envelope = json.loads(path.read_text())
    for item in envelope.get("output", []):
        for part in item.get("content", []):
            if part.get("type") == "output_text":
                part["text"] = json.dumps(
                    inner(json.loads(part["text"])),
                    separators=(",", ":"),
                    ensure_ascii=False,
                )
    text = json.dumps(envelope, indent=2, ensure_ascii=False) + "\n"
    if text != path.read_text():
        path.write_text(text)
        return True
    return False


def main():
    changed = 0
    for directory in sys.argv[1:]:
        for path in sorted(Path(directory).glob("*.json")):
            changed += convert(path)
    print(f"converted {changed} files")


if __name__ == "__main__":
    main()
