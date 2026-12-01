#!/bin/sh
# freezer-selftest.sh — prove the iOS-style app freezer without cgroup v2, a
# Dell, or root.
#
# What it covers (the owner's requirement: background apps release RAM/CPU and
# resume instantly):
#
#   - an app that is no longer on screen (the dock or nothing took keyboard
#     focus) freezes after the idle window (`cgroup.freeze` = 1,
#     `state=frozen reason=idle` marker),
#   - a focused toplevel (`surface=yes`) never freezes the app,
#   - returning to it thaws it at once (`state=thawed reason=focus`),
#   - the focused app is never frozen, however long it idles,
#   - shell/compositor/greeter ids are refused and get no cgroup at all,
#   - manual freeze/thaw work and log `reason=manual`,
#   - `status` and `status --json` report the Activity Manager view,
#   - an unwritable cgroup is reported once and never retried per tick,
#   - the daemon stays alive through all of it (no restart loop).
#
# Fake cgroup root: AETHER_FREEZER_CGROUP_ROOT points the daemon at a temp dir,
# where `cgroup.freeze` and `cgroup.procs` are ordinary files. That is the only
# seam needed; the policy, the markers and the protocol are the shipped code.
#
# Usage: os-build/test/freezer-selftest.sh [-v]
# Exit: 0 all cases pass, 1 a case failed.

set -u

SELF_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO=$(CDPATH= cd -- "$SELF_DIR/../.." && pwd)
BIN="$REPO/target/debug/aether-freezer"

pass=0
fail=0

ok() {
    pass=$((pass + 1))
    printf 'ok %2d - %s\n' "$((pass + fail))" "$1"
}

bad() {
    fail=$((fail + 1))
    printf 'not ok %2d - %s\n' "$((pass + fail))" "$1"
    [ -n "${2:-}" ] && printf '         %s\n' "$2"
}

expect_eq() { # desc actual expected
    if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "got [$2], expected [$3]"; fi
}

expect_has() { # desc text needle
    if printf '%s\n' "$2" | grep -Fq -- "$3"; then ok "$1"; else bad "$1" "missing [$3] in: $2"; fi
}

expect_lacks() { # desc text needle
    if printf '%s\n' "$2" | grep -Fq -- "$3"; then bad "$1" "unexpected [$3] in: $2"; else ok "$1"; fi
}

# freeze_value FILE — trimmed cgroup.freeze content, or "missing".
freeze_value() {
    if [ -f "$1" ]; then
        tr -d ' \n' <"$1"
    else
        echo missing
    fi
}

# wait_freeze FILE VALUE SECONDS — poll for the expected cgroup.freeze value.
wait_freeze() {
    _tries=0
    while [ "$_tries" -lt "$3" ]; do
        _got=$(freeze_value "$1")
        [ "$_got" = "$2" ] && return 0
        _tries=$((_tries + 1))
        sleep 0.1
    done
    return 1
}

cleanup() {
    [ -n "${APP2:-}" ] && kill "$APP2" 2>/dev/null
    [ -n "${APP:-}" ] && kill "$APP" 2>/dev/null
    [ -n "${DAEMON:-}" ] && kill "$DAEMON" 2>/dev/null
    wait 2>/dev/null
    [ -n "${T:-}" ] && rm -rf "$T"
}
trap cleanup EXIT INT TERM

printf 'freezer-selftest: building the daemon\n'
# Always build: `cargo test` leaves target/debug/aether-freezer stale, and a
# selftest running yesterday's binary would pass a policy that no longer exists.
if [ -x "$REPO/target/debug/aether-freezer" ] && command -v cargo >/dev/null 2>&1; then
    ( cd "$REPO" && cargo build -q -p aether-freezer ) || {
        printf 'freezer-selftest: cargo build failed\n' >&2
        exit 1
    }
elif [ ! -x "$BIN" ]; then
    printf 'freezer-selftest: no aether-freezer binary and no cargo\n' >&2
    exit 1
fi

