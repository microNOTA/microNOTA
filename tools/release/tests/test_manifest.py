# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/release/manifest.py, manifest format 2.

python3 -I -m unittest discover -s tools/release/tests -p 'test_*.py'

The files are written by the tests (a few bytes with the right magic, a sparse file for a big image) in a temporary
directory; the real partitions.csv, tools/check.sh and crates/core/src/sample.rs are read, so a change of the table or of
the product words shows here. The signed images are the throwaway-key fixtures of `fixtures/` (`make_fixtures.py`), so the signatures are
checked without a private key anywhere. Nothing needs a build; the cases that run ESP-IDF's gen_esp32part.py are skipped where
`.embuild` is absent (CI's host job).
"""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
import shutil
import struct
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "manifest.py")

spec = importlib.util.spec_from_file_location("release_manifest", TOOL)
M = importlib.util.module_from_spec(spec)
sys.modules["release_manifest"] = M
spec.loader.exec_module(M)

PARTITIONS = os.path.join(M.ROOT, "partitions.csv")
SHA = "0123456789abcdef0123456789abcdef01234567"
BOOT_SIZE = 14448  # the real bootloader (rollback on)
TABLE = 0x10000  # CONFIG_PARTITION_TABLE_OFFSET of sdkconfig.defaults
APP_SIZE = 4314048  # the real app image of the product build
UPDATER_SIZE = 524288  # B padded
FIX = os.path.join(HERE, "fixtures")
PROJ, BACK = os.path.join(FIX, "proj.pub.pem"), os.path.join(FIX, "back.pub.pem")
KEYS = ["--project-key", PROJ, "--backup-key", BACK]
NOTICES = b"# Third-party notices\n\nA few rows.\n"


def fixture(name):
    with open(os.path.join(FIX, name), "rb") as f:
        return f.read()


def a_name(version, signer="project"):
    return "a-stranger.bin" if signer == "test" else f"a-{version}.bin"


def b_name(version, signer="project"):
    return "b-stranger.bin" if signer == "test" else f"b-{version}.bin"


def gen_tool():
    try:
        return M.find_gen_tool()
    except M.Failure:
        return None


def partition_csv(**moves):
    """The real partitions.csv text with `name=(offset, size)` replaced (hex strings)."""
    lines = []
    with open(PARTITIONS, encoding="utf-8") as f:
        for line in f:
            cells = [c.strip() for c in line.split(",")]
            name = cells[0]
            if name in moves:
                offset, size = moves[name]
                line = f"{name}, {cells[1]}, {cells[2]}, {offset}, {size}\n"
            lines.append(line)
    return "".join(lines)


def table_bytes(partitions):
    """A binary partition table like gen_esp32part.py's (entries, then 0xFF), without its MD5 entry."""
    data = b""
    for p in partitions:
        data += struct.pack(
            "<HBBII16sI",
            0x50AA,
            M.TYPE_CODES[p["type"]],
            0,
            p["offset"],
            p["size"],
            p["name"].encode(),
            0,
        )
    return data + b"\xff" * (M.TABLE_FILE_SIZE - len(data))


def image(size, magic=0xE9):
    return bytes([magic]) + b"\x01" * (size - 1)


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)

    def path(self, *names):
        return os.path.join(self.tmp, *names)

    def write(self, name, data, mode="wb"):
        path = self.path(name)
        with open(path, mode) as f:
            f.write(data)
        return path

    def sparse(self, name, size, magic=0xE9):
        path = self.path(name)
        with open(path, "wb") as f:
            f.write(bytes([magic]))
            f.truncate(size)
        return path

    def cargo(self, version):
        return self.write(
            "Cargo.toml", f'[package]\nname = "firmware"\nversion = "{version}"\n', "w"
        )

    def inputs(self, elf=b"\x7fELF" + b"product image", app_size=None, version="0.1.0-rc.1", signer="project"):
        app = fixture(a_name(version, signer))
        return {
            "bootloader": self.write("in-boot.bin", image(BOOT_SIZE)),
            "bootloader_locked": self.write("in-boot-locked.bin", fixture("boot-locked.bin")),
            "app": self.sparse("in-app.bin", app_size) if app_size else self.write("in-app.bin", app),
            "updater": self.write("in-updater.bin", fixture(b_name(version, signer))),
            "elf": self.write("in-fw", elf),
            "updater_elf": self.write("in-updater", b"\x7fELF" + b"updater"),
            "third_party": self.write("in-third-party.md", NOTICES, "wb"),
        }

    def sdkconfig(self, line=f"CONFIG_PARTITION_TABLE_OFFSET={TABLE:#x}", name="sdkconfig"):
        return self.write(name, f"CONFIG_X=y\n{line}\nCONFIG_Y=n\n", "w")

    def make_args(
        self, out, partitions=PARTITIONS, version="0.1.0-rc.1", tag=None, sdkconfig=None, signer=None, locked=True, **overrides
    ):
        """The `make` line; `locked` adds the locked install kind (`--with-locked-install`), which a release does not have by default."""
        files = self.inputs(version=version, signer=signer or "project", **overrides)
        argv = [
            "make", "--out", out, "--bootloader", files["bootloader"], "--bootloader-locked", files["bootloader_locked"],
            "--app", files["app"], "--updater", files["updater"], "--elf", files["elf"], "--updater-elf", files["updater_elf"],
            "--third-party", files["third_party"], "--commit", SHA, "--partitions", partitions, "--cargo-toml", self.cargo(version),
            "--sdkconfig", sdkconfig or self.sdkconfig(), *KEYS,
        ]  # fmt: skip
        if locked:
            argv.append("--with-locked-install")
        if signer:
            argv += ["--signer", signer]
        if tag:
            argv += ["--tag", tag]
        if gen_tool():
            argv += ["--gen-tool", gen_tool()]
        return argv

    def run_main(self, argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = M.main(argv)
        return code, out.getvalue(), err.getvalue()

    def release_dir(
        self, name="rel", version="0.1.0-rc.1", tag="v0.1.0-rc.1", signer="project", locked=True
    ):
        """A finished release folder made without ESP-IDF (the tables are written by `table_bytes`); without `locked`, one of the open kind only."""
        out = self.path(name)
        os.makedirs(out)
        partitions = M.read_partitions(PARTITIONS)
        rows = {"open": partitions, "locked": M.locked_partitions(partitions)}
        otadata = M.find_partition(partitions, name="otadata")
        contents = {
            "bootloader.bin": image(BOOT_SIZE),
            "bootloader-locked.bin": fixture("boot-locked.bin"),
            "partition-table.bin": table_bytes(rows["open"]),
            "partition-table-locked.bin": table_bytes(rows["locked"]),
            "ota_data_initial.bin": b"\xff" * otadata["size"],
            "FIRMWARE.BIN": fixture(a_name(version, signer)),
            "UPDATER.BIN": fixture(b_name(version, signer)),
            "firmware.elf": b"\x7fELF" + b"x" * 100,
            "updater.elf": b"\x7fELF" + b"y" * 100,
            "THIRD-PARTY.md": NOTICES,
        }
        if not locked:
            del contents["bootloader-locked.bin"], contents["partition-table-locked.bin"]
        for file, data in contents.items():
            with open(os.path.join(out, file), "wb") as f:
                f.write(data)
        manifest = {
            "format": 2, "version": version, "tag": tag,
            "channel": "preview" if "-rc." in version else "stable", "prerelease": "-rc." in version,
            "commit": SHA, "chip": "esp32s3", "board": M.BOARD, "flash_size": "8MB",
            "flash_mode": "dio", "flash_freq": "80m", "signer": signer,
            "parts": M.part_entries(out, "open", rows["open"], TABLE),
            **({"locked_parts": M.part_entries(out, "locked", rows["locked"], TABLE)} if locked else {}),
            "ota": {"file": "FIRMWARE.BIN", "size": len(contents["FIRMWARE.BIN"]),
                    "sha256": hashlib.sha256(contents["FIRMWARE.BIN"]).hexdigest(),
                    "data_generation": 1, "min_updater": 1},
            "updater": {"file": "UPDATER.BIN", "version": 1},
            "debug": M.debug_entries(out),
            "notices": M.notices_entries(out),
        }  # fmt: skip
        with open(os.path.join(out, M.MANIFEST), "w", encoding="utf-8") as f:
            json.dump(manifest, f, indent=2)
        M.write_sums(out)
        return out

    def verify(self, out, table=None):
        return M.verify(out, PARTITIONS, table, PROJ, BACK)

    def replace_file(self, out, name, data):
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)
        M.write_sums(out)

    def edit_manifest(self, out, change):
        path = os.path.join(out, M.MANIFEST)
        with open(path, encoding="utf-8") as f:
            manifest = json.load(f)
        change(manifest)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(manifest, f)
        M.write_sums(out)


