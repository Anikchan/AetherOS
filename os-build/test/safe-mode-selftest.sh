#!/usr/bin/env bash
# safe-mode-selftest.sh — prove the safe-mode retry (the desktop health gate and
# the session wrapper) without hardware, an ESP or systemd.
#
# What it covers (the owner's requirement: a rendering regression must not leave
# the machine looking dead):
#
#   - a healthy boot clears a recorded failure,
#   - one unhealthy boot only arms safe mode: counter 1, no reboot,
#   - a second timer run in the same boot does not count it again,
#   - the next boot's wrapper exports AETHER_COMPOSITOR_EFFECT_TIER=minimal and
#     logs "AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=1",
#   - a safe-mode boot that is still unhealthy escalates (failsafe invoked,
#     counter 2) instead of looping,
#   - every stay flag still wins (aether.boot=stay, /run/aether-boot-stay,
#     /etc/aether/no-auto-reboot),
#   - an unwritable counter escalates at once instead of looping,
#   - a corrupt or oversized counter degrades to a normal boot / attempt 2.
#
# Fake root: AETHER_ROOT points every runtime path of both scripts at a temp
# directory, AETHER_ESP_DIR stands in for the mounted ESP, and systemctl /
# journalctl are stubs on PATH. The compositor and the failsafe are stubs too,
# so a "boot" is simply one run of the wrapper.
#
# Usage: os-build/test/safe-mode-selftest.sh [-v]
# Exit: 0 all cases pass, 1 a case failed.

set -uo pipefail

SELF_DIR=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$SELF_DIR/../.." && pwd)
OVERLAY=$REPO/os-build/board/aetheros/overlay
WRAPPER=$OVERLAY/usr/bin/aether-session
GATE=$OVERLAY/usr/libexec/aether-desktop-health.sh
UNIT=$OVERLAY/etc/systemd/system/aether-desktop-health.service

VERBOSE=0
[ "${1:-}" = "-v" ] && VERBOSE=1

BASEPATH=$PATH
pass=0
fail=0

ok() {
    pass=$((pass + 1))
    printf 'ok %2d - %s\n' "$pass" "$1"
}

bad() {
    fail=$((fail + 1))
    printf 'not ok %2d - %s\n' "$((pass + fail))" "$1"
    [ -n "${2:-}" ] && printf '         %s\n' "$2"
}

expect_rc() { # desc actual expected
    if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "exit $2, expected $3"; fi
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

# --- fixtures ---------------------------------------------------------------
T=""
R=""
CLOG=""
cleanup() { [ -n "$T" ] && rm -rf "$T"; }
trap cleanup EXIT

setup() {
    [ -n "$T" ] && rm -rf "$T"
    T=$(mktemp -d "${TMPDIR:-/tmp}/aether-safe-mode.XXXXXX")
    R=$T/root
    CLOG=$R/var/log/aether/compositor.log
    mkdir -p "$R/run" "$R/var/log/aether" "$R/proc" "$R/etc/aether" "$R/esp" \
        "$R/usr/libexec" "$R/usr/bin" "$T/bin"

    # A fake root for both scripts: no real /run, /var, /proc or ESP is touched.
    export AETHER_ROOT=$R
    export AETHER_CMDLINE=$R/proc/cmdline
    export AETHER_ESP_DIR=$R/esp
    export XDG_RUNTIME_DIR=$R/run/aether
    unset AETHER_BOOT_MODE_FILE
    printf 'root=PARTUUID=deadbeef console=ttyS0 quiet\n' >"$AETHER_CMDLINE"

    # Stubs: the compositor prints the tier it was started with, the failsafe
    # records that it was invoked (and reboots nothing).
    export AETHER_COMPOSITOR=$T/fake-compositor
    cat >"$AETHER_COMPOSITOR" <<'COMP'
#!/bin/sh
printf 'FAKE_COMPOSITOR: tier=%s backend=%s\n' \
    "${AETHER_COMPOSITOR_EFFECT_TIER:-unset}" "${AETHER_COMPOSITOR_BACKEND:-unset}"
COMP
    chmod +x "$AETHER_COMPOSITOR"

    export AETHER_FAILSAFE=$T/fake-failsafe
    cat >"$AETHER_FAILSAFE" <<'FAIL'
#!/bin/sh
printf 'FAKE_FAILSAFE: %s\n' "$*" >>"$FAKE_FAILSAFE_LOG"
printf 'fake-failsafe: %s\n' "$*"
exit 0
FAIL
    chmod +x "$AETHER_FAILSAFE"
    export FAKE_FAILSAFE_LOG=$T/failsafe.log
    : >"$FAKE_FAILSAFE_LOG"

    # Stubbed systemd: both units active unless a state file says otherwise.
    cat >"$T/bin/systemctl" <<'SYS'
#!/bin/sh
case " $* " in
    *" is-active "*) [ -f "$FAKE_INACTIVE" ] && exit 3; exit 0 ;;
    *) exit 0 ;;
