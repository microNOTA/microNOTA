# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the console capture on pseudo-terminals. The real port is never opened.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import time
import unittest
from unittest import mock

import support

C = support.load("console")
FLASH = support.load("flash")
STAMP = r"\d{4}-\d{2}-\d{2}T\d\d:\d\d:\d\d\.\d{3}[+-]\d\d:\d\d"


class Pty:
    """A pseudo-terminal behind a symlink, so the port can 'disappear' and 'come back' under the same name."""

    def __init__(self, link):
        self.link = link
        self.master = self.slave = None

    def plug(self):
        self.master, self.slave = os.openpty()
        if os.path.lexists(self.link):
            os.remove(self.link)
        os.symlink(os.ttyname(self.slave), self.link)

    def unplug(self):
        for fd in (self.master, self.slave):
            if fd is not None:
                os.close(fd)
        self.master = self.slave = None
        if os.path.lexists(self.link):
            os.remove(self.link)

    def send(self, data):
        os.write(self.master, data)


class ConsoleTest(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.dir = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.link = os.path.join(self.dir, "ttyACM0")
        self.pty = Pty(self.link)
        self.addCleanup(self.pty.unplug)
        self.logged = []
        self.log = lambda kind, text: self.logged.append((kind, text))
        self.console = None

    def start(self):
        with mock.patch.object(C, "PORT", self.link):
            self.console = C.start(self.dir, self.log)
        self.addCleanup(self.stop)
        return self.console

    def stop(self):
        if self.console is not None and self.console.thread.is_alive():
            self.console.stop()

    def text(self):
        with open(os.path.join(self.dir, "console.txt")) as fh:
            return fh.read()

    def wait_for(self, needle, seconds=3.0):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if needle in self.text():
                return time.monotonic()
            time.sleep(0.02)
        self.fail(
            f"{needle!r} did not appear in {seconds} s; console.txt:\n{self.text()}"
        )

    def test_the_port_is_the_flash_port_and_the_tests_never_use_it(self):
        self.assertEqual(C.PORT, FLASH.PORT)
        self.assertEqual(FLASH.PORT, "/dev/ttyACM0")
        self.assertNotEqual(self.link, C.PORT)

    def test_lines_carry_the_computers_time_and_lose_their_carriage_returns(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"boot: ok\r\nsecond line\r\n")
        self.wait_for("second line")
        lines = self.text().splitlines()
        self.assertEqual(len(lines), 3, lines)
        for line in lines:
            self.assertRegex(line, "^" + STAMP + "  ")
        self.assertTrue(lines[1].endswith("  boot: ok"))
        self.assertTrue(lines[2].endswith("  second line"))
        self.assertNotIn("\r", self.text())

    def test_a_line_split_over_two_reads_is_one_line_and_a_partial_one_is_kept_at_the_end(
        self,
    ):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"half ")
        time.sleep(0.4)
        self.pty.send(b"and half\npartial")
        self.wait_for("half and half")
        self.console.stop()
        lines = self.text().splitlines()
        self.assertTrue(any(line.endswith("  half and half") for line in lines), lines)
        self.assertTrue(any(line.endswith("  partial") for line in lines), lines)

    def test_a_lost_console_is_noted_and_the_port_is_read_again_within_p_run_reopen(
        self,
    ):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"before the sleep\n")
        self.wait_for("before the sleep")
        self.pty.unplug()  # the board sleeps: the USB device goes away
        self.wait_for("-- console lost")
        time.sleep(0.5)
        self.pty.plug()  # the board wakes: a new device under the same name
        came_back = time.monotonic()
        seen = self.wait_for("-- console reopened", seconds=2.0)
        self.assertLess(seen - came_back, 2.0)  # the reopen limit
        self.pty.send(b"after the wake\n")
        self.wait_for("after the wake")
        self.console.stop()
        self.assertEqual(self.console.losses, 1)
        self.assertEqual(self.console.opens, 2)
        self.assertIn(("console", "console lost"), self.logged)
        self.assertIn(("console", "console reopened"), self.logged)

    def test_the_pty_closed_at_the_master_end_alone_is_a_loss_too(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        os.close(self.pty.master)  # the slave stays open here: the read fails with EIO
        self.pty.master = None
        self.wait_for("-- console lost")

    def test_a_port_that_never_appears_is_noted_not_failed(self):
        self.start()
        time.sleep(0.5)
        self.console.stop()
        self.assertIn("-- console never opened", self.text())
        self.assertEqual(self.console.opens, 0)

    def test_a_port_that_appears_late_is_opened(self):
        self.start()
        time.sleep(0.5)
        self.pty.plug()
        self.wait_for("-- console open")
        self.pty.send(b"late\n")
        self.wait_for("late")

    def test_stop_returns_and_summarises_in_the_run_log(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"a\nb\n")
        self.wait_for("  b")
        self.console.stop()
        self.assertFalse(self.console.thread.is_alive())
        summary = [t for k, t in self.logged if t.startswith("stopped")]
        self.assertEqual(len(summary), 1)
        self.assertRegex(summary[0], r"2 line\(s\), opened 1 time\(s\), lost 0")

    def test_undecodable_bytes_do_not_stop_the_capture(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"bad \xff\xfe bytes\nnext\n")
        self.wait_for("next")
        self.assertRegex(self.text(), r"bad .* bytes")

    def test_a_tap_gets_the_raw_bytes_from_its_start_on_and_a_closed_tap_none(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.send(b"before\n")
        self.wait_for("before")
        tap = self.console.tap()
        self.assertEqual(
            tap.get(0.05), b"", "nothing yet: the bytes before the tap are not replayed"
        )
        self.pty.send(b"IMPROV\x01\xff\n")
        got = b""
        end = time.monotonic() + 3
        while b"\n" not in got and time.monotonic() < end:
            got += tap.get(0.1)
        self.assertEqual(got, b"IMPROV\x01\xff\n")
        tap.close()
        self.assertEqual(self.console.taps, [])
        self.pty.send(b"after\n")
        self.wait_for("after")
        self.assertEqual(tap.get(0.05), b"")

    def test_write_sends_all_the_bytes_to_the_port_over_several_pieces(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        data = bytes(range(1, 101))
        with mock.patch.object(C, "WRITE_PAUSE_S", 0):
            self.console.write(data)
        got = b""
        end = time.monotonic() + 3
        while len(got) < len(data) and time.monotonic() < end:
            got += os.read(self.pty.master, 4096)
        self.assertEqual(got, data)

    def test_write_to_a_port_that_is_gone_raises_oserror(self):
        self.pty.plug()
        self.start()
        self.wait_for("-- console open")
        self.pty.unplug()
        with self.assertRaises(OSError):
            self.console.write(b"x")


if __name__ == "__main__":
    unittest.main()
