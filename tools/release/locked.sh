#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# The locked kind's bootloader: build, size gate, signing with two keys. The user runs `sign` on their own machine; the result is committed.
#
#   tools/release/locked.sh --check [--bootloader F]
#       builds the locked kind (`cargo +esp fw-locked --locked`) and checks the size of its bootloader.bin: an error over
#       61 440 B (the room before the table at 0x10000 is 64 KiB with the 4 KiB signature sector), a warning from 48 KiB.
#       Needs no key and writes nothing outside target/ (what an agent runs). With --bootloader F that file is checked
#       and nothing is built. Also says whether the committed tools/release/locked/ still matches the IDF and sdkconfig.locked.
#   tools/release/locked.sh sign --project-key P --backup-key B [--bootloader F] [--out DIR]
#       builds (unless --bootloader F), signs with the project key and then appends the backup key's block
#       (`espsecure sign-data --version 2`), checks that each key's block verifies and that the keys are the committed
#       public ones (tools/release/keys/*.pub.pem), and only then writes DIR/bootloader.bin and DIR/SOURCE.txt (default
#       tools/release/locked/: the commit and IDF version it came from, the digests, the sizes). Nothing is written on a
#       failure. The tree must be clean when the script builds (the commit in SOURCE.txt has to describe the build).
#
# P and B are the private keys' paths (secure boot v2, RSA-3072): outside this checkout, the backup key from the vault into
# /dev/shm for the run (tools/release/keys/README.md). The script refuses a key inside the checkout, never prints a key
# and passes only paths. Run it again after an ESP-IDF bump or a change of sdkconfig.locked (docs/release.md).
# For tests: --project-pub F and --backup-pub F name other public keys, --root D another checkout (its keys rule, sdkconfig files, .embuild).
# The ESP environment (~/export-esp.sh, bash) is sourced here when the script builds, so it also runs from fish.

set -euo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
ROOT=$(dirname "$(dirname "$HERE")")
MAX=61440
WARN=49152
TARGET=xtensa-esp32s3-espidf
PROFILE=release-lk

die() {
    echo "locked.sh: $*" >&2
    exit 1
}

usage() {
    sed -n '2,/^$/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

[ $# -ge 1 ] || usage
mode=$1
shift
case $mode in
--check | sign) ;;
*) usage ;;
esac

project_key=
backup_key=
bootloader=
out=
project_pub=
backup_pub=
while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || die "$1 needs a value"
    case $1 in
    --project-key) project_key=$2 ;;
    --backup-key) backup_key=$2 ;;
    --bootloader) bootloader=$2 ;;
    --out) out=$2 ;;
    --project-pub) project_pub=$2 ;;
    --backup-pub) backup_pub=$2 ;;
    --root) ROOT=$2 ;;
    *) die "unknown option $1" ;;
    esac
    shift 2
done
out=${out:-$ROOT/tools/release/locked}
project_pub=${project_pub:-$ROOT/tools/release/keys/project.pub.pem}
backup_pub=${backup_pub:-$ROOT/tools/release/keys/backup.pub.pem}

if [ "$mode" = sign ]; then
    [ -n "$project_key" ] && [ -n "$backup_key" ] || die "sign needs --project-key and --backup-key"
fi

esp_python() {
    if [ -n "${NOTA_ESP_PYTHON:-}" ]; then
        echo "$NOTA_ESP_PYTHON"
        return
    fi
    local line py
    line=$(sed -n 's/^ESP_IDF_VERSION *= *"tag:v\([0-9]*\.[0-9]*\)\..*/\1/p' "$ROOT/.cargo/config.toml" | head -n 1)
    [ -n "$line" ] || die "no ESP_IDF_VERSION in .cargo/config.toml"
    for py in "$ROOT"/.embuild/espressif/python_env/idf"$line"_*/bin/python; do
        if [ -x "$py" ]; then
            echo "$py"
            return
        fi
    done
    die "no .embuild/espressif/python_env/idf${line}_*: build the firmware once (esptool lives there)"
}

file_size() { stat -c %s "$1"; }

idf_version() {
    local f
    f=$(ls -t "$ROOT/target/$TARGET/$PROFILE"/build/esp-idf-sys-*/out/sdkconfig 2>/dev/null | head -n 1 || true)
    [ -n "$f" ] || { echo unknown; return; }
    sed -n 's/^CONFIG_IDF_INIT_VERSION="\(.*\)"/\1/p' "$f" | head -n 1
}

build() {
    if ! command -v cargo >/dev/null 2>&1 || ! cargo +esp --version >/dev/null 2>&1; then
        [ -f "${NOTA_ESP_EXPORT:-$HOME/export-esp.sh}" ] || die "no esp toolchain and no ${NOTA_ESP_EXPORT:-$HOME/export-esp.sh}"
        set +u
        # shellcheck disable=SC1090
        . "${NOTA_ESP_EXPORT:-$HOME/export-esp.sh}"
        set -u
    fi
    (cd "$ROOT" && cargo +esp fw-locked --locked) >&2 || die "the locked build failed"
}

