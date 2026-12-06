#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Makes the fixture releases of releasefake.py; run on demand, never by a check.

    python3 -I tools/fakeservice/make_releases.py [--out tools/fakeservice/releases] [--only v0.2.0,v0.1.0] [--force]
        [--a-size BYTES] [--app-image TAG=FILE] [--updater-image TAG=FILE] [--sign-key K.pem] [--project-key K.pub.pem]

For each entry of `releases/catalog.json` it builds a synthetic A and B (ESP32-S3 images with the project's descriptors, the
fixture builder of tools/release/tests/fixtures/), signs them with espsecure (the IDF python env of `.embuild/`) by the development key
(`tools/release/keys/dev.local.pem`, git-ignored; `--project-key` is its public half) and runs `tools/release/manifest.py make --signer
test` on them, so every folder is a real format-2 release: the eleven files and `manifest.json`, then `release.json` (the stand-in's
name, notes and date). The locked bootloader is signed by the development key and a throwaway backup key made for the run. The
images are random (PSS) and synthetic, so the folders are not committed (`releases/.gitignore`); `--a-size` (default 65 536 B) makes A
bigger (4 400 000 for a download as long as the real one).

The synthetic images do not boot. A board run that installs one needs a real build signed with the development key: `--app-image
TAG=FILE` and `--updater-image TAG=FILE` use a finished, padded and signed image instead (manifest.py checks it as always). The cases:

    older-preview    v0.1.0-rc.0    older than the 0.1.0-rc.1 of the development builds: the preview channel's downgrade
    older            v0.1.0         the release the page installs after the downgrade confirmation
    stable           v0.2.0         what a device on 0.1.0 is offered
    wrong-board      v0.2.1         `manifest.json` names another board (edited after `make`: it refuses such an A)
    old-generation   v0.2.2         `data_generation` 0, below the device's (the current generation is 1)
    crashes          v0.2.3         its A is meant to stop before its healthy start: the synthetic A holds the word CRASH, a real one is `--app-image`
    pre-release      v0.3.0-rc.1    the preview channel's

