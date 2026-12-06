# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of `--timeout-memo N` of tools/fakeservice/fakeservice.py.

The N-th memo's requests, transcription and organising, never get an answer (the client's timeout must end them) and every
other memo is answered. A real server on 127.0.0.1 and a client with a 0.5 s timeout; the stall lasts 3 s. Each case with the
switch has a control without it, and `test_the_switch_times_the_memo_out` fails when the switch does nothing.

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import http.client
import json
import os
import socket
import struct
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(os.path.abspath(__file__)).parent
sys.path.insert(0, str(HERE.parent))

import fakeservice  # noqa: E402
import orgfake  # noqa: E402

CLIENT_TIMEOUT = 0.5
STALL_SECS = 3.0
BOUNDARY = "xBOUNDARYx"


def wav(seconds=1):
    data = bytes(32000 * seconds)
    header = (
        b"RIFF"
        + struct.pack("<I", 36 + len(data))
        + b"WAVEfmt "
        + struct.pack("<IHHIIHH", 16, 1, 1, 16000, 32000, 2, 16)
        + b"data"
        + struct.pack("<I", len(data))
    )
    return header + data


def multipart(stem):
    parts = [
        f'--{BOUNDARY}\r\nContent-Disposition: form-data; name="model"\r\n\r\ngpt-transcribe\r\n'.encode(),
        f'--{BOUNDARY}\r\nContent-Disposition: form-data; name="file"; filename="{stem}.wav"\r\n'
        "Content-Type: audio/wav\r\n\r\n".encode()
        + wav()
        + b"\r\n",
        f"--{BOUNDARY}--\r\n".encode(),
    ]
    return b"".join(parts)


def org_body(round_name, user):
    name = {"round1": "memo_round1", "follow_up": "memo_follow_up"}[round_name]
    return json.dumps(
        {
            "model": orgfake.ORG_MODEL,
            "store": False,
            "reasoning": {"effort": "none"},
            "max_output_tokens": 500,
            "input": [
                {"role": "developer", "content": "Rules."},
                {"role": "user", "content": user},
            ],
            "text": {
                "format": {
                    "type": "json_schema",
                    "name": name,
                    "strict": True,
                    "schema": {"type": "object"},
                }
            },
        }
    ).encode()


class Fake:
    """A fake on a free port; `post` returns the status, or None when the client's timeout ended the request."""

    def __init__(self, test, *extra):
        patch = mock.patch.object(fakeservice, "log", lambda *a, **k: None)
        patch.start()
        test.addCleanup(patch.stop)
        record = Path(tempfile.mkdtemp()) / "outlet.jsonl"
        self.server = fakeservice.make_server(
            [
                "--listen", "127.0.0.1",
                "--port", "0",
                "--no-tls",
                "--stall-secs", str(STALL_SECS),
                "--outlet-record", str(record),
                *extra,
            ]
        )  # fmt: skip
        self.port = self.server.server_address[1]
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        test.addCleanup(self.close, thread)

    def close(self, thread):
        self.server.stopping.set()
        self.server.shutdown()
        self.server.server_close()
        thread.join()

    def post(self, path, body, content_type):
        conn = http.client.HTTPConnection(
            "127.0.0.1", self.port, timeout=CLIENT_TIMEOUT
        )
        try:
            conn.request(
                "POST",
                path,
                body=body,
                headers={"Content-Type": content_type, "Authorization": "Bearer k"},
            )
            return conn.getresponse().status
        except (socket.timeout, TimeoutError):
            return None
        finally:
            conn.close()

    def upload(self, stem):
        return self.post(
            fakeservice.PATH_TRANSCRIBE,
            multipart(stem),
            f"multipart/form-data; boundary={BOUNDARY}",
        )

    def organise(self, round_name, user):
        return self.post(
            fakeservice.PATH_RESPONSES, org_body(round_name, user), "application/json"
        )


