# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the secret sweep: a file with a planted secret is deleted and named, never the secret.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import unittest
from unittest import mock

import support

S = support.load("secrets")
RF = support.load("runfile")

NOTA_LOCAL = """
wifi_ssid     = "HomeNet-5G"
wifi_password = "correct horse battery"
tz            = "Europe/Berlin"
ntp_servers   = ["pool.ntp.org", "time.cloudflare.com"]
log_level     = "verbose"
tx_api_key    = "sk-test-abcdef123456"
tx_service_url = "https://192.168.1.20:8443"
short         = "abc"
"""
BOARD_LOCAL = """
host = "192.168.1.50"
token = "tok-board-9f8e7d"
card_label = "asdfg"
"""
PLANTED = "sk-test-abcdef123456"


class SecretsTest(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = os.path.join(self.root, "repo")
        self.board = os.path.join(self.root, "board.local.toml")
        self.run_dir = os.path.join(self.root, "run")
        os.makedirs(self.run_dir)

    def rf(self, extra="", build=""):
        text = support.RUNFILE.replace("[[step]]", extra + "\n[[step]]", 1)
        if build:
            text = text.replace('features = ["fieldlog", "fake-service"]', build)
        return RF.load(support.write(os.path.join(self.root, "r.toml"), text))

    def put(self, name, data=b""):
        path = os.path.join(self.run_dir, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as fh:
            fh.write(data if isinstance(data, bytes) else data.encode())
        return path

    def test_the_config_files_give_their_secrets_and_not_their_settings(self):
        support.write(
            os.path.join(self.repo, "firmware", "nota.local.toml"), NOTA_LOCAL
        )
        support.write(self.board, BOARD_LOCAL)
        needles = S.collect(self.rf(), self.repo, self.board, environ={})
        self.assertEqual(
            sorted(needles),
            sorted(
                [b"correct horse battery", b"sk-test-abcdef123456", b"tok-board-9f8e7d"]
            ),
        )

    def test_a_new_key_is_a_secret_until_it_is_listed_as_none(self):
        support.write(self.board, 'host = "192.168.1.50"\nnew_thing = "value-123456"\n')
        self.assertEqual(
            S.collect(self.rf(), self.repo, self.board, environ={}), [b"value-123456"]
        )

    def test_no_config_files_means_no_needles_from_them(self):
        self.assertEqual(S.collect(self.rf(), self.repo, self.board, environ={}), [])

    def test_an_unparsable_file_is_read_line_by_line(self):
        support.write(
            self.board,
            'token = "tok-board-9f8e7d"\nthis is not toml\nhost = "192.168.1.50"\n',
        )
        self.assertEqual(
            S.collect(self.rf(), self.repo, self.board, environ={}),
            [b"tok-board-9f8e7d"],
        )

    def test_the_fakes_tokens_the_environment_the_build_env_and_the_caldav_secret(self):
        rf = self.rf(
            '[fakes]\nlan = { boardset = "f8reg", args = ["--api-key", "key-from-args", "--outlet-token=tok-from-args", "--port", "8443"] }\n',
            build='features = ["fieldlog"]\nenv = { NOTA_X = "env-secret-1", SHORT = "abc" }',
        )
        support.write(
            os.path.join(self.repo, "tools/caldav/config.local/secret"),
            "caldav-secret-77\n",
        )
        needles = S.collect(
            rf,
            self.repo,
            self.board,
            environ={"FAKESERVICE_KEY": "key-from-env", "FAKEOUTLET_TOKEN": "ab"},
        )
        self.assertEqual(
            set(needles),
            {
                b"key-from-args",
                b"tok-from-args",
                b"key-from-env",
                b"env-secret-1",
                b"caldav-secret-77",
            },
        )

    def test_strings_shorter_than_six_characters_are_not_needles(self):
        support.write(self.board, 'token = "12345"\nother = "123456"\n')
        self.assertEqual(
            S.collect(self.rf(), self.repo, self.board, environ={}), [b"123456"]
        )

    def test_a_planted_secret_in_a_console_line_deletes_the_file_and_names_it(self):
        self.put(
            "console.txt",
            f"2026-11-03T10:00:00.000+01:00  boot ok\n2026-11-03T10:00:01.000+01:00  key {PLANTED} leaked\n",
        )
        self.put("run.log", "clean\n")
        checked, deleted = S.sweep(self.run_dir, [PLANTED.encode()])
        self.assertEqual((checked, deleted), (2, ["console.txt"]))
        self.assertFalse(os.path.exists(os.path.join(self.run_dir, "console.txt")))
        self.assertTrue(os.path.exists(os.path.join(self.run_dir, "run.log")))
        self.assertNotIn(PLANTED, repr((checked, deleted)))

    def test_a_clean_folder_passes_and_keeps_every_file(self):
        self.put("console.txt", "boot ok\n")
        self.put("card/NOTA/TELEM.TXT", "T,1\n")
        self.put("firmware.elf", b"\x00\x01ELF" * 100)
        self.assertEqual(S.sweep(self.run_dir, [PLANTED.encode()]), (3, []))
        self.assertEqual(len(os.listdir(self.run_dir)), 3)

    def test_it_looks_inside_copied_card_files_and_binary_images(self):
        self.put("card/NOTA/LOG/FLD_0001.LOG", f"x,{PLANTED},y\n")
        self.put("firmware.elf", b"\x00" * 50 + PLANTED.encode() + b"\xff" * 50)
        self.put("ok.txt", "fine")
        self.assertEqual(
            S.sweep(self.run_dir, [PLANTED.encode()])[1],
            ["card/NOTA/LOG/FLD_0001.LOG", "firmware.elf"],
        )

    def test_a_secret_across_two_chunks_is_found(self):
        self.put("big.bin", b"a" * 13 + PLANTED.encode() + b"b" * 13)
        with mock.patch.object(S, "CHUNK", 16):
            self.assertEqual(S.sweep(self.run_dir, [PLANTED.encode()])[1], ["big.bin"])

    def test_every_needle_counts(self):
        self.put("a.txt", "one-secret")
        self.put("b.txt", "two-secret")
        self.put("c.txt", "none")
        self.assertEqual(
            S.sweep(self.run_dir, [b"one-secret", b"two-secret"])[1], ["a.txt", "b.txt"]
        )

    def test_no_needles_deletes_nothing(self):
        self.put("a.txt", PLANTED)
        self.assertEqual(S.sweep(self.run_dir, []), (1, []))

    def test_a_symlink_is_not_followed(self):
        outside = os.path.join(self.root, "outside.txt")
        support.write(outside, PLANTED)
        os.symlink(outside, os.path.join(self.run_dir, "link.txt"))
        self.assertEqual(S.sweep(self.run_dir, [PLANTED.encode()]), (0, []))
        self.assertTrue(os.path.exists(outside))

    def test_the_module_does_not_print_the_secret(self):
        support.write(self.board, f'token = "{PLANTED}"\n')
        needles = S.collect(self.rf(), self.repo, self.board, environ={})
        self.put("x.txt", PLANTED)
        with mock.patch("builtins.print") as printed:
            result = S.sweep(self.run_dir, needles)
        printed.assert_not_called()
        self.assertNotIn(PLANTED, repr(result))


if __name__ == "__main__":
    unittest.main()