size_gate() {
    local f=$1 n
    [ -f "$f" ] || die "$f: no such file"
    n=$(file_size "$f")
    if [ "$n" -gt "$MAX" ]; then
        die "$f is $n B, over the $MAX B the room before the partition table allows"
    fi
    if [ "$n" -ge "$WARN" ]; then
        echo "locked.sh: warning: $f is $n B, from 48 KiB on (limit $MAX B)" >&2
    fi
    echo "bootloader: $n B (limit $MAX B)"
}

committed_state() {
    local src=$out/SOURCE.txt now committed
    [ -f "$src" ] || { echo "committed: none yet (tools/release/locked/ is not there)"; return; }
    now=$(sha256sum "$ROOT/sdkconfig.locked" | cut -d' ' -f1)
    committed=$(sed -n 's/^sdkconfig.locked sha256: //p' "$src")
    if [ "$committed" = "$now" ]; then
        echo "committed: sdkconfig.locked unchanged since $(sed -n 's/^commit: //p' "$src")"
    else
        echo "committed: sdkconfig.locked CHANGED since $(sed -n 's/^commit: //p' "$src"): sign again"
    fi
    echo "committed: IDF $(sed -n 's/^idf: //p' "$src") (build now: $(sed -n 's/^ESP_IDF_VERSION *= *"tag:v\(.*\)"/\1/p' "$ROOT/.cargo/config.toml"))"
}

if [ "$mode" = sign ] && [ -z "$bootloader" ]; then
    [ -z "$(git -C "$ROOT" status --porcelain)" ] || die "the tree is not clean: commit first (SOURCE.txt names the commit that was built)"
fi
if [ -z "$bootloader" ]; then
    build
    bootloader=$ROOT/target/$TARGET/$PROFILE/bootloader.bin
fi

if [ "$mode" = --check ]; then
    size_gate "$bootloader"
    committed_state
    exit 0
fi

size_gate "$bootloader" >/dev/null
py=$(esp_python)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
root_real=$(realpath "$ROOT")
for key in "$project_key" "$backup_key"; do
    [ -f "$key" ] || die "$key: no such file"
    case $(realpath "$key") in
    "$root_real"/*) die "a private key must live outside this checkout" ;;
    esac
done
[ "$(realpath "$project_key")" != "$(realpath "$backup_key")" ] || die "the project and the backup key are the same file"

# the keys given must be the committed ones, or the device would trust keys nobody holds
for pair in "project:$project_key:$project_pub" "backup:$backup_key:$backup_pub"; do
    name=${pair%%:*}
    rest=${pair#*:}
    key=${rest%%:*}
    pub=${rest#*:}
    "$py" -m espsecure extract-public-key --version 2 --keyfile "$key" "$tmp/$name.pub.pem" >/dev/null 2>&1 ||
        die "$name key: espsecure cannot read it as a secure boot v2 key"
    cmp -s "$tmp/$name.pub.pem" "$pub" || die "$name key is not the one whose public half is $pub"
done

"$py" -m espsecure sign-data --version 2 --keyfile "$project_key" --output "$tmp/one.bin" "$bootloader" >/dev/null ||
    die "signing with the project key failed"
"$py" -m espsecure sign-data --version 2 --keyfile "$backup_key" --append-signatures --output "$tmp/signed.bin" "$tmp/one.bin" >/dev/null ||
    die "appending the backup key's signature failed"

# once per key: a block that verifies with the given key (exit 0), never "any key passes"
for name in project backup; do
    "$py" -m espsecure verify-signature --version 2 --keyfile "$tmp/$name.pub.pem" "$tmp/signed.bin" >/dev/null 2>&1 ||
        die "the signed file has no block that verifies with the $name key"
done
python3 -I "$HERE/manifest.py" check-locked "$tmp/signed.bin" \
    --project-key "$project_pub" --backup-key "$backup_pub" >&2 || die "manifest.py check-locked refuses the result"

for name in project backup; do
    "$py" -m espsecure digest-sbv2-public-key --keyfile "$tmp/$name.pub.pem" --output "$tmp/$name.digest" >/dev/null 2>&1 ||
        die "the $name key's digest could not be made"
done
mkdir -p "$out"
{
    echo "commit: $(git -C "$ROOT" rev-parse HEAD)"
    echo "idf: $(idf_version)"
    echo "profile: $PROFILE (cargo +esp fw-locked --locked)"
    echo "sdkconfig.locked sha256: $(sha256sum "$ROOT/sdkconfig.locked" | cut -d' ' -f1)"
    echo "sdkconfig.defaults sha256: $(sha256sum "$ROOT/sdkconfig.defaults" | cut -d' ' -f1)"
    echo "unsigned: $(file_size "$bootloader") B, sha256 $(sha256sum "$bootloader" | cut -d' ' -f1)"
    echo "signed: $(file_size "$tmp/signed.bin") B, sha256 $(sha256sum "$tmp/signed.bin" | cut -d' ' -f1)"
    echo "project key digest: $(od -An -v -tx1 "$tmp/project.digest" | tr -d ' \n')"
    echo "backup key digest: $(od -An -v -tx1 "$tmp/backup.digest" | tr -d ' \n')"
} >"$tmp/SOURCE.txt"
cp "$tmp/signed.bin" "$out/bootloader.bin"
cp "$tmp/SOURCE.txt" "$out/SOURCE.txt"
echo "wrote $out/bootloader.bin ($(file_size "$out/bootloader.bin") B, project and backup block) and SOURCE.txt"