class LayoutTest(Case):
    """On numbers: the must-fail cases that need no files."""

    def layout(self, csv_text=None, table=TABLE, **sizes):
        path = PARTITIONS
        if csv_text is not None:
            path = self.write("partitions.csv", csv_text, "w")
        partitions = M.read_partitions(path)
        otadata = M.find_partition(partitions, name="otadata")
        full = {
            M.BOOTLOADER: BOOT_SIZE,
            M.TABLE: M.TABLE_FILE_SIZE,
            M.OTADATA: otadata["size"],
            M.APP: APP_SIZE,
            M.UPDATER: UPDATER_SIZE,
        }
        full.update(sizes)
        return M.check_layout(partitions, M.plan_parts(partitions, full, table))

    def test_the_real_table_with_the_real_sizes_is_fine(self):
        self.assertEqual(self.layout(), [])

    def test_the_real_table_reads_as_the_contract_says(self):
        rows = {p["name"]: p for p in M.read_partitions(PARTITIONS)}
        self.assertEqual((rows["nvs"]["offset"], rows["nvs"]["size"]), (0x11000, 0x10000))
        self.assertEqual(
            (rows["otadata"]["offset"], rows["otadata"]["size"]), (0x21000, 0x2000)
        )
        self.assertEqual(
            (rows["app0"]["offset"], rows["app0"]["size"]), (0x30000, 0x6C0000)
        )

    def test_app_moved_into_nvs_fails(self):
        errors = self.layout(partition_csv(app0=("0x11000", "0x6C0000")))
        self.assertTrue(
            any("app overlaps the nvs partition" in e for e in errors), errors
        )

    def test_an_app_that_starts_before_nvs_and_reaches_in_fails(self):
        errors = self.layout(partition_csv(app0=("0x8000", "0x6C0000")))
        self.assertTrue(
            any("app overlaps the nvs partition" in e for e in errors), errors
        )

    def test_otadata_moved_into_nvs_fails(self):
        errors = self.layout(partition_csv(otadata=("0x12000", "0x2000")))
        self.assertTrue(
            any("ota_data_initial overlaps the nvs partition" in e for e in errors),
            errors,
        )

    def test_a_part_over_its_partition_fails(self):
        errors = self.layout(**{M.APP: 0x6C0001})
        self.assertTrue(
            any("app is 7077889 B, larger than its partition" in e for e in errors),
            errors,
        )

    def test_an_app_exactly_as_big_as_its_partition_is_fine(self):
        self.assertEqual(self.layout(**{M.APP: 0x6C0000}), [])

    def test_a_bootloader_over_its_gap_fails_and_overlaps_the_table(self):
        errors = self.layout(**{M.BOOTLOADER: 0x10001})
        self.assertTrue(
            any(
                "bootloader is 65537 B, larger than its partition" in e for e in errors
            ),
            errors,
        )
        self.assertTrue(
            any("bootloader and partition-table overlap" in e for e in errors), errors
        )

    def test_two_parts_overlapping_fail(self):
        errors = self.layout(partition_csv(otadata=("0x30000", "0x2000")))
        self.assertTrue(
            any("ota_data_initial and app overlap" in e for e in errors), errors
        )
        self.assertTrue(
            any("partitions otadata and app0 overlap" in e for e in errors), errors
        )

    SHORT = (
        "nvs, data, nvs, 0x11000, 0x10000\notadata, data, ota, 0x21000, 0x2000\n"
        "app0, app, ota_0, 0x30000, 0x6C0000\nupdater, app, ota_1, 0x6F0000, 0x110000\n"
    )

    def test_a_part_ending_beyond_the_flash_fails(self):
        errors = self.layout(self.SHORT.replace("0x110000", "0x110001"))
        self.assertTrue(any("partition updater ends at 0x800001, beyond" in e for e in errors), errors)
        errors = self.layout(self.SHORT, **{M.UPDATER: 0x110001})
        self.assertTrue(any("updater is 1114113 B, larger" in e for e in errors), errors)
        errors = self.layout(self.SHORT.replace("0x6F0000, 0x110000", "0x700000, 0x110000"), **{M.UPDATER: 0x110000})
        self.assertTrue(any("updater ends at 0x810000, beyond" in e for e in errors), errors)

    def test_a_part_ending_exactly_at_the_flash_end_is_fine(self):
        self.assertEqual(self.layout(self.SHORT, **{M.UPDATER: 0x110000}), [])
        self.assertEqual(self.layout(self.SHORT.replace("0x6F0000, 0x110000", "0x7a0000, 0x60000"), **{M.UPDATER: 0x60000}), [])

    def test_a_partition_over_the_table_fails(self):
        errors = self.layout(partition_csv(nvs=("0x10800", "0x6000")))
        self.assertTrue(
            any("partition nvs overlaps the partition table" in e for e in errors),
            errors,
        )

    def test_a_partition_before_the_table_fails(self):
        errors = self.layout(partition_csv(nvs=("0x9000", "0x6000")))
        self.assertIn("partition nvs starts at 0x9000, before the partition table at 0x10000", errors)

    def test_the_table_offset_is_the_one_given_never_0x8000(self):
        old = (
            "nvs, data, nvs, 0x9000, 0x6000\notadata, data, ota, 0xf000, 0x2000\n"
            "app0, app, ota_0, 0x20000, 0x6C0000\nupdater, app, ota_1, 0x6E0000, 0x100000\n"
        )
        self.assertEqual(self.layout(old, table=0x8000), [])
        errors = self.layout(old)
        self.assertIn("partition nvs starts at 0x9000, before the partition table at 0x10000", errors)
        errors = self.layout(table=0x10800)
        self.assertIn("the partition table at 0x10800 is not on a 0x1000 sector", errors)

    def test_the_bootloader_has_the_64_kib_before_the_table(self):
        parts = M.plan_parts(M.read_partitions(PARTITIONS), {M.BOOTLOADER: 1, M.TABLE: 1, M.OTADATA: 1, M.APP: 1, M.UPDATER: 1}, TABLE)
        self.assertEqual([(p["name"], p["offset"], p["limit"]) for p in parts][:2],
                         [("bootloader", 0x0, 0x10000), ("partition-table", 0x10000, 0x1000)])  # fmt: skip


    def test_the_updater_is_the_second_app_slot_at_its_own_offset(self):
        parts = M.plan_parts(M.read_partitions(PARTITIONS), {M.BOOTLOADER: 1, M.TABLE: 1, M.OTADATA: 1, M.APP: 1, M.UPDATER: 1}, TABLE)
        self.assertEqual([(p["name"], p["offset"], p["limit"]) for p in parts][3:],
                         [("app", 0x30000, 0x6C0000), ("updater", 0x6F0000, 0x100000)])  # fmt: skip

    def test_the_updater_moved_into_nvs_fails(self):
        errors = self.layout(partition_csv(updater=("0x11000", "0x100000")))
        self.assertTrue(any("updater overlaps the nvs partition" in e for e in errors), errors)

    def test_a_updater_over_its_partition_fails(self):
        errors = self.layout(**{M.UPDATER: 0x100001})
        self.assertTrue(any("updater is 1048577 B, larger than its partition" in e for e in errors), errors)

    def test_the_updater_over_the_app_fails(self):
        errors = self.layout(partition_csv(updater=("0x400000", "0x100000")))
        self.assertTrue(any("app and updater overlap" in e for e in errors), errors)
        self.assertTrue(any("partitions app0 and updater overlap" in e for e in errors), errors)

    def test_a_missing_partition_is_named(self):
        text = "".join(
            l for l in partition_csv().splitlines(True) if not l.startswith("otadata")
        )
        with self.assertRaises(M.Failure) as e:
            self.layout(text)
        self.assertIn("no partition otadata", e.exception.args[0][0])

    def test_a_row_without_an_offset_is_named(self):
        with self.assertRaises(M.Failure) as e:
            self.layout("nvs, data, nvs, , 0x6000\n")
        self.assertIn("partitions.csv:1", e.exception.args[0][0])


