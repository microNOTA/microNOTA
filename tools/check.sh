#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# The full check set of AGENTS.md §4, in four parallel lanes, with slim output and a record of the trees that passed.
#
#   tools/check.sh                 every step; the no-placeholders tests only for the files that hold the feature
#   tools/check.sh --full          ... and the whole no-placeholders test suite instead (a wave's tip, a sign-off)
#   tools/check.sh --at <rev>      the checks of <rev> (a branch or commit, committed work only) in the shared check
#                                  tree <main checkout>-check, whose build cache stays warm; made on first use, one run
#                                  at a time (a second waits); the options after it are handed on
#   tools/check.sh --host          host steps only (fmt, clippy, fonts, ast-grep, tests)
#   tools/check.sh --esp           ESP steps only (firmware builds and ESP lints; CI's firmware job)
#   tools/check.sh --force         run even when the tree passed before
#   tools/check.sh --serial        one step at a time, in the order of --list
#   tools/check.sh --keep-going    run every step even after a failure
#   tools/check.sh --list          print the steps and exit
#   tools/check.sh --grep-image present|absent|fake|field|fieldnc
#                                  the release grep on the last release build (a step of its own);
#                                  `fake` is the control for the test CA word: run it on a `fake-service` build;
#                                  `field` is the control for the field log's, the poll's and the content's words: run it on the
#                                  field-test image with content (`cargo +esp fw-field --features fieldlog-content`);
#                                  `fieldnc` finds none of the content's words in the plain field-test image (`cargo +esp
#                                  fw-field`); `field` and `fieldnc` read release-fld/ unless NOTA_IMAGE_PROFILE says
#                                  otherwise; `absent` also finds no poll or content word and no trace of the old name;
#                                  (NOTA_IMAGE_BIN=updater greps B's ELF instead of A's)
#   tools/check.sh --sdkconfig-tls the TLS lines of the generated sdkconfig (a step of its own)
#   tools/check.sh --audit         the advisory check (the `audit` step, run by every host run, also when the
#                                  host part is skipped: a new advisory changes no tree): `cargo audit` of Cargo.lock against the
#                                  database already on disk, never a fetch and never the yanked look (no network in the gate); a
#                                  vulnerability fails, an unmaintained or unsound crate is listed and passes; no `cargo-audit`,
#                                  no database or one older than a day (NOTA_AUDIT_MAX_AGE, seconds) is a WARN with its age
#   tools/check.sh --audit-update  fetch the database (by hand, not in the gate; skipped when it is under a day old, --force
#                                  fetches anyway); NOTA_AUDIT_DB names another database directory (default ~/.cargo/advisory-db)
#   tools/check.sh --run-tests …   the host tests with the given cargo selection (a step of its own)
#   (the host lane also has `test-fieldlog`: clippy and tests of nota-core, nota-ui, nota-sim and nota-ui-snapshots (its `field_*` goldens) with the feature `fieldlog`,
#   and `test-fieldlog-content`: clippy and tests of nota-core and nota-sim with `fieldlog-content`, the sweep's other way)
#   (the host lane also has `licences`: tools/release/licences.py, offline: every licence of the image's crates, the IDF components
#   and ESP-IDF's prebuilt libraries is known and on the allow-list, and the notices file is written to target/check/THIRD-PARTY.md)
#   (a fifth lane, `esp-fld`: the plain field-test image `cargo +esp fw-field` and its `fieldnc` grep)
#   (the esp lane builds B, the updater, right after A: `cargo +esp fw-updater`, so `size` measures it beside A against
#   its limit; `descriptor-updater` checks B's descriptor, `image-grep-updater` runs `absent` on B's ELF,
#   `symbols-updater` asks `nm` that B links no Wi-Fi, audio, web or USB symbol)
#   (the esp lanes also have `size` and `size-np`: tools/size/report.py after each release build; it fails
#   only for an A image over its limit (6.5 MiB) or a B over its limit (896 KiB), padded as secure boot needs, a WARN does not; records in <git common dir>/check-sizes/, see tools/size/README.md;
#   and `sdkconfig-applied` and `sdkconfig-applied-np`: tools/sdkconfig/applied.py after the same builds, every
#   line of sdkconfig.defaults and of the overlays the build loaded against that build's generated sdkconfig)
#   tools/check.sh --py            the Python tests of tools/ (the `py` step; CI's host job runs it too): every
#                                  tools/*/tests/test_*.py found, by stdlib unittest, then tools/disk-guard.sh --selftest and,
#                                  where they exist, tools/worktree.sh --selftest and .githooks/test-pre-push.sh
#   (the quick lane also has `guard`: tools/guard/guard.py, process references in the public paths; the paths in
#   tools/guard/enforce.txt fail, the others only print a count, see tools/guard/README.md)
#   (the quick lane also has `shots`: tools/docs/shots.py --check, the docs' screenshots in docs/images/ are the listed goldens at 2x;
#   and `links`: tools/docs/links.py, every link of the public Markdown files resolves, offline; it runs even when only .md files changed)
#
# Lanes: the quick steps (fmt, fonts, ast-grep); the host cargo steps (target/debug); the ESP steps, the release build
# first (target/release, target/xtensa-*/release), then the ESP lints, which share target/debug and wait for cargo's
# lock; the release build without placeholders (profile release-np, its own output directories). A lane stops at its
# first failure. Each step's full output goes to target/check/<nn>-<step>.log; the console gets one line per
# step as it ends and, for a failed step, the last 40 lines of its log cut to 200 columns. Exit status 1 when a step failed.
#
# Record: a part that passed (host, host-full, esp) is written with its commit and tree to
# <git common dir>/check-passed, shared by every worktree. A part is skipped when its tree passed before, or when the
# files changed since a passed commit are only ones no check reads: *.md, .opencode/, .github/, LICENSE. A .md or
# .opencode/ file that a test under crates/*/tests/ names (by its path in quotes) reruns only those tests; one named
# anywhere else reruns all.
# A worktree with uncommitted changes is neither skipped nor recorded. A tools/**/*.py (or any other non-.md) file is
# `code` to the record, so a change to a tool's script or test always reruns the part (`py` is a step of the host parts).
set -uo pipefail

