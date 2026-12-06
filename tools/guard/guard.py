#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The guard: finds process references (IDs, pointers to private documents, the old name) in the public paths.

python3 -I tools/guard/guard.py                  scan; paths in enforce.txt fail, the rest print a count per top-level folder
python3 -I tools/guard/guard.py --all-enforce    every path fails (the export check and the public CI)
python3 -I tools/guard/guard.py --all-enforce --if-public
                                                 the same, but only in a tree without an allow-list (the one CI file
                                                 serves both repositories: the other one keeps the scan above)
python3 -I tools/guard/guard.py --list PATH ...  every hit under PATH (a file or a folder), for the sweep; exits 0
python3 -I tools/guard/guard.py --spdx           the licence-header check (on in patterns.toml; this forces it on)

Standard library only. The public paths are the tracked files the allow-list (tools/publish/allow.txt) marks public, or every
tracked file when there is no allow-list (the public repository holds only public files). Contents are read from the working
tree; a file with a NUL byte in its first 8 KiB is binary and only its name is checked. File and folder names get the content
patterns and the name patterns. A hit passes when a look-alike line of lookalikes.txt covers it. The guard's own data files
(patterns.toml, lookalikes.txt) hold the patterns by definition: only their names are checked.

Exit status: 0 no failing hit, 1 a hit in an enforced path, 2 a usage or configuration error.
"""

import argparse
import bisect
import concurrent.futures
import os
import re
import subprocess
import sys
import tomllib

PATTERNS = "tools/guard/patterns.toml"
LOOKALIKES = "tools/guard/lookalikes.txt"
ENFORCE = "tools/guard/enforce.txt"
ALLOW = "tools/publish/allow.txt"
DATA_FILES = (PATTERNS, LOOKALIKES)
BINARY_PROBE = 8192
PARALLEL_FROM = 200
PARALLEL_JOBS = 8


class ConfigError(Exception):
    pass


def glob_regex(pattern):
    """A path pattern as a regular expression: `dir/` a folder and everything under it, `*` within one name, `**` any depth."""
    folder = pattern.endswith("/")
    body = pattern.rstrip("/")
    out = []
    i = 0
    while i < len(body):
        if body.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif body.startswith("**", i):
            out.append(".*")
            i += 2
        elif body[i] == "*":
            out.append("[^/]*")
            i += 1
        elif body[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(body[i]))
            i += 1
    return re.compile("".join(out) + ("/.*" if folder else "") + r"\Z")


class PathList:
    """A list of path patterns, one a line, `#` comments, `!pattern` excludes; the last matching line wins, no match is out."""

    def __init__(self, lines):
        self.rules = []
        for raw in lines:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            keep = not line.startswith("!")
            self.rules.append((keep, glob_regex(line.lstrip("!"))))

    @classmethod
    def read(cls, path):
        if not os.path.exists(path):
            return None
        with open(path, encoding="utf-8") as f:
            return cls(f)

    def __contains__(self, path):
        result = False
        for keep, regex in self.rules:
            if regex.match(path):
                result = keep
        return result

    def __bool__(self):
        return bool(self.rules)


def compile_rules(entries, table):
    rules = []
    for entry in entries:
        try:
            name, expr = entry["name"], entry["regex"]
            flags = re.IGNORECASE if entry.get("ignore_case", False) else 0
            rules.append((name, re.compile(expr, flags)))
        except (KeyError, TypeError, re.error) as e:
            raise ConfigError(f"patterns.toml [[{table}]] {entry!r}: {e}") from e
    return rules


class Config:
    def __init__(self, patterns, lookalike_lines):
        self.content = compile_rules(patterns.get("content", []), "content")
        self.names = self.content + compile_rules(patterns.get("name", []), "name")
        spdx = patterns.get("spdx", {})
        self.spdx_enabled = bool(spdx.get("enabled", False))
        self.spdx_suffixes = tuple(spdx.get("suffixes", []))
        self.spdx_lines = list(spdx.get("lines", []))
        self.lookalikes = []
        for number, raw in enumerate(lookalike_lines, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            where, sep, expr = line.partition(":")
            if not sep or not expr:
                raise ConfigError(f"lookalikes.txt:{number}: want `path:regex`")
            try:
                self.lookalikes.append((glob_regex(where), re.compile(expr)))
            except re.error as e:
                raise ConfigError(f"lookalikes.txt:{number}: {e}") from e

    @classmethod
    def load(cls, patterns_path, lookalikes_path):
        try:
            with open(patterns_path, "rb") as f:
                patterns = tomllib.load(f)
        except (OSError, tomllib.TOMLDecodeError) as e:
            raise ConfigError(f"{patterns_path}: {e}") from e
        lines = []
        if os.path.exists(lookalikes_path):
            with open(lookalikes_path, encoding="utf-8") as f:
                lines = f.readlines()
        return cls(patterns, lines)

    def covered(self, path, text, start, end):
        for where, regex in self.lookalikes:
            if not where.match(path):
                continue
            for m in regex.finditer(text):
                if m.start() <= start and end <= m.end():
                    return True
        return False


def text_hits(rules, text):
    """(start, end, rule) of every match in a text; a match inside an earlier, longer one is dropped (one ID, one hit)."""
    found = sorted(
        (m.start(), -m.end(), name)
        for name, regex in rules
        for m in regex.finditer(text)
    )
    hits, reach = [], -1
    for start, neg_end, name in found:
        if start >= reach:
            hits.append((start, -neg_end, name))
            reach = -neg_end
    return hits


def line_hits(config, rules, path, text):
    """The (line number, rule, matched text) of every hit in a text, look-alikes removed."""
    out = []
    starts = [0] + [m.end() for m in re.finditer("\n", text)]
    for start, end, rule in text_hits(rules, text):
        number = bisect.bisect_right(starts, start)
        line_start = starts[number - 1]
        line_end = text.find("\n", line_start)
        line = text[line_start : line_end if line_end >= 0 else len(text)]
        if not config.covered(path, line, start - line_start, end - line_start):
            out.append((number, rule, text[start:end]))
    return out


def comment_forms(suffix):
    if suffix in (".rs", ".js", ".mjs"):
        return "// ", ""
    if suffix == ".css":
        return "/* ", " */"
    if suffix == ".html":
        return "<!-- ", " -->"
    return "# ", ""


def spdx_missing(config, path, lines, exempt):
    suffix = os.path.splitext(path)[1]
    if suffix not in config.spdx_suffixes or path.endswith(".lock") or path in exempt:
        return False
    head = lines[1:] if lines and lines[0].startswith("#!") else lines
    before, after = comment_forms(suffix)
    want = [before + text + after for text in config.spdx_lines]
    return head[: len(want)] != want


class Hit:
    def __init__(self, path, line, rule, text):
        self.path, self.line, self.rule, self.text = path, line, rule, text

    def __str__(self):
        where = f"{self.path}:{self.line}" if self.line else f"{self.path} (name)"
        return f"{where}: {self.rule}: {self.text}"


def scan_file(config, root, path, spdx_exempt):
    hits = []
    if path in DATA_FILES:
        return hits
    try:
        with open(os.path.join(root, path), "rb") as f:
            data = f.read()
    except (FileNotFoundError, IsADirectoryError):
        return hits
    if b"\0" in data[:BINARY_PROBE]:
        return hits
    text = data.decode("utf-8", errors="replace").replace("\r\n", "\n")
    for number, rule, found in line_hits(config, config.content, path, text):
        hits.append(Hit(path, number, rule, found))
    lines = text.split("\n")
    if config.spdx_enabled and spdx_missing(config, path, lines, spdx_exempt):
        hits.append(Hit(path, 1, "spdx", "no licence header"))
    return hits


def scan_names(config, paths):
    """Name hits, once per file or folder: a folder's hit is reported for the folder, not for each file in it."""
    hits = {}
    for path in paths:
        parts = path.split("/")
        for i, part in enumerate(parts):
            prefix = "/".join(parts[: i + 1]) + ("/" if i < len(parts) - 1 else "")
            if prefix in hits:
                continue
            found = line_hits(config, config.names, prefix, part)
            hits[prefix] = [Hit(prefix, 0, rule, text) for _, rule, text in found]
    return [h for found in hits.values() for h in found]