class TableOffsetTest(Case):
    """The table offset comes from the build's generated sdkconfig, never from a default."""

    def test_it_is_read_from_the_sdkconfig(self):
        self.assertEqual(M.read_table_offset(self.sdkconfig()), 0x10000)
        self.assertEqual(M.read_table_offset(self.sdkconfig("CONFIG_PARTITION_TABLE_OFFSET=0x8000")), 0x8000)

    def test_a_missing_line_or_file_fails(self):
        with self.assertRaises(M.Failure) as e:
            M.read_table_offset(self.sdkconfig("# CONFIG_PARTITION_TABLE_OFFSET is not set"))
        self.assertIn("has no CONFIG_PARTITION_TABLE_OFFSET", e.exception.args[0][0])
        with self.assertRaises(M.Failure):
            M.read_table_offset(self.path("nothere"))

    def test_the_newest_generated_sdkconfig_of_any_profile(self):
        with self.assertRaises(M.Failure) as e:
            M.newest_sdkconfig(self.tmp)
        self.assertIn("build the firmware first", e.exception.args[0][0])
        paths = []
        for i, h in enumerate(("aaa", "bbb")):
            out = self.path("target", "xtensa-esp32s3-espidf", ("release", "release-np")[i], "build", f"esp-idf-sys-{h}", "out")
            os.makedirs(out)
            paths.append(self.write(os.path.join(out, "sdkconfig"), "x", "w"))
            os.utime(paths[-1], (1000 + 100 * (1 - i), 1000 + 100 * (1 - i)))
        self.assertEqual(M.newest_sdkconfig(self.tmp), paths[0])

    def test_the_real_defaults_name_the_plans_offset(self):
        self.assertEqual(M.read_table_offset(os.path.join(M.ROOT, "sdkconfig.defaults")), TABLE)

    def test_make_without_the_offset_writes_nothing(self):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, sdkconfig=self.sdkconfig("CONFIG_X=n", "bare")))
        self.assertEqual(code, 1)
        self.assertIn("has no CONFIG_PARTITION_TABLE_OFFSET", err)
        self.assertFalse(os.path.exists(out))

class ProductTest(Case):
    """Only a product image is released."""

    def test_the_words_come_from_the_check_sets_sources(self):
        words = M.product_words()
        self.assertIn("Kitchen tap leaking", words)
        self.assertIn("TODO", words)
        self.assertIn("NOT YET", words)
        self.assertIn("microNOTA fake service test CA", words)
        self.assertIn("CRUMBS|", words)
        self.assertIn("fl_ram", words)
        self.assertEqual(len(words), 16)

    def elf(self, extra=b""):
        return self.write("fw", b"\x7fELF some product code " + extra + b" more code")

    def test_a_clean_elf_passes(self):
        self.assertEqual(M.check_product(self.elf()), [])

    def test_a_fieldlog_build_fails(self):
        errors = M.check_product(self.elf(b"CRASH|boot=%u"))
        self.assertEqual(len(errors), 1)
        self.assertIn("'CRASH|boot='", errors[0])

    def test_a_placeholders_build_fails(self):
        self.assertTrue(M.check_product(self.elf(b"Dentist follow-up")))
        self.assertTrue(M.check_product(self.elf(b"TODO")))

    def test_icalendars_vtodo_is_not_the_placeholder_marker(self):
        self.assertEqual(M.check_product(self.elf(b"BEGIN:VTODO END:VTODO")), [])
        self.assertTrue(M.check_product(self.elf(b"BEGIN:VTODO TODO")))

    def test_a_fake_service_build_fails(self):
        self.assertTrue(M.check_product(self.elf(b"microNOTA fake service test CA")))

    def test_make_refuses_a_fieldlog_elf_and_writes_nothing(self):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, elf=b"\x7fELF fl_ram"))
        self.assertEqual(code, 1)
        self.assertIn("not a product image", err)
        self.assertFalse(os.path.exists(out))