cd "$(dirname "$0")/.." || exit 2

host_only=false
esp_only=false
keep_going=false
list=false
full=false
force=false
serial=false
grep_mode=""
sdkconfig_tls=false
audit_mode=""
run_tests_mode=false
py_mode=false
at=""
pass=()
while [ $# -gt 0 ]; do
    case "$1" in
        --run-tests) shift; run_tests_mode=true; break ;;
        --py) py_mode=true ;;
        --at) at="${2:?--at needs a branch or commit}"; shift 2; continue ;;
        --grep-image) grep_mode="${2:?--grep-image needs present or absent}"; pass+=("$1" "$2"); shift 2; continue ;;
        --sdkconfig-tls) sdkconfig_tls=true ;;
        --audit) audit_mode=check ;;
        --audit-update) audit_mode=update ;;
        --host) host_only=true ;;
        --esp) esp_only=true ;;
        --full) full=true ;;
        --force) force=true ;;
        --serial) serial=true ;;
        --keep-going) keep_going=true ;;
        --list) list=true ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    pass+=("$1")
    shift
done

git_common=$(cd "$(git rev-parse --git-common-dir)" && pwd)
main_checkout=$(dirname "$git_common")
check_tree=${NOTA_CHECK_TREE:-$main_checkout-check}

# --at: check out <rev> in the shared check tree and run that commit's own check.sh there. The tree's path never changes,
# so its target/ stays warm, the ESP one too (esp-idf-sys keeps absolute paths: a copied ESP target does not build).
run_at() {
    local rev=$1 sha
    shift
    sha=$(git rev-parse --verify --quiet "$rev^{commit}") || { echo "no commit $rev" >&2; return 2; }
    exec 9>"$git_common/check-tree.lock"
    flock -n 9 || { echo "waiting for another check run in $check_tree"; flock 9; }
    if [ ! -e "$check_tree/.git" ]; then
        git worktree add --detach "$check_tree" "$sha" >/dev/null 2>&1 || { echo "cannot add $check_tree" >&2; return 2; }
        echo "made the check tree $check_tree"
    fi
    # Never the developer's *.local.* files (Wi-Fi and key pre-fill): the ESP lint makes its own throwaway test CA.
    if [ ! -d "$check_tree/.embuild" ] && [ -d "$main_checkout/.embuild" ]; then
        cp -a --reflink=auto "$main_checkout/.embuild" "$check_tree/" || return 2
    fi
    if [ ! -d "$check_tree/target/debug" ] && [ -d "$main_checkout/target/debug" ]; then
        mkdir -p "$check_tree/target" && cp -a --reflink=auto "$main_checkout/target/debug" "$check_tree/target/" || return 2
    fi
    if [ -n "$(git -C "$check_tree" status --porcelain)" ]; then
        echo "$check_tree has local changes; nobody edits there: git -C $check_tree reset --hard" >&2
        return 2
    fi
    git -C "$check_tree" checkout -q --detach "$sha" || return 2
    echo "checking $rev ($(git rev-parse --short "$sha")) in $check_tree"
    "$check_tree/tools/check.sh" "$@"
}
if [ -n "$at" ]; then run_at "$at" "${pass[@]}"; exit $?; fi

