# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The console capture of `tools/devrun` the board's serial text with the computer's clock.

`start(run_dir, log)` (called by devrun.py right after the flash) returns a `Console` whose thread opens the port read-only
(`os.open` with `O_NOCTTY | O_NONBLOCK`, raw mode by `termios`), writes every line to `console.txt` as
`<ISO time with ms and offset>  <text>`, and, when the port is lost (EIO, a hang-up, the path gone: a deep sleep or a
reset), notes `-- console lost` and polls the path every `POLL_S` until it reopens (`-- console reopened`), far inside
the 2 s reopen limit. A lost console is a note, never a failure of the run; the console is a help, never the source of a
check (the card is), with one exception: the `improv` step listens through `tap()` and writes through `write()`.
Opening the port raises DTR and RTS, which does not reset the chip's USB Serial/JTAG; the harness never resets the chip but
through the flash. Standard library only; the port is a parameter so the tests use a pty.
"""

import datetime
import os
import queue
import select
import termios
import threading
import time
import tty

PORT = "/dev/ttyACM0"  # the tests replace it with a pty's path
POLL_S = 0.2  # how often a lost port is tried again (the reopen limit is 2 s)
FILE_NAME = "console.txt"
READ_BYTES = 4096
WRITE_PIECE = 32  # `write` sends this many bytes, then pauses: the chip's USB Serial/JTAG buffer is small
WRITE_PAUSE_S = 0.01
WRITE_WAIT_S = 2  # how long a full port may stay full before `write` gives up


class Tap:
    """The raw bytes the console reads from `tap()` on, in order; `get` returns b"" when nothing came in time."""

    def __init__(self, console):
        self.console, self.chunks = console, queue.Queue()

    def get(self, seconds):
        try:
            return self.chunks.get(timeout=seconds)
        except queue.Empty:
            return b""

    def close(self):
        self.console.untap(self)


class Console:
    """One capture: a thread that reads `path` into `out_path` until `stop()`."""

    def __init__(self, path, out_path, log, poll_s=POLL_S, now=None):
        self.path, self.log, self.poll_s = path, log, poll_s
        self.now = now or (lambda: datetime.datetime.now().astimezone())
        self.out = open(out_path, "a", encoding="utf-8")
        self.opens = 0
        self.losses = 0
        self.lines = 0
        self.pending = b""
        self.taps = []
        self._stop = threading.Event()
        self.thread = threading.Thread(
            target=self._run, name="devrun-console", daemon=True
        )
        self.thread.start()

    def stop(self):
        self._stop.set()
        self.thread.join(timeout=5)
        if self.opens == 0:
            self._note("console never opened")
        self.log(
            "console",
            f"stopped: {self.lines} line(s), opened {self.opens} time(s), lost {self.losses} time(s)",
        )
        self.out.close()

    def tap(self):
        tap = Tap(self)
        self.taps.append(tap)
        return tap

    def untap(self, tap):
        if tap in self.taps:
            self.taps.remove(tap)

    def write(self, data):
        """Writes bytes to the port in small pieces (the improv step's requests); raises OSError when the port is gone or stays full."""
        fd = os.open(self.path, os.O_WRONLY | os.O_NOCTTY | os.O_NONBLOCK)
        try:
            for start in range(0, len(data), WRITE_PIECE):
                piece = data[start : start + WRITE_PIECE]
                end = time.monotonic() + WRITE_WAIT_S
                while piece:
                    try:
                        piece = piece[os.write(fd, piece) :]
                    except BlockingIOError:
                        left = end - time.monotonic()
                        if left <= 0 or not select.select([], [fd], [], left)[1]:
                            raise TimeoutError("the console port stayed full") from None
                time.sleep(WRITE_PAUSE_S)
        finally:
            os.close(fd)

    def _emit(self, text):
        stamp = self.now().isoformat(timespec="milliseconds")
        self.out.write(f"{stamp}  {text}\n")
        self.out.flush()

    def _note(self, text):
        self._emit(f"-- {text}")
        self.log("console", text)

    def _open(self):
        try:
            fd = os.open(self.path, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
        except OSError:
            return None
        try:
            tty.setraw(fd)
        except termios.error:
            pass  # not a terminal (a test's file): read it as it is
        return fd

    def _lines_from(self, data):
        self.pending += data
        while b"\n" in self.pending:
            line, self.pending = self.pending.split(b"\n", 1)
            self.lines += 1
            self._emit(line.rstrip(b"\r").decode("utf-8", errors="replace"))

    def _flush_pending(self):
        if self.pending:
            self.lines += 1
            self._emit(self.pending.rstrip(b"\r").decode("utf-8", errors="replace"))
            self.pending = b""

    def _read(self, fd):
        """Reads until the port is lost (False) or `stop()` (True)."""
        while not self._stop.is_set():
            try:
                ready, _, _ = select.select([fd], [], [], self.poll_s)
            except (OSError, ValueError):
                return False
            if not ready:
                if not os.path.exists(self.path):
                    return False
                continue
            try:
                data = os.read(fd, READ_BYTES)
            except BlockingIOError:
                continue
            except OSError:
                return False
            if not data:
                return False
            for tap in list(self.taps):
                tap.chunks.put(data)
            self._lines_from(data)
        return True

    def _run(self):
        fd = None
        try:
            while not self._stop.is_set():
                if fd is None:
                    fd = self._open()
                    if fd is None:
                        self._stop.wait(self.poll_s)
                        continue
                    self.opens += 1
                    self._note(
                        "console open" if self.opens == 1 else "console reopened"
                    )
                if not self._read(fd):
                    os.close(fd)
                    fd = None
                    self._flush_pending()
                    self.losses += 1
                    self._note("console lost")
        finally:
            if fd is not None:
                os.close(fd)
            self._flush_pending()


def start(run_dir, log, port=None):
    return Console(port or PORT, os.path.join(run_dir, FILE_NAME), log)