class TagTest(Case):
    """The tag, the version and the channel."""

    def test_a_matching_tag_names_stable(self):
        info = M.release_info("0.1.0", "v0.1.0")
        self.assertEqual(
            (info["channel"], info["prerelease"], info["tag"]),
            ("stable", False, "v0.1.0"),
        )

    def test_an_rc_tag_names_preview_and_a_prerelease(self):
        info = M.release_info("0.1.0-rc.1", "v0.1.0-rc.1")
        self.assertEqual((info["channel"], info["prerelease"]), ("preview", True))

    def test_no_tag_is_a_dry_run_with_the_cargo_version(self):
        info = M.release_info("0.1.0-rc.1")
        self.assertEqual((info["tag"], info["channel"]), (None, "preview"))

    def test_a_tag_that_differs_from_the_version_fails(self):
        for tag in ("v0.1.1", "v0.1.0-rc.1", "v0.2.0"):
            with self.assertRaises(M.Failure) as e:
                M.release_info("0.1.0", tag)
            self.assertIn("differs from the version 0.1.0", e.exception.args[0][0])

    def test_a_tag_that_is_no_version_fails(self):
        for tag in (
            "0.1.0",
            "v0.1",
            "v0.1.0-beta.1",
            "v0.1.0-rc",
            "v0.1.0-rc.1x",
            "vv0.1.0",
        ):
            with self.assertRaises(M.Failure, msg=tag):
                M.release_info(tag.lstrip("v"), tag)

    def test_a_version_that_names_no_channel_fails_by_hand(self):
        with self.assertRaises(M.Failure):
            M.release_info("0.1.0-beta.1")

    def test_check_tag_command_reads_the_cargo_toml(self):
        cargo = self.cargo("0.1.0-rc.2")
        ok = self.run_main(["check-tag", "--tag", "v0.1.0-rc.2", "--cargo-toml", cargo])
        self.assertEqual(ok[0], 0)
        bad = self.run_main(["check-tag", "--tag", "v0.1.0", "--cargo-toml", cargo])
        self.assertEqual(bad[0], 1)
        self.assertIn("differs from the version 0.1.0-rc.2", bad[2])

    def test_the_real_cargo_toml_has_a_version_the_checker_accepts(self):
        version = M.read_version(os.path.join(M.ROOT, "firmware", "Cargo.toml"))
        self.assertEqual(M.release_info(version, "v" + version)["version"], version)


@unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
class MakeTest(Case):
    """The twelve files from the real partitions.csv, made by the real table tool."""

    def test_make_writes_the_twelve_files_and_verify_agrees(self):
        out = self.path("out")
        code, stdout, err = self.run_main(
            self.make_args(out, version="0.1.0-rc.1", tag="v0.1.0-rc.1")
        )
        self.assertEqual((code, err), (0, ""), stdout)
        self.assertEqual(
            sorted(os.listdir(out)),
            ["FIRMWARE.BIN", "SHA256SUMS", "THIRD-PARTY.md", "UPDATER.BIN", "bootloader-locked.bin", "bootloader.bin", "firmware.elf",
             "manifest.json", "ota_data_initial.bin", "partition-table-locked.bin", "partition-table.bin", "updater.elf"],
        )  # fmt: skip
        self.assertEqual(self.verify(out), [])
        with open(os.path.join(out, "manifest.json"), encoding="utf-8") as f:
            manifest = json.load(f)
        self.assertEqual(manifest["format"], 2)
        self.assertEqual(manifest["channel"], "preview")
        self.assertTrue(manifest["prerelease"])
        self.assertEqual(manifest["signer"], "project")
        for key, boot, table in (("parts", "bootloader.bin", "partition-table.bin"),
                                 ("locked_parts", "bootloader-locked.bin", "partition-table-locked.bin")):  # fmt: skip
            self.assertEqual(
                [(p["name"], p["file"], p["offset"]) for p in manifest[key]],
                [("bootloader", boot, 0x0), ("partition-table", table, 0x10000),
                 ("ota_data_initial", "ota_data_initial.bin", 0x21000), ("app", "FIRMWARE.BIN", 0x30000),
                 ("updater", "UPDATER.BIN", 0x6F0000)],
            )  # fmt: skip
            self.assertEqual(manifest[key][1]["size"], 0xC00)
            self.assertEqual(manifest[key][2]["size"], 0x2000)
            for part in manifest[key]:
                with open(os.path.join(out, part["file"]), "rb") as f:
                    self.assertEqual(hashlib.sha256(f.read()).hexdigest(), part["sha256"])
        with open(os.path.join(out, "ota_data_initial.bin"), "rb") as f:
            self.assertEqual(f.read(), b"\xff" * 0x2000)
        firmware = fixture("a-0.1.0-rc.1.bin")
        self.assertEqual(
            manifest["ota"],
            {"file": "FIRMWARE.BIN", "size": len(firmware), "sha256": hashlib.sha256(firmware).hexdigest(),
             "data_generation": 1, "min_updater": 1},
        )  # fmt: skip
        self.assertEqual(manifest["updater"], {"file": "UPDATER.BIN", "version": 1})
        self.assertEqual([d["file"] for d in manifest["debug"]], ["firmware.elf", "updater.elf"])
        self.assertEqual(
            [(d["file"], d["size"], d["sha256"]) for d in manifest["notices"]],
            [("THIRD-PARTY.md", len(NOTICES), hashlib.sha256(NOTICES).hexdigest())],
        )
        with open(os.path.join(out, "THIRD-PARTY.md"), "rb") as f:
            self.assertEqual(f.read(), NOTICES)
        with open(os.path.join(out, "SHA256SUMS"), encoding="utf-8") as f:
            self.assertIn(f"{hashlib.sha256(NOTICES).hexdigest()}  THIRD-PARTY.md", f.read().splitlines())
        # listed like the ELFs and never flashed: no part, in either kind, is the notices file
        for key in ("parts", "locked_parts"):
            self.assertNotIn("THIRD-PARTY.md", [p["file"] for p in manifest[key]])
        self.assertNotIn("THIRD-PARTY.md", M.flash_line(out))

    def test_the_binary_table_holds_the_rows_of_partitions_csv(self):
        out = self.path("out")
        self.assertEqual(self.run_main(self.make_args(out))[0], 0)
        with open(os.path.join(out, "partition-table.bin"), "rb") as f:
            entries = M.table_entries(f.read())
        self.assertEqual(entries[0], ("nvs", 1, 0x11000, 0x10000))
        self.assertEqual(entries[3], ("app0", 0, 0x30000, 0x6C0000))
        self.assertEqual(entries[4], ("updater", 0, 0x6F0000, 0x100000))
        self.assertEqual(entries[5], ("coredump", 1, 0x7F0000, 0x10000))
        self.assertEqual(len(entries), 6)
        with open(os.path.join(out, "partition-table-locked.bin"), "rb") as f:
            locked = M.table_entries(f.read())
        self.assertEqual(locked[5], ("nodump", 1, 0x7F0000, 0x10000))
        self.assertEqual(locked[:5] + locked[6:], entries[:5] + entries[6:])

    def test_a_tag_that_differs_from_the_version_writes_nothing(self):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, version="0.1.0", tag="v0.1.1"))
        self.assertEqual(code, 1)
        self.assertIn("differs from the version 0.1.0", err)
        self.assertFalse(os.path.exists(out))

    def test_an_app_over_its_partition_writes_nothing(self):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, app_size=0x6C0001))
        self.assertEqual(code, 1)
        self.assertIn("larger than its partition", err)
        self.assertFalse(os.path.exists(out))

    def test_an_app_moved_into_nvs_writes_nothing(self):
        csv = self.write("moved.csv", partition_csv(app0=("0x11000", "0x6C0000")), "w")
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, partitions=csv))
        self.assertEqual(code, 1)
        self.assertIn("app overlaps the nvs partition", err)
        self.assertFalse(os.path.exists(out))

    def test_a_non_empty_out_is_refused(self):
        out = self.path("out")
        os.makedirs(out)
        self.write("out/leftover", b"x")
        code, _, err = self.run_main(self.make_args(out))
        self.assertEqual(code, 1)
        self.assertIn("is not empty", err)