# The host tests. nextest runs the test binaries side by side (cargo test runs them one after another), except the
# binaries whose tests share one costly result through a OnceLock: nextest's process per test would build it once per
# test, so those run under cargo test at the same time. Without cargo-nextest everything runs under cargo test.
shared_bins=(app_map)
run_tests() {
    if ! command -v cargo-nextest >/dev/null || [ -n "${NOTA_NO_NEXTEST:-}" ]; then
        cargo test --locked "$@"
        return
    fi
    # base: packages and features; rest: target filters for nextest; shared: the shared binaries asked for
    local base=() rest=() shared=() b sel=false sim=false pkgs=false filter="" out status=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --test)
                for b in "${shared_bins[@]}"; do
                    if [ "$2" = "$b" ]; then sel=true; shared+=(--test "$2"); shift 2; continue 2; fi
                done
                sel=true; rest+=("$1" "$2"); shift 2; continue
                ;;
            --lib | --tests | --bins) sel=true; rest+=("$1") ;;
            -p) pkgs=true; [ "$2" = nota-sim ] && sim=true; base+=("$1" "$2"); shift 2; continue ;;
            *) base+=("$1") ;;
        esac
        shift
    done
    $pkgs || sim=true
    if ! $sel; then
        # the whole suite: its shared binaries go to cargo test, nextest runs everything else
        $sim && for b in "${shared_bins[@]}"; do shared+=(--test "$b"); filter+="${filter:+ | }binary($b)"; done
        cargo test --locked --no-run "${base[@]}" || return
    else
        cargo test --locked --no-run "${base[@]}" "${rest[@]}" "${shared[@]}" || return
    fi
    if [ ${#shared[@]} -gt 0 ]; then
        out=$(mktemp)
        cargo test --locked "${base[@]}" "${shared[@]}" >"$out" 2>&1 &
    fi
    if ! $sel && [ -n "$filter" ]; then
        cargo nextest run --locked --no-tests=warn "${base[@]}" -E "not ($filter)" || status=$?
    elif ! $sel || [ ${#rest[@]} -gt 0 ]; then
        cargo nextest run --locked --no-tests=warn "${base[@]}" "${rest[@]}" || status=$?
    fi
    if [ ${#shared[@]} -gt 0 ]; then
        wait $! || status=1
        cat "$out"
        rm -f "$out"
    fi
    [ "$status" -eq 0 ] || return "$status"
    $sel && return 0
    cargo test --locked --doc "${base[@]}"
}
if $run_tests_mode; then run_tests "$@"; exit $?; fi

# The Python tests of tools/: a later tool joins by putting a tests/test_*.py next to its
# script, nothing here changes. `-I` keeps the working directory and the user's site out of sys.path, as the tests' docstrings say.
py_tests() {
    local d status=0
    while read -r d; do
        echo "== unittest $d"
        python3 -I -m unittest discover -s "$d" -p 'test_*.py' || status=1
    done < <(find tools -path 'tools/*/tests/test_*.py' -printf '%h\n' | sort -u)
    local script
    for script in tools/worktree.sh tools/disk-guard.sh; do
        [ -f "$script" ] || continue
        echo "== $script --selftest"
        "$script" --selftest || status=1
    done
    if [ -f .githooks/test-pre-push.sh ]; then
        echo "== .githooks/test-pre-push.sh"
        .githooks/test-pre-push.sh || status=1
    fi
    return "$status"
}
if $py_mode; then py_tests; exit $?; fi

# The release grep: the markers `TODO` and `NOT YET`, searched in the last release ELF. `present`
# runs after the default build and proves the grep can see every word (a control); `absent` runs after the build without
# `placeholders` and must find none. `absent` also looks for the 8 sample memo titles of crates/core/src/sample.rs. No firmware code reads the sample set, so the default image does not hold them and they have no
# control (`present` only checks that sample.rs still has titles to look for). It also looks for the subject of the LAN fake's test CA: a release image never trusts it. That word is not
# in the default build, so `present` leaves it out; `fake` is its control, run once on a `fake-service` build.
test_ca_subject="microNOTA fake service test CA"
# The field log is a debug-class build: a product image must hold none of these words
# (`absent` looks for them too); `field` is their control, run once on a `fieldlog` build.
field_words=("CRUMBS|" "CRASH|boot=" "fl_ram" "alert_dismissed" "ev_agenda_loaded")
# The field-test build's poll and timer wake exist only in that build: the `esp_timer` name of the
# poll, the `uncov` word of the timer line, the `,mhz=` key of the poll line (measured on the ELFs: `k=poll` and `drift=`
# do not work, rustc splits the key from its kind and merges `drift` into other literals; the symbol check for
# `esp_sleep_enable_timer_wakeup` is dropped, the IDF links it into every image, 2 string hits in the product).
poll_words=("fld_poll" "uncov" ",mhz=")
# The content switch: the keys of the title and the error text, with the closing quote
# (`err=` alone is in IDF strings). Absent from the product and from the field-test image without content.
content_words=('ttl="' 'err="')
# The project's old name, in any case, is absent from the release image. It is spelled in two parts here: the guard refuses the
# word itself in a public file.
old_name="pla""to"
old_name_grep() {
    local elf=$1 n
    n=$(grep -a -o -i -E "[[:print:]]*$old_name[[:print:]]*" "$elf" | tee /dev/stderr | wc -l)
    echo "old name: $n run(s) with the old name"
    [ "$n" -eq 0 ]
}
grep_image() {
    local mode=$1 profile=${NOTA_IMAGE_PROFILE:-release} word n hits=0 missing=0
    case "$mode" in field | fieldnc) profile=${NOTA_IMAGE_PROFILE:-release-fld} ;; esac
    local elf=target/xtensa-esp32s3-espidf/$profile/${NOTA_IMAGE_BIN:-firmware}
    [ -f "$elf" ] || { echo "no $elf: build it first" >&2; return 2; }
    local words=()
    if [ "$mode" = fake ]; then
        words=("$test_ca_subject")
    elif [ "$mode" = field ]; then
        words=("${field_words[@]}" "${poll_words[@]}" "${content_words[@]}")
    elif [ "$mode" = fieldnc ]; then
        words=("${content_words[@]}")
    else
        local titles=()
        mapfile -t titles < <(sed -n 's/^ *title: "\(.*\)",$/\1/p' crates/core/src/sample.rs)
        [ "${#titles[@]}" -gt 5 ] || { echo "found only ${#titles[@]} sample titles in sample.rs" >&2; return 2; }
        words=("TODO" "NOT YET")
        [ "$mode" = absent ] && words+=("${titles[@]}" "$test_ca_subject" "${field_words[@]}" "${poll_words[@]}" "${content_words[@]}")
    fi
    for word in "${words[@]}"; do
        n=$(grep -a -o -F -- "$word" "$elf" | wc -l)
        # iCalendar's component name `VTODO` (the CalDAV conversations) holds the marker; it is not one
        [ "$word" = TODO ] && n=$((n - $(grep -a -o -F -- VTODO "$elf" | wc -l)))
        [ "$n" -gt 0 ] && hits=$((hits + 1)) || missing=$((missing + 1))
        case "$mode" in
            absent | fieldnc) [ "$n" -gt 0 ] && echo "found '$word' $n time(s)" ;;
            *) [ "$n" -eq 0 ] && echo "'$word' is not in the image: the grep cannot see it" ;;
        esac
    done
    echo "${#words[@]} words: $hits found, $missing not found ($(stat -c %s "$elf") B)"
    case "$mode" in
        present | fake | field) [ "$missing" -eq 0 ] ;;
        # The development key's digest only in a `dev-console` build; the project's and the backup's are the control
        absent) old_name_grep "$elf" && python3 -I tools/release/imagecheck.py digests "$elf" --present project backup --absent dev && [ "$hits" -eq 0 ] ;;
        fieldnc) [ "$hits" -eq 0 ] ;;
        *) echo "mode is present, absent, fake, field, fieldnc" >&2; return 2 ;;
    esac
}

