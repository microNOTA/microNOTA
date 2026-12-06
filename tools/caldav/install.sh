#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Installs Radicale 3.9.0 into tools/caldav/venv.local: the one pip package of the project.
#
#   tools/caldav/install.sh
#
# Only hashed requirements are accepted (requirements.txt, --require-hashes); the venv is git-ignored and may be deleted at will.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
venv="$here/venv.local"

python3 -m venv "$venv"
"$venv/bin/python" -m pip install --quiet --disable-pip-version-check --require-hashes --no-deps -r "$here/requirements.txt"
"$venv/bin/python" -m pip check
"$venv/bin/python" -c 'import importlib.metadata as m; print("Radicale", m.version("Radicale"), "installed in", "'"$venv"'")'
