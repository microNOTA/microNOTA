#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Real, signed images of other versions for the update runs: the stand-in's `--app-image` and
`--updater-image` files that a board can install.

    python3 -I tools/devrun/relimages.py tools/devrun/runs/<file>.toml 0.2.0 [0.1.0 ...] [--out DIR]

A device's version is the crate's (`CARGO_PKG_VERSION`), so an image of another version is another build. For each VERSION this
builds the committed tree (a clean tracked tree on a branch, as `devrun` demands) in a **sibling worktree** `<checkout>-relimages`
(made on first use like the check tree, with the IDF fetched into `.embuild`; the first build there is cold, later ones are
incremental) after setting the version in `firmware/Cargo.toml`, `crates/core/Cargo.toml`, `sdkconfig.defaults` and `Cargo.lock`,
with the run file's own build (its features and, for B, `updater`; `NOTA_CONFIG` of `fake.local.toml`, so the build knows the stand-in
too). The ELFs become images with `esptool elf2image --secure-pad-v2` and are signed with the development key
(`tools/release/keys/dev.local.pem`; only `dev-console` builds trust it). Result: `<out>/v<VERSION>-a.bin` and `-b.bin`, which the run
file's `[fakes] release images = "<out>"` hands to `make_releases.py`. The tree's files are put back after each build.
Standard library only; the build is `cargo +esp` after `. ~/export-esp.sh`, as devrun's.
"""

import argparse
import glob
import importlib.util
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
OUT_DEFAULT = "/tmp/opencode/f10-images"
VERSION_RE = re.compile(r"^\d+\.\d+\.\d+(-rc\.\d+)?$")
DEV_KEY = os.path.join("tools", "release", "keys", "dev.local.pem")
COPIED = (
    os.path.join("tools", "devrun", "fake.local.toml"),
    os.path.join("tools", "fakeservice", "ca.local.pem"),
    os.path.join("tools", "fakeservice", "ca.local.key"),
    os.path.join("tools", "fakeservice", "server.local.pem"),
    os.path.join("tools", "fakeservice", "server.local.key"),
    DEV_KEY,
)


class RelImagesError(Exception):
    """Nothing was built or the build or the signing failed: one line, no traceback."""


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


def git(repo, *args, check=True):
    res = subprocess.run(
        ["git", "-C", repo, *args], capture_output=True, text=True, check=False
    )
    if check and res.returncode != 0:
        raise RelImagesError(f"git {' '.join(args)}: {res.stderr.strip()[-300:]}")
    return res.stdout.strip()


def current_version(tree):
    with open(os.path.join(tree, "firmware", "Cargo.toml"), encoding="utf-8") as fh:
        m = re.search(r'^version = "([^"]+)"', fh.read(), re.M)
    if not m:
        raise RelImagesError("firmware/Cargo.toml has no version")
    return m.group(1)


def set_version(tree, old, new):
    """The four places the release procedure names (docs/release.md step 1): both manifests, the sdkconfig default and the lock
    file's two workspace packages. Every one must hold `old`; the goldens that show the version are tests, not images."""
    edits = (
        ("firmware/Cargo.toml", f'version = "{old}"', f'version = "{new}"', 1),
        ("crates/core/Cargo.toml", f'version = "{old}"', f'version = "{new}"', 1),
        (
            "sdkconfig.defaults",
            f'CONFIG_APP_PROJECT_VER="{old}"',
            f'CONFIG_APP_PROJECT_VER="{new}"',
            1,
        ),
    )
    lock = os.path.join(tree, "Cargo.lock")
    with open(lock, encoding="utf-8") as fh:
        text = fh.read()
    pattern = re.compile(r'(name = "(?:firmware|nota-core)"\nversion = ")' + re.escape(old) + '"')
    if len(pattern.findall(text)) != 2:
        raise RelImagesError(
            f"Cargo.lock does not hold {old!r} for firmware and nota-core: the release procedure changed, so did this tool"
        )
    with open(lock, "w", encoding="utf-8") as fh:
        fh.write(pattern.sub(lambda m: m.group(1) + new + '"', text))
    for name, was, now, count in edits:
        path = os.path.join(tree, name)
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
        if text.count(was) != count:
            raise RelImagesError(
                f"{name} holds {text.count(was)} place(s) of {was!r}, not {count}: the release procedure changed, so did this tool"
            )
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text.replace(was, now))


def repo_state(repo):
    """The branch's commit, refused (like devrun) on a detached head or a tracked change."""
    if git(repo, "symbolic-ref", "-q", "HEAD", check=False) == "":
        raise RelImagesError(
            "HEAD is detached: images are built from a branch's commit"
        )
    if git(repo, "status", "--porcelain", "--untracked-files=no"):
        raise RelImagesError("the tracked tree has changes: commit them first")
    return git(repo, "rev-parse", "HEAD")


def ensure_tree(repo, tree, run=subprocess.run):
    """The sibling worktree, made on first use: detached, `.embuild` reflinked from the main checkout, the git-ignored files the
    build and the signing read (the test CA, the development key, the run's build config)."""
    if not os.path.isdir(tree):
        git(repo, "worktree", "add", "--detach", "-q", tree, "HEAD")
        embuild = os.path.join(main_checkout(repo), ".embuild")
        if os.path.isdir(embuild):
            res = run(
                ["cp", "-a", "--reflink=always", embuild, tree + "/"],
                capture_output=True,
                text=True,
                check=False,
            )
            if res.returncode != 0:
                raise RelImagesError(
                    f"cannot reflink {embuild}: {res.stderr.strip()[-200:]}"
                )
    main = main_checkout(repo)
    for rel in COPIED:
        for source in (os.path.join(repo, rel), os.path.join(main, rel)):
            if os.path.isfile(source):
                os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
                shutil.copyfile(source, os.path.join(tree, rel))
                break


