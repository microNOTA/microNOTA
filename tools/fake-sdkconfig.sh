#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# The sdkconfig overlay of `fake-service` builds.
#
#   cargo +esp fw-run --config "$(tools/fake-sdkconfig.sh)" --features fake-service,dev-prefill,trace
#   cargo +esp fw     --config "$(tools/fake-sdkconfig.sh)" --features fake-service,trace --locked
#   (fish: --config (tools/fake-sdkconfig.sh))
#   tools/fake-sdkconfig.sh [--small-tcp-windows] adds IDF's default 5 760 B TCP windows (the A/B against the 32 KiB
#   windows of sdkconfig.defaults)
#
# A `fake-service` image holds two certificate bundles: IDF's compiled-in default (about 68 KB) and the one the build
# generates (default plus the LAN fake's test CA, installed at run time by `esp_crt_bundle_set`). Together they pushed the
# image over the old 3 MiB app slot; since the one 6 MiB slot a build without the
# overlay fits (3.21 MB against 3.14 MB with it), so the overlay is kept for the smaller image only. It compiles in the
# test CA alone; the bundle installed at run time stays the full one, so nothing about verification changes. Never pass it to a release build: the release image
# keeps IDF's bundle and must not contain the test CA (`tools/check.sh --grep-image absent`).
#
# Writes target/fake/sdkconfig.fake (the CA path must be absolute, so the file is made per checkout) and prints the
# `--config` value that adds it to `sdkconfig.defaults`. The CA is NOTA_TEST_CA or tools/fakeservice/ca.local.pem,
# the file `crates/platform/build.rs` uses. Switching between a product build and a fake build in one target directory
# rebuilds ESP-IDF (about 1.5 minutes).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
ca="${NOTA_TEST_CA:-$root/tools/fakeservice/ca.local.pem}"
if [ ! -f "$ca" ]; then
    echo "no test CA at $ca: run tools/fakeservice/make_ca.sh <LAN IP> (or name a file in NOTA_TEST_CA)" >&2
    exit 2
fi
ca="$(realpath "$ca")"
case "$ca" in
    *[\"\;]* | *[[:space:]]*) echo "the CA path must not hold quotes, semicolons or spaces: $ca" >&2; exit 2 ;;
esac

out="$root/target/fake"
mkdir -p "$out"
cat >"$out/sdkconfig.fake" <<EOF
# Written by tools/fake-sdkconfig.sh: fake-service builds only.
CONFIG_MBEDTLS_CERTIFICATE_BUNDLE_DEFAULT_NONE=y
CONFIG_MBEDTLS_CUSTOM_CERTIFICATE_BUNDLE=y
CONFIG_MBEDTLS_CUSTOM_CERTIFICATE_BUNDLE_PATH="$ca"
EOF
list="sdkconfig.defaults;$out/sdkconfig.fake"
for arg in "$@"; do
    case "$arg" in
        --small-tcp-windows)
            # IDF's own defaults, for the A/B of the 32 KiB windows of sdkconfig.defaults
            printf 'CONFIG_LWIP_TCP_SND_BUF_DEFAULT=5760\nCONFIG_LWIP_TCP_WND_DEFAULT=5760\nCONFIG_LWIP_TCP_RECVMBOX_SIZE=6\n' >"$out/sdkconfig.smallwin"
            list="$list;$out/sdkconfig.smallwin"
            ;;
        *) echo "unknown option $arg (--small-tcp-windows)" >&2; exit 2 ;;
    esac
done
printf 'env.ESP_IDF_SDKCONFIG_DEFAULTS="%s"\n' "$list"
