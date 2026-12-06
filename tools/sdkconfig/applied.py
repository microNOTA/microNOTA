#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The `sdkconfig-applied` check.

    python3 -I tools/sdkconfig/applied.py [--profile release|release-np] [--target-dir DIR]   (the check set's steps)
    python3 -I tools/sdkconfig/applied.py --sdkconfig FILE --defaults FILE [FILE ...]         (any pair, the tests)

Every `CONFIG_X=v` of the defaults files the build used (sdkconfig.defaults, then its overlays: a later file wins) must be
`CONFIG_X=v` in the generated sdkconfig, and every `# CONFIG_X is not set` (or `CONFIG_X=n`) must be unset there (an
option the Kconfig dropped because its dependency is off counts as unset). ESP-IDF renames an old option silently, so an
option that a newer IDF no longer knows shows up here as a line missing from the sdkconfig. Standard library only.

With --profile, the generated sdkconfig is the newest `esp-idf-sys-*/out/sdkconfig` of
`<target-dir>/xtensa-esp32s3-espidf/<profile>/build/` and the defaults files are `config_defaults` of the
`out/build/project_description.json` next to it (else the `Loading defaults file` lines of the build script's `output`,
which 5.5 prints and 6.0 does not). esp-idf-sys's own `gen-sdkconfig.defaults`, the optimisation level, is not ours and is
skipped. Every finding is one line, `<file>:<line>: CONFIG_X=v: what differs`; the last line is the summary.
Exit status: 1 for a finding, 2 when nothing could be compared.
"""

import argparse
import glob
import json
import os
import re
import sys

TARGET = "xtensa-esp32s3-espidf"
UNSET = None  # the value of an option that is not set
LOADING = re.compile(r"^Loading defaults file (.+?)\.\.\.$")
NOT_SET = re.compile(r"^#\s*(CONFIG_[A-Za-z0-9_]+) is not set\s*$")
ASSIGN = re.compile(r"^(CONFIG_[A-Za-z0-9_]+)=(.*)$")


class CheckError(Exception):
    """Nothing could be compared (exit status 2)."""


def parse_lines(text):
    """(line number, option, value) per option line; a value is UNSET, or the text after `=` (`y`, `6`, `"abc"`)."""
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        found = NOT_SET.match(line)
        if found:
            yield number, found.group(1), UNSET
            continue
        found = ASSIGN.match(line)
        if found:
            value = found.group(2).strip()
            yield number, found.group(1), UNSET if value == "n" else value


def read_defaults(paths):
    """{option: (value, file, line)} with a later line (or file) winning over an earlier one."""
    wanted = {}
    for path in paths:
        try:
            with open(path, encoding="utf-8") as handle:
                text = handle.read()
        except OSError as err:
            raise CheckError(f"cannot read the defaults file {path}: {err}")
        for number, option, value in parse_lines(text):
            wanted[option] = (value, path, number)
    return wanted


def read_generated(path):
    """{option: value} of the generated sdkconfig; an option that is not in it is not set either."""
    try:
        with open(path, encoding="utf-8") as handle:
            text = handle.read()
    except OSError as err:
        raise CheckError(f"cannot read the generated sdkconfig {path}: {err}")
    return {option: value for _, option, value in parse_lines(text)}


def same_value(want, got):
    """Kconfig prints a number as typed or normalised: compare numbers as numbers, anything else as text."""
    if want == got:
        return True
    try:
        return int(want, 0) == int(got, 0)
    except (TypeError, ValueError):
        return False


def shown(value):
    return "not set" if value is UNSET else value


def compare(wanted, generated):
    """The findings, one line each, in the order of the files."""
    findings = []
    for option, (value, path, number) in sorted(
        wanted.items(), key=lambda item: (item[1][1], item[1][2])
    ):
        got = generated.get(option, UNSET)
        if value is UNSET:
            if got is not UNSET:
                findings.append(
                    f"{path}:{number}: # {option} is not set: the sdkconfig has {option}={got}"
                )
        elif got is UNSET:
            why = "missing" if option not in generated else "not set"
            findings.append(
                f"{path}:{number}: {option}={value}: {why} in the sdkconfig (renamed or removed, or its dependency is off)"
            )
        elif not same_value(value, got):
            findings.append(
                f"{path}:{number}: {option}={value}: the sdkconfig has {option}={got}"
            )
    return findings


def newest_sys_out(target_dir, profile):
    """The `out` directory of the newest esp-idf-sys build of the profile that has a generated sdkconfig."""
    found = glob.glob(
        os.path.join(
            target_dir, TARGET, profile, "build", "esp-idf-sys-*", "out", "sdkconfig"
        )
    )
    if not found:
        raise CheckError(
            f"no generated sdkconfig under {target_dir}/{TARGET}/{profile}: build the firmware first"
        )
    return os.path.dirname(max(found, key=os.path.getmtime))


def listed_defaults(out_dir):
    """The defaults files of `out/build/project_description.json` (`config_defaults`, in load order), or None.

    ESP-IDF 5.5 and 6.0 both write it; 6.0's Kconfig tool no longer prints `Loading defaults file` lines."""
    try:
        with open(os.path.join(out_dir, "build", "project_description.json"), encoding="utf-8") as handle:
            listed = json.load(handle).get("config_defaults")
    except (OSError, ValueError, AttributeError):
        return None
    return [p for p in listed.split(";") if p] if isinstance(listed, str) else None


def logged_defaults(out_dir):
    """The defaults files named by the build script's `output` (next to `out`), in load order."""
    log = os.path.join(os.path.dirname(out_dir), "output")
    try:
        with open(log, encoding="utf-8", errors="replace") as handle:
            lines = handle.read().splitlines()
    except OSError as err:
        raise CheckError(f"cannot tell which defaults the build used ({log}): {err}")
    paths = []
    for line in lines:
        found = LOADING.match(line)
        if found and found.group(1) not in paths:
            paths.append(found.group(1))
    return paths


def defaults_used(out_dir):
    """The defaults files of the build that are ours, in load order (a later file wins)."""
    paths = listed_defaults(out_dir)
    if paths is None:
        paths = logged_defaults(out_dir)
    ours = [p for p in paths if os.path.basename(p) != "gen-sdkconfig.defaults"]
    if not any(os.path.basename(p) == "sdkconfig.defaults" for p in ours):
        raise CheckError(f"{out_dir}: the build's defaults do not include sdkconfig.defaults")
    return ours


def check(sdkconfig, defaults, label=""):
    wanted = read_defaults(defaults)
    findings = compare(wanted, read_generated(sdkconfig))
    for line in findings:
        print(line)
    names = ", ".join(os.path.basename(p) for p in defaults)
    print(
        f"sdkconfig-applied{label}: {len(wanted)} options of {names}, {len(findings)} findings"
    )
    return 1 if findings else 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--profile", default="release")
    parser.add_argument(
        "--target-dir",
        default=os.path.join(os.path.dirname(__file__), "..", "..", "target"),
    )
    parser.add_argument("--sdkconfig", help="a generated sdkconfig (with --defaults)")
    parser.add_argument("--defaults", nargs="+", help="defaults files, later win")
    args = parser.parse_args(argv)
    try:
        if bool(args.sdkconfig) != bool(args.defaults):
            raise CheckError("--sdkconfig and --defaults go together")
        if args.sdkconfig:
            return check(args.sdkconfig, args.defaults)
        out = newest_sys_out(os.path.normpath(args.target_dir), args.profile)
        return check(
            os.path.join(out, "sdkconfig"), defaults_used(out), f" {args.profile}"
        )
    except CheckError as err:
        print(f"sdkconfig-applied: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
