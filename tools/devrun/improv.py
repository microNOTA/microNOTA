# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The `improv` step of `tools/devrun` an Improv Wi-Fi serial client.

The step plays what the flasher's page does after an install, on the console port: it asks the state (retrying while the board
boots), asks the device info, sends the Wi-Fi settings of `board.local.toml` and waits for the join's answer (`expect = "joined"`:
state *provisioned* and the page's address; `"failed"`: the network with a wrong password, error *unable to connect*, state *ready*
again). Every check is a row of a table that `devrun.py` adds to `checks.md`.

This is an independent implementation of the protocol (<https://www.improv-wifi.com/serial/>: `IMPROV`, version 1, type, length,
data, checksum = the byte sum mod 256), not a port of `nota_core::improv`; its tests carry a recorded byte stream of their own. The
password goes to the port and nowhere else: not to the run log, the table, an exception text or a command line, and the step
checks that the board's bytes do not echo it (a rule of the step). The network name is not printed either. Standard library only;
`console.py`'s `Console.tap()` and `write()` are the port (the tests give a stand-in with the same two calls).
"""

import re
import time
from collections import namedtuple

HEADER = b"IMPROV"
VERSION = 1
OVERHEAD = len(HEADER) + 3 + 1  # header, version, type, length ... checksum
MAX_DATA = 255

TYPE_CURRENT_STATE, TYPE_ERROR_STATE, TYPE_RPC, TYPE_RESULT = 1, 2, 3, 4
CMD_WIFI, CMD_STATE, CMD_INFO = 1, 2, 3
STATES = {
    0: "stopped",
    1: "authorization required",
    2: "ready",
    3: "provisioning",
    4: "provisioned",
}
ERRORS = {
    0: "none",
    1: "invalid rpc",
    2: "unknown command",
    3: "unable to connect",
    4: "not authorized",
    255: "unknown",
}
READY, PROVISIONING, PROVISIONED = 2, 3, 4
NO_ERROR, UNABLE_TO_CONNECT = 0, 3

FIRMWARE, CHIP = (
    "microNOTA",
    "ESP32-S3",
)  # the first and third `device info` strings
WRONG_PASSWORD = (
    "not-the-password"  # `expect = "failed"`: the saved network's name with this
)
ADDRESS_RE = re.compile(r"^http://(\d{1,3}(?:\.\d{1,3}){3})/$")
EXPECTS = ("joined", "failed")
JOIN_S_DEFAULT, JOIN_S_MIN, JOIN_S_MAX = (
    60,
    5,
    300,
)  # the step's `within`: the join and the clock sync

ANSWER_S = (
    20  # how long the board gets to answer the first request (it may still be booting)
)
RETRY_S = 2  # the first request is sent again this often
REPLY_S = 5  # a reply to a request that was answered before (info, Wi-Fi accepted)
SETTLE_S = 0.5  # late duplicates of a retried first request are read and dropped

Packet = namedtuple("Packet", "kind data")


def checksum(data):
    return sum(data) & 0xFF


def frame(kind, data=b""):
    if len(data) > MAX_DATA:
        raise ValueError("an Improv frame holds at most 255 data bytes")
    body = HEADER + bytes([VERSION, kind, len(data)]) + bytes(data)
    return body + bytes([checksum(body)])


def strings_data(command, strings):
    """The data of an RPC command or result: the command, the length of the strings that follow, each with its own length."""
    body = b""
    for s in strings:
        raw = s.encode("utf-8")
        if len(raw) > MAX_DATA:
            raise ValueError("an Improv string holds at most 255 bytes")
        body += bytes([len(raw)]) + raw
    return bytes([command, len(body)]) + body


def rpc(command, *strings):
    return frame(TYPE_RPC, strings_data(command, strings))


def wifi_command(ssid, password):
    return rpc(CMD_WIFI, ssid, password)


def read_strings(data):
    """(command, [strings]) of an RPC result's data, or None when it is not well-formed."""
    if len(data) < 2 or data[1] != len(data) - 2:
        return None
    out, rest = [], data[2:]
    while rest:
        n = rest[0]
        if len(rest) < 1 + n:
            return None
        try:
            out.append(rest[1 : 1 + n].decode("utf-8"))
        except UnicodeDecodeError:
            return None
        rest = rest[1 + n :]
    return data[0], out


