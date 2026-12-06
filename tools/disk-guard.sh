#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Keeps the laptop's disk from filling up under the agents: a full disk stops every running session, overnight batches included.
#
#   tools/disk-guard.sh [--do]       the periodic run. Always: drops scratch entries older than 24 h. Below 100 GiB free: drops the
#                                    build cache (`target/`) of idle worktrees, the oldest first, until 100 GiB are free; below
#                                    40 GiB after that: gives up the ballast file and sends a desktop notification. Without --do
#                                    it only reports what it would remove.
#   tools/disk-guard.sh --ensure GB  makes GB GiB free (--do implied); exit 1 when it cannot. tools/worktree.sh and the
#                                    coordinator call it before they start work.
#   tools/disk-guard.sh --status     free space, ballast, timer
#   tools/disk-guard.sh --install    the systemd user timer (every 10 minutes, runs the main checkout's copy with --do);
#   tools/disk-guard.sh --uninstall
#   tools/disk-guard.sh --selftest   a throwaway repository: what is swept, what is kept
#
# A worktree's `target/` is dropped when: its newest file and its HEAD (checkout, commit) are older than 3 h, no process has its
# working directory in the worktree, and it is not the main checkout or the shared check tree (`<main checkout>-check`). Trees
# with uncommitted changes come last. Source files are never touched and the branches stay: the next build starts cold. On btrfs
# a worktree's `target/` is mostly reflinks of the check tree's, so only the part it no longer shares comes back as free space;
# the loop therefore asks `df` after every removal instead of adding up sizes.
# The scratch folder (/tmp/opencode, a tmpfs: it costs memory) loses every entry whose newest file is older than 24 h and that
# no process uses; inside a folder over 1 GiB that is itself recent, the same test runs on its entries.
# The ballast is a 10 GiB preallocated file in ~/.cache/nota-disk-guard, made when plenty is free and given up first when the
# disk gets tight, so a session that is mid-write has room until the sweep has caught up.
#
# Knobs (environment): NOTA_GUARD_LOW_GB (100), NOTA_GUARD_WARN_GB (40), NOTA_GUARD_IDLE_H (3), NOTA_GUARD_SCRATCH_H (24),
# NOTA_GUARD_SCRATCH (/tmp/opencode), NOTA_GUARD_BALLAST_MB (10240), NOTA_GUARD_PATH (the file system to watch, $HOME),
# NOTA_GUARD_REPO (the repository whose worktrees are swept, default the current directory), NOTA_GUARD_STATE,
# NOTA_GUARD_NOTIFY=0 (no notification). The selftest also uses NOTA_GUARD_FREE_GB (a fixed reading in place of `df`) and
# NOTA_GUARD_RECURSE_KB.
set -uo pipefail

self=$(readlink -f "${BASH_SOURCE[0]}")

die() { echo "disk-guard.sh: $*" >&2; exit 2; }

low=${NOTA_GUARD_LOW_GB:-100}
warn=${NOTA_GUARD_WARN_GB:-40}
idle_h=${NOTA_GUARD_IDLE_H:-3}
scratch_h=${NOTA_GUARD_SCRATCH_H:-24}
scratch=${NOTA_GUARD_SCRATCH:-/tmp/opencode}
ballast_mb=${NOTA_GUARD_BALLAST_MB:-10240}
recurse_kb=${NOTA_GUARD_RECURSE_KB:-1048576}
watch=${NOTA_GUARD_PATH:-$HOME}
state=${NOTA_GUARD_STATE:-$HOME/.cache/nota-disk-guard}
ballast=$state/ballast

free_gb() {
    if [ -n "${NOTA_GUARD_FREE_GB:-}" ]; then
        echo "$NOTA_GUARD_FREE_GB"
    else
        df --output=avail -B1G "$watch" | awk 'NR==2 { gsub(/G/, "", $1); print $1 + 0 }'
    fi
}

# newest <path> [find options]: the newest modification time (epoch seconds) of the path and what is under it.
newest() { find "$@" -printf '%T@\n' 2>/dev/null | awk 'BEGIN { m = 0 } $1 > m { m = $1 } END { printf "%d\n", m }'; }

