# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/docs/links.py: what is a link, GitHub's heading anchors, every verdict of a relative and an absolute link,
the public set (the allow-list, a private file is no target) and the tree it runs on.

python3 -I -m unittest discover -s tools/docs/tests -p 'test_*.py'
"""

import contextlib
import importlib.util
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
DOCS_DIR = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(DOCS_DIR))

spec = importlib.util.spec_from_file_location(
    "links", os.path.join(DOCS_DIR, "links.py")
)
L = importlib.util.module_from_spec(spec)
sys.modules["links"] = L
spec.loader.exec_module(L)

HOSTS = "github.com/microNOTA\nmicronota.io\n*.example.org\ndocs.vendor.com\n"


class Tree:
    """A throwaway tree: files written from a dict, the host list always there."""

    def __init__(self, test, files, hosts=HOSTS, allow=None, git=False):
        self.root = tempfile.mkdtemp(prefix="links-test-")
        test.addCleanup(shutil.rmtree, self.root, True)
        files = dict(files)
        files.setdefault(L.HOSTS, hosts)
        if allow is not None:
            files[L.guard.ALLOW] = allow
        for path, text in files.items():
            full = os.path.join(self.root, path)
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "w", encoding="utf-8") as f:
                f.write(text)
        if git:
            for args in (["init", "-q"], ["add", "-A"]):
                subprocess.run(
                    ["git", "-C", self.root] + args, check=True, capture_output=True
                )

    def run(self):
        out = io.StringIO()
        code = L.run(self.root, out)
        return code, out.getvalue().splitlines()


class SlugTests(unittest.TestCase):
    def test_github_slugs(self):
        cases = {
            "Hello, World!": "hello-world",
            "The `check.sh` lanes": "the-checksh-lanes",
            "A [link](docs/x.md) and **bold**": "a-link-and-bold",
            "Under_score and snake_case": "under_score-and-snake_case",
            "Wi-Fi: set up (first run)": "wi-fi-set-up-first-run",
            "  Spaces  ": "spaces",
            "Über die Brücke": "über-die-brücke",
            "1. Numbered": "1-numbered",
            "_emphasis_ here": "emphasis-here",
        }
        for heading, want in cases.items():
            with self.subTest(heading):
                self.assertEqual(L.slug(heading), want)

    def test_anchors_of_a_text(self):
        text = (
            "# Title\n\n## Part\n\ntext\n\n## Part\n\n### Part ###\n\nSetext head\n----------\n\n"
            '```\n# not a heading\n```\n\n<a name="old-id"></a>\n'
        )
        self.assertEqual(
            L.anchors(text),
            {"title", "part", "part-1", "part-2", "setext-head", "old-id"},
        )

    def test_a_table_rule_or_list_dash_is_no_setext_heading(self):
        self.assertEqual(L.anchors("- item\n---\n"), set())
        self.assertEqual(L.anchors("| a |\n|---|\n"), set())


class ExtractionTests(unittest.TestCase):
    def dests(self, text):
        return [d for _, d in L.links_of(text)]

    def test_every_form(self):
        text = (
            '[a](one.md) and ![img](two.png "title") and <https://github.com/microNOTA/x>\n'
            '[ref link][r] and <a href="three.md">x</a> and https://micronota.io/page.\n\n'
            "[r]: four.md\n"
            "[a paren](five_(1).md) [angle](<six seven.md>)\n"
        )
        self.assertEqual(
            sorted(self.dests(text)),
            sorted(
                [
                    "one.md",
                    "two.png",
                    "https://github.com/microNOTA/x",
                    "three.md",
                    "https://micronota.io/page",
                    "four.md",
                    "five_(1).md",
                    "six seven.md",
                ]
            ),
        )

    def test_code_is_no_link(self):
        text = "`[a](gone.md)` and ``[b](gone2.md)``\n\n```md\n[c](gone3.md)\nhttps://bad.example.com\n```\n\n~~~\n[d](gone4.md)\n~~~\n[e](kept.md)\n"
        self.assertEqual(self.dests(text), ["kept.md"])

    def test_a_longer_fence_closes_only_with_a_fence_of_its_kind(self):
        text = "````\n```\n[a](gone.md)\n```\n````\n[b](kept.md)\n"
        self.assertEqual(self.dests(text), ["kept.md"])

    def test_line_numbers(self):
        text = "one\n\n[a](x.md)\n`code`\n[b](y.md)\n"
        self.assertEqual(L.links_of(text), [(3, "x.md"), (5, "y.md")])

    def test_task_list_boxes_and_plain_brackets_are_no_links(self):
        self.assertEqual(self.dests("- [ ] todo\n- [x] done\n[note] text\n"), [])

    def test_undefined_references(self):
        text = "[a][known] [b][missing] [c][]\n\n[known]: x.md\n[c]: y.md\n"
        self.assertEqual(L.undefined_references(text), [(1, "missing")])


class HostTests(unittest.TestCase):
    hosts = [("github.com", "/microNOTA"), ("micronota.io", ""), ("*.example.org", "")]

    def ok(self, url):
        return L.host_allowed(url, self.hosts)

    def test_host_and_prefix(self):
        self.assertTrue(self.ok("https://micronota.io/connect/"))
        self.assertTrue(self.ok("https://MicroNota.io"))
        self.assertTrue(self.ok("https://github.com/microNOTA"))
        self.assertTrue(self.ok("https://github.com/microNOTA/microNOTA/issues/1"))
        self.assertFalse(self.ok("https://github.com/microNOTAx/repo"))
        self.assertFalse(self.ok("https://github.com/other/repo"))
        self.assertFalse(self.ok("https://evil.micronota.io.example.com/"))
        self.assertFalse(self.ok("https://notmicronota.io/"))

    def test_prefix_is_compared_without_case(self):
        listed = [("github.com", "/micronota")]  # what read_hosts makes of `github.com/microNOTA`
        self.assertTrue(L.host_allowed("https://github.com/microNOTA/microNOTA/security/advisories/new", listed))
        self.assertTrue(L.host_allowed("https://github.com/micronota", listed))
        self.assertFalse(L.host_allowed("https://github.com/microNOTAx/repo", listed))
        self.assertFalse(L.host_allowed("https://github.com/other/microNOTA", listed))

    def test_a_listed_mixed_case_prefix_passes_a_link_in_the_same_case(self):
        tree = Tree(self, {"A.md": "[a](https://github.com/microNOTA/microNOTA/security/advisories/new)\n"})
        code, lines = tree.run()
        self.assertEqual(code, 0, lines)

    def test_wildcard_is_for_subdomains_only(self):
        self.assertTrue(self.ok("https://a.example.org/x"))
        self.assertFalse(self.ok("https://example.org/x"))
        self.assertFalse(self.ok("https://badexample.org/x"))


class CheckTests(unittest.TestCase):
    def problems(self, files, **kw):
        code, lines = Tree(self, files, **kw).run()
        return code, [line for line in lines if not line.startswith("links ")]

    def test_a_good_tree_passes(self):
        files = {
            "README.md": "# Top\n\n[docs](docs/a.md#part-one) [dir](docs/) [code](src/x.rs#L12-L20) [me](#top)\n"
            "[abs](/docs/a.md) ![shot](docs/images/s.png) <https://micronota.io/x>\n[mail](mailto:a@b.example)\n",
            "docs/a.md": "# A\n\n## Part one\n\n[up](../README.md#top) [self](a.md#a)\n",
            "docs/images/s.png": "x",
            "src/x.rs": "fn main() {}\n",
        }
        code, found = self.problems(files)
        self.assertEqual((code, found), (0, []))

    def test_summary_line(self):
        code, lines = Tree(self, {"a.md": "[x](b.md)\n", "b.md": "# B\n"}).run()
        self.assertEqual(code, 0)
        self.assertTrue(
            lines[-1].startswith("links ok: 2 Markdown files, 1 links"), lines[-1]
        )

    def test_missing_file_and_folder(self):
        code, found = self.problems(
            {"a.md": "[x](nope.md) [y](nodir/) [z](../outside.md)\n"}
        )
        self.assertEqual(code, 1)
        self.assertEqual(
            found,
            [
                "a.md:1: nope.md: no such public file or folder",
                "a.md:1: nodir/: no such public file or folder",
                "a.md:1: ../outside.md: leaves the tree",
            ],
        )

    def test_the_anchor_rule(self):
        files = {
            "a.md": "# A\n\n[ok](b.md#real) [bad](b.md#fake) [self bad](#nothing) [self ok](#a) [case](b.md#REAL)\n",
            "b.md": "## Real\n",
        }
        code, found = self.problems(files)
        self.assertEqual(code, 1)
        self.assertEqual(
            found,
            [
                "a.md:3: b.md#fake: no heading or anchor `fake` in b.md",
                "a.md:3: #nothing: no heading or anchor `nothing` in a.md",
            ],
        )

    def test_anchors_of_code_files_and_folders(self):
        files = {
            "a.md": "[line](x.rs#L3) [range](x.rs#L3-L9) [bad](x.rs#section) [dir](d/#top)\n",
            "x.rs": "\n",
            "d/f.txt": "x",
        }
        code, found = self.problems(files)
        self.assertEqual(code, 1)
        self.assertEqual(
            found,
            [
                "a.md:1: x.rs#section: a file takes only a line anchor (#L12)",
                "a.md:1: d/#top: a folder takes no anchor",
            ],
        )

    def test_percent_encoding_and_query(self):
        files = {
            "a.md": "[x](my%20file.md) [y](b.md?plain=1#sec)\n",
            "my file.md": "x",
            "b.md": "# Sec\n",
        }
        self.assertEqual(self.problems(files), (0, []))

    def test_absolute_links(self):
        text = (
            "[a](https://micronota.io/x) [b](https://docs.vendor.com/p) [c](https://sub.example.org/)\n"
            "[d](https://other.com/) [e](http://micronota.io/) [f](ftp://micronota.io/) [g](javascript:alert(1))\n"
            "[h](//micronota.io/x) [i](https://github.com/elsewhere/x)\n"
        )
        code, found = self.problems({"a.md": text})
        self.assertEqual(code, 1)
        self.assertEqual(
            found,
            [
                "a.md:2: https://other.com/: host not in tools/docs/hosts.txt",
                "a.md:2: http://micronota.io/: only https links (and mailto) are allowed",
                "a.md:2: ftp://micronota.io/: only https links (and mailto) are allowed",
                "a.md:2: javascript:alert(1): only https links (and mailto) are allowed",
                "a.md:3: //micronota.io/x: a protocol-relative link",
                "a.md:3: https://github.com/elsewhere/x: host not in tools/docs/hosts.txt",
            ],
        )

    def test_a_bare_url_in_prose_is_checked_and_in_code_is_not(self):
        code, found = self.problems(
            {"a.md": "see https://other.com/x, or `https://third.com`\n"}
        )
        self.assertEqual(code, 1)
        self.assertEqual(
            found, ["a.md:1: https://other.com/x: host not in tools/docs/hosts.txt"]
        )

    def test_a_reference_without_definition_and_an_empty_destination(self):
        code, found = self.problems({"a.md": "[a][gone] [b]()\n"})
        self.assertEqual(code, 1)
        self.assertEqual(
            found,
            [
                "a.md:1: [gone]: no such reference definition",
                "a.md:1: empty link destination",
            ],
        )

    def test_missing_host_list_is_a_configuration_error(self):
        tree = Tree(self, {"a.md": "x\n"})
        os.remove(os.path.join(tree.root, L.HOSTS))
        with self.assertRaises(L.ConfigError):
            L.run(tree.root, io.StringIO())
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(L.main(["--root", tree.root]), 2)

    def test_only_the_public_set_is_a_target(self):
        allow = "README.md\ndocs/pub.md\n"
        files = {
            "README.md": "[p](docs/pub.md) [q](docs/priv.md)\n",
            "docs/pub.md": "x\n",
            "docs/priv.md": "# P\n",
        }
        code, found = self.problems(files, allow=allow, git=True)
        self.assertEqual(code, 1)
        self.assertEqual(
            found, ["README.md:1: docs/priv.md: no such public file or folder"]
        )

    def test_private_markdown_is_not_read(self):
        allow = "README.md\n"
        files = {"README.md": "x\n", "docs/priv.md": "[bad](nowhere.md)\n"}
        self.assertEqual(self.problems(files, allow=allow, git=True), (0, []))

    def test_untracked_files_are_no_targets(self):
        tree = Tree(self, {"a.md": "[x](b.md)\n"}, git=True)
        with open(os.path.join(tree.root, "b.md"), "w") as f:
            f.write("x\n")
        code, lines = tree.run()
        self.assertEqual(code, 1)
        self.assertIn("a.md:1: b.md: no such public file or folder", lines)


class TodaysTreeTests(unittest.TestCase):
    def test_the_repository_passes(self):
        out = io.StringIO()
        code = L.run(REPO, out)
        self.assertEqual(code, 0, out.getvalue()[-2000:])

    def test_every_listed_host_is_https_plain_names(self):
        for host, prefix in L.read_hosts(REPO):
            self.assertRegex(host, r"\A(\*\.)?[a-z0-9.-]+\Z")
            self.assertNotIn("://", host + prefix)


if __name__ == "__main__":
    unittest.main()