esac
SYS
    # Stubbed journal: one shell that connected and painted.
    cat >"$T/bin/journalctl" <<'JRN'
#!/bin/sh
[ -f "$FAKE_JOURNAL" ] && cat "$FAKE_JOURNAL"
exit 0
JRN
    chmod +x "$T/bin/systemctl" "$T/bin/journalctl"
    export PATH="$T/bin:$BASEPATH"
    export FAKE_INACTIVE=$T/inactive
    export FAKE_JOURNAL=$T/journal
    printf 'AETHER_SHELL_LAYER_HOST: layer host up\nAETHER_SHELL_LAYER_PAINT: 1\n' >"$FAKE_JOURNAL"

    healthy_desktop
}

healthy_desktop() {
    {
        printf 'AETHER_COMPOSITOR_BACKEND: drm\n'
        printf 'AETHER_COMPOSITOR_FRAME: 1\nAETHER_COMPOSITOR_FRAME: 2\n'
        printf 'AETHER_COMPOSITOR_FRAME: 3\nAETHER_COMPOSITOR_FRAME: 4\n'
        printf 'AETHER_COMPOSITOR_CLIENT_MAPPED\nAETHER_COMPOSITOR_LAYER_SURFACE\n'
    } >"$CLOG"
}

broken_desktop() { # the field regression: session active, nothing painted
    printf 'AETHER_COMPOSITOR_BACKEND: drm\n' >"$CLOG"
}

reboot_sim() { # /run is tmpfs, the ESP survives (the whole point)
    rm -rf "$R/run"
    mkdir -p "$R/run"
    : >"$FAKE_JOURNAL"
    printf 'AETHER_SHELL_LAYER_HOST: layer host up\nAETHER_SHELL_LAYER_PAINT: 1\n' >"$FAKE_JOURNAL"
}

wrapper() { sh "$WRAPPER"; }
gate() { sh "$GATE"; }
failsafe_called() { [ -s "$FAKE_FAILSAFE_LOG" ]; }
counter() { cat "$R/esp/aether-safe-mode" 2>/dev/null || true; }
counter_count() { counter | sed -n 's/^count=//p' | head -n 1; }
record() { cat "$R/run/aether-boot-mode" 2>/dev/null || true; }
record_field() { record | sed -n "s/^$1=//p" | head -n 1; }

# --- syntax and the unit wiring (cheap, run first) -------------------------
printf '# TAP-ish selftest for the safe-mode retry\n'
for f in "$WRAPPER" "$GATE"; do
    if sh -n "$f" 2>/dev/null; then ok "sh -n $(basename "$f")"; else bad "sh -n $(basename "$f")"; fi
    if bash -n "$f" 2>/dev/null; then ok "bash -n $(basename "$f")"; else bad "bash -n $(basename "$f")"; fi
done
if grep -Fq 'ExecStart=/usr/libexec/aether-desktop-health.sh' "$UNIT"; then
    ok "the health unit runs the gate"
else
    bad "the health unit does not run the gate"
fi

# --- 1: fresh ESP, healthy desktop: nothing recorded, nothing written ------
setup
out=$(gate); rc=$?
expect_rc "first boot healthy: exit 0" "$rc" 0
expect_has "first boot healthy: says so" "$out" "desktop evidence is healthy"
expect_has "first boot healthy: SAFE_MODE is off" "$out" "SAFE_MODE cleared count=0"
expect_eq "first boot healthy: no counter file is created" "$(counter)" ""
failsafe_called && bad "first boot healthy: failsafe ran" || ok "first boot healthy: no failsafe"

