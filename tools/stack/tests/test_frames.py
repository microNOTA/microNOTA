# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/stack/frames.py.

python3 -I -m unittest discover -s tools/stack/tests -p 'test_*.py'

The ELF is written by the tests: a `.stack_sizes` section, a symbol table and the string tables. Nothing here needs a
build, the toolchain or the board.
"""

import contextlib
import importlib.util
import io
import os
import struct
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "frames.py")

spec = importlib.util.spec_from_file_location("stack_frames", TOOL)
F = importlib.util.module_from_spec(spec)
sys.modules["stack_frames"] = F
spec.loader.exec_module(F)

PROGBITS, SYMTAB, STRTAB = 1, 2, 3
FUNC, OBJECT = 2, 1


def uleb(n):
    out = bytearray()
    while True:
        byte = n & 0x7F
        n >>= 7
        out.append(byte | (0x80 if n else 0))
        if not n:
            return bytes(out)


def make_elf(functions, frames=None, with_section=True):
    """A 32-bit little-endian ELF. functions: [(name, address)] as FUNC symbols; frames: [(address, bytes)] written
    to `.stack_sizes` (default: every function with the size 16)."""
    frames = [(a, 16) for _n, a in functions] if frames is None else frames
    stack = b"".join(struct.pack("<I", a) + uleb(s) for a, s in frames)
    strtab, symtab = b"\0", b"\0" * 16
    for name, addr in functions:
        symtab += struct.pack("<IIIBBH", len(strtab), addr, 4, (1 << 4) | FUNC, 0, 1)
        strtab += name.encode() + b"\0"
    names, shstr = {}, b"\0"
    for n in (".stack_sizes", ".symtab", ".strtab", ".shstrtab"):
        names[n] = len(shstr)
        shstr += n.encode() + b"\0"
    bodies = [(".symtab", SYMTAB, symtab, 4), (".strtab", STRTAB, strtab, 0)]
    if with_section:
        bodies.insert(0, (".stack_sizes", PROGBITS, stack, 0))
    bodies.append((".shstrtab", STRTAB, shstr, 0))
    data, headers = bytearray(b"\0" * 52), [(0,) * 10]
    for i, (name, kind, body, link) in enumerate(bodies, 1):
        headers.append(
            (
                names[name],
                kind,
                0,
                0,
                len(data),
                len(body),
                0,
                0,
                1,
                16 if kind == SYMTAB else 0,
            )
        )
        data += body
    strndx = len(bodies)
    symndx = [b[0] for b in bodies].index(".strtab") + 1
    headers = [
        h if h[1] != SYMTAB else h[:6] + (symndx,) + h[7:] for h in headers
    ]  # sh_link of the symbol table is the string table
    shoff = len(data)
    for h in headers:
        data += struct.pack("<10I", *h)
    ident = b"\x7fELF" + bytes([1, 1, 1]) + b"\0" * 9
    data[0:16] = ident
    struct.pack_into("<HHIIIII", data, 16, 2, 94, 1, 0, 0, shoff, 0)
    struct.pack_into("<HHHHHH", data, 40, 52, 0, 0, 40, len(headers), strndx)
    return bytes(data)


class UlebTests(unittest.TestCase):
    def test_multi_byte(self):
        self.assertEqual(F.uleb128(uleb(4560), 0), (4560, 2))
        self.assertEqual(F.uleb128(b"x" + uleb(16), 1), (16, 2))

    def test_truncated(self):
        with self.assertRaises(F.FramesError):
            F.uleb128(b"\x80", 0)


class DemangleTests(unittest.TestCase):
    def test_legacy_path_without_the_hash(self):
        name = "_ZN4core3fmt5write17h0123456789abcdefE"
        self.assertEqual(F.demangle(name), "core::fmt::write")

    def test_legacy_escapes(self):
        seg = "_$LT$alloc..vec..Vec$LT$T$GT$$u20$as$GT$"
        name = f"_ZN{len(seg)}{seg}4drop17h0123456789abcdefE"
        self.assertEqual(F.demangle(name), "<alloc::vec::Vec<T> as>::drop")

    def test_other_names_stay(self):
        for name in ("memcpy", "_RNvCs1_8firmware4main", "_ZN3foo"):
            self.assertEqual(F.demangle(name), name)


class RustfiltTests(unittest.TestCase):
    def with_stub(self, script):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        exe = os.path.join(d.name, "rustfilt")
        with open(exe, "w") as f:
            f.write("#!/bin/sh\n" + script + "\n")
        os.chmod(exe, 0o755)
        old = os.environ["PATH"]
        os.environ["PATH"] = d.name
        self.addCleanup(os.environ.__setitem__, "PATH", old)

    def test_its_lines_replace_the_names_and_the_crate_id_goes(self):
        self.with_stub('while read n; do echo "firmware[7a1f0304fabd3b7f]::${n#_R}"; done')
        self.assertEqual(
            F.demangle_all(["_Rmain", "_Rrun"]), ["firmware::main", "firmware::run"]
        )

    def test_a_failing_or_short_answer_falls_back_to_the_legacy_reader(self):
        names = ["_ZN4core3fmt5write17h0123456789abcdefE", "memcpy"]
        for script in ("exit 1", "echo one"):
            self.with_stub(script)
            self.assertEqual(F.demangle_all(names), ["core::fmt::write", "memcpy"])

    def test_not_asked_for_it_is_not_called(self):
        self.with_stub("echo called; exit 0")
        self.assertEqual(F.demangle_all(["x"], use_rustfilt=False), ["x"])


class FramesTests(unittest.TestCase):
    def test_sorted_largest_first_with_names(self):
        elf = make_elf(
            [
                ("small", 0x42000100),
                ("_ZN3foo3bar17h0123456789abcdefE", 0x42000200),
                ("big", 0x42000300),
            ],
            frames=[(0x42000100, 16), (0x42000200, 4560), (0x42000300, 2784)],
        )
        self.assertEqual(
            F.frames(elf, use_rustfilt=False),
            [(4560, "foo::bar"), (2784, "big"), (16, "small")],
        )

    def test_an_address_without_a_symbol_is_shown_as_the_address(self):
        elf = make_elf([("f", 0x42000100)], frames=[(0x42000100, 8), (0x42000104, 32)])
        self.assertEqual(F.frames(elf, use_rustfilt=False)[0], (32, "<0x42000104>"))

    def test_no_section_is_an_error_not_an_empty_list(self):
        with self.assertRaises(F.FramesError) as e:
            F.frames(
                make_elf([("f", 0x42000100)], with_section=False), use_rustfilt=False
            )
        self.assertIn("emit-stack-sizes", str(e.exception))

    def test_an_empty_section_lists_nothing(self):
        self.assertEqual(
            F.frames(make_elf([("f", 0x42000100)], frames=[]), use_rustfilt=False), []
        )

    def test_a_truncated_section_is_an_error(self):
        with self.assertRaises(F.FramesError):
            F.read_entries(b"\x00\x01\x02")

    def test_not_an_elf(self):
        with self.assertRaises(F.FramesError):
            F.frames(b"not an elf at all" * 4)


class SelectTests(unittest.TestCase):
    FOUND = [
        (4560, "firmware::executor::spawn"),
        (4144, "core::slice::sort"),
        (2784, "nota_core::app::App::handle"),
        (8, "x"),
    ]

    def test_the_named_frames_come_first_and_the_largest_overall_second(self):
        first, overall = F.select(self.FOUND, ("nota_core::app", "executor"), 10, 0)
        self.assertEqual(
            [n for _s, n in first],
            ["firmware::executor::spawn", "nota_core::app::App::handle"],
        )
        self.assertEqual(overall[0][1], "firmware::executor::spawn")
        self.assertEqual(len(overall), 4)

    def test_top_and_minimum(self):
        first, overall = F.select(self.FOUND, ("nota_core::app",), 1, 100)
        self.assertEqual(first, [(2784, "nota_core::app::App::handle")])
        self.assertEqual(overall, [(4560, "firmware::executor::spawn")])


class CommandTests(unittest.TestCase):
    def run_tool(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = F.main(list(args))
        return code, out.getvalue(), err.getvalue()

    def test_prints_both_lists(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "fw.elf")
            with open(path, "wb") as f:
                f.write(
                    make_elf(
                        [("_ZN4core3fmt5write17h0123456789abcdefE", 0x42000100)],
                        frames=[(0x42000100, 4560)],
                    )
                )
            code, out, _err = self.run_tool(
                path, "--no-rustfilt", "--first", "core::fmt"
            )
        self.assertEqual(code, 0)
        self.assertIn("1 functions with a frame", out)
        self.assertEqual(out.count("   4560  core::fmt::write"), 2)

    def test_a_build_without_the_section_fails_with_the_hint(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "fw.elf")
            with open(path, "wb") as f:
                f.write(make_elf([("f", 0x42000100)], with_section=False))
            code, out, err = self.run_tool(path, "--no-rustfilt")
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("emit-stack-sizes", err)

    def test_a_missing_file(self):
        code, _out, err = self.run_tool("/nonexistent/fw.elf")
        self.assertEqual(code, 2)
        self.assertIn("frames:", err)


if __name__ == "__main__":
    unittest.main()