class VerifyTest(Case):
    """The checker given a broken artifact or manifest fails each."""

    def test_a_finished_folder_passes(self):
        self.assertEqual(self.verify(self.release_dir()), [])

    def test_a_manifest_with_the_app_moved_into_nvs_fails(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["parts"][3].update(offset=0x11000))
        errors = self.verify(out)
        self.assertTrue(
            any("app overlaps the nvs partition" in e for e in errors), errors
        )
        self.assertTrue(
            any("offset is 69632, expected 196608" in e for e in errors), errors
        )

    def test_a_table_offset_other_than_the_builds_fails(self):
        out = self.release_dir()
        self.assertEqual(self.verify(out, TABLE), [])
        errors = self.verify(out, 0x8000)
        self.assertTrue(any("partition-table: offset is 65536, expected 32768" in e for e in errors), errors)
        self.edit_manifest(out, lambda m: [m[k][1].update(offset=0x8000) for k in ("parts", "locked_parts")])
        self.assertEqual(self.verify(out), [], "without the build only the layout rules apply")
        code, _, err = self.run_main(["verify", out, "--sdkconfig", self.sdkconfig()])
        self.assertEqual(code, 1)
        self.assertIn("parts partition-table: offset is 32768, expected 65536", err)

    def test_a_manifest_with_a_part_ending_beyond_the_flash_fails(self):
        out = self.release_dir()
        edge = 0x800000 - len(fixture("a-0.1.0-rc.1.bin"))
        self.edit_manifest(out, lambda m: m["parts"][3].update(offset=edge))
        self.assertFalse(any("beyond" in e for e in self.verify(out)))
        self.edit_manifest(out, lambda m: m["parts"][3].update(offset=edge + 1))
        errors = self.verify(out)
        self.assertTrue(any("app ends at 0x800001, beyond" in e for e in errors), errors)

    def test_a_manifest_with_a_part_over_its_partition_fails(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["parts"][3].update(size=0x6C0001))
        self.assertTrue(any("size is 7077889" in e for e in self.verify(out)))

    def test_an_app_file_over_its_partition_fails(self):
        out = self.release_dir()
        self.replace_file(out, "FIRMWARE.BIN", image(0x6C0001))
        errors = self.verify(out)
        self.assertTrue(
            any("app is 7077889 B, larger than its partition" in e for e in errors),
            errors,
        )

    def test_a_manifest_that_is_a_fieldlog_build_is_not_a_thing_the_files_can_hide(
        self,
    ):
        out = self.release_dir()
        with open(os.path.join(out, "firmware.elf"), "ab") as f:
            f.write(b"CRASH|boot=")
        self.assertTrue(
            self.verify(out), "the ELF changed after the hashes were made"
        )

    def test_a_changed_file_fails_the_hash_checks(self):
        out = self.release_dir()
        with open(os.path.join(out, "FIRMWARE.BIN"), "r+b") as f:
            f.seek(100)
            f.write(b"\xaa")
        errors = self.verify(out)
        self.assertTrue(any("sha256" in e for e in errors), errors)
        self.assertTrue(
            any("SHA256SUMS: FIRMWARE.BIN does not match" in e for e in errors),
            errors,
        )

    def test_a_missing_or_extra_file_fails(self):
        out = self.release_dir()
        os.remove(os.path.join(out, "firmware.elf"))
        self.assertEqual(self.verify(out), ["missing file firmware.elf"])
        out = self.release_dir("rel2")
        self.write("rel2/notes.txt", b"x")
        self.assertEqual(self.verify(out), ["unexpected file notes.txt"])

    def test_an_otadata_that_is_not_blank_fails(self):
        out = self.release_dir()
        with open(os.path.join(out, "ota_data_initial.bin"), "r+b") as f:
            f.write(b"\x00")
        self.assertTrue(any("0xFF" in e for e in self.verify(out)))

    def test_a_table_that_is_not_partitions_csv_fails(self):
        out = self.release_dir()
        moved = self.write(
            "moved.csv", partition_csv(coredump=("0x7F0000", "0x8000")), "w"
        )
        self.assertTrue(
            any("does not hold the rows" in e for e in M.verify(out, moved, None, PROJ, BACK))
        )

    def test_the_channel_must_follow_the_version(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m.update(channel="stable", prerelease=False))
        errors = self.verify(out)
        self.assertTrue(
            any("channel is 'stable', expected 'preview'" in e for e in errors), errors
        )

    def test_a_stable_folder_passes(self):
        out = self.release_dir(version="0.1.0", tag="v0.1.0")
        self.assertEqual(self.verify(out), [])

    def test_the_manifest_names_the_chip_the_board_and_the_flash(self):
        out = self.release_dir()
        for key in ("chip", "board", "flash_size", "flash_mode", "flash_freq"):
            self.edit_manifest(out, lambda m: m.update({key: "other"}))
            errors = self.verify(out)
            self.assertTrue(
                any(f"manifest {key} is 'other'" in e for e in errors), (key, errors)
            )
            out = self.release_dir(f"rel-{key}")

    def test_verify_command_exits_1_on_a_problem(self):
        out = self.release_dir()
        argv = ["verify", out, "--partitions", PARTITIONS, *KEYS]
        self.assertEqual(self.run_main(argv)[0], 0)
        self.edit_manifest(out, lambda m: m["parts"][3].update(offset=0x11000))
        code, _, err = self.run_main(argv)
        self.assertEqual(code, 1)
        self.assertIn("release: ", err)

    def test_the_flash_lines_never_touch_nvs(self):
        out = self.release_dir()
        head = "esptool --chip esp32s3 write_flash --flash_mode dio --flash_freq 80m --flash_size 8MB "
        self.assertEqual(
            M.flash_line(out),
            head + "0x0 bootloader.bin 0x10000 partition-table.bin 0x21000 ota_data_initial.bin "
            "0x30000 FIRMWARE.BIN 0x6f0000 UPDATER.BIN",
        )
        self.assertEqual(
            M.flash_line(out, "locked"),
            head + "0x0 bootloader-locked.bin 0x10000 partition-table-locked.bin 0x21000 ota_data_initial.bin "
            "0x30000 FIRMWARE.BIN 0x6f0000 UPDATER.BIN",
        )
        code, stdout, _ = self.run_main(["flash-line", out, "--locked"])
        self.assertEqual(code, 0)
        self.assertIn("bootloader-locked.bin", stdout)


