#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Field log analyser.

    python3 -I tools/fieldlog/analyse.py TELEM.TXT [FLD_0001.LOG ...] [-o REPORT.md] [--timer-wake-s N]
        [--values] [--assert RUNFILE.toml] [--extra NAME=VALUE[@SOURCE]]

Reads the files a `fieldlog` firmware build writes to the SD card (format: tools/fieldlog/README.md) and writes a
markdown report: one section per topic, then a ranked list of findings that quote the raw lines proving them.
Standard library only; one self-contained file (it runs with `python3 -I`).

`fl=4` adds one report section, only when a file holds a v4 line: the timeline per session, the
reminders' table, the fallback reasons, the heap over time, the markers, the stack lows and the PM line. `fl=2` and `fl=3`
files give the report they always gave.

`fl=5` adds one more section, when a file holds a v5 line: the attempts per memo, the queue's history, the
alarms (planned, fired, missed), why a trigger stayed offline, the date resolutions, the polls, the battery over the day and the
night, the clock's drift at the timer wakes and the log's own room (flushed blocks, dropped lines). Lines a session flushed to the
card before its end come back to their session (`merge_flushed`).

`--values` and `--assert` also write `values.json` (every value of REGISTRY the logs give, each
with its file and line) and, for `--assert`, `checks.md` (the run file's `[[check]]` tables against those values) beside
the report. Exit status: 0 = written (and every check PASS), 1 = a check FAIL, 2 = refused or unreadable.

A run log (`<TAG>_nnnn.LOG` but `FLD_`) among the files gives the values `run.<key>`
from its `RESULT key=value` lines (a number; `true`/`false` count as 1/0), so a run file can check them: the last such
log by name, and with `--build-id` only one whose `# build=` header names that build. Its other lines are not read.

Conventions
- Percentiles are nearest-rank on the raw values: sort ascending, take element ceil(p/100 * n) (1-based).
  No interpolation, so every printed percentile is a value that occurs in the log.
- A session's `utc` is its END; its start is `utc - awake_ms/1000`. An event's time is start + up/1000.
- Unparseable lines are skipped, counted and the first few listed; they never abort the run.
- A quoted line is the raw line; a raw line longer than 300 characters is quoted as exact fragments of it
  (the first four fields and the fields that prove the point) joined with `[...]`.
"""

import argparse
import fnmatch
import json
import math
import operator
import os
import re
import sys
import tomllib
from collections import Counter, defaultdict
from datetime import datetime, timezone

P_RENDER_US = 20_000
P_RENDER_FIRST_US = 65_000
P_LIST_TIME_MS = 2000
HEAP_LIMIT_B = 40_960
HEAP_BAND_B = 1024
HEAP_DECLINE_MIN_S = 300
STACK_LIMIT_B = 512
STACK_WARN_B = 1024
CHARGE_RISE_MV = 30
NIGHT_HOURS = (22, 6)  # UTC: the log has no time zone, so a stretch whose middle falls in these hours is called night
LONG_AWAKE_S = 15 * 60
POOL_SIZE = 5
POOL_LOW_MIN = 3
TIMER_WAKE_S = 1800
TIMER_OFF_FRAC = 0.05
RESOLUTION_MV = 1
BAT_CAPACITY_MAH = 500
# The battery curve in mV and percent.
BAT_CURVE = [
    (3450, 0),
    (3545, 5),
    (3625, 10),
    (3685, 20),
    (3715, 30),
    (3735, 40),
    (3765, 50),
    (3815, 60),
    (3885, 70),
    (3945, 80),
    (4045, 90),
    (4090, 95),
    (4200, 100),
]
QUOTE_MAX = 300
MAX_EVIDENCE = 6
BAD_RST = {"panic", "int_wdt", "task_wdt", "wdt", "brownout"}
OK_RST = {"deep_sleep", "power_on", "sw"}
DEFAULT_OUT = "/tmp/opencode/fieldlog-report.md"

KEY_RE = re.compile(r"^[A-Za-z0-9_/.\-]+$")
INT_RE = re.compile(r"^-?\d+$")
FLOAT_RE = re.compile(r"^-?\d+\.\d+$")
REQUIRED = {
    "T": ("boot", "wake", "utc", "awake_ms", "vbat_start", "vbat_end"),
    "S": ("boot", "utc", "wake", "awake_ms"),
    "E": ("boot", "up", "k"),
    "CRASH": ("boot", "rst"),
}
MUST_BE_INT = {
    "T": ("boot", "awake_ms"),
    "S": ("boot", "awake_ms"),
    "E": ("boot", "up"),
    "CRASH": ("boot",),
}
NO_HEADER = "(no S header)"  # the raw text of the header of a group of events that has no `S,` line
PREFIX = {"T": "T,", "S": "S,", "E": "E,", "CRASH": "CRASH|"}
THREADS = "main ui app store input audio stream net tx org web dns".split()
STAGES = "main gate nvs bootrun card list agenda ui prepared scene handed done".split()
FIRST_FRAME = ("render_us", "present_ms", "wave_ms")
DROPS_SHOWN = 5
SPARK = "_.,-~=+*#"


# ---------------------------------------------------------------- small helpers


def num(v):
    """`na`, empty, `none` and anything that is not a plain decimal number -> None."""
    if v is None:
        return None
    v = v.strip()
    if INT_RE.match(v):
        return int(v)
    if FLOAT_RE.match(v):
        return float(v)
    return None


def slash(v, n):
    """`a/b/c` -> list of n numbers (None for `na`), or None when the shape is wrong."""
    if v is None:
        return None
    parts = v.split("/")
    if len(parts) != n:
        return None
    return [num(p) for p in parts]


def percentile(values, p):
    """Nearest-rank percentile (integer p): element ceil(p*n/100) of the sorted values; None when empty."""
    vals = sorted(v for v in values if v is not None)
    if not vals:
        return None
    rank = max(1, -((-p * len(vals)) // 100))
    return vals[rank - 1]


def stats(values):
    vals = [v for v in values if v is not None]
    if not vals:
        return None
    return {
        "n": len(vals),
        "min": min(vals),
        "p50": percentile(vals, 50),
        "p90": percentile(vals, 90),
        "max": max(vals),
        "sum": sum(vals),
    }


def fn(x, nd=1):
    if x is None:
        return "na"
    if isinstance(x, float):
        s = f"{x:.{nd}f}"
        return s.rstrip("0").rstrip(".") if "." in s else s
    return str(x)


def fmt_utc(ts):
    if ts is None:
        return "na"
    try:
        return datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%d %H:%M:%SZ")
    except (OverflowError, OSError, ValueError):
        return str(ts)


def md_table(headers, rows):
    def cell(c):
        return str(c).replace("|", "\\|").replace("\n", " ")

    out = [
        "| " + " | ".join(headers) + " |",
        "|" + "|".join("---" for _ in headers) + "|",
    ]
    out += ["| " + " | ".join(cell(c) for c in r) + " |" for r in rows]
    return out + [""]


def thin(rows, limit):
    """At most `limit` rows, evenly spread, always keeping the first and the last."""
    if len(rows) <= limit:
        return rows, 0
    step = (len(rows) - 1) / (limit - 1)
    keep = sorted({round(i * step) for i in range(limit)})
    return [rows[i] for i in keep], len(rows) - len(keep)


def sparkline(values, width=72):
    vals = [v for v in values if v is not None]
    if not vals:
        return ""
    vals, _ = thin(vals, width)
    lo, hi = min(vals), max(vals)
    if hi == lo:
        return SPARK[len(SPARK) // 2] * len(vals)
    return "".join(SPARK[round((v - lo) / (hi - lo) * (len(SPARK) - 1))] for v in vals)


# ---------------------------------------------------------------- parsing


class Rec:
    """One parsed line: kind T/S/E/CRASH/CRUMBS, tokens as written, fields as strings, where it came from."""

    def __init__(self, kind, tokens, raw, src, lineno):
        self.kind, self.tokens, self.raw, self.src, self.lineno = (
            kind,
            tokens,
            raw,
            src,
            lineno,
        )
        self.fields = {}
        for tok in tokens:
            k, _, v = tok.partition("=")
            self.fields[k] = v

    def n(self, key):
        return num(self.fields.get(key))

    def where(self):
        return f"{self.src}:{self.lineno}"


class Block:
    """One `S,` header with the events after it (or a header-less group of events)."""

    def __init__(self, rec):
        self.rec, self.events, self.crashes = rec, [], []


class Crash:
    def __init__(self, rec, crumbs=None):
        self.rec, self.crumbs, self.block = rec, crumbs, None


class Data:
    def __init__(self):
        self.files, self.trecs, self.blocks, self.crashes = [], [], [], []
        self.lines = self.blank = 0
        self.bad = []  # (where, reason, text)
        self.missing = []
        self.dropped = None  # (T lines, blocks) left out by drop_before_power_on, None when not asked
        self.runlogs = []  # RunLog of every spike run log, in the order read


def parse_line(line, src, lineno):
    """Returns ('blank', None), ('bad', reason) or ('ok', Rec). Never raises."""
    stripped = line.strip("\x00 \t\r\n")
    if not stripped:
        return "blank", None
    if "\x00" in stripped:
        return "bad", "NUL bytes inside the line"
    if stripped.startswith("CRUMBS|"):
        return "ok", Rec("CRUMBS", [], stripped, src, lineno)
    kind = next((k for k, p in PREFIX.items() if stripped.startswith(p)), None)
    if kind is None:
        return "bad", "unknown line type"
    tokens = stripped[len(PREFIX[kind]) :].split(",")
    for tok in tokens:
        key, eq, _ = tok.partition("=")
        if not eq or not KEY_RE.match(key):
            return "bad", f"field without key=value: {tok[:30]!r}"
    rec = Rec(kind, tokens, stripped, src, lineno)
    miss = [k for k in REQUIRED[kind] if k not in rec.fields]
    if miss:
        return "bad", "missing " + ",".join(miss)
    if any(rec.n(k) is None for k in MUST_BE_INT[kind]):
        return "bad", "boot/awake_ms/up is not a number"
    if kind == "T":
        if rec.fields["utc"] != "na" and rec.n("utc") is None:
            return "bad", "utc is not a number"
        if "rst" in rec.fields and "fl" not in rec.fields:
            return "bad", "torn: rst present but the closing fl= is missing"
    return "ok", rec


def load_files(paths):
    """Reads every file in the given order; a file may hold any line type, so the file role does not matter."""
    data = Data()
    for path in paths:
        try:
            with open(path, "rb") as fh:
                text = fh.read().decode("utf-8", errors="replace")
        except OSError as exc:
            data.missing.append(f"{path}: {exc.strerror or exc}")
            continue
        src = os.path.basename(path)
        data.files.append(src)
        if RUNLOG_NAME_RE.match(src):
            data.runlogs.append(read_runlog(text, src))
        else:
            read_text(data, text, src)
    merge_flushed(data)
    return data


def merge_flushed(data):
    """A block of lines the device handed to the card while the session was still awake (`fl=5`: `flush=`) is
    `E,` lines only, in the newest file and **before** the session's `S,` block, so the reader made a header-less block of
    them. Gives them back to the block that follows with the same `boot=` (events first: they are the older ones), in this
    file or the next; a flushed block whose session never wrote its `S,` block (a crash, a card taken out) stays a block of its own."""
    kept = []
    for i, b in enumerate(data.blocks):
        nxt = data.blocks[i + 1] if i + 1 < len(data.blocks) else None
        if (
            b.rec.raw == NO_HEADER
            and nxt is not None
            and nxt.rec.raw != NO_HEADER
            and nxt.rec.fields["boot"] == b.rec.fields["boot"]
        ):
            nxt.events[:0] = b.events
        else:
            kept.append(b)
    data.blocks = kept


def read_text(data, text, src):
    cur = None
    pending = []
    for lineno, line in enumerate(text.split("\n"), 1):
        kind, rec = parse_line(line, src, lineno)
        if kind == "blank":
            data.blank += 1
            continue
        data.lines += 1
        if kind == "bad":
            data.bad.append((f"{src}:{lineno}", rec, line.strip()[:120]))
            continue
        if rec.kind == "T":
            data.trecs.append(rec)
        elif rec.kind == "CRASH":
            pending.append(Crash(rec))
            data.crashes.append(pending[-1])
        elif rec.kind == "CRUMBS":
            if pending and pending[-1].crumbs is None:
                pending[-1].crumbs = rec
            else:
                pending.append(Crash(None, rec))
                data.crashes.append(pending[-1])
        elif rec.kind == "S":
            cur = Block(rec)
            data.blocks.append(cur)
            for c in pending:
                c.block = cur
            cur.crashes, pending = pending, []
        else:
            if cur is None or cur.rec.fields["boot"] != rec.fields["boot"]:
                head = Rec(
                    "S",
                    ["boot=" + rec.fields["boot"], "utc=na", "wake=na", "awake_ms=na"],
                    NO_HEADER,
                    src,
                    lineno,
                )
                cur = Block(head)
                data.blocks.append(cur)
            cur.events.append(rec)


def last_power_on(recs):
    """Index of the last record of a session that began at `boot=1` after a `wake=power_on` (the first start of an image
    just flashed: the RTC counters begin again), or None."""
    at = None
    for i, r in enumerate(recs):
        if r.fields.get("wake") == "power_on" and r.n("boot") == 1:
            at = i
    return at


def drop_before_power_on(data):
    """Leaves out what an earlier image wrote before the run's last power-on start (the user wakes the board
    to flash it and that session lands in TELEM.TXT): the `T,` lines and the FLD blocks (with their crash records) before it, in
    file order. Returns (T lines dropped, blocks dropped); nothing is dropped without a power-on session."""
    t_at, b_at = last_power_on(data.trecs), last_power_on([b.rec for b in data.blocks])
    dropped_t = data.trecs[:t_at] if t_at else []
    dropped_b = data.blocks[:b_at] if b_at else []
    data.trecs = data.trecs[len(dropped_t) :]
    data.blocks = data.blocks[len(dropped_b) :]
    gone = {id(c) for b in dropped_b for c in b.crashes}
    data.crashes = [c for c in data.crashes if id(c) not in gone]
    return len(dropped_t), len(dropped_b)


class Session:
    """A session: its `T,` line and/or its FLD block (either may be missing)."""

    def __init__(self, t=None, block=None):
        self.t, self.block, self.idx = t, block, 0
        self.head = t or block.rec
        self.events = block.events if block else []
        self.crashes = block.crashes if block else []

    @property
    def f(self):
        return self.t.fields if self.t else {}

    def n(self, key):
        return num(self.f.get(key))

    def s(self, key):
        return self.f.get(key)

    @property
    def boot(self):
        return self.head.n("boot")

    @property
    def utc(self):
        return self.head.n("utc")

    @property
    def wake(self):
        return self.head.fields.get("wake", "na")

    @property
    def awake_ms(self):
        return self.head.n("awake_ms")

    @property
    def start(self):
        if self.utc is None or self.awake_ms is None:
            return None
        return self.utc - self.awake_ms / 1000

    def kind(self, k):
        return [e for e in self.events if e.fields.get("k") == k]

    def ev_utc(self, ev):
        up = ev.n("up")
        return None if self.start is None or up is None else self.start + up / 1000

    def when(self, ev):
        u = self.ev_utc(ev)
        return (
            fmt_utc(u)
            if u is not None
            else f"boot {self.boot} up {fn((ev.n('up') or 0) / 1000)} s"
        )

    def label(self):
        return f"boot {fn(self.boot)} {self.wake} {fmt_utc(self.start)}"


def build_sessions(data):
    """Pairs each `T,` line with the FLD block of the same (boot, utc); with utc=na that is file order per boot."""
    by_key = defaultdict(list)
    for b in data.blocks:
        by_key[(b.rec.n("boot"), b.rec.n("utc"))].append(b)
    used, sessions = set(), []
    for t in data.trecs:
        block = next(
            (b for b in by_key.get((t.n("boot"), t.n("utc")), []) if id(b) not in used),
            None,
        )
        if block is not None:
            used.add(id(block))
        sessions.append(Session(t, block))
    sessions += [Session(None, b) for b in data.blocks if id(b) not in used]
    if all(s.utc is not None for s in sessions):
        sessions.sort(key=lambda s: s.utc)
    for i, s in enumerate(sessions):
        s.idx = i
    return sessions


# ---------------------------------------------------------------- quoting and findings


def quote(rec, keys=()):
    """`file:line: raw` for a rec; a long line keeps its first four fields and the fields matching `keys`."""
    raw = rec.raw
    if len(raw) > QUOTE_MAX and keys and rec.tokens:
        pre = PREFIX.get(rec.kind, "")
        runs, last = [], None
        for i, tok in enumerate(rec.tokens):
            if i < 4 or any(
                fnmatch.fnmatchcase(tok.partition("=")[0], k) for k in keys
            ):
                if last is not None and i == last + 1:
                    runs[-1].append(tok)
                else:
                    runs.append([tok])
                last = i
        raw = pre + ",[...],".join(",".join(r) for r in runs)
        if last is not None and last < len(rec.tokens) - 1:
            raw += ",[...]"
    if len(raw) > QUOTE_MAX:
        raw = raw[: QUOTE_MAX - 3] + "..."
    return f"{rec.where()}: {raw}"


class Finding:
    def __init__(self, rank, category, text, evidence):
        self.rank, self.category, self.text, self.evidence = (
            rank,
            category,
            text,
            evidence,
        )


RANKS = [
    "crash",
    "unexpected-wake",
    "heap",
    "thr",
    "refused-sleep",
    "failed-request",
    "slow-screen",
    "low-margin",
    "long-awake",
    "warning",
    "card",
    "other",
]


class Findings:
    def __init__(self):
        self.items = []

    def add(self, category, text, evidence):
        """A finding without a quoted line is dropped on purpose."""
        evidence = [e for e in evidence if e]
        if not evidence:
            return
        shown = evidence[:MAX_EVIDENCE]
        if len(evidence) > len(shown):
            text += f" (showing {len(shown)} of {len(evidence)} lines)"
        self.items.append(Finding(RANKS.index(category) + 1, category, text, shown))

    def ranked(self):
        return sorted(self.items, key=lambda f: f.rank)


# ---------------------------------------------------------------- sections (each returns markdown lines)


def sec_summary(data, sessions):
    ts = [s for s in sessions if s.start is not None]
    first = min((s.start for s in ts), default=None)
    last = max((s.utc for s in ts), default=None)
    span_h = (last - first) / 3600 if ts else None
    awake_h = sum(s.awake_ms for s in sessions if s.awake_ms is not None) / 3_600_000
    old = sum(1 for s in sessions if s.t and "fl" not in s.t.fields)
    fl2 = sum(1 for s in sessions if s.t and s.t.fields.get("fl") == "2")
    both = sum(1 for s in sessions if s.t and s.block)
    out = [f"- Files read: {', '.join(data.files) or 'none'}"]
    out += [f"- Not readable: {m}" for m in data.missing]
    out += [
        f"- Lines: {data.lines} read, {data.blank} blank, {len(data.bad)} unreadable (skipped)",
        f"- Sessions: {len(sessions)} ({sum(1 for s in sessions if s.t)} `T,` lines, "
        f"{sum(1 for s in sessions if s.block)} FLD blocks, {both} paired by (boot, utc)); "
        f"`T,` format: {fl2} with fl=2, {old} old (no fl)",
        f"- First session start (UTC): {fmt_utc(first)}; last session end (UTC): {fmt_utc(last)}",
        f"- Period: {fn(span_h, 2)} h, of which awake {fn(awake_h, 3)} h",
        f"- Sessions without a known clock (utc=na): {sum(1 for s in sessions if s.utc is None)}",
        "- Activity (sums of the `T,` counters): "
        + ", ".join(
            f"{label} {sum(s.n(k) or 0 for s in sessions)}"
            for k, label in (
                ("rec_n", "recordings"),
                ("play_n", "playbacks"),
                ("del_n", "deletes"),
                ("web_n", "web-mode starts"),
                ("tx_n", "transcription requests"),
                ("org_n", "organising rounds"),
            )
        ),
        "",
    ]
    if data.bad:
        out.append("Unreadable lines (first 5):")
        out += [f"- `{w}` ({why}): `{text}`" for w, why, text in data.bad[:5]]
        out.append("")
    return out


# ---------------------------------------------------------------- wake stages, first frames, heap steps


def wake_events(sessions):
    """(session, {stage: ms on the log clock}, {render_us / present_ms / wave_ms}) for every session with a `k=wake`
    event (a build that writes them)."""
    out = []
    for s in sessions:
        for e in s.kind("wake"):
            stages = {k: e.n(k) for k in STAGES if e.n(k) is not None}
            first = {k: e.n(k) for k in FIRST_FRAME if e.n(k) is not None}
            out.append((s, stages, first))
            break
    return out


def stage_steps(stages):
    """[(stage, at, step)] in time order; `step` is the time since the stage before it, the first since the reset."""
    ordered = sorted(stages.items(), key=lambda kv: (kv[1], STAGES.index(kv[0])))
    prev, out = 0, []
    for name, at in ordered:
        out.append((name, at, at - prev))
        prev = at
    return out


def wake_stage_rows(group):
    """Rows (stage, sessions, at p50, at min..max, step p50, step max, share of the first picture) for sessions of one
    kind of wake, in the order of the median time."""
    at, step = defaultdict(list), defaultdict(list)
    for _, stages, _ in group:
        for name, t, d in stage_steps(stages):
            at[name].append(t)
            step[name].append(d)
    done = percentile(at.get("done", []), 50)
    rows = []
    for name in sorted(at, key=lambda n: (percentile(at[n], 50), STAGES.index(n))):
        p50 = percentile(step[name], 50)
        share = f"{100 * p50 / done:.0f} %" if done and p50 is not None else "na"
        if done and name != "done" and percentile(at[name], 50) > done:
            share = "after"  # not part of the first picture: the agenda's load follows the panel
        rows.append(
            (
                name,
                len(at[name]),
                percentile(at[name], 50),
                f"{min(at[name])}..{max(at[name])}",
                p50,
                max(step[name]),
                share,
            )
        )
    return rows


def wake_stage_section(sessions):
    wakes = wake_events(sessions)
    if not wakes:
        return []
    out = [
        "Wake path stages (`k=wake`): each stage in ms on the log clock, which starts at the chip's reset "
        "(`main` includes the reset and the second-stage boot); `step` is the time since the stage before it in the "
        "same session; `share` is the step's p50 over the p50 of `done`, the first picture on the panel (`after`: a stage "
        "behind it, such as the agenda's load). The first "
        "picture's limit is "
        f"{P_LIST_TIME_MS} ms.",
        "",
    ]
    for kind in sorted({s.wake for s, _, _ in wakes}):
        group = [w for w in wakes if w[0].wake == kind]
        out += [f"Wake `{kind}`, {len(group)} session(s):", ""]
        out += md_table(
            [
                "stage",
                "sessions",
                "at p50 ms",
                "at min..max",
                "step p50 ms",
                "step max ms",
                "share",
            ],
            wake_stage_rows(group),
        )
        dones = [st["done"] for _, st, _ in group if "done" in st]
        if dones:
            over = sum(1 for d in dones if d > P_LIST_TIME_MS)
            p50 = percentile(dones, 50)
            out += [
                f"First picture (`done`): p50 {p50} ms, max {max(dones)} ms, {over} of {len(dones)} over "
                f"{P_LIST_TIME_MS} ms" + (" **OVER**" if p50 > P_LIST_TIME_MS else ""),
                "",
            ]
        firsts = [f for _, _, f in group if f]
        if firsts:
            out += md_table(
                ["first frame", "sessions", "p50", "max"],
                [
                    (
                        key,
                        len(vals),
                        percentile(vals, 50),
                        max(vals),
                    )
                    for key in FIRST_FRAME
                    for vals in [[f[key] for f in firsts if key in f]]
                    if vals
                ],
            )
    return out


def first_limit(name):
    """The limit of a view's first frame in a session: `P_RENDER_FIRST_US` for Home, which is the first
    frame of a start in most sessions (a Home that came after another screen is warm and far under it), else `P_RENDER_US`."""
    return P_RENDER_FIRST_US if name == "Home" else P_RENDER_US


def first_vs_later(sessions):
    """Per view from `vf_<view>` (the first frame of the view in a session, us) and `v_<view>` (count, max, sum): the
    first frame apart from the later ones. {view: {first: [us], later_n, later_sum, bigger}} where `bigger` counts the
    sessions in which a later frame was the largest."""
    agg = {}
    for s in sessions:
        for key, val in s.f.items():
            if not key.startswith("vf_"):
                continue
            name, first = key[3:], num(val)
            parts = slash(s.f.get("v_" + name), 7)
            if first is None or not parts or not parts[0]:
                continue
            a = agg.setdefault(
                name, {"first": [], "later_n": 0, "later_sum": 0, "bigger": 0}
            )
            a["first"].append(first)
            if parts[0] > 1 and parts[2] is not None:
                a["later_n"] += parts[0] - 1
                a["later_sum"] += parts[2] - first
                if parts[1] is not None and parts[1] > first:
                    a["bigger"] += 1
    return agg


def first_vs_later_section(sessions):
    agg = first_vs_later(sessions)
    if not agg:
        return []
    rows = []
    for name, a in sorted(
        agg.items(), key=lambda kv: -(percentile(kv[1]["first"], 50) or 0)
    ):
        mean = a["later_sum"] / a["later_n"] if a["later_n"] else None
        rows.append(
            (
                name,
                len(a["first"]),
                percentile(a["first"], 50),
                max(a["first"]),
                a["later_n"],
                fn(mean, 0),
                "**OVER**" if mean is not None and mean > P_RENDER_US else "",
                a["bigger"],
                first_limit(name),
                "**OVER**" if percentile(a["first"], 50) > first_limit(name) else "",
            )
        )
    return [
        "First against later frames (`vf_<view>`, render us): the first frame of a view in a session apart "
        "from the later ones. The later mean is judged against the render limit (20 ms); the median of the first frames against "
        "`first limit`: 65 ms for Home, 20 ms for every other view. "
        "`later bigger` counts the sessions in which a later frame was the largest of the session.",
        "",
    ] + md_table(
        [
            "view",
            "sessions",
            "first p50",
            "first max",
            "later frames",
            "later mean",
            "vs 20 ms",
            "later bigger",
            "first limit",
            "first vs limit",
        ],
        rows,
    )


def heap_steps(s):
    """The `k=heap` events of a session in time order."""
    return sorted(s.kind("heap"), key=lambda e: e.n("up") or 0)


def heap_step_section(sessions):
    have = [s for s in sessions if s.kind("heap")]
    if not have:
        return []
    out = [
        "Heap by step (`k=heap`; internal heap in bytes at the points the threads pass; `min` is the "
        "allocator's lowest ever, a lower bound; `live` only on a step that reached a new low under the limit):",
        "",
    ]
    heaps = [s for s in have if s.n("heapmin") is not None]
    low = min(heaps, key=lambda s: s.n("heapmin")) if heaps else have[0]
    steps = heap_steps(low)
    out += [
        f"Session with the lowest `heapmin` that has steps: {low.label()}, `heapmin` {fn(low.n('heapmin'))} B, "
        f"{len(steps)} steps ({fn(low.n('hp_drop'))} dropped); {heap_context(low)}",
        "",
    ]
    rows, prev = [], None
    for e in steps:
        free = e.n("free")
        rows.append(
            (
                fn((e.n("up") or 0) / 1000, 2),
                e.fields.get("at", "?"),
                free,
                e.n("largest"),
                e.n("min"),
                e.fields.get("conn", ""),
                e.fields.get("live", ""),
                "" if prev is None or free is None else free - prev,
            )
        )
        prev = free
    out += md_table(
        [
            "up s",
            "at",
            "free",
            "largest",
            "min",
            "conn",
            "live",
            "free change vs previous step",
        ],
        rows,
    )
    drops = []
    for s in have:
        ev = heap_steps(s)
        for a, b in zip(ev, ev[1:]):
            if a.n("free") is not None and b.n("free") is not None:
                drops.append(
                    (
                        a.n("free") - b.n("free"),
                        s,
                        a.fields.get("at"),
                        b.fields.get("at"),
                    )
                )
    drops.sort(key=lambda d: -d[0])
    if drops and drops[0][0] > 0:
        out += [f"The {DROPS_SHOWN} largest falls of `free` between two steps:", ""]
        out += md_table(
            ["fall B", "session", "from", "to"],
            [(d, s.label(), a, b) for d, s, a, b in drops[:DROPS_SHOWN] if d > 0],
        )
    lows = [(e, s) for s in have for e in s.kind("heap") if "live" in e.fields]
    if lows:
        by_live = defaultdict(list)
        for e, _ in lows:
            by_live[e.fields["live"]].append(e.n("min"))
        out += ["New lows under the limit by what was running:", ""]
        out += md_table(
            ["live", "lines", "lowest min B"],
            [
                (k, len(v), min(x for x in v if x is not None))
                for k, v in sorted(by_live.items())
                if any(x is not None for x in v)
            ],
        )
    return out


def sec_wakes(sessions):
    if not sessions:
        return ["none", ""]
    ts = [s for s in sessions if s.start is not None]
    out = []
    if ts:
        span = (max(s.utc for s in ts) - min(s.start for s in ts)) / 3600
        rate = f"{len(ts) / span:.2f}" if span > 0 else "na"
        out.append(
            f"- {len(sessions)} wakes; {len(ts)} with a clock over {fn(span, 2)} h = {rate} wakes per hour"
        )
    else:
        out.append(f"- {len(sessions)} wakes; no clock, so no rate")
    short = [s.n("wake_short") for s in sessions]
    out += [
        f"- `wake_short` (short wake cycles counted between lines) summed: {sum(v for v in short if v)}",
        "",
    ]
    out += md_table(
        ["wake", "sessions"], sorted(Counter(s.wake for s in sessions).items())
    )
    out += md_table(
        ["rst (fl=2 lines)", "sessions"],
        sorted(Counter(s.s("rst") for s in sessions if s.s("rst")).items())
        or [("(no fl=2 lines)", 0)],
    )
    out += md_table(
        ["end (fl=2 lines)", "sessions"],
        sorted(Counter(s.s("end") for s in sessions if s.s("end")).items())
        or [("(no fl=2 lines)", 0)],
    )
    hours = Counter(int(s.start // 3600) for s in ts)
    rows = [(fmt_utc(h * 3600)[:13] + ":00Z", c) for h, c in sorted(hours.items())]
    rows, cut = thin(rows, 48)
    out += [
        "Wakes per clock hour (UTC, by session start; hours without a wake omitted):",
        "",
    ]
    out += md_table(["hour", "wakes"], rows) if rows else ["none", ""]
    if cut:
        out += [f"({cut} more hours not shown)", ""]
    return out + wake_stage_section(sessions)


def stat_row(label, values, scale=1.0, nd=1):
    st = stats(values)
    if not st:
        return [label, 0, "na", "na", "na", "na"]
    return [label, st["n"]] + [
        fn(st[k] / scale, nd) for k in ("min", "p50", "p90", "max")
    ]


def sec_awake(sessions):
    if not sessions:
        return ["none", ""]
    out = ["Percentiles are nearest-rank on the raw values.", ""]
    allv = [s.awake_ms for s in sessions]
    notimer = [s.awake_ms for s in sessions if s.wake != "timer"]
    out += md_table(
        ["awake time (s)", "n", "min", "p50", "p90", "max"],
        [
            stat_row("all wakes", allv, 1000),
            stat_row("without timer wakes", notimer, 1000),
        ],
    )
    causes = {
        "recording `rec_s`": ("rec_s",),
        "playback `play_s`": ("play_s",),
        "web `web_home_s`+`web_ap_s`": ("web_home_s", "web_ap_s"),
        "radio `radio_s` (fl=2)": ("radio_s",),
    }
    total = sum(s.awake_ms for s in sessions if s.awake_ms is not None) / 1000
    rows, named, rest = [], 0, 0
    for label, keys in causes.items():
        have = [s for s in sessions if all(s.n(k) is not None for k in keys)]
        sec = sum(sum(s.n(k) for k in keys) for s in have)
        named += sec
        rows.append(
            (
                label,
                len(have),
                fn(sec, 0),
                f"{100 * sec / total:.1f} %" if total else "na",
            )
        )
    for s in sessions:
        if s.awake_ms is not None:
            used = sum(s.n(k) or 0 for ks in causes.values() for k in ks)
            rest += max(0.0, s.awake_ms / 1000 - used)
    rows.append(
        (
            "rest (idle/other, per session awake minus the causes, at least 0)",
            len(sessions),
            fn(rest, 0),
            f"{100 * rest / total:.1f} %" if total else "na",
        )
    )
    out += md_table(
        ["cause", "sessions with the field", "seconds", "share of awake"], rows
    )
    out.append(
        "Causes may overlap (the radio runs inside web mode and transcription), so shares can add up to more "
        "than 100 % and `rest` is an estimate."
    )
    out.append("")
    longest = sorted(
        (s for s in sessions if s.awake_ms is not None), key=lambda s: -s.awake_ms
    )[:5]
    out += ["Longest sessions:", ""]
    out += md_table(
        ["session", "awake s", "rec_s", "play_s", "web_s", "radio_s"],
        [
            (
                s.label(),
                fn(s.awake_ms / 1000),
                fn(s.n("rec_s")),
                fn(s.n("play_s")),
                fn((s.n("web_home_s") or 0) + (s.n("web_ap_s") or 0)),
                fn(s.n("radio_s")),
            )
            for s in longest
        ],
    )
    return out


def mah_per_mv(mv):
    """Charge of one millivolt of the cell at `mv`: the slope of the battery curve there times the capacity; None outside it."""
    if mv is None:
        return None
    for (v0, p0), (v1, p1) in zip(BAT_CURVE, BAT_CURVE[1:]):
        if v0 <= mv <= v1:
            return (p1 - p0) / (v1 - v0) * BAT_CAPACITY_MAH / 100
    return None


def timer_chains(sessions):
    """Chains of two or more timer wakes that follow each other directly (consecutive boot numbers, a known clock): nothing
    ran between them, so the cell was resting. Returns the chains and the counts of what was left out."""
    chains, skipped = [], Counter()

    def close(cur):
        if len(cur) == 1:
            skipped["a timer wake with a session of another kind on each side"] += 1
        elif len(cur) > 1:
            chains.append(cur)

    cur = []
    for s in sessions:
        if s.wake != "timer":
            close(cur)
            cur = []
        elif s.utc is None or s.start is None:
            close(cur)
            cur = []
            skipped["timer wake without a clock"] += 1
        elif cur and s.boot is not None and cur[-1].boot == s.boot - 1:
            cur.append(s)
        else:
            close(cur)
            cur = [s]
    close(cur)
    return chains, skipped


def chain_run(chain, skipped):
    """(chain, mV at the end of its first line, mV at the start of its last line, hours between) or None, counted in
    `skipped`: a chain gives `vbat_end` of its first line, `vbat_start` of its last line and the time between the first
    line's end and the last line's start; a rise of more than 30 mV (charging) is skipped."""
    first, last = chain[0], chain[-1]
    v0, v1 = first.n("vbat_end"), last.n("vbat_start")
    hours = (last.start - first.utc) / 3600
    if v0 is None or v1 is None:
        skipped["voltage na"] += 1
    elif hours <= 0:
        skipped["no time between the lines"] += 1
    elif v1 - v0 > CHARGE_RISE_MV:
        skipped["voltage rose by more than 30 mV (charging)"] += 1
    else:
        return chain, v0, v1, hours
    return None


def standby_runs(sessions):
    """Runs of two or more timer wakes that follow each other directly: see [`timer_chains`] and [`chain_run`]."""
    chains, skipped = timer_chains(sessions)
    runs = [r for r in (chain_run(c, skipped) for c in chains) if r]
    return runs, skipped


NIGHT_SHIFT_S = (24 - NIGHT_HOURS[0]) * 3600  # moves 22:00 UTC to midnight, so that one night has one day number
NIGHT_LENGTH_S = ((NIGHT_HOURS[1] - NIGHT_HOURS[0]) % 24) * 3600


def night_of(t):
    """The number of the night a UTC time falls in, or None by day: nights run from 22:00 to 06:00 UTC (the log has no zone)."""
    shifted = t + NIGHT_SHIFT_S
    return shifted // 86400 if shifted % 86400 < NIGHT_LENGTH_S else None


def night_runs(sessions):
    """(run, night number) of every stretch of two or more timer wakes in a row that all lie in one night: a chain of timer wakes cut at the edges of the night, so a day's wakes stay out of it."""
    chains, skipped = timer_chains(sessions)
    nights = []
    for chain in chains:
        seg = []
        for s in chain:
            n = night_of(s.start)
            if seg and n != seg[-1][1]:
                nights.append(seg)
                seg = []
            if n is not None:
                seg.append((s, n))
        nights.append(seg)
    runs = []
    for seg in nights:
        if len(seg) < 2:
            continue
        run = chain_run([s for s, _ in seg], skipped)
        if run:
            runs.append((run, seg[0][1]))
    return runs, skipped