# Certificate checking is never off: the generated sdkconfig of the last release build must
# not enable `CONFIG_ESP_TLS_INSECURE` or `CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY`, nor may sdkconfig.defaults, and it
# must still hold the lines that make the check meaningful (the bundle and the HTTPS client are on, and the IDF still
# knows the insecure option: an IDF that renamed it would leave the `=y` grep silently empty).
# The same names on 5.5.5 and 6.0.3. NOTA_TLS_SDKCONFIG and NOTA_TLS_DEFAULTS name other files (the tests' controls).
sdkconfig_tls_check() {
    local cfg defaults=${NOTA_TLS_DEFAULTS:-sdkconfig.defaults} bad=0 line
    cfg=${NOTA_TLS_SDKCONFIG:-$(ls -t target/xtensa-esp32s3-espidf/release/build/esp-idf-sys-*/out/sdkconfig 2>/dev/null | head -n 1)}
    [ -n "$cfg" ] && [ -f "$cfg" ] || { echo "no generated sdkconfig: build the firmware first" >&2; return 2; }
    for line in CONFIG_ESP_TLS_INSECURE CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY; do
        if grep -q "^$line=y" "$cfg" "$defaults"; then echo "$line is on"; bad=1; fi
    done
    for line in CONFIG_MBEDTLS_CERTIFICATE_BUNDLE CONFIG_ESP_HTTP_CLIENT_ENABLE_HTTPS; do
        grep -q "^$line=y" "$cfg" || { echo "$line is not on in $cfg: the check would prove nothing"; bad=1; }
    done
    grep -q "^# CONFIG_ESP_TLS_INSECURE is not set" "$cfg" ||
        { echo "CONFIG_ESP_TLS_INSECURE is unknown to the IDF of $cfg (renamed?): the check would prove nothing"; bad=1; }
    [ "$bad" -eq 0 ] && echo "TLS verification is on, no insecure option ($cfg)"
    return "$bad"
}
# The advisory check. The gate never waits for the network: it reads the database that is on disk (a
# daily `--audit-update` by hand keeps it fresh) and says how old it is. `--stale` because the age is judged here (the
# tool's own limit is 90 days of the newest advisory); `--no-yanked` because that look queries the registry.
audit_db() { echo "${NOTA_AUDIT_DB:-${CARGO_HOME:-$HOME/.cargo}/advisory-db}"; }
audit_max_age=${NOTA_AUDIT_MAX_AGE:-86400}
# Seconds since the database was fetched (empty without one).
audit_age() {
    local f
    for f in "$(audit_db)/.git/FETCH_HEAD" "$(audit_db)/.git/HEAD"; do
        [ -f "$f" ] && { echo $(($(date +%s) - $(stat -c %Y "$f"))); return; }
    done
}
age_text() {
    if [ "$1" -ge 86400 ]; then echo "$(($1 / 86400)) d"; elif [ "$1" -ge 3600 ]; then echo "$(($1 / 3600)) h"; else echo "$(($1 / 60)) min"; fi
}
audit_check() {
    local age out status=0 warnings vulns note=""
    command -v cargo-audit >/dev/null ||
        { echo "WARN  cargo-audit is not installed (cargo install cargo-audit --locked): no advisory check"; return 0; }
    age=$(audit_age)
    [ -n "$age" ] || { echo "WARN  no advisory database at $(audit_db) (tools/check.sh --audit-update): no advisory check"; return 0; }
    out=$(cargo-audit audit --no-fetch --no-yanked --stale --db "$(audit_db)" 2>&1) || status=$?
    echo "$out"
    warnings=$(grep -c '^Warning:' <<<"$out")
    vulns=$(($(grep -c '^ID:' <<<"$out") - warnings))
    [ "$status" -eq 0 ] || { echo "FAIL  cargo audit exit $status: $vulns vulnerabilities, $warnings warnings"; return "$status"; }
    [ "$age" -gt "$audit_max_age" ] && note="WARN  database $(age_text "$age") old (tools/check.sh --audit-update); "
    echo "${note}no vulnerabilities, $warnings warnings (database $(age_text "$age") old)"
}
# At most one fetch a day: a database under a day old is left alone unless --force.
audit_update() {
    local age
    command -v cargo-audit >/dev/null || { echo "cargo-audit is not installed: cargo install cargo-audit --locked" >&2; return 2; }
    age=$(audit_age)
    if [ -n "$age" ] && [ "$age" -lt "$audit_max_age" ] && ! $force; then
        echo "the database is $(age_text "$age") old: not fetched (once a day at most; --force fetches anyway)"
        return 0
    fi
    cargo-audit audit update-db --db "$(audit_db)"
}
if [ -n "$grep_mode" ]; then grep_image "$grep_mode"; exit $?; fi
if $sdkconfig_tls; then sdkconfig_tls_check; exit $?; fi
case "$audit_mode" in check) audit_check; exit $? ;; update) audit_update; exit $? ;; esac

