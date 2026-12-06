# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The device-run harness: `devrun run|runbook|compare`.

`run FILE` reads and validates the run file (runfile.py), applies the git rule (an uncommitted tracked change or a detached
HEAD: exit 2 before any build), builds the image in this worktree and copies the ELF and `bootloader.bin` into the run
folder, starts the fakes, runs the steps (`flash` through flash.py, `user`, `wait`, `note`, `http`, `page`, `improv`, `card`) and writes
`run.log` with the computer's time for every command and step. `--dry-run` prints the same and touches nothing.
The hook modules beside this file are loaded by path: `console.py` (after the flash), `fakes.py` (before it), `card.py`
(the `card` step), `secrets.py` (the sweep) and `compare.py` (`devrun compare`); a run that needs `fakes` or `card` whose
module is missing is refused. The end of a run (`finish`) is the analysis (`analyse.py --assert` over the card's logs), the
secret sweep and the verdict line.
Exit codes: 0 PASS, 1 FAIL, 2 refused.
Standard library only; run it as `python3 -I` (the `devrun` wrapper does), so sibling modules are loaded by path.
"""

import argparse
import builtins
import collections
import datetime
import importlib.util
import json
import os
import re
import shlex
import shutil
import socket
import subprocess
import sys
import threading
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
RUN_ROOT = "/tmp/opencode/devrun"  # a run folder is <root>/<run>-<nnnn>/
BOARD_FILE = os.path.join(
    HERE, "board.local.toml"
)  # git-ignored: host, token, password, card_label
FAKE_CONFIG = os.path.join(
    "tools", "devrun", "fake.local.toml"
)  # git-ignored: the build config of a run with the LAN fake
TARGET = "xtensa-esp32s3-espidf"
DEV_CONSOLE = "dev-console"  # firmware/Cargo.toml: the developer build every board run uses
SDKCONFIG_VAR = "ESP_IDF_SDKCONFIG_DEFAULTS"
RUSTFLAGS_VAR = "RUSTFLAGS"
SHOWN_VARS = (
    SDKCONFIG_VAR,
    RUSTFLAGS_VAR,
)  # set by the harness, never a secret: run.log shows them
HOOKS = (
    "console",
    "fakes",
    "card",
    "secrets",
    "improv",
)  # the optional modules, loaded by path when present
EXIT_PASS, EXIT_FAIL, EXIT_REFUSED = 0, 1, 2
PAGE_TOKEN_VAR, PAGE_PASSWORD_VAR = (
    "NOTA_BOARD_TOKEN",
    "NOTA_PAGE_PASSWORD",
)  # a page step's conductor reads them; never on its command line
WIFI_SSID_VAR, WIFI_PASSWORD_VAR = (
    "NOTA_WIFI_SSID",
    "NOTA_WIFI_PASSWORD",
)  # the improv network, for a conductor that looks for it in pages
PAGE_TIMEOUT_S = 300

try:
    import readline  # editable prefilled input where the platform has it
except ImportError:  # pragma: no cover
    readline = None


def load_module(name):
    """A sibling module by path (`python3 -I` has no script directory on sys.path). None when the file is absent."""
    key = f"devrun_{name}"
    if key in sys.modules:
        return sys.modules[key]
    path = os.path.join(HERE, f"{name}.py")
    if not os.path.isfile(path):
        return None
    spec = importlib.util.spec_from_file_location(key, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[key] = mod
    spec.loader.exec_module(mod)
    return mod


runfile = load_module("runfile")
flash = load_module("flash")


class Refused(Exception):
    """The run is refused before anything is built or run (exit 2)."""


class Env:
    """Everything that touches the world, replaceable by a test: processes, the keyboard, time, the board's port."""

    def __init__(self, **kw):
        self.runner = subprocess.run  # builds and git
        self.flash_runner = subprocess.run  # the only call that touches the board
        self.input = input
        self.sleep = time.sleep
        self.now = lambda: datetime.datetime.now().astimezone()
        self.exists = os.path.exists
        self.out = lambda text="": print(text, flush=True)
        self.http = urllib.request.urlopen
        self.hooks = {name: load_module(name) for name in HOOKS}
        self.size_lookup = size_record_lookup
        self.script = (
            subprocess.run
        )  # a page step's conductor (the board set's `page <do>`)
        self.capture = (
            subprocess.run
        )  # the analyser, udisksctl, findmnt: called with capture_output=True
        self.signer = sign_app_image  # A's ELF -> the padded image signed with the development key (a test stubs it)
        self.__dict__.update(kw)

    def ask(self, prompt, prefill=""):
        """`input`, with `prefill` already typed and editable (readline); a stand-in `input` just gets the prompt."""
        if prefill and self.input is builtins.input and readline is not None:
            readline.set_startup_hook(lambda: readline.insert_text(prefill))
            try:
                return self.input(prompt)
            finally:
                readline.set_startup_hook()
        return self.input(prompt)

    def lan_prefix(self):
        return own_lan_prefix()


def own_lan_prefix(fallback="192.168.1."):
    """The first three numbers of this computer's address on the LAN ("192.168.1."): a UDP connect sends nothing, it only picks the route."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("192.0.2.1", 9))
            parts = s.getsockname()[0].split(".")
    except OSError:
        return fallback
    return ".".join(parts[:3]) + "." if len(parts) == 4 else fallback


class RunLog:
    """run.log: one line per command and step with the computer's time; flushed at once.
    The console thread writes to it too, so a line is one locked write."""

    def __init__(self, path, env):
        self.fh = open(path, "a", encoding="utf-8") if path else None
        self.env = env
        self.lines = []
        self.lock = threading.Lock()

    def __call__(self, kind, text):
        with self.lock:
            stamp = self.env.now().isoformat(timespec="milliseconds")
            line = f"{stamp}  {kind:<7} {text}"
            self.lines.append(line)
            if self.fh:
                self.fh.write(line + "\n")
                self.fh.flush()

    def close(self):
        if self.fh:
            self.fh.close()


# ---------------------------------------------------------------- the git rule


def git(repo, *args, env=None):
    return subprocess.run(
        ["git", "-C", repo, *args], capture_output=True, text=True, check=False
    )


def git_state(repo, env=None):
    """(branch, commit); raises Refused for an uncommitted tracked change or a HEAD that is not a branch's head."""
    st = git(repo, "status", "--porcelain", "--untracked-files=no", env=env)
    if st.returncode != 0:
        raise Refused(f"git status failed in {repo}: {st.stderr.strip()}")
    if st.stdout.strip():
        n = len(st.stdout.strip().splitlines())
        raise Refused(
            f"the worktree has {n} uncommitted change(s) in tracked files: commit them first (the image is built from the committed tree)"
        )
    sym = git(repo, "symbolic-ref", "-q", "HEAD", env=env)
    if sym.returncode != 0 or not sym.stdout.strip().startswith("refs/heads/"):
        raise Refused(
            "HEAD is not a branch head (detached): check out the branch first"
        )
    commit = git(repo, "rev-parse", "HEAD", env=env)
    if commit.returncode != 0:
        raise Refused("git rev-parse HEAD failed")
    return sym.stdout.strip().removeprefix("refs/heads/"), commit.stdout.strip()


def git_tracked(repo, name, env=None):
    return git(repo, "ls-files", "--error-unmatch", "--", name, env=env).returncode == 0


# ---------------------------------------------------------------- the build


class BuildPlan:
    def __init__(
        self, argv, script, env, release_dir, features, overlays, elf="firmware"
    ):
        self.argv, self.script, self.env = argv, script, env
        self.release_dir, self.features, self.overlays = release_dir, features, overlays
        self.elf = elf  # the ELF the build makes: `firmware`, or the run file's `bin`
        self.updater_plan = None  # B's build and its flash command, for a run file with `updater = true`
        self.updater_argv = None
        self.sign_app = False  # `sign_app = true`: the signed image is made after A's build and written over app0 after the flash
        self.signed_argv = None


def firmware_manifest(repo):
    with open(os.path.join(repo, "firmware", "Cargo.toml"), "rb") as fh:
        return tomllib.load(fh)


def firmware_features(repo):
    return set(firmware_manifest(repo).get("features", {}))


def firmware_bins(repo):
    return {b.get("name") for b in firmware_manifest(repo).get("bin", [])}


def fake_config(rf, repo):
    """The build config of a run with the LAN fake (`NOTA_CONFIG`), or None for a run without one.

    The firmware reads `tx_service_url` only with `dev-prefill`; without it a `fake-service` build sends the memo, with the
    user's own key, to the real service (seen on a first run). So the run is refused unless `tools/devrun/fake.local.toml`
    names the fake with the port the fake listens on, and holds nothing else that is a secret (the ELF is kept in the run
    folder, where the sweep would delete it).
    """
    if not rf.lan and not rf.release:
        return None
    if "dev-prefill" not in rf.features:
        if "fake-service" in rf.features:
            raise Refused(
                "a build with the LAN fake needs the feature dev-prefill: only it reads the build config that names the fake"
            )
        return None
    path = os.path.join(repo, FAKE_CONFIG)
    try:
        with open(path, "rb") as fh:
            doc = tomllib.load(fh)
    except FileNotFoundError:
        raise Refused(
            f'{FAKE_CONFIG} is missing: one line, tx_service_url = "https://<LAN IP>:<fake port>"'
        ) from None
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise Refused(f"{FAKE_CONFIG}: {exc}") from exc
    allowed = set(load_module("secrets").NON_SECRET_KEYS)
    if str(doc.get("tx_api_key", "")).startswith("fake"):
        allowed.add(
            "tx_api_key"
        )  # a made-up key for the fake (it accepts any); the board's own empty store takes it once
    secret_keys = sorted(set(doc) - allowed)
    if secret_keys:
        raise Refused(
            f"{FAKE_CONFIG} holds keys that would be compiled into the image ({', '.join(secret_keys)}): keep only tx_service_url and release_url"
        )
    fakes = load_module("fakes")
    try:
        wanted = []
        if rf.lan:
            wanted.append(("tx_service_url", fakes.lan_port(rf.lan["args"])))
        if rf.release:
            wanted.append(("release_url", fakes.release_port(rf.release["args"])))
    except fakes.FakeError as exc:
        raise Refused(str(exc)) from exc
    for key, want in wanted:
        url = urllib.parse.urlsplit(str(doc.get(key, "")))
        if url.scheme != "https" or not url.hostname:
            raise Refused(f'{FAKE_CONFIG} needs {key} = "https://<LAN IP>:<port>"')
        if (url.port or 443) != want:
            raise Refused(
                f"{FAKE_CONFIG}: {key} has port {url.port or 443}, the fake listens on {want}"
            )
    return path


SIGNING_KEY = os.path.join(
    "tools", "release", "keys", "dev.local.pem"
)  # git-ignored: the development key that signs A's image and the update runs' releases
UPDATER_FEATURES = (
    "updater",
    "dev-console",
)  # B trusts the development key like A, so the update runs' images pass its check


def build_plan(rf, repo, env=None, updater=False):
    """The build command and its environment; refuses an unknown feature or an overlay that is not a tracked file.

    `updater=True` is B's build of a run file with `updater = true`: the `updater` bin without the placeholders
    and without the run's own features (B has no radio, no fake and no field log), on the same sdkconfig as A."""
    known = firmware_features(repo)
    if updater:
        missing = [f for f in UPDATER_FEATURES if f not in known]
        if missing or "updater" not in firmware_bins(repo):
            raise Refused(
                "updater = true needs the feature(s) "
                + ", ".join(UPDATER_FEATURES)
                + " and the [[bin]] updater in firmware/Cargo.toml"
            )
    for f in rf.features:
        if f not in known:
            raise Refused(
                f"build feature {f!r} is not a feature of firmware/Cargo.toml"
            )
    bin_name = "updater" if updater else rf.bin
    for o in rf.sdkconfig:
        if not git_tracked(repo, o, env):
            raise Refused(f"sdkconfig overlay {o!r} is not a tracked file")
        with open(os.path.join(repo, o), encoding="utf-8") as fh:
            if "CONFIG_PARTITION_TABLE_OFFSET" in fh.read():
                raise Refused(
                    f"sdkconfig overlay {o!r} sets CONFIG_PARTITION_TABLE_OFFSET: the flash uses {flash.DEFAULTS}'s"
                )
    if rf.bin and rf.bin not in firmware_bins(repo):
        raise Refused(f"build bin {rf.bin!r} is not a [[bin]] of firmware/Cargo.toml")
    args = [
        "cargo",
        "+esp",
        "build",
        "-p",
        "firmware",
        *(["--profile", rf.cargo_profile] if rf.field else ["--release"]),
        "--target",
        TARGET,
        "-Zbuild-std=std,panic_abort",
        "--locked",
    ]
    if updater or not rf.default_features:
        args.append("--no-default-features")
    if bin_name:
        args += ["--bin", bin_name]
    features = ["fieldlog"] if rf.field else []
    features += [f for f in rf.features if f not in features and not updater]
    features += [f for f in UPDATER_FEATURES if updater]
    # a board build of the product's image trusts the development key, which signs the update runs' images
    if (
        not rf.field
        and not bin_name
        and DEV_CONSOLE in known
        and DEV_CONSOLE not in features
    ):
        features.append(DEV_CONSOLE)
    if features:
        args += ["--features", ",".join(features)]
    if rf.rustflags and not rf.replace_rustflags:
        args += ["--config", f"target.{TARGET}.rustflags=" + json.dumps(rf.rustflags)]
    if rf.target_dir:
        args += ["--target-dir", rf.target_dir]
    script = ". ~/export-esp.sh && " + " ".join(shlex.quote(a) for a in args)
    benv = dict(rf.env)
    config = None if updater else fake_config(rf, repo)
    if config:
        benv["NOTA_CONFIG"] = config
    # esp-idf-sys resolves a relative path against the folder six levels above its out/: right for target/ only
    files = ["sdkconfig.defaults", *rf.sdkconfig]
    if rf.target_dir:
        files = [os.path.join(os.path.abspath(repo), f) for f in files]
    benv[SDKCONFIG_VAR] = ";".join(files)
    if rf.replace_rustflags:
        # `--config` and CARGO_TARGET_<triple>_RUSTFLAGS join the config's target rustflags; only RUSTFLAGS replaces them
        benv[RUSTFLAGS_VAR] = " ".join(rf.rustflags)
    release = os.path.join(repo, rf.target_dir or "target", TARGET, rf.cargo_profile)
    return BuildPlan(
        ["bash", "-c", script],
        script,
        benv,
        release,
        features,
        list(rf.sdkconfig),
        bin_name or "firmware",
    )


def sign_app_image(repo, run_dir, log, env):
    """`firmware.signed.bin` of the run folder: A's ELF as a padded image (`esptool elf2image --secure-pad-v2`) signed with the
    development key, as `relimages.py` makes the releases' images; the descriptor is checked. False after logging why not."""
    rel = load_module("relimages")
    elf = os.path.join(run_dir, flash.ELF_NAME)
    out = os.path.join(run_dir, flash.SIGNED_NAME)
    try:
        report = rel.load(
            "devrun_size_report", os.path.join(repo, "tools", "size", "report.py")
        )
        padded = rel.make_signed(
            report, repo, elf, out, env.capture, lambda t: log("build", t)
        )
        rel.check_descriptor(repo, padded, "A", env.capture)
        os.remove(padded)
    except (rel.RelImagesError, OSError) as exc:
        log("build", f"the signed image could not be made: {exc}")
        return False
    log(
        "build",
        f"signed {flash.SIGNED_NAME} {os.path.getsize(out)} B sha256 {flash.sha256_file(out)}",
    )
    return True


def run_build(plan, repo, run_dir, log, env, updater_plan=None):
    """Builds, copies the ELF and bootloader.bin into the run folder (and B's ELF after A's, when the run file builds B);
    returns True, or False after logging why not."""
    for one, copies in (
        (
            plan,
            (
                (plan.elf, flash.ELF_NAME),
                ("bootloader.bin", flash.BOOTLOADER_NAME),
            ),
        ),
        (
            updater_plan,
            ((updater_plan.elf if updater_plan else "", flash.UPDATER_ELF_NAME),),
        ),
    ):
        if one is None:
            continue
        log("build", "bash -c " + shlex.quote(one.script))
        log(
            "build",
            "env "
            + " ".join(
                f"{k}={v if k in SHOWN_VARS else '<hidden>'}"
                for k, v in one.env.items()
            ),
        )
        full_env = {**os.environ, **one.env}
        res = env.runner(one.argv, cwd=repo, env=full_env, check=False)
        log("build", f"exit {res.returncode}")
        if res.returncode != 0:
            return False
        for src_name, dst_name in copies:
            src = os.path.join(one.release_dir, src_name)
            if not os.path.isfile(src):
                log("build", f"missing {src}")
                return False
            dst = os.path.join(run_dir, dst_name)
            shutil.copyfile(src, dst)
            log(
                "build",
                f"copied {src_name} -> {dst_name} sha256 {flash.sha256_file(dst)}",
            )
        if one is plan and plan.sign_app and not env.signer(repo, run_dir, log, env):
            return False
    return True


# ---------------------------------------------------------------- fakes (fakes.py starts them; `--dry-run` prints the commands)


def fake_commands(rf, repo, run_dir):
    """[(argv, extra env, log file)] the fakes would run; a command without a log file runs to its end."""
    return load_module("fakes").fake_commands(rf, repo, run_dir)


# ---------------------------------------------------------------- analysis hook (image_bytes from the size record)


def size_profile(rf):
    """The profile of the size record the run's `image_bytes` is read from: the product image of the commit, `release`, or
    `release-np` for a run file without the placeholders (tools/size/README.md). The run's own image has more in it
    (`fieldlog`, the fakes): the record is the image the product ships. A build in another target dir has its own record, `<profile>.<the dir's name>` (`tools/size/report.py --target-dir`)."""
    profile = "release" if rf.default_features else "release-np"
    return f"{profile}.{os.path.basename(rf.target_dir)}" if rf.target_dir else profile


def size_record_lookup(repo, commit, profile="release"):
    """(bytes, source) of the size record of `commit` for `profile`, or None: `<git common dir>/check-sizes/<commit>.<profile>.json`
    (tools/size/report.py writes it for a clean tree), JSON `format` 1, field `image_bytes`. A missing, unreadable or
    other-format record is None (the check is then FAIL no data and says so)."""
    probe = subprocess.run(
        ["git", "-C", repo, "rev-parse", "--git-common-dir"],
        capture_output=True,
        text=True,
        check=False,
    )
    common = probe.stdout.strip()
    if probe.returncode != 0 or not common:
        return None
    name = f"{commit}.{profile}.json"
    path = os.path.join(
        os.path.abspath(os.path.join(repo, common)), "check-sizes", name
    )
    try:
        with open(path, encoding="utf-8") as fh:
            rec = json.load(fh)
    except (OSError, ValueError):
        return None
    if not isinstance(rec, dict) or rec.get("format") != 1:
        return None
    size = rec.get("image_bytes")
    if isinstance(size, bool) or not isinstance(size, int):
        return None
    return size, f"check-sizes/{name}"


def analyse_command(
    repo, run_dir, runfile_path, files, extra, build_id=None, timer_wake_s=None
):
    """The analyser call of the end of a run: report, values.json, checks.md and the verdict beside it.
    `build_id` is the short commit the image carries as `build=`; `timer_wake_s` the build's timer-wake period when the run
    file sets `NOTA_TELEMETRY_WAKE_S`."""
    cmd = [
        "python3",
        "-I",
        os.path.join(repo, "tools", "fieldlog", "analyse.py"),
        *files,
        "-o",
        os.path.join(run_dir, "report.md"),
        "--since-power-on",
    ]
    cmd += ["--assert", runfile_path]
    for item in extra:
        cmd += ["--extra", item]
    if build_id:
        cmd += ["--build-id", build_id]
    if timer_wake_s:
        cmd += ["--timer-wake-s", str(timer_wake_s)]
    return cmd


def build_id_of(commit):
    """`build=` of the image: `git rev-parse --short=10` of the commit (firmware/build.rs; the tree is clean at a run)."""
    return commit[:10]


def timer_wake_of(rf):
    """The timer-wake period the run file builds with (`NOTA_TELEMETRY_WAKE_S` in the build's env), or None."""
    value = dict(rf.env).get("NOTA_TELEMETRY_WAKE_S", "")
    return int(value) if value.isdigit() else None


def extra_values(repo, commit, env, profile="release"):
    """The `--extra` items the logs cannot give: `image_bytes=N@SOURCE` when the size record of the commit exists."""
    rec = env.size_lookup(repo, commit, profile)
    return [] if rec is None else [f"image_bytes={rec[0]}@{rec[1]}"]


# ---------------------------------------------------------------- the board's address and token


def load_board(path=BOARD_FILE):
    """{host, token, card_label} from the git-ignored board.local.toml, or None when the file is absent."""
    try:
        with open(path, "rb") as fh:
            doc = tomllib.load(fh)
    except FileNotFoundError:
        return None
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise Refused(f"{path}: {exc}") from exc
    return {
        "host": doc.get("host", ""),
        "token": doc.get("token", ""),
        "password": doc.get("password", ""),
        "card_label": doc.get("card_label", ""),
        "wifi_ssid": doc.get("wifi_ssid", ""),
        "wifi_password": doc.get("wifi_password", ""),
    }


def board_url(board, path):
    host = board["host"]
    base = host if host.startswith(("http://", "https://")) else f"http://{host}"
    return base.rstrip("/") + path


# ---------------------------------------------------------------- the run


class Ctx:
    def __init__(self, rf, repo, run_dir, log, env, board, flash_argv):
        self.rf, self.repo, self.run_dir, self.log, self.env = (
            rf,
            repo,
            run_dir,
            log,
            env,
        )
        self.board, self.flash_argv = board, flash_argv
        self.updater_argv = (
            None  # B's flash command (execute() sets it from the build plan)
        )
        self.failures = []
        self.console = None
        self.http_count = 0
        self.page_files = []  # the page steps' tables of checks, added to checks.md at the end
        self.improv_files = []  # the improv steps' tables, likewise
        self.aborted = (
            False  # a fake step failed: only the card step (and notes) still run
        )
        self.flash_epoch = (
            0  # when the flash ended (seconds): tells an older card log from this run's
        )
        self.commit = ""  # execute() sets both: the size record and the secret files are looked up with them
        self.board_path = BOARD_FILE

    def fail(self, text):
        self.failures.append(text)
        self.log("FAIL", text)
        self.env.out(f"devrun: FAIL: {text}")


def next_run_dir(root, name):
    top = 0
    if os.path.isdir(root):
        for entry in os.listdir(root):
            m = re.fullmatch(re.escape(name) + r"-(\d{4})", entry)
            if m:
                top = max(top, int(m.group(1)))
    return os.path.join(root, f"{name}-{top + 1:04d}")


def wait_enter(ctx, prompt):
    try:
        ctx.env.input(prompt)
        return True
    except EOFError:
        ctx.fail("a user step needs a terminal (input closed)")
        return False


def step_user(ctx, i, s):
    ctx.env.out(f"\n[{i}/{len(ctx.rf.steps)}] {s['say']}")
    ctx.log("step", f"{i} user: {s['say']}")
    if wait_enter(ctx, "Press Enter when done: "):
        ctx.log("step", f"{i} user: Enter")


def step_wait(ctx, i, s):
    total = s["seconds"]
    ctx.env.out(
        f"\n[{i}/{len(ctx.rf.steps)}] wait {total} s"
        + (f" ({s['why']})" if s.get("why") else "")
        + ": do not touch the board"
    )
    ctx.log("step", f"{i} wait {total} s start")
    left = total
    while left > 0:
        chunk = min(left, 10)
        ctx.env.sleep(chunk)
        left -= chunk
        if left:
            ctx.env.out(f"  {left} s left")
    ctx.log("step", f"{i} wait end")


HOST_RE = re.compile(r"^(https?://)?[A-Za-z0-9.-]+(:\d{1,5})?/?$")


def ask_host(ctx):
    """The board's address when board.local.toml names none: typed from the web screen (the router hands out the address)."""
    try:
        text = ctx.env.ask(
            "The board's address as the web screen shows it (the start is this computer's network, edit it if needed): ",
            ctx.env.lan_prefix(),
        ).strip()
    except EOFError:
        text = ""
    if not HOST_RE.match(text):
        ctx.fail("http step: no usable board address was typed")
        return False
    ctx.board["host"] = text
    ctx.log("step", f"http: board address typed ({text})")
    return True


def step_http(ctx, i, s):
    ctx.log("step", f"{i} http {len(s['get'])} request(s)")
    if not ctx.board["host"] and not ask_host(ctx):
        return
    for n, path in enumerate(s["get"]):
        ctx.http_count += 1
        url = board_url(ctx.board, path)
        req = urllib.request.Request(
            url, headers={"Authorization": f"Bearer {ctx.board['token']}"}
        )
        t0 = time.monotonic()
        try:
            with ctx.env.http(req, timeout=15) as resp:
                body, status = resp.read(), resp.status
        except urllib.error.HTTPError as exc:
            body, status = exc.read(), exc.code
        except (urllib.error.URLError, OSError) as exc:
            ctx.log(
                "http",
                f"GET {path} -> no answer ({type(exc).__name__}) from {ctx.board['host']}",
            )
            ctx.fail(f"http GET {path}: no answer from the board")
            ctx.log("http", f"{len(s['get']) - n - 1} request(s) skipped")
            return
        ms = (time.monotonic() - t0) * 1000
        out_dir = os.path.join(ctx.run_dir, "http")
        os.makedirs(out_dir, exist_ok=True)
        with open(os.path.join(out_dir, f"{ctx.http_count:02d}.json"), "wb") as fh:
            fh.write(body)
        ctx.log(
            "http",
            f"GET {path} -> {status}, {len(body)} B, {ms:.0f} ms (host {ctx.board['host']})",
        )
        if not 200 <= status < 300:
            ctx.fail(f"http GET {path}: status {status}")
        if status in (401, 429):
            # a refused token: more requests only lock it (the lockout), so the rest are not asked
            ctx.log("http", f"{len(s['get']) - n - 1} request(s) skipped")
            ctx.env.out(
                "  The board refused the token: make a new one on the page and put it into tools/devrun/board.local.toml."
            )
            return


def page_command(rf, run_dir, do, url, n):
    """(argv, table file) of a page step: the board set's conductor, run from the repository; secrets go by environment."""
    out = os.path.join(run_dir, "page", f"{n:02d}-{do}.md")
    bs = rf.lan["boardset"]
    argv = [
        "python3",
        "-I",
        f"tools/fakeservice/boardsets/{bs}.py",
        "page",
        do,
        "--url",
        url,
        "--out",
        out,
    ]
    return argv, out


def step_page(ctx, i, s):
    """The board set's conductor drives the page (the login, forms, the API's reads) and judges it: a table of checks."""
    ctx.log("step", f"{i} page {s['do']}")
    if not ctx.board["host"] and not ask_host(ctx):
        return
    cmd, out = page_command(
        ctx.rf, ctx.run_dir, s["do"], board_url(ctx.board, ""), len(ctx.page_files) + 1
    )
    ctx.page_files.append(out)
    env = {
        **os.environ,
        PAGE_TOKEN_VAR: ctx.board["token"],
        PAGE_PASSWORD_VAR: ctx.board.get("password", ""),
        WIFI_SSID_VAR: ctx.board.get("wifi_ssid", ""),
        WIFI_PASSWORD_VAR: ctx.board.get("wifi_password", ""),
    }
    ctx.log("page", shlex.join(cmd))
    ctx.env.out(
        f"\n[{i}/{len(ctx.rf.steps)}] page {s['do']}: the harness drives the board's page, do not touch the board"
    )
    try:
        res = ctx.env.script(
            cmd,
            cwd=ctx.repo,
            env=env,
            capture_output=True,
            text=True,
            timeout=PAGE_TIMEOUT_S,
            check=False,
        )
    except subprocess.TimeoutExpired:
        ctx.fail(f"page {s['do']}: no end after {PAGE_TIMEOUT_S} s")
        return
    for line in (res.stdout or "").splitlines():
        ctx.env.out("  " + line)
    ctx.log("page", f"{s['do']} exit {res.returncode}")
    if res.returncode == 1:
        ctx.fail(
            f"page {s['do']}: a check failed ({os.path.relpath(out, ctx.run_dir)})"
        )
    elif res.returncode != 0:
        tail = (res.stderr or "").strip().splitlines()
        ctx.fail(
            f"page {s['do']}: the conductor stopped (exit {res.returncode})"
            + (f": {tail[-1]}" if tail else "")
        )


def step_improv(ctx, i, s):
    """The Improv client (improv.py) on the console port: the board's setup over USB; its table of checks is
    written to improv/NN-<expect>.md. The Wi-Fi password goes to the port only."""
    expect = s.get("expect", "joined")
    ctx.log("step", f"{i} improv {expect}")
    imp, console = ctx.env.hooks.get("improv"), ctx.console
    if imp is None or console is None:
        ctx.fail(
            "improv step: the console capture is not running (no console.py or improv.py)"
        )
        return
    out = os.path.join(
        ctx.run_dir, "improv", f"{len(ctx.improv_files) + 1:02d}-{expect}.md"
    )
    ctx.improv_files.append(out)
    ctx.env.out(
        f"\n[{i}/{len(ctx.rf.steps)}] improv {expect}: the harness sends the Wi-Fi settings over USB, do not touch the board"
    )
    password = ctx.board.get("wifi_password", "")
    ctx.log(
        "improv",
        f"{expect}: Wi-Fi settings sent as a client ({len(password)} password characters, not shown)",
    )
    tap = console.tap()
    try:
        rows, address = imp.run(
            tap,
            console.write,
            ctx.board.get("wifi_ssid", ""),
            password,
            expect,
            s.get("within", imp.JOIN_S_DEFAULT),
            ctx.board.get("host", ""),
        )
    finally:
        tap.close()
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8") as fh:
        fh.write(rows.markdown())
    for line in rows.lines():
        ctx.env.out("  " + line)
    ctx.log(
        "improv",
        f"{expect}: {'PASS' if rows.passed else 'FAIL'} ({len(rows.rows)} checks)",
    )
    if address and not ctx.board["host"]:
        ctx.board["host"] = address
        ctx.log("step", f"improv: board address taken from the answer ({address})")
    if not rows.passed:
        ctx.fail(
            f"improv {expect}: a check failed ({os.path.relpath(out, ctx.run_dir)})"
        )


FAKE_POLL_S = 2


def fake_requests(run_dir, which="lan"):
    """Counter of "METHOD /path STATUS" over every request line of a fake's log (`HH:MM:SS request method=… path=… status=…`):
    `which` is `lan` (fakes/lan.log) or `release` (fakes/release.log, the stand-in's)."""
    seen = collections.Counter()
    try:
        with open(
            os.path.join(run_dir, "fakes", f"{which}.log"), encoding="utf-8"
        ) as fh:
            lines = fh.read().splitlines()
    except OSError:
        return seen
    for line in lines:
        words = line.split()
        if len(words) < 3 or words[1] != "request":
            continue
        fields = dict(w.split("=", 1) for w in words[2:] if "=" in w)
        if {"method", "path", "status"} <= fields.keys():
            seen[f"{fields['method']} {fields['path']} {fields['status']}"] += 1
    return seen


def fake_wrong(s, seen):
    """What the fake's log lacks of the step's `expect` and `exactly` (empty when it has all): texts for the failure line."""
    wrong = [f"no {e}" for e in s.get("expect", []) if e not in seen]
    for e in s.get("exactly", []):
        request, _, count = e.rpartition(" x")
        if seen[request] != int(count):
            wrong.append(f"{request} {seen[request]} time(s), not {count}")
    return wrong


def step_fake(ctx, i, s):
    """The fake's own record is the proof that the board did what the run needs (the console is no source of a check)."""
    within = s.get("within", 0)
    which = s.get("log", "lan")
    name = "release stand-in" if which == "release" else "LAN fake"
    wants = [*s.get("expect", []), *s.get("exactly", [])]
    ctx.log("step", f"{i} fake: expect {', '.join(wants)} within {within} s")
    ctx.env.out(
        f"\n[{i}/{len(ctx.rf.steps)}] looking in the {name}'s log"
        + (f" for up to {within} s (nothing to do)" if within else "")
        + f": {', '.join(wants)}"
    )
    waited = 0
    while True:
        wrong = fake_wrong(s, fake_requests(ctx.run_dir, which))
        if not wrong or waited >= within:
            break
        ctx.env.sleep(FAKE_POLL_S)
        waited += FAKE_POLL_S
    if not wrong:
        ctx.log("fake", f"saw {', '.join(wants)} after {waited} s")
        return
    ctx.fail(f"the {name}'s log has {'; '.join(wrong)} after {waited} s")
    if s.get("hint"):
        ctx.env.out(f"  {s['hint']}")
    ctx.env.out(
        "  The run stops here: the steps after this one depend on it. Wait until the panel is blank, then the card is read."
    )
    ctx.aborted = True


def step_card(ctx, i, s):
    ctx.log("step", f"{i} card")
    hook = ctx.env.hooks.get("card")
    if hook is None:
        ctx.fail("card step: card.py is not installed")
        return
    # only an encrypted card's step names the mode, so a hook of the older signature still serves the others
    mode = {"encrypted": True} if s.get("encrypted") else {}
    for problem in (
        hook.copy_logs(ctx.rf, ctx.run_dir, ctx.log, ctx.board, ctx.env, **mode) or []
    ):
        ctx.fail(f"card: {problem}")


PORT_WAIT_S = 30  # the port after an install: a USB re-enumeration, or a woken board
RELEASE_TOOL = os.path.join("tools", "release", "manifest.py")


def manifest_summary(files):
    """`version tag commit signer` of the folder's manifest.json, or what is wrong with it."""
    try:
        with open(os.path.join(files, "manifest.json"), encoding="utf-8") as fh:
            m = json.load(fh)
        return f"format {m['format']}, version {m['version']}, tag {m['tag']}, commit {m['commit']}, signer {m['signer']}"
    except (OSError, ValueError, KeyError, TypeError) as exc:
        return f"manifest.json unreadable ({type(exc).__name__})"


def release_tool(ctx, *args):
    cmd = ["python3", "-I", os.path.join(ctx.repo, RELEASE_TOOL), *args]
    ctx.log("install", shlex.join(cmd))
    return ctx.env.capture(
        cmd, cwd=ctx.repo, capture_output=True, text=True, check=False
    )


def step_install(ctx, i, s):
    """A flash step with `files`: the harness writes nothing. It checks the release folder, shows the documented flash line, the user
    installs, and the console capture starts once the board is back (the improv step needs it)."""
    files = ctx.rf.files
    ctx.log("step", f"{i} install from {files}")
    ctx.log("install", manifest_summary(files))
    ok = release_tool(ctx, "verify", files)
    ctx.log("install", f"verify exit {ok.returncode}")
    if ok.returncode != 0:
        tail = (ok.stderr or "").strip().splitlines()
        ctx.fail("the release files do not verify" + (f": {tail[0]}" if tail else ""))
        return
    line = release_tool(ctx, "flash-line", files)
    if line.returncode != 0 or not (line.stdout or "").strip():
        ctx.fail("manifest.py flash-line gave no line")
        return
    ctx.env.out(
        f"\n[{i}/{len(ctx.rf.steps)}] INSTALL the release. The files agree ({manifest_summary(files)})."
    )
    ctx.env.out(
        "  Wake the board with the short chord. In a terminal of your own (fish), in this order:"
    )
    ctx.env.out(f"    cd {shlex.quote(files)}")
    ctx.env.out(
        "    esptool --chip esp32s3 erase-flash        (a blank board: skip it only if you want to keep the settings)"
    )
    ctx.env.out("    " + line.stdout.strip())
    ctx.env.out(
        "  The line ends with the board's reset. A blank board draws the hello screen and goes to sleep within a few seconds."
    )
    if not wait_enter(
        ctx,
        "When the install has finished, press A and B together briefly (the board wakes into the tutorial; press nothing else), then press Enter here: ",
    ):
        return
    ctx.log("step", f"{i} user: installed and woken")
    for waited in range(PORT_WAIT_S + 1):
        if flash.port_present(flash.PORT, ctx.env.exists):
            break
        if waited == 0:
            ctx.env.out(
                f"\n{flash.PORT} is not there yet: waiting up to {PORT_WAIT_S} s."
            )
        ctx.env.sleep(1)
    else:
        ctx.fail(
            f"{flash.PORT} is missing {PORT_WAIT_S} s after the install: the board is asleep (press A and B together briefly) or not connected"
        )
        return
    ctx.flash_epoch = ctx.env.now().timestamp()
    console = ctx.env.hooks.get("console")
    if console is not None:
        ctx.console = console.start(ctx.run_dir, ctx.log)


def step_flash(ctx, i, s):
    if ctx.rf.files:
        return step_install(ctx, i, s)
    ctx.log("step", f"{i} flash")
    if not flash.port_present(flash.PORT, ctx.env.exists):
        ctx.env.out(f"\n{flash.PORT} is not there.")
        ctx.log("step", f"{i} user: {flash.WAKE_SAY}")
        wait_enter(ctx, f"Please {flash.WAKE_SAY}: ")
        if not flash.port_present(flash.PORT, ctx.env.exists):
            ctx.fail(f"{flash.PORT} is still missing after the wake")
            return
    try:
        rc = flash.run_flash(
            ctx.flash_argv,
            ctx.run_dir,
            ctx.repo,
            ctx.log,
            ctx.env.flash_runner,
            updater_argv=ctx.updater_argv,
            signed_argv=ctx.signed_argv,
        )
    except flash.FlashRefused as exc:
        ctx.fail(f"flash refused: {exc}")
        return
    if rc != 0:
        ctx.fail(f"espflash exited {rc}")
        return
    ctx.flash_epoch = ctx.env.now().timestamp()
    console = ctx.env.hooks.get("console")
    if console is not None:
        ctx.console = console.start(ctx.run_dir, ctx.log)


def step_note(ctx, i, s):
    ctx.env.out(f"\n[{i}/{len(ctx.rf.steps)}] {s['say']}")
    ctx.log("step", f"{i} note: {s['say']}")


STEPS = {
    "flash": step_flash,
    "user": step_user,
    "wait": step_wait,
    "http": step_http,
    "page": step_page,
    "improv": step_improv,
    "card": step_card,
    "note": step_note,
    "fake": step_fake,
}


def run_steps(ctx):
    for i, s in enumerate(ctx.rf.steps, 1):
        if ctx.aborted and s["kind"] not in ("card", "note"):
            ctx.log(
                "step", f"{i} {s['kind']} skipped: the run stopped at an earlier step"
            )
            continue
        STEPS[s["kind"]](ctx, i, s)
        if s["kind"] == "flash" and ctx.failures:
            return  # nothing after a failed flash makes sense


def analysis_files(run_dir):
    """The log files the card step copied (TELEM.TXT, FLD_nnnn.LOG and a run's own log `<TAG>_nnnn.LOG`), sorted:
    the only source of the checks."""
    found = []
    for top, _, names in os.walk(os.path.join(run_dir, "card")):
        found += [
            os.path.join(top, n)
            for n in names
            if n == "TELEM.TXT" or re.fullmatch(r"[A-Z0-9]{1,3}_\d{4}\.LOG", n)
        ]
    return sorted(found)


STALE_MARGIN_S = 60
SESSION_UTC = re.compile(r"^T,.*?\butc=(\d{9,})")


def stale_sessions(files, flash_epoch):
    """How many `T,` session lines of the copied TELEM.TXT began before this run's flash (the card was not cleared)."""
    count = 0
    for path in files:
        if os.path.basename(path) != "TELEM.TXT":
            continue
        for line in read_lines(path):
            m = SESSION_UTC.match(line)
            if m and int(m.group(1)) < flash_epoch - STALE_MARGIN_S:
                count += 1
    return count


def run_analysis(ctx):
    """`analyse.py --assert` over the card's logs: report.md, checks.md and values.json land in the run folder."""
    files = analysis_files(ctx.run_dir)
    if not files:
        if ctx.rf.files and not ctx.rf.checks:
            return  # a release install has no card log: improv and page tables are its verdict
        if not ctx.failures:
            ctx.fail(
                "no log file (TELEM.TXT, FLD_*.LOG, a spike's run log) was copied from the card: the checks have nothing to read"
            )
        return
    old = stale_sessions(files, ctx.flash_epoch) if ctx.flash_epoch else 0
    if old:
        ctx.fail(
            f"{old} session(s) on the card began before this run's flash: clear NOTA/TELEM.TXT and NOTA/LOG/FLD_*.LOG before a run, "
            "or the report and the checks mix two runs"
        )
    extra = extra_values(ctx.repo, ctx.commit, ctx.env, size_profile(ctx.rf))
    if not extra and "image_bytes" in {c["value"] for c in ctx.rf.checks}:
        ctx.log(
            "analyse",
            f"no size record for {ctx.commit[:10]} ({size_profile(ctx.rf)}): run tools/check.sh --at <branch> (the size step), then image_bytes has data",
        )
    cmd = analyse_command(
        ctx.repo,
        ctx.run_dir,
        os.path.join(ctx.run_dir, "runfile.toml"),
        files,
        extra,
        build_id_of(ctx.commit),
        timer_wake_of(ctx.rf),
    )
    ctx.log("analyse", f"{len(files)} file(s): " + shlex.join(cmd))
    res = ctx.env.capture(cmd, capture_output=True, text=True, check=False)
    ctx.log("analyse", f"exit {res.returncode}")
    if res.returncode == 0:
        return
    if res.returncode == 1:
        ctx.fail("a check failed (checks.md in the run folder has the table)")
        for row in read_lines(os.path.join(ctx.run_dir, "checks.md")):
            if "**FAIL" in row:
                ctx.env.out("  " + row)
        return
    tail = (res.stderr or "").strip().splitlines()
    ctx.fail(
        "the analyser refused: " + (tail[-1] if tail else f"exit {res.returncode}")
    )


def read_lines(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return fh.read().splitlines()
    except OSError:
        return []


def run_sweep(ctx):
    """The secret sweep over the whole run folder: a file holding a secret is deleted and named, never the secret."""
    secrets = ctx.env.hooks.get("secrets")
    if secrets is None:
        ctx.fail("secrets.py is not installed: no run passes without the sweep")
        return
    try:
        needles = secrets.collect(ctx.rf, ctx.repo, ctx.board_path)
        checked, deleted = secrets.sweep(ctx.run_dir, needles)
    except OSError as exc:
        ctx.fail(f"the secret sweep could not read {exc.filename or 'a file'}")
        return
    ctx.log(
        "sweep",
        f"{checked} file(s) checked against {len(needles)} secret(s); deleted {len(deleted)}",
    )
    for name in deleted:
        ctx.fail(f"{name} held a secret and was deleted")


def add_page_checks(ctx):
    """The page steps' tables after the analyser's in checks.md, so one file holds every check of the run."""
    for title, files in (
        ("Page steps (the board set's conductor)", ctx.page_files),
        ("Improv steps (the console client)", ctx.improv_files),
    ):
        tables = [lines for lines in map(read_lines, files) if lines]
        if not tables:
            continue
        with open(os.path.join(ctx.run_dir, "checks.md"), "a", encoding="utf-8") as fh:
            fh.write(f"\n## {title}\n\n")
            for lines in tables:
                fh.write("\n".join(lines) + "\n\n")


ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
LINE_COMPARE = {
    "<": lambda a, b: a < b,
    "<=": lambda a, b: a <= b,
    "==": lambda a, b: a == b,
    ">=": lambda a, b: a >= b,
    ">": lambda a, b: a > b,
}


CARD_TEXT_MAX = 4096  # a copied card file this small and ending in .TXT also gives its lines (`<path>: <line>`)


def card_lines(run_dir):
    """What the card step copied, as lines: `<path> <size>` for every file (relative to the card's root), and for a small text
    file `<path>: <line>` for each of its lines. None when no card was read (the files the harness copied are the only source)."""
    top = os.path.join(run_dir, "card")
    if not os.path.isdir(top):
        return None
    out = []
    for folder, _, names in sorted(os.walk(top)):
        for name in sorted(names):
            path = os.path.join(folder, name)
            rel = os.path.relpath(path, top)
            size = os.path.getsize(path)
            out.append(f"{rel} {size}")
            if name.upper().endswith(".TXT") and size <= CARD_TEXT_MAX:
                out += [f"{rel}: {line}" for line in read_lines(path)]
    return out


def source_lines(run_dir, source):
    """The text lines of a `[[line]]` source, or None when the file is not there: the console (`console.txt`, each line
    `<time>  <text>`, without the time and any colour codes), a fake's log (`fakes/<name>.log`) or the card's copied files."""
    if source == "card":
        return card_lines(run_dir)
    path = (
        os.path.join(run_dir, "console.txt")
        if source == "console"
        else os.path.join(run_dir, "fakes", f"{source}.log")
    )
    if not os.path.isfile(path):
        return None
    out = []
    for raw in read_lines(path):
        text = ANSI.sub("", raw)
        out.append(
            text.split("  ", 1)[1] if source == "console" and "  " in text else text
        )
    return out


def run_line_checks(ctx):
    """The run file's `[[line]]` checks: how many lines of the console or of a fake's log match, and every number
    a group captured against the limit. The update's lines are on the console only (a `dev-console` build); the table
    joins checks.md after the analyser's."""
    if not ctx.rf.lines:
        return
    rows = []
    for t in ctx.rf.lines:
        source, name = t.get("source", "console"), t["name"]
        lines = source_lines(ctx.run_dir, source)
        if lines is None:
            ctx.fail(f"line check {name}: no {source} log was written")
            rows.append(f"| {name} | {source} | - | - | **FAIL** no data |")
            continue
        found = [m for m in (re.search(t["pattern"], x) for x in lines) if m]
        lo, hi = t.get("min", 1), t.get("max")
        problems = []
        if len(found) < lo or (hi is not None and len(found) > hi):
            want = f"{lo}" if hi == lo else f"{lo} to {hi if hi is not None else 'any'}"
            problems.append(f"{len(found)} line(s), wanted {want}")
        values = []
        if t.get("op"):
            for m in found:
                try:
                    v = float(m.group(1))
                except (TypeError, ValueError):
                    problems.append(f"group 1 of {m.group(0)!r} is no number")
                    continue
                values.append(v)
                if not LINE_COMPARE[t["op"]](v, t["limit"]):
                    problems.append(f"{v:g} is not {t['op']} {t['limit']}")
        shown = ", ".join(f"{v:g}" for v in values[:8]) or "-"
        verdict = "PASS" if not problems else "**FAIL** " + "; ".join(problems[:3])
        rows.append(f"| {name} | {source} | {len(found)} | {shown} | {verdict} |")
        if problems:
            ctx.fail(f"line check {name}: {'; '.join(problems[:3])}")
    with open(os.path.join(ctx.run_dir, "checks.md"), "a", encoding="utf-8") as fh:
        fh.write(
            "\n## Line checks (the console and the fakes' logs)\n\n"
            "| line | source | matches | numbers | verdict |\n|---|---|---|---|---|\n"
            + "\n".join(rows)
            + "\n"
        )


def finish(ctx):
    """The end of a run: the analysis, the page steps' checks, the line checks, the secret sweep and the
    verdict; PASS only when nothing failed."""
    run_analysis(ctx)
    add_page_checks(ctx)
    run_line_checks(ctx)
    run_sweep(ctx)
    return (EXIT_FAIL, "FAIL") if ctx.failures else (EXIT_PASS, "PASS")


def needs_hooks(rf):
    need = []
    if rf.has_fakes():
        need.append("fakes")
    if rf.has_kind("card"):
        need.append("card")
    if rf.has_kind("improv"):
        need += ["console", "improv"]
    return need


def check_improv_board(rf, board):
    """An improv step sends the network of board.local.toml: the device's rules for it (a name of 1 to 32 bytes, a password of none or 8 to 63)
    are checked before the build, so a run is never wasted on a setting the device refuses. The messages name keys, never values."""
    if board is None or not board["wifi_ssid"]:
        raise Refused(
            "an improv step needs wifi_ssid in tools/devrun/board.local.toml (README has the example)"
        )
    ssid, password = board["wifi_ssid"], board["wifi_password"]
    if len(ssid.encode("utf-8")) > 32:
        raise Refused("board.local.toml: wifi_ssid is longer than 32 bytes")
    joins = any(
        s["kind"] == "improv" and s.get("expect", "joined") == "joined"
        for s in rf.steps
    )
    if joins and len(password.encode("utf-8")) not in (0, *range(8, 64)):
        raise Refused(
            "board.local.toml: wifi_password must be empty (an open network) or 8 to 63 bytes"
        )


def plan_run(rf, repo, run_dir, env, board_path, dry=False):
    """All the refusals of a run, before anything is built or created. Returns (branch, commit, build plan, flash argv, board)."""
    for hook in () if dry else needs_hooks(rf):
        if env.hooks.get(hook) is None:
            raise Refused(
                f"the run file needs {hook}.py, which is not installed yet"
            )
    board = load_board(board_path)
    for kind in ("http", "page"):
        if (
            not dry
            and any(s["kind"] == kind and s.get("token", True) for s in rf.steps)
            and (board is None or not board["token"])
        ):
            raise Refused(
                f"{'an' if kind == 'http' else 'a'} {kind} step needs a token in tools/devrun/board.local.toml (README has the example)"
            )
    if not dry and rf.has_kind("improv"):
        check_improv_board(rf, board)
    branch, commit = git_state(repo, env)
    if rf.files:
        if not dry and not os.path.isfile(os.path.join(rf.files, "manifest.json")):
            raise Refused(
                f"{rf.files} has no manifest.json: download the release files first (docs/release.md)"
            )
        return branch, commit, None, None, board
    plan = build_plan(rf, repo, env)
    try:
        argv = flash.flash_command(run_dir, repo=repo)
        if rf.updater:
            plan.updater_plan = build_plan(rf, repo, env, updater=True)
            plan.updater_argv = flash.flash_command(
                run_dir, repo=repo, slot=flash.UPDATER_PARTITION
            )
        if rf.sign_app:
            key = os.path.join(repo, SIGNING_KEY)
            if not os.path.isfile(key):
                raise Refused(
                    f"sign_app = true needs the development signing key {SIGNING_KEY} (tools/release/keys/README.md makes it; "
                    "tools/worktree.sh copies it into a new worktree)"
                )
            plan.sign_app = True
            plan.signed_argv = flash.write_command(run_dir, repo=repo)
    except flash.FlashRefused as exc:
        raise Refused(f"flash refused: {exc}") from exc
    return branch, commit, plan, argv, board


def header(log, rf, branch, commit, plan, run_file_path):
    log("run", f"{rf.name} from {run_file_path}")
    log("git", f"branch {branch} commit {commit}")
    if plan is None:
        log(
            "install",
            f"release files {rf.files}: nothing is built or flashed by the harness",
        )
        return
    log(
        "build",
        f"features {','.join(plan.features) or '-'}; default_features {rf.default_features}; "
        f"overlays {','.join(plan.overlays) or '-'}; rustflags {' '.join(rf.rustflags) or '-'}; target_dir {rf.target_dir or '-'}",
    )


def cmd_run(args, env):
    try:
        rf = runfile.load(args.runfile)
    except runfile.RunFileError as exc:
        env.out(f"devrun: refused {args.runfile}:")
        for p in exc.problems:
            env.out(f"  - {p}")
        return EXIT_REFUSED
    run_dir = next_run_dir(args.root, rf.name)
    try:
        branch, commit, plan, argv, board = plan_run(
            rf, args.repo, run_dir, env, args.board, args.dry_run
        )
    except Refused as exc:
        env.out(f"devrun: refused: {exc}")
        return EXIT_REFUSED
    if args.dry_run:
        return dry_run(rf, args, env, run_dir, branch, commit, plan, argv)
    return execute(rf, args, env, run_dir, branch, commit, plan, argv, board)


def dry_run(rf, args, env, run_dir, branch, commit, plan, argv):
    out = env.out
    out(f"devrun dry run of {rf.path}: nothing is built, flashed, started or written")
    out(f"run folder (not created): {run_dir}/")
    out(f"git: branch {branch}, commit {commit}, tracked tree clean")
    if plan is None:
        return dry_run_files(rf, args, env, branch)
    out("build:  " + plan.script)
    out(
        "        environment: ESP_IDF_SDKCONFIG_DEFAULTS="
        + plan.env[SDKCONFIG_VAR]
        + "".join(
            f" {k}={plan.env[k] if k in SHOWN_VARS else '<hidden>'}"
            for k in plan.env
            if k != SDKCONFIG_VAR
        )
    )
    out(
        f"        then copy {os.path.relpath(plan.release_dir, args.repo)}/{plan.elf} and bootloader.bin into the run folder"
    )
    if plan.sign_app:
        out(
            f"        then pad and sign it with the development key: {flash.SIGNED_NAME} in the run folder"
        )
    if plan.updater_plan:
        out("build B: " + plan.updater_plan.script)
        out(
            f"        then copy {os.path.relpath(plan.updater_plan.release_dir, args.repo)}/{plan.updater_plan.elf} as {flash.UPDATER_ELF_NAME}"
        )
    for cmd, cenv, logfile in fake_commands(rf, args.repo, run_dir):
        extra = "".join(f"{k}={shlex.quote(v)} " for k, v in cenv.items())
        shown = load_module("fakes").mask(cmd)
        out(
            "fake:   "
            + extra
            + shlex.join(shown)
            + (f" > {logfile}" if logfile else "")
        )
    if not rf.has_fakes():
        out("fakes:  none")
    out("guard:  " + shlex.join(flash.read_command(run_dir, int(argv[-4], 16))))
    out(
        f"        (read-only; with no table there, also {flash.OLD_TABLE_OFFSET:#x}: an old-layout board is refused)"
    )
    if plan.updater_argv:
        out("flash B: " + shlex.join(plan.updater_argv))
    out("flash:  " + shlex.join(argv))
    if plan.signed_argv:
        out(
            "then A's signed image over app0 (the update keeps the running A only with its signature):"
        )
        out("write:  " + shlex.join(plan.signed_argv))
    out(f'        (if {flash.PORT} is missing: user step "{flash.WAKE_SAY}")')
    out("steps:")
    for i, s in enumerate(rf.steps, 1):
        out("  " + runfile.describe_step(i, s))
    extra = extra_values(args.repo, commit, env, size_profile(rf))
    out(
        "after:  "
        + shlex.join(
            analyse_command(
                args.repo,
                run_dir,
                rf.path,
                ["<card files>"],
                extra,
                build_id_of(commit),
                timer_wake_of(rf),
            )
        )
    )
    return EXIT_PASS


def dry_run_files(rf, args, env, branch):
    out = env.out
    out(
        f"install: the release files in {rf.files} (the harness builds and flashes nothing)"
    )
    out("         " + shlex.join(["python3", "-I", RELEASE_TOOL, "verify", rf.files]))
    out(
        "         then the documented line (manifest.py flash-line) for the user to run, after an erase of a blank board"
    )
    for cmd, cenv, logfile in fake_commands(rf, args.repo, "<run folder>"):
        out(
            "fake:   "
            + shlex.join(load_module("fakes").mask(cmd))
            + (f" > {logfile}" if logfile else "")
        )
    out("steps:")
    for i, s in enumerate(rf.steps, 1):
        out("  " + runfile.describe_step(i, s))
    return EXIT_PASS


def execute(rf, args, env, run_dir, branch, commit, plan, argv, board):
    os.makedirs(run_dir)
    log = RunLog(os.path.join(run_dir, "run.log"), env)
    try:
        with open(os.path.join(run_dir, "runbook.md"), "w", encoding="utf-8") as fh:
            fh.write(runfile.runbook(rf))
        shutil.copyfile(rf.path, os.path.join(run_dir, "runfile.toml"))
        if (
            rf.extends
        ):  # the analyser reads the checks of `extends` from beside runfile.toml
            shutil.copyfile(
                os.path.join(os.path.dirname(os.path.abspath(rf.path)), rf.extends),
                os.path.join(run_dir, rf.extends),
            )
        header(log, rf, branch, commit, plan, rf.path)
        env.out(f"devrun: run folder {run_dir}")
        ctx = Ctx(rf, args.repo, run_dir, log, env, board, argv)
        ctx.commit, ctx.board_path = commit, args.board
        if plan is not None:
            ctx.updater_argv = plan.updater_argv
            ctx.signed_argv = plan.signed_argv
        if plan is not None and not run_build(
            plan, args.repo, run_dir, log, env, updater_plan=plan.updater_plan
        ):
            ctx.fail("the build failed (see run.log)")
        else:
            run_with_fakes(ctx)
        code, word = finish(ctx)
        log("verdict", word)
        env.out(f"devrun: {word}  ({run_dir})")
        return code
    finally:
        log.close()


def run_with_fakes(ctx):
    handle = None
    try:
        if ctx.rf.has_fakes():
            try:
                handle = ctx.env.hooks["fakes"].start(
                    ctx.rf, ctx.repo, ctx.run_dir, ctx.log
                )
            except Exception as exc:  # a fake that does not start fails the run before the flash
                ctx.fail(f"a fake did not start, nothing was flashed: {exc}")
                return
        run_steps(ctx)
    except KeyboardInterrupt:
        ctx.fail("interrupted")
    finally:
        if ctx.console is not None:
            ctx.console.stop()
        if handle is not None:
            handle.stop()


def cmd_runbook(args, env):
    try:
        rf = runfile.load(args.runfile)
    except runfile.RunFileError as exc:
        env.out(f"devrun: refused {args.runfile}:")
        for p in exc.problems:
            env.out(f"  - {p}")
        return EXIT_REFUSED
    env.out(runfile.runbook(rf))
    return EXIT_PASS


def build_parser(env):
    ap = argparse.ArgumentParser(
        prog="devrun", description="Board runs from a run file."
    )
    sub = ap.add_subparsers(dest="cmd", required=True)
    run = sub.add_parser("run", help="build, flash and run a run file")
    run.add_argument("runfile")
    run.add_argument(
        "--dry-run",
        action="store_true",
        help="print every command and step; touch nothing",
    )
    run.add_argument(
        "--root", default=RUN_ROOT, help=f"where run folders go (default {RUN_ROOT})"
    )
    run.add_argument("--repo", default=REPO, help=argparse.SUPPRESS)
    run.add_argument("--board", default=BOARD_FILE, help=argparse.SUPPRESS)
    run.set_defaults(func=cmd_run)
    book = sub.add_parser("runbook", help="print the user's steps of a run file")
    book.add_argument("runfile")
    book.set_defaults(func=cmd_runbook)
    compare = load_module("compare")
    if compare is not None:
        compare.register(sub)
    return ap


def main(argv=None, env=None):
    env = env or Env()
    args = build_parser(env).parse_args(argv)
    return args.func(args, env)


if __name__ == "__main__":
    sys.exit(main())