T=$(mktemp -d "${TMPDIR:-/tmp}/aether-freezer.XXXXXX")
ROOT="$T/cgroup"
SOCK="$T/freezer.sock"
LOG="$T/daemon.log"
JOURNAL="$T/compositor.log"
mkdir -p "$ROOT"
: >"$JOURNAL"

AETHER_FREEZER_CGROUP_ROOT="$ROOT"
AETHER_FREEZER_SOCKET="$SOCK"
AETHER_FREEZER_IDLE_SECS=1
AETHER_FREEZER_TICK_MS=100
AETHER_FREEZER_JOURNAL="$JOURNAL"
export AETHER_FREEZER_CGROUP_ROOT AETHER_FREEZER_SOCKET \
    AETHER_FREEZER_IDLE_SECS AETHER_FREEZER_TICK_MS AETHER_FREEZER_JOURNAL
unset AETHER_FREEZER_DISABLE 2>/dev/null

"$BIN" daemon >"$LOG" 2>&1 &
DAEMON=$!

attempt=0
while [ ! -S "$SOCK" ]; do
    attempt=$((attempt + 1))
    if [ "$attempt" -ge 50 ]; then
        printf 'freezer-selftest: daemon did not create %s\n' "$SOCK" >&2
        sed -n '1,20p' "$LOG" >&2
        exit 1
    fi
    sleep 0.1
done
ok "daemon listens on its control socket"
expect_has "startup marker names the root, the socket and the journal" \
    "$(cat "$LOG")" "AETHER_FREEZER_DAEMON: ready root=$ROOT idle_secs=1 socket=$SOCK journal=$JOURNAL"

# --- idle freeze ------------------------------------------------------------
sleep 30 &
APP=$!
OUT=$("$BIN" adopt aether-files "$APP" 2>&1)
expect_has "adopt places the child and logs state=adopted" "$OUT" \
    "AETHER_FREEZER: app=aether-files pid=$APP state=adopted reason=spawn"
expect_eq "the child is in the app's cgroup.procs" \
    "$(tr -d '\n' <"$ROOT/aether-files/cgroup.procs")" "$APP"

"$BIN" active aether-files >/dev/null 2>&1
expect_has "status shows the app active and focused" \
    "$("$BIN" status 2>&1)" "aether-files state=active focused=true"

# The user opens the dock: the compositor logs a layer-surface focus marker,
# which means no app window is on screen any more.
printf 'AETHER_COMPOSITOR_SEAT_FOCUS: surface=on_demand layer=dock\n' >>"$JOURNAL"
if wait_freeze "$ROOT/aether-files/cgroup.freeze" 1 50; then
    ok "an idle app freezes (cgroup.freeze=1)"
else
    bad "an idle app freezes (cgroup.freeze=1)" "value $(freeze_value "$ROOT/aether-files/cgroup.freeze")"
fi
expect_has "the freeze is logged with reason=idle" "$(cat "$LOG")" \
    "AETHER_FREEZER: app=aether-files pid=$APP state=frozen reason=idle"

# --- focus thaws instantly --------------------------------------------------
OUT=$("$BIN" active aether-files 2>&1)
expect_has "returning to the app logs reason=focus" "$OUT" \
    "AETHER_FREEZER: app=aether-files pid=$APP state=thawed reason=focus"
expect_eq "the cgroup is thawed synchronously" \
    "$(freeze_value "$ROOT/aether-files/cgroup.freeze")" 0

# A focused toplevel (`surface=yes`) keeps the app on screen: no freeze.
printf 'AETHER_COMPOSITOR_SEAT_FOCUS: surface=yes\n' >>"$JOURNAL"
sleep 2
expect_eq "a focused app is never frozen while it stays focused" \
    "$(freeze_value "$ROOT/aether-files/cgroup.freeze")" 0
expect_eq "exactly one idle freeze marker for the focused app" \
    "$(grep -c -F "app=aether-files pid=$APP state=frozen reason=idle" "$LOG")" 1

