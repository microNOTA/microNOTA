#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Stops the CalDAV test server if start.sh runs it and rewrites its storage from seed/.
#
#   tools/caldav/reset.sh && tools/caldav/start.sh
#
# Touches only config.local/collections (and the pid file); the log and the secret stay.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cfg="$here/config.local"
pidfile="$cfg/radicale.pid"

if [ -f "$pidfile" ]; then
    pid="$(cat "$pidfile")"
    if [ -n "$pid" ] && grep -qs radicale "/proc/$pid/cmdline" 2>/dev/null; then
        kill "$pid"
        for _ in $(seq 50); do
            [ -d "/proc/$pid" ] || break
            sleep 0.1
        done
        [ ! -d "/proc/$pid" ] || { echo "the server (pid $pid) did not stop" >&2; exit 1; }
    fi
    rm -f "$pidfile"
fi

mkdir -p "$cfg"
python3 -I "$here/seedload.py" "$here/seed" "$cfg/collections"
