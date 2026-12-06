# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The card step of `tools/devrun`: the run's logs off the card, read-only; then, at the run's last card
step, the card is emptied (the user's decision of 2026-11-19: all tests run on the dedicated test board with its spare card).

`copy_logs(rf, run_dir, log, board, env)` asks the user to put the card in the computer's reader, waits for `/dev/mmcblk0p1`,
mounts it with `udisksctl mount -b /dev/mmcblk0p1 -o ro`, finds the mount with `findmnt` (target, options, label), copies the run
file's `logs` globs into `<run>/card/` (the same relative names), unmounts what it mounted, and tells the user to put the card back
when the run goes on. It returns a list of problems (empty: all well) that devrun.py turns into failures of the run. A mount whose
options lack `ro` is unmounted at once and nothing is copied; with a `card_label` in `board.local.toml` a card with another volume
label is not read (none by default: the spare card has no volume label, `asdfg` is its product name); a card already mounted by
something else is used only when it is read-only and is left mounted.

**The wipe** (`wipe_card`, after the logs are copied and the read-only mount is unmounted; a run file's `[run] keep_card = true` keeps the
card): only when the run's logs were copied without a problem, the card step is the last one (a card that goes back to the board for more
steps is never emptied), this harness mounted the card itself and the label check passed. The card is mounted read-write once more
(`udisksctl mount -b /dev/mmcblk0p1`, findmnt must say `rw`), must hold a `NOTA` folder at its root (a card that is not a microNOTA card
is left alone, said in words), and every entry of its root is then deleted (a symlink is unlinked, never followed), the data is synced and
the card unmounted. Nothing outside the mount point is touched.
**An encrypted card** (`encrypted = true` on the step): nothing is mounted. The card in the reader must show no
partition and no file system (`lsblk` of `/dev/mmcblk0`); the harness then runs `sudo dd` (the user types the password; the card is only
read) for the first `IMAGE_MIB` MiB into `<run>/image/card.img`, and `tools/cardcrypt/recover.py decrypt` on it (the user types the
recovery code at its prompt; the code is never on a command line or in a file) into `<run>/image/plain.img`. The plain image is
extended (sparse) to the volume's size from the card's header, so that `7z` opens the file system, and the run file's `logs` globs
are extracted from it into `<run>/card/`. The card is never written and never emptied.
Every outside effect goes through `env` (`input`, `sleep`, `exists`, `out`, `capture`, `runner`), so a test puts stub `udisksctl`,
`findmnt`, `lsblk` and `7z` on PATH and stands in for `dd` and the recovery tool. Standard library only.
"""

import glob
import hashlib
import importlib.util
import os
import re
import shutil
import sys

DEVICE = "/dev/mmcblk0p1"
LABEL_DEFAULT = ""  # no check unless board.local.toml names a volume label
WAIT_S = 60  # how long the reader may take to show the card after the user's Enter
DEST = "card"
WHOLE = "/dev/mmcblk0"  # an encrypted card has no partition table: the reader shows the whole card only
IMAGE = "image"  # <run>/image/: the encrypted card's image and its plain volume
IMAGE_MIB = 512  # the first 512 MiB hold the file system's tables and the files of a run (the clusters are taken from the front)
SETTLE_S = 3  # the system's look at a card that has just appeared (lsblk reads what it found)
RECOVER = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), os.pardir, "cardcrypt", "recover.py"
)
_calls = {}  # run folder -> how many card steps have run (which one this is)


def run_tool(env, argv):
    """(exit code, stdout, stderr) of a tool; a missing program is exit 127."""
    try:
        res = env.capture(argv, capture_output=True, text=True, check=False)
    except OSError as exc:
        return 127, "", f"{argv[0]}: {exc.strerror or exc}"
    return res.returncode, res.stdout or "", res.stderr or ""


def first_line(text):
    lines = text.strip().splitlines()
    return lines[0] if lines else "no message"


def unescape(field):
    """findmnt's raw output writes a space as \\x20."""
    return re.sub(r"\\x([0-9a-fA-F]{2})", lambda m: chr(int(m.group(1), 16)), field)


