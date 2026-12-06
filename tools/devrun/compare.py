# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""`devrun compare A B`: the before/after table of two runs of the same run file.

A and B are run folders (or their `values.json`); A is the "before", B the "after". One row per value, before, after, the
tolerance from its kind and a verdict. The edge of a tolerance passes. A value on one side only is a
FAIL, and so is a value whose kind or unit differs between the runs. The table goes to `before-after.md` in B's folder (or
`-o`); exit 0 when every row is within its tolerance, 1 when not, 2 when a file cannot be read. Standard library only.

Tolerances: time `+10 %` or `+50 ms`, the larger; heap `-2 KiB` and stack `-256 B` (the after value may be that much lower); heapuse (a heap a thing takes, the TLS client's) `+2 KiB` (the same 2 KiB, the other way); size `+64 KiB`; awake `+5 %`; none = equal.
"""

import json
import os
import tomllib
from fractions import Fraction

VALUES = "values.json"
OUT_NAME = "before-after.md"
MS_PER_UNIT = {"ms": Fraction(1), "s": Fraction(1000), "us": Fraction(1, 1000)}
P_TOL_TIME_FRAC, P_TOL_TIME_MS = Fraction(1, 10), Fraction(50)
P_TOL_HEAP_B, P_TOL_STACK_B, P_TOL_SIZE_B = 2048, 256, 65536
P_TOL_AWAKE_FRAC = Fraction(5, 100)
EXIT_PASS, EXIT_FAIL, EXIT_REFUSED = 0, 1, 2


class CompareError(Exception):
    """A file cannot be read or is no `values.json`: exit 2."""


def exact(x):
    """A number as an exact fraction of its decimal text, so an edge like 10 % of 1000 is not decided by binary rounding."""
    return Fraction(repr(x)) if isinstance(x, float) else Fraction(x)


def num(x):
    f = float(x)
    return str(int(f)) if f == int(f) else f"{f:.3f}".rstrip("0").rstrip(".")


def judge(kind, unit, before, after):
    """(tolerance text, within?) for one value; the edge is within."""
    b, a = exact(before), exact(after)
    if kind == "none":
        return "equal", a == b
    if kind == "time":
        if unit not in MS_PER_UNIT:
            return f"time in unit {unit!r}: not comparable", False
        allowed = max(abs(b) * P_TOL_TIME_FRAC, P_TOL_TIME_MS / MS_PER_UNIT[unit])
        return f"+10 % or +50 ms, the larger (+{num(allowed)} {unit})", a - b <= allowed
    if kind == "awake":
        return "+5 %", a <= b * (1 + P_TOL_AWAKE_FRAC)
    if unit != "B":
        return f"{kind} in unit {unit!r}: not bytes", False
    if kind == "heap":
        return "-2 KiB", a >= b - P_TOL_HEAP_B
    if kind == "heapuse":
        return "+2 KiB", a <= b + P_TOL_HEAP_B
    if kind == "stack":
        return "-256 B", a >= b - P_TOL_STACK_B
    if kind == "size":
        return "+64 KiB", a <= b + P_TOL_SIZE_B
    return f"unknown kind {kind!r}", False


def read_values(path):
    """({name: record}, the values.json path) of a run folder or a values.json file."""
    full = os.path.join(path, VALUES) if os.path.isdir(path) else path
    try:
        with open(full, encoding="utf-8") as fh:
            doc = json.load(fh)
        values = doc["values"]
        if not isinstance(values, dict):
            raise TypeError
        return values, full
    except OSError as exc:
        raise CompareError(f"{full}: {exc.strerror or exc}") from exc
    except (ValueError, KeyError, TypeError) as exc:
        raise CompareError(f"{full}: not a values.json of the analyser") from exc


def where(rec):
    if rec.get("file") is None:
        return "-"
    return rec["file"] if rec.get("line") is None else f"{rec['file']}:{rec['line']}"


def row(name, a, b):
    """[name, unit, before, after, delta, tolerance, after at, verdict]."""
    if a is None or b is None:
        rec = b if a is None else a
        side = "after only" if a is None else "before only"
        return [
            name,
            rec.get("unit", ""),
            "-" if a is None else num(a["value"]),
            "-" if b is None else num(b["value"]),
            "-",
            f"a value on one side only ({side})",
            where(b) if b else "-",
            "**FAIL**",
        ]
    if (a.get("kind"), a.get("unit")) != (b.get("kind"), b.get("unit")):
        text = f"kind or unit differs ({a.get('kind')}/{a.get('unit')} against {b.get('kind')}/{b.get('unit')})"
        return [
            name,
            a.get("unit", ""),
            num(a["value"]),
            num(b["value"]),
            "-",
            text,
            where(b),
            "**FAIL**",
        ]
    tol, ok = judge(a["kind"], a["unit"], a["value"], b["value"])
    delta = exact(b["value"]) - exact(a["value"])
    sign = "+" if delta > 0 else ""
    return [
        name,
        a["unit"],
        num(a["value"]),
        num(b["value"]),
        sign + num(delta),
        tol,
        where(b),
        "PASS" if ok else "**FAIL**",
    ]


def compare(before, after):
    """The rows over the union of the names: the before's order first, then those only the after has."""
    names = list(before) + [n for n in after if n not in before]
    return [row(n, before.get(n), after.get(n)) for n in names]


def render(rows, path_a, path_b):
    head = [
        "value",
        "unit",
        "before",
        "after",
        "delta",
        "tolerance",
        "after at",
        "verdict",
    ]
    out = [
        "# Before / after",
        "",
        f"Before: `{path_a}`. After: `{path_b}`. Tolerances are per kind; the edge passes; "
        "a value on one side only, or a changed kind or unit, is a FAIL.",
        "",
        "| " + " | ".join(head) + " |",
        "|" + "|".join("---" for _ in head) + "|",
    ]
    out += ["| " + " | ".join(str(c) for c in r) + " |" for r in rows]
    bad = [r[0] for r in rows if r[-1] != "PASS"]
    verdict = "PASS" if rows and not bad else "FAIL"
    out += [
        "",
        f"Verdict: **{verdict}** ({len(rows) - len(bad)} of {len(rows)} values within their tolerance)",
    ]
    if bad:
        out += [
            "",
            "Outside the tolerance (for the user to judge): "
            + ", ".join(f"`{n}`" for n in bad),
        ]
    if not rows:
        out += ["", "Neither run has a value: nothing to compare."]
    return "\n".join(out) + "\n", verdict


def run_name(path):
    """The `[run] name` of a run folder's `runfile.toml` copy; None for a values.json path or an unreadable copy."""
    try:
        with open(os.path.join(path, "runfile.toml"), "rb") as fh:
            return tomllib.load(fh).get("run", {}).get("name")
    except (OSError, tomllib.TOMLDecodeError):
        return None


def cmd_compare(args, env):
    try:
        before, path_a = read_values(args.before)
        after, path_b = read_values(args.after)
        names = (run_name(args.before), run_name(args.after))
        if None not in names and names[0] != names[1]:
            raise CompareError(
                f"the runs are of different run files ({names[0]} and {names[1]})"
            )
    except CompareError as exc:
        env.out(f"devrun: compare refused: {exc}")
        return EXIT_REFUSED
    text, verdict = render(compare(before, after), path_a, path_b)
    out_path = args.output or os.path.join(os.path.dirname(path_b), OUT_NAME)
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write(text)
    env.out(f"devrun: compare {verdict}  ({out_path})")
    return EXIT_PASS if verdict == "PASS" else EXIT_FAIL


def register(subparsers):
    p = subparsers.add_parser(
        "compare", help="before/after table of two runs of the same run file"
    )
    p.add_argument("before", help="the earlier run's folder (or its values.json)")
    p.add_argument("after", help="the later run's folder (or its values.json)")
    p.add_argument(
        "-o", "--output", help=f"table path (default {OUT_NAME} in the after folder)"
    )
    p.set_defaults(func=cmd_compare)
