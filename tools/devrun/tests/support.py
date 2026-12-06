# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Shared helpers of the devrun tests: modules loaded by path, a throwaway git repository, stub processes.

Nothing here may reach the board: every `Env` the tests build has stub runners that record their commands, and the
flash runner fails the test when it is called without the test having asked for it.
"""

import importlib.util
import os
import struct
import subprocess
import sys
import tempfile
import types

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(TOOL))


def load(name):
    key = f"devrun_test_{name}"
    if key in sys.modules:
        return sys.modules[key]
    spec = importlib.util.spec_from_file_location(key, os.path.join(TOOL, f"{name}.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules[key] = mod
    spec.loader.exec_module(mod)
    return mod


RUNFILE = """
[run]
name = "short"
user_minutes = 5
logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]

[build]
features = ["fieldlog", "fake-service"]

[[step]]
kind = "flash"

[[step]]
kind = "user"
say = "Wait for Home."

[[step]]
kind = "wait"
seconds = 25
why = "the idle sleep"

[[step]]
kind = "note"
say = "Nothing to do."

[[check]]
value = "stk_app.min"
op = ">="
limit = 2048
"""

# A run file the agent may start itself: no user and no card step.
AGENT_RUNFILE = """
[run]
name = "agent"
user_minutes = 5

[[step]]
kind = "flash"

[[step]]
kind = "wait"
seconds = 20

[[check]]
value = "stk_app.min"
op = ">="
limit = 2048
"""


def sh(cwd, *args):
    return subprocess.run(
        args, cwd=cwd, capture_output=True, text=True, check=True
    ).stdout


def make_repo(tmp):
    """A throwaway git repository shaped like the parts of the real one that devrun reads, committed on branch `main`."""
    os.makedirs(os.path.join(tmp, "firmware"))
    files = {
        "partitions.csv": "# Name, Type, SubType, Offset, Size\nnvs, data, nvs, 0x11000, 0x10000\napp0, app, ota_0, 0x30000, 6M\n",
        "sdkconfig.defaults": "CONFIG_X=y\nCONFIG_PARTITION_TABLE_OFFSET=0x10000\n",
        "sdkconfig.extra": "CONFIG_LIBC_NEWLIB=y\n",
        "firmware/Cargo.toml": '[features]\ndefault = ["placeholders"]\nplaceholders = []\nfieldlog = []\nfake-service = []\ndev-prefill = []\ndev-console = []\nspike-x = []\n'
        '\n[[bin]]\nname = "firmware"\npath = "src/main.rs"\n\n[[bin]]\nname = "spike_x"\npath = "src/bin/spike_x.rs"\n',
    }
    for name, text in files.items():
        with open(os.path.join(tmp, name), "w") as fh:
            fh.write(text)
    sh(tmp, "git", "init", "-q", "-b", "main")
    sh(tmp, "git", "config", "user.email", "t@example.invalid")
    sh(tmp, "git", "config", "user.name", "t")
    sh(tmp, "git", "add", ".")
    sh(tmp, "git", "commit", "-q", "-m", "init")
    return tmp


def table_bin(rows):
    """A binary partition table sector: (name, type, subtype, offset, size) entries, then 0xFF."""
    data = b"".join(
        struct.pack("<HBBII16sI", 0x50AA, kind, sub, offset, size, name.encode(), 0)
        for name, kind, sub, offset, size in rows
    )
    return data + b"\xff" * (0x1000 - len(data))


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as fh:
        fh.write(text)
    return path


class Stubs:
    """Records what the harness would have run; `build` makes the artifacts a cargo build would."""

    def __init__(self, repo, build_rc=0, flash_rc=0, make_artifacts=True):
        self.repo, self.build_rc, self.flash_rc, self.make_artifacts = (
            repo,
            build_rc,
            flash_rc,
            make_artifacts,
        )
        self.builds, self.flashes, self.sleeps, self.prompts, self.out = (
            [],
            [],
            [],
            [],
            [],
        )
        self.answers = []
        self.board = {0x10000: table_bin([("nvs", 1, 2, 0x11000, 0x10000), ("app0", 0, 0x10, 0x30000, 0x6C0000)])}
        self.reads = []  # the offsets the layout guard read
        self.on_sleep = None  # called with the number of sleeps so far
        self.exists_after = None  # list of answers for the port, consumed in order; the last one repeats

    def runner(self, argv, cwd=None, env=None, check=False):
        self.builds.append({"argv": argv, "cwd": cwd, "env": env})
        if self.make_artifacts and self.build_rc == 0:
            script = argv[-1]
            target = "target"
            if "--target-dir " in script:
                target = script.split("--target-dir ")[1].split()[0].strip("'")
            elf = "firmware"
            if "--bin " in script:
                elf = script.split("--bin ")[1].split()[0]
            profile = "release-fld" if "--profile release-fld " in script else "release"
            rel = os.path.join(cwd, target, "xtensa-esp32s3-espidf", profile)
            os.makedirs(rel, exist_ok=True)
            write(os.path.join(rel, elf), "ELF-bytes")
            write(os.path.join(rel, "bootloader.bin"), "BOOT-bytes")
        return types.SimpleNamespace(returncode=self.build_rc)

    def flash_runner(self, argv, cwd=None, check=False):
        if argv[1] == "read-flash":  # the layout guard: the board's sector at argv[5] from `board`
            self.reads.append(int(argv[5], 16))
            data = self.board.get(int(argv[5], 16), b"\xff" * 0x1000)
            with open(argv[-1], "wb") as fh:
                fh.write(data)
            return types.SimpleNamespace(returncode=0)
        self.flashes.append({"argv": list(argv), "cwd": cwd})
        return types.SimpleNamespace(returncode=self.flash_rc)

    def input(self, prompt=""):
        self.prompts.append(prompt)
        if self.answers:
            a = self.answers.pop(0)
            if isinstance(a, BaseException):
                raise a
            return a
        return ""

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        if self.on_sleep:
            self.on_sleep(len(self.sleeps))

    def exists(self, path):
        assert path == "/dev/ttyACM0", path
        if self.exists_after is None:
            return True
        return (
            self.exists_after.pop(0)
            if len(self.exists_after) > 1
            else self.exists_after[0]
        )

    def say(self, text=""):
        self.out.append(text)

    def env(self, devrun, hooks=None, **kw):
        h = {name: None for name in devrun.HOOKS}
        h.update(hooks or {})
        e = devrun.Env(
            runner=self.runner,
            flash_runner=self.flash_runner,
            input=self.input,
            sleep=self.sleep,
            exists=self.exists,
            out=self.say,
            hooks=h,
            **kw,
        )
        return e


def tmpdir():
    return tempfile.TemporaryDirectory(prefix="devrun-test-")
