#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The link check: every link of the public Markdown files resolves, without network.

python3 -I tools/docs/links.py              check the tree this script lives in (run from its root in the check set)
python3 -I tools/docs/links.py --root DIR   check another tree (the tests do)

Standard library only. The files are the public ones: the tracked files that tools/publish/allow.txt marks public when it is
there, else every tracked file, else (no git) every file but build output. A relative link must name a file or folder of that
public set (so a link to a private file fails here, not on the public site) and its `#anchor` a heading of the target (GitHub's
slugs) or an explicit `<a name>`/`id`; a code file takes only a line anchor (`#L12`, `#L12-L20`). An absolute link must be
`https://` and its host (with an optional path prefix) listed in tools/docs/hosts.txt; it is never fetched. `mailto:` passes;
every other scheme fails. Text in code (fences, inline code spans) is no link.

Exit status: 0 all links resolve, 1 a broken link, 2 a usage or configuration error. The last line is the summary.
"""

import argparse
import os
import re
import subprocess
import sys
import unicodedata
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "guard"))
import guard  # noqa: E402

HOSTS = "tools/docs/hosts.txt"
SKIP_DIRS = {".git", "target", ".embuild", "node_modules"}
LINE_ANCHOR = re.compile(r"L\d+(?:-L?\d+)?\Z")

FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
CODE_SPAN = re.compile(r"(?<!`)(`+)(?!`)((?:(?!\n[ \t]*\n).)+?)(?<!`)\1(?!`)", re.S)
DEST = r"(<[^>\n]*>|[^\s()<>]*(?:\([^\s()]*\)[^\s()]*)*)"
TITLE = r"""(?:\s+(?:"[^"\n]*"|'[^'\n]*'))?"""
INLINE = re.compile(r"(!?)\[(?:[^\[\]]|\[[^\[\]]*\])*\]\(\s*" + DEST + TITLE + r"\s*\)")
REF_USE = re.compile(r"(?<![\]\\])\[((?:[^\[\]]|\[[^\[\]]*\])+)\]\[([^\[\]]*)\]")
REF_DEF = re.compile(r"^ {0,3}\[([^\]\n]+)\]:[ \t]*(<[^>\n]*>|\S+)", re.M)
AUTOLINK = re.compile(r"<((?:https?|mailto):[^<>\s]+)>")
HTML_ATTR = re.compile(r"""\b(?:href|src)\s*=\s*(?:"([^"\n]*)"|'([^'\n]*)')""", re.I)
HTML_ANCHOR = re.compile(r"""<a\b[^>]*\b(?:name|id)\s*=\s*["']([^"']+)["']""", re.I)
BARE_URL = re.compile(r"(?<![\w(<\"'/=])https?://[^\s<>()\[\]\"'`]+")
ATX = re.compile(r"^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$")
SETEXT = re.compile(r"^ {0,3}(=+|-+)[ \t]*$")
# A line that cannot be a setext heading's text: a list item, a quote, a table row, another rule or an ATX heading
NOT_SETEXT = re.compile(r"^ {0,3}(?:[-*+>|#]|\d+[.)][ \t]|(?:=+|-+)[ \t]*$)")


class ConfigError(Exception):
    pass


def blank(match):
    """The matched text with every character but the line breaks turned into a space (offsets and lines stay)."""
    return re.sub(r"[^\n]", " ", match.group(0))


def mask_fences(text):
    """The text with the lines of fenced code blocks blanked."""
    out, fence = [], None
    for line in text.split("\n"):
        m = FENCE.match(line)
        if fence is None:
            if m:
                fence = (m.group(1)[0], len(m.group(1)))
                out.append(" " * len(line))
            else:
                out.append(line)
            continue
        out.append(" " * len(line))
        if (
            m
            and m.group(1)[0] == fence[0]
            and len(m.group(1)) >= fence[1]
            and not line.strip(" `~")
        ):
            fence = None
    return "\n".join(out)


def mask_code(text):
    """The text with fenced code and inline code spans blanked: what is left can hold links."""
    return CODE_SPAN.sub(blank, mask_fences(text))


def strip_inline(text):
    """A heading's visible text: images and links by their text, code by its content, emphasis and tags dropped."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"!?\[([^\]]*)\]\[[^\]]*\]", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text)
    text = re.sub(r"(`+)(.+?)\1", r"\2", text)
    text = re.sub(r"(\*{1,3})(?=\S)(.+?)(?<=\S)\1", r"\2", text)
    return re.sub(r"(?<!\w)(_{1,3})(?=\S)(.+?)(?<=\S)\1(?!\w)", r"\2", text)


def slug(heading):
    """GitHub's anchor of a heading: lower case, letters digits `-` `_` and spaces kept, spaces to hyphens."""
    text = unicodedata.normalize("NFC", strip_inline(heading)).strip().lower()
    kept = [
        c
        for c in text
        if c in " -_"
        or unicodedata.category(c)[0] in "LN"
        or unicodedata.category(c) == "Mn"
    ]
    return "".join(kept).replace(" ", "-")


def anchors(text):
    """Every anchor of a Markdown text: its heading slugs (a repeat gets -1, -2, …) and its explicit `<a name>`/`id`."""
    masked = mask_fences(text)
    lines = masked.split("\n")
    found, seen = set(), {}

    def add(heading):
        base = slug(heading)
        n = seen.get(base, 0)
        seen[base] = n + 1
        found.add(base if n == 0 else f"{base}-{n}")

    for i, line in enumerate(lines):
        m = ATX.match(line)
        if m:
            add(m.group(2))
            continue
        nxt = lines[i + 1] if i + 1 < len(lines) else ""
        plain = line.strip() and not line.startswith("    ") and not NOT_SETEXT.match(line)
        if plain and SETEXT.match(nxt):
            add(line.strip())
    found.update(HTML_ANCHOR.findall(masked))
    return found


def read_hosts(root):
    """The host list: `host` or `host/path/prefix` a line, `*.host` for its subdomains, `#` comments."""
    path = os.path.join(root, HOSTS)
    if not os.path.exists(path):
        raise ConfigError(f"{HOSTS} is missing: no link to another site can pass")
    entries = []
    with open(path, encoding="utf-8") as f:
        for raw in f:
            line = raw.split("#", 1)[0].strip().lower()
            if line:
                host, _, prefix = line.partition("/")
                entries.append((host, "/" + prefix.strip("/") if prefix else ""))
    return entries


def host_allowed(url, hosts):
    parts = urllib.parse.urlsplit(url)
    host = (parts.hostname or "").lower()
    path = (parts.path or "/").lower()  # GitHub's owner and repository names are case-insensitive; the list is lower case
    for entry, prefix in hosts:
        if entry.startswith("*."):
            same = host.endswith(entry[1:])
        else:
            same = host == entry
        prefix = prefix.lower()
        if same and (not prefix or path == prefix or path.startswith(prefix + "/")):
            return True
    return False


def public_files(root):
    """The relative paths the public tree holds: allow-listed tracked files, else tracked files, else a walk."""
    paths = None
    if os.path.exists(os.path.join(root, ".git")):
        try:
            out = subprocess.run(
                ["git", "-C", root, "ls-files", "-z"], capture_output=True, check=True
            ).stdout.decode("utf-8", errors="replace")
            paths = [p for p in out.split("\0") if p]
        except (OSError, subprocess.CalledProcessError):
            paths = None
    if paths is None:
        paths = []
        for here, dirs, names in os.walk(root):
            dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS)
            rel = os.path.relpath(here, root)
            paths += [n if rel == "." else f"{rel}/{n}" for n in names]
    allow = guard.PathList.read(os.path.join(root, guard.ALLOW))
    if allow is not None:
        paths = [p for p in paths if p in allow]
    return sorted(p for p in paths if os.path.exists(os.path.join(root, p)))