def sec_battery(sessions, metrics):
    if not sessions:
        return ["none", ""]
    pts = [(s, s.n("vbat_end")) for s in sessions if s.n("vbat_end") is not None]
    out = [
        "**UPPER BOUNDS, not a measurement of the product image.** The field build keeps the RTC slow memory powered in deep sleep "
        "and the logger has a cost of its own (`fl_*`, see Logger cost), so every drain figure below is higher than "
        "a product image would show. Cell voltage also moves with load, temperature and charge state.",
        "",
    ]
    if pts:
        vals = [v for _, v in pts]
        out += [
            f"`vbat_end` over {len(pts)} sessions, oldest left, {fn(min(vals))} to {fn(max(vals))} mV "
            f"(`{SPARK[0]}` lowest, `{SPARK[-1]}` highest):",
            "",
            "```",
            sparkline(vals),
            "```",
            "",
        ]
        rows, cut = thin(
            [
                (
                    fmt_utc(s.utc),
                    s.boot,
                    s.wake,
                    fn(s.n("vbat_start")),
                    fn(v),
                    fn(s.n("vmin")),
                    fn(s.n("pct")),
                )
                for s, v in pts
            ],
            40,
        )
        out += md_table(
            [
                "session end (UTC)",
                "boot",
                "wake",
                "vbat_start",
                "vbat_end",
                "vmin",
                "pct",
            ],
            rows,
        )
        if cut:
            out += [f"({cut} more points not shown)", ""]
    bat = [e for s in sessions for e in s.kind("bat")]
    if bat:
        mvs = [e.n("mv") for e in bat if e.n("mv") is not None]
        by_what = Counter(e.fields.get("what", "na") for e in bat)
        out += [
            f"`k=bat` points: {len(bat)} ({dict(by_what)}), "
            f"{fn(min(mvs, default=None))} to {fn(max(mvs, default=None))} mV",
            "",
        ]
    out += standby_lines(sessions, metrics)
    return out