class TimeoutMemoUploads(unittest.TestCase):
    def test_the_switch_times_the_memo_out(self):
        fake = Fake(self, "--timeout-memo", "2")
        got = [fake.upload(s) for s in ("R0000011", "R0000012", "R0000013")]
        self.assertEqual(got, [200, None, 200])

    def test_a_retry_of_the_memo_times_out_again(self):
        fake = Fake(self, "--timeout-memo", "2")
        self.assertEqual(fake.upload("R0000011"), 200)
        self.assertIsNone(fake.upload("R0000012"))
        self.assertIsNone(fake.upload("R0000012"))
        self.assertEqual(fake.upload("R0000011"), 200)

    def test_without_the_switch_every_memo_is_answered(self):
        fake = Fake(self)
        got = [fake.upload(s) for s in ("R0000011", "R0000012", "R0000013")]
        self.assertEqual(got, [200, 200, 200])

    def test_the_switch_repeats(self):
        fake = Fake(self, "--timeout-memo", "1", "--timeout-memo", "3")
        got = [fake.upload(s) for s in ("R0000011", "R0000012", "R0000013")]
        self.assertEqual(got, [None, 200, None])

    def test_the_switch_beats_a_map(self):
        fake = Fake(self, "--timeout-memo", "1", "--map", "R0000011=empty")
        self.assertIsNone(fake.upload("R0000011"))

    def test_memos_are_numbered_from_one(self):
        with self.assertRaises(SystemExit):
            fakeservice.make_server(["--timeout-memo", "0", "--no-tls"])


class TimeoutMemoOrganising(unittest.TestCase):
    ROUND1 = "Recorded: Thu 2026-10-22 09:00 (UTC)\nProjects: (none)\nTags: (none)\n\nmemo {}"

    def memo(self, n):
        return self.ROUND1.format(n)

    def test_the_switch_times_the_memo_out(self):
        fake = Fake(self, "--timeout-memo", "2")
        got = [fake.organise("round1", self.memo(n)) for n in (1, 2, 3)]
        self.assertEqual(got, [200, None, 200])

    def test_a_retry_of_the_memo_times_out_again(self):
        fake = Fake(self, "--timeout-memo", "2")
        self.assertEqual(fake.organise("round1", self.memo(1)), 200)
        self.assertIsNone(fake.organise("round1", self.memo(2)))
        self.assertIsNone(fake.organise("round1", self.memo(2)))
        self.assertEqual(fake.organise("round1", self.memo(3)), 200)

    def test_a_follow_up_belongs_to_the_latest_round_1_memo(self):
        fake = Fake(self, "--timeout-memo", "2")
        self.assertEqual(fake.organise("round1", self.memo(1)), 200)
        self.assertEqual(fake.organise("follow_up", "1. one\n"), 200)
        self.assertIsNone(fake.organise("round1", self.memo(2)))
        self.assertEqual(fake.organise("round1", self.memo(3)), 200)
        self.assertEqual(fake.organise("follow_up", "1. one\n"), 200)

    def test_without_the_switch_every_memo_is_answered(self):
        fake = Fake(self)
        got = [fake.organise("round1", self.memo(n)) for n in (1, 2, 3)]
        self.assertEqual(got, [200, 200, 200])


class MemoOrderUnit(unittest.TestCase):
    def test_numbers_follow_first_sight(self):
        order = orgfake.MemoOrder([2])
        self.assertEqual(order.upload("a"), (1, False))
        self.assertEqual(order.upload("b"), (2, True))
        self.assertEqual(order.upload("a"), (1, False))
        self.assertEqual(order.upload("b"), (2, True))
        self.assertEqual(order.upload("c"), (3, False))

    def test_a_follow_up_before_any_round_1_is_no_memo(self):
        order = orgfake.MemoOrder([1])
        self.assertEqual(order.request({"round": "follow_up", "user": "x"}), (0, False))


if __name__ == "__main__":
    unittest.main()
