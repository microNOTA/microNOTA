# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The fakes of `tools/devrun` started before the flash, stopped at the end.

`fake_commands(rf, repo, run_dir)` names what a run file's `[fakes]` need: the board set's `cases <run>/fakes/lan` (it writes the
cases and the answers into the run folder), then `tools/fakeservice/fakeservice.py` with the run file's arguments and the
board set's `--evalset-cases` and `--evalset-answers`; for the release stand-in, the release board set's `cases
<run>/fakes/release` (the fixture releases, with the real images of the run file's `images` folder) then `releasefake.py`;
for CalDAV `reset.sh` then `start.sh` (a command without a log file runs to its end, one with a log is a server). `start(rf, repo, run_dir, log)` runs them, waits until the LAN fake's port answers
(a port that answers beforehand is another fake: refused), keeps the logs in `<run>/fakes/`, and returns a `Fakes` whose
`stop()` ends every process group (also after Ctrl-C: devrun.py calls it in a `finally`). Anything that does not start raises
`FakeError` and devrun.py fails the run before the flash. The CalDAV server (`caldav_hook`) is reset, started and
waited for the same way; its request log is `<run>/fakes/caldav.log`; `caldav_seed` then fills it with
`tools/caldav/seed.py` and the run file's arguments (a big seed takes minutes; its output goes to `setup.log`). A token or key
in an argument is shown as `<hidden>` in the log and the dry run. Standard library only.
"""

import os
import shlex
import signal
import socket
import subprocess
import time
import tomllib
import urllib.parse

LAN_PORT_DEFAULT = 8443  # fakeservice.py's own default
RELEASE_PORT_DEFAULT = (
    8444  # releasefake.py's API port; the files port (8445) follows with the redirect
)
FAKE_CONFIG = os.path.join("tools", "devrun", "fake.local.toml")
CALDAV_PORT_DEFAULT = 5232  # tools/caldav/start.sh's own default
START_TIMEOUT_S = 15.0
STOP_TIMEOUT_S = 5.0
SECRET_FLAGS = ("--api-key", "--outlet-token")


class FakeError(Exception):
    """A fake did not start (or was not wanted): the run fails before the flash."""


def mask(argv):
    """The command with the value of each secret flag replaced, for the log and the dry run."""
    out, hide = [], False
    for arg in argv:
        if hide:
            out.append("<hidden>")
            hide = False
        elif arg in SECRET_FLAGS:
            out.append(arg)
            hide = True
        elif any(arg.startswith(f + "=") for f in SECRET_FLAGS):
            out.append(arg.split("=", 1)[0] + "=<hidden>")
        else:
            out.append(arg)
    return out


def lan_port(args, default=LAN_PORT_DEFAULT):
    """The port a fake listens on: `--port N` of the run file's arguments, else the fake's own default."""
    port = default
    for i, arg in enumerate(args):
        raw = None
        if arg == "--port" and i + 1 < len(args):
            raw = args[i + 1]
        elif arg.startswith("--port="):
            raw = arg.split("=", 1)[1]
        if raw is not None:
            try:
                port = int(raw)
            except ValueError as exc:
                raise FakeError(f"--port {raw!r} is not a number") from exc
    if port == 0:
        raise FakeError(
            "--port 0 picks a free port the harness cannot wait for: name one"
        )
    return port


def release_port(args):
    """The API port of the release stand-in: `--port N` of the run file's arguments, else the stand-in's own default."""
    return lan_port(args, RELEASE_PORT_DEFAULT)


def config_host(repo):
    """The host of the LAN address the board is told about (`release_url` or `tx_service_url` of fake.local.toml): the
    stand-in puts it into the redirect and its certificate."""
    try:
        with open(os.path.join(repo, FAKE_CONFIG), "rb") as fh:
            doc = tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise FakeError(f"{FAKE_CONFIG}: {exc}") from exc
    for key in ("release_url", "tx_service_url"):
        host = urllib.parse.urlsplit(str(doc.get(key, ""))).hostname
        if host:
            return host
    raise FakeError(f"{FAKE_CONFIG} names no host (release_url or tx_service_url)")


def image_flags(images):
    """`--app-image TAG=FILE` and `--updater-image TAG=FILE` for the `<tag>-a.bin` and `<tag>-b.bin` of a folder."""
    flags = []
    if not images or not os.path.isdir(images):
        return flags
    for name in sorted(os.listdir(images)):
        stem, _, ext = name.rpartition("-")
        if ext not in ("a.bin", "b.bin") or not stem:
            continue
        flag = "--app-image" if ext == "a.bin" else "--updater-image"
        flags += [flag, f"{stem}={os.path.join(images, name)}"]
    return flags


def release_commands(rf, repo, run_dir):
    """The release stand-in's two commands: the fixture releases (to their end), then the server on the API port."""
    cfg = rf.release
    rel_dir = os.path.join(run_dir, "fakes", "release")
    cases = [
        "python3",
        "-I",
        "tools/fakeservice/boardsets/f10_releases.py",
        "cases",
        rel_dir,
        "--set",
        cfg["set"],
        *cfg["make_args"],
        *image_flags(cfg["images"]),
    ]
    server = [
        "python3",
        "tools/fakeservice/releasefake.py",
        "--dir",
        os.path.join(rel_dir, "releases"),
        *cfg["args"],
    ]
    if not any(
        a == "--files-host" or a.startswith("--files-host=") for a in cfg["args"]
    ):
        server += ["--files-host", config_host(repo)]
    return [
        (cases, {}, None),
        (server, {}, os.path.join(run_dir, "fakes", "release.log")),
    ]


def fake_commands(rf, repo, run_dir):
    """[(argv, extra env, log file)]; a command without a log file runs to its end, one with a log is a server."""
    cmds = []
    fakes_dir = os.path.join(run_dir, "fakes")
    if rf.lan:
        bs = rf.lan["boardset"]
        lan_dir = os.path.join(fakes_dir, "lan")
        args = list(rf.lan["args"])
        cmds.append(
            (
                [
                    "python3",
                    "-I",
                    f"tools/fakeservice/boardsets/{bs}.py",
                    "cases",
                    lan_dir,
                ],
                {},
                None,
            )
        )
        if not any(a.startswith("--evalset-cases") for a in args):
            args += ["--evalset-cases", os.path.join(lan_dir, "cases")]
        if not any(a.startswith("--evalset-answers") for a in args):
            args += ["--evalset-answers", os.path.join(lan_dir, "answers")]
        # no `-I`: the fake imports `orgfake` and `outletfake` from its own folder, which `-I` takes off the path
        cmds.append(
            (
                ["python3", "tools/fakeservice/fakeservice.py", *args],
                {},
                os.path.join(fakes_dir, "lan.log"),
            )
        )
    if rf.release:
        cmds += release_commands(rf, repo, run_dir)
    if rf.caldav:
        cmds += caldav_commands(rf, run_dir)
    return cmds


def caldav_commands(rf, run_dir):
    """`reset.sh`, `start.sh` (a server) and, with `caldav_seed`, `seed.py` against the server's port."""
    log = os.path.join(run_dir, "fakes", "caldav.log")
    cmds = [
        (["tools/caldav/reset.sh"], {}, None),
        (["tools/caldav/start.sh"], {"CALDAV_LOG": log}, log),
    ]
    if rf.caldav_seed:
        args = list(rf.caldav_seed)
        if not any(a.startswith("--base-url") for a in args):
            args += ["--base-url", f"https://127.0.0.1:{caldav_port()}"]
        cmds.append((["python3", "-I", "tools/caldav/seed.py", *args], {}, None))
    return cmds


class Fakes:
    """The running fakes of one run."""

    def __init__(self, log):
        self.log = log
        self.procs = []  # (name, Popen)

    def add(self, name, proc):
        self.procs.append((name, proc))

    def stop(self):
        for name, proc in reversed(self.procs):
            if proc.poll() is None:
                self._signal(proc, signal.SIGTERM)
                try:
                    proc.wait(timeout=STOP_TIMEOUT_S)
                except subprocess.TimeoutExpired:
                    self._signal(proc, signal.SIGKILL)
                    proc.wait()
            self.log("fake", f"{name} stopped (exit {proc.returncode})")
        self.procs = []

    @staticmethod
    def _signal(proc, sig):
        try:
            os.killpg(
                proc.pid, sig
            )  # the server runs in its own session: the whole group goes
        except (ProcessLookupError, PermissionError):
            pass


def port_answers(port, host="127.0.0.1"):
    with socket.socket() as sock:
        sock.settimeout(0.5)
        return sock.connect_ex((host, port)) == 0


def run_to_end(argv, extra_env, repo, setup_log):
    with open(setup_log, "ab") as fh:
        res = subprocess.run(
            argv,
            cwd=repo,
            env={**os.environ, **extra_env},
            stdin=subprocess.DEVNULL,
            stdout=fh,
            stderr=subprocess.STDOUT,
            check=False,
        )
    if res.returncode != 0:
        raise FakeError(
            f"{shlex.join(mask(argv))} exited {res.returncode} (output in {os.path.basename(setup_log)})"
        )


def spawn(argv, extra_env, repo, logfile):
    with open(logfile, "ab") as fh:
        return subprocess.Popen(
            argv,
            cwd=repo,
            env={**os.environ, **extra_env},
            stdin=subprocess.DEVNULL,
            stdout=fh,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )


def wait_for_port(proc, port, name, logfile, timeout_s, poll_s):
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout_s:
        if proc.poll() is not None:
            raise FakeError(
                f"{name} exited {proc.returncode} before it listened on port {port} (log {os.path.basename(logfile)})"
            )
        if port_answers(port):
            return time.monotonic() - t0
        time.sleep(poll_s)
    raise FakeError(
        f"{name} did not listen on port {port} within {timeout_s:g} s (log {os.path.basename(logfile)})"
    )


def caldav_port(environ=None):
    """The port `tools/caldav/start.sh` listens on: `CALDAV_PORT` of the environment, else 5232."""
    raw = (os.environ if environ is None else environ).get(
        "CALDAV_PORT", str(CALDAV_PORT_DEFAULT)
    )
    try:
        port = int(raw)
    except ValueError as exc:
        raise FakeError(f"CALDAV_PORT {raw!r} is not a number") from exc
    if not 0 < port < 65536:
        raise FakeError(f"CALDAV_PORT {raw!r} is not a port")
    return port


def caldav_hook(rf, repo, run_dir, log, fakes, timeout_s, poll_s, setup_log):
    """`reset.sh` (it stops a server of an earlier run and rewrites the seed), then `start.sh` as a server whose
    request log is `<run>/fakes/caldav.log`, then the wait for its port. A port that still answers after the reset is another
    server: refused. `start.sh` needs the venv and the LAN fake's certificate; without them it exits and the run fails."""
    port = caldav_port()
    (reset_argv, reset_env, _), (argv, env, logfile), *seed = caldav_commands(
        rf, run_dir
    )
    for script in (reset_argv[0], argv[0], *(s[0][2] for s in seed)):
        if not os.path.isfile(os.path.join(repo, script)):
            raise FakeError(f"the CalDAV server has no file {script}")
    log("fake", "run " + shlex.join(reset_argv))
    run_to_end(reset_argv, reset_env, repo, setup_log)
    if port_answers(port):
        raise FakeError(
            f"port {port} already answers: another CalDAV server is running; stop it first"
        )
    log("fake", f"start {shlex.join(argv)} > {os.path.relpath(logfile, run_dir)}")
    proc = spawn(argv, env, repo, logfile)
    fakes.add("caldav", proc)
    took = wait_for_port(proc, port, "the CalDAV server", logfile, timeout_s, poll_s)
    log("fake", f"the CalDAV server listens on port {port} after {took:.1f} s")
    for seed_argv, seed_env, _ in seed:
        log("fake", "run " + shlex.join(seed_argv) + " (a big seed takes minutes)")
        t0 = time.monotonic()
        run_to_end(seed_argv, seed_env, repo, setup_log)
        log("fake", f"the CalDAV server is seeded after {time.monotonic() - t0:.0f} s")


def start(rf, repo, run_dir, log, timeout_s=START_TIMEOUT_S, poll_s=0.1):
    fakes = Fakes(log)
    os.makedirs(os.path.join(run_dir, "fakes"), exist_ok=True)
    setup_log = os.path.join(run_dir, "fakes", "setup.log")
    try:
        if rf.lan:
            start_lan(rf, repo, run_dir, log, fakes, setup_log, timeout_s, poll_s)
        if rf.release:
            start_release(rf, repo, run_dir, log, fakes, setup_log, poll_s)
        if rf.caldav:
            caldav_hook(rf, repo, run_dir, log, fakes, timeout_s, poll_s, setup_log)
    except BaseException:
        fakes.stop()
        raise
    return fakes


def start_release(
    rf, repo, run_dir, log, fakes, setup_log, poll_s, timeout_s=START_TIMEOUT_S
):
    """The release stand-in: the fixture releases made into the run folder (real images, when `images` names a
    folder: the install runs need them), then `releasefake.py` on its API port, which the build config's `release_url` names."""
    cfg = rf.release
    images = cfg["images"]
    if images and not image_flags(images):
        raise FakeError(
            f"the release images folder {images} holds no <tag>-a.bin or <tag>-b.bin (tools/devrun/relimages.py makes them)"
        )
    port = release_port(cfg["args"])
    (cases_argv, cases_env, _), (argv, env, logfile) = release_commands(
        rf, repo, run_dir
    )
    for script in (cases_argv[2], argv[1]):
        if not os.path.isfile(os.path.join(repo, script)):
            raise FakeError(f"the release stand-in has no file {script}")
    if port_answers(port):
        raise FakeError(
            f"port {port} already answers: another release stand-in is running; stop it first"
        )
    log("fake", "run " + shlex.join(cases_argv) + " (the fixture releases)")
    run_to_end(cases_argv, cases_env, repo, setup_log)
    log("fake", f"start {shlex.join(argv)} > {os.path.relpath(logfile, run_dir)}")
    proc = spawn(argv, env, repo, logfile)
    fakes.add("release stand-in", proc)
    took = wait_for_port(proc, port, "the release stand-in", logfile, timeout_s, poll_s)
    log("fake", f"the release stand-in listens on port {port} after {took:.1f} s")


def start_lan(rf, repo, run_dir, log, fakes, setup_log, timeout_s, poll_s):
    port = lan_port(rf.lan["args"])
    (cases_argv, cases_env, _), (argv, env, logfile) = fake_commands(rf, repo, run_dir)[
        :2
    ]
    if not os.path.isfile(os.path.join(repo, cases_argv[2])):
        raise FakeError(f"board set {rf.lan['boardset']!r} has no file {cases_argv[2]}")
    if port_answers(port):
        raise FakeError(
            f"port {port} already answers: another fake is running; stop it first"
        )
    log("fake", "run " + shlex.join(mask(cases_argv)))
    run_to_end(cases_argv, cases_env, repo, setup_log)
    log("fake", f"start {shlex.join(mask(argv))} > {os.path.relpath(logfile, run_dir)}")
    proc = spawn(argv, env, repo, logfile)
    fakes.add("lan fake", proc)
    took = wait_for_port(proc, port, "the LAN fake", logfile, timeout_s, poll_s)
    log("fake", f"the LAN fake listens on port {port} after {took:.1f} s")