`--only` makes some of them. A folder that exists is refused unless `--force` (it is then replaced if it holds a `manifest.json`).
"""

import argparse
import hashlib
import importlib.util
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
KEYS = os.path.join(ROOT, "tools", "release", "keys")
CATALOG = os.path.join(HERE, "releases", "catalog.json")
SDKCONFIG = os.path.join(ROOT, "sdkconfig.defaults")
MAGIC = b"NOTAIMG1"
COMMIT = "0123456789abcdef0123456789abcdef01234567"
CRASH_WORD = b"CRASH-BEFORE-HEALTHY"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


FIX = load(
    "make_fixtures",
    os.path.join(ROOT, "tools", "release", "tests", "fixtures", "make_fixtures.py"),
)
M = load("release_manifest", os.path.join(ROOT, "tools", "release", "manifest.py"))


def filler(seed, size):
    """`size` bytes that differ per release and kind, so the files differ and a cut or a flip is seen in a hash."""
    out, block = bytearray(), seed.encode()
    while len(out) < size:
        block = hashlib.sha256(block).digest()
        out += block
    return bytes(out[:size])


def app_image(entry, kind, size):
    """An unsigned A or B of the entry's version: esp_app_desc_t, our descriptor, then `size` bytes of filler."""
    version = entry["tag"][1:]
    desc = bytearray(256)
    struct.pack_into("<I", desc, 0, 0xABCD5432)
    desc[16 : 16 + len(version)] = version.encode()
    ours = bytearray(96)
    ours[:8] = MAGIC
    ours[8] = ord(kind)
    ours[12 : 12 + len(FIX.BOARD)] = FIX.BOARD
    struct.pack_into("<I", ours, 60, entry.get("data_generation", 1))
    struct.pack_into(
        "<I",
        ours,
        64 if kind == "A" else 68,
        entry.get("min_updater", 1) if kind == "A" else 1,
    )
    body = filler(f"{entry['tag']}/{kind}", (max(size, 4) + 3) // 4 * 4)
    if entry.get("crash") and kind == "A":
        body = CRASH_WORD + body[len(CRASH_WORD) :]
    return FIX.image(bytes(desc) + bytes(ours) + body)


class Signer:
    """espsecure in the IDF python env; the backup key is made for the run in a temporary folder and deleted with it."""

    def __init__(self, tmp, sign_key, project_key):
        self.py = FIX.python()
        self.tmp, self.sign_key, self.project_key = tmp, sign_key, project_key
        self.backup = os.path.join(tmp, "backup.pem")
        self.backup_pub = os.path.join(tmp, "backup.pub.pem")
        self.run(
            "generate_signing_key", "--version", "2", "--scheme", "rsa3072", self.backup
        )
        self.run(
            "extract_public_key",
            "--version",
            "2",
            "--keyfile",
            self.backup,
            self.backup_pub,
        )

    def run(self, *args):
        result = subprocess.run(
            [self.py, "-m", "espsecure", *args],
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
        if result.returncode != 0:
            sys.exit(
                f"espsecure {args[0]}: {(result.stderr or result.stdout).strip()[-300:]}"
            )

    def sign(self, data, name, *keys):
        raw, out = os.path.join(self.tmp, name + ".raw"), os.path.join(self.tmp, name)
        with open(raw, "wb") as f:
            f.write(data)
        keyfiles = [a for k in keys for a in ("--keyfile", k)]
        self.run("sign_data", "--version", "2", *keyfiles, "--output", out, raw)
        return out


def write(path, data):
    with open(path, "wb") as f:
        f.write(data)
    return path


def make_one(entry, args, signer, tmp):
    tag = entry["tag"]
    work = os.path.join(tmp, tag)
    os.makedirs(work)
    a = args.app_image.get(tag) or signer.sign(
        app_image(entry, "A", args.a_size), f"{tag}-a", signer.sign_key
    )
    b = args.updater_image.get(tag) or signer.sign(
        app_image(entry, "B", 4096), f"{tag}-b", signer.sign_key
    )
    boot = write(os.path.join(work, "boot.bin"), FIX.image(bytes(range(256)) * 2))
    locked = signer.sign(
        FIX.bootloader(), f"{tag}-locked", signer.sign_key, signer.backup
    )
    elf = write(os.path.join(work, "fw"), b"\x7fELF" + f"firmware {tag}".encode())
    up_elf = write(os.path.join(work, "up"), b"\x7fELF" + f"updater {tag}".encode())
    notices = write(
        os.path.join(work, "THIRD-PARTY.md"),
        f"# Third-party notices\n\nStand-in for the fixture release {tag}.\n".encode(),
    )
    cargo = write(
        os.path.join(work, "Cargo.toml"),
        f'[package]\nname = "firmware"\nversion = "{tag[1:]}"\n'.encode(),
    )
    out = os.path.join(args.out, tag)
    if os.path.exists(out):
        if not args.force or not os.path.isfile(os.path.join(out, "manifest.json")):
            sys.exit(f"{out} exists (--force replaces a release folder)")
        shutil.rmtree(out)
    keys = [
        "--project-key",
        signer.project_key,
        "--backup-key",
        signer.backup_pub,
        "--sdkconfig",
        SDKCONFIG,
    ]
    command = [
        sys.executable, "-I", os.path.join(ROOT, "tools", "release", "manifest.py"), "make",
        "--out", out, "--bootloader", boot, "--bootloader-locked", locked, "--app", a, "--updater", b,
        "--elf", elf, "--updater-elf", up_elf, "--third-party", notices, "--commit", COMMIT, "--tag", tag, "--signer", "test",
        "--cargo-toml", cargo, *keys,
    ]  # fmt: skip
    run_tool(command)
    run_tool(
        [
            sys.executable,
            "-I",
            os.path.join(ROOT, "tools", "release", "manifest.py"),
            "verify",
            out,
            *keys[:4],
            "--sdkconfig",
            SDKCONFIG,
        ]
    )
    finish(entry, out)


def run_tool(command):
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit((result.stderr or result.stdout).strip()[-600:])


def finish(entry, out):
    """The faults `make` refuses to build (another board), then `release.json`."""
    path = os.path.join(out, "manifest.json")
    with open(path, encoding="utf-8") as f:
        manifest = json.load(f)
    if entry.get("board"):
        manifest["board"] = entry["board"]
        with open(path, "w", encoding="utf-8") as f:
            json.dump(manifest, f, indent=2)
            f.write("\n")
        M.write_sums(out)
    version = manifest["version"]
    meta = {
        "name": f"microNOTA {version}",
        "body": f"Fixture release {version} ({entry['case']}): {entry['note']}",
        "published_at": entry["published_at"],
        "case": entry["case"],
    }
    with open(os.path.join(out, "release.json"), "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=2)
        f.write("\n")


def pairs(items, flag):
    out = {}
    for item in items:
        tag, sep, path = item.partition("=")
        if not sep or not os.path.isfile(path):
            sys.exit(f"{flag} {item!r}: expected TAG=FILE with an existing file")
        out[tag] = os.path.abspath(path)
    return out


def parse_args(argv):
    p = argparse.ArgumentParser(
        description="Fixture releases for releasefake.py."
    )
    p.add_argument("--out", default=os.path.join(HERE, "releases"))
    p.add_argument("--catalog", default=CATALOG)
    p.add_argument("--only", default="")
    p.add_argument("--force", action="store_true")
    p.add_argument("--a-size", type=int, default=65536)
    p.add_argument("--app-image", action="append", default=[])
    p.add_argument("--updater-image", action="append", default=[])
    p.add_argument("--sign-key", default=os.path.join(KEYS, "dev.local.pem"))
    p.add_argument("--project-key", default=os.path.join(KEYS, "dev.pub.pem"))
    args = p.parse_args(argv)
    args.only = [t for t in args.only.split(",") if t]
    args.app_image = pairs(args.app_image, "--app-image")
    args.updater_image = pairs(args.updater_image, "--updater-image")
    for path in (args.sign_key, args.project_key, args.catalog):
        if not os.path.isfile(path):
            sys.exit(
                f"{path}: missing (the development key is tools/release/keys/dev.local.pem, copied by tools/worktree.sh)"
            )
    return args


def main(argv):
    args = parse_args(argv)
    with open(args.catalog, encoding="utf-8") as f:
        entries = json.load(f)["releases"]
    wanted = [e for e in entries if not args.only or e["tag"] in args.only]
    unknown = set(args.only) - {e["tag"] for e in entries}
    if unknown:
        sys.exit(f"not in the catalog: {', '.join(sorted(unknown))}")
    os.makedirs(args.out, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        signer = Signer(tmp, args.sign_key, args.project_key)
        for entry in wanted:
            make_one(entry, args, signer, tmp)
            print(f"{entry['tag']}: {entry['case']}")


if __name__ == "__main__":
    main(sys.argv[1:])