def main_checkout(repo):
    common = git(repo, "rev-parse", "--path-format=absolute", "--git-common-dir")
    return os.path.dirname(common)


def idf_python(tree):
    found = sorted(
        glob.glob(
            os.path.join(
                tree, ".embuild", "espressif", "python_env", "*", "bin", "python"
            )
        )
    )
    if not found:
        raise RelImagesError(
            f"no .embuild/espressif/python_env in {tree}: the first ESP build fetches ESP-IDF"
        )
    return found[-1]


def build(plan, tree, run, log):
    log(f"build: {plan.script}")
    env = {**os.environ, **plan.env}
    res = run(plan.argv, cwd=tree, env=env, check=False)
    if res.returncode != 0:
        raise RelImagesError(f"the build failed (exit {res.returncode})")
    elf = os.path.join(plan.release_dir, plan.elf)
    if not os.path.isfile(elf):
        raise RelImagesError(f"the build made no {elf}")
    return elf


def make_signed(report, tree, elf, out, run, log):
    """`elf` as a padded image (`tools/size/report.py`'s `make_image`: what the release job signs), then signed with the
    development key by espsecure; returns the signed file."""
    key = os.path.join(tree, DEV_KEY)
    if not os.path.isfile(key):
        raise RelImagesError(
            f"no development signing key {DEV_KEY} (tools/release/keys/README.md makes it)"
        )
    padded = out + ".padded"
    try:
        report.make_image(tree, elf, padded)
    except Exception as exc:  # report.SizeError: esptool or the python env is missing
        raise RelImagesError(
            f"no padded image of {os.path.basename(elf)}: {exc}"
        ) from exc
    cmd = [
        idf_python(tree),
        "-m",
        "espsecure",
        "sign_data",
        "--version",
        "2",
        "--keyfile",
        key,
        "--output",
        out,
        padded,
    ]
    log("sign: espsecure sign_data --version 2 with the development key")
    res = run(cmd, capture_output=True, text=True, check=False)
    if res.returncode != 0 or not os.path.isfile(out):
        raise RelImagesError(
            "espsecure sign_data failed: " + (res.stderr or res.stdout).strip()[-300:]
        )
    return padded


def check_descriptor(tree, image, kind, run):
    res = run(
        [
            sys.executable,
            "-I",
            os.path.join(tree, "tools", "release", "imagecheck.py"),
            "descriptor",
            "--kind",
            kind,
            "--image",
            image,
        ],
        cwd=tree,
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise RelImagesError(
            f"{os.path.basename(image)}: " + (res.stderr or res.stdout).strip()[-300:]
        )


def build_version(devrun, report, rf, repo, tree, commit, version, out_dir, run, log):
    git(tree, "checkout", "-q", "--detach", commit)
    git(tree, "checkout", "-q", "--", ".")
    old = current_version(tree)
    try:
        set_version(tree, old, version)
        log(f"{version}: set from {old}")
        plans = [devrun.build_plan(rf, tree)]
        if rf.updater:
            plans.append(devrun.build_plan(rf, tree, updater=True))
        result = {}
        for plan, suffix, kind in zip(plans, ("a", "b"), ("A", "B")):
            elf = build(plan, tree, run, log)
            target = os.path.join(out_dir, f"v{version}-{suffix}.bin")
            padded = make_signed(report, tree, elf, target, run, log)
            check_descriptor(tree, padded, kind, run)
            os.remove(padded)
            result[suffix] = target
            log(f"{version}: {os.path.basename(target)} {os.path.getsize(target)} B")
        return result
    finally:
        git(tree, "checkout", "-q", "--", ".", check=False)


def main(argv=None, run=subprocess.run, out=print):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("runfile")
    ap.add_argument("versions", nargs="+")
    ap.add_argument("--out", default=OUT_DEFAULT)
    ap.add_argument("--repo", default=ROOT, help=argparse.SUPPRESS)
    args = ap.parse_args(argv)
    runfile = load("relimages_runfile", os.path.join(HERE, "runfile.py"))
    devrun = load("relimages_devrun", os.path.join(HERE, "devrun.py"))
    try:
        for v in args.versions:
            if not VERSION_RE.match(v):
                raise RelImagesError(f"{v!r} is no version (X.Y.Z or X.Y.Z-rc.N)")
        rf = runfile.load(args.runfile)
        report = load(
            "relimages_size", os.path.join(args.repo, "tools", "size", "report.py")
        )
        commit = repo_state(args.repo)
        tree = main_checkout(args.repo) + "-relimages"
        os.makedirs(args.out, exist_ok=True)
        ensure_tree(args.repo, tree, run)
        for v in args.versions:
            made = build_version(
                devrun,
                report,
                rf,
                args.repo,
                tree,
                commit,
                v,
                args.out,
                run,
                lambda t: out(f"relimages: {t}"),
            )
            out(f"relimages: v{v}: {', '.join(made.values())}")
    except runfile.RunFileError as exc:
        out("relimages: " + "; ".join(exc.problems))
        return 1
    except (RelImagesError, devrun.Refused) as exc:
        out(f"relimages: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
