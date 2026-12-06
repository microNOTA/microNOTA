# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the `improv` step's client: `tools/devrun/improv.py`.

The bytes of RECORDED are a capture of two sessions of the protocol (<https://www.improv-wifi.com/serial/>), written down apart
from the code under test (each checksum is the byte sum mod 256, summed once by hand-run arithmetic, and the first frames equal
the documentation's own vectors); they are not the Rust tests' constants. The board's side is a small model of the documented
behaviour. No test opens the real port.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import queue
import random
import threading
import time
import unittest
from unittest import mock

import support

I = support.load("improv")
C = support.load("console")

SSID, PASSWORD = "HomeNet", "correct horse"

# '>' the client writes, '<' the board writes, '#' log text between frames (hex of the bytes, spaces allowed).
RECORDED = """
> 49 4D 50 52 4F 56 01 03 02 02 00 E5
# I (1024) usb: improv up\\r\\n
< 49 4D 50 52 4F 56 01 02 01 00 E1
< 49 4D 50 52 4F 56 01 01 01 02 E2
> 49 4D 50 52 4F 56 01 03 02 03 00 E6
< 49 4D 50 52 4F 56 01 02 01 00 E1
< 49 4D 50 52 4F 56 01 04 25 03 23 09 6D 69 63 72 6F 4E 4F 54 41 05 30 2E 31 2E 30 08 45 53 50 33 32 2D 53 33 09 6E 6F 74 61 2D 31 61 32 62 8A
> 49 4D 50 52 4F 56 01 03 18 01 16 07 48 6F 6D 65 4E 65 74 0D 63 6F 72 72 65 63 74 20 68 6F 72 73 65 07
< 49 4D 50 52 4F 56 01 02 01 00 E1
< 49 4D 50 52 4F 56 01 01 01 03 E3
# I (3300) wifi: got ip\\r\\n
< 49 4D 50 52 4F 56 01 01 01 04 E4
< 49 4D 50 52 4F 56 01 04 17 01 15 14 68 74 74 70 3A 2F 2F 31 39 32 2E 31 36 38 2E 31 2E 35 30 2F 05
> 49 4D 50 52 4F 56 01 03 1B 01 19 07 48 6F 6D 65 4E 65 74 10 6E 6F 74 2D 74 68 65 2D 70 61 73 73 77 6F 72 64 3C
< 49 4D 50 52 4F 56 01 02 01 00 E1
< 49 4D 50 52 4F 56 01 01 01 03 E3
< 49 4D 50 52 4F 56 01 02 01 03 E4
< 49 4D 50 52 4F 56 01 01 01 02 E2
"""


def recorded():
    out = []
    for line in RECORDED.strip().splitlines():
        mark, _, body = line.partition(" ")
        data = (
            body.encode().decode("unicode_escape").encode()
            if mark == "#"
            else bytes.fromhex(body)
        )
        out.append((mark, data))
    return out


def board_bytes():
    return b"".join(d for m, d in recorded() if m in "<#")


class RecordedStream(unittest.TestCase):
    def test_the_boards_side_parses_to_the_sessions_packets(self):
        want = [
            I.Packet(2, b"\x00"),
            I.Packet(1, b"\x02"),
            I.Packet(2, b"\x00"),
            I.Packet(
                4,
                bytes([3, 0x23, 9])
                + b"microNOTA"
                + bytes([5])
                + b"0.1.0"
                + bytes([8])
                + b"ESP32-S3"
                + bytes([9])
                + b"nota-1a2b",
            ),
            I.Packet(2, b"\x00"),
            I.Packet(1, b"\x03"),
            I.Packet(1, b"\x04"),
            I.Packet(4, bytes([1, 0x15, 0x14]) + b"http://192.168.1.50/"),
            I.Packet(2, b"\x00"),
            I.Packet(1, b"\x03"),
            I.Packet(2, b"\x03"),
            I.Packet(1, b"\x02"),
        ]
        stream = board_bytes()
        self.assertEqual(I.Parser().feed(stream), want)
        piecewise, parser = [], I.Parser()
        for b in stream:
            piecewise += parser.feed(bytes([b]))
        self.assertEqual(piecewise, want, "the same frames, one byte at a time")

    def test_the_clients_requests_are_the_recorded_bytes(self):
        sent = [d for m, d in recorded() if m == ">"]
        self.assertEqual(
            sent,
            [
                I.rpc(I.CMD_STATE),
                I.rpc(I.CMD_INFO),
                I.wifi_command(SSID, PASSWORD),
                I.wifi_command(SSID, I.WRONG_PASSWORD),
            ],
        )

    def test_the_documentations_own_vectors(self):
        # the Wi-Fi example of the page: MyWirelessAP / mysecurepassword, checksum C1; the URL result, CF
        self.assertEqual(I.wifi_command("MyWirelessAP", "mysecurepassword")[-1], 0xC1)
        self.assertEqual(
            I.frame(I.TYPE_RESULT, I.strings_data(1, ["http://192.168.1.10"]))[-1], 0xCF
        )
        self.assertEqual(
            I.frame(I.TYPE_CURRENT_STATE, b"\x02").hex(),
            "494d50524f5601010102e2",
        )

    def test_a_string_or_frame_that_does_not_fit_is_refused(self):
        with self.assertRaises(ValueError):
            I.strings_data(1, ["x" * 256])
        with self.assertRaises(ValueError):
            I.frame(3, b"x" * 256)

    def test_a_result_that_is_not_well_formed_reads_as_none(self):
        self.assertEqual(I.read_strings(bytes([3, 2, 1, 97])), (3, ["a"]))
        for bad in (
            b"",
            b"\x03",
            bytes([3, 5, 1, 97]),
            bytes([3, 3, 9, 97, 98]),
            bytes([3, 2, 1, 0xFF]),
        ):
            self.assertIsNone(I.read_strings(bad), bad)


class ParserRules(unittest.TestCase):
    REQ = I.rpc(I.CMD_STATE)

    def test_log_text_and_a_half_header_between_frames_are_dropped(self):
        stream = b"I (5) x\r\nIMPR" + self.REQ + b"\r\nIMPROV? no\r\n" + self.REQ
        self.assertEqual(len(I.Parser().feed(stream)), 2)

    def test_a_wrong_checksum_costs_one_byte_and_the_next_frame_is_found(self):
        bad = bytearray(self.REQ)
        bad[-1] ^= 1
        self.assertEqual(
            I.Parser().feed(bytes(bad) + self.REQ), [I.Packet(3, b"\x02\x00")]
        )

    def test_a_good_frame_inside_a_longer_bad_one_is_found(self):
        stream = b"IMPROV\x01\x03\x40" + self.REQ + bytes(0x40)
        self.assertEqual(I.Parser().feed(stream), [I.Packet(3, b"\x02\x00")])

    def test_another_version_is_skipped(self):
        other = bytearray(self.REQ)
        other[6] = 2
        other[-1] = sum(other[:-1]) & 0xFF
        self.assertEqual(I.Parser().feed(bytes(other)), [])

    def test_every_single_byte_change_of_a_frame_is_dropped_or_changes_it(self):
        for at in range(len(self.REQ)):
            for flip in (1, 0x80):
                broken = bytearray(self.REQ)
                broken[at] ^= flip
                got = I.Parser().feed(bytes(broken))
                self.assertNotIn(I.Packet(3, b"\x02\x00"), got, (at, flip))

    def test_arbitrary_bytes_never_raise_and_the_buffer_stays_bounded(self):
        rng = random.Random(44)
        parser = I.Parser()
        for _ in range(300):
            chunk = bytes(
                rng.choice(b"IMPROV\x01\x03\x04\xff")
                if rng.random() < 0.5
                else rng.randrange(256)
                for _ in range(rng.randrange(1, 300))
            )
            parser.feed(chunk)
            self.assertLessEqual(len(parser.buf), I.OVERHEAD + I.MAX_DATA)


class Board:
    """The board's side as documented (a stand-in for `nota_core::improv::Session`): bytes in, bytes out."""

    def __init__(
        self, join="ok", ignore=0, echo=False, name="nota-1a2b", info=None, ready=True
    ):
        self.join, self.ignore, self.echo, self.name = join, ignore, echo, name
        self.info = info
        self.state = I.READY if ready else I.PROVISIONED
        self.parser = I.Parser()
        self.url = "http://192.168.1.50/"
        self.saw = []

    def on_bytes(self, data):
        out = b""
        for p in self.parser.feed(data):
            if self.ignore > 0:
                self.ignore -= 1
                continue
            out += self.answer(p)
        return out

    def answer(self, packet):
        none = I.frame(I.TYPE_ERROR_STATE, b"\x00")
        cmd = packet.data[0]
        self.saw.append(cmd)
        if cmd == I.CMD_STATE:
            return none + I.frame(I.TYPE_CURRENT_STATE, bytes([self.state]))
        if cmd == I.CMD_INFO:
            strings = self.info or ["microNOTA", "0.1.0", "ESP32-S3", self.name]
            return none + I.frame(I.TYPE_RESULT, I.strings_data(3, strings))
        out = none + I.frame(I.TYPE_CURRENT_STATE, bytes([I.PROVISIONING]))
        if self.echo:
            out += b"I (9) wifi: joining with " + packet.data[2:] + b"\r\n"
        if self.join == "ok":
            out += I.frame(I.TYPE_CURRENT_STATE, bytes([I.PROVISIONED])) + I.frame(
                I.TYPE_RESULT, I.strings_data(1, [self.url])
            )
        elif self.join == "fail":
            out += I.frame(I.TYPE_ERROR_STATE, b"\x03") + I.frame(
                I.TYPE_CURRENT_STATE, bytes([I.READY])
            )
        return out


class Wire:
    """A console stand-in with the two calls the step uses: `tap()` (raw chunks, cut in odd pieces with log text between) and `write()`."""

    def __init__(self, board):
        self.board, self.chunks, self.written = board, queue.Queue(), []
        self.fail_write = None

    def tap(self):
        return self

    def get(self, seconds):
        try:
            return self.chunks.get(timeout=seconds)
        except queue.Empty:
            return b""

    def close(self):
        pass

    def write(self, data):
        if self.fail_write:
            raise self.fail_write
        self.written.append(data)
        reply = self.board.on_bytes(data)
        if reply:
            self.chunks.put(b"I (7) log line\r\n")
            for at in range(0, len(reply), 7):
                self.chunks.put(reply[at : at + 7])


FAST = dict(ANSWER_S=0.6, RETRY_S=0.05, REPLY_S=0.3, SETTLE_S=0.05)


class Flows(unittest.TestCase):
    def setUp(self):
        for name, value in FAST.items():
            patcher = mock.patch.object(I, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def run_step(
        self, board, expect="joined", wire=None, host="", join_s=5, password=PASSWORD
    ):
        wire = wire or Wire(board)
        rows, address = I.run(wire, wire.write, SSID, password, expect, join_s, host)
        return rows, address, wire

    def verdicts(self, rows):
        return {name: ok for name, ok, _ in rows.rows}

    def test_a_join_is_asked_in_order_and_answers_the_address(self):
        board = Board()
        rows, address, wire = self.run_step(board, host="192.168.1.50")
        self.assertTrue(rows.passed, rows.lines())
        self.assertEqual(address, "192.168.1.50")
        self.assertEqual(
            list(self.verdicts(rows)),
            [
                "state",
                "device-info",
                "wifi-accepted",
                "joined",
                "address",
                "address-is-the-boards",
                "password-not-echoed",
            ],
        )
        self.assertEqual(board.saw, [I.CMD_STATE, I.CMD_INFO, I.CMD_WIFI])
        self.assertEqual(wire.written[-1], I.wifi_command(SSID, PASSWORD))

    def test_a_board_that_is_still_booting_gets_the_first_request_again(self):
        board = Board(ignore=3)
        rows, address, wire = self.run_step(board)
        self.assertTrue(rows.passed, rows.lines())
        self.assertGreaterEqual(sum(w == I.rpc(I.CMD_STATE) for w in wire.written), 4)
        self.assertEqual(address, "192.168.1.50")

    def test_a_board_that_never_answers_fails_the_state_row_and_asks_nothing_more(self):
        board = Board(ignore=10**6)
        rows, address, wire = self.run_step(board)
        self.assertEqual(self.verdicts(rows)["state"], False)
        self.assertNotIn("device-info", self.verdicts(rows))
        self.assertTrue(all(w == I.rpc(I.CMD_STATE) for w in wire.written))
        self.assertEqual(address, "")
        self.assertIn("awake on USB", rows.rows[0][2])

    def test_a_board_that_is_already_provisioned_fails_the_state_row(self):
        rows, _, wire = self.run_step(Board(ready=False))
        self.assertFalse(self.verdicts(rows)["state"])
        self.assertNotIn(I.wifi_command(SSID, PASSWORD), wire.written)

    def test_a_wrong_device_info_fails_the_row_and_the_wifi_is_not_sent(self):
        for info in (
            ["other", "0.1.0", "ESP32-S3", "n"],
            ["microNOTA", "", "ESP32-S3", "n"],
            ["microNOTA", "0.1.0", "ESP32", "n"],
            ["microNOTA", "0.1.0", "ESP32-S3"],
        ):
            rows, _, wire = self.run_step(Board(info=info))
            self.assertFalse(self.verdicts(rows)["device-info"], info)
            self.assertNotIn("wifi-accepted", self.verdicts(rows))
            self.assertNotIn(I.wifi_command(SSID, PASSWORD), wire.written)

    def test_a_join_that_is_not_answered_in_time_fails(self):
        rows, address, _ = self.run_step(Board(join="hang"), join_s=0.3)
        self.assertTrue(self.verdicts(rows)["wifi-accepted"])
        self.assertFalse(self.verdicts(rows)["joined"])
        self.assertEqual(address, "")

    def test_a_join_that_fails_on_a_run_that_expects_one_is_a_fail(self):
        rows, address, _ = self.run_step(Board(join="fail"))
        self.assertFalse(self.verdicts(rows)["joined"])
        self.assertIn("error unable to connect", rows.rows[3][2])

    def test_an_address_that_is_not_a_plain_ip_url_fails_the_address_row(self):
        board = Board()
        board.url = "http://nota.local/"
        rows, address, _ = self.run_step(board)
        self.assertTrue(self.verdicts(rows)["joined"])
        self.assertFalse(self.verdicts(rows)["address"])
        self.assertEqual(address, "")

    def test_an_address_other_than_the_hosts_fails_that_row(self):
        rows, _, _ = self.run_step(Board(), host="http://192.168.1.77/")
        self.assertFalse(self.verdicts(rows)["address-is-the-boards"])

    def test_a_failed_join_is_the_expected_answer_of_the_failed_run(self):
        board = Board(join="fail")
        rows, address, wire = self.run_step(board, expect="failed")
        self.assertTrue(rows.passed, rows.lines())
        self.assertEqual(address, "")
        self.assertEqual(wire.written[-1], I.wifi_command(SSID, I.WRONG_PASSWORD))
        self.assertNotIn(
            PASSWORD.encode(),
            b"".join(wire.written),
            "the real password is never sent in the failed run",
        )

    def test_a_join_that_works_with_the_wrong_password_fails_the_failed_run(self):
        rows, _, _ = self.run_step(Board(join="ok"), expect="failed")
        self.assertFalse(self.verdicts(rows)["join-failed"])

    def test_a_board_that_echoes_the_password_fails_the_run(self):
        rows, _, _ = self.run_step(Board(echo=True))
        self.assertFalse(self.verdicts(rows)["password-not-echoed"])
        self.assertNotIn(
            PASSWORD,
            rows.markdown() + "\n".join(rows.lines()),
            "even then the table does not hold it",
        )

    def test_a_port_that_refuses_the_bytes_fails_a_row_without_them(self):
        wire = Wire(Board())
        wire.fail_write = OSError(5, "Input/output error")
        rows, _, _ = self.run_step(Board(), wire=wire)
        self.assertFalse(rows.passed)
        self.assertEqual(self.verdicts(rows)["write"], False)
        self.assertIn("OSError", rows.markdown())

    def test_neither_the_table_nor_the_words_hold_the_password_or_the_name(self):
        for expect, board in (("joined", Board()), ("failed", Board(join="fail"))):
            rows, _, _ = self.run_step(board, expect=expect)
            text = rows.markdown() + "\n".join(rows.lines())
            self.assertNotIn(PASSWORD, text)
            self.assertNotIn(SSID, text)

    def test_an_open_network_has_no_password_to_echo(self):
        board = Board()
        rows, _, wire = self.run_step(board, password="")
        self.assertTrue(rows.passed, rows.lines())
        self.assertEqual(wire.written[-1], I.wifi_command(SSID, ""))


class OnAPty(unittest.TestCase):
    """The step on the real console class: a pseudo-terminal is the port, a thread is the board, with a join that takes a moment."""

    def setUp(self):
        for name, value in FAST.items():
            patcher = mock.patch.object(I, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self._tmp = support.tmpdir()
        self.addCleanup(self._tmp.cleanup)
        self.link = os.path.join(self._tmp.name, "ttyACM0")
        self.master, self.slave = os.openpty()
        os.symlink(os.ttyname(self.slave), self.link)
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.done = threading.Event()
        self.addCleanup(self.done.set)

    def board_thread(self, board, join_delay=0.2):
        import select as sel

        def run():
            while not self.done.is_set():
                if not sel.select([self.master], [], [], 0.05)[0]:
                    continue
                try:
                    data = os.read(self.master, 4096)
                except OSError:
                    return
                reply = board.on_bytes(data)
                head, sep, tail = reply.partition(
                    I.frame(I.TYPE_CURRENT_STATE, bytes([I.PROVISIONING]))
                )
                os.write(self.master, b"I (1) boot log\r\n" + head + sep)
                if tail:
                    time.sleep(join_delay)
                    os.write(self.master, tail)

        thread = threading.Thread(target=run, daemon=True)
        thread.start()
        return thread

    def test_the_whole_conversation_over_the_console_class(self):
        self.board_thread(Board())
        with mock.patch.object(C, "PORT", self.link):
            console = C.start(self._tmp.name, lambda *a: None)
        self.addCleanup(console.stop)
        time.sleep(0.2)
        tap = console.tap()
        rows, address = I.run(tap, console.write, SSID, PASSWORD, "joined", 5, "")
        tap.close()
        self.assertTrue(rows.passed, rows.lines())
        self.assertEqual(address, "192.168.1.50")
        self.assertEqual(console.taps, [], "the tap is closed")

    def test_the_failed_run_over_the_console_class(self):
        self.board_thread(Board(join="fail"))
        with mock.patch.object(C, "PORT", self.link):
            console = C.start(self._tmp.name, lambda *a: None)
        self.addCleanup(console.stop)
        time.sleep(0.2)
        rows, _ = I.run(console.tap(), console.write, SSID, PASSWORD, "failed", 5, "")
        self.assertTrue(rows.passed, rows.lines())


if __name__ == "__main__":
    unittest.main()
