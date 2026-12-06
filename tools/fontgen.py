#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Generates the 1-bit font tables crates/ui/src/font/tables/<role>.rs .

Run from anywhere:  python3 tools/fontgen.py [--check] [--preview DIR] [--scale N]

Rasterises every role of the type scale from the font files in crates/ui/fonts/:
  Silkscreen and Space Grotesk through Pillow's FreeType binding (Space Grotesk is the variable
  file, the weight is set on its `wght` axis), Gohufont and Fusion Bold from their BDFs. Three render modes exist:
  "mono" (FreeType's monochrome hinter, no anti-aliasing), "aaNN" (the hinted 8-bit render,
  every pixel at NN % coverage or more is ink) and "unhintedNN" (the glyph rendered
  eight times larger, box-filtered down with the baseline on a pixel row, then thresholded at
  NN %; Pillow exposes no light hinting, this is the closest to it); The user picked one per
  role. A role may name a set of hand-corrected glyphs (FIXES) that replace the rendered ones.
Each role gets one file named after the role, never after the font, holding a `Table`
of `nota_ui::font`: the line metrics, a dense glyph index from the lowest code of its glyph set,
the two out-of-range characters (ellipsis, middle dot) as `extra`, and the bitmaps as rows of
ceil(w / 8) bytes, bit 7 leftmost. The output is run through rustfmt so `cargo fmt` leaves it alone
(the tzdb.py pattern).