def links_of(text):
    """Every link of a Markdown text as `(line, destination)`: inline, image, reference, autolink, HTML and bare URL."""
    masked = mask_code(text)
    found = []

    def line_of(offset):
        return masked.count("\n", 0, offset) + 1

    for m in INLINE.finditer(masked):
        found.append((line_of(m.start()), m.group(2).strip("<>")))
    for m in REF_DEF.finditer(masked):
        found.append((line_of(m.start()), m.group(2).strip("<>")))
    for m in AUTOLINK.finditer(masked):
        found.append((line_of(m.start()), m.group(1)))
    for m in HTML_ATTR.finditer(masked):
        found.append((line_of(m.start()), m.group(1) or m.group(2)))
    scrubbed = INLINE.sub(blank, masked)
    scrubbed = AUTOLINK.sub(blank, scrubbed)
    scrubbed = REF_DEF.sub(blank, scrubbed)
    scrubbed = HTML_ATTR.sub(blank, scrubbed)
    for m in BARE_URL.finditer(scrubbed):
        found.append((line_of(m.start()), m.group(0).rstrip(".,;:!?")))
    return found


def undefined_references(text):
    """The `[text][ref]` uses whose label no definition names, as `(line, label)`."""
    masked = mask_code(text)
    defined = {m.group(1).strip().lower() for m in REF_DEF.finditer(masked)}
    missing = []
    for m in REF_USE.finditer(masked):
        label = (m.group(2) or m.group(1)).strip().lower()
        if label not in defined:
            missing.append((masked.count("\n", 0, m.start()) + 1, label))
    return missing


