# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/release/licences.py: the licence expressions, the closure, the components and the notices file.

python3 -I -m unittest discover -s tools/release/tests -p 'test_licences.py'

Planted cases: every way a licence can be unknown or disallowed must make `run` report a problem and write no file, and the
shipped lock file and the project's own crates must pass.
"""

import importlib.util
import io
import json
import os
import re
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.dirname(HERE)
ROOT = os.path.dirname(os.path.dirname(RELEASE))

spec = importlib.util.spec_from_file_location(
    "licences", os.path.join(RELEASE, "licences.py")
)
licences = importlib.util.module_from_spec(spec)
spec.loader.exec_module(licences)

with open(os.path.join(ROOT, "components_esp32s3.lock"), encoding="utf-8") as fh:
    REAL_LOCK = fh.read()

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def package(name, licence, version="1.0.0", source=REGISTRY):
    return {
        "id": f"{name} {version}",
        "name": name,
        "version": version,
        "license": licence,
        "source": source,
    }


def metadata(packages, edges, root="firmware"):
    """packages: list of package dicts; edges: {name: [(dep name, kind)]} with kind None (normal), "build" or "dev"."""
    ids = {p["name"]: p["id"] for p in packages}
    nodes = []
    for p in packages:
        deps = [
            {"pkg": ids[d], "dep_kinds": [{"kind": kind, "target": None}]}
            for d, kind in edges.get(p["name"], [])
        ]
        nodes.append({"id": p["id"], "deps": deps})
    return {"packages": packages, "resolve": {"nodes": nodes, "root": ids[root]}}


def own(name="firmware"):
    return package(name, "GPL-3.0-or-later", source=None)


def good_meta():
    pkgs = [own(), package("serde", "MIT OR Apache-2.0"), package("tiny", "Zlib")]
    return metadata(pkgs, {"firmware": [("serde", None), ("tiny", None)]})


class Expressions(unittest.TestCase):
    def v(self, expr):
        return licences.verdict(expr)[0]

    def test_single_allowed_and_disallowed(self):
        self.assertEqual(self.v("MIT"), "ok")
        self.assertEqual(self.v("GPL-2.0-only"), "disallowed")
        self.assertEqual(self.v("LGPL-3.0-or-later"), "disallowed")

    def test_or_takes_any_allowed_side(self):
        self.assertEqual(self.v("GPL-2.0-only OR MIT"), "ok")
        self.assertEqual(self.v("MIT OR GPL-2.0-only"), "ok")
        self.assertEqual(self.v("GPL-2.0-only OR AGPL-3.0-only"), "disallowed")

    def test_and_needs_every_side(self):
        self.assertEqual(self.v("MIT AND Apache-2.0"), "ok")
        self.assertEqual(self.v("MIT AND GPL-2.0-only"), "disallowed")
        self.assertEqual(self.v("GPL-2.0-only AND MIT"), "disallowed")

    def test_and_binds_tighter_than_or_and_parentheses_group(self):
        self.assertEqual(self.v("MIT OR GPL-2.0-only AND AGPL-3.0-only"), "ok")
        self.assertEqual(
            self.v("(MIT OR GPL-2.0-only) AND AGPL-3.0-only"), "disallowed"
        )
        self.assertEqual(self.v("(MIT OR Apache-2.0) AND Unicode-3.0"), "ok")
        self.assertEqual(self.v("(MIT OR Apache-2.0) AND GPL-2.0-only"), "disallowed")

    def test_cargo_slash_means_or(self):
        self.assertEqual(self.v("MIT/Apache-2.0"), "ok")
        self.assertEqual(self.v("Apache-2.0 / MIT"), "ok")
        self.assertEqual(self.v("GPL-2.0-only/MIT"), "ok")
        self.assertEqual(self.v("GPL-2.0-only/AGPL-3.0-only"), "disallowed")

    def test_with_needs_an_allowed_exception(self):
        self.assertEqual(self.v("Apache-2.0 WITH LLVM-exception"), "ok")
        self.assertEqual(
            self.v("Apache-2.0 WITH Classpath-exception-2.0"), "disallowed"
        )
        self.assertEqual(self.v("GPL-2.0-only WITH LLVM-exception"), "disallowed")

    def test_unknown_is_none_empty_or_unreadable(self):
        for expr in (
            None,
            "",
            "   ",
            "MIT OR",
            "OR MIT",
            "(MIT",
            "MIT)",
            "MIT Apache-2.0",
            "MIT WITH",
            "MIT $ Apache-2.0",
        ):
            self.assertEqual(self.v(expr), "unknown", expr)

    def test_the_project_licence_only_for_its_own_crates(self):
        self.assertEqual(licences.verdict("GPL-3.0-or-later", own=True)[0], "ok")
        self.assertEqual(licences.verdict("GPL-3.0-or-later", own=False)[0], "disallowed")


class Closure(unittest.TestCase):
    def names(self, meta):
        return [p["name"] for p in licences.closure(meta, "firmware")]

    def test_only_normal_dependencies_reach_the_image(self):
        pkgs = [
            own(),
            package("a", "MIT"),
            package("b", "MIT"),
            package("c", "GPL-2.0-only"),
            package("d", "GPL-2.0-only"),
            package("deep", "MIT"),
        ]
        meta = metadata(
            pkgs,
            {
                "firmware": [("a", None), ("c", "build"), ("d", "dev")],
                "a": [("deep", None)],
                "c": [("b", None)],
            },
        )
        self.assertEqual(self.names(meta), ["a", "deep", "firmware"])

    def test_a_crate_reached_normally_and_by_build_counts(self):
        pkgs = [own(), package("a", "MIT")]
        meta = metadata(pkgs, {"firmware": [("a", "build"), ("a", None)]})
        meta["resolve"]["nodes"][0]["deps"] = [
            {"pkg": "a 1.0.0", "dep_kinds": [{"kind": "build"}, {"kind": None}]}
        ]
        self.assertEqual(self.names(meta), ["a", "firmware"])


class Run(unittest.TestCase):
    def go(self, meta, lock=REAL_LOCK):
        return licences.run(meta, lock, None)

    def test_the_good_case_passes_and_counts_each_expression(self):
        text, problems, counts = self.go(good_meta())
        self.assertEqual(problems, [])
        self.assertEqual(
            counts["MIT OR Apache-2.0"], 2
        )  # serde and the standard library row
        self.assertEqual(counts["Zlib"], 1)
        self.assertEqual(counts["GPL-3.0-or-later"], 1)
        self.assertIn(
            "| serde | 1.0.0 | MIT OR Apache-2.0 | https://crates.io/crates/serde/1.0.0 |",
            text,
        )
        self.assertIn("espressif/mdns", text)
        self.assertIn("ESP-IDF prebuilt libraries of esp_wifi (binary only)", text)

    def test_a_missing_licence_is_unknown(self):
        meta = metadata([own(), package("odd", None)], {"firmware": [("odd", None)]})
        text, problems, _ = self.go(meta)
        self.assertIsNone(text)
        self.assertEqual(len(problems), 1)
        self.assertIn("odd 1.0.0: unknown", problems[0])

    def test_an_unreadable_expression_is_unknown(self):
        meta = metadata(
            [own(), package("odd", "MIT OR")], {"firmware": [("odd", None)]}
        )
        self.assertIn("unknown", self.go(meta)[1][0])

    def test_a_disallowed_licence_is_named(self):
        meta = metadata(
            [own(), package("copyleft", "GPL-2.0-only")],
            {"firmware": [("copyleft", None)]},
        )
        text, problems, _ = self.go(meta)
        self.assertIsNone(text)
        self.assertIn("copyleft 1.0.0: disallowed", problems[0])

    def test_a_registry_crate_cannot_claim_the_projects_own_licence(self):
        meta = metadata(
            [own(), package("lookalike", "GPL-3.0-or-later")],
            {"firmware": [("lookalike", None)]},
        )
        self.assertIn("lookalike 1.0.0: disallowed", self.go(meta)[1][0])

    def test_a_disallowed_build_or_dev_dependency_is_not_in_the_image(self):
        meta = metadata(
            [own(), package("tool", "GPL-2.0-only")], {"firmware": [("tool", "build")]}
        )
        self.assertEqual(self.go(meta)[1], [])

    def test_git_dependencies_show_their_url(self):
        git = package(
            "fork", "MIT", source="git+https://example.org/fork.git?rev=abc#abc123"
        )
        meta = metadata([own(), git], {"firmware": [("fork", None)]})
        self.assertIn("https://example.org/fork.git?rev=abc#abc123", self.go(meta)[0])

    def test_the_notices_are_the_same_every_time(self):
        self.assertEqual(self.go(good_meta())[0], self.go(good_meta())[0])


class OtherNotices(unittest.TestCase):
    """The hand-written tables: the fonts, the data, the bootloaders, the artwork, the code written again, the test data."""

    def text(self):
        return licences.run(good_meta(), REAL_LOCK, None)[0]

    def test_every_notice_licence_has_its_text_or_names_only_a_sample(self):
        shipped = {
            n[: -len(".txt")]
            for n in os.listdir(os.path.join(ROOT, "LICENSES"))
            if n.endswith(".txt")
        }
        sampled = {"CC0-1.0", "MIT"}
        self.assertEqual(licences.NOTICE_LICENCES - shipped, sampled)
        used = {l for _h, _i, rows in licences.OTHER_NOTICES for _w, _a, l, _s in rows}
        self.assertLessEqual(used, licences.NOTICE_LICENCES)

    def test_the_rows_are_in_the_file_under_their_headings(self):
        text = self.text()
        for heading, _intro, rows in licences.OTHER_NOTICES:
            self.assertIn(f"\n## {heading}\n", text)
            for what, author, licence, source in rows:
                self.assertIn(f"| {what} | {author} | {licence} | {source} |", text)

    def test_the_named_third_parties_are_there(self):
        text = self.text()
        for needle in (
            "Not Jam Pixel",  # the logo's lettering (CC0)
            "image generator",  # the icons' drafts
            "EPD_1in54_V2.c",  # Waveshare's values
            "github.com/kuslota/InkBoy",
            "RFC 4791, RFC 5545 and RFC 6578",
            "Microsoft Corporation",
            "Google LLC",
            "creativecommons.org/licenses/by/4.0",
            "tools/release/locked/bootloader.bin",
            "GPL-3.0-or-later like the rest",  # SOURCE.txt
            "LicenseRef-tzdata-public-domain",
        ):
            self.assertIn(needle, text)

    def test_every_font_of_reuse_toml_is_credited_with_its_copyright_line(self):
        with open(os.path.join(ROOT, "REUSE.toml"), encoding="utf-8") as fh:
            reuse = fh.read()
        lines = re.findall(
            r'SPDX-FileCopyrightText = "([^"]+)"\nSPDX-License-Identifier = "(OFL-1\.1|WTFPL)"',
            reuse,
        )
        self.assertGreaterEqual(len(lines), 5)
        text = self.text()
        for line, licence in set(lines):
            author = re.sub(r" \(https?://[^)]*\)$", "", line)
            self.assertIn(f"| {author} | {licence} |", text, line)

    def test_a_row_with_an_unknown_licence_is_a_problem_and_no_file_is_written(self):
        bad = [("Odd", "", [("a thing", "someone", "Proprietary-1.0", "somewhere")])]
        self.assertEqual(len(licences.other_notice_problems(bad)), 1)
        self.assertEqual(licences.other_notice_problems([]), [])
        self.assertEqual(licences.other_notice_problems(), [])
        saved = licences.OTHER_NOTICES
        licences.OTHER_NOTICES = bad
        try:
            text, problems, _ = licences.run(good_meta(), REAL_LOCK, None)
        finally:
            licences.OTHER_NOTICES = saved
        self.assertIsNone(text)
        self.assertTrue(any("Proprietary-1.0" in p for p in problems))


class Components(unittest.TestCase):
    def lock(self, **versions):
        text = REAL_LOCK
        for name, version in versions.items():
            text = text.replace(
                f"    version: {licences.COMPONENTS[name.replace('__', '/')][0]}",
                f"    version: {version}",
                1,
            )
        return text

    def test_the_shipped_lock_passes(self):
        rows, problems = licences.component_rows(REAL_LOCK)
        self.assertEqual(problems, [])
        self.assertEqual(
            {r[0] for r in rows},
            {
                "espressif/esp_codec_dev",
                "espressif/esp_tinyusb",
                "TinyUSB",
                "espressif/mdns",
            },
        )

    def test_parse_lock_reads_components_and_idf_only(self):
        lock = licences.parse_lock(REAL_LOCK)
        self.assertEqual(lock["idf"], "6.0.3")
        self.assertEqual(lock["espressif/mdns"], "1.14.0")
        self.assertEqual(
            set(lock),
            {
                "espressif/esp_codec_dev",
                "espressif/esp_tinyusb",
                "espressif/mdns",
                "idf",
            },
        )

    def test_a_moved_version_is_flagged_for_review(self):
        _, problems = licences.component_rows(
            REAL_LOCK.replace("version: 1.14.0", "version: 1.15.0")
        )
        self.assertEqual(len(problems), 1)
        self.assertIn("espressif/mdns", problems[0])

    def test_a_new_component_is_unknown(self):
        extra = REAL_LOCK.replace(
            "  idf:\n",
            "  vendor/new_thing:\n    source:\n      type: service\n    version: 0.1.0\n  idf:\n",
        )
        _, problems = licences.component_rows(extra)
        self.assertEqual(len(problems), 1)
        self.assertIn("vendor/new_thing 0.1.0: unknown", problems[0])

    def test_a_table_entry_the_lock_no_longer_has_is_flagged(self):
        stripped = REAL_LOCK.replace("espressif/mdns", "espressif/other")
        problems = licences.component_rows(stripped)[1]
        self.assertTrue(
            any(
                "espressif/mdns is in the table but not in the lock" in p
                for p in problems
            )
        )

    def test_the_licence_text_reader_knows_two_licences_and_not_a_third(self):
        self.assertEqual(
            licences.licence_of_text("Apache License\nVersion 2.0, January 2004"),
            "Apache-2.0",
        )
        self.assertEqual(
            licences.licence_of_text(
                "The MIT License (MIT)\n\nPermission is hereby granted, free of charge, to"
            ),
            "MIT",
        )
        self.assertIsNone(
            licences.licence_of_text("GNU GENERAL PUBLIC LICENSE Version 2")
        )

    def test_a_cached_licence_that_disagrees_with_the_table_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = os.path.join(tmp, "service_x", "espressif__mdns_1.14.0_abcd1234")
            os.makedirs(folder)
            with open(os.path.join(folder, "LICENSE"), "w", encoding="utf-8") as fh:
                fh.write(
                    "The MIT License (MIT)\n\nPermission is hereby granted, free of charge, to any person"
                )
            old = os.environ.get("IDF_COMPONENT_CACHE_PATH")
            os.environ["IDF_COMPONENT_CACHE_PATH"] = tmp
            try:
                problems = licences.component_rows(REAL_LOCK)[1]
            finally:
                if old is None:
                    del os.environ["IDF_COMPONENT_CACHE_PATH"]
                else:
                    os.environ["IDF_COMPONENT_CACHE_PATH"] = old
        self.assertEqual(len(problems), 1)
        self.assertIn("espressif/mdns 1.14.0: its LICENSE reads 'MIT'", problems[0])


class Command(unittest.TestCase):
    def run_main(self, meta, *extra):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "meta.json")
            with open(path, "w", encoding="utf-8") as fh:
                json.dump(meta, fh)
            out = os.path.join(tmp, "sub", "THIRD-PARTY.md")
            err, so = io.StringIO(), io.StringIO()
            with redirect_stderr(err), redirect_stdout(so):
                code = licences.main(
                    [
                        "--metadata",
                        path,
                        "--out",
                        out,
                        "--idf-dir",
                        os.path.join(tmp, "none"),
                        *extra,
                    ]
                )
            written = os.path.isfile(out)
            body = None
            if written:
                with open(out, encoding="utf-8") as fh:
                    body = fh.read()
        return code, written, body, err.getvalue(), so.getvalue()

    def test_pass_writes_the_file_into_a_new_folder(self):
        code, written, body, _, out = self.run_main(good_meta())
        self.assertEqual((code, written), (0, True))
        self.assertTrue(body.startswith("# Third-party notices"))
        self.assertIn("entries in all", out)

    def test_failure_exits_1_names_the_crate_and_writes_nothing(self):
        meta = metadata(
            [own(), package("bad", "SSPL-1.0")], {"firmware": [("bad", None)]}
        )
        code, written, _, err, _ = self.run_main(meta)
        self.assertEqual((code, written), (1, False))
        self.assertIn("licences: bad 1.0.0: disallowed", err)

    def test_the_real_workspace_has_no_problem_in_its_own_crates(self):
        # The own crates' licence comes from the workspace table: it must be the one the allow-list names.
        with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as fh:
            self.assertIn(f'license = "{licences.OWN_LICENCE}"', fh.read())


if __name__ == "__main__":
    unittest.main()
