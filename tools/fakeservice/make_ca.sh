#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Writes the LAN fake's test CA and a server certificate.
#
#   tools/fakeservice/make_ca.sh <LAN-IP> [output-dir]
#
# Output (default: this directory), all names `*.local.*` so .gitignore keeps them out of git:
#   ca.local.key  ca.local.pem        the test CA (added to the device's roots by the `fake-service` build)
#   server.local.key server.local.pem the server certificate: SAN = <LAN-IP>, 127.0.0.1, localhost
# The CA's subject is the word the release grep looks for (`tools/check.sh --grep-image absent`).
set -euo pipefail

CA_SUBJECT="microNOTA fake service test CA"

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
    echo "usage: $0 <LAN-IP> [output-dir]" >&2
    exit 2
fi
ip="$1"
case "$ip" in
    *[!0-9.]* | "") echo "not an IPv4 address: $ip" >&2; exit 2 ;;
esac
out="${2:-$(cd "$(dirname "$0")" && pwd)}"
mkdir -p "$out"
cd "$out"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

openssl ecparam -name prime256v1 -genkey -noout -out ca.local.key
openssl req -x509 -new -key ca.local.key -sha256 -days 825 -subj "/CN=$CA_SUBJECT" \
    -addext "basicConstraints=critical,CA:TRUE,pathlen:0" \
    -addext "keyUsage=critical,keyCertSign,cRLSign" \
    -addext "subjectKeyIdentifier=hash" \
    -out ca.local.pem

openssl ecparam -name prime256v1 -genkey -noout -out server.local.key
openssl req -new -key server.local.key -subj "/CN=$ip" -out "$work/server.csr"
cat >"$work/server.ext" <<EOF
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=IP:$ip,IP:127.0.0.1,DNS:localhost
authorityKeyIdentifier=keyid
EOF
openssl x509 -req -in "$work/server.csr" -CA ca.local.pem -CAkey ca.local.key -CAcreateserial \
    -CAserial "$work/ca.srl" -sha256 -days 365 -extfile "$work/server.ext" -out server.local.pem

chmod 600 ca.local.key server.local.key
openssl verify -CAfile ca.local.pem server.local.pem
echo "wrote ca.local.pem ca.local.key server.local.pem server.local.key in $out (SAN IP:$ip)"
