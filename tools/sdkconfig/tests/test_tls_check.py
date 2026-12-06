# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of `tools/check.sh --sdkconfig-tls`.

python3 -I -m unittest discover -s tools/sdkconfig/tests -p 'test_*.py'

The generated sdkconfig and the defaults are files written here; the control cases (an option on, a name the IDF no longer
knows) must fail, so a check that passes everything is caught.
"""

import os
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))

GOOD = """CONFIG_MBEDTLS_CERTIFICATE_BUNDLE=y
CONFIG_ESP_HTTP_CLIENT_ENABLE_HTTPS=y
# CONFIG_ESP_TLS_INSECURE is not set
"""


class TlsCheck(unittest.TestCase):
    def run_check(self, generated, defaults="CONFIG_SPIRAM=y\n"):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = os.path.join(tmp, "sdkconfig")
            dfl = os.path.join(tmp, "sdkconfig.defaults")
            for path, text in ((cfg, generated), (dfl, defaults)):
                with open(path, "w", encoding="utf-8") as handle:
                    handle.write(text)
            env = dict(os.environ, NOTA_TLS_SDKCONFIG=cfg, NOTA_TLS_DEFAULTS=dfl)
            done = subprocess.run(
                [os.path.join(ROOT, "tools", "check.sh"), "--sdkconfig-tls"],
                env=env, capture_output=True, text=True, check=False,
            )
            return done.returncode, done.stdout + done.stderr

    def test_a_good_file_passes(self):
        status, out = self.run_check(GOOD)
        self.assertEqual(status, 0, out)
        self.assertIn("TLS verification is on", out)

    def test_insecure_on_in_the_generated_file_fails(self):
        status, out = self.run_check(GOOD.replace("# CONFIG_ESP_TLS_INSECURE is not set", "CONFIG_ESP_TLS_INSECURE=y"))
        self.assertEqual(status, 1)
        self.assertIn("CONFIG_ESP_TLS_INSECURE is on", out)

    def test_skip_verify_on_fails(self):
        status, out = self.run_check(GOOD + "CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY=y\n")
        self.assertEqual(status, 1)
        self.assertIn("CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY is on", out)

    def test_insecure_on_in_the_defaults_fails(self):
        status, out = self.run_check(GOOD, defaults="CONFIG_ESP_TLS_INSECURE=y\n")
        self.assertEqual(status, 1)
        self.assertIn("is on", out)

    def test_a_name_the_idf_no_longer_knows_fails(self):
        status, out = self.run_check(GOOD.replace("# CONFIG_ESP_TLS_INSECURE is not set\n", ""))
        self.assertEqual(status, 1)
        self.assertIn("unknown to the IDF", out)

    def test_the_bundle_off_fails(self):
        status, out = self.run_check(GOOD.replace("CONFIG_MBEDTLS_CERTIFICATE_BUNDLE=y", "# CONFIG_MBEDTLS_CERTIFICATE_BUNDLE is not set"))
        self.assertEqual(status, 1)
        self.assertIn("would prove nothing", out)


if __name__ == "__main__":
    unittest.main()
