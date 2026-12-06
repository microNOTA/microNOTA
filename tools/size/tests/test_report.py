# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/size/report.py.

python3 -I -m unittest discover -s tools/size/tests -p 'test_*.py'

The ELF and the `ar` archive are written by the tests (a few sections and symbols), the records and the git
history are made in a temporary directory; nothing here needs a build or the board.
"""

import contextlib
import importlib.util
import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "report.py")

spec = importlib.util.spec_from_file_location("size_report", TOOL)
R = importlib.util.module_from_spec(spec)
sys.modules["size_report"] = R
spec.loader.exec_module(R)

KIB = 1024
PROGBITS, SYMTAB, STRTAB, NOBITS = 1, 2, 3, 8
FUNC, OBJECT, FILE = 2, 1, 4
GLOBAL, LOCAL = 1, 0


def make_elf(sections, symbols):
    """A 32-bit little-endian ELF. sections: [(name, type, addr, size)]; symbols: [(name, addr, size, kind, section
    name or None, bind)] where kind FILE names a file and the symbols after it are its."""
    names, strtab, symtab = b"\0", b"\0", b""
    secs = [
        (0, 0, 0, 0, 0, 0, 0, 0)
    ]  # name, type, addr, offset, size, link, info, entsize
    blobs = []
    pos = 52
    index = {}
    for name, kind, addr, size in sections:
        index[name] = len(secs)
        n_off = len(names)
        names += name.encode() + b"\0"
        secs.append((n_off, kind, addr, pos, size, 0, 0, 0))
    symtab += b"\0" * 16
    for name, addr, size, kind, section, bind in symbols:
        s_off = len(strtab)
        strtab += name.encode() + b"\0"
        shndx = index[section] if section else 0xFFF1
        symtab += struct.pack(
            "<IIIBBH", s_off, addr, size, (bind << 4) | kind, 0, shndx
        )
    for blob_name, blob, kind, link, entsize in (
        (".symtab", symtab, SYMTAB, 0, 16),
        (".strtab", strtab, STRTAB, 0, 0),
    ):
        index[blob_name] = len(secs)
        n_off = len(names)
        names += blob_name.encode() + b"\0"
        blobs.append((blob, len(secs)))
        secs.append((n_off, kind, 0, 0, len(blob), link, 0, entsize))
    shstr_off = len(names)
    names += b".shstrtab\0"
    shstr_index = len(secs)
    secs.append((shstr_off, STRTAB, 0, 0, len(names), 0, 0, 0))
    body = b""
    fixed = []
    for i, sec in enumerate(secs):
        fixed.append(list(sec))
    for blob, i in blobs:
        fixed[i][3] = 52 + len(body)
        body += blob
    fixed[index[".symtab"]][5] = index[".strtab"]
    fixed[shstr_index][3] = 52 + len(body)
    body += names
    shoff = 52 + len(body)
    table = b""
    for n_off, kind, addr, off, size, link, info, entsize in fixed:
        table += struct.pack(
            "<10I", n_off, kind, 0, addr, off, size, link, info, 4, entsize
        )
    head = struct.pack(
        "<16sHHIIIIIHHHHHH",
        b"\x7fELF\x01\x01\x01" + b"\0" * 9,
        2,
        0x5E,
        1,
        0,
        0,
        shoff,
        0,
        52,
        0,
        0,
        40,
        len(secs),
        shstr_index,
    )
    return head + body + table


def make_archive(members):
    """An `ar` archive of (member name, ELF bytes), with the long-name table used for names over 15 characters."""
    longnames, entries = b"", []
    for name, body in members:
        if len(name) > 15:
            ref = "/" + str(len(longnames))
            longnames += name.encode() + b"/\n"
            entries.append((ref, body))
        else:
            entries.append((name + "/", body))
    out = b"!<arch>\n"
    if longnames:
        entries.insert(0, ("//", longnames))
    for name, body in entries:
        out += (
            f"{name:<16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(body):<10}`\n".encode()
            + body
        )
        if len(body) & 1:
            out += b"\n"
    return out


def object_with(*symbols):
    """An archive member: .text holding the given (name, size) functions and (name, size) local objects as `d:`."""
    sections = [(".text", PROGBITS, 0, 0x10000)]
    syms, addr = [], 0
    for name, size in symbols:
        syms.append((name, addr, size, FUNC, ".text", GLOBAL))
        addr += size
    return make_elf(sections, syms)


def firmware_elf(alpha=0x4000, extra_text=0):
    """An image-like ELF: flash code with two Rust crates, a C component, a symbol nobody owns and a gap; rodata with
    one crate's table; zeroed RAM with one symbol."""
    text_size = 0x20000 + extra_text
    sections = [
        (".flash.text", PROGBITS, 0x42000020, text_size),
        (".flash.rodata", PROGBITS, 0x3C000020, 0x4000),
        (".dram0.bss", NOBITS, 0x3FC90000, 0x2000),
        (".ext_ram.dummy", NOBITS, 0x3C000020, 0x400000),
    ]
    base = 0x42000020
    symbols = [
        ("_ZN5alpha3foo17h0123456789abcdefE", base, alpha, FUNC, ".flash.text", GLOBAL),
        ("_RNvCs1234_4beta3bar", base + alpha, 0x2000, FUNC, ".flash.text", GLOBAL),
        ("wifi_start", base + alpha + 0x2000, 0x1000, FUNC, ".flash.text", GLOBAL),
        ("mystery", base + alpha + 0x3000, 0x500, FUNC, ".flash.text", GLOBAL),
        ("_RNvCs1234_4beta5TABLE", 0x3C000020, 0x1000, OBJECT, ".flash.rodata", GLOBAL),
        ("s_buffer", 0x3FC90000, 0x800, OBJECT, ".dram0.bss", GLOBAL),
        ("not_a_section", 0, 0x40, OBJECT, None, GLOBAL),
    ]
    return make_elf(sections, symbols)