def _partial_header(buf):
    """How many bytes at the end of `buf` could be the start of a header."""
    for n in range(min(len(buf), len(HEADER) - 1), 0, -1):
        if bytes(buf[-n:]) == HEADER[:n]:
            return n
    return 0


class Parser:
    """Cuts frames out of a console stream; log text between them is dropped, a bad frame costs one byte so a good one inside is found."""

    def __init__(self):
        self.buf = bytearray()

    def feed(self, data):
        self.buf += data
        out = []
        while True:
            at = self.buf.find(HEADER)
            if at < 0:
                del self.buf[: len(self.buf) - _partial_header(self.buf)]
                return out
            del self.buf[:at]
            if len(self.buf) < len(HEADER) + 3:
                return out
            if self.buf[len(HEADER)] != VERSION:
                del self.buf[:1]
                continue
            total = OVERHEAD + self.buf[len(HEADER) + 2]
            if len(self.buf) < total:
                return out
            if checksum(self.buf[: total - 1]) != self.buf[total - 1]:
                del self.buf[:1]
                continue
            out.append(
                Packet(
                    self.buf[len(HEADER) + 1],
                    bytes(self.buf[len(HEADER) + 3 : total - 1]),
                )
            )
            del self.buf[:total]


def describe(packet):
    """A packet in words, for the table (no strings of the Wi-Fi command ever come back from the board)."""
    d = packet.data
    if packet.kind == TYPE_CURRENT_STATE and len(d) == 1:
        return f"state {STATES.get(d[0], hex(d[0]))}"
    if packet.kind == TYPE_ERROR_STATE and len(d) == 1:
        return f"error {ERRORS.get(d[0], hex(d[0]))}"
    if packet.kind == TYPE_RESULT:
        got = read_strings(d)
        if got:
            return f"result {got[0]} {got[1]}"
    return f"packet {packet.kind} ({len(d)} B)"


class Rows:
    """The step's table of checks, the format of the page steps' (`| check | verdict | detail |`)."""

    def __init__(self, title):
        self.title, self.rows = title, []

    def check(self, name, ok, detail=""):
        self.rows.append((name, bool(ok), detail))
        return bool(ok)

    @property
    def passed(self):
        return bool(self.rows) and all(ok for _, ok, _ in self.rows)

    def lines(self):
        """The rows as printed to the console of the harness."""
        return [
            f"{'PASS' if ok else 'FAIL'}  {n}  {d}".rstrip() for n, ok, d in self.rows
        ]

    def markdown(self):
        out = [
            f"### {self.title}",
            "",
            "| check | verdict | detail |",
            "|-------|---------|--------|",
        ]
        for name, ok, detail in self.rows:
            out.append(
                f"| `{name}` | {'PASS' if ok else '**FAIL**'} | {detail.replace('|', '/')} |"
            )
        return "\n".join(out) + "\n"


class Client:
    """One conversation: `send` writes a request, `take(n, seconds)` waits for the next n packets of the board."""

    def __init__(self, tap, write, clock=time.monotonic):
        self.tap, self.write, self.clock = tap, write, clock
        self.parser, self.packets = Parser(), []
        self.heard = (
            bytearray()
        )  # everything the board sent, to check it never echoes the password

    def pull(self, seconds):
        data = self.tap.get(max(seconds, 0))
        if data:
            self.heard += data
            self.packets += self.parser.feed(data)
        return bool(data)

    def take(self, n, seconds):
        end = self.clock() + seconds
        while len(self.packets) < n and self.clock() < end:
            self.pull(end - self.clock())
        got, self.packets = self.packets[:n], self.packets[n:]
        return got

    def settle(self, seconds):
        end = self.clock() + seconds
        while self.clock() < end:
            self.pull(end - self.clock())
        self.packets = []


def _words(packets):
    return ", ".join(describe(p) for p in packets) or "nothing"


def _is(packet, kind, first):
    return (
        packet.kind == kind
        and packet.data[:1] == bytes([first])
        and len(packet.data) == 1
    )


def _ask_state(client, rows):
    """The first request, sent again until the board answers; the answer is `error none, state ready`."""
    end = client.clock() + ANSWER_S
    got = []
    while not got and client.clock() < end:
        client.write(rpc(CMD_STATE))
        got = client.take(1, RETRY_S)
    if not got:
        rows.check(
            "state",
            False,
            f"no answer in {ANSWER_S} s: the board must be awake on USB with its first setup not done",
        )
        return False
    got += client.take(1, REPLY_S)
    ok = (
        len(got) == 2
        and _is(got[0], TYPE_ERROR_STATE, NO_ERROR)
        and _is(got[1], TYPE_CURRENT_STATE, READY)
    )
    rows.check(
        "state", ok, _words(got) + ("" if ok else "; expected error none, state ready")
    )
    client.settle(SETTLE_S)
    return ok