def standby_lines(sessions, metrics):
    runs, skipped = standby_runs(sessions)
    hours = sum(h for _, _, _, h in runs)
    drop = sum(v0 - v1 for _, v0, v1, _ in runs)
    slope = drop / hours if runs and hours > 0 else None
    metrics["standby_slope"] = slope
    metrics["standby_runs"] = len(runs)
    metrics["standby_ma"] = None
    out = [
        "Standby comes only from runs of timer wakes that follow each other directly (nothing else ran in between, "
        "so the cell rests): `vbat_end` of the first line minus `vbat_start` of the last, over the time between them. "
        "The slope of a button wake's reading is not used: a loaded reading sits 12 to 14 mV under the resting one, so a gap that ends in a button wake, and the slope of an awake session, mix two states and are not given.",
        "",
    ]
    if not runs or hours <= 0:
        out += [
            "Standby (UPPER BOUND): none (no run of two timer wakes with both voltages)",
            "",
        ]
    else:
        rows, ma_sum, pm_sum = [], 0.0, 0.0
        for cur, v0, v1, h in runs:
            k = mah_per_mv((v0 + v1) / 2)
            ma = (v0 - v1) / h * k if k else None
            pm = RESOLUTION_MV / h * k if k else None
            rows.append(
                (
                    fmt_utc(cur[0].utc),
                    fmt_utc(cur[-1].start),
                    len(cur),
                    fn(h, 2),
                    fn(v0),
                    fn(v1),
                    fn((v0 - v1) / h, 2),
                    fn(k, 3),
                    f"{fn(ma, 2)} +/- {fn(pm, 2)}" if ma is not None else "na",
                )
            )
        k_all = mah_per_mv(sum((v0 + v1) / 2 for _, v0, v1, _ in runs) / len(runs))
        if k_all:
            ma_sum = slope * k_all
            pm_sum = len(runs) * RESOLUTION_MV / hours * k_all
            metrics["standby_ma"] = ma_sum
        out.append(
            f"Standby (UPPER BOUND): **{slope:.2f} mV/hour** from {len(runs)} run(s), {hours:.2f} h, {fn(drop)} mV total"
            + (
                f" = **{ma_sum:.2f} mA +/- {pm_sum:.2f}** by the slope of the battery curve at that voltage "
                f"({k_all:.3f} mAh per mV of a {BAT_CAPACITY_MAH} mAh cell; the +/- is {RESOLUTION_MV} mV of resolution per run)"
                if k_all
                else " (the voltage is outside the battery curve: no mA)"
            )
        )
        out.append("")
        out += md_table(
            [
                "run start (UTC)",
                "run end (UTC)",
                "timer wakes",
                "hours",
                "vbat_end first",
                "vbat_start last",
                "mV/hour",
                "mAh per mV",
                "mA",
            ],
            thin(rows, 20)[0],
        )
    if skipped:
        out += [
            "Timer wakes not used: "
            + "; ".join(f"{k}: {v}" for k, v in sorted(skipped.items())),
            "",
        ]
    return out


def screen_stats(sessions):
    """Per view: the frames, render and present sums, and `per` = (session, frames, render max us, render sum us) for
    every session that showed it, so a verdict can use the mean and the median of the per-session maximum."""
    agg = {}
    for s in sessions:
        for key, val in s.f.items():
            parts = slash(val, 7) if key.startswith("v_") else None
            if not parts:
                continue
            a = agg.setdefault(
                key[2:],
                {
                    "frames": 0,
                    "rmax": None,
                    "rsum": 0,
                    "pmax": None,
                    "psum": 0,
                    "full": 0,
                    "partial": 0,
                    "rsess": None,
                    "psess": None,
                    "per": [],
                },
            )
            fr, rmax, rsum, pmax, psum, full, part = parts
            a["frames"] += fr or 0
            a["rsum"] += rsum or 0
            a["psum"] += psum or 0
            a["full"] += full or 0
            a["partial"] += part or 0
            if fr and rmax is not None:
                a["per"].append((s, fr, rmax, rsum or 0))
            if rmax is not None and (a["rmax"] is None or rmax > a["rmax"]):
                a["rmax"], a["rsess"] = rmax, s
            if pmax is not None and (a["pmax"] is None or pmax > a["pmax"]):
                a["pmax"], a["psess"] = pmax, s
    return agg


def render_verdict(a, view=None, split=None):
    """(mean us, median of the per-session maximum us, verdict). The verdict is OVER when the mean or the median of the
    per-session maximum is over the render limit; the single worst frame (usually the cold first one of a wake) never decides.
    With `split` (the view's entry of `first_vs_later`, a log with `vf_<view>`) the cold first frame is judged on its
    own: the median of the first frames against `first_limit(view)` and the mean of the later frames against the render limit."""
    mean = a["rsum"] / a["frames"] if a["frames"] else None
    med = percentile([m for _, _, m, _ in a["per"]], 50)
    if split and split["first"]:
        later = split["later_sum"] / split["later_n"] if split["later_n"] else None
        first = percentile(split["first"], 50)
        why = [
            f"{label} {fn(v, 0)} us over {fn(limit, 0)}"
            for label, v, limit in (
                ("median first frame", first, first_limit(view)),
                ("mean of the later frames", later, P_RENDER_US),
            )
            if v is not None and v > limit
        ]
        return mean, med, (f"**OVER** ({', '.join(why)})" if why else "")
    why = [
        name
        for name, v in (("mean", mean), ("median of the session maxima", med))
        if v is not None and v > P_RENDER_US
    ]
    return mean, med, (f"**OVER** ({', '.join(why)})" if why else "")


def two_frame_rows(agg):
    """Views a session showed in exactly two frames: the larger and the smaller frame (max, and sum minus max). The
    order is not in the log, the cold first frame is the larger one."""
    rows = []
    for name, a in sorted(agg.items()):
        two = [(m, sm - m) for _, fr, m, sm in a["per"] if fr == 2]
        if two:
            big, small = [m for m, _ in two], [o for _, o in two]
            rows.append(
                (
                    name,
                    len(two),
                    f"{min(big)} / {percentile(big, 50)} / {max(big)}",
                    f"{min(small)} / {percentile(small, 50)} / {max(small)}",
                )
            )
    return rows


def sec_screens(sessions):
    agg = screen_stats(sessions)
    split = first_vs_later(sessions)
    out = [
        f"Render time is checked against the render limit = {P_RENDER_US // 1000} ms. The verdict uses the **mean** of all frames and "
        "the **median of the per-session maximum**; the largest value anywhere is shown as information only (it is "
        "mostly the cold first frame of a wake). A log with `vf_<view>` is judged apart: the median of the "
        f"first frames against its first limit (Home {P_RENDER_FIRST_US // 1000} ms; every other view "
        f"{P_RENDER_US // 1000} ms) and the mean of the later frames against the render limit. `present_max_ms` is the panel refresh (e-ink, hundreds of ms by nature); "
        "it is shown, not judged.",
        "",
    ]
    if agg:
        rows = []
        for name, a in sorted(
            agg.items(), key=lambda kv: -(render_verdict(kv[1])[0] or 0)
        ):
            mean, med, word = render_verdict(a, name, split.get(name))
            rows.append(
                (
                    name,
                    a["frames"],
                    fn(mean, 0),
                    fn(med),
                    word,
                    fn(a["rmax"]),
                    fn(a["pmax"]),
                    fn(a["psum"] / a["frames"], 0) if a["frames"] else "na",
                    a["full"],
                    a["partial"],
                )
            )
        out += md_table(
            [
                "screen",
                "frames",
                "render mean us",
                "median of session max us",
                "vs 20 ms",
                "largest frame us (info)",
                "present_max_ms",
                "present avg ms",
                "full",
                "partial",
            ],
            rows,
        )
        two = two_frame_rows(agg)
        if two:
            out += [
                "Views shown as exactly two frames in a session (from count, max and sum): the larger and the smaller frame in us, "
                "min / median / max over those sessions. The order of the two is not in the log; a build that writes them "
                "writes `vf_<view>` and the table 'First against later frames' below tells; a cold first frame shows as a "
                "large gap between the two.",
                "",
            ]
            out += md_table(
                ["screen", "sessions", "larger frame us", "smaller frame us"], two
            )
        out += first_vs_later_section(sessions)
    else:
        out += ["none", ""]
    out += [
        "Gestures (per session the line holds count/p50/max; the p50 here is the nearest-rank median of the "
        "per-session p50 values, max the largest max; `g_*` p50 is of the first 48 samples):",
        "",
    ]
    rows = []
    for key in ("g_rel_a", "g_rel_b", "g_hold", "rec_lat"):
        vals = [(s, slash(s.f.get(key), 3)) for s in sessions]
        vals = [(s, v) for s, v in vals if v and v[0]]
        rows.append(
            (
                key,
                sum(v[0] for _, v in vals),
                fn(percentile([v[1] for _, v in vals], 50)),
                fn(max((v[2] for _, v in vals if v[2] is not None), default=None)),
            )
        )
    out += md_table(["gesture", "count", "p50 ms", "max ms"], rows)
    return out


HEAP_CONTEXT = ("web_n", "web_home_s", "web_ap_s", "rec_s", "tx_n", "org_n", "req")


def heap_groups(sessions):
    """Sessions with a `heapmin`, grouped by that value: the radio floor (the value most sessions share, at least two;
    the higher one on a tie), those not at it but within 1 KiB below it or above it, and those more than 1 KiB below it.
    Without a floor the limit is the edge and only the sessions under it are the last group."""
    have = [s for s in sessions if s.n("heapmin") is not None]
    counts = Counter(s.n("heapmin") for s in have)
    floor = None
    if counts:
        value, n = max(counts.items(), key=lambda kv: (kv[1], kv[0]))
        floor = value if n >= 2 else None
    edge = HEAP_LIMIT_B if floor is None else floor - HEAP_BAND_B
    return {
        "floor": floor,
        "at": [s for s in have if s.n("heapmin") == floor],
        "near": [s for s in have if s.n("heapmin") != floor and s.n("heapmin") >= edge],
        "below": sorted(
            (s for s in have if s.n("heapmin") < edge), key=lambda s: s.n("heapmin")
        ),
        "all": have,
    }


def heap_context(s):
    return ", ".join(f"{k}={fn(s.n(k))}" for k in HEAP_CONTEXT)


def sec_heap_stack(sessions, metrics):
    out = []
    g = heap_groups(sessions)
    heaps, floor = g["all"], g["floor"]
    metrics["heapmin"] = min((s.n("heapmin") for s in heaps), default=None)
    metrics["heap_floor"] = floor
    metrics["heap_below"] = len(g["below"])
    if heaps:
        low = min(heaps, key=lambda s: s.n("heapmin"))
        out.append(
            f"- Lowest `heapmin`: {low.n('heapmin')} B ({low.label()}), limit {HEAP_LIMIT_B} B "
            f"({'UNDER' if low.n('heapmin') < HEAP_LIMIT_B else 'above'}); sessions under the limit: "
            f"{sum(1 for s in heaps if s.n('heapmin') < HEAP_LIMIT_B)} of {len(heaps)}"
        )
        if floor is None:
            out.append(
                "- No radio floor: no `heapmin` value is shared by two sessions, so every session under the limit is listed below."
            )
        else:
            out.append(
                f"- Radio floor: `heapmin` {floor} B in {len(g['at'])} of {len(heaps)} sessions "
                f"({'UNDER' if floor < HEAP_LIMIT_B else 'above'} the limit by {abs(floor - HEAP_LIMIT_B)} B); "
                f"not at the floor, within {HEAP_BAND_B} B below it or above it: {len(g['near'])}; "
                f"more than {HEAP_BAND_B} B below it: {len(g['below'])}"
            )
    if g["below"]:
        out += [
            "",
            "Sessions below the floor (the findings), with what each session did:",
            "",
        ]
        out += md_table(
            ["session", "heapmin B", "vs limit", "awake s"] + list(HEAP_CONTEXT),
            [
                [
                    s.label(),
                    s.n("heapmin"),
                    "UNDER" if s.n("heapmin") < HEAP_LIMIT_B else "above",
                    fn((s.awake_ms or 0) / 1000, 0),
                ]
                + [fn(s.n(k)) for k in HEAP_CONTEXT]
                for s in g["below"]
            ],
        )
    else:
        out.append("")
    zero = Counter(s.n("heap0") for s in sessions if s.n("heap0") is not None)
    if zero:
        value, n = zero.most_common(1)[0]
        total = sum(zero.values())
        if n == total:
            out.append(
                f"- `heap0` is {value} B at every wake ({total} sessions): a deep sleep gives a fresh heap, so it says nothing across sessions."
            )
        else:
            odd = [s for s in sessions if s.n("heap0") not in (None, value)]
            far = sorted(odd, key=lambda s: -abs(s.n("heap0") - value))[:3]
            out.append(
                f"- `heap0` is {value} B at {n} of {total} wakes and differs at {len(odd)} (lowest {min(zero)} B, highest {max(zero)} B); "
                "a deep sleep gives a fresh heap, so it says nothing across sessions. Farthest from the common value: "
                + ", ".join(f"{s.label()} ({s.n('heap0')} B)" for s in far)
                + "."
            )
    declines = [
        (s, s.n("heap0") - s.n("heap1"))
        for s in sessions
        if s.n("heap0") is not None
        and s.n("heap1") is not None
        and (s.awake_ms or 0) >= HEAP_DECLINE_MIN_S * 1000
    ]
    if declines:
        vals = [d for _, d in declines]
        worst = max(declines, key=lambda x: x[1])
        out.append(
            f"- `heap0` minus `heap1` inside the sessions awake {HEAP_DECLINE_MIN_S} s or more: median {percentile(vals, 50)} B, "
            f"max {max(vals)} B ({worst[0].label()}), {len(vals)} sessions"
        )
    out.append("")
    out += heap_step_section(sessions)
    srows = []
    for th in THREADS:
        have = [(s.n("stk_" + th), s) for s in sessions if s.n("stk_" + th) is not None]
        if have:
            low = min(have, key=lambda x: x[0])
            flag = (
                "**BELOW 512 B**"
                if low[0] < STACK_LIMIT_B
                else ("warning (under 1 KiB)" if low[0] < STACK_WARN_B else "")
            )
            srows.append((th, len(have), low[0], low[1].label(), flag))
    metrics["stack_min"] = min((r[2] for r in srows), default=None)
    out += ["Smallest free stack per thread (limit 512 B, warning under 1 KiB):", ""]
    out += (
        md_table(["thread", "sessions", "min free B", "where", "verdict"], srows)
        if srows
        else ["none", ""]
    )
    return out if (heaps or declines or srows) else ["none", ""]


def sec_resets(data, sessions):
    out = []
    rows = [
        (s.label(), s.s("rst"))
        for s in sessions
        if s.s("rst") and s.s("rst") not in OK_RST
    ]
    out += ["Resets other than deep_sleep / power_on / sw:", ""]
    out += md_table(["session", "rst"], rows) if rows else ["none", ""]
    out += ["Crash blocks (`CRASH|` with its `CRUMBS|`):", ""]
    if not data.crashes:
        return out + ["none", ""]
    for c in data.crashes:
        f = c.rec.fields if c.rec else {}
        nxt = c.block.rec.fields if c.block else {}
        out.append(
            f"- boot {f.get('boot', 'na')} rst={f.get('rst', 'na')} ring={f.get('ring', 'na')} total={f.get('total', 'na')} "
            f"task={f.get('task', 'na')} cause={f.get('cause', 'na')} pc={f.get('pc', 'na')} dump={f.get('dump', 'na')}; "
            f"seen at the start of boot {nxt.get('boot', 'na')} (utc {nxt.get('utc', 'na')})"
        )
        if f.get("bt"):
            out.append(f"  - bt: `{f['bt'][:200]}`")
        out.append(
            f"  - last events: `{(c.crumbs.raw[7:] if c.crumbs else 'none')[:240]}`"
        )
    return out + [""]


def warn_groups(sessions):
    groups = defaultdict(list)
    for s in sessions:
        for e in s.kind("warn"):
            groups[e.fields.get("t", "na")].append((s, e))
    return groups


def sec_warnings(sessions):
    groups = warn_groups(sessions)
    out = [
        f"`warn_n` summed {sum(s.n('warn_n') or 0 for s in sessions)}, `warn_drop` summed "
        f"{sum(s.n('warn_drop') or 0 for s in sessions)}",
        "",
    ]
    if not groups:
        return out + ["none", ""]
    rows = []
    for t, items in sorted(groups.items(), key=lambda kv: -len(kv[1])):
        lv = Counter(e.fields.get("lvl", "na") for _, e in items)
        first, last = items[0], items[-1]
        rows.append(
            (
                t,
                len(items),
                ", ".join(f"{k}:{v}" for k, v in sorted(lv.items())),
                first[0].when(first[1]),
                last[0].when(last[1]),
                first[1].fields.get("m", "")[:60],
            )
        )
    return out + md_table(
        ["target", "count", "levels", "first", "last", "first message"], rows
    )


