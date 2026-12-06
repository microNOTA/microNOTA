# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/docs/shots.py: the PNG reader (all five filters), the writer, the 2x enlargement, the list file, the
check's verdicts (a different pixel, a missing or an unlisted image) and the committed images of this tree.

python3 -I -m unittest discover -s tools/docs/tests -p 'test_*.py'
"""

import hashlib
import importlib.util
import io
import os
import shutil
import struct
import sys
import tempfile
import unittest
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
DOCS_DIR = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(DOCS_DIR))

spec = importlib.util.spec_from_file_location(
    "shots", os.path.join(DOCS_DIR, "shots.py")
)
S = importlib.util.module_from_spec(spec)
sys.modules["shots"] = S
spec.loader.exec_module(S)

PICTURE = [
    [1, 0, 0, 1, 1, 0, 1, 0, 1, 1],
    [0, 0, 1, 1, 0, 0, 0, 1, 1, 0],
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
]


def png_with_filters(rows, kinds):
    """A PNG whose row `y` is stored with filter `kinds[y]` (the reader must undo it)."""
    width = len(rows[0])
    packed = []
    for row in rows:
        b = bytearray((width + 7) // 8)
        for x, bit in enumerate(row):
            if bit:
                b[x >> 3] |= 0x80 >> (x & 7)
        packed.append(bytes(b))
    raw, prev = bytearray(), bytes(len(packed[0]))
    for y, cur in enumerate(packed):
        out = bytearray()
        for x, value in enumerate(cur):
            left = cur[x - 1] if x else 0
            up = prev[x]
            upleft = prev[x - 1] if x else 0
            base = [0, left, up, (left + up) // 2, S.paeth(left, up, upleft)][kinds[y]]
            out.append((value - base) & 255)
        raw += bytes([kinds[y]]) + out
        prev = cur
    header = struct.pack(">IIBBBBB", width, len(rows), 1, 0, 0, 0, 0)
    return (
        S.SIGNATURE
        + S.chunk(b"IHDR", header)
        + S.chunk(b"IDAT", zlib.compress(bytes(raw)))
        + S.chunk(b"IEND", b"")
    )


class PngTests(unittest.TestCase):
    def test_round_trip(self):
        data = S.encode(10, 4, PICTURE)
        self.assertEqual(S.decode(data), (10, 4, PICTURE))

    def test_every_filter_is_undone(self):
        for kinds in ([0, 1, 2, 3], [4, 4, 4, 4], [3, 2, 1, 0], [1, 1, 1, 1]):
            with self.subTest(kinds):
                self.assertEqual(
                    S.decode(png_with_filters(PICTURE, kinds)), (10, 4, PICTURE)
                )

    def test_encoding_is_deterministic(self):
        a = S.encode(10, 4, PICTURE)
        self.assertEqual(a, S.encode(10, 4, [list(r) for r in PICTURE]))
        self.assertEqual(
            hashlib.sha256(a).digest(),
            hashlib.sha256(S.encode(10, 4, PICTURE)).digest(),
        )

    def test_enlargement_is_nearest_neighbour(self):
        width, height, rows = S.scale(10, 4, PICTURE)
        self.assertEqual((width, height), (20, 8))
        for y in range(8):
            for x in range(20):
                self.assertEqual(rows[y][x], PICTURE[y // 2][x // 2])

    def test_bad_files_are_refused(self):
        good = S.encode(10, 4, PICTURE)
        for label, data in {
            "no signature": b"hello",
            "bad crc": good[:20] + bytes([good[20] ^ 1]) + good[21:],
            "truncated": good[:-12],
        }.items():
            with self.subTest(label), self.assertRaises(S.PngError):
                S.decode(data)

    def test_other_formats_are_refused(self):
        header = struct.pack(">IIBBBBB", 2, 2, 8, 0, 0, 0, 0)
        data = (
            S.SIGNATURE
            + S.chunk(b"IHDR", header)
            + S.chunk(b"IDAT", zlib.compress(bytes(6)))
            + S.chunk(b"IEND", b"")
        )
        with self.assertRaises(S.PngError):
            S.decode(data)


class TreeTests(unittest.TestCase):
    def make(
        self, listing="shot-a first\nshot-b second\n", goldens=("shot-a", "shot-b")
    ):
        root = tempfile.mkdtemp(prefix="shots-test-")
        self.addCleanup(shutil.rmtree, root, True)
        os.makedirs(os.path.join(root, S.GOLDEN_DIR))
        os.makedirs(os.path.join(root, "tools", "docs"))
        with open(os.path.join(root, S.LIST), "w") as f:
            f.write("# a comment\n" + listing)
        for n, name in enumerate(goldens):
            rows = [[(x + y + n) % 2 for x in range(8)] for y in range(8)]
            with open(os.path.join(root, S.GOLDEN_DIR, name + ".png"), "wb") as f:
                f.write(S.encode(8, 8, rows))
        return root

    def run_main(self, root, *args):
        out = io.StringIO()
        code = S.main(["--root", root, *args], out)
        return code, out.getvalue()

    def test_write_then_check(self):
        root = self.make()
        self.assertEqual(self.run_main(root)[0], 0)
        code, text = self.run_main(root, "--check")
        self.assertEqual(code, 0, text)
        self.assertIn("shots ok: 2 images", text)
        with open(os.path.join(root, S.IMAGE_DIR, "first.png"), "rb") as f:
            self.assertEqual(S.decode(f.read())[:2], (16, 16))

    def test_writing_twice_gives_the_same_bytes(self):
        root = self.make()
        self.run_main(root)
        path = os.path.join(root, S.IMAGE_DIR, "first.png")
        with open(path, "rb") as f:
            first = f.read()
        self.run_main(root)
        with open(path, "rb") as f:
            self.assertEqual(f.read(), first)

    def test_check_finds_a_changed_pixel(self):
        root = self.make()
        self.run_main(root)
        path = os.path.join(root, S.IMAGE_DIR, "second.png")
        with open(path, "rb") as f:
            width, height, rows = S.decode(f.read())
        rows[5][7] ^= 1
        with open(path, "wb") as f:
            f.write(S.encode(width, height, rows))
        code, text = self.run_main(root, "--check")
        self.assertEqual(code, 1)
        self.assertIn(
            "docs/images/second.png: is not crates/ui-snapshots/golden/shot-b.png at 2x",
            text,
        )

    def test_check_finds_a_changed_golden(self):
        root = self.make()
        self.run_main(root)
        rows = [[1] * 8 for _ in range(8)]
        with open(os.path.join(root, S.GOLDEN_DIR, "shot-a.png"), "wb") as f:
            f.write(S.encode(8, 8, rows))
        code, text = self.run_main(root, "--check")
        self.assertEqual(code, 1)
        self.assertIn("docs/images/first.png: is not", text)

    def test_check_finds_a_wrong_size(self):
        root = self.make()
        self.run_main(root)
        with open(os.path.join(root, S.IMAGE_DIR, "first.png"), "wb") as f:
            f.write(S.encode(8, 8, [[0] * 8] * 8))
        self.assertEqual(self.run_main(root, "--check")[0], 1)

    def test_check_finds_a_missing_image_and_a_stray_one(self):
        root = self.make()
        self.run_main(root)
        os.remove(os.path.join(root, S.IMAGE_DIR, "first.png"))
        shutil.copy(
            os.path.join(root, S.IMAGE_DIR, "second.png"),
            os.path.join(root, S.IMAGE_DIR, "stray.png"),
        )
        code, text = self.run_main(root, "--check")
        self.assertEqual(code, 1)
        self.assertIn("docs/images/first.png: missing", text)
        self.assertIn(
            "docs/images/stray.png: no line of tools/docs/shots.txt makes it", text
        )

    def test_check_finds_a_missing_golden_and_a_garbled_image(self):
        root = self.make(goldens=("shot-a",))
        code, text = self.run_main(root)
        self.assertEqual(code, 1)
        self.assertIn("shot-b.png", text)
        root = self.make()
        self.run_main(root)
        with open(os.path.join(root, S.IMAGE_DIR, "first.png"), "wb") as f:
            f.write(b"not a png")
        code, text = self.run_main(root, "--check")
        self.assertEqual(code, 1)
        self.assertIn("docs/images/first.png: unreadable", text)
        os.remove(os.path.join(root, S.GOLDEN_DIR, "shot-b.png"))
        code, text = self.run_main(root, "--check")
        self.assertIn("shot-b.png: cannot read the golden", text)

    def test_a_bad_list_is_refused(self):
        for label, listing in {
            "one word": "only-one\n",
            "three words": "a b c\n",
            "bad name": "Shot-A first\n",
            "path in a name": "../shot-a first\n",
            "image twice": "shot-a same\nshot-b same\n",
            "golden twice": "shot-a one\nshot-a two\n",
            "empty": "",
        }.items():
            with self.subTest(label):
                root = self.make(listing=listing)
                code, text = self.run_main(root, "--check")
                self.assertEqual(code, 1)
                self.assertIn("tools/docs/shots.txt", text)


class TodaysTreeTests(unittest.TestCase):
    def test_the_committed_images_match_their_goldens(self):
        out = io.StringIO()
        self.assertEqual(S.main(["--root", REPO, "--check"], out), 0, out.getvalue())

    def test_the_list_names_real_goldens_of_the_device_size(self):
        for golden, _ in S.read_list(REPO):
            with open(os.path.join(REPO, S.GOLDEN_DIR, golden + ".png"), "rb") as f:
                width, height, _ = S.decode(f.read())
            self.assertEqual((width, height), (200, 200), golden)

    def test_the_list_shows_several_screens(self):
        self.assertGreaterEqual(len(S.read_list(REPO)), 8)


if __name__ == "__main__":
    unittest.main()