def mount_info(env):
    """(mount point, options, label) of the card's mount, or None when it is not mounted."""
    rc, out, _ = run_tool(
        env, ["findmnt", "-n", "-r", "-o", "TARGET,OPTIONS,LABEL", "-S", DEVICE]
    )
    if rc != 0 or not out.strip():
        return None
    fields = out.splitlines()[0].split(" ")
    if len(fields) < 2:
        return None
    label = unescape(fields[2]) if len(fields) > 2 else ""
    return unescape(fields[0]), fields[1].split(","), label


def unmount(env, log):
    rc, _, err = run_tool(env, ["udisksctl", "unmount", "-b", DEVICE])
    log("card", f"udisksctl unmount -> {rc}")
    return [] if rc == 0 else [f"could not unmount the card: {first_line(err)}"]


def wait_for_device(env):
    for _ in range(WAIT_S):
        if env.exists(DEVICE):
            return True
        env.sleep(1)
    return False


def copy_files(rf, mount, run_dir, log):
    """Copies the files the run file's globs match; returns how many."""
    real_mount = os.path.realpath(mount)
    copied = 0
    for pattern in rf.logs:
        matches = sorted(glob.glob(os.path.join(glob.escape(mount), pattern)))
        files = [
            m
            for m in matches
            if os.path.isfile(m) and os.path.realpath(m).startswith(real_mount + os.sep)
        ]
        if not files:
            log("card", f"no file matches {pattern}")
        for src in files:
            rel = os.path.relpath(src, mount)
            dst = os.path.join(run_dir, DEST, rel)
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            shutil.copyfile(src, dst)
            with open(dst, "rb") as fh:
                digest = hashlib.sha256(fh.read()).hexdigest()
            log("card", f"copied {rel} {os.path.getsize(dst)} B sha256 {digest}")
            copied += 1
    return copied


def read_only_mount(env, log):
    """(info, mounted_by_us, problems): the card mounted read-only, or why not."""
    info = mount_info(env)
    if info is not None:
        log("card", f"already mounted at {info[0]} ({','.join(info[1])})")
        return info, False, []
    rc, _, err = run_tool(env, ["udisksctl", "mount", "-b", DEVICE, "-o", "ro"])
    log("card", f"udisksctl mount -o ro -> {rc}")
    if rc != 0:
        return None, False, [f"could not mount the card: {first_line(err)}"]
    info = mount_info(env)
    if info is None:
        return None, True, ["findmnt does not show the card after the mount"]
    return info, True, []


def copy_logs(rf, run_dir, log, board, env, encrypted=False):
    """The card step; returns the problems, an empty list when the logs are in `<run>/card/`."""
    index = _calls[run_dir] = _calls.get(run_dir, 0) + 1
    if encrypted:
        problems = copy_encrypted(rf, run_dir, log, env)
        if any(s["kind"] != "note" for s in _steps_after(rf, index)):
            env.out("Put the card back into the board before the next step.")
        return problems
    label = (board or {}).get("card_label") or LABEL_DEFAULT
    env.out("\nPut the card in the computer's reader (it will be mounted read-only).")
    try:
        env.input("Press Enter when the card is in the reader: ")
    except EOFError:
        return ["the card step needs a terminal (input closed)"]
    if not wait_for_device(env):
        return [
            f"{DEVICE} did not appear within {WAIT_S} s (reseat the card in the reader; the harness cannot read it until the system lists it)"
        ]
    info, ours, problems = read_only_mount(env, log)
    if problems:
        return problems
    mount, options, found = info
    if "ro" not in options:
        log("card", f"mounted without ro at {mount} ({','.join(options)})")
        problems = [
            "the card is mounted read-write: nothing was copied"
            + ("; unmounted again" if ours else " by something else: unmount it first")
        ]
        return problems + (unmount(env, log) if ours else [])
    problems = read_card(rf, run_dir, log, mount, found, label)
    if ours:
        problems += unmount(env, log)
    more = any(s["kind"] != "note" for s in _steps_after(rf, index))
    if more:
        env.out("Put the card back into the board before the next step.")
    elif not problems and ours and not rf.keep_card:
        problems += wipe_card(env, log, label)
    elif not rf.keep_card and not ours and not problems:
        log("card", "not emptied: the card was mounted by something else")
    return problems