# --- protected ids ----------------------------------------------------------
OUT=$("$BIN" adopt aether-shell "$APP" 2>&1)
expect_has "the shell id is refused" "$OUT" "state=error reason=adopt-failed"
if [ -e "$ROOT/aether-shell" ]; then
    bad "no cgroup is created for the shell" "$ROOT/aether-shell exists"
else
    ok "no cgroup is created for the shell"
fi
OUT=$("$BIN" adopt aether-compositor "$APP" 2>&1)
expect_has "the compositor id is refused" "$OUT" "state=error reason=adopt-failed"

# --- manual commands --------------------------------------------------------
sleep 30 &
APP2=$!
"$BIN" adopt aether-text "$APP2" >/dev/null 2>&1
"$BIN" active aether-text >/dev/null 2>&1
OUT=$("$BIN" freeze aether-files 2>&1)
expect_has "manual freeze logs reason=manual" "$OUT" \
    "AETHER_FREEZER: app=aether-files pid=$APP state=frozen reason=manual"
expect_eq "manual freeze wrote cgroup.freeze=1" \
    "$(freeze_value "$ROOT/aether-files/cgroup.freeze")" 1
OUT=$("$BIN" thaw aether-files 2>&1)
expect_has "manual thaw logs reason=manual" "$OUT" \
    "AETHER_FREEZER: app=aether-files pid=$APP state=thawed reason=manual"
expect_eq "manual thaw wrote cgroup.freeze=0" \
    "$(freeze_value "$ROOT/aether-files/cgroup.freeze")" 0
OUT=$("$BIN" freeze aether-text 2>&1)
expect_has "freezing the focused app is refused" "$OUT" "error:"
expect_has "the refusal names focus" "$OUT" "focus"

# --- status surfaces --------------------------------------------------------
JSON=$("$BIN" status --json 2>&1)
expect_has "status --json has the app list" "$JSON" '"apps"'
expect_has "status --json has the configured idle window" "$JSON" '"idle_secs":1'
expect_has "status --json names the adopted app" "$JSON" '"id":"aether-files"'

# --- unwritable cgroup is reported once, never retried ----------------------
# A directory where `cgroup.freeze` should be a file makes the write fail for
# any uid (root cannot write a file onto a directory).
mkdir -p "$ROOT/aether-gallery/cgroup.freeze"
OUT=$("$BIN" adopt aether-gallery "$APP2" 2>&1)
expect_has "the app is adopted before its cgroup turns unwritable" "$OUT" "state=adopted"
"$BIN" active aether-text >/dev/null 2>&1
wait_freeze "$ROOT/aether-gallery/cgroup.freeze" 1 30 || true
sleep 1
ERRS=$(grep -c -F "app=aether-gallery pid=$APP2 state=error reason=unwritable-cgroup" "$LOG")
expect_eq "an unwritable cgroup is reported once" "$ERRS" 1
sleep 2
ERRS=$(grep -c -F "app=aether-gallery pid=$APP2 state=error reason=unwritable-cgroup" "$LOG")
expect_eq "the unwritable cgroup is not retried every tick" "$ERRS" 1
expect_has "status marks the app unfreezable" "$("$BIN" status 2>&1)" \
    "aether-gallery state=unfreezable"
if kill -0 "$DAEMON" 2>/dev/null; then
    ok "the daemon stays alive (no restart loop)"
else
    bad "the daemon stays alive (no restart loop)" "daemon exited"
fi

# --- offline view -----------------------------------------------------------
kill "$DAEMON" 2>/dev/null
wait "$DAEMON" 2>/dev/null
DAEMON=""
OUT=$("$BIN" status --json 2>&1)
expect_has "status falls back to the cgroup tree without the daemon" "$OUT" '"id":"aether-files"'

printf '\n'
if [ "$fail" -eq 0 ]; then
    printf 'freezer-selftest: %s passed, 0 failed\n' "$pass"
    exit 0
fi
printf 'freezer-selftest: %s passed, %s FAILED\n' "$pass" "$fail"
exit 1
