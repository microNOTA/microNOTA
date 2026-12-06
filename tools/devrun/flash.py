# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The one flash command of `tools/devrun` and its limits as code.

`flash_command()` builds the only argv the harness ever runs against the board; `check_command()` accepts that shape and
nothing else (the port `PORT`, the bootloader and the app image inside the run folder, the tracked
`partitions.csv` at the table offset of the tracked `sdkconfig.defaults`, the app into `app0`, or B into `updater` when
the run builds it (the user's yes of 2026-11-19: B's own ELF `updater.elf`, nothing else); no erase,
`write-bin` or `--no-verify`); `run_flash()` checks again, runs the layout guard, hashes the images, logs and runs it
(B's command first, when there is one).

**The signed A (the user's yes of 2026-11-19):** a run file with `sign_app = true` also writes the build's padded, signed
image `firmware.signed.bin` over `app0` with `espflash write-bin <app0 offset> <file>` after the flash of the ELF: the update keeps the
running A as `OLD.BIN` only if it carries its signature block, which an image `espflash flash` makes from an ELF does not. `write-bin` is
refused everywhere else; `check_write_command()` accepts exactly this shape (the port, `--skip-update-check`, the offset of the tracked
`partitions.csv`'s `app0` row, a file of that name inside the run folder that fits the slot) and `run_flash()` runs it last.

The layout guard: before the flash two read-only `read-flash` commands of one sector each ask
the board for its partition table, at the image's offset and, when none is there, at the old layout's `0x8000`. A board
with the old table and none at the image's offset has not been moved (its settings are not yet copied to
the new `nvs`), and a board whose table places `nvs` elsewhere than `partitions.csv` would lose its settings: both are
refused. A blank board (no table at either place) is flashed. Nothing here opens the port: it only asks `os.path.exists`
whether the board is on USB. Standard library only.
"""

import hashlib
import os
import struct
import subprocess

PORT = "/dev/ttyACM0"
ESPFLASH = "espflash"
PARTITIONS = "partitions.csv"  # the tracked table, relative to the repository (the command runs there)
DEFAULTS = (
    "sdkconfig.defaults"  # the tracked file that holds CONFIG_PARTITION_TABLE_OFFSET
)
APP_PARTITION = "app0"  # A's slot; the harness never writes `nvs` or `otadata`
UPDATER_PARTITION = "updater"  # B's slot, only from `updater.elf` and only for a run file that builds B
ELF_NAME = "firmware.elf"
SIGNED_NAME = "firmware.signed.bin"  # A's padded image signed with the development key: the only file `write-bin` takes
UPDATER_ELF_NAME = "updater.elf"
SLOTS = {APP_PARTITION: ELF_NAME, UPDATER_PARTITION: UPDATER_ELF_NAME}
BOOTLOADER_NAME = "bootloader.bin"
# The `runner` of .cargo/config.toml without `--monitor`; the bootloader, table, its offset, the slot and the image follow.
HEAD = [ESPFLASH, "flash", "--port", PORT]
FIXED = [
    "--skip-update-check",
    "--flash-mode",
    "dio",
    "--flash-freq",
    "80mhz",
    "--flash-size",
    "8mb",
]
# Words that make any command a refusal wherever they appear, whatever else it says (defence beside the exact shape).
FORBIDDEN_WORDS = ("erase", "write-bin", "no-verify")
WAKE_SAY = "wake the board with the short chord, then press Enter"
OLD_TABLE_OFFSET = 0x8000  # the layout before the move (ESP-IDF's default)
SECTOR = 0x1000  # one read of the guard: the table's sector
TABLE_MAGIC = 0x50AA  # the first two bytes of every entry of a binary partition table


class FlashRefused(Exception):
    """A command outside the harness's limits; nothing was run."""


def table_offset(repo):
    """CONFIG_PARTITION_TABLE_OFFSET of the tracked sdkconfig.defaults as an int; never a default."""
    if repo is None:
        raise FlashRefused(f"no repository to read {DEFAULTS} from")
    try:
        with open(os.path.join(repo, DEFAULTS), encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("CONFIG_PARTITION_TABLE_OFFSET="):
                    return int(line.split("=", 1)[1].strip(), 16)
    except (OSError, ValueError) as exc:
        raise FlashRefused(
            f"cannot read the table offset of {DEFAULTS}: {exc}"
        ) from exc
    raise FlashRefused(f"{DEFAULTS} has no CONFIG_PARTITION_TABLE_OFFSET")


def flash_command(
    run_dir,
    port=PORT,
    elf=None,
    bootloader=None,
    partitions=PARTITIONS,
    repo=None,
    slot=APP_PARTITION,
):
    """The flash argv for the images in `run_dir`; arguments are overridable only so the tests can show each refusal."""
    elf = elf or os.path.join(run_dir, SLOTS.get(slot, ELF_NAME))
    bootloader = bootloader or os.path.join(run_dir, BOOTLOADER_NAME)
    argv = [
        ESPFLASH,
        "flash",
        "--port",
        port,
        *FIXED,
        "--bootloader",
        bootloader,
        "--partition-table",
        partitions,
        "--partition-table-offset",
        f"{table_offset(repo):#x}",
        "--target-app-partition",
        slot,
        elf,
    ]
    check_command(argv, run_dir, repo)
    return argv


def _inside(path, folder):
    real, root = os.path.realpath(path), os.path.realpath(folder)
    return os.path.commonpath([real, root]) == root and real != root


def _tracked(repo, name):
    if repo is None:
        return False
    res = subprocess.run(
        ["git", "-C", repo, "ls-files", "--error-unmatch", "--", name],
        capture_output=True,
        check=False,
    )
    return res.returncode == 0


def _no_forbidden_words(argv):
    for a in argv:
        low = str(a).lower()
        for word in FORBIDDEN_WORDS:
            if word in low:
                raise FlashRefused(
                    f"{word!r} is never part of a flash command (argument {a!r})"
                )


def check_command(argv, run_dir, repo):
    """Raises FlashRefused unless `argv` is exactly the shape of `flash_command` with the limits kept."""
    _no_forbidden_words(argv)
    tail = len(HEAD) + len(FIXED)
    if (
        len(argv) != tail + 9
        or argv[:2] != HEAD[:2]
        or argv[2] != "--port"
        or argv[tail : tail + 1] != ["--bootloader"]
    ):
        raise FlashRefused("not the harness's one flash command")
    if argv[3] != PORT:
        raise FlashRefused(f"port {argv[3]!r} is not {PORT}")
    if argv[0] != ESPFLASH or argv[4:tail] != FIXED:
        raise FlashRefused(
            "the flash options differ from the runner of .cargo/config.toml"
        )
    bootloader, table_flag, table, offset_flag, offset, slot_flag, slot, elf = argv[
        tail + 1 :
    ]
    if table_flag != "--partition-table":
        raise FlashRefused("no partition table argument")
    if offset_flag != "--partition-table-offset":
        raise FlashRefused("no partition table offset argument")
    if slot_flag != "--target-app-partition" or slot not in SLOTS:
        raise FlashRefused(
            f"the app goes to {APP_PARTITION} and B to {UPDATER_PARTITION}, nowhere else"
        )
    for what, path, name in (
        ("bootloader", bootloader, BOOTLOADER_NAME),
        ("app image", elf, SLOTS[slot]),
    ):
        if not isinstance(path, str) or not _inside(path, run_dir):
            raise FlashRefused(f"the {what} {path!r} is not inside the run folder")
        if os.path.basename(path) != name:
            raise FlashRefused(f"the {what} must be named {name}")
    if table != PARTITIONS:
        raise FlashRefused(
            f"the partition table must be the tracked {PARTITIONS}, not {table!r}"
        )
    if not _tracked(repo, PARTITIONS):
        raise FlashRefused(f"{PARTITIONS} is not a tracked file of the repository")
    if offset != f"{table_offset(repo):#x}":
        raise FlashRefused(
            f"the table offset {offset!r} is not the {DEFAULTS} one ({table_offset(repo):#x})"
        )


def app0_row(repo):
    """(offset, size) of the `app0` row of the tracked partitions.csv: the only region `write-bin` may touch."""
    if repo is None:
        raise FlashRefused("no repository to read the partition table from")
    with open(os.path.join(repo, PARTITIONS), encoding="utf-8") as fh:
        for line in fh:
            cells = [c.strip() for c in line.split("#", 1)[0].split(",")]
            if len(cells) >= 5 and cells[0] == APP_PARTITION:
                return _number(cells[3]), _number(cells[4])
    raise FlashRefused(f"{PARTITIONS} has no {APP_PARTITION} row")


def _number(text):
    """A partition table number: decimal or 0x…, with the K or M of ESP-IDF's table tool."""
    scale = {"k": 1024, "m": 1024 * 1024}.get(text[-1:].lower(), 1)
    return int(text[:-1] if scale > 1 else text, 0) * scale


def write_command(run_dir, repo=None, port=PORT, image=None, offset=None):
    """The one `write-bin` argv: A's signed image over `app0`; arguments are overridable only so the tests can show each refusal."""
    image = image or os.path.join(run_dir, SIGNED_NAME)
    offset = app0_row(repo)[0] if offset is None else offset
    argv = [ESPFLASH, "write-bin", "--port", port, "--skip-update-check", f"{offset:#x}", image]
    check_write_command(argv, run_dir, repo)
    return argv


def check_write_command(argv, run_dir, repo):
    """Raises FlashRefused unless `argv` is exactly `write_command`'s shape: `write-bin` is the second word and nowhere else, no erase."""
    for i, a in enumerate(argv):
        low = str(a).lower()
        for word in ("erase", "no-verify"):
            if word in low:
                raise FlashRefused(f"{word!r} is never part of a flash command (argument {a!r})")
        if "write-bin" in low and i != 1:
            raise FlashRefused(f"write-bin only as the command itself (argument {a!r})")
    if len(argv) != 7 or argv[:3] != [ESPFLASH, "write-bin", "--port"]:
        raise FlashRefused("not the harness's one write-bin command")
    if argv[3] != PORT:
        raise FlashRefused(f"port {argv[3]!r} is not {PORT}")
    if argv[4] != "--skip-update-check":
        raise FlashRefused("the write options differ from the flash command's")
    offset, size = app0_row(repo)
    if argv[5] != f"{offset:#x}":
        raise FlashRefused(f"write-bin goes to the {APP_PARTITION} offset {offset:#x} only, not {argv[5]!r}")
    image = argv[6]
    if not isinstance(image, str) or not _inside(image, run_dir):
        raise FlashRefused(f"the image {image!r} is not inside the run folder")
    if os.path.basename(image) != SIGNED_NAME:
        raise FlashRefused(f"the image must be named {SIGNED_NAME}")
    if not _tracked(repo, PARTITIONS):
        raise FlashRefused(f"{PARTITIONS} is not a tracked file of the repository")


def read_command(run_dir, offset):
    """The guard's read-only argv: one sector of the board's flash at `offset` into the run folder."""
    return [
        ESPFLASH,
        "read-flash",
        "--port",
        PORT,
        "--skip-update-check",
        f"{offset:#x}",
        f"{SECTOR:#x}",
        os.path.join(run_dir, f"board-{offset:#x}.bin"),
    ]


def check_read_command(argv, run_dir):
    """Raises FlashRefused unless `argv` is the shape of `read_command`: one sector, sector-aligned, into the run folder."""
    _no_forbidden_words(argv)
    try:
        offset = int(argv[5], 16) if len(argv) == 8 else -1
    except (TypeError, ValueError):
        offset = -1
    if offset < 0 or offset % SECTOR or argv != read_command(run_dir, offset):
        raise FlashRefused("not one of the guard's reads")
    if not _inside(argv[-1], run_dir):
        raise FlashRefused(
            f"the guard's file {argv[-1]!r} is not inside the run folder"
        )


def table_rows(data):
    """(name, type code, subtype code, offset, size) of the entries of a binary partition table; [] for none."""
    rows = []
    for i in range(0, len(data) - 31, 32):
        magic, kind, sub, offset, size, name, _flags = struct.unpack(
            "<HBBII16sI", data[i : i + 32]
        )
        if magic != TABLE_MAGIC:
            break
        rows.append(
            (name.rstrip(b"\0").decode("ascii", "replace"), kind, sub, offset, size)
        )
    return rows


def csv_nvs(repo):
    """(offset, size) of the `nvs` row of the tracked partitions.csv."""
    with open(os.path.join(repo, PARTITIONS), encoding="utf-8") as fh:
        for line in fh:
            cells = [c.strip() for c in line.split("#", 1)[0].split(",")]
            if len(cells) >= 5 and cells[0] == "nvs":
                return int(cells[3], 0), int(cells[4], 0)
    raise FlashRefused(f"{PARTITIONS} has no nvs row")


def _read_table(offset, run_dir, repo, log, runner):
    argv = read_command(run_dir, offset)
    check_read_command(argv, run_dir)
    log("flash", "guard: " + " ".join(argv))
    res = runner(argv, cwd=repo, check=False)
    path = argv[-1]
    if res.returncode != 0 or not os.path.isfile(path):
        raise FlashRefused(
            f"the guard could not read the board's flash at {offset:#x} (espflash exit {res.returncode}): "
            "nothing was flashed"
        )
    with open(path, "rb") as fh:
        return table_rows(fh.read())


def check_board(offset, run_dir, repo, log, runner):
    """The layout guard: raises FlashRefused for an unmoved board or a table that moves `nvs`."""
    rows = _read_table(offset, run_dir, repo, log, runner)
    if rows:
        want = csv_nvs(repo)
        nvs = [(r[3], r[4]) for r in rows if r[0] == "nvs"]
        if nvs != [want]:
            raise FlashRefused(
                f"the board's table at {offset:#x} has nvs at {nvs or 'nowhere'}, {PARTITIONS} at {want}: "
                "flashing would lose the settings"
            )
        log(
            "flash",
            f"guard: the board has this layout (table at {offset:#x}, nvs {want[0]:#x})",
        )
        return
    if offset != OLD_TABLE_OFFSET and _read_table(
        OLD_TABLE_OFFSET, run_dir, repo, log, runner
    ):
        raise FlashRefused(
            f"the board has the old layout (a table at {OLD_TABLE_OFFSET:#x}, none at {offset:#x}): "
            "it is moved once by hand with its settings copied, never by the harness"
        )
    log("flash", "guard: no partition table on the board (a blank board)")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def port_present(port=PORT, exists=os.path.exists):
    """Whether the board is on USB. A sleeping board on the battery latch shows no device (firmware/AGENTS.md)."""
    return exists(port)


def run_flash(
    argv, run_dir, repo, log, runner=subprocess.run, updater_argv=None, signed_argv=None
):
    """Checks every command again, runs the layout guard once, then per command logs the port, the files and their SHA-256s
    and runs it in `repo`: B's (`updater_argv`) first, A's `argv` next and, with `signed_argv`, the write of A's signed image over
    `app0` last; returns the first non-zero exit code, else 0.

    `log(kind, text)` writes a run.log line with the computer's time. `runner(argv, cwd=…)` is `subprocess.run` unless a
    test hands in a stub: the guard's reads and the real commands are the only things that touch the board.
    """
    commands = [updater_argv] if updater_argv else []
    commands.append(argv)
    for one in commands:
        check_command(one, run_dir, repo)
        for path in (one[-8], one[-1]):
            if not os.path.isfile(path):
                raise FlashRefused(f"{path} does not exist")
    if updater_argv and updater_argv[-2] != UPDATER_PARTITION:
        raise FlashRefused("the extra command must be the one for B")
    if argv[-2] != APP_PARTITION:
        raise FlashRefused("the main command must be the one for A")
    if signed_argv:
        check_write_command(signed_argv, run_dir, repo)
        image = signed_argv[-1]
        if not os.path.isfile(image):
            raise FlashRefused(f"{image} does not exist")
        if os.path.getsize(image) > app0_row(repo)[1]:
            raise FlashRefused(f"{image} is bigger than the {APP_PARTITION} slot")
    check_board(int(argv[-4], 16), run_dir, repo, log, runner)
    for one in commands:
        bootloader, elf = one[-8], one[-1]
        log(
            "flash",
            f"port {PORT}; bootloader {bootloader} sha256 {sha256_file(bootloader)}; "
            f"partition table {one[-6]} at {one[-4]}; slot {one[-2]}; app {elf} sha256 {sha256_file(elf)}",
        )
        log("flash", "command: " + " ".join(one))
        res = runner(one, cwd=repo, check=False)
        log("flash", f"espflash exit {res.returncode}")
        if res.returncode != 0:
            return res.returncode
    if signed_argv:
        log(
            "flash",
            f"signed A: {signed_argv[-1]} sha256 {sha256_file(signed_argv[-1])} over {APP_PARTITION} at {signed_argv[5]}",
        )
        log("flash", "command: " + " ".join(signed_argv))
        res = runner(signed_argv, cwd=repo, check=False)
        log("flash", f"espflash exit {res.returncode}")
        return res.returncode
    return 0