$host_only && $esp_only && { echo "--host and --esp exclude each other" >&2; exit 2; }

# Every feature of firmware/Cargo.toml except `default` and `placeholders` (on by default): the debug
# features, so a new one is linted without touching this script (AGENTS.md §4 "ESP lint, all features").
esp_features() {
    sed -n '/^\[features\]/,/^\[/s/^\([a-z0-9-]*\) *=.*/\1/p' firmware/Cargo.toml |
        grep -vxE 'default|placeholders' | sed 's/^/firmware\//' | paste -sd, -
}

pkg_name() { sed -n 's/^name *= *"\(.*\)"/\1/p' "$1/Cargo.toml" | head -n 1; }

# The no-placeholders tests of a normal run: the test targets of the files that name the feature (a file
# in src/ is its crate's unit tests, --lib; tests/<name>.rs is --test <name>; a file deeper in tests/ is --tests), in
# one cargo selection over the four crates, so their features unify as in the full run and nothing builds twice.
np_selection() {
    local f c n
    grep -rlE --include='*.rs' 'feature *= *"placeholders"' crates/core crates/ui crates/web crates/sim |
        while read -r f; do
            c=$(echo "$f" | cut -d/ -f1-2)
            n=${f#"$c"/tests/}
            case "$f" in
                "$c"/tests/*/*) echo "--tests" ;;
                "$c"/tests/*) echo "--test ${n%.rs}" ;;
                *) echo "--lib" ;;
            esac
        done | sort -u | paste -sd' ' -
}

# --- the record of passed trees
stamps="$git_common/check-passed"
head_commit=$(git rev-parse HEAD)
head_tree=$(git rev-parse 'HEAD^{tree}')
clean=true
[ -z "$(git status --porcelain)" ] || clean=false

# What a commit's tree is to HEAD's: same, docs (only files no check reads), tests <files> (also .md files that only
# tests under crates/*/tests/ name) or code.
declare -A classified
classify() {
    local c=$1 f r tests=()
    if [ -n "${classified[$c]:-}" ]; then echo "${classified[$c]}"; return; fi
    if [ "$(git rev-parse "$c^{tree}")" = "$head_tree" ]; then classified[$c]=same; echo same; return; fi
    while read -r f; do
        case "$f" in
            .github/* | LICENSE) continue ;;
            *.md | .opencode/*) ;;
            *) classified[$c]=code; echo code; return ;;
        esac
        while read -r r; do
            case "$r" in
                "") ;;
                crates/*/tests/*.rs) tests+=("$r") ;;
                *) classified[$c]=code; echo code; return ;;
            esac
        done < <(grep -rlF --include='*.rs' "\"$f\"" crates firmware tools 2>/dev/null)
    done < <(git diff --name-only --no-renames "$c" HEAD)
    if [ ${#tests[@]} -gt 0 ]; then
        classified[$c]="tests $(printf '%s\n' "${tests[@]}" | sort -u | paste -sd' ' -)"
    else
        classified[$c]=docs
    fi
    echo "${classified[$c]}"
}

# The verdict for a part: `skip <why>`, `tests <files>` (host only) or `run`.
verdict() {
    local want=$1 c t label v best=run
    $force && { echo run; return; }
    $clean || { echo run; return; }
    [ -f "$stamps" ] || { echo run; return; }
    while read -r c t label; do
        [ "$label" = "$want" ] || { [ "$want" = host ] && [ "$label" = host-full ]; } || continue
        git cat-file -e "$c^{commit}" 2>/dev/null || continue
        v=$(classify "$c")
        case "$v" in
            same) echo "skip tree passed at ${c:0:9}"; return ;;
            docs) echo "skip only docs changed since ${c:0:9}"; return ;;
            tests*)
                if [ "$want" = host ] || [ "$want" = host-full ]; then
                    [ "$best" = run ] && best=$v
                else
                    echo "skip only docs changed since ${c:0:9}"; return
                fi
                ;;
        esac
    done < <(tail -n 40 "$stamps" | tac)
    echo "$best"
}

# One `cargo test` per crate for the test files that name a changed .md.
doc_tests_cmd() {
    local f c n cmd=""
    for f in "$@"; do
        c=$(echo "$f" | cut -d/ -f1-2)
        n=${f#"$c"/tests/}
        case "$n" in
            */*) cmd+="${cmd:+ && }cargo test --locked -p $(pkg_name "$c") --tests" ;;
            *) cmd+="${cmd:+ && }cargo test --locked -p $(pkg_name "$c") --test ${n%.rs}" ;;
        esac
    done
    echo "$cmd"
}

