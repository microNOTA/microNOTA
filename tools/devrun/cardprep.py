#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Puts the test card into a state a run file's step asks for: the user's one command at a card step, instead of mount,
copy and unmount by hand.

    python3 -I tools/devrun/cardprep.py [--init] [--firmware FILE] [--fill] [--unfill] [--clear-upd]

The card is in the computer's reader (`/dev/mmcblk0p1`); it is mounted read-write with `udisksctl`, must hold a `NOTA` folder at its root
(any other card is left alone; `--init` makes the folder on a card whose root is empty, the state `devrun` leaves it in), gets the actions below in this order, is synced and unmounted. Nothing outside the mount point is
touched, and only these files:

  --clear-upd   deletes `NOTA/UPD/NEW.BIN`, `NEW.TMP`, `OLD.BIN` and `NOTA/FIRMWARE.BIN` (the update's images; `PLAN.TXT` stays): B then has
                neither a new image nor the previous version
  --unfill      deletes the filler files `FILL0000.BIN`, `FILL0001.BIN`, ... at the card's root
  --firmware F  copies F (an image of at most 8 MiB) to `NOTA/FIRMWARE.BIN`, the name a release's app image has on a card
  --fill        makes filler files at the root (FAT32 holds 4 GiB at most in one; `fallocate`, so no data is written and it takes a
                second) until 8 MiB are free: less than the update's room requirement (16 MiB)

The card step of `devrun` reads and empties the card as before; this script never reads a run's logs. Standard library only; the mount
goes through `card.py`'s helpers (`udisksctl`, `findmnt`), the tests give `run` a stand-in for them.
"""

import argparse
import importlib.util
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
MIB = 1024 * 1024
FILL_LEAVE = 8 * MIB
FILL_PIECE = 2 * 1024 * MIB
FIRMWARE_MAX = 8 * MIB
UPD_FILES = ("NEW.BIN", "NEW.TMP", "OLD.BIN")


def load_card():
    spec = importlib.util.spec_from_file_location("card", os.path.join(HERE, "card.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules["card"] = mod
    spec.loader.exec_module(mod)
    return mod


class Env:
    """The outside effects `card.py` reads through, as `devrun.Env` has them."""

    capture = staticmethod(subprocess.run)
    sleep = staticmethod(time.sleep)

    @staticmethod
    def exists(path):
        return os.path.exists(path)

    @staticmethod
    def out(text):
        print(text)


def root_is_empty(mount):
    """No file of anyone's: a card `devrun` emptied (the system's own entries are not counted)."""
    ignored = ("System Volume Information", "$RECYCLE.BIN")
    return not [n for n in os.listdir(mount) if n not in ignored and not n.startswith(".")]


def fill_names(mount):
    return sorted(
        n for n in os.listdir(mount) if n.startswith("FILL") and n.endswith(".BIN")
    )


def clear_upd(mount, say):
    gone = 0
    for rel in [os.path.join("NOTA", "UPD", n) for n in UPD_FILES] + [
        os.path.join("NOTA", "FIRMWARE.BIN")
    ]:
        path = os.path.join(mount, rel)
        if os.path.isfile(path) and not os.path.islink(path):
            os.unlink(path)
            gone += 1
    say(f"update files deleted: {gone}")


def unfill(mount, say):
    names = fill_names(mount)
    for name in names:
        os.unlink(os.path.join(mount, name))
    say(f"filler files deleted: {len(names)}")


def put_firmware(mount, source, say):
    size = os.path.getsize(source)
    if not 0 < size <= FIRMWARE_MAX:
        raise OSError(
            f"{source} is {size} bytes: a release image is up to {FIRMWARE_MAX} bytes"
        )
    dst = os.path.join(mount, "NOTA", "FIRMWARE.BIN")
    if os.path.islink(dst):
        os.unlink(dst)
    shutil.copyfile(source, dst)
    with open(dst, "rb") as fh:
        os.fsync(fh.fileno())
    say(f"NOTA/FIRMWARE.BIN written: {os.path.getsize(dst)} bytes")


def fill(
    mount,
    say,
    free=lambda path: shutil.disk_usage(path).free,
    allocate=os.posix_fallocate,
):
    """Allocates filler files until `FILL_LEAVE` bytes are free; returns how many bytes are free afterwards."""
    unfill(mount, lambda _: None)
    todo = free(mount) - FILL_LEAVE
    made = 0
    while todo > 0:
        size = min(todo, FILL_PIECE)
        name = os.path.join(mount, f"FILL{made:04d}.BIN")
        with open(name, "wb") as fh:
            allocate(fh.fileno(), 0, size)
            fh.flush()
            os.fsync(fh.fileno())
        todo -= size
        made += 1
    left = free(mount)
    say(f"filler files made: {made}, free now {left // MIB} MiB")
    return left


def apply(mount, args, say):
    """The actions in their order; raises OSError for what the card or the arguments do not allow."""
    if not os.path.isdir(os.path.join(mount, "NOTA")):
        if not (args.init and root_is_empty(mount)):
            raise OSError(
                "the card has no NOTA folder at its root: it is not a microNOTA card, nothing was changed"
            )
        os.mkdir(os.path.join(mount, "NOTA"))
        say("NOTA folder made on the empty card")
    if args.clear_upd:
        clear_upd(mount, say)
    if args.unfill:
        unfill(mount, say)
    if args.firmware:
        put_firmware(mount, args.firmware, say)
    if args.fill:
        fill(mount, say)
    os.sync()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--init", action="store_true")
    parser.add_argument("--firmware", metavar="FILE")
    parser.add_argument("--fill", action="store_true")
    parser.add_argument("--unfill", action="store_true")
    parser.add_argument("--clear-upd", action="store_true")
    args = parser.parse_args(argv)
    if not (args.firmware or args.fill or args.unfill or args.clear_upd):
        parser.error("nothing to do: give at least one action")
    if args.fill and args.unfill:
        parser.error("--fill and --unfill together make no sense")
    if args.firmware and not os.path.isfile(args.firmware):
        parser.error(f"{args.firmware} is not a file")
    return run(args, load_card(), Env())


def run(args, card, env):
    """Mounts the card, applies the actions, unmounts what it mounted; returns the exit code."""
    quiet = lambda *_: None  # noqa: E731
    if not card.wait_for_device(env):
        print(f"{card.DEVICE} did not appear within {card.WAIT_S} s: reseat the card in the reader")
        return 1
    info = card.mount_info(env)
    ours = info is None
    if ours:
        rc, _, err = card.run_tool(env, ["udisksctl", "mount", "-b", card.DEVICE])
        if rc != 0:
            print(f"could not mount the card: {card.first_line(err)}")
            return 1
        info = card.mount_info(env)
    code = 0
    if info is None or "rw" not in info[1]:
        print("the card is not mounted read-write: nothing was changed")
        code = 1
    else:
        try:
            apply(info[0], args, print)
        except OSError as exc:
            print(f"failed: {exc}")
            code = 1
    if ours:
        for problem in card.unmount(env, quiet):
            print(problem)
            code = 1
    if code == 0:
        print("done: the card can go back into the board")
    return code


if __name__ == "__main__":
    sys.exit(main())