def tracked(root):
    out = subprocess.run(
        ["git", "-C", root, "ls-files", "-z"], capture_output=True, check=True
    )
    return [p for p in out.stdout.decode("utf-8", errors="replace").split("\0") if p]


def public_paths(root):
    paths = tracked(root)
    allow = PathList.read(os.path.join(root, ALLOW))
    if allow is None:
        return paths
    return [p for p in paths if p in allow]


def reuse_exempt(root, paths):
    """The files REUSE.toml annotates: their licence is stated there, not in a header (an annotation that only adds
    to a file's own header, `precedence = "aggregate"`, exempts nothing)."""
    path = os.path.join(root, "REUSE.toml")
    if not os.path.exists(path):
        return set()
    try:
        with open(path, "rb") as f:
            reuse = tomllib.load(f)
    except tomllib.TOMLDecodeError as e:
        raise ConfigError(f"REUSE.toml: {e}") from e
    globs = []
    for annotation in reuse.get("annotations", []):
        if annotation.get("precedence") == "aggregate":
            continue
        value = annotation.get("path", [])
        globs.extend([value] if isinstance(value, str) else value)
    regexes = [glob_regex(g) for g in globs]
    return {p for p in paths if any(r.match(p) for r in regexes)}


def under(path, prefixes):
    return any(
        path == p.rstrip("/") or path.startswith(p.rstrip("/") + "/") for p in prefixes
    )