class OpenOnlyTest(Case):
    """A release has the open install kind only unless it is made with `--with-locked-install`: no locked file, no `locked_parts`."""

    def test_a_folder_of_the_open_kind_verifies_and_has_no_locked_list(self):
        out = self.release_dir(locked=False)
        self.assertEqual(self.verify(out), [])
        self.assertEqual(len(os.listdir(out)), 10)
        with open(os.path.join(out, "manifest.json"), encoding="utf-8") as f:
            self.assertNotIn("locked_parts", json.load(f))
        self.assertEqual(self.run_main(["verify", out, "--partitions", PARTITIONS, *KEYS])[0], 0)

    def test_the_flash_line_of_the_locked_kind_is_refused_where_there_is_none(self):
        out = self.release_dir(locked=False)
        self.assertIn("bootloader.bin", M.flash_line(out))
        code, stdout, err = self.run_main(["flash-line", out, "--locked"])
        self.assertEqual((code, stdout), (1, ""))
        self.assertIn("has no locked install kind", err)

    def test_a_locked_file_in_a_folder_whose_manifest_has_no_locked_list_fails(self):
        out = self.release_dir(locked=False)
        self.write("rel/bootloader-locked.bin", fixture("boot-locked.bin"))
        M.write_sums(out)
        errors = self.verify(out)
        self.assertTrue(any("missing file partition-table-locked.bin" in e for e in errors), errors)
        self.assertIn("the folder has files of the locked kind but the manifest has no locked_parts", errors)

    def test_a_manifest_with_a_locked_list_and_no_locked_files_fails(self):
        out = self.release_dir(locked=False)
        self.edit_manifest(out, lambda m: m.update(locked_parts=m["parts"]))
        errors = self.verify(out)
        self.assertIn("missing file bootloader-locked.bin", errors)
        self.assertIn("missing file partition-table-locked.bin", errors)

    @unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
    def test_make_without_the_flag_writes_the_ten_files_and_never_reads_the_locked_bootloader(self):
        out = self.path("out")
        argv = self.make_args(out, locked=False, tag="v0.1.0-rc.1")
        argv[argv.index("--bootloader-locked") + 1] = self.path("not-there.bin")
        code, stdout, err = self.run_main(argv)
        self.assertEqual((code, err), (0, ""), stdout)
        self.assertEqual(
            sorted(os.listdir(out)),
            ["FIRMWARE.BIN", "SHA256SUMS", "THIRD-PARTY.md", "UPDATER.BIN", "bootloader.bin", "firmware.elf",
             "manifest.json", "ota_data_initial.bin", "partition-table.bin", "updater.elf"],
        )  # fmt: skip
        self.assertEqual(self.verify(out), [])
        with open(os.path.join(out, "manifest.json"), encoding="utf-8") as f:
            manifest = json.load(f)
        self.assertEqual(sorted(k for k in manifest if "parts" in k), ["parts"])

    @unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
    def test_make_with_the_flag_adds_the_locked_kind(self):
        out = self.path("out")
        self.assertEqual(self.run_main(self.make_args(out, tag="v0.1.0-rc.1"))[0], 0)
        self.assertEqual(len(os.listdir(out)), 12)
        self.assertEqual(self.verify(out), [])

    def test_the_release_workflow_makes_no_locked_kind(self):
        with open(os.path.join(M.ROOT, ".github", "workflows", "release.yml"), encoding="utf-8") as f:
            lines = [l for l in f.read().splitlines() if not l.lstrip().startswith("#")]
        self.assertTrue(any("manifest.py make" in l for l in lines), "the control: the make line is there")
        for word in ("--with-locked-install", "--bootloader-locked"):
            self.assertFalse(any(word in l for l in lines), word)


class LockedTableTest(Case):
    """`partitions-locked.csv` is the open table with the `coredump` row a `nodump` row, and nothing else."""

    def test_only_the_coredump_row_changes(self):
        rows = M.read_partitions(PARTITIONS)
        locked = M.locked_partitions(rows)
        self.assertEqual(len(locked), len(rows))
        changed = [(a["name"], b["name"]) for a, b in zip(rows, locked) if a != b]
        self.assertEqual(changed, [("coredump", "nodump")])
        row = locked[[r["name"] for r in rows].index("coredump")]
        self.assertEqual((row["type"], row["subtype"], row["offset"], row["size"]), ("data", "undefined", 0x7F0000, 0x10000))

    def test_the_text_reads_back_as_the_same_rows(self):
        locked = M.locked_partitions(M.read_partitions(PARTITIONS))
        path = self.write("locked.csv", M.partitions_csv_text(locked), "w")
        self.assertEqual(M.read_partitions(path), locked)

    def test_a_table_without_a_coredump_row_cannot_be_locked(self):
        with self.assertRaises(M.Failure) as e:
            M.locked_partitions([r for r in M.read_partitions(PARTITIONS) if r["name"] != "coredump"])
        self.assertIn("no coredump partition", e.exception.args[0][0])

    def test_the_locked_csv_command_writes_the_file_or_prints_it(self):
        path = self.path("partitions-locked.csv")
        self.assertEqual(self.run_main(["locked-csv", "--out", path])[0], 0)
        with open(path, encoding="utf-8") as f:
            text = f.read()
        self.assertIn("nodump, data, undefined, 0x7f0000, 0x10000", text)
        self.assertNotIn("coredump", text)
        self.assertEqual(self.run_main(["locked-csv"])[1], text)