def read_card(rf, run_dir, log, mount, found, label):
    if label and found != label:
        return [f"the card's label is {found!r}, the run expects {label!r}: not read"]
    if copy_files(rf, mount, run_dir, log) == 0:
        return ["none of the run file's logs globs matched a file on the card"]
    return []


def _steps_after(rf, index):
    """The steps after the index-th card step."""
    seen = 0
    for i, s in enumerate(rf.steps):
        if s["kind"] == "card":
            seen += 1
            if seen == index:
                return rf.steps[i + 1 :]
    return []


def empty_folder(mount, log):
    """Deletes every entry of the mount point's root: files and links are unlinked (a link is never followed), folders removed with
    what is in them; returns how many entries went."""
    top = os.path.realpath(mount)
    if len([p for p in top.split(os.sep) if p]) < 2:
        raise OSError(f"{top} is no mount point of a card")
    gone = 0
    for name in sorted(os.listdir(top)):
        path = os.path.join(top, name)
        if os.path.islink(path) or os.path.isfile(path):
            os.unlink(path)
        else:
            shutil.rmtree(path)
        gone += 1
    os.sync()
    log("card", f"deleted {gone} entr{'y' if gone == 1 else 'ies'} of the card's root")
    return gone


def wipe_card(env, log, label):
    """Mounts the card read-write and empties it; returns the problems (empty: the card is empty now or was left alone, said in words)."""
    rc, _, err = run_tool(env, ["udisksctl", "mount", "-b", DEVICE])
    log("card", f"udisksctl mount -> {rc}")
    if rc != 0:
        return [f"the card could not be emptied (no read-write mount): {first_line(err)}"]
    problems = []
    info = mount_info(env)
    if info is None:
        problems.append("findmnt does not show the card after the read-write mount")
    else:
        mount, options, found = info
        if "rw" not in options:
            problems.append(f"the card could not be emptied: mounted {','.join(options)}, not rw")
        elif label and found != label:
            problems.append(f"the card's label is {found!r}, the run expects {label!r}: not emptied")
        elif not os.path.isdir(os.path.join(mount, "NOTA")):
            env.out("The card has no NOTA folder at its root: it is not a microNOTA card, so nothing was deleted.")
            log("card", "not emptied: no NOTA folder at the root")
        else:
            try:
                empty_folder(mount, log)
                env.out("The card is empty now (everything on it was deleted after the logs were copied).")
            except OSError as exc:
                problems.append(f"the card could not be emptied: {exc}")
    return problems + unmount(env, log)


# ---- an encrypted card -----------------------------------------------------------------------------------