def wifi_archive():
    return make_archive(
        [
            ("esp_wifi_he.c.obj", object_with(("wifi_start", 0x1000))),
            ("a_very_long_member_name.c.obj", object_with(("wifi_stop", 8))),
        ]
    )


def c_index():
    index = R.CIndex()
    index.add_archive("idf:esp_wifi", wifi_archive())
    return index


class RustNames(unittest.TestCase):
    CASES = [
        ("_ZN4core3fmt5write17h0123456789abcdefE", "core"),
        (
            "_ZN50_$LT$alloc..vec..Vec$LT$T$GT$$u20$as$u20$core..ops$GT$4drop17h0123456789abcdefE",
            "alloc",
        ),
        ("_RNvNtNtCs36urD06LpDw_3std2io5stdio6STDOUT", "std"),
        (
            "_RNCINvMNtNtNtCs36urD06LpDw_3std4sync4mpmc7contextNtB5_7Context4withNCNvMs1_NtB7_4zeroINtB1b_7ChanneluE4send0uE0CsdVSNMW8fIRI_8firmware",
            "std",
        ),
        (
            "_RINvNtCsa6HcYXt7gxq_4core3ptr9drop_glueINtNtB4_6option6OptionINtNtCs9kFu1j9g8nO_8nota_web7backend3FooEEECsdVSNMW8fIRI_8firmware",
            "core",
        ),
        (
            "_RNvMs4_NtCs3NEYju7mUj_5alloc7raw_vecINtB5_6RawVecINtNtB7_3vec3VechEE8grow_oneCs36urD06LpDw_3std",
            "alloc",
        ),
        ("_RNvNtNtNtCslvAvZcrVnUY_9nota_core6agenda7journal5codec5TABLE", "nota_core"),
        ("_RNvCs1iHNJRHNSnc_9qrcodegen23ECC_CODEWORDS_PER_BLOCK", "qrcodegen"),
        ("esp_deep_sleep_start", None),
        ("_ZN", None),
        ("_R", None),
    ]

    def test_the_crate_of_a_symbol(self):
        for name, crate in self.CASES:
            with self.subTest(name=name[:50]):
                self.assertEqual(R.rust_crate(name), crate)