def _ask_info(client, rows):
    client.write(rpc(CMD_INFO))
    got = client.take(2, REPLY_S)
    info = (
        read_strings(got[1].data)
        if len(got) == 2 and got[1].kind == TYPE_RESULT
        else None
    )
    ok = bool(
        len(got) == 2
        and _is(got[0], TYPE_ERROR_STATE, NO_ERROR)
        and info
        and info[0] == CMD_INFO
        and len(info[1]) == 4
        and info[1][0] == FIRMWARE
        and info[1][2] == CHIP
        and info[1][1]
        and info[1][3]
    )
    rows.check(
        "device-info",
        ok,
        f"{FIRMWARE} {info[1][1]}, {CHIP}, {info[1][3]}"
        if ok
        else _words(got) + f"; expected {FIRMWARE}, a version, {CHIP}, a name",
    )
    return ok


def _send_wifi(client, rows, ssid, password):
    client.write(wifi_command(ssid, password))
    got = client.take(2, REPLY_S)
    ok = (
        len(got) == 2
        and _is(got[0], TYPE_ERROR_STATE, NO_ERROR)
        and _is(got[1], TYPE_CURRENT_STATE, PROVISIONING)
    )
    rows.check(
        "wifi-accepted",
        ok,
        _words(got) + ("" if ok else "; expected error none, state provisioning"),
    )
    return ok


def _joined(client, rows, join_s, host):
    got = client.take(2, join_s)
    answer = (
        read_strings(got[1].data)
        if len(got) == 2 and got[1].kind == TYPE_RESULT
        else None
    )
    ok = bool(
        len(got) == 2
        and _is(got[0], TYPE_CURRENT_STATE, PROVISIONED)
        and answer
        and answer[0] == CMD_WIFI
        and len(answer[1]) == 1
    )
    rows.check(
        "joined",
        ok,
        _words(got)
        + (
            ""
            if ok
            else f"; expected state provisioned and the address, within {join_s} s"
        ),
    )
    if not ok:
        return ""
    match = ADDRESS_RE.match(answer[1][0])
    rows.check(
        "address", bool(match), answer[1][0] if match else "not http://<a.b.c.d>/"
    )
    if match and host:
        bare = re.sub(r"^https?://|/$", "", host)
        rows.check(
            "address-is-the-boards",
            bare == match.group(1),
            f"{match.group(1)} against board.local.toml's host",
        )
    return match.group(1) if match else ""


def _failed(client, rows, join_s):
    got = client.take(2, join_s)
    ok = (
        len(got) == 2
        and _is(got[0], TYPE_ERROR_STATE, UNABLE_TO_CONNECT)
        and _is(got[1], TYPE_CURRENT_STATE, READY)
    )
    rows.check(
        "join-failed",
        ok,
        _words(got)
        + (
            ""
            if ok
            else f"; expected error unable to connect, then state ready, within {join_s} s"
        ),
    )


def run(
    tap,
    write,
    ssid,
    password,
    expect="joined",
    join_s=JOIN_S_DEFAULT,
    host="",
    clock=time.monotonic,
):
    """The whole step on a console `tap` and its `write`; returns `(Rows, address)` (the address is "" unless the join was answered).
    A `write` that raises OSError ends the step with a failed row naming the error class, never the bytes."""
    rows = Rows(f"improv {expect}")
    client = Client(tap, write, clock)
    sent = password if expect == "joined" else WRONG_PASSWORD
    address = ""
    try:
        if (
            _ask_state(client, rows)
            and _ask_info(client, rows)
            and _send_wifi(client, rows, ssid, sent)
        ):
            if expect == "joined":
                address = _joined(client, rows, join_s, host)
            else:
                _failed(client, rows, join_s)
    except OSError as exc:
        rows.check(
            "write", False, f"the console port refused the bytes ({type(exc).__name__})"
        )
    heard = bytes(client.heard)
    echoed = bool(sent) and sent.encode("utf-8") in heard
    rows.check(
        "password-not-echoed",
        not echoed,
        "the board sent back the password"
        if echoed
        else f"{len(heard)} B from the board hold no password",
    )
    return rows, address