--check    regenerates into memory and exits 1 when a committed table differs (or is missing).
--preview  writes enlarged PNGs for a person to judge : the type scale, the candidate
           sheet (the alternatives next to the chosen settings), and Home, Memos and
           Standby mocked from the same bitmaps (throwaway drawings for the font check only; the
           real layouts are the screen tasks').
Needs Python 3 and Pillow with FreeType (the dev machine's; no other dependency).
"""

import argparse
import math
import subprocess
import sys
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:
    sys.exit("fontgen.py needs Pillow (python3 -m pip install pillow)")

ROOT = Path(__file__).resolve().parent.parent
FONTS = ROOT / "crates" / "ui" / "fonts"
OUT = ROOT / "crates" / "ui" / "src" / "font" / "tables"
SCREEN = 200
CONTENT_X, CONTENT_W = 55, 139  # the content column with its 6 px padding (plan section 7.1)

ELLIPSIS = "\u2026"
MIDDLE_DOT = "\u00b7"
NOTDEF_PROBE = "\u0378"  # unassigned: renders the font's .notdef, the shape of a missing glyph
MONTHS = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec"
WEEKDAYS = "Mon Tue Wed Thu Fri Sat Sun"
DATE_WORDS = f"{MONTHS} {WEEKDAYS} Clock not set STANDBY"

# Glyph sets; `?` is in every set, it stands in for a
# character the face lacks.
SETS = {
    "ascii": "".join(chr(c) for c in range(0x20, 0x7F)) + ELLIPSIS + MIDDLE_DOT,
    "date": "".join(sorted(set("0123456789 :/%?" + DATE_WORDS))),
    # DISPLAY XL also draws `HELLO` of the hello screen (`H`, `E`, `L` are new, `O` was there).
    "date_xl": "".join(sorted(set("0123456789 :/%?" + DATE_WORDS + " HELLO"))),
    "number": "".join(sorted(set("0123456789%/: ?"))),
    # The recording timer, MM:SS; the space and `?` only keep the faces' shared invariants.
    "timer": "".join(sorted(set("0123456789: ?"))),
    # The faces that draw user text. German letters, typographic quotes
    # and dashes, `€` and `°`; anything else is folded to ASCII by `font/fold.rs` before the `?`.
    "text": "".join(chr(c) for c in range(0x20, 0x7F)) + ELLIPSIS + MIDDLE_DOT
    + "äöüÄÖÜß" + "‘’‚“”„«»" + "–—" + "€°",
}

# Font sources: name -> (file under crates/ui/fonts, kind, licence file).
SOURCES = {
    "silkscreen": ("silkscreen/Silkscreen-Regular.ttf", "truetype", "silkscreen/OFL.txt"),
    "spacegrotesk": ("spacegrotesk/SpaceGrotesk[wght].ttf", "truetype", "spacegrotesk/OFL.txt"),
    "jetbrainsmono-bold": ("jetbrainsmono/JetBrainsMono-Bold.ttf", "truetype", "jetbrainsmono/OFL.txt"),
    "gohufont-11": ("gohufont/gohufont-uni-11.bdf", "bdf", "gohufont/LICENSE.gohufont"),
    "fusion-bold-12": (
        "fusionbold/fusion-bold-pixel-12px-proportional-latin.bdf",
        "bdf",
        "fusionbold/LICENSE.fusionbold",
    ),
}


def spec(source, px, weight, glyph_set, tracking=0, mode="mono", fixes=None, umlauts=None):
    return {
        "source": source, "px": px, "weight": weight, "set": glyph_set, "tracking": tracking, "mode": mode,
        "fixes": fixes, "umlauts": umlauts,
    }


# Hand-corrected glyphs: set name -> char -> (advance, bearing_x, bearing_y, rows).
# The monochrome hinter snaps Space Grotesk's bold stems to 1 px at 11 and 12 px and collapses the
# diagonals of `w` into verticals (it reads as `nn`) and the `M` into 3 px corners over 1 px legs.
# These keep the font's advance and bearings and draw the letters with the 1 px strokes of the
# hinted neighbours; `bearing_y` counts from the line top.
FIXES = {
    # ROW 11 px 700: the hinted neighbours (`n`, `m`, `l`) have 1 px stems.
    "row11": {
        "w": (9, 0, 5, [
            "#...#...#",
            "#...#...#",
            "#..#.#..#",
            ".#.#.#.#.",
            ".#.#.#.#.",
            "..#...#..",
        ]),
        "W": (10, 0, 3, [
            "#...#...#",
            "#...#...#",
            "#...#...#",
            "#..#.#..#",
            "#..#.#..#",
            ".#.#.#.#.",
            ".#.#.#.#.",
            "..#...#..",
        ]),
        "M": (10, 1, 3, [
            "#......#",
            "##....##",
            "#.#..#.#",
            "#.#..#.#",
            "#..##..#",
            "#..##..#",
            "#......#",
            "#......#",
        ]),
    },
    # BODY 12 px 700: the hinted neighbours have 2 px stems.
    "body12": {
        "w": (9, 0, 6, [
            "##..#..##",
            "##..#..##",
            "##.#.#.##",
            ".#.#.#.#.",
            ".##...##.",
            ".##...##.",
        ]),
        "W": (11, 0, 4, [
            "##..##..##",
            "##..##..##",
            "##..##..##",
            ".#.#..#.#.",
            ".#.#..#.#.",
            ".#.#..#.#.",
            ".##....##.",
            ".##....##.",
        ]),
        "M": (11, 1, 4, [
            "##.....##",
            "###...###",
            "###...###",
            "##.#.#.##",
            "##.#.#.##",
            "##..#..##",
            "##.....##",
            "##.....##",
        ]),
    },
    # BODY 12 px: Fusion Bold has no `ß`, quotes, guillemets, dashes, `€` or `°`; drawn
    # with its 2 px strokes and the metrics of the neighbours (ASCII `'`, `,`, `-`, `<`, `C`).
    # The umlauts are composed from the base letters (`umlauts`).
    "body12text": {
        "ß": (8, 0, 4, [
            ".####..",
            "##..##.",
            "##..##.",
            "##.##..",
            "##..##.",
            "##...##",
            "##...##",
            "##..##.",
            "##.##..",
        ]),
        "\u2018": (5, 0, 4, [
            ".##",
            "##.",
            "##.",
        ]),
        "\u2019": (5, 0, 4, [
            ".##",
            ".##",
            "##.",
        ]),
        "\u201a": (5, 0, 12, [
            ".##",
            ".##",
            "##.",
        ]),
        "\u201c": (8, 0, 4, [
            ".##.##",
            "##.##.",
            "##.##.",
        ]),
        "\u201d": (8, 0, 4, [
            ".##.##",
            ".##.##",
            "##.##.",
        ]),
        "\u201e": (8, 0, 12, [
            ".##.##",
            ".##.##",
            "##.##.",
        ]),
        "\u00ab": (9, 0, 7, [
            "..##.##",
            ".##.##.",
            "##.##..",
            ".##.##.",
            "..##.##",
        ]),
        "\u00bb": (9, 0, 7, [
            "##.##..",
            ".##.##.",
            "..##.##",
            ".##.##.",
            "##.##..",
        ]),
        "\u2013": (9, 0, 9, [
            "########",
        ]),
        "\u2014": (12, 0, 9, [
            "###########",
        ]),
        "\u20ac": (8, 0, 4, [
            "..####.",
            ".##..##",
            "#####..",
            "##.....",
            "#####..",
            "##.....",
            ".##..##",
            "..####.",
        ]),
        "\u00b0": (6, 0, 4, [
            ".##.",
            "#..#",
            "#..#",
            ".##.",
        ]),
    },
    # TITLE 14 px: the monochrome hinter turns the quotes into 5 px clutter and `ß` into a
    # `B`; drawn with the 2 px strokes of the hinted letters. The umlauts are composed (`umlauts`).
    "title14text": {
        "ß": (9, 1, 4, [
            "..####..",
            ".##..##.",
            "##...##.",
            "##...##.",
            "##.####.",
            "##...###",
            "##....##",
            "##....##",
            "##...###",
            "##.####.",
        ]),
        "\u2018": (5, 0, 4, [
            ".##",
            "##.",
            "##.",
        ]),
        "\u2019": (5, 0, 4, [
            ".##",
            ".##",
            "##.",
        ]),
        "\u201a": (5, 0, 13, [
            ".##",
            ".##",
            "##.",
        ]),
        "\u201c": (8, 0, 4, [
            ".##.##",
            "##.##.",
            "##.##.",
        ]),
        "\u201d": (8, 0, 4, [
            ".##.##",
            ".##.##",
            "##.##.",
        ]),
        "\u201e": (8, 0, 13, [
            ".##.##",
            ".##.##",
            "##.##.",
        ]),
        "\u00ab": (9, 0, 8, [
            "..##.##",
            ".##.##.",
            "##.##..",
            ".##.##.",
            "..##.##",
        ]),
        "\u00bb": (9, 0, 8, [
            "##.##..",
            ".##.##.",
            "..##.##",
            ".##.##.",
            "##.##..",
        ]),
    },
}


# The type scale as the user chose it.
ROLES = {
    "label": spec("silkscreen", 8, 400, "text"),
    "body": spec("fusion-bold-12", 12, None, "text", fixes="body12text", umlauts=2),  # the user's pick; Space Grotesk 700 12 before
    "row": spec("gohufont-11", 11, None, "text"),  # the user's pick
    "title": spec("spacegrotesk", 14, 700, "text", fixes="title14text", umlauts=2),
    "number": spec("spacegrotesk", 22, 700, "number"),
    "display": spec("spacegrotesk", 44, 700, "date", -3, mode="aa50"),  # mono left 1 px spikes on every round glyph's apex
    "display_xl": spec("spacegrotesk", 60, 700, "date_xl", -4),
    "timer": spec("jetbrainsmono-bold", 44, None, "timer", mode="aa50"),  # the user's pick of the 44 / 48 / 52 candidates
}

# The candidates of the raster check (the first proposal, the alternatives, the user's choice marked
# CHOSEN), shown on the candidate sheet.
CANDIDATES = {
    "body": [
        ("12 700 MONO (CHOSEN)", ROLES["body"]),
        ("9 500 MONO (first proposal)", spec("spacegrotesk", 9, 500, "ascii")),
        ("9 500 AA50", spec("spacegrotesk", 9, 500, "ascii", mode="aa50")),
        ("9 700 MONO", spec("spacegrotesk", 9, 700, "ascii")),
    ],
    "row": [
        ("GOHUFONT 11 (CHOSEN)", ROLES["row"]),
        ("11 700 MONO (earlier pick)", spec("spacegrotesk", 11, 700, "ascii")),
        ("10 700 MONO (first proposal)", spec("spacegrotesk", 10, 700, "ascii")),
        ("10 700 AA50", spec("spacegrotesk", 10, 700, "ascii", mode="aa50")),
    ],
    "title": [
        ("14 700 MONO (CHOSEN)", ROLES["title"]),
        ("14 700 AA50", spec("spacegrotesk", 14, 700, "ascii", mode="aa50")),
    ],
    "display": [
        ("44 -3 (CHOSEN)", ROLES["display"]),
        ("56 -3 (first proposal)", spec("spacegrotesk", 56, 700, "date", -3)),
        ("48 -3", spec("spacegrotesk", 48, 700, "date", -3)),
        ("40 -2", spec("spacegrotesk", 40, 700, "date", -2)),
    ],
    "display_xl": [
        ("60 -4 (CHOSEN)", ROLES["display_xl"]),
        ("72 -4 (first proposal)", spec("spacegrotesk", 72, 700, "date", -4)),
        ("64 -4", spec("spacegrotesk", 64, 700, "date", -4)),
        ("56 -4", spec("spacegrotesk", 56, 700, "date", -4)),
    ],
}

# The ROW and BODY candidates of the fixup (ROW 11 mono read "super janky" in a review); shown with
# real row text on `row_candidates.png` / `body_candidates.png`. The user picked Gohufont 11 for ROW
# (the bold and 14 px cuts were on the sheet too) and kept BODY.
ROW_BODY_CANDIDATES = {
    "row": [
        ("GOHUFONT 11 (CHOSEN)", ROLES["row"]),
        ("11 700 MONO", spec("spacegrotesk", 11, 700, "ascii")),
        ("11 700 MONO + FIXED w W M", spec("spacegrotesk", 11, 700, "ascii", fixes="row11")),
        ("11 700 AA50", spec("spacegrotesk", 11, 700, "ascii", mode="aa50")),
        ("11 700 UNHINTED 50", spec("spacegrotesk", 11, 700, "ascii", mode="unhinted50")),
        ("11 700 UNHINTED 40", spec("spacegrotesk", 11, 700, "ascii", mode="unhinted40")),
        ("11 600 MONO", spec("spacegrotesk", 11, 600, "ascii")),
        ("11 600 UNHINTED 50", spec("spacegrotesk", 11, 600, "ascii", mode="unhinted50")),
        ("11 500 UNHINTED 40", spec("spacegrotesk", 11, 500, "ascii", mode="unhinted40")),
        ("10 700 MONO (first proposal)", spec("spacegrotesk", 10, 700, "ascii")),
        ("10 700 UNHINTED 50", spec("spacegrotesk", 10, 700, "ascii", mode="unhinted50")),
        ("12 700 MONO", spec("spacegrotesk", 12, 700, "ascii")),
        ("12 700 UNHINTED 50", spec("spacegrotesk", 12, 700, "ascii", mode="unhinted50")),
        ("12 600 MONO", spec("spacegrotesk", 12, 600, "ascii")),
        ("13 700 MONO", spec("spacegrotesk", 13, 700, "ascii")),
        ("13 700 UNHINTED 50", spec("spacegrotesk", 13, 700, "ascii", mode="unhinted50")),
    ],
    "body": [
        ("12 700 MONO (CHOSEN)", ROLES["body"]),
        ("12 700 MONO + FIXED w W M", spec("spacegrotesk", 12, 700, "ascii", fixes="body12")),
        ("12 700 AA50", spec("spacegrotesk", 12, 700, "ascii", mode="aa50")),
        ("12 700 UNHINTED 50", spec("spacegrotesk", 12, 700, "ascii", mode="unhinted50")),
        ("12 600 UNHINTED 50", spec("spacegrotesk", 12, 600, "ascii", mode="unhinted50")),
        ("12 600 MONO", spec("spacegrotesk", 12, 600, "ascii")),
        ("13 700 MONO", spec("spacegrotesk", 13, 700, "ascii")),
        ("13 700 UNHINTED 50", spec("spacegrotesk", 13, 700, "ascii", mode="unhinted50")),
    ],
}

# Real row text for the ROW and BODY sheets: two columns of three lines; the last is the longest title allowed (24).
ROW_BODY_SAMPLES = {
    "row": [["Memo 048", "Standup notes", "Call with Ana"], ["Groceries", "Weekly review", "Quarterly roadmap review"]],
    "body": [["Agreed on three", "milestones with Anna,", "demo on Friday"], ["Quick brown fox, 0123", "Memo 048 was moved", "Will swim Wednesday"]],
}

SAMPLES = {
    "label": "REC  NEXT  MENU  047 MEMOS  22 OCT 14:32  02:41  TODO",
    "body": "Agreed on three milestones with Anna, demo on Friday",
    "row": "Memo 048  Dentist, call back Monday  Q4 roadmap ideas",
    "title": "Delete memo 048?  No memos yet",
    "number": "12  3  82%  2/5",
    "display": "30 May 14:32",
    "display_xl": "30 May Wed",
    "timer": "59:59  08:36",
}

# The candidates of the recording timer (JetBrains Mono Bold), size and render mode.
TIMER_CANDIDATES = [
    (f"{px} {mode.upper()}", spec("jetbrainsmono-bold", px, None, "timer", mode=mode))
    for px in (44, 48, 52)
    for mode in ("mono", "aa50")
]


class Glyph:
    """One character: advance, the ink box relative to the pen at the line top, rows of bits."""

    def __init__(self, advance, bearing_x, bearing_y, rows):
        self.advance = advance
        self.bearing_x = bearing_x
        self.bearing_y = bearing_y
        self.rows = rows  # lists of bool of one length: the ink box only

    @property
    def w(self):
        return len(self.rows[0]) if self.rows else 0

    @property
    def h(self):
        return len(self.rows)

    def packed(self):
        out = bytearray()
        for row in self.rows:
            bits = row + [False] * (-len(row) % 8)
            for i in range(0, len(bits), 8):
                out.append(sum(1 << (7 - k) for k in range(8) if bits[i + k]))
        return bytes(out)


class Table:
    def __init__(self, ascent, descent, tracking, glyphs):
        self.ascent = ascent
        self.descent = descent
        self.tracking = tracking
        self.glyphs = glyphs  # dict char -> Glyph

    @property
    def line_height(self):
        return self.ascent + self.descent

    def bits_len(self):
        return sum(len(g.packed()) for g in self.glyphs.values())


def trimmed(advance, left, top, pixels):
    """A Glyph whose rows hold only the ink box of `pixels` (rows of bool placed at (left, top))."""
    rows = [y for y, row in enumerate(pixels) if any(row)]
    if not rows:
        return Glyph(advance, 0, 0, [])
    cols = [x for x in range(len(pixels[0])) if any(row[x] for row in pixels)]
    y0, y1, x0, x1 = rows[0], rows[-1] + 1, cols[0], cols[-1] + 1
    return Glyph(advance, left + x0, top + y0, [row[x0:x1] for row in pixels[y0:y1]])


SUPERSAMPLE = 8  # the enlargement of the "unhinted" render
OVERHANG = 2  # pixels left of the pen and right of the advance an unhinted glyph may reach into


def parse_mode(mode):
    """("mono", None), ("aa", threshold 0..255) or ("unhinted", threshold)."""
    if mode == "mono":
        return "mono", None
    for kind in ("aa", "unhinted"):
        if mode.startswith(kind) and mode[len(kind):].isdigit():
            return kind, math.ceil(int(mode[len(kind):]) * 255 / 100)
    sys.exit(f"unknown render mode {mode!r}")


def load_font(path, px, weight):
    font = ImageFont.truetype(str(path), px, layout_engine=ImageFont.Layout.BASIC)
    if weight is not None:
        try:
            font.set_variation_by_axes([weight])
        except OSError:
            pass  # a static file has no axis; its own weight is used
    return font


def render_pixels(font, big, ch, mode):
    """(left, top, rows of bool) of `ch` relative to the pen at the line top.

    `big` is the same font at SUPERSAMPLE times the size, used by the unhinted mode only.
    """
    kind, threshold = parse_mode(mode)
    if kind == "mono":
        mask, (left, top) = font.getmask2(ch, mode="1")
        ink = lambda v: v != 0  # noqa: E731
    elif kind == "aa":
        mask, (left, top) = font.getmask2(ch, mode="L")
        ink = lambda v: v >= threshold  # noqa: E731
    else:
        return render_unhinted(font, big, ch, threshold)
    w, h = mask.size
    return left, top, [[ink(mask.getpixel((x, y))) for x in range(w)] for y in range(h)]


def render_unhinted(font, big, ch, threshold):
    """The glyph drawn SUPERSAMPLE times larger with its baseline on a pixel row, box-filtered down."""
    k = SUPERSAMPLE
    ascent, descent = font.getmetrics()
    cells = math.ceil(big.getlength(ch) / k) + 2 * OVERHANG
    img = Image.new("L", (cells * k, (ascent + descent) * k), 0)
    ImageDraw.Draw(img).text((OVERHANG * k, ascent * k), ch, font=big, fill=255, anchor="ls")
    small = img.resize((cells, ascent + descent), Image.Resampling.BOX)
    rows = [[small.getpixel((x, y)) >= threshold for x in range(cells)] for y in range(ascent + descent)]
    return -OVERHANG, 0, rows


def raster_truetype(path, px, weight, chars, mode):
    font = load_font(path, px, weight)
    big = load_font(path, px * SUPERSAMPLE, weight) if parse_mode(mode)[0] == "unhinted" else None
    ascent, descent = font.getmetrics()
    notdef = render_pixels(font, big, NOTDEF_PROBE, mode)[2]
    glyphs = {}
    for ch in chars:
        left, top, pixels = render_pixels(font, big, ch, mode)
        if ch != " " and pixels == notdef:
            continue  # no glyph in the font: left out, the table's lookup answers "missing"
        glyphs[ch] = trimmed(round(font.getlength(ch)), left, top, pixels)
    return Table(ascent, descent, 0, glyphs)


UMLAUT_BASES = (("ä", "a"), ("ö", "o"), ("ü", "u"), ("Ä", "A"), ("Ö", "O"), ("Ü", "U"))


def compose_umlauts(table, dot):
    """`äöüÄÖÜ` made of the base letter and two `dot` px squares one pixel above it, `dot` px
    apart, centred on the letter (the hinted 2 px strokes keep their weight); replaces the face's own,
    whose dots the hinter merges (TITLE) or which it lacks (BODY)."""
    for target, base in UMLAUT_BASES:
        g = table.glyphs[base]
        top = g.bearing_y - 1 - dot
        span = 3 * dot
        if top < 0 or g.w < span:
            sys.exit(f"cannot compose {target!r}: top {top}, width {g.w} (span {span})")
        left = (g.w - span) // 2
        pixels = [[False] * g.w for _ in range(dot)] + [[False] * g.w] + [list(row) for row in g.rows]
        for y in range(dot):
            for x in list(range(left, left + dot)) + list(range(left + 2 * dot, left + 3 * dot)):
                pixels[y][x] = True
        table.glyphs[target] = trimmed(g.advance, g.bearing_x, top, pixels)


def apply_fixes(table, fixes):
    for ch, (advance, bearing_x, bearing_y, rows) in FIXES[fixes].items():
        pixels = [[c == "#" for c in row] for row in rows]
        table.glyphs[ch] = trimmed(advance, bearing_x, bearing_y, pixels)


def raster_bdf(path, chars):
    """A bitmap font's BDF."""
    wanted = {ord(c) for c in chars}
    ascent = descent = None
    glyphs = {}
    lines = iter(path.read_text(encoding="utf-8").splitlines())
    for line in lines:
        if line.startswith("FONT_ASCENT "):
            ascent = int(line.split()[1])
        elif line.startswith("FONT_DESCENT "):
            descent = int(line.split()[1])
        elif line.startswith("STARTCHAR"):
            code = dwidth = bbx = None
            rows = []
            for line in lines:
                if line.startswith("ENCODING "):
                    code = int(line.split()[1])
                elif line.startswith("DWIDTH "):
                    dwidth = int(line.split()[1])
                elif line.startswith("BBX "):
                    bbx = tuple(int(v) for v in line.split()[1:5])
                elif line == "BITMAP":
                    rows = [next(lines) for _ in range(bbx[1])]
                elif line == "ENDCHAR":
                    break
            if code in wanted:
                w, h, x, y = bbx
                pixels = [[(int(r, 16) >> (len(r) * 4 - 1 - i)) & 1 == 1 for i in range(w)] for r in rows]
                glyphs[chr(code)] = trimmed(dwidth, x, ascent - y - h, pixels)
    if ascent is None or descent is None:
        sys.exit(f"{path}: no FONT_ASCENT / FONT_DESCENT")
    return Table(ascent, descent, 0, glyphs)


def raster(s):
    file, kind, _ = SOURCES[s["source"]]
    chars = SETS[s["set"]]
    if kind == "truetype":
        table = raster_truetype(FONTS / file, s["px"], s["weight"], chars, s["mode"])
    else:
        table = raster_bdf(FONTS / file, chars)
    table.tracking = s["tracking"]
    if s["fixes"]:
        apply_fixes(table, s["fixes"])
    if s["umlauts"]:
        compose_umlauts(table, s["umlauts"])
    return table


# --- Rust output -------------------------------------------------------------------------------


# REUSE-IgnoreStart
SPDX_HEADER = [
    "// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors",
    "// SPDX-License-Identifier: GPL-3.0-or-later",
    "",
]
# REUSE-IgnoreEnd


def rust_glyph(glyph, offset):
    return f"Glyph::new({glyph.advance}, {glyph.bearing_x}, {glyph.bearing_y}, {glyph.w}, {glyph.h}, {offset})"


def rust_table(role, s, table):
    file, _, licence = SOURCES[s["source"]]
    name = role.upper()
    ascii_codes = sorted(ord(c) for c in table.glyphs if ord(c) < 0x80)
    first, last = ascii_codes[0], ascii_codes[-1]
    extra = sorted((ord(c), c) for c in table.glyphs if ord(c) >= 0x80)
    weight = f" weight {s['weight']}," if s["weight"] is not None else ""
    fixes = f", hand-corrected glyphs `{s['fixes']}`" if s["fixes"] else ""
    out = [
        *SPDX_HEADER,
        f"//! The {name} face `{file}` at {s['px']} px,{weight} glyph set",
        f"//! `{s['set']}`, render mode `{s['mode']}`, tracking {s['tracking']}{fixes}.",
        "//!",
        f"//! Generated by `tools/fontgen.py`; do not edit. The font's licence is `crates/ui/fonts/{licence}`.",
        "",
        "use crate::font::{Glyph, Table};",
        "",
        f"pub static {name}: Table = Table {{",
        f"    ascent: {table.ascent},",
        f"    descent: {table.descent},",
        f"    line_height: {table.line_height},",
        f"    tracking: {s['tracking']},",
        f"    first: {first:#x},",
        "    glyphs: &[",
    ]
    bits = bytearray()
    for code in range(first, last + 1):
        glyph = table.glyphs.get(chr(code))
        if glyph is None:
            out.append("        Glyph::MISSING,")
        else:
            out.append(f"        {rust_glyph(glyph, len(bits))},")
            bits += glyph.packed()
    out += ["    ],", "    extra: &["]
    for code, ch in extra:
        glyph = table.glyphs[ch]
        out.append(f"        ({code:#x}, {rust_glyph(glyph, len(bits))}),")
        bits += glyph.packed()
    out += ["    ],", "    bits: &["]
    for i in range(0, len(bits), 16):
        out.append("        " + " ".join(f"{b:#04x}," for b in bits[i : i + 16]))
    out += ["    ],", "};", ""]
    return rustfmt("\n".join(out))


def rustfmt(text):
    """The file as `cargo fmt` leaves it, so that formatting the workspace changes nothing."""
    done = subprocess.run(
        ["rustfmt", "--edition", "2021", "--config-path", str(ROOT / "rustfmt.toml")],
        input=text, capture_output=True, text=True, cwd=ROOT, check=False,
    )
    if done.returncode != 0:
        sys.exit(f"rustfmt failed: {done.stderr}")
    return done.stdout


# --- Preview -----------------------------------------------------------------------------


class Canvas:
    """A 1-bit picture, True = ink."""

    def __init__(self, w, h, ink=False):
        self.w, self.h = w, h
        self.px = [[ink] * w for _ in range(h)]

    def put(self, x, y, ink=True):
        if 0 <= x < self.w and 0 <= y < self.h:
            self.px[y][x] = ink

    def rect(self, x, y, w, h, ink=True):
        for yy in range(y, y + h):
            for xx in range(x, x + w):
                self.put(xx, yy, ink)

    def dotted_rule(self, x, y, w, ink=True):
        for xx in range(x, x + w, 2):
            self.put(xx, y, ink)

    def dots(self, x, y, w, h, step=4, ink=True):
        for yy in range(y, y + h, step):
            for xx in range(x, x + w, step):
                self.put(xx, yy, ink)

    def hatch(self, x, y, w, h, step=4, ink=True):
        for yy in range(y, y + h):
            for xx in range(x, x + w):
                if (xx + yy) % step == 0:
                    self.put(xx, yy, ink)

    def triangle_up(self, x, y, base=8, height=5, ink=True):
        for row in range(height):
            half = (base // 2) * (row + 1) // height
            self.rect(x + base // 2 - half, y + row, 2 * half, 1, ink)

    def text(self, table, x, y, s, ink=True):
        """Draws `s` with its line top at `y`; returns the pen x after it."""
        pen = x
        for i, ch in enumerate(s):
            glyph = table.glyphs.get(ch) or table.glyphs["?"]
            if i:
                pen += table.tracking
            for gy, row in enumerate(glyph.rows):
                for gx, bit in enumerate(row):
                    if bit:
                        self.put(pen + glyph.bearing_x + gx, y + glyph.bearing_y + gy, ink)
            pen += glyph.advance
        return pen

    def image(self, scale):
        img = Image.new("1", (self.w, self.h), 1)
        for y, row in enumerate(self.px):
            for x, bit in enumerate(row):
                if bit:
                    img.putpixel((x, y), 0)
        return img.resize((self.w * scale, self.h * scale), Image.Resampling.NEAREST)


def measure(table, s):
    width = sum((table.glyphs.get(ch) or table.glyphs["?"]).advance for ch in s)
    return width + table.tracking * (len(s) - 1) if s else 0


def fit(table, s, width):
    if measure(table, s) <= width:
        return s
    for n in range(len(s), 0, -1):
        cut = s[: n - 1] + ELLIPSIS
        if measure(table, cut) <= width:
            return cut
    return ""


def pair(canvas, label, x, y, glyph, text, ink=True):
    """A header or rail pair: an 8 px glyph slot, 2 px, a LABEL (plan section 7.1)."""
    mid = y + label.line_height // 2
    if glyph == "tri":
        canvas.triangle_up(x, mid - 2, ink=ink)
    elif glyph == "sq":
        canvas.rect(x + 1, mid - 3, 6, 6, ink)
    elif glyph == "sqsq":
        canvas.rect(x, mid - 3, 3, 6, ink)
        canvas.rect(x + 4, mid - 3, 3, 6, ink)
    elif glyph == "bar":
        canvas.rect(x, mid - 1, 8, 3, ink)
    return canvas.text(label, x + 10, y, text, ink) + 5


def shell(canvas, label, header_left, header_right, rail):
    """The header bar, the rail with the mark and the divider (plan section 7.1)."""
    canvas.rect(0, 0, SCREEN, 18, True)
    x = 4
    top = (18 - label.line_height) // 2
    for glyph, text in header_left:
        x = pair(canvas, label, x, top, glyph, text, ink=False)
    canvas.text(label, 194 - measure(label, header_right), top, header_right, ink=False)
    canvas.rect(0, 40, 4, 22, True)
    y = 40
    for glyph, text in rail:
        pair(canvas, label, 7, y, glyph, text)
        y += 11
    canvas.rect(48, 18, 1, SCREEN - 18, True)


def date_lines(canvas, display, x, y, lines):
    """The date big in two lines; returns the y below them."""
    for line in lines:
        canvas.text(display, x, y, line)
        y += display.ascent - display.ascent // 7
    return y


def mock_home(t, date=("30 May", "Wed")):
    label, display, number = t["label"], t["display"], t["number"]
    c = Canvas(SCREEN, SCREEN)
    shell(c, label, [("tri", "REC")], "HOME", [("sq", "NEXT"), ("bar", "MENU")])
    x0, w = CONTENT_X, CONTENT_W
    y = 22
    c.text(label, x0, y, "047 MEMOS")
    c.text(label, x0 + w - measure(label, "14:32"), y, "14:32")
    y = date_lines(c, display, x0 - 2, y + label.line_height + 4, date) + 4
    c.dots(x0, y, w, 12)
    y += 18
    cw = w // 3
    for i, (value, caption, placeholder) in enumerate([("12", "TASKS", True), ("3", "EVENTS", True), ("82", "BAT", False)]):
        x = x0 + i * cw
        if placeholder:
            c.hatch(x, y, cw - 6, number.line_height + label.line_height + 2)
            c.rect(x + 1, y + 1, measure(number, value) + 2, number.line_height, False)
            c.rect(x + 1, y + number.line_height + 1, measure(label, caption) + 2, label.line_height, False)
        c.text(number, x + 2, y, value)
        c.text(label, x + 2, y + number.line_height + 1, caption)
    return c


def mock_standby(t, date=("30 May", "Wed")):
    label, xl = t["label"], t["display_xl"]
    c = Canvas(SCREEN, SCREEN, ink=True)
    c.text(label, 6, 6, "STANDBY", False)
    c.text(label, 194 - measure(label, "82%"), 6, "82%", False)
    y = 6 + label.line_height + 10
    for line in date:
        c.text(xl, (SCREEN - measure(xl, line)) // 2, y, line, False)
        y += xl.ascent - xl.ascent // 7
    c.dots(6, y + 4, SCREEN - 12, 12, ink=False)
    c.text(label, 6, y + 24, "NEXT  10:00 STANDUP", False)
    c.hatch(6 + measure(label, "NEXT  10:00 STANDUP") + 6, y + 24, 24, label.line_height, ink=False)
    y = SCREEN - 6 - label.line_height
    x = pair(c, label, 6, y, "sq", "A+B  WAKE", ink=False)
    pair(c, label, x + 4, y, "bar", "A  REC", ink=False)
    return c


def mock_memos(t):
    label, row = t["label"], t["row"]
    c = Canvas(SCREEN, SCREEN)
    shell(c, label, [("sq", "OPEN"), ("sqsq", "DEL")], "047", [("sq", "NEXT"), ("bar", "BACK")])
    x0, w = CONTENT_X, CONTENT_W
    memos = [
        ("048", "22 Oct 14:32", "02:41", "Memo 048", True),
        ("047", "22 Oct 09:05", "00:37", "Dentist, call back Monday", False),
        ("046", "21 Oct 18:50", "12:03", "Q4 roadmap ideas", False),
        ("045", "21 Oct 08:12", "01:15", "Memo 045", False),
        ("044", "20 Oct 17:41", "04:58", "Groceries and the car", False),
    ]
    y = 22
    for i, (number, stamp, length, title, processing) in enumerate(memos):
        cursor = i == 0
        if cursor:
            c.rect(49, y, SCREEN - 49, 30, True)
        ink = not cursor
        right = x0 + w
        c.text(label, right - measure(label, length), y + 3, length, ink)
        if processing:
            c.hatch(right - measure(label, length) - 10, y + 4, 7, 7, step=3, ink=ink)
        c.text(label, x0, y + 3, fit(label, f"{number}  {stamp}", w - measure(label, length) - 14), ink)
        c.text(row, x0, y + 3 + label.line_height + 1, fit(row, title, w), ink)
        if not cursor:
            c.dotted_rule(x0, y + 29, w)
        y += 30
    for yy in range(24, 186, 2):
        c.put(197, yy)
    c.rect(195, 24, 4, 18, True)
    c.text(label, x0, 188, "MEMO 048   2 NEW")
    return c


def facts(table, text):
    return f"{table.line_height}PX LINE  {measure(table, text)}PX  {len(table.glyphs)} GLYPHS  {table.bits_len()}B"


def sheet(label, rows):
    """Caption lines in LABEL over sample lines: [(caption, table, text)] -> Canvas."""
    y = 4
    placed = []
    for caption, table, text in rows:
        placed.append((y, caption, table, text))
        y += label.line_height + 2 + table.line_height + 6
    width = 8 + max(max(measure(t, s), measure(label, c)) for _, c, t, s in placed)
    c = Canvas(max(width, 320), y)
    for y, caption, table, text in placed:
        c.text(label, 4, y, caption)
        c.text(table, 4, y + label.line_height + 2, text)
    return c


def type_scale(t):
    return sheet(t["label"], [(f"{r.upper()}  {facts(t[r], SAMPLES[r])}", t[r], SAMPLES[r]) for r in ROLES])


def candidates(label):
    rows = []
    for role, options in CANDIDATES.items():
        for name, s in options:
            table = raster(s)
            rows.append((f"{role.upper()}: {name}  {facts(table, SAMPLES[role])}", table, SAMPLES[role]))
    return sheet(label, rows)


def timer_candidates(label):
    """Every candidate of the recording timer, `59:59` and the ten digits, each with its facts."""
    rows = []
    for name, s in TIMER_CANDIDATES:
        table = raster(s)
        zero = table.glyphs["0"]
        caption = f"{name}  {facts(table, '59:59')}  ADVANCE {zero.advance}PX  DIGIT {zero.h}PX  COLON {table.glyphs[':'].h}PX"
        rows.append((caption, table, "59:59  08:36"))
        rows.append(("", table, "0123456789:"))
    return sheet(label, rows)


def timer_glyph_art(table, chars):
    """The bitmaps of `chars` as text, for checking the apex spikes and the colon by eye and by diff."""
    out = []
    for ch in chars:
        g = table.glyphs[ch]
        out.append(f"{ch}  advance {g.advance} box {g.w}x{g.h} bearing ({g.bearing_x},{g.bearing_y})")
        for row in g.rows:
            out.append("   " + "".join("#" if v else "." for v in row))
    return "\n".join(out)


def row_body_candidates(label, role):
    """One candidate per block: the caption, then the sample lines in two columns of CONTENT_W."""
    options = [(name, raster(s)) for name, s in ROW_BODY_CANDIDATES[role]]
    columns = ROW_BODY_SAMPLES[role]
    gap = 12
    lines = max(len(c) for c in columns)
    y = 4
    blocks = []
    for name, table in options:
        chars = sum(len(s) for c in columns for s in c)
        width = sum(measure(table, s) for c in columns for s in c)
        per_line = round(CONTENT_W * chars / width)
        longest = max(measure(table, s) for c in columns for s in c)
        caption = f"{name}  {table.line_height}PX LINE  {longest}PX WIDEST  {per_line} PER {CONTENT_W}PX  {table.bits_len()}B"
        blocks.append((y, caption, table))
        y += label.line_height + 2 + lines * table.line_height + 8
    width = max(4 + len(columns) * (CONTENT_W + gap), max(8 + measure(label, c) for _, c, _ in blocks))
    c = Canvas(width, y)
    for y, caption, table in blocks:
        c.text(label, 4, y, caption)
        for i, column in enumerate(columns):
            x = 4 + i * (CONTENT_W + gap)
            for j, s in enumerate(column):
                c.text(table, x, y + label.line_height + 2 + j * table.line_height, fit(table, s, CONTENT_W))
    return c


TEXT_FACES = ("label", "body", "row", "title")
NEW_CHARS = "äöüÄÖÜß ‘’‚“”„«» –— €°"
GLYPH_SAMPLES = [
    "„Anführungszeichen“ und ’s ‘q’ «x»",
    "Größe 12° – 5€ — Übung, Äpfel, Öl",
    "Straße: Müller & Söhne, grüßen Sie",
]


def glyph_sheet(tables, role):
    """One face with the new characters, a sentence set and the whole `text` set."""
    table, label = tables[role], tables["label"]
    rows = [(f"{role.upper()}  {facts(table, GLYPH_SAMPLES[0])}", table, NEW_CHARS)]
    rows += [("", table, text) for text in GLYPH_SAMPLES]
    rows += [("", table, SETS["text"][i : i + 40]) for i in range(0, len(SETS["text"]), 40)]
    return sheet(label, rows)


def write_glyph_sheets(tables, directory, scale):
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    for role in TEXT_FACES:
        path = directory / f"glyphs_{role}.png"
        glyph_sheet(tables, role).image(scale).save(path)
        print(f"wrote {path}")


def write_preview(tables, directory, scale):
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    sheets = {
        "type_scale": type_scale(tables),
        "candidates": candidates(tables["label"]),
        "timer_candidates": timer_candidates(tables["label"]),
        "row_candidates": row_body_candidates(tables["label"], "row"),
        "body_candidates": row_body_candidates(tables["label"], "body"),
        "home": mock_home(tables),
        "memos": mock_memos(tables),
        "standby": mock_standby(tables),
    }
    for name, canvas in sheets.items():
        canvas.image(scale).save(directory / f"{name}.png")
        print(f"wrote {directory / f'{name}.png'}")
    art = [f"== {name} ==\n{timer_glyph_art(raster(spec_), '035689:')}" for name, spec_ in TIMER_CANDIDATES]
    (directory / "timer_glyphs.txt").write_text("\n\n".join(art) + "\n")
    print(f"wrote {directory / 'timer_glyphs.txt'}")
    print(f"content column {CONTENT_W} px (151 px without padding), panel {SCREEN} px")
    for role, options in CANDIDATES.items():
        if role.startswith("display"):
            for name, s in options:
                table = raster(s)
                widest = max((measure(table, f"{d} {m}"), f"{d} {m}") for d in range(10, 32) for m in MONTHS.split())
                print(f"{role} {name}: widest date {widest[1]!r} {widest[0]} px, 'not set' {measure(table, 'not set')} px, cap height {table.glyphs['2'].h} px")


# --- Main --------------------------------------------------------------------------------------


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare with the committed tables, do not write")
    parser.add_argument("--preview", metavar="DIR", help="write the preview PNGs into DIR")
    parser.add_argument("--glyphs", metavar="DIR", help="write the glyph sheets of the faces that draw user text")
    parser.add_argument("--scale", type=int, default=4, help="preview enlargement (default 4)")
    args = parser.parse_args()

    tables = {role: raster(s) for role, s in ROLES.items()}
    files = {role: rust_table(role, ROLES[role], tables[role]) for role in ROLES}
    if args.check:
        stale = [r for r, text in files.items() if not (OUT / f"{r}.rs").is_file() or (OUT / f"{r}.rs").read_text() != text]
        if stale:
            sys.exit(f"stale font tables: {', '.join(stale)} (run python3 tools/fontgen.py)")
        print("font tables are up to date")
    else:
        OUT.mkdir(parents=True, exist_ok=True)
        for role, text in files.items():
            (OUT / f"{role}.rs").write_text(text)
    for role, table in tables.items():
        print(f"{role:11} {table.line_height:3} px line, {len(table.glyphs):3} glyphs, {table.bits_len():6} B bits")
    if args.preview:
        write_preview(tables, args.preview, args.scale)
    if args.glyphs:
        write_glyph_sheets(tables, args.glyphs, args.scale)


if __name__ == "__main__":
    main()