def sec_radio(sessions, metrics):
    out = [
        f"Session totals: `radio_n` {sum(s.n('radio_n') or 0 for s in sessions)}, `radio_s` "
        f"{sum(s.n('radio_s') or 0 for s in sessions)}, `radio_fail` {sum(s.n('radio_fail') or 0 for s in sessions)}",
        "",
    ]
    ev = [(s, e) for s in sessions for e in s.kind("radio")]
    if ev:
        ok = [e for _, e in ev if e.fields.get("fail") == "ok"]
        out += md_table(
            ["radio sessions (`k=radio`)", "n", "min", "p50", "p90", "max"],
            [
                stat_row("join_ms (ok ones)", [e.n("join_ms") for e in ok]),
                stat_row("rssi dBm (all)", [e.n("rssi") for _, e in ev]),
                stat_row("tries (all)", [e.n("tries") for _, e in ev]),
                stat_row("on_s (all)", [e.n("on_s") for _, e in ev]),
            ],
        )
        out += md_table(
            ["reason", "n"],
            sorted(Counter(e.fields.get("reason", "na") for _, e in ev).items()),
        )
        out += md_table(
            ["fail", "n"],
            sorted(Counter(e.fields.get("fail", "na") for _, e in ev).items()),
        )
    else:
        out += ["Radio events: none", ""]
    sy = [
        v
        for v in (e.n("off_ms") for s in sessions for e in s.kind("sync"))
        if v is not None
    ]
    metrics["sync_off_ms"] = sy
    out.append(
        "Clock sync offsets (`k=sync`, `off_ms` = clock chip minus network time): "
        + (
            f"n={len(sy)}, min {fn(min(sy))}, p50 {fn(percentile(sy, 50))}, max {fn(max(sy))} ms"
            if sy
            else "none"
        )
    )
    return out + [""]


def sec_requests(sessions, metrics):
    out = []
    tx, org = wire_lines(sessions, "tx"), wire_lines(sessions, "org")
    rows = [
        stat_row("transcription ms (`k=tx`)", [e.n("ms") for e in tx], 1, 0),
        stat_row("transcription bytes", [e.n("bytes") for e in tx], 1, 0),
        stat_row("organising round ms (`k=org`)", [e.n("ms") for e in org], 1, 0),
    ]
    out += md_table(["measure", "n", "min", "p50", "p90", "max"], rows)
    ti = sum(e.n("ti") or 0 for e in org)
    to = sum(e.n("to") or 0 for e in org)
    metrics.update(tokens_in=ti, tokens_out=to)
    out += [
        f"- Transcription classes: {dict(Counter(e.fields.get('class', 'na') for e in tx)) or 'none'}",
        f"- Organising classes: {dict(Counter(e.fields.get('class', 'na') for e in org)) or 'none'}",
        f"- Tokens from `k=org` events: **in {ti}, out {to}**",
    ]
    tin, tout = (sum(s.n(k) or 0 for s in sessions) for k in ("tok_in", "tok_out"))
    out += [
        f"- Tokens from the `T,` counters `tok_in`/`tok_out`: in {tin}, out {tout}"
        + (
            ""
            if (tin, tout) == (ti, to)
            else " (differs from the events: events may have been dropped or capped)"
        ),
        f"- Counters: `tx_n` {sum(s.n('tx_n') or 0 for s in sessions)} / `tx_fail` {sum(s.n('tx_fail') or 0 for s in sessions)}, "
        f"`org_n` {sum(s.n('org_n') or 0 for s in sessions)} / `org_fail` {sum(s.n('org_fail') or 0 for s in sessions)}",
        "",
    ]
    return out if (tx or org or tin or tout) else ["none", ""]


def sec_reminders(sessions):
    alarm = [s for s in sessions if s.wake == "alarm"]
    out = []
    if alarm:
        rows = []
        for s in alarm:
            plan = s.n("alarm_plan")
            actual = (
                fn(round(s.start - plan), 0)
                if plan is not None and s.start is not None
                else "na"
            )
            rows.append(
                (
                    s.label(),
                    fmt_utc(plan),
                    fn(s.n("alarm_off_s")),
                    actual,
                    s.s("unexp") or "na",
                )
            )
        out += md_table(
            [
                "alarm wake",
                "alarm_plan",
                "alarm_off_s",
                "start - plan (computed, s)",
                "unexp",
            ],
            rows,
        )
        out.append(
            f"`alarm_off_s`: "
            + ", ".join(
                f"{k} {fn(v)}"
                for k, v in zip(
                    ("p50", "max"),
                    (
                        percentile([s.n("alarm_off_s") for s in alarm], 50),
                        max(
                            (
                                s.n("alarm_off_s")
                                for s in alarm
                                if s.n("alarm_off_s") is not None
                            ),
                            default=None,
                        ),
                    ),
                )
            )
        )
        out.append("")
    else:
        out += ["Alarm wakes: none", ""]
    keys = ("alerts", "alert_later", "alert_done", "alert_dismissed", "alert_none")
    out += md_table(list(keys), [[sum(s.n(k) or 0 for s in sessions) for k in keys]])
    ev = [e for s in sessions for e in s.kind("alert")]
    if ev:
        out += md_table(
            ["alert events (`k=alert`)", "n", "min", "p50", "p90", "max"],
            [stat_row("press_ms", [e.n("press_ms") for e in ev], 1, 0)],
        )
        out += [
            f"Outcomes: {dict(Counter(e.fields.get('outcome', 'na') for e in ev))}",
            "",
        ]
    return out


def sec_capture(sessions, metrics):
    cap = [s for s in sessions if s.n("cap_n") is not None]
    if not cap:
        return ["none", ""]
    rec = [s for s in cap if s.n("cap_n") > 0]
    both = [s for s in rec if (s.n("radio_n") or 0) > 0]
    lows = [(s.n("pool_low"), s) for s in rec if s.n("pool_low") is not None]
    low = min((v for v, _ in lows), default=None)
    metrics["pool_low"] = low
    metrics["cap_over"] = sum(s.n("cap_over") or 0 for s in cap)
    stall = [
        sum((slash(s.f.get("stall"), 6) or [0] * 6)[i] or 0 for s in sessions)
        for i in range(6)
    ]
    wr = [(s.n("wr_max_ms"), s) for s in rec if s.n("wr_max_ms") is not None]
    worst = max(wr, key=lambda x: x[0], default=None)
    out = [
        f"- Captures: `cap_n` {sum(s.n('cap_n') for s in cap)} in {len(rec)} session(s) (memos kept, `rec_n`: "
        f"{sum(s.n('rec_n') or 0 for s in sessions)})",
        f"- Capture overruns `cap_over`: **{metrics['cap_over']}**; playback underruns `under`: **{sum(s.n('under') or 0 for s in sessions)}**",
        "- Pool low-water `pool_low` (free blocks of "
        f"{POOL_SIZE} at the lowest, wanted at least {POOL_LOW_MIN}): "
        + (
            f"**{low}** (lowest) in {sum(1 for v, _ in lows if v == low)} of {len(lows)} session(s), first at {next(s for v, s in lows if v == low).label()}; "
            f"under {POOL_LOW_MIN} in {sum(1 for v, _ in lows if v < POOL_LOW_MIN)}"
            if lows
            else "none reported"
        ),
        "- Longest card write `wr_max_ms` in a session with a capture: "
        + (f"{worst[0]} ms ({worst[1].label()})" if worst else "na"),
        "- Card writes by duration `stall` <=5/<=10/<=20/<=30/<=50/>50 ms, all sessions: "
        + "/".join(map(str, stall)),
        f"- Sessions with a capture that also had a radio session in the same wake (`radio_n` above 0): {len(both)} of {len(rec)}; "
        "whether they overlapped in time is not in the log",
        "",
    ]
    return out


def sec_card(sessions):
    out = []
    pts = [(s, s.n("free_mib")) for s in sessions if s.n("free_mib") is not None]
    if pts:
        rows, cut = thin([(fmt_utc(s.utc), s.boot, v) for s, v in pts], 20)
        out += [
            f"`free_mib` over time: first {pts[0][1]}, last {pts[-1][1]}, lowest {min(v for _, v in pts)} MiB",
            "",
        ]
        out += md_table(["session end (UTC)", "boot", "free_mib"], rows)
        if cut:
            out += [f"({cut} more points not shown)", ""]
    keys = (
        "mount_n",
        "mount_fail",
        "card_out",
        "card_in",
        "rd_err",
        "wr_err",
        "io_err",
        "fl_lost",
        "fl_drop",
    )
    out += md_table(list(keys), [[sum(s.n(k) or 0 for s in sessions) for k in keys]])
    out.append(
        f"Longest card write `wr_max_ms`: {fn(max((s.n('wr_max_ms') for s in sessions if s.n('wr_max_ms') is not None), default=None))} ms; "
        f"longest mount `mount_ms`: {fn(max((s.n('mount_ms') for s in sessions if s.n('mount_ms') is not None), default=None))} ms; "
        f"writes `stall` <=5/<=10/<=20/<=30/<=50/>50 ms: "
        + "/".join(
            str(sum((slash(s.f.get("stall"), 6) or [0] * 6)[i] or 0 for s in sessions))
            for i in range(6)
        )
    )
    ev = [(s, e) for s in sessions for e in s.kind("card")]
    out += [
        "",
        "Card events (`k=card`): "
        + (
            ", ".join(f"{e.fields.get('what')} at {s.when(e)}" for s, e in ev[:10])
            or "none"
        ),
        "",
    ]
    return out if (pts or ev or any(s.t for s in sessions)) else ["none", ""]


def timer_wakes(sessions, timer_s):
    """Each timer wake with a directly preceding line (the previous boot number, both clocks known): the seconds from that
    line's end to the wake's start, against the armed period, and `early`/`late` when it is off by more than 5 %."""
    rows, skipped = [], 0
    for prev, s in zip(sessions, sessions[1:]):
        if s.wake != "timer":
            continue
        if (
            prev.utc is None
            or s.start is None
            or prev.boot is None
            or s.boot != prev.boot + 1
        ):
            skipped += 1
            continue
        delta = s.start - prev.utc
        off = (delta - timer_s) / timer_s
        flag = (
            "late" if off > TIMER_OFF_FRAC else "early" if off < -TIMER_OFF_FRAC else ""
        )
        rows.append((prev, s, delta, off, flag))
    return rows, skipped


def timer_table(rows, limit=40):
    """All flagged wakes and, spread evenly, as many others as fit in `limit` rows; in time order."""
    keep = {id(r) for r in rows if r[4]}
    plain = [r for r in rows if not r[4]]
    keep |= {id(r) for r in thin(plain, max(2, limit - len(keep)))[0]}
    return [
        (
            s.label(),
            fmt_utc(p.utc),
            fmt_utc(s.start),
            fn(d, 0),
            f"{off * 100 + 0.0:+.1f} %".replace("-0.0", "0.0").replace("+0.0", "0.0"),
            f"**{flag.upper()}**" if flag else "",
        )
        for p, s, d, off, flag in (r for r in rows if id(r) in keep)
    ]


def sec_unexpected(sessions, timers, timer_s):
    un = [s for s in sessions if s.s("unexp") == "1"]
    out = [f"Sessions with `unexp=1`: {len(un)}", ""]
    if un:
        out += md_table(
            ["session", "alarm_plan", "alarm_off_s"],
            [
                (s.label(), fmt_utc(s.n("alarm_plan")), fn(s.n("alarm_off_s")))
                for s in un
            ],
        )
    rows, skipped = timers
    n_timer = len([s for s in sessions if s.wake == "timer"])
    flagged = [r for r in rows if r[4]]
    text = (
        f"Timer wakes: {n_timer}; {len(rows)} with a directly preceding line, compared with the armed {timer_s} s "
        f"(each sleep arms the next timer wake), **{len(flagged)} more than {round(TIMER_OFF_FRAC * 100)} % off**"
    )
    if skipped:
        text += f"; {skipped} without one (the clock or a line is missing)"
    out.append(text + ".")
    out.append("")
    if rows:
        secs = [d for _, _, d, _, _ in rows]
        out.append(
            f"Seconds after the previous line's end: min {fn(min(secs), 0)}, p50 {fn(percentile(secs, 50), 0)}, max {fn(max(secs), 0)}."
        )
        out.append("")
        out += md_table(
            [
                "timer wake",
                "previous line end",
                "wake start",
                "seconds after",
                f"vs {timer_s} s",
                "",
            ],
            timer_table(rows),
        )
    return out


def sec_logger(sessions):
    keys = ("fl_b", "fl_ms", "fl_ram", "fl_ev", "fl_drop", "fl_lost", "hp_n", "hp_drop")
    if not any(s.n(k) is not None for s in sessions for k in keys):
        return ["none", ""]
    out = md_table(
        ["measure", "n", "min", "p50", "p90", "max"],
        [
            stat_row(
                k + (" (previous session's write)" if k in ("fl_b", "fl_ms") else ""),
                [s.n(k) for s in sessions],
                1,
                0,
            )
            for k in keys
        ],
    )
    out += [
        f"Sums: `fl_b` {sum(s.n('fl_b') or 0 for s in sessions)} B written, `fl_ms` {sum(s.n('fl_ms') or 0 for s in sessions)} ms, "
        f"`fl_ev` {sum(s.n('fl_ev') or 0 for s in sessions)} events kept, `fl_drop` {sum(s.n('fl_drop') or 0 for s in sessions)} dropped, "
        f"`fl_lost` {sum(s.n('fl_lost') or 0 for s in sessions)} blocks lost",
        "",
    ]
    return out


# ---------------------------------------------------------------- field log v4

V4_KINDS = (
    "tl",
    "rem",
    "hot",
    "pm",
    "hp",
    "poll",
    "mark",
    "stk",
    "hw",
)  # the `k=` of the lines `fl=4` added
BUTTONS = {"A": "A", "B": "B", "C": "chord"}
PRESSES = {"S": "short", "L": "long"}


def entry_label(code):
    """`v.Home` -> `Home`, `g.AL` -> `A long`, `g.CS` -> `chord short`; anything else as written."""
    kind, _, rest = code.partition(".")
    if kind == "v" and rest:
        return rest
    if kind == "g" and len(rest) == 2 and rest[0] in BUTTONS and rest[1] in PRESSES:
        return f"{BUTTONS[rest[0]]} {PRESSES[rest[1]]}"
    return code


def timeline(s):
    """([(up_ms, code)], unreadable) of a session from its `k=tl` lines in index order: an entry's time is its line's `up`
    plus the `dt` of every entry up to it in the line. The closing `end=1` line holds no entries."""
    lines = [e for e in s.kind("tl") if "s" in e.fields]
    lines.sort(key=lambda e: e.n("i") if e.n("i") is not None else 0)
    entries, bad = [], 0
    for e in lines:
        at = e.n("up")
        for item in filter(None, e.fields["s"].split(";")):
            dt, _, code = item.partition(":")
            if at is None or num(dt) is None or not code:
                bad += 1
                continue
            at += num(dt)
            entries.append((at, code))
    return entries, bad


def timeline_end(s):
    """(kept, dropped) of the closing line, else of the session line's `tl_n` and `tl_drop`; None where unknown."""
    for e in s.kind("tl"):
        if e.fields.get("end") == "1":
            return e.n("n"), e.n("drop")
    return s.n("tl_n"), s.n("tl_drop")


def timeline_at(entries, up_ms):
    """(screen, gesture) of the last entries at or before `up_ms`: where the user was when something was written."""
    view = gesture = None
    for at, code in entries:
        if at > up_ms:
            break
        if code.startswith("g."):
            gesture = entry_label(code)
        else:
            view = entry_label(code)
    return view, gesture


def reminder_rows(sessions):
    """One dict per `k=rem` line: the planned time, the time the alert was shown (the session's start plus `shown_up`),
    the difference the device logged (`off_ms`) and the one the clocks give. No `k=rem` line gives no row at all."""
    rows = []
    for s in sessions:
        for e in s.kind("rem"):
            plan, shown_up = e.n("plan"), e.n("shown_up")
            shown = (
                None
                if s.start is None or shown_up is None
                else s.start + shown_up / 1000
            )
            rows.append(
                {
                    "session": s,
                    "rec": e,
                    "plan": plan,
                    "shown": shown,
                    "off_ms": e.n("off_ms"),
                    "clock_ms": (
                        None
                        if plan is None or shown is None
                        else round((shown - plan) * 1000)
                    ),
                    "woke": e.fields.get("woke", "na"),
                    "outcome": e.fields.get("outcome", "na"),
                }
            )
    return rows


def join_words(text):
    """`0:8000:none_found;1:12:timeout` -> ['net 0: 8 s none_found', 'net 1: 0.012 s timeout']; `-` -> []."""
    out = []
    for item in filter(None, (text or "").split(";")):
        if ":" not in item:
            continue
        idx, _, rest = item.partition(":")
        ms, _, word = rest.partition(":")
        out.append(
            f"net {idx}: {fn(num(ms) / 1000, 3) if num(ms) is not None else 'na'} s {word or 'na'}"
        )
    return out


def hotspot_rows(sessions):
    return [(s, e) for s in sessions for e in s.kind("hot")]


def heap_series(s):
    """The `k=hp` lines (`fl=4`) and `k=poll` lines (`fl=5`) of a session in time order."""
    return sorted(s.kind("hp") + s.kind("poll"), key=lambda e: e.n("up") or 0)


def marker_rows(sessions):
    """(session, `k=mark` line, screen, gesture) with the screen and the press the timeline had when it was written."""
    rows = []
    for s in sessions:
        entries, _ = timeline(s)
        for e in s.kind("mark"):
            view, gesture = timeline_at(entries, e.n("up") or 0)
            rows.append((s, e, view, gesture))
    return rows


def stack_low_rows(sessions):
    return [(s, e) for s in sessions for e in s.kind("stk")]


def v4_present(sessions):
    return any(
        s.n("fl") == 4 or any(e.fields.get("k") in V4_KINDS for e in s.events)
        for s in sessions
    )


def sec_timeline(sessions):
    out, shown = [], 0
    for s in sessions:
        entries, bad = timeline(s)
        kept, dropped = timeline_end(s)
        if not entries and not kept and not dropped:
            continue
        shown += 1
        note = f"{len(entries)} entries read"
        if kept is not None and kept != len(entries):
            note += f" of {kept} kept (a line is missing or unreadable)"
        if dropped:
            note += f", {dropped} dropped beyond the cap"
        if bad:
            note += f", {bad} unreadable"
        body = " · ".join(f"{fn(at / 1000)} {entry_label(c)}" for at, c in entries)
        out.append(f"- **{s.label()}** ({note}), seconds on the log clock: {body}")
    return out + [""] if shown else ["none", ""]