# --- 1b: the compositor's element set is evidence on its own ----------------
# The shell used to print its layer markers only in the harness summary, so a
# live desktop looked like "never connected / never painted" and every healthy
# boot escalated to Ubuntu (2026-11-30). The compositor's ELEMENT_SET is the
# same evidence from the other side.
: >"$FAKE_JOURNAL"
healthy_desktop
printf 'AETHER_COMPOSITOR_ELEMENT_SET: n=2 count=4 labels=aether-shell-background,aether-shell-menubar,aether-shell-dock,cursor\n' >>"$CLOG"
out=$(gate); rc=$?
expect_rc "element set only: exit 0" "$rc" 0
expect_has "element set only: healthy" "$out" "desktop evidence is healthy"

# --- 2: a healthy boot clears a recorded failure ---------------------------
setup
printf 'count=1\nupdated_utc=2026-11-29T00:00:00Z\n' >"$R/esp/aether-safe-mode"
printf 'mode=safe\ncount=1\ncounted=0\n' >"$R/run/aether-boot-mode"
out=$(gate); rc=$?
expect_rc "healthy after a failure: exit 0" "$rc" 0
expect_eq "healthy after a failure: counter cleared to 0" "$(counter_count)" 0
expect_has "healthy after a failure: the clear is logged" "$out" "SAFE_MODE cleared count=0"
failsafe_called && bad "healthy after a failure: failsafe ran" || ok "healthy after a failure: no failsafe"

# --- 3: one unhealthy boot arms safe mode, it does not reboot --------------
setup
wrapper >/dev/null            # the boot itself: wrapper -> compositor -> gate
broken_desktop
out=$(gate); rc=$?
expect_rc "unhealthy normal boot: exit 1 (armed, no reboot)" "$rc" 1
expect_eq "unhealthy normal boot: counter is 1" "$(counter_count)" 1
expect_has "unhealthy normal boot: armed, no reboot" "$out" "SAFE_MODE armed count=1 attempt=1"
expect_has "unhealthy normal boot: names the next-boot tier" "$out" "AETHER_COMPOSITOR_EFFECT_TIER=minimal"
failsafe_called && bad "unhealthy normal boot: failsafe ran (should arm only)" || ok "unhealthy normal boot: no failsafe"
expect_eq "unhealthy normal boot: this boot is marked counted" "$(record_field counted)" 1

# --- 4: the 2-minute timer must not count the same boot twice --------------
out=$(gate); rc=$?
expect_rc "second timer run in the same boot: exit 1" "$rc" 1
expect_has "second timer run in the same boot: refuses to escalate" "$out" "already counted on this boot"
expect_eq "second timer run in the same boot: counter stays 1" "$(counter_count)" 1
failsafe_called && bad "second timer run in the same boot: failsafe ran" || ok "second timer run in the same boot: no failsafe"

# --- 5: the next boot starts in safe mode ---------------------------------
reboot_sim
out=$(wrapper); rc=$?
expect_rc "next boot: the wrapper starts the compositor" "$rc" 0
expect_has "next boot: safe-mode marker in the log" "$out" "AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=1"
expect_has "next boot: compositor gets the minimal tier" "$out" "FAKE_COMPOSITOR: tier=minimal"
expect_eq "next boot: the record says mode=safe" "$(record_field mode)" safe
expect_eq "next boot: the record carries the attempt" "$(record_field count)" 1
expect_eq "next boot: the record starts uncounted" "$(record_field counted)" 0

# --- 6: still unhealthy in safe mode: escalate, do not loop ---------------
broken_desktop
out=$(gate); rc=$?
# The gate execs the failsafe, so the stub's status is what remains here.
expect_rc "safe-mode boot still unhealthy: the gate handed over" "$rc" 0
expect_eq "safe-mode boot still unhealthy: counter is 2" "$(counter_count)" 2
expect_has "safe-mode boot still unhealthy: escalated" "$out" "SAFE_MODE escalated count=2 attempt=2"
expect_has "safe-mode boot still unhealthy: says where it goes" "$out" "back to Ubuntu"
failsafe_called && ok "safe-mode boot still unhealthy: failsafe invoked" || bad "safe-mode boot still unhealthy: failsafe not invoked"
expect_has "safe-mode boot still unhealthy: the failsafe got the reason" "$(cat "$FAKE_FAILSAFE_LOG")" "still unhealthy in safe mode"