class Checker:
    def __init__(self, root, files, hosts):
        self.root = root
        self.files = set(files)
        self.folders = {p.rsplit("/", 1)[0] for p in files if "/" in p}
        for folder in list(self.folders):
            while "/" in folder:
                folder = folder.rsplit("/", 1)[0]
                self.folders.add(folder)
        self.hosts = hosts
        self.cache = {}
        self.problems = []
        self.count = 0
        self.absolute = 0

    def text(self, path):
        if path not in self.cache:
            with open(
                os.path.join(self.root, path), encoding="utf-8", errors="replace"
            ) as f:
                self.cache[path] = f.read()
        return self.cache[path]

    def anchor_set(self, path):
        key = ("anchors", path)
        if key not in self.cache:
            self.cache[key] = anchors(self.text(path))
        return self.cache[key]

    def fail(self, path, line, message):
        self.problems.append(f"{path}:{line}: {message}")

    def check_absolute(self, path, line, url):
        self.absolute += 1
        parts = urllib.parse.urlsplit(url)
        if parts.scheme == "mailto":
            return
        if parts.scheme != "https":
            self.fail(path, line, f"{url}: only https links (and mailto) are allowed")
        elif not host_allowed(url, self.hosts):
            self.fail(path, line, f"{url}: host not in {HOSTS}")

    def resolve(self, path, target):
        """The tree-relative path a relative link names, or None when it leaves the tree."""
        if target.startswith("/"):
            joined = target.lstrip("/")
        else:
            joined = os.path.join(os.path.dirname(path), target)
        norm = os.path.normpath(joined).replace(os.sep, "/")
        if norm == ".":
            return ""
        if norm == ".." or norm.startswith("../"):
            return None
        return norm

    def check_relative(self, path, line, dest):
        raw, _, fragment = dest.partition("#")
        raw = urllib.parse.unquote(raw.split("?", 1)[0])
        fragment = urllib.parse.unquote(fragment)
        if not raw:
            target = path
        else:
            target = self.resolve(path, raw)
            if target is None:
                return self.fail(path, line, f"{dest}: leaves the tree")
            if target not in self.files and target not in self.folders and target != "":
                return self.fail(path, line, f"{dest}: no such public file or folder")
        if not fragment:
            return None
        if target in self.files and target.endswith(".md"):
            if fragment.lower() not in {a.lower() for a in self.anchor_set(target)}:
                self.fail(
                    path, line, f"{dest}: no heading or anchor `{fragment}` in {target}"
                )
        elif target in self.files:
            if not LINE_ANCHOR.match(fragment):
                self.fail(path, line, f"{dest}: a file takes only a line anchor (#L12)")
        else:
            self.fail(path, line, f"{dest}: a folder takes no anchor")
        return None

    def check_file(self, path):
        text = self.text(path)
        for line, label in undefined_references(text):
            self.fail(path, line, f"[{label}]: no such reference definition")
        for line, dest in links_of(text):
            self.count += 1
            if not dest:
                self.fail(path, line, "empty link destination")
            elif re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", dest) and not re.match(
                r"[A-Za-z]:[\\/]", dest
            ):
                self.check_absolute(path, line, dest)
            elif dest.startswith("//"):
                self.fail(path, line, f"{dest}: a protocol-relative link")
            else:
                self.check_relative(path, line, dest)


def run(root, out=sys.stdout):
    hosts = read_hosts(root)
    files = public_files(root)
    markdown = [p for p in files if p.endswith(".md")]
    checker = Checker(root, files, hosts)
    for path in markdown:
        checker.check_file(path)
    for problem in checker.problems:
        print(problem, file=out)
    verdict = "FAILED" if checker.problems else "ok"
    print(
        f"links {verdict}: {len(markdown)} Markdown files, {checker.count} links "
        f"({checker.absolute} to other sites, {len(hosts)} hosts listed), {len(checker.problems)} broken",
        file=out,
    )
    return 1 if checker.problems else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--root", default=os.path.join(HERE, "..", ".."))
    args = parser.parse_args(argv)
    try:
        return run(os.path.abspath(args.root))
    except ConfigError as e:
        print(f"links: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