def sec_reminder_table(sessions):
    rows = reminder_rows(sessions)
    if not rows:
        return ["none", ""]
    table = [
        (
            r["session"].label(),
            r["woke"],
            fmt_utc(r["plan"]),
            fmt_utc(r["shown"]),
            fn(r["off_ms"]),
            fn(r["clock_ms"]),
            r["outcome"],
        )
        for r in rows
    ]
    out = md_table(
        [
            "session",
            "woke",
            "planned",
            "shown",
            "difference (`off_ms`)",
            "shown - planned from the clocks (ms)",
            "outcome",
        ],
        table,
    )
    offs = [r["off_ms"] for r in rows if r["off_ms"] is not None]
    out.append(
        f"{len(rows)} reminder(s), {len(offs)} with a planned time (an alert shown while awake has `plan=na`, `off_ms=na`)"
        + (f"; `off_ms` min {fn(min(offs))}, max {fn(max(offs))} ms" if offs else "")
        + ". The clocks have the resolution of the session line's `utc` (one second), `off_ms` is the device's own."
    )
    return out + [""]


def sec_fallback(sessions):
    rows = hotspot_rows(sessions)
    if not rows:
        return ["none", ""]
    out = md_table(
        ["session", "up s", "why", "saved networks", "joins tried"],
        [
            (
                s.label(),
                fn((e.n("up") or 0) / 1000, 2),
                e.fields.get("why", "na"),
                fn(e.n("nets")),
                "; ".join(join_words(e.fields.get("j"))) or "none",
            )
            for s, e in rows
        ],
    )
    out += md_table(
        ["reason", "n"],
        sorted(Counter(e.fields.get("why", "na") for _, e in rows).items()),
    )
    return out


def sec_heap_over_time(sessions):
    rows = []
    for s in sessions:
        ev = heap_series(s)
        free = [e.n("free") for e in ev if e.n("free") is not None]
        if not free:
            continue
        low = [e.n("min") for e in ev if e.n("min") is not None]
        rows.append(
            (
                s.label(),
                len(ev),
                f"{fn((ev[0].n('up') or 0) / 1000)} to {fn((ev[-1].n('up') or 0) / 1000)}",
                min(free),
                percentile(free, 50),
                max(free),
                free[-1] - free[0],
                min(low) if low else "na",
                sparkline(free),
            )
        )
    if not rows:
        return ["none", ""]
    return [
        "Periodic heap lines (`k=hp` of `fl=4` every 30 s, `k=poll` of `fl=5` every awake poll interval, while awake; internal heap in bytes, `min` the allocator's lowest ever), per session:",
        "",
    ] + md_table(
        [
            "session",
            "lines",
            "up s",
            "free min",
            "free p50",
            "free max",
            "last - first",
            "lowest `min`",
            "free over time",
        ],
        rows,
    )


def sec_markers(sessions):
    rows = marker_rows(sessions)
    if not rows:
        return ["none", ""]
    return md_table(
        ["session", "marker", "when", "up s", "screen then", "last press then"],
        [
            (
                s.label(),
                e.n("n"),
                s.when(e),
                fn((e.n("up") or 0) / 1000, 2),
                view or "na",
                gesture or "na",
            )
            for s, e, view, gesture in rows
        ],
    )


def sec_stack_lows(sessions):
    rows = stack_low_rows(sessions)
    if not rows:
        return ["none", ""]
    out = md_table(
        ["session", "up s", "thread", "free B", "event", "screen"],
        [
            (
                s.label(),
                fn((e.n("up") or 0) / 1000, 2),
                e.fields.get("thr", "na"),
                e.n("free"),
                e.fields.get("ev", "na"),
                e.fields.get("v", "na"),
            )
            for s, e in rows
        ],
    )
    low = min(
        (e for _, e in rows if e.n("free") is not None),
        key=lambda e: e.n("free"),
        default=None,
    )
    if low is not None:
        out.append(f"Lowest: {low.n('free')} B ({low.where()}).")
        out.append("")
    return out


def sec_pm(sessions):
    rows = [(s, e) for s in sessions for e in s.kind("pm")]
    if not rows:
        return ["none", ""]
    keys = ("mhz", "max", "min", "ls", "cpu", "apb", "nols")
    out = md_table(
        ["session"] + list(keys),
        [(s.label(),) + tuple(e.fields.get(k, "na") for k in keys) for s, e in rows],
    )
    if len({tuple(e.fields.get(k) for k in keys) for _, e in rows}) > 1:
        out.append(
            "The sessions' first frames differ: the registry values `cpu_mhz.first_frame`, `pm_locks.first_frame` and `ls` read the first line only."
        )
        out.append("")
    return out


def sec_hw(sessions):
    rows = [(s, e) for s in sessions for e in s.kind("hw")]
    if not rows:
        return ["none", ""]
    keys = ("codec", "rf_full", "rf_part", "rf_fast", "tls")

    def cell(e, k):
        if k + "_n" not in e.fields:
            return "-"
        return f"{e.fields['tls_b' if k == 'tls' else k + '_ms']} x{e.fields[k + '_n']}"

    out = md_table(
        [
            "session",
            "codec start ms",
            "full ms",
            "partial ms",
            "fast ms",
            "TLS client B",
        ],
        [(s.label(),) + tuple(cell(e, k) for k in keys) for s, e in rows],
    )
    out += [
        "The slowest of each in the session and how many were taken (`xN`); the registry values read the largest over the run. "
        "The TLS figure includes what other threads allocated while the connection was made.",
        "",
    ]
    return out


def sec_v4(sessions):
    parts = [
        ("Timeline per session", sec_timeline),
        ("Reminders (planned, shown, difference)", sec_reminder_table),
        ("Hotspot fallback reasons", sec_fallback),
        ("Heap over time", sec_heap_over_time),
        ("Markers", sec_markers),
        ("Stack lows", sec_stack_lows),
        ("CPU clock and power-management locks at the first frame", sec_pm),
        (
            "Hardware times (codec start, panel refresh per mode, TLS client heap)",
            sec_hw,
        ),
    ]
    out = []
    for title, fnc in parts:
        out += [f"### {title}", ""] + fnc(sessions)
    return out


# ---------------------------------------------------------------- field log v5

V5_KINDS = ("q", "alm", "off", "date")  # the `k=` of the lines `fl=5` added (`poll` and the attempt lines are older kinds)
DRIFT_NOISE_MS = 1000  # the clock chip counts whole seconds: under one second the drift is truncation
MEMO_ROWS = 40
TABLE_ROWS = 48  # a table of timer wakes or stretches over several days is thinned (the first and the last row stay)
FAIL_CL = ("transient", "incomplete", "memo", "schema", "service", "cancelled", "ended", "commit")


def v5_present(sessions):
    return any(
        s.n("fl") == 5
        or any(
            e.fields.get("k") in V5_KINDS
            or (e.fields.get("k") in ("tx", "org") and "cl" in e.fields)
            for e in s.events
        )
        for s in sessions
    )


def ordered(sessions, kind, keep=lambda e: True):
    """(session, event) of one `k=` in log order: session by session, each by its own clock."""
    return [
        (s, e)
        for s in sessions
        for e in sorted(s.kind(kind), key=lambda e: (e.n("up") or 0, e.lineno))
        if keep(e)
    ]


def attempt_lines(sessions, kind):
    """The attempt lines of `fl=5` (`cl=` present); the platform's wire line (`bytes ms class` / `round ms class ti to`) has
    none and stays the source of the sizes and tokens: the two are never counted together."""
    return ordered(sessions, kind, lambda e: "cl" in e.fields)


def wire_lines(sessions, kind):
    return [e for s in sessions for e in s.kind(kind) if "cl" not in e.fields]


def outcome_word(e):
    """`text`, or for a failure `transient:503/answered`: the class with the status, the net kind and the reach."""
    f = e.fields
    cl = f.get("cl", "na")
    if cl not in FAIL_CL:
        return cl
    detail = [
        f[k] for k in ("st", "nk", "rc") if f.get(k) not in (None, "na") and f[k] != "0"
    ]
    if f.get("st") == "0":
        detail.insert(0, "no answer")
    return cl + (":" + "/".join(detail) if detail else "")


def attempt_rows(sessions):
    """One row per (step, memo) with an attempt line, memos with a failed attempt first; plus the lines that name no memo."""
    memos, loose = {}, []
    for step in ("tx", "org"):
        for s, e in attempt_lines(sessions, step):
            m = e.fields.get("m", "na")
            if m == "na":
                loose.append((step, s, e))
                continue
            memos.setdefault((step, m), []).append((s, e))
    rows = []
    for (step, m), items in memos.items():
        failed = sum(1 for _, e in items if e.fields.get("cl") in FAIL_CL)
        ms = sum(e.n("ms") or 0 for _, e in items)
        titles = [e.fields["ttl"].strip('"') for _, e in items if e.fields.get("ttl", '""') != '""']
        rows.append(
            (
                failed,
                step,
                m,
                titles[-1] if titles else "",
                len(items),
                " > ".join(outcome_word(e) for _, e in items),
                ", ".join(sorted({fn(s.boot) for s, _ in items}, key=num)),
                ms,
                items[0][1].where(),
            )
        )
    rows.sort(key=lambda r: (-(r[0] > 0), r[1], num(r[2]) if num(r[2]) is not None else 0))
    return rows, loose


def sec_attempts(sessions):
    out = []
    for step, label in (("tx", "Transcription"), ("org", "Organising")):
        att = attempt_lines(sessions, step)
        wire = wire_lines(sessions, step)
        counts = Counter(e.fields.get("cl", "na") for _, e in att)
        out.append(
            f"- {label}: {len(att)} attempt line(s) {dict(sorted(counts.items())) or ''}; the platform's wire lines ({len(wire)}) carry the "
            "bytes and tokens and are counted in the transcription table only"
        )
    out += [""]
    rows, loose = attempt_rows(sessions)
    if not rows and not loose:
        return out + ["none", ""]
    shown, cut = rows[:MEMO_ROWS], max(0, len(rows) - MEMO_ROWS)
    head = ["step", "memo", "title (`ttl`, content builds)", "attempts", "outcomes in order", "boots", "ms", "first line"]
    titled = any(r[3] for r in rows)
    out += md_table(
        [h for i, h in enumerate(head) if titled or i != 2],
        [tuple(c for i, c in enumerate(r[1:]) if titled or i != 2) for r in shown],
    )
    if cut:
        out += [f"({cut} more memos, all with clean attempts, not shown)", ""]
    for step, s, e in loose:
        out.append(
            f"- `{step}` attempt line with no memo (`m=na`): {outcome_word(e)} at {s.when(e)} ({e.where()})"
        )
    return out + ([""] if loose else [])


def queue_paths(sessions):
    """(step, memo) -> [(session, event)] of the `k=q` lines in log order."""
    paths = {}
    for s, e in ordered(sessions, "q"):
        paths.setdefault((e.fields.get("s", "na"), e.fields.get("m", "na")), []).append(
            (s, e)
        )
    return paths


def sec_queue(sessions):
    paths = queue_paths(sessions)
    if not paths:
        return ["none", ""]
    totals = Counter(e.fields.get("ev", "na") for items in paths.values() for _, e in items)
    out = [
        f"{sum(totals.values())} queue change(s) of {len(paths)} (step, memo) pair(s): "
        + ", ".join(f"{k} {v}" for k, v in sorted(totals.items())),
        "",
    ]
    groups = {}
    for (step, memo), items in paths.items():
        word = " > ".join(e.fields.get("ev", "na") for _, e in items)
        groups.setdefault((step, word), []).append((memo, items))
    rows = []
    for (step, word), members in sorted(groups.items()):
        last = word.rsplit(" > ", 1)[-1]
        end = "" if last in ("done", "failed", "aside") else "**open at the end**"
        memos = [m for m, _ in members]
        shown = ", ".join(memos[:6]) + (f", ... ({len(memos)})" if len(memos) > 6 else "")
        rows.append((step, word, len(members), shown, members[0][1][0][1].where(), end))
    out += md_table(["step", "path of one memo", "memos", "which", "first line", ""], rows)
    return out


def alarm_rows(sessions):
    """One row per planned moment: when it was first planned, whether a `fired` or a `missed` line names it. The `for=none`
    lines clear the chip and are counted apart."""
    by_for, cleared = {}, 0
    for s, e in ordered(sessions, "alm"):
        moment, ev = num(e.fields.get("for")), e.fields.get("ev", "na")
        if moment is None:
            cleared += ev == "planned"
            continue
        row = by_for.setdefault(moment, {"planned": [], "fired": [], "missed": []})
        row.setdefault(ev, []).append((s, e))
    return by_for, cleared


def sec_alarms(sessions):
    by_for, cleared = alarm_rows(sessions)
    lines = ordered(sessions, "alm")
    if not lines:
        return ["none", ""]
    c = Counter(e.fields.get("ev", "na") for _, e in lines)
    out = [
        f"{len(lines)} `alm` line(s): planned {c['planned']} ({cleared} of them clear the chip), fired {c['fired']}, missed {c['missed']}.",
        "",
    ]
    rows = []
    for moment, row in sorted(by_for.items()):
        fired, missed, planned = row["fired"], row["missed"], row["planned"]
        late = [num(e.fields.get("at")) for _, e in fired + missed]
        late = [a - moment for a in late if a is not None]
        state = "fired" if fired else "**missed**" if missed else "open"
        rows.append(
            (
                fmt_utc(moment),
                len(planned),
                state,
                (fired or missed)[0][0].label() if (fired or missed) else "",
                fn(late[0]) if late else "na",
                (fired or missed or planned)[0][1].where(),
            )
        )
    out += md_table(
        ["reminder moment", "planned lines", "state", "session", "seconds after the moment", "line"],
        rows,
    )
    unc = [s for s in sessions if s.s("uncov") == "1"]
    out.append(
        f"Timer wakes that found a reminder uncovered (`uncov=1`: due more than 60 s ago, no alarm wake took it): {len(unc)}"
        + (" (" + ", ".join(f"boot {fn(s.boot)}" for s in unc) + ")" if unc else "")
        + "."
    )
    return out + [""]


def sec_offline(sessions):
    lines = ordered(sessions, "off")
    if not lines:
        return ["none", ""]
    by_why = {}
    for s, e in lines:
        by_why.setdefault(e.fields.get("why", "na"), []).append((s, e))
    return md_table(
        ["why it stayed offline", "n", "boots", "first line"],
        [
            (
                why,
                len(items),
                ", ".join(sorted({fn(s.boot) for s, _ in items}, key=num)),
                items[0][1].where(),
            )
            for why, items in sorted(by_why.items(), key=lambda kv: -len(kv[1]))
        ],
    )


def sec_dates(sessions):
    lines = ordered(sessions, "date")
    if not lines:
        return ["none", ""]
    by_kind = {}
    for s, e in lines:
        by_kind.setdefault(e.fields.get("kind", "na"), []).append(e)
    return md_table(
        ["kind", "n", "days from the recording (`off`)", "small hours (`sh`)", "question (`q`)"],
        [
            (
                kind,
                len(evs),
                ", ".join(sorted({e.fields.get("off", "na") for e in evs}, key=lambda v: (num(v) is None, num(v) or 0))),
                sum(e.fields.get("sh") == "1" for e in evs) if any("sh" in e.fields for e in evs) else "-",
                sum(e.fields.get("q") == "1" for e in evs) if any("q" in e.fields for e in evs) else "-",
            )
            for kind, evs in sorted(by_kind.items())
        ],
    )


def stack_pairs(text):
    """`app:1500/ui:2048` -> {thread: free}; `na` or garbage -> {}."""
    pairs = {}
    for part in (text or "").split("/"):
        thread, _, free = part.partition(":")
        if thread and num(free) is not None:
            pairs[thread] = num(free)
    return pairs


def sec_polls(sessions):
    rows, lows = [], {}
    for s in sessions:
        polls = ordered([s], "poll")
        if not polls:
            continue
        mv = [e.n("mv") for _, e in polls if e.n("mv") is not None]
        free = [e.n("free") for _, e in polls if e.n("free") is not None]
        low = [e.n("min") for _, e in polls if e.n("min") is not None]
        mhz = sorted({e.fields.get("mhz", "na") for _, e in polls})
        for _, e in polls:
            for thread, v in stack_pairs(e.fields.get("st")).items():
                if thread not in lows or v < lows[thread][0]:
                    lows[thread] = (v, e)
        counted = s.n("poll_n")
        rows.append(
            (
                s.label(),
                len(polls),
                "na" if counted is None else counted,
                min(free) if free else "na",
                min(low) if low else "na",
                f"{mv[0]} to {mv[-1]} (min {min(mv)})" if mv else "na",
                "/".join(mhz),
            )
        )
    if not rows:
        return ["none", ""]
    out = md_table(
        ["session", "poll lines", "`poll_n`", "free min", "lowest `min`", "mV first to last", "MHz seen"],
        rows,
    )
    out.append(
        "`mv` is one sample taken while the device works (12 to 14 mV under the resting cell); the sleeping figures are the timer lines'."
    )
    out.append("")
    out += md_table(
        ["thread", "lowest free stack seen by a poll (B)", "line"],
        [(t, v, e.where()) for t, (v, e) in sorted(lows.items(), key=lambda kv: kv[1][0])],
    ) if lows else []
    return out


def gaps(sessions):
    """(previous, next) sessions with both clocks known: the stretch between one end and the next start."""
    timed = [s for s in sessions if s.utc is not None and s.start is not None]
    return list(zip(timed, timed[1:]))


def is_night(middle):
    hour = datetime.fromtimestamp(middle, timezone.utc).hour
    return hour >= NIGHT_HOURS[0] or hour < NIGHT_HOURS[1]