# --- 7: the boot after the failsafe still gets one safe-mode try ----------
reboot_sim
out=$(wrapper)
expect_has "counter 2: still safe mode (no third mode)" "$out" "AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=2"
expect_has "counter 2: still the minimal tier" "$out" "FAKE_COMPOSITOR: tier=minimal"

# --- 8: a healthy safe-mode boot clears everything ------------------------
healthy_desktop
out=$(gate); rc=$?
expect_rc "healthy safe-mode boot: exit 0" "$rc" 0
expect_eq "healthy safe-mode boot: counter cleared" "$(counter_count)" 0
reboot_sim
out=$(wrapper)
expect_lacks "boot after the clear: no safe-mode marker" "$out" "AETHER_SESSION_SAFE_MODE"
expect_has "boot after the clear: default tier" "$out" "FAKE_COMPOSITOR: tier=unset"

# --- 9: a normal boot is a normal boot ------------------------------------
setup
: >"$FAKE_FAILSAFE_LOG"
out=$(wrapper); rc=$?
expect_rc "normal boot: wrapper exits 0" "$rc" 0
expect_lacks "normal boot: no safe-mode marker" "$out" "AETHER_SESSION_SAFE_MODE"
expect_has "normal boot: default tier" "$out" "FAKE_COMPOSITOR: tier=unset"
expect_eq "normal boot: the record says mode=normal" "$(record_field mode)" normal
expect_eq "normal boot: the record says count=0" "$(record_field count)" 0

# --- 10: opt-outs still win -----------------------------------------------
setup
broken_desktop
printf 'root=/dev/sda2 aether.boot=stay quiet\n' >"$AETHER_CMDLINE"
out=$(gate); rc=$?
expect_rc "stay via cmdline: exit 2" "$rc" 2
expect_has "stay via cmdline: is logged" "$out" "stay flag present"
expect_eq "stay via cmdline: no counter written" "$(counter_count)" ""
failsafe_called && bad "stay via cmdline: failsafe ran" || ok "stay via cmdline: no failsafe"

setup
broken_desktop
: >"$R/run/aether-boot-stay"
out=$(gate); rc=$?
expect_rc "stay via flag: exit 2" "$rc" 2
expect_eq "stay via flag: no counter written" "$(counter_count)" ""
failsafe_called && bad "stay via flag: failsafe ran" || ok "stay via flag: no failsafe"

setup
broken_desktop
: >"$R/etc/aether/no-auto-reboot"
out=$(gate); rc=$?
expect_rc "stay via /etc/aether/no-auto-reboot: exit 2" "$rc" 2
expect_eq "stay via /etc/aether/no-auto-reboot: no counter written" "$(counter_count)" ""
failsafe_called && bad "stay via no-auto-reboot: failsafe ran" || ok "stay via no-auto-reboot: no failsafe"

# --- 11: an unwritable counter escalates instead of looping ---------------
setup
wrapper >/dev/null
broken_desktop
: >"$R/esp-not-a-directory"          # a file where the counter's parent should be
export AETHER_BOOT_MODE_FILE=$R/esp-not-a-directory/aether-safe-mode
out=$(gate); rc=$?
expect_rc "unwritable counter: the gate handed over to the failsafe" "$rc" 0
expect_has "unwritable counter: explains itself" "$out" "could not be armed"
failsafe_called && ok "unwritable counter: escalates at once" || bad "unwritable counter: did not escalate"
export AETHER_ESP_DIR=$R/esp

# --- 12: a corrupt counter degrades to a normal boot ---------------------
setup
printf 'count=banana\n' >"$R/esp/aether-safe-mode"
out=$(wrapper); rc=$?
expect_rc "corrupt counter: wrapper still starts" "$rc" 0
expect_lacks "corrupt counter: normal boot" "$out" "AETHER_SESSION_SAFE_MODE"
expect_eq "corrupt counter: record says count=0" "$(record_field count)" 0

# --- 13: an oversized counter is clamped to attempt 2 --------------------
setup
printf 'count=9\n' >"$R/esp/aether-safe-mode"
out=$(wrapper)
expect_has "count=9: clamped to attempt 2" "$out" "attempt=2"
expect_eq "count=9: the record is clamped" "$(record_field count)" 2

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
