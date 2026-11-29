#!/bin/sh
# aether-desktop-health.sh — auto-failsafe part 3: the desktop is "active" but
# not usable.
#
# The first two layers only react to a unit failing (session failsafe) or to the
# kernel hanging (hardware watchdog). Neither fires when the session starts,
# reports `active`, and still shows a black or half-drawn screen — which is
# exactly what the Dell did on 2026-11-29 ("flashy black screen with dark black
# patches" while both units were active). This gate looks at the *evidence of a
# working desktop* instead of the unit state:
#
#   - the compositor presented at least MIN_FRAMES frames,
#   - at least one client mapped a surface (CLIENT_MAPPED),
#   - the shell logged a layer-host session and at least one paint,
#   - the compositor log was updated within STALE_SECONDS.
#
# Safe-mode retry (2026-11-29): the owner's first requirement is that the OS
# comes up, so one rendering regression must not leave a machine that looks
# dead. Consecutive unhealthy boots are recorded in <esp>/aether-safe-mode
# (written here, read by /usr/bin/aether-session; /run and /var are tmpfs, so
# the ESP is the only file that survives a reboot):
#
#   count=0 + unhealthy -> record count=1 and DO NOT reboot: the next boot runs
#                          the compositor with AETHER_COMPOSITOR_EFFECT_TIER=
#                          minimal (no glass/blur) and logs its own marker
#   count>=1 + unhealthy -> record count=2 and escalate with aether-failsafe.sh
#                          (evidence to the ESP, BootOrder to Ubuntu, reboot)
#
# There is no third mode. A timer run in a boot that already counted itself
# (/run/aether-boot-mode: counted=1) never escalates twice, and a counter that
# cannot be written at all escalates at once, so neither the 2-minute timer nor
# a stuck ESP can turn one broken render path into a loop of broken boots.
#
# A failing gate calls /usr/libexec/aether-failsafe.sh with the reason, which
# writes the evidence to the ESP, points the boot at Ubuntu and reboots unless a
# stay flag is set. Exit codes: 0 healthy, 1 unhealthy (safe mode armed, no
# reboot), 2 skipped; when it escalates the script execs the failsafe, so that
# process's exit status is what the unit sees.
#
# Environment overrides (used by os-build/test/safe-mode-selftest.sh):
#   AETHER_ROOT              prefix for the runtime paths below (fake root)
#   AETHER_RUN_DIR           boot-mode/stay record dir (default <root>/run)
#   AETHER_COMPOSITOR_LOG    compositor log (default <root>/var/log/aether/...)
#   AETHER_CMDLINE           kernel command line (default <root>/proc/cmdline)
#   AETHER_STAY_FLAG         one-boot stay flag (default <run>/aether-boot-stay)
#   AETHER_NO_REBOOT_FILE    persistent stay flag (default <root>/etc/aether/...)
#   AETHER_BOOT_MODE_FILE    write the counter to this file instead of the ESP
#   AETHER_ESP_DIR           use this directory as the ESP instead of mounting it
#   AETHER_ESP_DEV           ESP partition (default /dev/sda1)
#   AETHER_ESP_MNT           mount point used when the ESP must be mounted
#   AETHER_FAILSAFE          failsafe script (default /usr/libexec/aether-failsafe.sh)
set -u

ROOT=${AETHER_ROOT:-}
RUN_DIR=${AETHER_RUN_DIR:-$ROOT/run}
LOG=${AETHER_COMPOSITOR_LOG:-$ROOT/var/log/aether/compositor.log}
CMDLINE=${AETHER_CMDLINE:-$ROOT/proc/cmdline}
STAY_FLAG=${AETHER_STAY_FLAG:-$RUN_DIR/aether-boot-stay}
NO_REBOOT=${AETHER_NO_REBOOT_FILE:-$ROOT/etc/aether/no-auto-reboot}
BOOT_MODE_FILE=$RUN_DIR/aether-boot-mode
FAILSAFE=${AETHER_FAILSAFE:-/usr/libexec/aether-failsafe.sh}
SAFE_NAME=aether-safe-mode
JOURNAL_UNIT_SHELL=aether-shell
MIN_FRAMES="${AETHER_HEALTH_MIN_FRAMES:-3}"
STALE_SECONDS="${AETHER_HEALTH_STALE_SECONDS:-45}"
MODE_PATH=""
ESP_MOUNT=""
ESP_OWN_MOUNT=0
B_COUNT=0
B_MODE=normal
B_COUNTED=0

say() { printf '%s\n' "$*"; }

# --- the safe-mode counter --------------------------------------------------
# A mount on a flaky stick must not hang the gate; time-box it where possible.
mnt() {
    if command -v timeout >/dev/null 2>&1; then
        timeout 15 "$@"
    else
        "$@"
    fi
}