def sec_day_night(sessions):
    rows = []
    for a, b in gaps(sessions):
        hours = (b.start - a.utc) / 3600
        v0, v1 = a.n("vbat_end"), b.n("vbat_start")
        if hours < 1 or v0 is None or v1 is None:
            continue
        between = [s for s in sessions if a.utc <= (s.utc or 0) <= b.start and s is not a and s is not b]
        timers = sum(s.wake == "timer" for s in between)
        rows.append(
            (
                fmt_utc(a.utc),
                fn(hours, 1),
                "night" if is_night((a.utc + b.start) / 2) else "day",
                v0,
                v1,
                f"{v1 - v0:+d}",
                f"{(v1 - v0) / hours:+.1f}",
                f"{b.label()}" + (f" (after {timers} timer wake(s))" if timers else ""),
            )
        )
    awake = []
    for s in sessions:
        polls = [e.n("mv") for _, e in ordered([s], "poll") if e.n("mv") is not None]
        if len(polls) >= 3 and s.awake_ms:
            awake.append((s.label(), len(polls), polls[0], polls[-1], f"{polls[-1] - polls[0]:+d}", fn(s.awake_ms / 1000, 0)))
    nights, _ = night_runs(sessions)
    out = [
        f"**Nights from the timer wakes**: the runs of timer wakes in a row between {NIGHT_HOURS[0]}:00 and {NIGHT_HOURS[1]}:00 "
        "**UTC** (the log has no time zone), from the end of the first to the start of the last, with the cell at rest at both ends "
        "(an upper bound: the field build keeps the RTC memory powered).",
        "",
    ]
    if nights:
        shown = [
            (
                f"night of {fmt_utc(night * 86400 - NIGHT_SHIFT_S)[:10]}",
                fmt_utc(chain[0].utc),
                fmt_utc(chain[-1].start),
                fn(hours, 1),
                len(chain),
                v0,
                v1,
                f"{v1 - v0:+d}",
                f"{(v1 - v0) / hours:+.1f}",
            )
            for (chain, v0, v1, hours), night in nights
        ]
        shown, cut = thin(shown, TABLE_ROWS)
        out += md_table(["night", "from (UTC)", "to (UTC)", "hours", "timer wakes", "mV first", "mV last", "change", "mV/h"], shown)
        out += [f"({cut} more nights not shown)", ""] if cut else []
    else:
        out += [
            f"No night in the log: a night needs two timer wakes in a row between {NIGHT_HOURS[0]}:00 and {NIGHT_HOURS[1]}:00 UTC "
            "(none in the log, or a session of another kind between them).",
            "",
        ]
    out += [
        f"Stretches of one hour or more between a session's end and the next start, with the cell at the end of the one and the start of the "
        f"other (the timer wakes in between are inside the stretch; their own points are in the Battery section). *Night* = the middle of the "
        f"stretch falls between {NIGHT_HOURS[0]}:00 and {NIGHT_HOURS[1]}:00 **UTC** (the log has no time zone).",
        "",
    ]
    if rows:
        shown, cut = thin(rows, TABLE_ROWS)
        out += md_table(
            ["from (UTC)", "hours", "day or night", "mV before", "mV after", "change", "mV/h", "next session"],
            shown,
        )
        out += [f"({cut} more stretches not shown)", ""] if cut else []
    else:
        out += ["none", ""]
    if awake:
        out += ["Awake sessions with three polls or more, `mv` of the first and the last poll (taken under load):", ""]
        out += md_table(["session", "polls", "first mV", "last mV", "change", "awake s"], awake)
    rest = [(s, e) for s in sessions for e in s.kind("bat") if e.fields.get("what") == "rest" and e.n("mv") is not None]
    if rest:
        out.append(f"`bat what=rest` points (the cell at rest, the level the screen shows): {len(rest)}, {min(e.n('mv') for _, e in rest)} to {max(e.n('mv') for _, e in rest)} mV.")
        out.append("")
    return out


def drift_rows(sessions):
    return [s for s in sessions if s.wake == "timer" and "drift" in s.f]


def sec_drift(sessions):
    rows = drift_rows(sessions)
    if not rows:
        return ["none", ""]
    table, values = [], []
    for s in rows:
        d = s.n("drift")
        values.append(d)
        word = "na" if d is None else "noise (under 1 s)" if abs(d) < DRIFT_NOISE_MS else "**drift**"
        table.append((s.label(), fn(d), word, s.s("alm") or "na", fmt_utc(s.n("for")) if s.n("for") is not None else s.s("for") or "na", "yes" if s.s("uncov") == "1" else ""))
    shown, cut = thin(table, TABLE_ROWS)
    out = md_table(["timer wake", "drift ms", "reading", "alarm armed (`alm`)", "alarm for", "uncovered reminder"], shown)
    out += [f"({cut} more timer wakes not shown)", ""] if cut else []
    known = [v for v in values if v is not None]
    big = [v for v in known if abs(v) >= DRIFT_NOISE_MS]
    out.append(
        f"{len(rows)} timer wake(s): {len(known)} with a drift, {len(rows) - len(known)} `na`, {len(big)} of one second or more"
        + (f"; largest {max(known, key=abs)} ms" if known else "")
        + ". `drift` is the clock chip's time (whole seconds) minus the system time kept over the sleep, so under one second is truncation."
    )
    steps = [
        (b.start - a.start, b.n("drift") - a.n("drift"))
        for a, b in zip(rows, rows[1:])
        if a.n("drift") is not None and b.n("drift") is not None and a.start is not None and b.start is not None and b.start > a.start
    ]
    if steps:
        secs = sum(d for d, _ in steps)
        out.append(
            f"Change of the drift between neighbouring timer wakes: {sum(v for _, v in steps):+d} ms over {fn(secs / 3600, 1)} h ({(sum(v for _, v in steps) / (secs / 3600)):+.0f} ms/h)."
        )
    return out + [""]


def parse_drops(text):
    """`tx:3;q:1` -> {kind: n}; nothing or garbage -> {}."""
    drops = {}
    for part in (text or "").split(";"):
        kind, _, n = part.partition(":")
        if kind and num(n) is not None:
            drops[kind] = num(n)
    return drops


def sec_room(sessions):
    rows = []
    for s in sessions:
        drops, flush = parse_drops(s.s("drop")), s.n("flush")
        if drops or flush:
            rows.append(
                (
                    s.label(),
                    "na" if flush is None else flush,
                    "; ".join(f"{k} {v}" for k, v in sorted(drops.items())) or "none",
                    s.n("fl_ev"),
                    s.n("fl_drop"),
                    s.n("fl_lost"),
                )
            )
    seen = [s for s in sessions if "flush" in s.f or "drop" in s.f]
    if not rows:
        return [
            f"Nothing dropped and nothing flushed ({len(seen)} session line(s) with `flush=`)." if seen else "none (the session lines carry no `flush=`)",
            "",
        ]
    return md_table(["session", "`flush` blocks", "dropped by kind (`drop`)", "`fl_ev`", "`fl_drop`", "`fl_lost`"], rows)


def sec_v5(sessions):
    parts = [
        ("Attempts per memo", sec_attempts),
        ("Queue history", sec_queue),
        ("Alarms: planned, fired, missed", sec_alarms),
        ("Why a trigger stayed offline", sec_offline),
        ("Date resolutions", sec_dates),
        ("Polls while awake", sec_polls),
        ("Battery over the day and the night", sec_day_night),
        ("The clock's drift at the timer wakes", sec_drift),
        ("The log's own room (flushed blocks, dropped lines)", sec_room),
    ]
    out = []
    for title, fnc in parts:
        out += [f"### {title}", ""] + fnc(sessions)
    return out


def v5_findings(F, sessions):
    ended = [e for step in ("tx", "org") for _, e in attempt_lines(sessions, step) if e.fields.get("cl") in ("ended", "commit")]
    F.add(
        "failed-request",
        f"{len(ended)} attempt line(s) of a thread that ended under a session (`cl=ended`) or a commit that was refused or late (`cl=commit`).",
        [quote(e) for e in ended],
    )
    by_for, _ = alarm_rows(sessions)
    missed = [row["missed"][0][1] for row in by_for.values() if row["missed"] and not row["fired"]]
    F.add(
        "other",
        f"{len(missed)} reminder(s) found missed without a tone (`k=alm,ev=missed`).",
        [quote(e) for e in missed],
    )
    unc = [s for s in sessions if s.s("uncov") == "1"]
    F.add(
        "other",
        f"{len(unc)} timer wake(s) found a reminder due more than 60 s ago that no alarm wake took (`uncov=1`).",
        [tline(s, ("drift", "alm", "for", "uncov")) for s in unc],
    )
    rows = drift_rows(sessions)
    big = [s for s in rows if s.n("drift") is not None and abs(s.n("drift")) >= DRIFT_NOISE_MS]
    F.add(
        "other",
        f"{len(big)} timer wake(s) with the chip's clock one second or more from the system time (`drift`, largest {max((abs(s.n('drift')) for s in big), default=0)} ms).",
        [tline(s, ("drift", "alm", "for")) for s in big],
    )
    if rows and all(s.n("drift") is None for s in rows):
        F.add(
            "other",
            f"`drift=na` at every one of {len(rows)} timer wake(s): the system time did not survive the sleep or was not read, so the clock check has no data.",
            [tline(s, ("drift",)) for s in rows],
        )
    dropped = [s for s in sessions if parse_drops(s.s("drop"))]
    F.add(
        "other",
        f"`drop=` in {len(dropped)} session line(s): "
        + ", ".join(f"{k} {v}" for k, v in sorted(sum_drops(dropped).items()))
        + " line(s) had no room.",
        [tline(s, ("drop", "flush", "fl_*")) for s in dropped],
    )


def sum_drops(sessions):
    total = Counter()
    for s in sessions:
        total.update(parse_drops(s.s("drop")))
    return total


# ---------------------------------------------------------------- findings


def tline(s, keys):
    return quote(s.t, keys) if s.t else None


def find_all(data, sessions, agg, timers):
    F = Findings()
    for c in data.crashes[:20]:
        f = c.rec.fields if c.rec else {}
        ev = [quote(c.rec) if c.rec else None, quote(c.crumbs) if c.crumbs else None]
        F.add(
            "crash",
            f"Crash block at the start of boot {f.get('boot', '?')}: reset reason {f.get('rst', '?')}, "
            f"task {f.get('task', 'na')}, core dump {f.get('dump', 'na')}.",
            ev,
        )
    bad = [s for s in sessions if s.s("rst") in BAD_RST]
    F.add(
        "crash",
        f"{len(bad)} start(s) came from a panic, watchdog or brownout reset ("
        + ", ".join(sorted({s.s("rst") for s in bad}))
        + ").",
        [tline(s, ("rst", "end", "heap*", "stk_*")) for s in bad],
    )
    un = [s for s in sessions if s.s("unexp") == "1"]
    F.add(
        "unexpected-wake",
        f"{len(un)} unexpected wake(s) (alarm wake with no armed alarm, or more than 120 s from it).",
        [tline(s, ("unexp", "alarm_*")) for s in un],
    )
    heap_findings(F, sessions)
    thr = defaultdict(list)
    for s in sessions:
        for e in s.kind("thr"):
            if e.fields.get("what") == "heap" and s.n("heapmin") is not None:
                continue
            thr[(e.fields.get("what", "?"), e.fields.get("name", "?"))].append(e)
    for (what, name), evs in sorted(thr.items()):
        e = evs[0]
        F.add(
            "thr",
            f"Threshold crossing {what} `{name}`: {len(evs)} event(s), first v={e.fields.get('v')} against limit "
            f"{e.fields.get('limit')}.",
            [quote(x) for x in evs],
        )
    ref = [
        s
        for s in sessions
        if (s.n("refused") or 0) > 0
        or (s.n("restarts") or 0) > 0
        or s.s("end") == "none"
    ]
    ev = [quote(e) for s in sessions for e in s.kind("refuse")]
    F.add(
        "refused-sleep",
        f"{sum(s.n('refused') or 0 for s in ref)} refused sleep(s), {sum(s.n('restarts') or 0 for s in ref)} restart(s) "
        f"after refusals, {sum(1 for s in ref if s.s('end') == 'none')} session(s) ended with no sleep sequence, in {len(ref)} session(s).",
        [tline(s, ("refused", "restarts", "end", "sw_ms")) for s in ref] + ev,
    )
    failed_findings(F, sessions)
    split = first_vs_later(sessions)
    for name, a in sorted(agg.items(), key=lambda kv: -(render_verdict(kv[1])[0] or 0)):
        mean, med, word = render_verdict(a, name, split.get(name))
        if word:
            limit = first_limit(name) if split.get(name) else P_RENDER_US
            over = [s for s, _, m, _ in a["per"] if m > limit]
            F.add(
                "slow-screen",
                f"Screen `{name}` is over its render limit ({word.replace('**', '').strip()}): mean {fn(mean, 0)} us over {a['frames']} frame(s), "
                f"median of the per-session maximum {fn(med)} us; the largest frame was {a['rmax']} us; "
                f"{len(over)} session(s) had a frame over the limit.",
                [tline(s, ("v_" + name,)) for s in over],
            )
    margin_findings(F, sessions)
    long_ = [
        s
        for s in sessions
        if s.awake_ms is not None and s.awake_ms / 1000 > LONG_AWAKE_S
    ]
    F.add(
        "long-awake",
        f"{len(long_)} session(s) awake for more than {LONG_AWAKE_S // 60} minutes (longest "
        f"{fn(max((s.awake_ms for s in long_), default=0) / 1000, 0)} s).",
        [tline(s, ("rec_s", "play_s", "web_*", "radio_s", "end")) for s in long_],
    )
    for t, items in sorted(warn_groups(sessions).items(), key=lambda kv: -len(kv[1])):
        evid = [quote(items[0][1])] + ([quote(items[-1][1])] if len(items) > 1 else [])
        F.add(
            "warning",
            f"{len(items)} warning(s) from `{t}`, first {items[0][0].when(items[0][1])}, last {items[-1][0].when(items[-1][1])}.",
            evid,
        )
    card_findings(F, sessions)
    other_findings(F, data, sessions, timers)
    v5_findings(F, sessions)
    return F


def failed_findings(F, sessions):
    spec = [
        ("radio", "fail", "radio_fail", "Radio session"),
        ("tx", "class", "tx_fail", "Transcription request"),
        ("org", "class", "org_fail", "Organising round"),
    ]
    for kind, key, counter, label in spec:
        evs = [
            e
            for s in sessions
            for e in s.kind(kind)
            if e.fields.get(key, "ok")
            not in ("ok", "na", "text", "no-speech", "answer")
        ]
        total = sum(s.n(counter) or 0 for s in sessions)
        if evs:
            cls = ", ".join(
                f"{k} x{v}"
                for k, v in sorted(Counter(e.fields[key] for e in evs).items())
            )
            F.add(
                "failed-request",
                f"{len(evs)} failed {label.lower()}(s): {cls}.",
                [quote(e) for e in evs],
            )
        elif total:
            F.add(
                "failed-request",
                f"`{counter}` counts {total} failure(s) but no failing `k={kind}` event was kept.",
                [tline(s, (counter,)) for s in sessions if s.n(counter)],
            )


def heap_findings(F, sessions):
    g = heap_groups(sessions)
    floor, below = g["floor"], g["below"]
    keys = ("heap*",) + HEAP_CONTEXT
    if below:
        lowest = below[0].n("heapmin")
        where = (
            f"more than {HEAP_BAND_B} B below the radio floor {floor} B (shared by {len(g['at'])} session(s))"
            if floor is not None
            else "under the limit (no radio floor: no value is shared by two sessions)"
        )
        F.add(
            "heap",
            f"Internal heap low-water fell to {lowest} B ({'UNDER' if lowest < HEAP_LIMIT_B else 'above'} the "
            f"{HEAP_LIMIT_B} B limit) in {len(below)} session(s), {where}; what each session did is in the quoted `web_*`, "
            "`rec_s`, `tx_n`, `org_n` and `req` fields.",
            [tline(s, keys) for s in below],
        )
    rest = [s for s in g["at"] + g["near"] if s.n("heapmin") < HEAP_LIMIT_B]
    rest.sort(key=lambda s: s.n("heapmin"))
    if rest:
        F.add(
            "low-margin",
            f"{len(rest)} session(s) have a heap low-water under {HEAP_LIMIT_B} B but not below the radio floor "
            f"(lowest {rest[0].n('heapmin')} B, highest {rest[-1].n('heapmin')} B; {len(g['at'])} of them at the floor "
            f"{floor if floor is not None else 'na'} B): the floor itself is under the limit.",
            [tline(s, keys) for s in rest],
        )


def margin_findings(F, sessions):
    for th in THREADS:
        under = [
            s
            for s in sessions
            if s.n("stk_" + th) is not None and s.n("stk_" + th) < STACK_WARN_B
        ]
        if under:
            m = min(s.n("stk_" + th) for s in under)
            F.add(
                "low-margin",
                f"Thread `{th}` had only {m} B of stack free ("
                + (
                    "BELOW the 512 B limit"
                    if m < STACK_LIMIT_B
                    else "under the 1 KiB warning level"
                )
                + f") in {len(under)} session(s).",
                [tline(s, ("stk_" + th,)) for s in under],
            )


def card_findings(F, sessions):
    keys = ("rd_err", "wr_err", "io_err", "mount_fail")
    bad = [s for s in sessions if any((s.n(k) or 0) > 0 for k in keys)]
    tot = {k: sum(s.n(k) or 0 for s in bad) for k in keys}
    F.add(
        "card",
        "Card errors: "
        + ", ".join(f"{k} {v}" for k, v in tot.items() if v)
        + f" in {len(bad)} session(s).",
        [tline(s, keys) for s in bad],
    )
    ev = [(s, e) for s in sessions for e in s.kind("card")]
    F.add(
        "card",
        f"The card was lost or came back {len(ev)} time(s) (out {sum(1 for _, e in ev if e.fields.get('what') == 'out')}, "
        f"in {sum(1 for _, e in ev if e.fields.get('what') == 'in')}).",
        [quote(e) for _, e in ev],
    )


def other_findings(F, data, sessions, timers):
    for end in ("battery_low", "unsupported"):
        hit = [s for s in sessions if s.s("end") == end]
        F.add(
            "other",
            f"{len(hit)} session(s) ended with `end={end}`.",
            [tline(s, ("end", "vbat_*", "vmin")) for s in hit],
        )
    for key, what in (
        ("fl_drop", "event lines dropped by the logger"),
        ("fl_lost", "log blocks the logger could not keep"),
        ("warn_drop", "warnings dropped beyond the cap"),
        ("cap_over", "capture overruns"),
        ("under", "playback underruns"),
    ):
        hit = [s for s in sessions if (s.n(key) or 0) > 0]
        F.add(
            "other",
            f"`{key}` is above 0 ({sum(s.n(key) for s in hit)} in total): {what}.",
            [tline(s, (key,)) for s in hit],
        )
    pool = [
        s
        for s in sessions
        if (s.n("cap_n") or 0) > 0
        and s.n("pool_low") is not None
        and s.n("pool_low") < POOL_LOW_MIN
    ]
    F.add(
        "other",
        f"The capture pool fell under {POOL_LOW_MIN} free blocks of {POOL_SIZE} in {len(pool)} session(s) "
        f"(lowest {min((s.n('pool_low') for s in pool), default=0)}).",
        [tline(s, ("pool_low", "cap_*")) for s in pool],
    )
    off = [r for r in timers[0] if r[4]]
    F.add(
        "other",
        f"{len(off)} timer wake(s) more than {round(TIMER_OFF_FRAC * 100)} % off the armed period "
        f"({', '.join(f'{r[4]} {fn(r[2], 0)} s' for r in off)}).",
        [tline(r[1], ("rst", "end")) for r in off],
    )
    slow = [
        s for s in sessions if ((slash(s.f.get("stall"), 6) or [0] * 6)[5] or 0) > 0
    ]
    F.add(
        "other",
        f"{len(slow)} session(s) had card writes over 50 ms.",
        [tline(s, ("stall", "wr_max_ms")) for s in slow],
    )
    F.add(
        "other",
        f"{len(data.bad)} unreadable line(s) were skipped (torn or garbled).",
        [f"{w}: {text}" for w, _, text in data.bad],
    )