class Archives(unittest.TestCase):
    def test_members_with_long_names_are_read(self):
        members = R.read_archive(wifi_archive())
        self.assertEqual(
            [m[0] for m in members],
            ["esp_wifi_he.c.obj", "a_very_long_member_name.c.obj"],
        )
        self.assertEqual(members[0][1], [("wifi_start", 0x1000)])

    def test_a_symbol_in_two_components_is_told_apart_by_size_and_file(self):
        index = R.CIndex()
        index.add_archive(
            "idf:a", make_archive([("a.c.obj", object_with(("TAG", 4), ("same", 16)))])
        )
        index.add_archive(
            "idf:b", make_archive([("b.c.obj", object_with(("TAG", 8), ("same", 16)))])
        )
        sym = lambda name, size, file=None: R.Symbol(name, 0, size, FUNC, 1, file)
        self.assertEqual(index.owner(sym("TAG", 8)), "idf:b")
        self.assertEqual(
            index.owner(sym("same", 16)),
            None,
            "two components, one size, no file: nobody's",
        )
        self.assertEqual(index.owner(sym("same", 16, "a.c.obj")), "idf:a")
        self.assertEqual(index.owner(sym("unknown", 16)), None)

    def test_a_byte_identical_copy_under_another_name_is_one_component(self):
        data = make_archive([("a.c.obj", object_with(("psa_x", 16)))])
        index = R.CIndex()
        index.add_archive("idf:mbedcrypto", data)
        index.add_archive("idf:tfpsacrypto", data)
        self.assertEqual(index.archives, 1)
        sym = R.Symbol("psa_x", 0, 16, FUNC, 1, None)
        self.assertEqual(index.owner(sym), "idf:mbedcrypto")
        other = make_archive([("b.c.obj", object_with(("psa_x", 16)))])
        index.add_archive("idf:other", other)
        self.assertEqual(index.archives, 2, "a different archive is still read")
        self.assertEqual(index.owner(sym), None, "two components, one size: nobody's")

    def test_a_non_archive_is_refused(self):
        with self.assertRaises(R.SizeError):
            R.read_archive(b"not an archive")


class Toolchain(unittest.TestCase):
    def test_the_compiler_and_the_library_follow_the_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            gcc = os.path.join(
                tmp, "tool", "xtensa-esp-elf", "bin", "xtensa-esp32s3-elf-gcc"
            )
            os.makedirs(os.path.dirname(gcc))
            with open(gcc, "w", encoding="utf-8") as fh:
                fh.write('#!/bin/sh\necho "/nonexistent/$1"\n')
            os.chmod(gcc, 0o755)
            sys_dir = os.path.join(tmp, "sys")
            os.makedirs(os.path.join(sys_dir, "out"))
            with open(
                os.path.join(sys_dir, "out", "esp-idf-build.json"),
                "w",
                encoding="utf-8",
            ) as fh:
                json.dump({"compiler": gcc}, fh)
            self.assertEqual(R.build_gcc(sys_dir, tmp), gcc)
            self.assertFalse(R.uses_picolibc(sys_dir))
            with open(
                os.path.join(sys_dir, "out", "sdkconfig"), "w", encoding="utf-8"
            ) as fh:
                fh.write("# CONFIG_LIBC_NEWLIB is not set\nCONFIG_LIBC_PICOLIBC=y\n")
            self.assertTrue(R.uses_picolibc(sys_dir))
            lib = os.path.join(
                tmp,
                "tool",
                "xtensa-esp-elf",
                "picolibc",
                "xtensa-esp-elf",
                "lib",
                "esp32s3",
            )
            os.makedirs(lib)
            for name in ("libc.a", "libm.a"):
                with open(os.path.join(lib, name), "wb") as fh:
                    fh.write(b"!<arch>\n")
            found = [os.path.basename(p) for p in R.toolchain_libraries(gcc, True)]
            self.assertEqual(
                found, ["libc.a", "libm.a"], "picolibc's from its own tree"
            )
            self.assertEqual(
                R.toolchain_libraries(gcc, False),
                [],
                "newlib's through the compiler: none here",
            )