# Locate the counter file read-write. A mount another unit holds is reused; a
# read-only mount is remounted by counter_write once before it gives up.
esp_open_rw() {
    MODE_PATH=""
    if [ -n "${AETHER_BOOT_MODE_FILE:-}" ]; then
        MODE_PATH=$AETHER_BOOT_MODE_FILE
        return 0
    fi
    esp=${AETHER_ESP_DIR:-}
    if [ -z "$esp" ]; then
        part=${AETHER_ESP_DEV:-/dev/sda1}
        if command -v findmnt >/dev/null 2>&1; then
            esp=$(findmnt -n -o TARGET "$part" 2>/dev/null) || esp=""
        fi
    fi
    if [ -z "$esp" ]; then
        esp=${AETHER_ESP_MNT:-/run/aether-esp}
        mkdir -p "$esp" 2>/dev/null || return 1
        if mnt mount -o rw "$part" "$esp" 2>/dev/null; then
            ESP_OWN_MOUNT=1
            ESP_MOUNT=$esp
        elif mnt mount -t vfat -o rw "$part" "$esp" 2>/dev/null; then
            ESP_OWN_MOUNT=1
            ESP_MOUNT=$esp
        else
            return 1
        fi
    fi
    MODE_PATH=$esp/$SAFE_NAME
    return 0
}

esp_release() {
    if [ "$ESP_OWN_MOUNT" = 1 ]; then
        mnt umount "$ESP_MOUNT" 2>/dev/null || true
        ESP_OWN_MOUNT=0
        ESP_MOUNT=""
    fi
    MODE_PATH=""
    return 0
}

# counter_put <count> <stamp> — stage the record; the caller renames it.
counter_put() {
    printf 'count=%s\nupdated_utc=%s\n' "$1" "$2" >"$MODE_PATH.new"
}

# counter_write <count> — 0 written, 1 the ESP could not be written.
counter_write() {
    n=$1
    if ! esp_open_rw; then
        return 1
    fi
    stamp=$(date -u '+%Y-%m-%dT%H:%M:%SZ')
    ok=0
    if counter_put "$n" "$stamp" 2>/dev/null && mv -f "$MODE_PATH.new" "$MODE_PATH" 2>/dev/null; then
        ok=1
    fi
    if [ "$ok" -eq 0 ] && [ "$ESP_OWN_MOUNT" -eq 0 ]; then
        # Another unit may hold the ESP mounted read-only: remount, retry once.
        mnt mount -o remount,rw "$(dirname "$MODE_PATH")" 2>/dev/null || true
        if counter_put "$n" "$stamp" 2>/dev/null && mv -f "$MODE_PATH.new" "$MODE_PATH" 2>/dev/null; then
            ok=1
        fi
    fi
    [ "$ok" -eq 1 ] || rm -f "$MODE_PATH.new" 2>/dev/null || true
    esp_release
    [ "$ok" -eq 1 ] && return 0
    return 1
}

# This boot has been counted: a later timer run must not escalate for the same
# cause again (the next boot is the next attempt).
mark_counted() {
    [ -f "$BOOT_MODE_FILE" ] || return 0
    {
        sed -n '/^counted=/!p' "$BOOT_MODE_FILE" 2>/dev/null
        printf 'counted=1\n'
    } >"$BOOT_MODE_FILE.new" 2>/dev/null &&
        mv -f "$BOOT_MODE_FILE.new" "$BOOT_MODE_FILE" 2>/dev/null
    return 0
}

# read_boot_record — what the wrapper saw at start: count, mode, counted.
read_boot_record() {
    [ -f "$BOOT_MODE_FILE" ] || return 0
    v=$(sed -n 's/^count=//p' "$BOOT_MODE_FILE" 2>/dev/null | head -n 1) || v=""
    case "$v" in
        ''|*[!0-9]*) ;;
        *) B_COUNT=$v ;;
    esac
    v=$(sed -n 's/^mode=//p' "$BOOT_MODE_FILE" 2>/dev/null | head -n 1) || v=""
    [ -n "$v" ] && B_MODE=$v
    v=$(sed -n 's/^counted=//p' "$BOOT_MODE_FILE" 2>/dev/null | head -n 1) || v=""
    [ -n "$v" ] && B_COUNTED=$v
    return 0
}

escalate() {
    if [ -x "$FAILSAFE" ]; then
        # The failsafe prints, writes the ESP evidence, sets the boot target and
        # reboots (unless a stay flag appeared meanwhile).
        exec "$FAILSAFE" "$1"
    fi
    say "aether-desktop-health: $FAILSAFE is missing; nothing was changed."
    exit 1
}

# Opt-outs are the failsafe's business; do not duplicate them here beyond the
# obvious ones so a "stay" run can be inspected without being rebooted.
if grep -q 'aether\.boot=stay' "$CMDLINE" 2>/dev/null || [ -e "$STAY_FLAG" ] || [ -e "$NO_REBOOT" ]; then
    say "aether-desktop-health: stay flag present; not gating the desktop."
    exit 2