def render_findings(F):
    items = F.ranked()
    if not items:
        return ["none", ""]
    out = [
        "Severity order: crashes / watchdog / brownout, unexpected wakes, heap sessions below the radio floor, threshold events, refused sleeps, failed requests, "
        "slow screens, low heap/stack, long awake, warnings, card, others. Lines are quoted from the log; a long `T,` line is "
        "reduced to exact fragments joined with `[...]`.",
        "",
    ]
    for i, f in enumerate(items, 1):
        out += (
            [f"### {i}. [{f.category}] {f.text}", "", "```"] + f.evidence + ["```", ""]
        )
    return out


# ---------------------------------------------------------------- the value registry and assert mode

KINDS = (
    "time",
    "heap",
    "heapuse",
    "stack",
    "size",
    "awake",
    "none",
)  # tolerance kinds; none = must be equal; heapuse = bytes taken, which may grow by the heap tolerance
WAKES = ("power_on", "button_a", "timer", "alarm", "reset")
OPS = {
    "<": operator.lt,
    "<=": operator.le,
    "==": operator.eq,
    ">=": operator.ge,
    ">": operator.gt,
}
CHECK_KEYS = ("value", "op", "limit")  # the keys of a run file's [[check]] (plan 4.1)
PASS, FAIL, NO_DATA = "PASS", "FAIL", "FAIL no data"


class CheckError(Exception):
    """The run file or an option is refused before anything is evaluated or written."""


class Found:
    """What an extractor found: the number, the file and line of the record it came from (a min or max: the record
    that holds it; a sum or count: the first one that adds something), and how many records fed it. `file` is None for a count of nothing
    and for a supplied value."""

    def __init__(self, value, rec=None, n=1, file=None, line=None):
        self.value, self.n = value, n
        self.file, self.line = (
            (rec.src, rec.lineno) if rec is not None else (file, line)
        )

    def where(self):
        if self.file is None:
            return "-"
        return self.file if self.line is None else f"{self.file}:{self.line}"


class Value:
    """One registry entry. `extract(result)` returns a Found or None (no data); None for `extract` marks a value the
    caller supplies (`--extra`, e.g. `image_bytes` from the size record). `source` says in words which lines feed it."""

    def __init__(self, name, unit, kind, source, extract):
        assert kind in KINDS, kind
        self.name, self.unit, self.kind = name, unit, kind
        self.source, self.extract = source, extract


REGISTRY = {}  # name -> Value, in the order of registration (the order of values.json and of the README)


def register(name, unit, kind, source, extract):
    """Adds a value; a later feature's values (v4's) are one call each. A name is registered once."""
    if name in REGISTRY:
        raise ValueError(f"value {name} is registered twice")
    REGISTRY[name] = Value(name, unit, kind, source, extract)


def pick(cands, how):
    """[(number, rec)] -> Found: `min` / `max` keep the first record on a tie, `sum` the sum and the first record that
    adds something (the first one when none does)."""
    if not cands:
        return None
    if how == "sum":
        first = next((r for v, r in cands if v), cands[0][1])
        return Found(sum(v for v, _ in cands), first, len(cands))
    best = (min if how == "min" else max)(cands, key=lambda c: c[0])
    return Found(best[0], best[1], len(cands))


def from_t(key, how, wake=None, absolute=False):
    """The `T,` field `key` of every session (of one kind of wake) reduced by `how`; `na` lines do not count; `absolute`
    reduces the sizes of a signed field (early and late count alike)."""
    size = abs if absolute else (lambda v: v)

    def extract(res):
        return pick(
            [
                (size(s.n(key)), s.t)
                for s in res.sessions
                if s.t is not None and s.n(key) is not None and wake in (None, s.wake)
            ],
            how,
        )

    return extract


def from_events(kind, key, how, absolute=False):
    size = abs if absolute else (lambda v: v)

    def extract(res):
        return pick(
            [
                (size(e.n(key)), e)
                for s in res.sessions
                for e in s.kind(kind)
                if e.n(key) is not None
            ],
            how,
        )

    return extract


def wake_done(wake=None):
    """`done` of the session's `k=wake` event (the panel finished the first frame, log clock = since the reset)."""

    def extract(res):
        cands = []
        for s in res.sessions:
            for e in s.kind("wake")[:1]:
                if e.n("done") is not None and wake in (None, s.wake):
                    cands.append((e.n("done"), e))
        return pick(cands, "max")

    return extract


def heap_window(open_at, close_at, periodic=False):
    """The lowest internal heap of the `k=heap` steps from a step `open_at` to the next `close_at` (or the session's
    end), in time order; with `periodic` the `k=hp` lines (v4, every 30 s while awake) between the same two steps feed the
    window too. A step counts with its `free`; its `min` (the allocator's lowest ever) counts only where it fell
    below the step before it (a step or a periodic line) inside the window, so a low from before the window is not
    charged to it. A periodic line outside a window, or in a session with no `open_at` step, counts for nothing."""

    def extract(res):
        cands = []
        for s in res.sessions:
            inside, prev_low = False, None
            stream = sorted(
                s.kind("heap") + (s.kind("hp") + s.kind("poll") if periodic else []),
                key=lambda e: e.n("up") or 0,
            )
            for e in stream:
                at, low = e.fields.get("at"), e.n("min")
                entering = at == open_at and not inside
                inside = inside or entering
                if inside:
                    if e.n("free") is not None:
                        cands.append((e.n("free"), e))
                    if (
                        not entering
                        and low is not None
                        and prev_low is not None
                        and low < prev_low
                    ):
                        cands.append((low, e))
                    if at == close_at:
                        inside = False
                prev_low = low if low is not None else prev_low
        return pick(cands, "min")

    return extract


def tls_heap(res):
    """The heap one client took: `free` of the step before a `conn_open` step minus `free` of the step itself."""
    cands = []
    for s in res.sessions:
        steps = heap_steps(s)
        for before, e in zip(steps, steps[1:]):
            if e.fields.get("at") == "conn_open" and None not in (
                before.n("free"),
                e.n("free"),
            ):
                cands.append((before.n("free") - e.n("free"), e))
    return pick(cands, "max")


def crash_count(res):
    """`CRASH|` blocks read. Without a single FLD block the count is unknown, not zero (a TELEM-only read)."""
    if not res.data.blocks:
        return None
    crashes = res.data.crashes
    first = (crashes[0].rec or crashes[0].crumbs) if crashes else None
    return Found(len(crashes), first, len(crashes))


for _thread in THREADS:
    register(
        f"stk_{_thread}.min",
        "B",
        "stack",
        f"`T,` `stk_{_thread}`",
        from_t(f"stk_{_thread}", "min"),
    )
register(
    "heap_boot.min",
    "B",
    "heap",
    "`T,` `heap0` (internal heap at the start of the session)",
    from_t("heap0", "min"),
)
register("heapmin.min", "B", "heap", "`T,` `heapmin`", from_t("heapmin", "min"))
register(
    "heap_session.min",
    "B",
    "heap",
    "`heap` steps `sess_join` to `sess_end`",
    heap_window("sess_join", "sess_end"),
)
register(
    "heap_web.min",
    "B",
    "heap",
    "`heap` steps `web_open` to `web_close` and the periodic `hp` lines between them",
    heap_window("web_open", "web_close", periodic=True),
)
register(
    "tls_heap.max",
    "B",
    "heapuse",
    "`heap` step `conn_open` against the step before it",
    tls_heap,
)
register(
    "first_frame_ms.max", "ms", "time", "`wake` event `done`, every wake", wake_done()
)
register(
    "wake_to_home_ms.max",
    "ms",
    "time",
    "`wake` event `done`, `wake=button_a` only",
    wake_done("button_a"),
)
register(
    "join_ms.max",
    "ms",
    "time",
    "`radio` event `join_ms`",
    from_events("radio", "join_ms", "max"),
)
register(
    "alarm_off_s.max",
    "s",
    "time",
    "`T,` `alarm_off_s` (signed)",
    from_t("alarm_off_s", "max"),
)
register(
    "alarm_off_abs_s.max",
    "s",
    "time",
    "`T,` `alarm_off_s` as a size (an alarm wake early or late)",
    from_t("alarm_off_s", "max", absolute=True),
)
for _wake in WAKES:
    register(
        f"awake_ms.{_wake}.sum",
        "ms",
        "awake",
        f"`T,` `awake_ms` of `wake={_wake}`",
        from_t("awake_ms", "sum", _wake),
    )
register(
    "idle_to_sleep_ms.max",
    "ms",
    "awake",
    "`T,` `sw_ms` (sleep request to the end of the session)",
    from_t("sw_ms", "max"),
)
register(
    "crash.count", "count", "none", "`CRASH|` blocks (needs an FLD file)", crash_count
)
register(
    "refused.count", "count", "none", "`T,` `refused`, summed", from_t("refused", "sum")
)
register("unexp.count", "count", "none", "`T,` `unexp`, summed", from_t("unexp", "sum"))
register(
    "fld_lost.sum", "count", "none", "`T,` `fl_lost`, summed", from_t("fl_lost", "sum")
)
register(
    "image_bytes",
    "B",
    "size",
    "the size record of the run's commit (supplied with `--extra`)",
    None,
)


def first_pm(read):
    """`read(line)` of the first `k=pm` line in session order (the first session's first frame), a number or None.
    Not the first line that is readable: a later session's clock must not stand in for an unreadable one."""

    def extract(res):
        lines = [e for s in res.sessions for e in s.kind("pm")]
        if not lines:
            return None
        value = read(lines[0])
        return None if value is None else Found(value, lines[0], len(lines))

    return extract


def pm_locks_total(e):
    parts = [e.n(k) for k in ("cpu", "apb", "nols")]
    return None if None in parts else sum(parts)


# v4's values; `cpu=?` (a dump the platform could not read) is no data for the locks, not a zero
register(
    "alert_shown_off_ms.max",
    "ms",
    "time",
    "`rem` event `off_ms` (shown minus planned, signed; the first alert of an alarm wake)",
    from_events("rem", "off_ms", "max"),
)
register(
    "cpu_mhz.first_frame",
    "MHz",
    "none",
    "`pm` event `mhz`, the first line",
    first_pm(lambda e: e.n("mhz")),
)
register(
    "pm_locks.first_frame",
    "count",
    "none",
    "`pm` event `cpu` + `apb` + `nols`, the first line",
    first_pm(pm_locks_total),
)
for _lock in ("cpu", "apb", "nols"):
    register(
        f"pm_locks_{_lock}.first_frame",
        "count",
        "none",
        f"`pm` event `{_lock}`, the first line",
        first_pm(lambda e, k=_lock: e.n(k)),
    )
register(
    "ls",
    "flag",
    "none",
    "`pm` event `ls` (light sleep on), the first line",
    first_pm(lambda e: e.n("ls")),
)
register(
    "alert_shown_off_abs_ms.max",
    "ms",
    "time",
    "`rem` event `off_ms` as a size (an alert shown early or late; the first alert of an alarm wake)",
    from_events("rem", "off_ms", "max", absolute=True),
)
# the hardware line `k=hw`; the codec and the refreshes are times, the TLS client a use of heap
register(
    "codec_start_ms.max",
    "ms",
    "time",
    "`hw` event `codec_ms` (the slowest codec open of a session)",
    from_events("hw", "codec_ms", "max"),
)
for _mode, _key in (("full", "full"), ("partial", "part"), ("fast", "fast")):
    register(
        f"refresh_ms.{_mode}.max",
        "ms",
        "time",
        f"`hw` event `rf_{_key}_ms` (the slowest present, rail on to rail off, that used the {_mode} waveform)",
        from_events("hw", f"rf_{_key}_ms", "max"),
    )
register(
    "tls_client_b.max",
    "B",
    "heapuse",
    "`hw` event `tls_b` (internal heap a new HTTPS client took up to its first request)",
    from_events("hw", "tls_b", "max"),
)


# What `fl=5` counts. Each is no data (never 0) in a log that has no `fl=5` line, so an old log
# cannot pass a check on them.


def v5_count(pick_lines):
    """A count of the lines `pick_lines(sessions)` returns ([Rec]); `None` without a single `fl=5` session."""

    def extract(res):
        if not v5_present(res.sessions):
            return None
        lines = pick_lines(res.sessions)
        return Found(len(lines), lines[0] if lines else None, len(lines))

    return extract


def v5_sum(key, parse):
    """The sum over the session lines of `parse(value)` (`drop=` is a list, `flush=` a number); no data without `fl=5`."""

    def extract(res):
        rows = [(s, parse(s.s(key))) for s in res.sessions if s.n("fl") == 5]
        if not rows:
            return None
        hit = next((s.t for s, v in rows if v), rows[0][0].t)
        return Found(sum(v for _, v in rows), hit, len(rows))

    return extract


def alarms_found(ev):
    return v5_count(lambda ss: [e for _, e in ordered(ss, "alm") if e.fields.get("ev") == ev])


def drift_abs_max(res):
    cands = [(abs(s.n("drift")), s.t) for s in drift_rows(res.sessions) if s.n("drift") is not None]
    return pick(cands, "max")


register("alm_fired.count", "count", "none", "`alm` lines with `ev=fired`", alarms_found("fired"))
register("alm_missed.count", "count", "none", "`alm` lines with `ev=missed` (a reminder found late, no tone)", alarms_found("missed"))
register(
    "uncov.count",
    "count",
    "none",
    "timer-wake `T,` lines with `uncov=1` (a reminder due more than 60 s ago that no alarm wake took)",
    v5_count(lambda ss: [s.t for s in ss if s.s("uncov") == "1"]),
)
register(
    "clock_drift_abs_ms.max",
    "ms",
    "time",
    "timer-wake `T,` `drift` as a size (the chip's time minus the system time; under 1 000 ms is truncation)",
    drift_abs_max,
)
register(
    "tx_attempts.count",
    "count",
    "none",
    "`k=tx` attempt lines (`cl=` present; the platform's wire lines are not counted)",
    v5_count(lambda ss: [e for _, e in attempt_lines(ss, "tx")]),
)
register(
    "org_attempts.count",
    "count",
    "none",
    "`k=org` attempt lines (`cl=` present)",
    v5_count(lambda ss: [e for _, e in attempt_lines(ss, "org")]),
)
register(
    "fld_dropped.sum",
    "count",
    "none",
    "session line `drop=` (lines the log had no room for, all kinds)",
    v5_sum("drop", lambda v: sum(parse_drops(v).values())),
)
register(
    "fld_flush.sum",
    "count",
    "none",
    "session line `flush=` (blocks handed to the card before the session's end)",
    v5_sum("flush", lambda v: num(v) or 0),
)


# Which kinds of line a run wrote, the timer wakes, the cost of a poll and the build
# the image says it is. The counts are no data (never 0) in a log with no `fl=5` line, like the ones above.


def kind_count(kind, keep=lambda e: True):
    return v5_count(lambda ss: [e for _, e in ordered(ss, kind, keep)])


def timer_count(keep):
    return v5_count(lambda ss: [s.t for s in ss if s.wake == "timer" and keep(s)])


def build_mismatch(res):
    """The session and timer lines whose `build=` is not the id `--build-id` named (the short commit, `+dirty` included);
    no data without an id or without a single `build=`."""
    ident = getattr(res, "build_id", None)
    rows = [s for s in res.sessions if s.s("build") is not None]
    if not ident or not rows:
        return None
    bad = [s for s in rows if s.s("build") != ident]
    return Found(len(bad), (bad or rows)[0].t, len(rows))


register("q_lines.count", "count", "none", "`k=q` queue lines", kind_count("q"))
register("alm_planned.count", "count", "none", "`alm` lines with `ev=planned`", alarms_found("planned"))
register("off_lines.count", "count", "none", "`k=off` lines (a trigger that did not go online, `nothing` included)", kind_count("off"))
register("date_lines.count", "count", "none", "`k=date` lines (an item's date resolution)", kind_count("date"))
register("poll_lines.count", "count", "none", "`k=poll` lines", kind_count("poll"))
register("poll_us.max", "us", "time", "`poll` `us` (what the `app` thread spent taking the reading: battery sample and stack marks)", from_events("poll", "us", "max"))
register("timer_wakes.count", "count", "none", "`T,` lines of `wake=timer`", timer_count(lambda s: True))
register("timer_drift.count", "count", "none", "timer-wake `T,` lines with a number in `drift`", timer_count(lambda s: s.n("drift") is not None))
register("timer_alm.count", "count", "none", "timer-wake `T,` lines with `alm`", timer_count(lambda s: s.s("alm") is not None))
register("awake_ms.timer.max", "ms", "awake", "`T,` `awake_ms` of `wake=timer`, the longest", from_t("awake_ms", "max", "timer"))
register("build_mismatch.count", "count", "none", "`T,` lines whose `build=` is not the `--build-id` (the commit the harness flashed)", build_mismatch)


# What the workbench's walk, the summary's scroll and the player leave in the
# log. A scroll step is a partial frame of `Workbench`, so the frames of that screen count the steps.


def from_t_zero(key):
    """The sum of the `T,` field `key` (a counter the line leaves out while it is 0); no data without a single `T,` line."""

    def extract(res):
        rows = [s for s in res.sessions if s.t is not None]
        if not rows:
            return None
        hit = next((s.t for s in rows if s.n(key)), rows[0].t)
        return Found(sum(s.n(key) or 0 for s in rows), hit, len(rows))

    return extract


def from_slash(key, index, size, how):
    """The `index`-th number of the `T,` field `key` (`a/b/c…`, `size` numbers) of every session, reduced by `how`."""

    def extract(res):
        cands = []
        for s in res.sessions:
            parts = slash(s.s(key), size) if s.t is not None else None
            if parts and parts[index] is not None:
                cands.append((parts[index], s.t))
        return pick(cands, how)

    return extract