def load_recover():
    """tools/cardcrypt/recover.py as a module (by path): its header parser is the one the tool decrypts with."""
    spec = importlib.util.spec_from_file_location("devrun_recover", RECOVER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def nothing_usable(env, log):
    """The problems if the computer finds a partition or a file system on the card (a card taken out alone shows nothing)."""
    rc, out, err = run_tool(env, ["lsblk", "-n", "-r", "-o", "NAME,TYPE,FSTYPE", WHOLE])
    log("card", f"lsblk {WHOLE} -> {rc}: {' | '.join(out.strip().splitlines())}")
    if rc != 0:
        return [f"lsblk could not read the card: {first_line(err)}"]
    found = []
    for line in out.strip().splitlines():
        fields = line.split(" ")
        kind = fields[1] if len(fields) > 1 else ""
        fstype = fields[2] if len(fields) > 2 else ""
        if kind == "part" or fstype:
            found.append(" ".join(f for f in fields if f))
    if found:
        return [
            "the computer finds something on the encrypted card: " + "; ".join(found)
        ]
    env.out("The computer finds no partition and no file system on the card.")
    return []


def dd_argv(card_img):
    return [
        "sudo",
        "dd",
        f"if={WHOLE}",
        f"of={card_img}",
        "bs=1M",
        f"count={IMAGE_MIB}",
        "status=progress",
    ]


def recover_argv(card_img, plain_img):
    return [sys.executable, "-I", RECOVER, "decrypt", card_img, plain_img]


def volume_bytes(card_img):
    """The plain volume's size from the image's header, or the problem (not an encrypted card, a damaged header)."""
    recover = load_recover()
    try:
        with open(card_img, "rb") as fh:
            header = recover.read_header(fh)
    except recover.Refused as exc:
        return None, f"the card's image is not readable as an encrypted card: {exc}"
    except OSError as exc:
        return None, f"the card's image is not readable: {exc.strerror or exc}"
    return (header.sector_count - header.data_lba) * recover.SECTOR, None


def extract(rf, plain_img, run_dir, env, log):
    """The `logs` globs out of the plain volume into `<run>/card/`; returns how many files came out, or the problem."""
    dest = os.path.join(run_dir, DEST)
    rc, _, err = run_tool(env, ["7z", "x", "-y", f"-o{dest}", plain_img, *rf.logs])
    log("card", f"7z x -> {rc}")
    if rc not in (0, 1):  # 1: warnings (the sparse tail is "data after the end of the archive")
        return 0, f"the files were not extracted from the plain image: {first_line(err)}"
    copied = 0
    for top, _, names in os.walk(dest):
        for name in sorted(names):
            path = os.path.join(top, name)
            with open(path, "rb") as fh:
                digest = hashlib.sha256(fh.read()).hexdigest()
            log(
                "card",
                f"extracted {os.path.relpath(path, dest)} {os.path.getsize(path)} B sha256 {digest}",
            )
            copied += 1
    return copied, None


def copy_encrypted(rf, run_dir, log, env):
    """The card step for an encrypted card; returns the problems."""
    env.out(
        "\nPut the card in the computer's reader. It is encrypted, so nothing is mounted: the harness checks that the computer finds"
        f" nothing on it, reads its first {IMAGE_MIB} MiB with `sudo dd` (your password; the card is only read), and decrypts that"
        " image with tools/cardcrypt/recover.py, which asks for the recovery code you kept (it is not shown and goes nowhere else)."
    )
    try:
        env.input("Press Enter when the card is in the reader: ")
    except EOFError:
        return ["the card step needs a terminal (input closed)"]
    for _ in range(WAIT_S):
        if env.exists(WHOLE):
            break
        env.sleep(1)
    else:
        return [
            f"{WHOLE} did not appear within {WAIT_S} s (reseat the card in the reader; the harness cannot read it until the system lists it)"
        ]
    env.sleep(SETTLE_S)
    problems = nothing_usable(env, log)
    folder = os.path.join(run_dir, IMAGE)
    os.makedirs(folder, exist_ok=True)
    card_img = os.path.join(folder, "card.img")
    plain_img = os.path.join(folder, "plain.img")
    argv = dd_argv(card_img)
    env.out("Reading the card: " + " ".join(argv))
    rc = env.runner(argv, check=False).returncode
    log("card", f"{' '.join(argv)} -> {rc}")
    if rc != 0 or not os.path.isfile(card_img):
        return problems + [f"the card's image was not made (dd ended with {rc})"]
    size, problem = volume_bytes(card_img)
    if problem:
        return problems + [problem]
    argv = recover_argv(card_img, plain_img)
    env.out("Decrypting the image: type the recovery code at the prompt.")
    rc = env.runner(argv, check=False).returncode
    log("card", f"recover.py decrypt -> {rc}")
    if rc != 0 or not os.path.isfile(plain_img):
        return problems + [
            f"the image was not decrypted (recover.py ended with {rc}: a wrong code is refused; the command is in run.log)"
        ]
    decrypted = os.path.getsize(plain_img)
    if decrypted < size:
        os.truncate(plain_img, size)
    copied, problem = extract(rf, plain_img, run_dir, env, log)
    os.truncate(plain_img, decrypted)  # the sparse tail was for 7z only; the sweep need not read it
    if problem:
        return problems + [problem]
    if copied == 0:
        return problems + ["none of the run file's logs globs matched a file in the plain image"]
    return problems