host_label=host
$full && host_label=host-full
parts=()
$esp_only || parts+=("$host_label")
$host_only || parts+=(esp)

esp_target=(--target xtensa-esp32s3-espidf -Zbuild-std=std,panic_abort --locked)
np_crates="-p nota-core -p nota-ui -p nota-web -p nota-sim"
fl_crates="-p nota-core -p nota-ui -p nota-sim -p nota-ui-snapshots"
flc_crates="-p nota-core -p nota-sim"
# The image without placeholders has its own profile (`release-np` in Cargo.toml, output in release-np/): in one output
# directory the two release images would replace each other and every run would link both again (57 s and 38 s of LTO,
# measured 2026-10-31); apart, both stay cached and build side by side. Not a CARGO_TARGET_DIR: esp-idf-sys takes the
# target directory's parent for the workspace and would then miss sdkconfig.defaults and fetch a second ESP-IDF.

# Steps are `<part>|<name>|<command>`, in four lanes.
lane_q=()
lane_h=()
lane_e=()
lane_n=()
lane_f=()
skipped=()
add_part() {
    local part=$1 how=$2 sel
    case "$part:$how" in
        host*:run)
            lane_q+=(
                "$part|fmt|cargo fmt --all -- --check"
                "$part|fonts|python3 tools/fontgen.py --check"
                "$part|py|tools/check.sh --py"
                "$part|guard|python3 -I tools/guard/guard.py"
                "$part|shots|python3 -I tools/docs/shots.py --check"
                "$part|ast-grep|ast-grep test --skip-snapshot-tests && ast-grep scan --error"
            )
            # The icon work is private and only in the private repository: its step runs where the folder is
            if [ -d tools/icons ]; then
                lane_q+=("$part|icons|python3 tools/icons/reduce.py --check && python3 tools/icons/test_reduce.py")
            fi
            lane_h+=(
                "$part|clippy|cargo clippy --all-targets --locked -- -D warnings"
                "$part|test|tools/check.sh --run-tests"
                "$part|licences|python3 -I tools/release/licences.py --out target/check/THIRD-PARTY.md"
            )
            if [ "$part" = host-full ]; then
                lane_h+=("$part|test-no-placeholders|tools/check.sh --run-tests $np_crates --no-default-features")
            else
                lane_h+=("$part|check-no-placeholders|cargo check $np_crates --no-default-features --all-targets --locked")
                lane_h+=("$part|test-no-placeholders|tools/check.sh --run-tests $np_crates --no-default-features $(np_selection)")
            fi
            # The feature `fieldlog` on core, ui, sim and the snapshots; its own clippy and test run
            lane_h+=("$part|test-fieldlog|cargo clippy $fl_crates --all-targets --features fieldlog --locked -- -D warnings && tools/check.sh --run-tests $fl_crates --features fieldlog")
            lane_h+=("$part|test-fieldlog-content|cargo clippy $flc_crates --all-targets --features fieldlog-content --locked -- -D warnings && tools/check.sh --run-tests $flc_crates --features fieldlog-content")
            ;;
        host*:tests*)
            # shellcheck disable=SC2086
            lane_h+=("$part|doc-tests|$(doc_tests_cmd ${how#tests })")
            ;;
        esp:run)
            lane_e+=(
                "esp|fw|cargo +esp fw --locked"
                "esp|updater|cargo +esp fw-updater --locked"
                "esp|size|python3 -I tools/size/report.py --profile release"
                "esp|descriptor|python3 -I tools/release/imagecheck.py descriptor --profile release"
                "esp|descriptor-updater|python3 -I tools/release/imagecheck.py descriptor --kind B --profile release"
                "esp|image-grep-updater|env NOTA_IMAGE_BIN=updater tools/check.sh --grep-image absent"
                "esp|symbols-updater|python3 -I tools/release/imagecheck.py symbols target/xtensa-esp32s3-espidf/release/updater --present esp_ota_mark_app_valid_cancel_rollback sdmmc_card_init --absent esp_wifi_init esp_wifi_start esp_netif_init esp_http_client_init i2s_channel_enable httpd_start mdns_init tud_task esp_codec_dev nota_web nota_audio"
                "esp|sdkconfig-applied|python3 -I tools/sdkconfig/applied.py --profile release"
                "esp|image-grep-present|tools/check.sh --grep-image present"
                "esp|sdkconfig-tls|tools/check.sh --sdkconfig-tls"
                "esp|esp-lint|cargo +esp clippy -p nota-platform -p nota-web -p firmware --features $(esp_features) --bins --lib ${esp_target[*]} -- -D warnings"
                "esp|esp-lint-no-placeholders|cargo +esp clippy -p firmware --no-default-features --bins ${esp_target[*]} -- -D warnings"
            )
            lane_n+=(
                "esp|fw-no-placeholders|cargo +esp build -p firmware --profile release-np --no-default-features ${esp_target[*]}"
                "esp|size-np|python3 -I tools/size/report.py --profile release-np"
                "esp|descriptor-np|python3 -I tools/release/imagecheck.py descriptor --profile release-np"
                "esp|sdkconfig-applied-np|python3 -I tools/sdkconfig/applied.py --profile release-np"
                "esp|image-grep-absent|env NOTA_IMAGE_PROFILE=release-np tools/check.sh --grep-image absent"
            )
            # The third image: the field-test build without content, its own profile `release-fld`
            lane_f+=(
                "esp|fw-field|cargo +esp fw-field --locked"
                "esp|image-grep-fieldnc|tools/check.sh --grep-image fieldnc"
            )
            ;;
    esac
}