def scan_chunk(config, root, paths, exempt):
    return [h for path in paths for h in scan_file(config, root, path, exempt)]


def scan(config, root, paths):
    """Contents in parallel when there are many files (the whole tree: about 35 MB of text, 10 s in one process)."""
    exempt = reuse_exempt(root, paths) if config.spdx_enabled else set()
    jobs = min(PARALLEL_JOBS, os.cpu_count() or 1)
    if len(paths) < PARALLEL_FROM or jobs < 2:
        hits = scan_chunk(config, root, paths, exempt)
    else:
        chunks = [paths[i :: jobs * 4] for i in range(jobs * 4)]
        with concurrent.futures.ProcessPoolExecutor(jobs) as pool:
            parts = pool.map(
                scan_chunk, *zip(*((config, root, c, exempt) for c in chunks))
            )
            hits = [h for part in parts for h in part]
        order = {p: i for i, p in enumerate(paths)}
        hits.sort(key=lambda h: (order[h.path], h.line))
    hits.extend(scan_names(config, paths))
    return hits


def top(path):
    head, sep, _ = path.partition("/")
    return head + "/" if sep else "(root files)"


def report(hits, enforced, all_enforce, out):
    failing, reported = [], []
    for h in hits:
        fails = all_enforce or h.path in enforced or h.rule == "spdx"
        (failing if fails else reported).append(h)
    for h in failing:
        print(h, file=out)
    counts = {}
    for h in reported:
        files = counts.setdefault(top(h.path), [0, set()])
        files[0] += 1
        files[1].add(h.path)
    for folder in sorted(counts):
        n, files = counts[folder]
        print(f"report  {folder:<22} {n:6} hits in {len(files)} files", file=out)
    files = len({h.path for h in reported})
    verdict = "FAIL" if failing else "ok"
    print(
        f"guard {verdict}: {len(failing)} hits in enforced paths, {len(reported)} hits in {files} report-only files",
        file=out,
    )
    return 1 if failing else 0


def main(argv=None, out=sys.stdout):
    parser = argparse.ArgumentParser(
        description="Process references in the public paths."
    )
    parser.add_argument(
        "--root",
        default=".",
        help="the repository's root (default: the working directory)",
    )
    parser.add_argument(
        "--all-enforce",
        action="store_true",
        help="every path fails, not only enforce.txt's",
    )
    parser.add_argument(
        "--if-public",
        action="store_true",
        help="--all-enforce applies only in a tree that has no allow-list (the public repository)",
    )
    parser.add_argument(
        "--list",
        nargs="+",
        metavar="PATH",
        help="print every hit under these paths and exit 0",
    )
    parser.add_argument(
        "--spdx", action="store_true", help="also check the licence headers"
    )
    args = parser.parse_args(argv)
    root = os.path.abspath(args.root)
    try:
        config = Config.load(
            os.path.join(root, PATTERNS), os.path.join(root, LOOKALIKES)
        )
        config.spdx_enabled = config.spdx_enabled or args.spdx
        paths = public_paths(root)
        if args.list:
            paths = [p for p in paths if under(p, args.list)]
        hits = scan(config, root, paths)
        enforced = PathList.read(os.path.join(root, ENFORCE)) or PathList([])
    except (ConfigError, subprocess.CalledProcessError) as e:
        print(f"guard: {e}", file=sys.stderr)
        return 2
    if args.list:
        for h in hits:
            print(h, file=out)
        print(f"guard: {len(hits)} hits under {' '.join(args.list)}", file=out)
        return 0
    all_enforce = args.all_enforce
    if args.if_public and PathList.read(os.path.join(root, ALLOW)) is not None:
        all_enforce = False
    return report(hits, enforced, all_enforce, out)


if __name__ == "__main__":
    sys.exit(main())