def standby_gaps(res):
    """[(ms, `T,` line)]: for every `v.Standby` entry of a timeline that follows the workbench, the time since the last
    gesture before it (a Standby after another screen is not the scroll's concern, and a playback between the last press and
    the Standby would be counted as idle time)."""
    gaps = []
    for s in res.sessions:
        entries, _ = timeline(s)
        last = view = None
        for at, code in entries:
            if code.startswith("g."):
                last = at
            elif code == "v.Standby":
                if view == "v.Workbench" and last is not None:
                    gaps.append((at - last, s.t))
                view = code
            else:
                view = code
    return gaps


for _name in ("Workbench", "Event", "Dialog", "MemoDetail"):
    register(
        f"scr_{_name}.sum",
        "count",
        "none",
        f"`T,` `scr_{_name}` (times the screen came on show), summed",
        from_t(f"scr_{_name}", "sum"),
    )
register(
    "play_n.sum",
    "count",
    "none",
    "`T,` `play_n` (playbacks), summed",
    from_t("play_n", "sum"),
)
register(
    "toast_cannot_play.sum",
    "count",
    "none",
    "`T,` `toast_cannot_play`, summed (a counter the line leaves out while it is 0)",
    from_t_zero("toast_cannot_play"),
)
register(
    "bench_partial.max",
    "count",
    "none",
    "`T,` `v_Workbench` partial refreshes (the 7th number), largest over the sessions: the scroll's steps and the player's bar",
    from_slash("v_Workbench", 6, 7, "max"),
)
register(
    "bench_partial.sum",
    "count",
    "none",
    "`T,` `v_Workbench` partial refreshes, summed over the sessions",
    from_slash("v_Workbench", 6, 7, "sum"),
)
register(
    "bench_present_ms.max",
    "ms",
    "time",
    "`T,` `v_Workbench` slowest present (the 4th number, ms): a step's, or a press's, time to the panel",
    from_slash("v_Workbench", 3, 7, "max"),
)
for _key in ("a", "b"):
    register(
        f"press_{_key}_ms.max",
        "ms",
        "time",
        f"`T,` `g_rel_{_key}` slowest press to picture (the 3rd number, ms) over the sessions",
        from_slash(f"g_rel_{_key}", 2, 3, "max"),
    )
for _how in ("min", "max"):
    register(
        f"bench_idle_to_standby_ms.{_how}",
        "ms",
        "time",
        "timeline: the time from the last gesture to the Standby screen coming on show, per Standby that follows the workbench",
        lambda res, _how=_how: pick(standby_gaps(res), _how),
    )


# A memo whose organising times out is set aside after
# a set number of sessions, a newer memo is organised in each of them, and `RETRY` puts it back. Counts are no data (never 0) in a
# log with no `fl=5` line.


def queue_count(step, ev):
    return kind_count("q", lambda e: e.fields.get("s") == step and e.fields.get("ev") == ev)


def aside_back_done(res):
    """The memos whose organising queue line was `aside`, then `back`, then `done`, in log order; no data without `fl=5`."""
    if not v5_present(res.sessions):
        return None
    stage, hit, done = {}, None, 0
    for _, e in ordered(res.sessions, "q", lambda e: e.fields.get("s") == "org"):
        memo, ev = e.fields.get("m"), e.fields.get("ev")
        if ev == "aside":
            stage[memo] = 1
        elif ev == "back" and stage.get(memo) == 1:
            stage[memo] = 2
        elif ev == "done" and stage.get(memo) == 2:
            stage[memo] = 3
            done, hit = done + 1, hit or e
    return Found(done, hit, len(stage))


def newer_in_timeout_sessions(sessions):
    """The `T,` lines of the sessions in which an organising attempt timed out and a newer memo (a larger number) was answered."""
    hits = []
    for s in sessions:
        attempts = [e for e in s.kind("org") if "cl" in e.fields and e.n("m") is not None]
        timed = [e.n("m") for e in attempts if e.fields.get("rc") == "timed-out"]
        if timed and any(e.fields.get("cl") == "answer" and e.n("m") > min(timed) for e in attempts):
            hits.append(s.t)
    return hits


register("q_aside_org.count", "count", "none", "`k=q` lines `s=org` `ev=aside` (a memo set aside in organising)", queue_count("org", "aside"))
register("q_aside_tx.count", "count", "none", "`k=q` lines `s=tx` `ev=aside` (a memo set aside in transcription)", queue_count("tx", "aside"))
register("q_back_org.count", "count", "none", "`k=q` lines `s=org` `ev=back` (a set-aside memo put back by hand)", queue_count("org", "back"))
register("q_done_org.count", "count", "none", "`k=q` lines `s=org` `ev=done` (memos organised)", queue_count("org", "done"))
register(
    "org_timed_out.count",
    "count",
    "none",
    "`k=org` attempt lines with `rc=timed-out` (the request ran into the request timeout)",
    v5_count(lambda ss: [e for _, e in attempt_lines(ss, "org") if e.fields.get("rc") == "timed-out"]),
)
register("org_fs.max", "count", "none", "`k=org` attempt lines `fs`, largest: the failed sessions in a row a memo held when a request left", from_events("org", "fs", "max"))
register(
    "org_newer_in_timeout.count",
    "count",
    "none",
    "sessions in which an organising attempt timed out and a newer memo was answered",
    v5_count(newer_in_timeout_sessions),
)
register("aside_back_done.count", "count", "none", "memos whose organising went `aside`, `back`, then `done`", aside_back_done)
register("awake_ms.all.max", "ms", "awake", "`T,` `awake_ms` of every session, the longest (a sync session is bounded)", from_t("awake_ms", "max"))
register(
    "toast_queued.sum",
    "count",
    "none",
    "`T,` `toast_queued`, summed (the toast `RETRY` shows; a counter the line leaves out while it is 0)",
    from_t_zero("toast_queued"),
)


# ---------------------------------------------------------------- run logs

RUNLOG_NAME_RE = re.compile(r"^(?!FLD_)[A-Z0-9]{1,3}_\d{4}\.LOG$")
RUN_RESULT_RE = re.compile(r"^RESULT ([a-z0-9_]+)=(\S+)$")
RUN_VALUE_RE = re.compile(r"^run\.[a-z0-9_]+$")


class RunLog:
    """A spike's run log: its file name, the `# build=` of its header and its `RESULT` values {key: (number, line)}; a key
    written twice keeps the later line."""

    def __init__(self, src, build, results):
        self.src, self.build, self.results = src, build, results


def read_runlog(text, src):
    build, results = None, {}
    for lineno, line in enumerate(text.split("\n"), 1):
        line = line.strip()
        if line.startswith("# build=") and build is None:
            build = line[len("# build=") :]
            continue
        m = RUN_RESULT_RE.match(line)
        if m:
            raw = m.group(2)
            value = {"true": 1, "false": 0}.get(raw, num(raw))
            if value is not None:
                results[m.group(1)] = (value, lineno)
    return RunLog(src, build, results)


def chosen_runlog(data, build_id=None):
    """The run log the `run.*` values come from: the last by name, of the build `build_id` names when it is given."""
    logs = [r for r in data.runlogs if build_id is None or r.build == build_id]
    return max(logs, key=lambda r: r.src) if logs else None


def value_info(name):
    """The registry's Value, or for `run.<key>` one made on the spot (no unit, compared as equal)."""
    v = REGISTRY.get(name)
    if v is None and RUN_VALUE_RE.match(name):
        v = Value(name, "", "none", "`RESULT` line of a spike's run log", None)
    return v


def sec_runlogs(data):
    out = []
    for r in data.runlogs:
        out.append(f"- `{r.src}`: build `{r.build or 'unknown'}`, {len(r.results)} `RESULT` values")
    return out + [""] if out else []


def find_values(res, extra=None):
    """{name: Found} of every registry value the logs (or `extra`, {name: Found}) give, and the `run.*` values of the chosen
    spike run log."""
    found = {}
    for name, v in REGISTRY.items():
        f = (extra or {}).get(name) if v.extract is None else v.extract(res)
        if f is not None:
            found[name] = f
    log = chosen_runlog(res.data, getattr(res, "build_id", None))
    for key, (value, lineno) in (log.results.items() if log else []):
        found[f"run.{key}"] = Found(value, file=log.src, line=lineno)
    return found


def parse_extra(items):
    """`NAME=VALUE[@SOURCE]` -> {name: Found}; only a value the registry marks as supplied may be given."""
    out = {}
    for item in items or []:
        name, eq, rest = item.partition("=")
        raw, _, src = rest.partition("@")
        v = REGISTRY.get(name)
        if not eq or v is None or v.extract is not None:
            raise CheckError(f"--extra {item!r}: not a supplied value of the registry")
        value = num(raw)
        if value is None:
            raise CheckError(f"--extra {item!r}: not a number")
        out[name] = Found(value, file=src or "(supplied)")
    return out


def load_checks(path):
    """The run file's `[[check]]` tables, validated; every refusal named, nothing evaluated."""
    try:
        with open(path, "rb") as fh:
            doc = tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise CheckError(f"{path}: {getattr(exc, 'strerror', None) or exc}") from exc
    checks = doc.get("check")
    base = doc.get("extends")
    if isinstance(base, str) and "/" not in base:
        # devrun's `extends`: the other file's checks, but those of a value this file checks, then this
        # file's; the harness validates the name
        parent = load_checks(os.path.join(os.path.dirname(os.path.abspath(path)), base))
        own = checks if isinstance(checks, list) else []
        mine = {c.get("value") for c in own if isinstance(c, dict)}
        checks = [c for c in parent if c.get("value") not in mine] + own
    if not isinstance(checks, list) or not checks:
        raise CheckError(
            f"{path}: no [[check]] (a run file with nothing to assert cannot pass)"
        )
    bad = []
    for i, c in enumerate(checks, 1):
        where = f"check {i}"
        bad += [f"{where}: unknown key {k!r}" for k in c if k not in CHECK_KEYS]
        bad += [f"{where}: missing {k!r}" for k in CHECK_KEYS if k not in c]
        if "value" in c and value_info(c["value"]) is None:
            bad.append(f"{where}: value {c['value']!r} is not in the registry")
        if "op" in c and c["op"] not in OPS:
            bad.append(f"{where}: op {c['op']!r} is not one of {' '.join(OPS)}")
        lim = c.get("limit")
        if "limit" in c and (
            isinstance(lim, bool)
            or not isinstance(lim, (int, float))
            or not math.isfinite(lim)
        ):
            bad.append(f"{where}: limit {lim!r} is not a number")
    if bad:
        raise CheckError(f"{path}: " + "; ".join(bad))
    return checks


def run_checks(checks, found):
    """[(check, Found or None, verdict)]: a value the logs lack is FAIL no data, never a pass."""
    rows = []
    for c in checks:
        f = found.get(c["value"])
        if f is None:
            verdict = NO_DATA
        else:
            verdict = PASS if OPS[c["op"]](f.value, c["limit"]) else FAIL
        rows.append((c, f, verdict))
    return rows


def checks_verdict(rows):
    return PASS if rows and all(v == PASS for _, _, v in rows) else FAIL


def render_checks(rows, runfile, data):
    out = [
        "# Checks",
        "",
        f"Run file `{os.path.basename(runfile)}` against {', '.join(f'`{f}`' for f in data.files) or 'no file'}. "
        "A value the logs lack is `FAIL no data`; the verdict is PASS only when every check is PASS.",
        "",
    ]
    table = []
    for c, f, verdict in rows:
        unit = value_info(c["value"]).unit.replace("count", "").strip()
        table.append(
            (
                f"`{c['value']}`",
                c["op"],
                c["limit"],
                f"{f.value} {unit}".strip() if f else "no data",
                f"**{verdict}**" if verdict != PASS else verdict,
                f.where() if f else "-",
            )
        )
    out += md_table(["value", "op", "limit", "found", "verdict", "file:line"], table)
    passed = sum(1 for _, _, v in rows if v == PASS)
    out += [
        f"Verdict: **{checks_verdict(rows)}** ({passed} of {len(rows)} checks PASS)",
        "",
    ]
    return out


def values_doc(found, data):
    """The `values.json` text: every value found with its unit, tolerance kind, file and line (null for a count of
    nothing or a supplied value), the number of lines that fed it and the files read."""
    values = {}
    for name, f in found.items():
        v = value_info(name)
        values[name] = {
            "value": f.value,
            "unit": v.unit,
            "kind": v.kind,
            "file": f.file,
            "line": f.line,
            "n": f.n,
        }
    return (
        json.dumps({"format": 1, "files": data.files, "values": values}, indent=2)
        + "\n"
    )


# ---------------------------------------------------------------- driver


class Result:
    def __init__(self, text, summary, sessions, findings, metrics, data):
        self.text, self.summary, self.sessions, self.findings = (
            text,
            summary,
            sessions,
            findings,
        )
        self.metrics, self.data = metrics, data


def analyse(paths, timer_wake_s=TIMER_WAKE_S, since_power_on=False):
    data = load_files(paths)
    data.dropped = drop_before_power_on(data) if since_power_on else None
    sessions = build_sessions(data)
    metrics = {}
    agg = screen_stats(sessions)
    timers = timer_wakes(sessions, timer_wake_s)
    F = find_all(data, sessions, agg, timers)
    sections = [
        ("Summary of the period", sec_summary(data, sessions)),
        ("Wakes", sec_wakes(sessions)),
        ("Awake time", sec_awake(sessions)),
        ("Battery", sec_battery(sessions, metrics)),
        ("Screens and gestures", sec_screens(sessions)),
        ("Heap and stacks", sec_heap_stack(sessions, metrics)),
        ("Resets and crashes", sec_resets(data, sessions)),
        ("Warnings by target", sec_warnings(sessions)),
        ("Radio sessions and clock sync", sec_radio(sessions, metrics)),
        ("Transcription and organising", sec_requests(sessions, metrics)),
        ("Reminders", sec_reminders(sessions)),
        ("Capture", sec_capture(sessions, metrics)),
        ("Card", sec_card(sessions)),
        (
            "Unexpected wakes and timer wakes",
            sec_unexpected(sessions, timers, timer_wake_s),
        ),
        ("Logger cost", sec_logger(sessions)),
    ]
    if data.runlogs:
        sections.append(("Spike run logs", sec_runlogs(data)))
    if v4_present(sessions):
        sections.append(("Field log v4 (`fl=4`)", sec_v4(sessions)))
    if v5_present(sessions):
        sections.append(("Field log v5 (`fl=5`)", sec_v5(sessions)))
    sections.append(("Ranked findings", render_findings(F)))
    out = [
        "# Field log report",
        "",
        "Generated from the raw lines only. Energy figures are upper bounds (see Battery).",
        "",
    ]
    if data.dropped is not None:
        out += [
            f"Sessions before the run's power-on start were left out: {data.dropped[0]} session line(s) and {data.dropped[1]} block(s) (`--since-power-on`).",
            "",
        ]
    for i, (title, lines) in enumerate(sections, 1):
        out += [f"## {i}. {title}", ""] + (lines if lines else ["none", ""])
    items = F.ranked()
    summary = (
        f"{len(sessions)} sessions, {len(items)} findings ({sum(1 for f in items if f.rank <= 2)} crash/unexpected-wake), "
        f"{len(data.bad)} unreadable lines"
    )
    metrics["unreadable"] = len(data.bad)
    return Result(
        "\n".join(out).rstrip() + "\n", summary, sessions, items, metrics, data
    )


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="Analyse microNOTA field logs (TELEM.TXT and FLD_*.LOG)."
    )
    ap.add_argument("files", nargs="+", help="TELEM.TXT and FLD_nnnn.LOG files")
    ap.add_argument(
        "-o",
        "--output",
        default=DEFAULT_OUT,
        help=f"report path (default {DEFAULT_OUT})",
    )
    ap.add_argument(
        "--timer-wake-s",
        type=int,
        default=TIMER_WAKE_S,
        help=f"the armed timer-wake period in seconds (default {TIMER_WAKE_S}, `NOTA_TELEMETRY_WAKE_S`)",
    )
    ap.add_argument(
        "--values",
        action="store_true",
        help="also write values.json (the registry's values with file and line) beside the report",
    )
    ap.add_argument(
        "--assert",
        dest="runfile",
        metavar="RUNFILE",
        help="evaluate the run file's [[check]] tables: writes checks.md and values.json beside the report; exit 1 on FAIL",
    )
    ap.add_argument(
        "--since-power-on",
        action="store_true",
        help="leave out the sessions before the last power-on start (boot 1, wake=power_on): what the image before the flash wrote",
    )
    ap.add_argument(
        "--build-id",
        metavar="ID",
        help="the build id the image should carry (the short commit, as `build=` writes it); gives build_mismatch.count",
    )
    ap.add_argument(
        "--extra",
        action="append",
        default=[],
        metavar="NAME=VALUE[@SOURCE]",
        help="a value the logs cannot give (image_bytes from the size record), repeatable",
    )
    args = ap.parse_args(argv)
    try:
        checks = load_checks(args.runfile) if args.runfile else None
        extra = parse_extra(args.extra)
    except CheckError as exc:
        print(f"fieldlog: refused: {exc}", file=sys.stderr)
        return 2
    res = analyse(args.files, args.timer_wake_s, args.since_power_on)
    res.build_id = args.build_id
    if res.data.missing and not res.data.files:
        print(
            "fieldlog: no file could be read: " + "; ".join(res.data.missing),
            file=sys.stderr,
        )
        return 2
    out_dir = os.path.dirname(os.path.abspath(args.output))
    os.makedirs(out_dir, exist_ok=True)
    with open(args.output, "w", encoding="utf-8") as fh:
        fh.write(res.text)
    print(args.output)
    print("fieldlog: " + res.summary)
    if not (args.values or args.runfile):
        return 0
    found = find_values(res, extra)
    with open(os.path.join(out_dir, "values.json"), "w", encoding="utf-8") as fh:
        fh.write(values_doc(found, res.data))
    if checks is None:
        print(f"fieldlog: {len(found)} of {len(REGISTRY)} values found")
        return 0
    rows = run_checks(checks, found)
    with open(os.path.join(out_dir, "checks.md"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(render_checks(rows, args.runfile, res.data)).rstrip() + "\n")
    verdict = checks_verdict(rows)
    print(
        f"fieldlog: checks {verdict} ({sum(1 for _, _, v in rows if v == PASS)} of {len(rows)} PASS)"
    )
    return 0 if verdict == PASS else 1


if __name__ == "__main__":
    sys.exit(main())