for part in "${parts[@]}"; do
    if $list; then how=run; else how=$(verdict "$part"); fi
    case "$how" in
        skip*) skipped+=("$part|${how#skip }") ;;
        *) add_part "$part" "$how" ;;
    esac
done

# Outside the record of passed trees: the verdict depends on the database's day, not on the tree (label `audit` is no part)
$esp_only || lane_q+=("audit|audit|tools/check.sh --audit")
# The link check reads the Markdown files, which the record treats as docs a check never reads: it is cheap and always runs
$esp_only || lane_q+=("links|links|python3 -I tools/docs/links.py")

steps=("${lane_q[@]}" "${lane_h[@]}" "${lane_e[@]}" "${lane_n[@]}" "${lane_f[@]}")

if $list; then
    for s in "${lane_q[@]}"; do s=${s#*|}; echo "quick  ${s%%|*}: ${s#*|}"; done
    for s in "${lane_h[@]}"; do s=${s#*|}; echo "host   ${s%%|*}: ${s#*|}"; done
    for s in "${lane_e[@]}"; do s=${s#*|}; echo "esp    ${s%%|*}: ${s#*|}"; done
    for s in "${lane_n[@]}"; do s=${s#*|}; echo "esp-np ${s%%|*}: ${s#*|}"; done
    for s in "${lane_f[@]}"; do s=${s#*|}; echo "esp-fld ${s%%|*}: ${s#*|}"; done
    exit 0
fi

for s in "${skipped[@]}"; do printf 'SKIP  %-26s %4s   %s\n' "${s%%|*}" "" "${s#*|}"; done
$clean || echo "NOTE  uncommitted changes: nothing is skipped or recorded"
if [ ${#steps[@]} -eq 0 ]; then
    echo "ALL PASSED (0 steps run, ${#skipped[@]} parts skipped)"
    exit 0
fi

if [ $((${#lane_e[@]} + ${#lane_n[@]} + ${#lane_f[@]})) -gt 0 ]; then
    if [ -f "$HOME/export-esp.sh" ]; then
        # shellcheck disable=SC1091
        . "$HOME/export-esp.sh" >/dev/null
    elif ! cargo +esp --version >/dev/null 2>&1; then
        echo "no esp toolchain (~/export-esp.sh from espup); run with --host for the host steps only" >&2
        exit 2
    fi
    # The `fake-service` lint builds a test bundle and needs a test CA: without the developer's own (make_ca.sh), a
    # throwaway one is made, so the check set runs on a clean checkout, in the check tree and in CI.
    if [ -z "${NOTA_TEST_CA:-}" ] && [ ! -f tools/fakeservice/ca.local.pem ]; then
        throwaway=target/check/test-ca
        [ -f "$throwaway/ca.local.pem" ] || tools/fakeservice/make_ca.sh 127.0.0.1 "$throwaway" >/dev/null 2>&1 || exit 2
        export NOTA_TEST_CA="$PWD/$throwaway/ca.local.pem"
    fi
fi

# One line with the numbers that matter for a passed step.
summary() {
    local name=$1 log=$2
    case "$name" in
        test* | doc-tests)
            awk '/^test result:/ { p += $4; f += $6; i += $8 }
                 / Summary \[/ { for (k = 1; k <= NF; k++) { if ($(k) ~ /^passed/) p += $(k - 1); if ($(k) ~ /^skipped/) i += $(k - 1) } }
                 END { printf "%d passed, %d failed, %d ignored", p, f, i }' "$log"
            ;;
        ast-grep)
            echo "$(grep -oE '[0-9]+ passed' "$log" | head -n 1) rule tests, no findings"
            ;;
        py)
            awk '/^Ran / { n += $2 } /^selftest: all passed/ { s = ", worktree selftest" } END { printf "%d unittest tests%s", n, s }' "$log"
            ;;
        guard | shots | links | audit | image-grep* | symbols* | sdkconfig-tls | sdkconfig-applied* | size* | descriptor*)
            tail -n 1 "$log"
            ;;
        clippy | esp-lint*)
            local checked
            checked=$(grep -c '^ *Checking ' "$log")
            [ "$checked" -eq 0 ] && checked="0 (all cached)"
            echo "$checked crates checked, $(grep -c '^warning' "$log") warnings"
            ;;
        *)
            grep -E '^ *Finished ' "$log" | tail -n 1 | sed 's/^ *//'
            ;;
    esac
}

log_dir=target/check
mkdir -p "$log_dir"
rm -f "$log_dir"/*.log "$log_dir"/*.status "$log_dir"/*.tail

# Number the steps in list order; a lane gets `<nn>|<part>|<name>|<command>` entries.
n=0
for lane in lane_q lane_h lane_e lane_n lane_f; do
    declare -n entries=$lane
    for i in "${!entries[@]}"; do
        n=$((n + 1))
        entries[i]=$(printf '%02d|%s' "$n" "${entries[i]}")
    done
    unset -n entries
done

run_lane() {
    local entry num part name cmd log status start secs
    for entry in "$@"; do
        IFS='|' read -r num part name cmd <<<"$entry"
        log="$log_dir/$num-$name.log"
        start=$(date +%s)
        bash -c "$cmd" >"$log" 2>&1
        status=$?
        secs=$(($(date +%s) - start))
        echo "$status" >"$log_dir/$num-$name.status"
        if [ "$status" -eq 0 ]; then
            printf 'PASS  %-26s %4ds  %s\n' "$name" "$secs" "$(summary "$name" "$log")"
        else
            printf 'FAIL  %-26s %4ds  exit %d, log %s\n' "$name" "$secs" "$status" "$log"
            tail -n 40 "$log" | cut -c1-200 | sed 's/^/      /' >"$log_dir/$num-$name.tail"
            $keep_going || return 1
        fi
    done
}

started=$(date +%s)
if $serial; then
    run_lane "${lane_q[@]}" "${lane_h[@]}" "${lane_e[@]}" "${lane_n[@]}" "${lane_f[@]}"
else
    run_lane "${lane_q[@]}" &
    run_lane "${lane_h[@]}" &
    run_lane "${lane_e[@]}" &
    run_lane "${lane_n[@]}" &
    run_lane "${lane_f[@]}" &
    wait
fi
elapsed=$(($(date +%s) - started))

failed=()
declare -A part_ok
for part in "${parts[@]}"; do part_ok[$part]=true; done
for entry in "${lane_q[@]}" "${lane_h[@]}" "${lane_e[@]}" "${lane_n[@]}" "${lane_f[@]}"; do
    IFS='|' read -r num part name _ <<<"$entry"
    if [ "$(cat "$log_dir/$num-$name.status" 2>/dev/null)" != 0 ]; then
        part_ok[$part]=false
        if [ -f "$log_dir/$num-$name.tail" ]; then
            failed+=("$name")
            echo "--- $name"
            cat "$log_dir/$num-$name.tail"
        fi
    fi
done

if $clean; then
    for part in "${parts[@]}"; do
        ${part_ok[$part]} && echo "$head_commit $head_tree $part" >>"$stamps"
    done
fi

if [ ${#failed[@]} -gt 0 ]; then
    echo "FAILED: ${failed[*]} ($((elapsed / 60))m $((elapsed % 60))s)"
    exit 1
fi
echo "ALL PASSED (${#steps[@]} steps in $((elapsed / 60))m $((elapsed % 60))s, ${#skipped[@]} parts skipped)"