# The working directories of every process the user can see; callers add open files where they need them.
cwds() { local p; for p in /proc/[0-9]*/cwd; do readlink "$p" 2>/dev/null; done; }

# in_use <list> <path>: a line of the list is the path or inside it.
in_use() {
    printf '%s\n' "$1" | awk -v p="$2" 'index($0, p) == 1 && (length($0) == length(p) || substr($0, length(p) + 1, 1) == "/") { f = 1 } END { exit !f }'
}

gib() { awk -v k="$1" 'BEGIN { printf "%.1f GiB", k / 1048576 }'; }

main_checkout() {
    local common
    common=$(git -C "${NOTA_GUARD_REPO:-.}" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || return 1
    [ "$(basename "$common")" = .git ] && [ -d "$common" ] || return 1
    dirname "$common"
}

sweep_entry() { # sweep_entry <path> <may-descend>; reads cut, used, do_, removed_kb, removed_n from scratch_sweep
    local e=$1 kb c
    if [ "$(newest "$e")" -lt "$cut" ]; then
        if in_use "$used" "$e"; then echo "scratch: $e kept (in use)"; return; fi
        kb=$(du -sk "$e" 2>/dev/null | cut -f1)
        removed_kb=$((removed_kb + ${kb:-0}))
        removed_n=$((removed_n + 1))
        [ -z "$do_" ] || rm -rf -- "$e"
    elif [ "$2" = 1 ] && [ -d "$e" ] && [ ! -L "$e" ]; then
        kb=$(du -sk "$e" 2>/dev/null | cut -f1)
        [ "${kb:-0}" -ge "$recurse_kb" ] || return 0
        for c in "$e"/* "$e"/.[!.]*; do
            { [ -e "$c" ] || [ -L "$c" ]; } && sweep_entry "$c" 0
        done
    fi
}

scratch_sweep() { # scratch_sweep <do|"">
    local do_=$1 cut used e removed_kb=0 removed_n=0
    [ -d "$scratch" ] || return 0
    cut=$(($(date +%s) - scratch_h * 3600))
    used="$(cwds)"$'\n'"$(lsof -w -F n +D "$scratch" 2>/dev/null | sed -n 's/^n//p')"
    for e in "$scratch"/* "$scratch"/.[!.]*; do
        { [ -e "$e" ] || [ -L "$e" ]; } && sweep_entry "$e" 1
    done
    echo "scratch: $removed_n entries older than $scratch_h h $([ -n "$do_" ] && echo removed || echo "would go") ($(gib "$removed_kb"))"
}

sweep_worktrees() { # sweep_worktrees <goal-gb> <do|"">
    local goal=$1 do_=$2 main wt gd t m f dirty now cut used d age_h
    main=$(main_checkout) || { echo "worktrees: not inside the repository (set NOTA_GUARD_REPO), skipped"; return 0; }
    now=$(date +%s)
    cut=$((now - idle_h * 3600))
    used=$(cwds)
    local cands=()
    while IFS= read -r wt; do
        case "$wt" in "$main" | "$main-check") continue ;; esac
        [ -d "$wt/target" ] || continue
        gd=$(git -C "$wt" rev-parse --absolute-git-dir 2>/dev/null) || continue
        t=$(newest "$wt/target" -maxdepth 3)
        for f in HEAD logs/HEAD; do
            m=$(stat -c %Y "$gd/$f" 2>/dev/null || echo 0)
            [ "$m" -le "$t" ] || t=$m
        done
        dirty=0
        [ -z "$(git --no-optional-locks -C "$wt" status --porcelain 2>/dev/null)" ] || dirty=1
        cands+=("$dirty $t $wt")
    done < <(git -C "$main" worktree list --porcelain | awk '/^worktree /{ sub(/^worktree /, ""); print }')
    [ "${#cands[@]}" -gt 0 ] || { echo "worktrees: no worktree has a target/"; return 0; }
    while read -r d t wt; do
        age_h=$(((now - t) / 3600))
        if in_use "$used" "$wt"; then echo "worktrees: $wt kept (a process works there)"; continue; fi
        if [ "$t" -gt "$cut" ]; then echo "worktrees: $wt kept (active $age_h h ago)"; continue; fi
        if [ -z "$do_" ]; then echo "worktrees: $wt: would remove target/ (idle $age_h h$([ "$d" = 1 ] && echo ", uncommitted changes"))"; continue; fi
        if [ "$(free_gb)" -ge "$goal" ]; then echo "worktrees: $(free_gb) GiB free, enough"; break; fi
        rm -rf -- "$wt/target" && sync -f "$watch"
        echo "worktrees: $wt: target/ removed (idle $age_h h$([ "$d" = 1 ] && echo ", uncommitted changes")), $(free_gb) GiB free"
    done < <(printf '%s\n' "${cands[@]}" | sort -k1,1n -k2,2n)
}

ballast_ensure() {
    [ ! -e "$ballast" ] || return 0
    [ "$(free_gb)" -ge $((low + ballast_mb / 1024)) ] || return 0
    mkdir -p "$state" && fallocate -l "${ballast_mb}M" "$ballast" 2>/dev/null && echo "ballast: ${ballast_mb} MiB reserved"
}

ballast_release() {
    [ -e "$ballast" ] || return 0
    rm -f "$ballast" && sync -f "$watch" && echo "ballast: given up, $(free_gb) GiB free"
}

notify() { # notify <text>: at most one an hour
    [ "${NOTA_GUARD_NOTIFY:-1}" = 0 ] && return 0
    command -v notify-send > /dev/null || return 0
    local stamp=$state/notified
    mkdir -p "$state"
    [ -z "$(find "$stamp" -mmin -60 2>/dev/null)" ] || return 0
    : > "$stamp"
    DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/bus} \
        notify-send -u critical "Disk almost full" "$1" || true
}

run() { # run <do|"">
    local do_=$1 f
    scratch_sweep "$do_"
    f=$(free_gb)
    if [ "$f" -ge "$low" ]; then
        echo "ok: $f GiB free (sweeps start below $low)"
        [ -z "$do_" ] || ballast_ensure
        return 0
    fi
    echo "low: $f GiB free (limit $low)"
    sweep_worktrees "$low" "$do_"
    [ -n "$do_" ] || return 0
    f=$(free_gb)
    if [ "$f" -lt "$warn" ]; then
        ballast_release
        f=$(free_gb)
        notify "Only $f GiB free after the sweep: agents will stop soon. Remove worktrees or old files."
        echo "critical: $f GiB free after the sweep (warning limit $warn)"
        return 1
    fi
}

ensure() { # ensure <goal-gb>
    local goal=$1 f
    scratch_sweep do
    f=$(free_gb)
    if [ "$f" -lt "$goal" ]; then
        echo "need $goal GiB, $f free"
        sweep_worktrees "$goal" do
        [ "$(free_gb)" -ge "$goal" ] || ballast_release
    fi
    f=$(free_gb)
    if [ "$f" -ge "$goal" ]; then echo "ok: $f GiB free"; return 0; fi
    echo "not enough room: $f GiB free, $goal needed"
    return 1
}

status() {
    echo "free: $(free_gb) GiB on $watch (sweep below $low, warning below $warn)"
    if [ -e "$ballast" ]; then echo "ballast: $(du -h "$ballast" | cut -f1) in $state"; else echo "ballast: none"; fi
    systemctl --user list-timers nota-disk-guard.timer --no-pager 2> /dev/null | sed -n '1,2p'
}

install_timer() {
    local main dir
    main=$(main_checkout) || die "not inside the repository"
    [ -x "$main/tools/disk-guard.sh" ] || die "$main/tools/disk-guard.sh is not there yet: merge the branch into main first"
    dir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    mkdir -p "$dir"
    cat > "$dir/nota-disk-guard.service" <<EOF
[Unit]
Description=Free the disk space idle agent worktrees take

[Service]
Type=oneshot
WorkingDirectory=$main
ExecStart=$main/tools/disk-guard.sh --do
Nice=10
IOSchedulingClass=idle
EOF
    cat > "$dir/nota-disk-guard.timer" <<EOF
[Unit]
Description=Free the disk space idle agent worktrees take, every 10 minutes

[Timer]
OnBootSec=3min
OnUnitActiveSec=10min

[Install]
WantedBy=timers.target
EOF
    systemctl --user daemon-reload && systemctl --user enable --now nota-disk-guard.timer
}

uninstall_timer() {
    local dir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    systemctl --user disable --now nota-disk-guard.timer 2> /dev/null
    rm -f "$dir/nota-disk-guard.service" "$dir/nota-disk-guard.timer"
    systemctl --user daemon-reload
}

selftest() {
    local base root fails=0 out rc pidb pids n
    ok() { echo "  ok   $*"; }
    bad() { echo "  FAIL $*"; fails=$((fails + 1)); }
    base=$(mktemp -d "${TMPDIR:-/tmp}/disk-guard-test.XXXXXX") || die "no temp directory"
    root=$base/repo
    export NOTA_GUARD_STATE=$base/state NOTA_GUARD_SCRATCH=$base/scratch NOTA_GUARD_PATH=$base NOTA_GUARD_REPO=$root \
        NOTA_GUARD_NOTIFY=0 NOTA_GUARD_BALLAST_MB=1 NOTA_GUARD_RECURSE_KB=1 NOTA_GUARD_LOW_GB=100 NOTA_GUARD_WARN_GB=40
    old() { find "$1" -exec touch -d '2 days ago' {} +; }
    mktarget() { mkdir -p "$1/target/debug" && echo x > "$1/target/debug/f"; }
    age_tree() { # age_tree <worktree>: its target and its HEAD, as an abandoned session leaves them
        local gd
        gd=$(git -C "$1" rev-parse --absolute-git-dir)
        old "$1/target"
        touch -d '2 days ago' "$gd/HEAD" "$gd/logs/HEAD"
    }
    git init -q -b main "$root" && echo target/ > "$root/.gitignore" && git -C "$root" add .gitignore \
        && git -C "$root" -c user.name=t -c user.email=t@t commit -q -m init
    for n in idle fresh dirty busy; do
        git -C "$root" worktree add -q -b "t-$n" "$base/wt-$n" main && mktarget "$base/wt-$n"
    done
    git -C "$root" worktree add -q --detach "$base/repo-check" main && mktarget "$base/repo-check"
    mktarget "$root"
    for n in idle dirty busy; do age_tree "$base/wt-$n"; done
    age_tree "$base/repo-check"; age_tree "$root"
    echo y > "$base/wt-dirty/new.txt"
    (cd "$base/wt-busy" && exec sleep 600) & pidb=$!
    mkdir -p "$base/scratch/old" "$base/scratch/new" "$base/scratch/big/a_old" "$base/scratch/big/b_new" "$base/scratch/busy-old"
    for n in old new big/a_old big/b_new busy-old; do echo x > "$base/scratch/$n/f"; done
    old "$base/scratch/old"; old "$base/scratch/big/a_old"; old "$base/scratch/busy-old"
    (cd "$base/scratch/busy-old" && exec sleep 600) & pids=$!
    sleep 0.3

    # 1. Report only: nothing changes.
    out=$(NOTA_GUARD_FREE_GB=0 "$self" 2>&1); rc=$?
    [ "$rc" -eq 0 ] && ok "report: exit 0" || bad "report: exit $rc"
    grep -q "wt-idle: would remove" <<<"$out" && grep -q "wt-dirty: would remove target/ (idle [0-9]* h, uncommitted" <<<"$out" \
        && ok "report: lists the idle and the dirty worktree" || bad "report: idle/dirty (out: $out)"
    grep -q "wt-fresh kept (active" <<<"$out" && grep -q "wt-busy kept (a process" <<<"$out" \
        && ok "report: keeps the fresh and the busy worktree" || bad "report: fresh/busy"
    grep -q "repo-check" <<<"$out" && bad "report: mentions the check tree" || ok "report: never offers the check tree"
    grep -q "worktrees: $root" <<<"$out" && bad "report: offers the main checkout" || ok "report: never offers the main checkout"
    [ -d "$base/wt-idle/target" ] && [ -d "$base/scratch/old" ] && ok "report: removed nothing" || bad "report: removed something"

    # 2. --do with the disk never getting enough: every idle target goes, the clean tree before the dirty one.
    out=$(NOTA_GUARD_FREE_GB=0 "$self" --do 2>&1); rc=$?
    [ "$rc" -eq 1 ] && ok "--do below the warning limit: exit 1" || bad "--do critical: exit $rc"
    [ ! -e "$base/wt-idle/target" ] && [ ! -e "$base/wt-dirty/target" ] && ok "--do: idle and dirty targets removed" || bad "--do: targets"
    [ -d "$base/wt-fresh/target" ] && [ -d "$base/wt-busy/target" ] && [ -d "$base/repo-check/target" ] && [ -d "$root/target" ] \
        && ok "--do: fresh, busy, check tree and main checkout kept" || bad "--do: removed something it must keep"
    [ "$(grep -n 'wt-idle: target/ removed' <<<"$out" | cut -d: -f1)" -lt "$(grep -n 'wt-dirty: target/ removed' <<<"$out" | cut -d: -f1)" ] \
        && ok "--do: the clean tree goes first" || bad "--do: order"
    [ -d "$base/wt-dirty" ] && [ -f "$base/wt-dirty/new.txt" ] && [ -n "$(git -C "$root" branch --list t-idle)" ] \
        && ok "--do: sources and branches stay" || bad "--do: touched sources or branches"
    [ ! -e "$base/scratch/old" ] && [ -d "$base/scratch/new" ] && ok "scratch: old entry gone, new one kept" || bad "scratch: old/new"
    [ ! -e "$base/scratch/big/a_old" ] && [ -d "$base/scratch/big/b_new" ] && ok "scratch: old entry inside a recent folder gone" || bad "scratch: descend"
    [ -d "$base/scratch/busy-old" ] && grep -q "busy-old kept (in use)" <<<"$out" && ok "scratch: old entry a process works in kept" || bad "scratch: busy"

    # 3. Plenty free: nothing swept, the ballast is made; tight again: it is given up.
    mktarget "$base/wt-idle"; age_tree "$base/wt-idle"
    out=$(NOTA_GUARD_FREE_GB=999999 "$self" --do 2>&1); rc=$?
    [ "$rc" -eq 0 ] && [ -d "$base/wt-idle/target" ] && ok "plenty free: no worktree touched" || bad "plenty free (exit $rc: $out)"
    [ -e "$base/state/ballast" ] && ok "plenty free: ballast reserved" || bad "plenty free: no ballast"
    out=$(NOTA_GUARD_FREE_GB=0 "$self" --do 2>&1)
    [ ! -e "$base/state/ballast" ] && ok "critical: ballast given up" || bad "critical: ballast still there"

    # 4. --ensure.
    NOTA_GUARD_FREE_GB=999999 "$self" --ensure 80 > /dev/null 2>&1 && ok "--ensure: enough room, exit 0" || bad "--ensure with room"
    out=$(NOTA_GUARD_FREE_GB=0 "$self" --ensure 80 2>&1); rc=$?
    [ "$rc" -eq 1 ] && grep -q "not enough room" <<<"$out" && ok "--ensure: no room, exit 1" || bad "--ensure without room (exit $rc: $out)"

    kill "$pidb" "$pids" 2> /dev/null; wait 2> /dev/null
    rm -rf "$base"
    if [ "$fails" -eq 0 ]; then echo "disk-guard selftest: all passed"; else echo "disk-guard selftest: $fails failed"; return 1; fi
}

lock() { # lock <flock options>: one guard at a time
    mkdir -p "$state"
    exec 9> "$state/lock"
    flock "$@" 9
}

case "${1:-}" in
    "") lock -n || { echo "another disk-guard run is active"; exit 0; }; run "" ;;
    --do) lock -n || { echo "another disk-guard run is active"; exit 0; }; run do ;;
    --ensure)
        [ "${NOTA_GUARD_SKIP:-}" != 1 ] || exit 0
        case "${2:-}" in "" | *[!0-9]*) die "--ensure needs a number of GiB" ;; esac
        lock -w 600 || die "another disk-guard run did not finish in 10 minutes"
        ensure "$2"
        ;;
    --status) status ;;
    --install) install_timer ;;
    --uninstall) uninstall_timer ;;
    --selftest) selftest ;;
    *) die "usage: tools/disk-guard.sh [--do] | --ensure GB | --status | --install | --uninstall | --selftest" ;;
esac
