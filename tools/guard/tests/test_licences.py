# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the licensing of the real tree (what `reuse lint` checks, offline): every public file has a licence, from a header
or from REUSE.toml, every licence named has its text in LICENSES/ and every text is used, no REUSE.toml path matches nothing,
and the files the guard exempts from the header are the ones named here.

python3 -I -m unittest discover -s tools/guard/tests -p 'test_*.py'
"""

import importlib.util
import os
import re
import sys
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
GUARD_DIR = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(GUARD_DIR))

spec = importlib.util.spec_from_file_location(
    "guard", os.path.join(GUARD_DIR, "guard.py")
)
G = importlib.util.module_from_spec(spec)
sys.modules["guard"] = G
spec.loader.exec_module(G)

# The source files REUSE.toml licenses instead of a header: the page's own script and style files, served as they are.
EXEMPT_SOURCES = {
    "crates/web/assets/app.js",
    "crates/web/assets/more.js",
    "crates/web/assets/more.css",
    "crates/web/assets/style.css",
}
# Files the REUSE tool itself does not look at.
NOT_LICENSED = {"LICENSE"}
ID = re.compile(r"SPDX-License-" + r"Identifier:\s*([^\n]*)")


def as_list(value):
    return [value] if isinstance(value, str) else list(value)


def load():
    with open(os.path.join(REPO, "REUSE.toml"), "rb") as f:
        annotations = tomllib.load(f)["annotations"]
    config = G.Config.load(os.path.join(REPO, G.PATTERNS), os.devnull)
    paths = [p for p in G.public_paths(REPO) if p not in NOT_LICENSED]
    return annotations, config, paths


def identifiers(expression):
    return {
        t
        for t in re.split(r"[\s()]+", expression)
        if t and t not in ("AND", "OR", "WITH")
    }


class Licensing(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.annotations, cls.config, cls.paths = load()
        cls.matchers = [
            (a, [G.glob_regex(g) for g in as_list(a["path"])]) for a in cls.annotations
        ]

    def annotated(self, path):
        return [
            a for a, regexes in self.matchers if any(r.match(path) for r in regexes)
        ]

    def has_header(self, path):
        with open(os.path.join(REPO, path), encoding="utf-8", errors="replace") as f:
            head = f.read(600)
        return ID.search(head) is not None

    def test_every_public_file_has_a_licence(self):
        bare = [
            p for p in self.paths if not self.has_header(p) and not self.annotated(p)
        ]
        self.assertEqual(bare, [], "no header and no REUSE.toml annotation")

    def test_only_the_named_source_files_rely_on_REUSE_toml(self):
        suffixes = tuple(self.config.spdx_suffixes)
        exempt = G.reuse_exempt(REPO, self.paths)
        sources = {
            p for p in exempt if p.endswith(suffixes) and not p.endswith(".lock")
        }
        self.assertEqual(sources, EXEMPT_SOURCES)

    def test_every_annotation_path_matches_a_file(self):
        dead = [
            g
            for a, regexes in self.matchers
            for g, r in zip(as_list(a["path"]), regexes)
            if not any(r.match(p) for p in self.paths)
        ]
        self.assertEqual(dead, [])

    def test_every_annotation_names_a_holder_and_a_licence(self):
        for a in self.annotations:
            self.assertTrue(a.get("SPDX-FileCopyrightText"), a["path"])
            self.assertTrue(a.get("SPDX-License-Identifier"), a["path"])
            self.assertIn(
                a.get("precedence"), ("closest", "override", "aggregate"), a["path"]
            )

    def test_the_licence_texts_are_the_licences_used(self):
        used = set()
        for a in self.annotations:
            used |= identifiers(a["SPDX-License-Identifier"])
        for p in self.paths:
            if (
                p.endswith(tuple(self.config.spdx_suffixes))
                or p == "tools/devrun/devrun"
            ):
                with open(
                    os.path.join(REPO, p), encoding="utf-8", errors="replace"
                ) as f:
                    for m in ID.finditer(f.read(600)):
                        used |= identifiers(m.group(1).strip())
        texts = {
            n[: -len(".txt")]
            for n in os.listdir(os.path.join(REPO, "LICENSES"))
            if n.endswith(".txt")
        }
        self.assertEqual(sorted(used - texts), [], "a licence without its text")
        self.assertEqual(sorted(texts - used), [], "a text no file uses")

    def test_the_gpl_text_is_the_license_file(self):
        with (
            open(os.path.join(REPO, "LICENSE"), "rb") as a,
            open(os.path.join(REPO, "LICENSES/GPL-3.0-or-later.txt"), "rb") as b,
        ):
            self.assertEqual(a.read(), b.read())


if __name__ == "__main__":
    unittest.main()
