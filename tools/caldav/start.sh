#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Runs the CalDAV test server in the foreground. It runs
# under hypercorn (`[server] type = hypercorn`), which keeps connections open like a real server; the built-in one answers
# HTTP/1.0 and closes after every request.
#
#   tools/caldav/start.sh                 listens on 0.0.0.0:5232 over TLS (the LAN fake's test certificate)
#   CALDAV_PORT=5233 CALDAV_LOG=FILE tools/caldav/start.sh
#
# User `nota`; its test secret is generated once into config.local/secret (mode 600) and never printed. The request log goes to
# $CALDAV_LOG (default config.local/radicale.log; passwords are masked); the process id to config.local/radicale.pid, which
# reset.sh uses to stop it. Run reset.sh first for a storage that equals the seed.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cfg="$here/config.local"
fake="$here/../fakeservice"
port="${CALDAV_PORT:-5232}"
log="${CALDAV_LOG:-$cfg/radicale.log}"

[ -x "$here/venv.local/bin/python" ] || { echo "Radicale is not installed: run tools/caldav/install.sh" >&2; exit 1; }
for f in server.local.pem server.local.key; do
    [ -f "$fake/$f" ] || { echo "missing $fake/$f: run tools/fakeservice/make_ca.sh <LAN-IP> first" >&2; exit 1; }
done

mkdir -p "$cfg"
if [ ! -s "$cfg/secret" ]; then
    (umask 077 && head -c 18 /dev/urandom | base64 | tr -d '=+/\n' >"$cfg/secret")
fi
user=nota
(umask 077 && printf '%s:%s\n' "$user" "$(cat "$cfg/secret")" >"$cfg/users")

cat >"$cfg/config" <<CONF
[server]
type = hypercorn
hosts = 0.0.0.0:$port
ssl = True
certificate = $(cd "$fake" && pwd)/server.local.pem
key = $(cd "$fake" && pwd)/server.local.key

[auth]
type = htpasswd
htpasswd_filename = $cfg/users
htpasswd_encryption = plain

[storage]
filesystem_folder = $cfg/collections

[logging]
level = info
mask_passwords = True
CONF

echo $$ >"$cfg/radicale.pid"
exec "$here/venv.local/bin/python" -m radicale --config "$cfg/config" >>"$log" 2>&1