fi

problems=""

if ! systemctl is-active --quiet aether-session; then
    problems="$problems aether-session-inactive"
fi
if ! systemctl is-active --quiet aether-shell; then
    problems="$problems aether-shell-inactive"
fi

if [ ! -f "$LOG" ]; then
    problems="$problems no-compositor-log"
else
    frames=$(grep -c 'AETHER_COMPOSITOR_FRAME:' "$LOG" 2>/dev/null || true)
    [ "${frames:-0}" -ge "$MIN_FRAMES" ] || problems="$problems frames=${frames:-0}"
    grep -q 'AETHER_COMPOSITOR_CLIENT_MAPPED' "$LOG" 2>/dev/null || problems="$problems no-client-mapped"
    grep -q 'AETHER_COMPOSITOR_LAYER_SURFACE' "$LOG" 2>/dev/null || problems="$problems no-layer-surface"
    # A frozen compositor stops writing: compare the file's age with the limit.
    now=$(date +%s)
    mtime=$(date -r "$LOG" +%s 2>/dev/null || echo 0)
    if [ "$mtime" -gt 0 ] && [ $((now - mtime)) -gt "$STALE_SECONDS" ]; then
        problems="$problems stale-log=$((now - mtime))s"
    fi
fi

# The shell prints its host summary on connect; without it the shell never
# talked to the compositor even if the unit is active.
# Either side may report it: the shell's own markers, or the compositor's
# element set (three or more composed surfaces means the chrome reached the
# scanout). The fallback exists because a marker rename must not be able to
# declare every healthy desktop broken — that is what happened on 2026-11-30,
# when the shell only printed its layer markers in the harness summary.
if ! journalctl -b -u "$JOURNAL_UNIT_SHELL" --no-pager 2>/dev/null | grep -q 'AETHER_SHELL_LAYER_HOST'; then
    if ! grep -q 'AETHER_COMPOSITOR_CLIENT_MAPPED' "$LOG" 2>/dev/null; then
        problems="$problems shell-never-connected"
    fi
fi
if ! journalctl -b -u "$JOURNAL_UNIT_SHELL" --no-pager 2>/dev/null | grep -q 'AETHER_SHELL_LAYER_PAINT\|AETHER_SHELL_LAYER_RUN\|AETHER_SHELL_LAYER_FIRST_PAINT'; then
    if ! grep -qE 'AETHER_COMPOSITOR_ELEMENT_SET: .*count=[3-9]' "$LOG" 2>/dev/null; then
        problems="$problems shell-never-painted"
    fi
fi

read_boot_record

if [ -z "$problems" ]; then
    say "aether-desktop-health: desktop evidence is healthy (frames>=${MIN_FRAMES}, client mapped, layers, shell painted, log fresh)."
    if [ "$B_COUNT" -ge 1 ] || [ "$B_COUNTED" = 1 ]; then
        if counter_write 0; then
            say "AETHER_DESKTOP_HEALTH: SAFE_MODE cleared count=0 — the next boot is a normal boot."
        else
            say "AETHER_DESKTOP_HEALTH: SAFE_MODE could not be cleared (no writable ESP counter); the recorded attempt count stays."
        fi
    else
        say "AETHER_DESKTOP_HEALTH: SAFE_MODE cleared count=0 (nothing was recorded)."
    fi
    exit 0
fi

say "aether-desktop-health: unhealthy —$problems"

if [ "$B_COUNTED" = 1 ]; then
    say "AETHER_DESKTOP_HEALTH: SAFE_MODE count=${B_COUNT} already counted on this boot; not escalating twice for the same cause."
    exit 1
fi

if [ "$B_MODE" = safe ] || [ "$B_COUNT" -ge 1 ]; then
    if counter_write 2; then
        say "AETHER_DESKTOP_HEALTH: SAFE_MODE escalated count=2 attempt=2 — safe mode did not fix it, so the machine goes back to Ubuntu."
    else
        say "AETHER_DESKTOP_HEALTH: SAFE_MODE escalated count=2 (the ESP counter could not be written); escalating anyway."
    fi
    mark_counted
    escalate "desktop health gate:$problems (still unhealthy in safe mode)"
fi

if counter_write 1; then
    mark_counted
    say "AETHER_DESKTOP_HEALTH: SAFE_MODE armed count=1 attempt=1 — no reboot; the next boot uses AETHER_COMPOSITOR_EFFECT_TIER=minimal."
    exit 1
fi

say "AETHER_DESKTOP_HEALTH: SAFE_MODE could not be armed (no writable ESP counter); escalating now instead of looping."
mark_counted
escalate "desktop health gate:$problems (no safe-mode retry available)"