class ImagesTest(Case):
    """A and B are signed, their descriptors are the manifest's, the locked bootloader has two signatures."""

    def test_a_folder_signed_by_a_test_key_passes_as_a_test_release(self):
        out = self.release_dir(signer="test")
        self.assertEqual(self.verify(out), [])

    def test_a_test_signed_folder_claiming_the_project_signer_fails(self):
        out = self.release_dir(signer="test")
        self.edit_manifest(out, lambda m: m.update(signer="project"))
        errors = self.verify(out)
        self.assertIn("FIRMWARE.BIN: not signed by the project key (signer is 'project')", errors)
        self.assertIn("UPDATER.BIN: not signed by the project key (signer is 'project')", errors)

    def test_the_signer_is_project_or_test(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m.update(signer="me"))
        self.assertTrue(any("manifest signer is 'me'" in e for e in self.verify(out)))
        self.edit_manifest(out, lambda m: m.pop("signer"))
        self.assertTrue(any("manifest signer is None" in e for e in self.verify(out)))

    def test_a_flipped_bit_in_the_signed_part_fails_the_signature(self):
        for name in ("FIRMWARE.BIN", "UPDATER.BIN"):
            with self.subTest(name=name):
                out = self.release_dir(f"rel-{name}")
                with open(os.path.join(out, name), "rb") as f:
                    data = bytearray(f.read())
                data[0x300] ^= 1
                self.replace_file(out, name, bytes(data))
                self.edit_manifest(out, lambda m: m["parts"][3 if name == "FIRMWARE.BIN" else 4].update(
                    sha256=hashlib.sha256(bytes(data)).hexdigest()))  # fmt: skip
                self.assertIn(f"{name}: no signature block verifies", self.verify(out))

    def test_an_image_without_its_signature_sector_fails(self):
        out = self.release_dir()
        self.replace_file(out, "FIRMWARE.BIN", fixture("a-0.1.0-rc.1.bin")[:-4096])
        self.assertIn("FIRMWARE.BIN: the signature sector starts inside the image", self.verify(out))
        self.replace_file(out, "FIRMWARE.BIN", fixture("a-0.1.0-rc.1.bin")[:-4096] + b"\xff" * 4096)
        self.assertIn("FIRMWARE.BIN: the last sector holds no signature block", self.verify(out))

    def test_an_unpadded_image_fails(self):
        out = self.release_dir()
        self.replace_file(out, "UPDATER.BIN", fixture("b-0.1.0-rc.1.bin")[:-1])
        self.assertTrue(any(e.startswith("UPDATER.BIN: ") and "signature sector" in e for e in self.verify(out)))

    def test_a_signature_of_the_wrong_key_fails_a_project_release(self):
        out = self.release_dir()
        self.replace_file(out, "FIRMWARE.BIN", fixture("a-stranger.bin"))
        self.assertIn("FIRMWARE.BIN: not signed by the project key (signer is 'project')", self.verify(out))

    def test_the_images_must_be_of_their_kind(self):
        out = self.release_dir()
        self.replace_file(out, "FIRMWARE.BIN", fixture("b-0.1.0-rc.1.bin"))
        self.replace_file(out, "UPDATER.BIN", fixture("a-0.1.0-rc.1.bin"))
        errors = self.verify(out)
        self.assertIn("FIRMWARE.BIN: the descriptor's kind is 'B', expected 'A'", errors)
        self.assertIn("UPDATER.BIN: the descriptor's kind is 'A', expected 'B'", errors)

    def test_the_images_carry_the_manifests_version(self):
        out = self.release_dir()
        self.replace_file(out, "FIRMWARE.BIN", fixture("a-0.1.0.bin"))
        self.assertIn("FIRMWARE.BIN: the descriptor's version is '0.1.0', expected '0.1.0-rc.1'", self.verify(out))

    def test_a_stable_release_carries_stable_images(self):
        out = self.release_dir(version="0.1.0", tag="v0.1.0")
        self.assertEqual(self.verify(out), [])

    def test_an_image_without_a_descriptor_fails(self):
        out = self.release_dir()
        self.replace_file(out, "UPDATER.BIN", bytes(8192))
        self.assertTrue(any(e.startswith("UPDATER.BIN: ") for e in self.verify(out)))

    def test_the_manifest_ota_follows_the_descriptor(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["ota"].update(data_generation=2, min_updater=2))
        errors = self.verify(out)
        self.assertIn("manifest ota: data_generation is 2, the descriptor of FIRMWARE.BIN says 1", errors)
        self.assertIn("manifest ota: min_updater is 2, the descriptor of FIRMWARE.BIN says 1", errors)

    def test_the_manifest_ota_names_the_files_size_and_hash(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["ota"].update(size=1, sha256="0" * 64, file="firmware-app.bin"))
        errors = self.verify(out)
        for key in ("file", "size", "sha256"):
            self.assertTrue(any(e.startswith(f"manifest ota: {key} is ") for e in errors), (key, errors))

    def test_the_manifest_updater_follows_its_descriptor(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["updater"].update(version=2))
        self.assertTrue(any("manifest updater is" in e and "says version 1" in e for e in self.verify(out)))

    def test_the_debug_entries_are_both_elfs(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["debug"].pop())
        self.assertIn("manifest debug entries do not match firmware.elf and updater.elf", self.verify(out))

    def test_the_notices_entry_is_the_notices_file(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["notices"].pop())
        self.assertIn("manifest notices entries do not match THIRD-PARTY.md", self.verify(out))
        out = self.release_dir("rel2")
        self.edit_manifest(out, lambda m: m.pop("notices"))
        self.assertIn("manifest notices entries do not match THIRD-PARTY.md", self.verify(out))

    def test_a_missing_or_foreign_notices_file_fails_verify(self):
        out = self.release_dir()
        os.remove(os.path.join(out, "THIRD-PARTY.md"))
        self.assertEqual(self.verify(out), ["missing file THIRD-PARTY.md"])
        out = self.release_dir("rel2")
        self.replace_file(out, "THIRD-PARTY.md", b"<html>not the notices</html>")
        self.edit_manifest(out, lambda m: m.update(notices=M.notices_entries(out)))
        self.assertEqual(
            self.verify(out), ["THIRD-PARTY.md is not the notices file of tools/release/licences.py"]
        )

    @unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
    def test_make_refuses_a_foreign_notices_file_and_writes_nothing(self):
        out = self.path("out")
        argv = self.make_args(out)
        argv[argv.index("--third-party") + 1] = self.write("other.md", b"hello")
        code, _, err = self.run_main(argv)
        self.assertEqual(code, 1)
        self.assertIn("THIRD-PARTY.md is not the notices file", err)
        self.assertFalse(os.path.exists(out))

    def test_parts_in_the_wrong_order_fail(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["locked_parts"].reverse())
        self.assertTrue(any(e.startswith("manifest locked_parts are ['updater'") for e in self.verify(out)))

    def test_the_locked_bootloader_needs_both_keys(self):
        out = self.release_dir()
        self.replace_file(out, "bootloader-locked.bin", fixture("boot-project-only.bin"))
        self.assertEqual(
            [e for e in self.verify(out) if "bootloader-locked.bin:" in e],
            ["bootloader-locked.bin: no valid signature block by the backup key"],
        )

    def test_the_locked_bootloader_is_checked_against_the_keys_given(self):
        out = self.release_dir()
        errors = M.verify(out, PARTITIONS, None, PROJ, os.path.join(FIX, "stranger.pub.pem"))
        self.assertEqual(errors, ["bootloader-locked.bin: no valid signature block by the backup key"])

    def test_a_locked_bootloader_that_is_not_an_image_fails(self):
        out = self.release_dir()
        self.replace_file(out, "bootloader-locked.bin", bytes(8192))
        self.assertTrue(any(e.startswith("bootloader-locked.bin: ") for e in self.verify(out)))

    def test_the_open_bootloader_is_an_image(self):
        out = self.release_dir()
        self.replace_file(out, "bootloader.bin", b"\x00" + image(BOOT_SIZE)[1:])
        self.assertIn("bootloader.bin: does not start with the image magic 0xe9", self.verify(out))

    def test_the_locked_table_is_the_locked_rows(self):
        out = self.release_dir()
        self.replace_file(out, "partition-table-locked.bin", table_bytes(M.read_partitions(PARTITIONS)))
        self.assertIn("partition-table-locked.bin does not hold the rows of partitions-locked.csv", self.verify(out))

    def test_the_open_table_keeps_its_coredump_row(self):
        out = self.release_dir()
        self.replace_file(out, "partition-table.bin", table_bytes(M.locked_partitions(M.read_partitions(PARTITIONS))))
        self.assertIn("partition-table.bin does not hold the rows of partitions.csv", self.verify(out))

    def test_the_locked_kind_is_laid_out_by_the_same_rules(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: m["locked_parts"][3].update(offset=0x11000))
        errors = self.verify(out)
        self.assertIn("locked kind: app overlaps the nvs partition (0x11000+0x10000): a flash must never touch it", errors)

    def test_a_fault_in_both_kinds_is_reported_once(self):
        out = self.release_dir()
        self.edit_manifest(out, lambda m: [m[k][3].update(offset=0x11000) for k in ("parts", "locked_parts")])
        errors = self.verify(out)
        self.assertEqual(sum("app overlaps the nvs partition" in e for e in errors), 1, errors)

    def test_an_image_below_the_oldest_updater_it_names_fails(self):
        a = M.IC.read_descriptor(fixture("a-0.1.0-rc.1.bin"), M.params_text())
        b = M.IC.read_descriptor(fixture("b-0.1.0-rc.1.bin"), M.params_text())
        self.assertLessEqual(a["min_updater"], b["updater_version"])
        errors, _, _ = M.images_problems(
            {M.BOOTLOADER: image(BOOT_SIZE), M.LOCKED: fixture("boot-locked.bin"),
             M.APP: fixture("a-0.1.0-rc.1.bin"), M.UPDATER: fixture("b-0.1.0-rc.1.bin")},
            "0.1.0-rc.1", "project", M.trusted_digests(PROJ, BACK),
        )  # fmt: skip
        self.assertEqual(errors, [])
        real = M.IC.read_descriptor
        M.IC.read_descriptor = lambda data, params: {**real(data, params), "min_updater": 2} if data[0x128] == ord("A") else real(data, params)
        try:
            errors, _, _ = M.images_problems(
                {M.BOOTLOADER: image(BOOT_SIZE), M.LOCKED: fixture("boot-locked.bin"),
                 M.APP: fixture("a-0.1.0-rc.1.bin"), M.UPDATER: fixture("b-0.1.0-rc.1.bin")},
                "0.1.0-rc.1", "project", M.trusted_digests(PROJ, BACK),
            )  # fmt: skip
        finally:
            M.IC.read_descriptor = real
        self.assertEqual(errors, ["FIRMWARE.BIN needs updater 2, UPDATER.BIN is 1"])


