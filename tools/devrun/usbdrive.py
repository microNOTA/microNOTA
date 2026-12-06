#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The computer's side of the USB drive runs.

    python3 -I tools/devrun/usbdrive.py drive [--run f10-usb-product] [--wait 120] [--mib 16]
                                              [--no-rate] [--delete-oldest-memo] [--put FILE] [--console 6]
    python3 -I tools/devrun/usbdrive.py pull  [--run f10-usb-product] [--wait 120] [--mib 128]

`drive` waits for the board's drive (SCSI vendor `NOTA`), mounts it through udisks (or takes the desktop's mount), lists what the
computer sees (the card's files, decrypted on an encrypted card: it is a plain FAT volume or it would not mount), reads every memo's
WAV header, removes what an earlier `pull` left (`USBT.BIN`, `USBP.BIN`), then does what the options ask, in this order:

    --put FILE             copies FILE to `NOTA/FIRMWARE.BIN` (a release's app image) and reads it back by checksum
    --delete-oldest-memo   removes the lowest-numbered memo `NOTA/Rnnnnnnn.WAV` and its companions in `TX/` and `ORG/` (a file
                           deleted on the computer is gone from the device's list afterwards)
    (the rate)             writes `--mib` MiB of random bytes to `USBT.BIN` (in `NOTA/`, or the root of a card that has none yet) with O_DIRECT and fsync, reads them back with
                           O_DIRECT, compares and deletes the file (`--no-rate` skips it)

and ejects (udisks' `Drive.Eject`: the SCSI START STOP UNIT the board waits for; `power-off` only when the eject is refused). With
`--console SECONDS` it then reads the board's console port for that long (only for a hand-run: inside a `devrun` run the harness holds
the port and writes console.txt) and keeps the `usb drive:` lines.

`pull` is the cable-pull test: it writes a big file to `USBP.BIN` (same place) in 1 MiB steps, says "PULL THE CABLE NOW" after 8 MiB, and expects the
write to fail when you do; the next `drive` removes the half file. Exit 0 when the write failed.

The result is printed as one JSON line and written to `usbdrive-<time>-<mode>.json` in the newest `/tmp/opencode/devrun/<--run>-*` folder.
Standard library only; the only files written on the card are the ones named here.
"""

import argparse
import datetime
import glob
import hashlib
import json
import mmap
import os
import random
import re
import select
import shutil
import struct
import subprocess
import sys
import termios
import time
import tty

MIB = 1 << 20
VENDOR = "NOTA"
RUNS = "/tmp/opencode/devrun"
CONSOLE_PORT = "/dev/ttyACM0"
FIRMWARE_FILE = "NOTA/FIRMWARE.BIN"
RATE_FILE = "USBT.BIN"
PULL_FILE = "USBP.BIN"
MEMO_RE = re.compile(r"^R(\d{7})\.WAV$")
PULL_ANNOUNCE_MIB = 8


def find_drive(wait_s, sys_block="/sys/block", sleep=time.sleep, now=time.monotonic):
    """`/dev/sdX` whose SCSI vendor is the board's and whose size is not 0, waiting up to `wait_s` seconds."""
    deadline = now() + wait_s
    while True:
        for dev in sorted(glob.glob(os.path.join(sys_block, "sd*"))):
            try:
                with open(os.path.join(dev, "device", "vendor")) as fh:
                    vendor = fh.read().strip()
                with open(os.path.join(dev, "size")) as fh:
                    size = int(fh.read())
            except (OSError, ValueError):
                continue
            if vendor == VENDOR and size > 0:
                return "/dev/" + os.path.basename(dev)
        if now() >= deadline:
            return None
        sleep(0.5)


def run(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def mount_point(part, wait_s=30, runner=run, sleep=time.sleep, now=time.monotonic):
    """(the drive's mount, whether we made it): the desktop's, or one made by udisks (retried while the kernel still reads the drive)."""
    deadline = now() + wait_s
    while True:
        found = runner("findmnt", "-n", "-o", "TARGET", "-S", part).stdout.strip()
        if found:
            return found.splitlines()[0], False
        res = runner("udisksctl", "mount", "-b", part)
        m = re.search(r" at (.+?)\.?$", res.stdout.strip())
        if res.returncode == 0 and m:
            return m.group(1), True
        if now() > deadline:
            raise SystemExit(
                f"usbdrive: cannot mount {part}: {res.stderr.strip() or res.stdout.strip()}"
            )
        sleep(1)


def parse_wav(head, size):
    """The memo format of the card (16 kHz, 16-bit, mono PCM) read from the first 44 bytes of a file of `size` bytes:
    {"ok", "seconds"}; `ok` also needs the data chunk to fit the file."""
    if len(head) < 44 or head[0:4] != b"RIFF" or head[8:16] != b"WAVEfmt ":
        return {"ok": False, "seconds": 0.0}
    fmt, channels, rate, _, _, bits = struct.unpack("<HHIIHH", head[20:36])
    data_len = struct.unpack("<I", head[40:44])[0]
    good = (
        head[36:40] == b"data"
        and fmt == 1
        and (channels, rate, bits) == (1, 16000, 16)
        and 44 + data_len <= size
    )
    return {"ok": good, "seconds": round(data_len / (rate * 2), 1) if rate else 0.0}


def memos(mnt):
    """The memos under `NOTA/`, lowest number first: [{"name", "bytes", "wav_ok", "seconds"}]."""
    out = []
    folder = os.path.join(mnt, "NOTA")
    try:
        names = sorted(os.listdir(folder))
    except OSError:
        return out
    for name in names:
        if not MEMO_RE.match(name):
            continue
        path = os.path.join(folder, name)
        size = os.path.getsize(path)
        with open(path, "rb") as fh:
            info = parse_wav(fh.read(44), size)
        out.append(
            {"name": name, "bytes": size, "wav_ok": info["ok"], "seconds": info["seconds"]}
        )
    return out


def tree(mnt):
    """Every file under the mount as {relative path: bytes} (the card's files as the computer sees them)."""
    out = {}
    for root, _, files in os.walk(mnt):
        for name in files:
            path = os.path.join(root, name)
            out[os.path.relpath(path, mnt)] = os.path.getsize(path)
    return out


def scratch_dir(mnt):
    """Where the test files go: `NOTA/` when the card has it, else the volume's root (a card just formatted has no `NOTA/` until the device first writes)."""
    folder = os.path.join(mnt, "NOTA")
    return folder if os.path.isdir(folder) else mnt


def remove_leftovers(mnt):
    """Removes what an earlier `pull` or rate test left (in `NOTA/` or the root); returns the relative names."""
    gone = []
    for folder in ("NOTA", ""):
        for name in (RATE_FILE, PULL_FILE):
            rel = os.path.join(folder, name)
            if os.path.exists(os.path.join(mnt, rel)):
                os.remove(os.path.join(mnt, rel))
                gone.append(rel)
    return gone


def delete_oldest_memo(mnt):
    """Removes the lowest-numbered memo and every companion file of its number (`TX/`, `ORG/`, any `.TXT`); returns the relative paths, or []."""
    found = memos(mnt)
    if not found:
        return []
    stem = found[0]["name"][:-4]
    gone = []
    for root, _, files in os.walk(os.path.join(mnt, "NOTA")):
        for name in sorted(files):
            if name.split(".")[0] == stem:
                os.remove(os.path.join(root, name))
                gone.append(os.path.relpath(os.path.join(root, name), mnt))
    return sorted(gone)


def sha256_of(path, chunk=MIB):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        while True:
            block = fh.read(chunk)
            if not block:
                return h.hexdigest()
            h.update(block)


def put_file(mnt, src):
    """Copies `src` to `NOTA/FIRMWARE.BIN`, syncs, drops the page cache for the file and reads it back by checksum."""
    dest = os.path.join(mnt, FIRMWARE_FILE)
    want = sha256_of(src)
    shutil.copyfile(src, dest)
    with open(dest, "rb") as fh:
        os.fsync(fh.fileno())
        os.posix_fadvise(fh.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
    return {
        "put": FIRMWARE_FILE,
        "put_bytes": os.path.getsize(dest),
        "put_equal": sha256_of(dest) == want,
    }


def timed_write(path, data):
    buf = mmap.mmap(-1, len(data))
    buf.write(data)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_DIRECT)
    try:
        start = time.monotonic()
        done = 0
        while done < len(data):
            done += os.write(fd, memoryview(buf)[done:])
        os.fsync(fd)
        return time.monotonic() - start
    finally:
        os.close(fd)
        buf.close()


def timed_read(path, size):
    buf = mmap.mmap(-1, size)
    fd = os.open(path, os.O_RDONLY | os.O_DIRECT)
    try:
        start = time.monotonic()
        done = 0
        while done < size:
            n = os.readv(fd, [memoryview(buf)[done:]])
            if n <= 0:
                break
            done += n
        took = time.monotonic() - start
        return took, hashlib.sha256(buf[:done]).hexdigest(), done
    finally:
        os.close(fd)
        buf.close()


def rate_test(mnt, mib):
    """Write and read `mib` MiB through the drive with O_DIRECT (the computer's cache is out of it); the file is removed."""
    path = os.path.join(scratch_dir(mnt), RATE_FILE)
    data = random.Random(7).randbytes(mib * MIB)
    write_s = timed_write(path, data)
    read_s, digest, got = timed_read(path, len(data))
    same = got == len(data) and digest == hashlib.sha256(data).hexdigest()
    os.remove(path)
    os.sync()
    return {
        "bytes": len(data),
        "write_kBps": round(len(data) / write_s / 1000),
        "read_kBps": round(len(data) / read_s / 1000),
        "read_back_equal": same,
    }


def pull_test(mnt, mib, say=print):
    """Writes up to `mib` MiB in 1 MiB steps and says when to pull the cable; returns {"pull_error", "pull_after_mib"}.
    A write that fails (the drive is gone) is the expected end; a file written to the end means the cable stayed."""
    path = os.path.join(scratch_dir(mnt), PULL_FILE)
    block = mmap.mmap(-1, MIB)
    block.write(random.Random(9).randbytes(MIB))
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_DIRECT)
    written = 0
    error = None
    try:
        for step in range(mib):
            if step == PULL_ANNOUNCE_MIB:
                say("usbdrive: PULL THE CABLE NOW (do not eject)")
            try:
                os.write(fd, block)
                written += 1
                if step >= PULL_ANNOUNCE_MIB:
                    time.sleep(0.25)
            except OSError as exc:
                error = f"{exc.__class__.__name__}: {exc.strerror}"
                break
    finally:
        try:
            os.close(fd)
        except OSError:
            pass
        block.close()
    return {"pull_error": error, "pull_after_mib": written}


def eject(disk, part, runner=run):
    """Unmounts, then udisks' Drive.Eject; `power-off` only when the eject is refused. Returns the method that worked."""
    runner("udisksctl", "unmount", "-b", part)
    info = runner("udisksctl", "info", "-b", disk).stdout
    m = re.search(r"^\s*Drive:\s+'(/org/freedesktop/UDisks2/drives/[^']+)'", info, re.M)
    if m:
        res = runner(
            "gdbus", "call", "--system", "--dest", "org.freedesktop.UDisks2",
            "--object-path", m.group(1), "--method",
            "org.freedesktop.UDisks2.Drive.Eject", "{}",
        )  # fmt: skip
        if res.returncode == 0:
            return "eject"
    res = runner("udisksctl", "power-off", "-b", disk)
    return "power-off" if res.returncode == 0 else f"failed: {res.stderr.strip()}"


def console_lines(port, seconds, wait_s=20, now=time.monotonic, sleep=time.sleep):
    """The board's console after the eject: waits up to `wait_s` for the port, reads `seconds`, returns the text lines (or [] with the reason as one line).
    Read-only, raw; opening the port raises DTR and RTS, which does not reset the chip's USB Serial/JTAG (devrun's console.py does the same)."""
    deadline = now() + wait_s
    fd = None
    while fd is None:
        try:
            fd = os.open(port, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK)
        except OSError:
            if now() > deadline:
                return [f"-- {port} did not come back within {wait_s} s"]
            sleep(0.2)
    try:
        tty.setraw(fd)
        termios.tcflush(fd, termios.TCIFLUSH)
        text = b""
        end = now() + seconds
        while now() < end:
            ready, _, _ = select.select([fd], [], [], 0.2)
            if ready:
                try:
                    text += os.read(fd, 4096)
                except OSError:
                    break
    finally:
        os.close(fd)
    return text.decode("utf-8", "replace").splitlines()


def save(result, prefix, mode, runs=RUNS):
    """Writes the result into the newest run folder of `prefix`; returns the path, or None when there is none."""
    folders = sorted(glob.glob(os.path.join(runs, prefix + "-*")), key=os.path.getmtime)
    if not folders:
        return None
    stamp = datetime.datetime.now().strftime("%H%M%S")
    path = os.path.join(folders[-1], f"usbdrive-{stamp}-{mode}.json")
    try:
        with open(path, "w", encoding="utf-8") as fh:
            json.dump(result, fh, indent=2)
    except OSError:
        return None
    return path


def session(args):
    disk = find_drive(args.wait)
    if disk is None:
        print(f"usbdrive: no drive appeared within {args.wait} s: is the panel on 'USB DRIVE'?")
        return None, None, None, {"found": False}
    part = disk + "1" if os.path.exists(disk + "1") else disk
    mnt, mounted_here = mount_point(part)
    print(f"usbdrive: {disk} ({part}) at {mnt}")
    result = {
        "found": True,
        "disk": disk,
        "mounted_by": "usbdrive" if mounted_here else "desktop",
    }
    return disk, part, mnt, result


def do_drive(args):
    disk, part, mnt, result = session(args)
    if mnt is None:
        return result, 1
    found_at = time.monotonic()
    ok = True
    try:
        result["removed_leftovers"] = remove_leftovers(mnt)
        files = tree(mnt)
        result["files"] = len(files)
        result["has_nota_folder"] = any(rel.startswith("NOTA" + os.sep) for rel in files)
        result["memos_before"] = memos(mnt)
        ok = all(m["wav_ok"] for m in result["memos_before"])
        if args.put:
            put = put_file(mnt, args.put)
            result.update(put)
            ok = ok and put["put_equal"]
        if args.delete_oldest_memo:
            result["deleted"] = delete_oldest_memo(mnt)
            result["memos_after"] = memos(mnt)
            ok = ok and bool(result["deleted"])
        if not args.no_rate:
            rate = rate_test(mnt, args.mib)
            result.update(rate)
            ok = ok and rate["read_back_equal"]
        os.sync()
    except OSError as exc:
        # whatever went wrong, the drive is still up: say so, eject, keep the result
        result["error"] = f"{exc.__class__.__name__}: {exc}"
        ok = False
    result["eject"] = eject(disk, part)
    result["seconds_from_found_to_eject"] = round(time.monotonic() - found_at, 1)
    ok = ok and not result["eject"].startswith("failed")
    if args.console:
        lines = console_lines(CONSOLE_PORT, args.console)
        result["console_drive_lines"] = [l for l in lines if "usb drive:" in l]
        result["console_lines"] = len(lines)
    result["ok"] = ok
    return result, 0 if ok else 1


def do_pull(args):
    _disk, _part, mnt, result = session(args)
    if mnt is None:
        return result, 1
    result.update(pull_test(mnt, args.mib))
    ok = result["pull_error"] is not None
    if not ok:
        try:
            os.remove(os.path.join(scratch_dir(mnt), PULL_FILE))
        except OSError:
            pass
        print("usbdrive: the write went through to the end: the cable was not pulled")
    result["ok"] = ok
    return result, 0 if ok else 1


def parser():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("mode", choices=("drive", "pull"))
    ap.add_argument("--run", default="f10-usb", help="the run folder's name prefix under /tmp/opencode/devrun")
    ap.add_argument("--wait", type=int, default=120)
    ap.add_argument("--mib", type=int, default=None)
    ap.add_argument("--no-rate", action="store_true")
    ap.add_argument("--delete-oldest-memo", action="store_true")
    ap.add_argument("--put", metavar="FILE")
    ap.add_argument("--console", type=int, default=0, metavar="SECONDS")
    return ap


def main(argv=None):
    ap = parser()
    args = ap.parse_args(argv)
    if args.mib is None:
        args.mib = 128 if args.mode == "pull" else 16
    if args.put and not os.path.isfile(args.put):
        print(f"usbdrive: no such file: {args.put}")
        return 2
    print(f"usbdrive: waiting up to {args.wait} s for the board's drive (vendor {VENDOR})")
    result, code = (do_pull if args.mode == "pull" else do_drive)(args)
    print("usbdrive: " + json.dumps(result))
    where = save(result, args.run, args.mode)
    print(
        f"usbdrive: saved to {where}"
        if where
        else f"usbdrive: no run folder {args.run}-*: copy the line above into the chat"
    )
    return code


if __name__ == "__main__":
    sys.exit(main())
