# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the locked kind's build files.

python3 -I -m unittest discover -s tools/sdkconfig/tests -p 'test_*.py'

`sdkconfig.locked` is loaded after `sdkconfig.defaults` by `cargo +esp fw-locked` (profile `release-lk`); nothing here
needs a build. It keeps the choices a later edit must not lose by accident: the options of the board part's plan, the
skip-validate option that the "insecure" switch would let through, no TLS shortcut, no signing in the build.
"""

import os
import re
import unittest

ROOT = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
)


def read(name):
    with open(os.path.join(ROOT, name), encoding="utf-8") as f:
        return f.read()


def settings(text):
    """Last word per option, the way Kconfig reads a defaults file: name -> value ('n' for is-not-set)."""
    out = {}
    for line in text.splitlines():
        m = re.match(r"^(CONFIG_\w+)=(.*)$", line)
        if m:
            out[m.group(1)] = m.group(2)
            continue
        m = re.match(r"^# (CONFIG_\w+) is not set$", line)
        if m:
            out[m.group(1)] = "n"
    return out


class LockedOverlay(unittest.TestCase):
    def setUp(self):
        self.locked = settings(read("sdkconfig.locked"))
        self.defaults = settings(read("sdkconfig.defaults"))
        self.merged = {**self.defaults, **self.locked}

    def test_wanted_options(self):
        for name in (
            "CONFIG_SECURE_BOOT",
            "CONFIG_SECURE_BOOT_V2_ENABLED",
            "CONFIG_SECURE_FLASH_ENC_ENABLED",
            "CONFIG_SECURE_FLASH_ENCRYPTION_KEY_SOURCE_EFUSES",
            "CONFIG_SECURE_FLASH_ENCRYPTION_AES128",
            "CONFIG_SECURE_FLASH_ENCRYPTION_MODE_RELEASE",
            "CONFIG_SECURE_BOOT_ALLOW_UNUSED_DIGEST_SLOTS",
            "CONFIG_SECURE_ENABLE_SECURE_ROM_DL_MODE",
        ):
            self.assertEqual(self.merged.get(name), "y", name)

    def test_signing_stays_outside_the_build(self):
        self.assertEqual(
            self.merged.get("CONFIG_SECURE_BOOT_BUILD_SIGNED_BINARIES"), "n"
        )

    def test_every_start_checks_the_signature(self):
        # the defaults set it for the open kind; the insecure switch of the digest slots would let it through
        self.assertEqual(
            self.defaults.get("CONFIG_BOOTLOADER_SKIP_VALIDATE_IN_DEEP_SLEEP"), "y"
        )
        self.assertEqual(
            self.merged.get("CONFIG_BOOTLOADER_SKIP_VALIDATE_IN_DEEP_SLEEP"), "n"
        )

    def test_not_development_not_insecure_download(self):
        self.assertNotEqual(
            self.merged.get("CONFIG_SECURE_FLASH_ENCRYPTION_MODE_DEVELOPMENT"), "y"
        )
        self.assertNotEqual(
            self.merged.get("CONFIG_SECURE_INSECURE_ALLOW_DL_MODE"), "y"
        )
        self.assertNotEqual(self.merged.get("CONFIG_SECURE_BOOT_ALLOW_JTAG"), "y")

    def test_rollback_and_table_offset_stay(self):
        self.assertEqual(self.merged.get("CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE"), "y")
        self.assertEqual(self.merged.get("CONFIG_PARTITION_TABLE_OFFSET"), "0x10000")

    def test_no_tls_shortcut(self):
        for name in (
            "CONFIG_ESP_TLS_INSECURE",
            "CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY",
        ):
            self.assertNotEqual(self.merged.get(name), "y", name)


class LockedBuildEntry(unittest.TestCase):
    def test_profile_is_its_own_release(self):
        cargo = read("Cargo.toml")
        self.assertRegex(cargo, r'(?m)^\[profile\.release-lk\]\ninherits = "release"$')

    def test_alias_loads_both_files_in_order(self):
        config = read(".cargo/config.toml")
        m = re.search(r"(?m)^fw-locked\s*=\s*\[(.*)\]$", config)
        self.assertIsNotNone(m)
        alias = m.group(1)
        self.assertIn('"release-lk"', alias)
        self.assertIn("sdkconfig.defaults;sdkconfig.locked", alias)

    def test_open_build_keeps_the_defaults_only(self):
        config = read(".cargo/config.toml")
        self.assertRegex(
            config, r'(?m)^ESP_IDF_SDKCONFIG_DEFAULTS = "sdkconfig\.defaults"$'
        )


if __name__ == "__main__":
    unittest.main()