class PrivateKeyTest(Case):
    """No release file holds a private key."""

    BODY = b"MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC" + b"7" * 16 + b"\n"
    PEM = b"-----BEGIN " + b"PRIVATE" + b" KEY-----\n" + BODY + b"-----END " + b"PRIVATE" + b" KEY-----\n"

    def test_a_clean_folder_passes(self):
        self.assertEqual(M.private_key_problems({"a": b"x" * 100, "b": b"-----BEGIN PUBLIC KEY-----"}), [])

    def test_each_pem_flavour_is_found(self):
        for kind in (b"", b"RSA ", b"EC ", b"ENCRYPTED "):
            pem = b"-----BEGIN " + kind + b"PRIVATE" + b" KEY-----\r\n" + self.BODY
            self.assertEqual(M.private_key_problems({"f": b"x" + pem}), ["f holds a private key"], kind)

    def test_an_encrypted_legacy_pem_is_found(self):
        pem = b"-----BEGIN RSA " + b"PRIVATE" + b" KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n"
        self.assertEqual(M.private_key_problems({"f": pem}), ["f holds a private key"])

    def test_the_header_as_a_library_string_is_no_key(self):
        # mbedtls keeps the header and footer strings in every image that can parse a key (found in the first real run)
        constant = b"-----BEGIN RSA " + b"PRIVATE" + b" KEY-----\0-----END RSA " + b"PRIVATE" + b" KEY-----\0"
        self.assertEqual(M.private_key_problems({"firmware.elf": constant + b"\n" + bytes(100)}), [])

    def test_a_key_hidden_in_the_elf_fails_verify(self):
        out = self.release_dir()
        self.replace_file(out, "updater.elf", b"\x7fELF" + self.PEM)
        self.edit_manifest(out, lambda m: m.update(debug=M.debug_entries(out)))
        self.assertEqual(self.verify(out), ["updater.elf holds a private key"])

    def test_a_key_in_any_other_file_fails_verify(self):
        for name in ("bootloader.bin", "ota_data_initial.bin", "firmware.elf"):
            with self.subTest(name=name):
                out = self.release_dir(f"rel-{name}")
                with open(os.path.join(out, name), "ab") as f:
                    f.write(self.PEM)
                M.write_sums(out)
                self.assertTrue(any(f"{name} holds a private key" in e for e in self.verify(out)))

    @unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
    def test_make_refuses_an_input_with_a_private_key_and_writes_nothing(self):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, elf=b"\x7fELF" + self.PEM))
        self.assertEqual(code, 1)
        self.assertIn("firmware.elf holds a private key", err)
        self.assertFalse(os.path.exists(out))


class CheckLockedTest(Case):
    """`check-locked` judges the committed locked bootloader alone (what tools/release/locked.sh runs on its result)."""

    def check(self, data, name="bootloader.bin"):
        return self.run_main(["check-locked", self.write(name, data), *KEYS])

    def test_both_blocks_pass(self):
        code, out, _ = self.check(fixture("boot-locked.bin"))
        self.assertEqual(code, 0)
        self.assertIn("signed by the project key and the backup key", out)

    def test_one_block_removed_is_refused(self):
        code, _, err = self.check(fixture("boot-project-only.bin"))
        self.assertEqual(code, 1)
        self.assertEqual(
            err.strip().splitlines(),
            [
                f"release: {self.path('bootloader.bin')}: no valid signature block by the backup key"
            ],
        )

    def test_an_unsigned_image_is_refused(self):
        code, _, err = self.check(fixture("boot-locked.bin")[:100])
        self.assertEqual(code, 1)
        self.assertIn("release: ", err)

    def test_other_keys_are_refused(self):
        code, _, err = self.run_main(
            [
                "check-locked",
                self.write("b.bin", fixture("boot-locked.bin")),
                "--project-key",
                os.path.join(FIX, "stranger.pub.pem"),
                "--backup-key",
                BACK,
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("no valid signature block by the project key", err)

    def test_a_missing_file_is_refused(self):
        code, _, err = self.run_main(["check-locked", self.path("nothing.bin"), *KEYS])
        self.assertEqual(code, 1)
        self.assertIn("nothing.bin", err)



@unittest.skipUnless(gen_tool(), "ESP-IDF's gen_esp32part.py is not in .embuild")
class MakeImagesTest(Case):
    """`make` refuses what `verify` would, before it writes anything."""

    def refused(self, expect, **overrides):
        out = self.path("out")
        code, _, err = self.run_main(self.make_args(out, **overrides))
        self.assertEqual(code, 1)
        self.assertIn(expect, err)
        self.assertFalse(os.path.exists(out))

    def test_a_test_signed_release_needs_the_test_signer(self):
        out = self.path("out")
        self.assertEqual(self.run_main(self.make_args(out, signer="test"))[0], 0)
        self.assertEqual(self.verify(out), [])
        with open(os.path.join(out, "manifest.json"), encoding="utf-8") as f:
            self.assertEqual(json.load(f)["signer"], "test")

    def test_images_signed_by_another_key_are_refused_for_a_project_release(self):
        out = self.path("out")
        argv = self.make_args(out)
        self.write("in-app.bin", fixture("a-stranger.bin"))
        code, _, err = self.run_main(argv)
        self.assertEqual(code, 1)
        self.assertIn("FIRMWARE.BIN: not signed by the project key", err)
        self.assertFalse(os.path.exists(out))

    def test_an_unsigned_app_is_refused(self):
        self.refused("FIRMWARE.BIN: ", app_size=0x300000)

    def test_a_missing_locked_bootloader_is_named(self):
        out = self.path("out")
        argv = self.make_args(out)
        argv[argv.index("--bootloader-locked") + 1] = self.path("not-there.bin")
        code, _, err = self.run_main(argv)
        self.assertEqual(code, 1)
        self.assertIn("cannot read", err)
        self.assertIn("not-there.bin", err)
        self.assertFalse(os.path.exists(out))

    def test_the_updater_elf_is_a_product_image_too(self):
        out = self.path("out")
        argv = self.make_args(out)
        argv[argv.index("--updater-elf") + 1] = self.write("bad-updater", b"\x7fELF TODO")
        code, _, err = self.run_main(argv)
        self.assertEqual(code, 1)
        self.assertIn("bad-updater holds 'TODO'", err)


if __name__ == "__main__":
    unittest.main()
