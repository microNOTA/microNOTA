# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the `cut` scenario of tools/fakeservice/fakeservice.py.

`cut` reads the first `--cut-kib` KiB of an upload and then closes the connection without an answer: what the field days
showed for every request over 11 MB (`net-lost` after a long upload). `--map nN=cut` cuts the N-th transcription request
only, so a part of a long memo can be lost and its retry (the same part, `digest` shows which) answered. A real server on
127.0.0.1; a control without the scenario is answered, and `test_the_scenario_cuts_the_request` fails when it does nothing.

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import http.client
import os
import socket
import sys
import threading
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(os.path.abspath(__file__)).parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import fakeservice  # noqa: E402
from test_timeout_memo import BOUNDARY, multipart  # noqa: E402


class Fake:
    def __init__(self, test, *extra):
        patch = mock.patch.object(fakeservice, "log", lambda *a, **k: None)
        patch.start()
        test.addCleanup(patch.stop)
        self.server = fakeservice.make_server(["--listen", "127.0.0.1", "--port", "0", "--no-tls", *extra])
        self.port = self.server.server_address[1]
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        test.addCleanup(self.close, thread)

    def close(self, thread):
        self.server.stopping.set()
        self.server.shutdown()
        self.server.server_close()
        thread.join()

    def upload(self, stem):
        """The status of the answer, or `lost` when the connection was closed without one."""
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(
                "POST",
                fakeservice.PATH_TRANSCRIBE,
                body=multipart(stem),
                headers={"Content-Type": f"multipart/form-data; boundary={BOUNDARY}", "Authorization": "Bearer k"},
            )
            return conn.getresponse().status
        except (http.client.RemoteDisconnected, ConnectionError, socket.timeout, OSError):
            return "lost"
        finally:
            conn.close()


class CutScenario(unittest.TestCase):
    def test_the_scenario_cuts_the_request(self):
        fake = Fake(self, "--scenario", "cut", "--cut-kib", "4")
        self.assertEqual(fake.upload("R0000011"), "lost")

    def test_without_the_scenario_the_same_upload_is_answered(self):
        fake = Fake(self)
        self.assertEqual(fake.upload("R0000011"), 200)

    def test_the_nth_request_alone_is_lost_and_its_retry_is_answered(self):
        fake = Fake(self, "--map", "n2=cut", "--cut-kib", "4")
        got = [fake.upload("R0000022") for _ in range(4)]
        self.assertEqual(got, [200, "lost", 200, 200])


if __name__ == "__main__":
    unittest.main()
