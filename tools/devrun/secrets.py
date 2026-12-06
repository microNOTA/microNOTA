# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The secret sweep of `tools/devrun` no secret stays in a run folder.

`collect(rf, repo, board_path)` gathers the strings to look for (at least `MIN_LEN` characters): the string values of
`firmware/nota.local.toml` and of `board.local.toml` except those under a key that is no secret (`NON_SECRET_KEYS`: a new
key is a secret until listed), the LAN fake's `--api-key` and `--outlet-token` and their environment variables, the
run file's build `env` values and the CalDAV test secret. `sweep(run_dir, needles)` reads every file of the folder as bytes
(also the copied card files and the images) and deletes each file that holds one; it returns `(files checked, [relative names
deleted])`. Nothing here ever prints, logs or returns a secret: a caller names the file. Standard library only (this
module's name is why devrun.py loads siblings by path: `python3 -I` finds the standard library's `secrets` first).
"""

import os
import re
import tomllib

MIN_LEN = 6
NON_SECRET_KEYS = frozenset(
    {
        "host",
        "card_label",
        "wifi_ssid",
        "tz",
        "ntp_servers",
        "log_level",
        "tx_service_url",
        "release_url",
    }
)
CONFIG_FILE = os.path.join("firmware", "nota.local.toml")
CALDAV_SECRET = os.path.join("tools", "caldav", "config.local", "secret")
SECRET_FLAGS = ("--api-key", "--outlet-token")
SECRET_ENV = ("FAKESERVICE_KEY", "FAKEOUTLET_TOKEN")
OWN_FILES = (
    "runfile.toml",
    "runbook.md",
)  # copies of the committed run file, written by the harness
CHUNK = 1 << 20
_PAIR = re.compile(r'^\s*([A-Za-z0-9_.-]+)\s*=\s*"((?:[^"\\]|\\.)*)"', re.M)


def _strings(node, key=""):
    """(key, string) of every string in a parsed TOML value; a list or table passes its key down."""
    if isinstance(node, str):
        yield key, node
    elif isinstance(node, dict):
        for k, v in node.items():
            yield from _strings(v, k)
    elif isinstance(node, list):
        for v in node:
            yield from _strings(v, key)


def toml_secrets(path):
    """The secret string values of a local config file; none when it does not exist. An unparsable file is read line by line."""
    try:
        with open(path, "rb") as fh:
            raw = fh.read()
    except FileNotFoundError:
        return []
    try:
        pairs = list(_strings(tomllib.loads(raw.decode("utf-8"))))
    except (tomllib.TOMLDecodeError, UnicodeDecodeError):
        pairs = _PAIR.findall(raw.decode("utf-8", errors="replace"))
    return [v for k, v in pairs if k not in NON_SECRET_KEYS]


def flag_values(args):
    """The values of `--api-key` and `--outlet-token` in a command line (both `--flag V` and `--flag=V`)."""
    out = []
    for i, arg in enumerate(args):
        if arg in SECRET_FLAGS and i + 1 < len(args):
            out.append(args[i + 1])
        else:
            out += [
                arg.split("=", 1)[1] for f in SECRET_FLAGS if arg.startswith(f + "=")
            ]
    return out


def collect(rf, repo, board_path, environ=None):
    """The strings to sweep for, longest first, each at least MIN_LEN characters (as bytes)."""
    environ = os.environ if environ is None else environ
    found = toml_secrets(os.path.join(repo, CONFIG_FILE))
    found += toml_secrets(board_path)
    if rf.lan:
        found += flag_values(rf.lan["args"])
    found += [environ[n] for n in SECRET_ENV if n in environ]
    found += [v for v in rf.env.values() if isinstance(v, str)]
    try:
        with open(os.path.join(repo, CALDAV_SECRET), encoding="utf-8") as fh:
            found.append(fh.read().strip())
    except FileNotFoundError:
        pass
    unique = {s.encode("utf-8") for s in found if len(s) >= MIN_LEN}
    return sorted(unique, key=lambda b: (-len(b), b))


def holds(path, needles):
    """True when the file contains one of the byte strings; reads in chunks, a match across two chunks is found."""
    keep = max((len(n) for n in needles), default=1) - 1
    tail = b""
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(CHUNK)
            if not chunk:
                return False
            data = tail + chunk
            if any(n in data for n in needles):
                return True
            tail = data[-keep:] if keep else b""


def sweep(run_dir, needles):
    """Deletes every file of the folder that holds a needle; returns (files checked, sorted relative names deleted).
    The harness's own copies of the committed run file (`OWN_FILES`) are not searched: a fake's test key in its arguments is
    public by construction, and the run file is what names it."""
    checked, deleted = 0, []
    for top, _, names in os.walk(run_dir):
        for name in names:
            path = os.path.join(top, name)
            if os.path.islink(path) or (top == run_dir and name in OWN_FILES):
                continue
            checked += 1
            if needles and holds(path, needles):
                os.remove(path)
                deleted.append(os.path.relpath(path, run_dir))
    return checked, sorted(deleted)