class MakeImage(unittest.TestCase):
    """The esptool is the one of the IDF line in .cargo/config.toml (5.5 and 6.0 envs sit side by side)."""

    def repo_with_envs(self, tmp, version):
        os.makedirs(os.path.join(tmp, ".cargo"))
        with open(os.path.join(tmp, ".cargo", "config.toml"), "w", encoding="utf-8") as fh:
            fh.write(f'[env]\nESP_IDF_VERSION = "{version}"\nMCU = "esp32s3"\n')
        for name in ("idf5.5_py3.13_env", "idf6.0_py3.13_env"):
            python = os.path.join(tmp, ".embuild", "espressif", "python_env", name, "bin", "python")
            os.makedirs(os.path.dirname(python))
            with open(python, "w", encoding="utf-8") as fh:
                fh.write(f'#!/bin/sh\necho {name} > "$(dirname "$0")/ran"\necho "$@" > "$(dirname "$0")/args"\nwhile [ "$1" != -o ]; do shift; done\n: > "$2"\n')
            os.chmod(python, 0o755)

    def ran(self, tmp, name):
        path = os.path.join(tmp, ".embuild", "espressif", "python_env", name, "bin", "ran")
        return os.path.exists(path)

    def test_the_env_of_the_configured_line_makes_the_image(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.repo_with_envs(tmp, "tag:v6.0.3")
            self.assertEqual(R.idf_line(tmp), "6.0")
            R.make_image(tmp, "elf", os.path.join(tmp, "out", "app.bin"))
            self.assertTrue(self.ran(tmp, "idf6.0_py3.13_env"))
            self.assertFalse(self.ran(tmp, "idf5.5_py3.13_env"), "not the first by name")

    def test_the_image_is_padded_for_secure_boot(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.repo_with_envs(tmp, "tag:v6.0.3")
            R.make_image(tmp, "elf", os.path.join(tmp, "out", "app.bin"))
            args = os.path.join(tmp, ".embuild", "espressif", "python_env", "idf6.0_py3.13_env", "bin", "args")
            with open(args) as fh:
                self.assertIn("elf2image", fh.read().split())
            with open(args) as fh:
                self.assertIn("--secure-pad-v2", fh.read().split())

    def test_a_missing_line_falls_back_to_the_first_env(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.repo_with_envs(tmp, "commit:abcdef")
            self.assertIsNone(R.idf_line(tmp))
            R.make_image(tmp, "elf", os.path.join(tmp, "out", "app.bin"))
            self.assertTrue(self.ran(tmp, "idf5.5_py3.13_env"))


class Measure(unittest.TestCase):
    def test_sections_and_owners_add_up(self):
        rec = R.measure_elf(firmware_elf(), c_index())
        self.assertEqual(rec["sections"]["flash_text"], 0x20000)
        self.assertEqual(rec["sections"]["flash_rodata"], 0x4000)
        self.assertEqual(rec["sections"]["dram_bss"], 0x2000)
        self.assertEqual(rec["sections"]["ext_bss"], 0, "a dummy section is no RAM use")
        owners = rec["owners"]
        self.assertEqual(owners["rust:alpha"], 0x4000)
        self.assertEqual(owners["rust:beta"], 0x2000 + 0x1000)
        self.assertEqual(owners["idf:esp_wifi"], 0x1000)
        self.assertEqual(owners["other"], 0x500 + 0x800)
        self.assertEqual(
            owners["(no symbol)"],
            rec["sections_total"]
            - sum(v for k, v in owners.items() if k != "(no symbol)"),
        )
        got, total, off = R.sum_check(rec)
        self.assertEqual(got, total)
        self.assertLess(off, R.SUM_TOLERANCE)

    def test_an_alias_and_a_nested_symbol_are_not_counted_twice(self):
        sections = [(".flash.text", PROGBITS, 0x1000, 0x100)]
        symbols = [
            (
                "_ZN5alpha1a17h0123456789abcdefE",
                0x1000,
                0x80,
                FUNC,
                ".flash.text",
                GLOBAL,
            ),
            ("alias_of_a", 0x1000, 0x80, FUNC, ".flash.text", GLOBAL),
            ("inside_a", 0x1010, 0x10, OBJECT, ".flash.text", LOCAL),
            (
                "_ZN5alpha1b17h0123456789abcdefE",
                0x1070,
                0x40,
                FUNC,
                ".flash.text",
                GLOBAL,
            ),
        ]
        rec = R.measure_elf(make_elf(sections, symbols), None)
        self.assertEqual(
            rec["owners"]["rust:alpha"], 0x80 + 0x30, "a once, b from where a ends"
        )
        self.assertEqual(rec["owners"]["(no symbol)"], 0x100 - 0x80 - 0x30)
        self.assertEqual(sum(rec["owners"].values()), rec["sections_total"])

    def test_the_sum_check_shows_a_table_that_is_off(self):
        rec = R.measure_elf(firmware_elf(), c_index())
        rec["owners"]["rust:alpha"] += rec["sections_total"] // 20
        got, total, off = R.sum_check(rec)
        self.assertGreater(off, R.SUM_TOLERANCE)
        text = R.render(self.full(rec))
        self.assertIn("OFF", text)
        self.assertIn("sum OFF", text.splitlines()[-1])
        self.assertNotIn(
            "OFF", R.render(self.full(R.measure_elf(firmware_elf(), c_index())))
        )

    @staticmethod
    def full(rec, image=1000 * KIB, commit="c" * 40, profile="release"):
        rec = dict(rec)
        rec.update(
            {
                "commit": commit,
                "profile": profile,
                "image_bytes": image,
                "elf_bytes": image * 2,
            }
        )
        return rec

    def test_an_elf_that_is_not_32_bit_little_endian_is_refused(self):
        with self.assertRaises(R.SizeError):
            R.read_elf(b"\x7fELF\x02\x01" + b"\0" * 100)


class Compare(unittest.TestCase):
    def records(self, growth):
        base = Measure.full(
            R.measure_elf(firmware_elf(alpha=0x4000), c_index()),
            image=1000 * KIB,
            commit="a" * 40,
        )
        now = Measure.full(
            R.measure_elf(
                firmware_elf(alpha=0x4000 + growth, extra_text=growth), c_index()
            ),
            image=1000 * KIB + growth,
            commit="b" * 40,
        )
        return now, base

    def test_40_kib_more_in_one_crate_is_a_warn(self):
        now, base = self.records(40 * KIB)
        rows = {r[0]: r for r in R.compare(now, base)}
        self.assertTrue(rows["rust:alpha"][4])
        self.assertEqual(rows["rust:alpha"][3], 40 * KIB)
        self.assertTrue(rows["image"][4])
        self.assertTrue(rows["section flash code"][4])
        self.assertNotIn("rust:beta", rows)
        text = R.render(now, base, base["commit"])
        line = [
            ln
            for ln in text.splitlines()
            if ln.startswith("  rust:alpha") and "->" in ln
        ]
        self.assertEqual(len(line), 1)
        self.assertTrue(line[0].endswith("WARN"), line[0])
        self.assertIn("A (limit", text)
        self.assertIn("+40 960 B", line[0])
        self.assertRegex(text.splitlines()[-1], r"3 WARN")

    def test_a_growth_at_the_threshold_and_a_shrink_are_no_warn(self):
        now, base = self.records(R.P_SIZE_WARN)
        self.assertFalse(
            any(r[4] for r in R.compare(now, base)),
            "exactly the warning threshold is not over it",
        )
        now, base = self.records(40 * KIB)
        self.assertFalse(
            any(r[4] for r in R.compare(base, now)), "a shrink is never a WARN"
        )

    def test_no_change_is_said(self):
        now, base = self.records(0)
        self.assertEqual(R.compare(now, base), [])
        self.assertIn("no change", R.render(now, base, base["commit"]))
        self.assertTrue(
            R.render(now, base, base["commit"]).splitlines()[-1].endswith("0 WARN")
        )


class Distances(unittest.TestCase):
    """A over its limit or B over its limit fails; the report shows both distances."""

    @staticmethod
    def rec(image, updater=None):
        rec = Measure.full(R.measure_elf(firmware_elf(), c_index()), image=image)
        if updater is not None:
            rec["updater_image_bytes"] = updater
        return rec

    def test_the_limits_are_the_parameters(self):
        self.assertEqual(R.P_SIZE_A, 6815744)  # 6.5 MiB
        self.assertEqual(R.P_SIZE_B, 917504)  # 896 KiB
        self.assertFalse(hasattr(R, "P_SIZE_SLOT"))
        self.assertFalse(hasattr(R, "P_SIZE_OTA"))

    def test_the_signed_a_fits_its_slot(self):
        """The padded image ends on a 64 KiB boundary and the signature sector (4 KiB) follows it."""
        repo = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
        with open(os.path.join(repo, "partitions.csv"), encoding="utf-8") as fh:
            rows = [
                [f.strip() for f in line.split(",")]
                for line in fh
                if line.strip() and not line.startswith("#")
            ]
        (slot,) = [int(r[4], 16) for r in rows if r[0] == "app0"]
        self.assertEqual(R.P_SIZE_A % (64 * KIB), 0)
        self.assertLessEqual(R.P_SIZE_A + 4 * KIB, slot)
        self.assertGreaterEqual(slot - (R.P_SIZE_A + 4 * KIB), 128 * KIB, "a reserve stays below the limit")

    def test_both_distances_are_on_the_report(self):
        text = R.render(self.rec(4000 * KIB, 800 * KIB))
        self.assertIn(
            f"A (limit 6 815 744 B): {R.grouped(R.P_SIZE_A - 4000 * KIB)} B free", text
        )
        self.assertIn(
            f"B (limit 917 504 B): {R.grouped(R.P_SIZE_B - 800 * KIB)} B free", text
        )
        self.assertNotIn("OTA", text)
        self.assertNotIn("FAIL", text)
        self.assertEqual(R.over_limits(self.rec(R.P_SIZE_A, R.P_SIZE_B)), [], "exactly the limit fits")

    def test_a_without_b_says_so_and_passes(self):
        text = R.render(self.rec(4000 * KIB))
        self.assertIn("B: no updater image in this build", text)
        self.assertTrue(text.splitlines()[-1].endswith("no B, 0 WARN"))

    def test_an_a_over_its_limit_is_a_failure_line(self):
        rec = self.rec(R.P_SIZE_A + 1, 800 * KIB)
        text = R.render(rec)
        self.assertIn("A (limit 6 815 744 B): OVER by 1 B, FAIL", text)
        self.assertEqual(R.over_limits(rec), ["A"])
        self.assertIn("FAIL A over its limit", text.splitlines()[-1])
        self.assertNotIn("FAIL B", text.splitlines()[-1])

    def test_a_b_over_its_limit_is_a_failure_line(self):
        rec = self.rec(4000 * KIB, R.P_SIZE_B + 7)
        text = R.render(rec)
        self.assertIn("B (limit 917 504 B): OVER by 7 B, FAIL", text)
        self.assertEqual(R.over_limits(rec), ["B"])
        self.assertIn("FAIL B over its limit", text.splitlines()[-1])
        self.assertNotIn("FAIL A", text.splitlines()[-1])


class Command(unittest.TestCase):
    """The whole command in a throwaway git repository with a `main` branch."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = self._tmp.name
        self.repo = os.path.join(self.root, "repo")
        os.mkdir(self.repo)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "t@example.org")
        self.git("config", "user.name", "t")
        self.records = os.path.join(self.root, "records")
        self.arch = os.path.join(self.root, "arch")
        os.mkdir(self.arch)
        with open(os.path.join(self.arch, "libesp_wifi.a"), "wb") as fh:
            fh.write(wifi_archive())
        self.n = 0

    def git(self, *args):
        return subprocess.run(
            ["git", "-C", self.repo, *args], capture_output=True, text=True, check=True
        ).stdout.strip()

    def commit(self):
        self.n += 1
        with open(os.path.join(self.repo, "file.txt"), "w") as fh:
            fh.write(str(self.n))
        self.git("add", "-A")
        self.git("commit", "-q", "-m", f"c{self.n}")
        return self.git("rev-parse", "HEAD")

    def firmware(self, name, alpha=0x4000, extra_text=0, image=1000 * KIB):
        elf = os.path.join(self.root, name + ".elf")
        with open(elf, "wb") as fh:
            fh.write(firmware_elf(alpha, extra_text))
        img = os.path.join(self.root, name + ".bin")
        with open(img, "wb") as fh:
            fh.truncate(image)
        return elf, img

    def run_report(self, elf, img, *extra):
        out, err = io.StringIO(), io.StringIO()
        argv = [
            "--repo",
            self.repo,
            "--elf",
            elf,
            "--image",
            img,
            "--archives",
            self.arch,
            "--records",
            self.records,
            *extra,
        ]
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = R.main(argv)
        return code, out.getvalue(), err.getvalue()

    def test_a_clean_tree_is_recorded_and_the_next_commit_is_compared(self):
        first = self.commit()
        code, text, _ = self.run_report(*self.firmware("a"))
        self.assertEqual(code, 0)
        self.assertIn("no recorded commit of main", text)
        path = os.path.join(self.records, f"{first}.release.json")
        with open(path) as fh:
            rec = json.load(fh)
        self.assertEqual(rec["image_bytes"], 1000 * KIB)
        self.assertEqual(rec["commit"], first)
        self.assertEqual(rec["owners"]["rust:alpha"], 0x4000)
        # the control: the same binary again is no change and no WARN
        second = self.commit()
        code, text, _ = self.run_report(*self.firmware("a"))
        self.assertIn(f"change against {first[:9]}", text)
        self.assertIn("no change", text)
        self.assertFalse([ln for ln in text.splitlines() if ln.endswith("  WARN")])
        # 40 KiB more in one crate
        third = self.commit()
        code, text, _ = self.run_report(
            *self.firmware(
                "b", alpha=0x4000 + 40 * KIB, extra_text=40 * KIB, image=1040 * KIB
            )
        )
        self.assertEqual(code, 0, "a WARN never fails")
        self.assertIn(f"change against {second[:9]}", text)
        self.assertRegex(text, r"rust:alpha\s+\+40 960 B .*WARN")
        self.assertTrue(
            os.path.exists(os.path.join(self.records, f"{third}.release.json"))
        )

    def test_another_target_dir_has_its_own_record(self):
        commit = self.commit()
        self.run_report(*self.firmware("a"))
        code, text, _ = self.run_report(
            *self.firmware("b", image=1100 * KIB), "--target-dir", "target/variant"
        )
        self.assertEqual(code, 0)
        self.assertTrue(text.splitlines()[-1].startswith("size release.variant:"))
        with open(os.path.join(self.records, f"{commit}.release.variant.json")) as fh:
            self.assertEqual(json.load(fh)["image_bytes"], 1100 * KIB)
        with open(os.path.join(self.records, f"{commit}.release.json")) as fh:
            self.assertEqual(
                json.load(fh)["image_bytes"], 1000 * KIB, "not overwritten"
            )

    def test_a_dirty_tree_writes_no_record(self):
        commit = self.commit()
        with open(os.path.join(self.repo, "file.txt"), "w") as fh:
            fh.write("changed")
        code, text, err = self.run_report(*self.firmware("a"))
        self.assertEqual(code, 0)
        self.assertIn("no record written", err)
        self.assertFalse(
            os.path.exists(os.path.join(self.records, f"{commit}.release.json"))
        )
        self.assertTrue(
            text.splitlines()[-1].startswith("size release:"),
            "the step's last line is the summary",
        )

    def updater(self, name, image):
        elf = os.path.join(self.root, name + ".elf")
        with open(elf, "wb") as fh:
            fh.write(firmware_elf())
        img = os.path.join(self.root, name + ".bin")
        with open(img, "wb") as fh:
            fh.truncate(image)
        return ["--updater-elf", elf, "--updater-image", img]

    def test_an_image_over_a_limit_fails_the_command(self):
        self.commit()
        code, text, _ = self.run_report(*self.firmware("a", image=R.P_SIZE_A + 1))
        self.assertEqual(code, 1)
        self.assertIn("FAIL", text.splitlines()[-1])
        code, _, _ = self.run_report(
            *self.firmware("a", image=R.P_SIZE_A), "--no-record"
        )
        self.assertEqual(code, 0, "exactly the limit fits")
        code, text, _ = self.run_report(
            *self.firmware("a"), *self.updater("u", R.P_SIZE_B + 1), "--no-record"
        )
        self.assertEqual(code, 1, "B over its limit fails with A fine")
        self.assertIn("FAIL B", text.splitlines()[-1])
        code, text, _ = self.run_report(
            *self.firmware("a"), *self.updater("u", R.P_SIZE_B), "--no-record"
        )
        self.assertEqual(code, 0)
        self.assertIn(f"B (limit 917 504 B): 0 B free, image {R.grouped(R.P_SIZE_B)} B", text)

    def test_b_is_in_the_record(self):
        commit = self.commit()
        self.run_report(*self.firmware("a"), *self.updater("u", 800 * KIB))
        with open(os.path.join(self.records, f"{commit}.release.json")) as fh:
            rec = json.load(fh)
        self.assertEqual(rec["updater_image_bytes"], 800 * KIB)
        self.assertEqual((rec["size_a_bytes"], rec["size_b_bytes"]), (R.P_SIZE_A, R.P_SIZE_B))

    def test_b_beside_the_apps_elf_is_found_and_a_missing_one_is_an_error(self):
        self.commit()
        args = R.argparse.Namespace(updater_elf=None, updater_image=None, elf=None, profile="release")
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(R.measure_updater(args, tmp, tmp), "no updater built: no B")
            args.updater_elf = os.path.join(tmp, "nope")
            with self.assertRaises(R.SizeError):
                R.measure_updater(args, tmp, tmp)

    def test_show_prints_a_recorded_report_and_a_missing_one_is_an_error(self):
        first = self.commit()
        _, text, _ = self.run_report(*self.firmware("a"))
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = R.main(
                ["--repo", self.repo, "--records", self.records, "--show", first]
            )
        self.assertEqual(code, 0)
        self.assertEqual(out.getvalue().splitlines()[1:], text.splitlines()[1:])
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = R.main(
                [
                    "--repo",
                    self.repo,
                    "--records",
                    self.records,
                    "--show",
                    first,
                    "--profile",
                    "release-np",
                ]
            )
        self.assertEqual(code, 2)
        self.assertIn("no release-np size record", err.getvalue())

    def test_a_missing_elf_is_an_error_not_a_pass(self):
        self.commit()
        code, _, err = self.run_report(
            os.path.join(self.root, "nope.elf"), os.path.join(self.root, "nope.bin")
        )
        self.assertEqual(code, 2)
        self.assertIn("build it first", err)

    def test_the_baseline_is_the_nearest_recorded_first_parent_commit_of_main(self):
        c1 = self.commit()
        c2 = self.commit()
        self.git("checkout", "-q", "-b", "task", c1)
        task = self.commit()
        self.git("checkout", "-q", "main")
        os.makedirs(self.records)
        for commit in (c1, c2):
            with open(os.path.join(self.records, f"{commit}.release.json"), "w") as fh:
                json.dump({"format": R.RECORD_FORMAT, "image_bytes": 1}, fh)
        found = R.find_baseline(self.repo, self.records, task, "release")
        self.assertEqual(
            found[0], c1, "an ancestor of the task, not main's newer commit"
        )
        found = R.find_baseline(self.repo, self.records, c2, "release")
        self.assertEqual(found[0], c1, "never the commit itself")
        self.assertIsNone(R.find_baseline(self.repo, self.records, c2, "release-np"))


if __name__ == "__main__":
    unittest.main()
