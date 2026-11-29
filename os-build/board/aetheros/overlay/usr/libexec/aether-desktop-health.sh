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
# Any failure calls /usr/libexec/aether-failsafe.sh with the reason, which writes
# the evidence to the ESP, points the boot at Ubuntu and reboots unless a stay
# flag is set. Exit codes: 0 healthy, 1 unhealthy (failsafe invoked), 2 skipped.
set -u

LOG=/var/log/aether/compositor.log
JOURNAL_UNIT_SHELL=aether-shell
MIN_FRAMES="${AETHER_HEALTH_MIN_FRAMES:-3}"
STALE_SECONDS="${AETHER_HEALTH_STALE_SECONDS:-45}"
FAIRSAFE=/usr/libexec/aether-failsafe.sh

say() { printf '%s\n' "$*"; }

# Opt-outs are the failsafe's business; do not duplicate them here beyond the
# obvious ones so a "stay" run can be inspected without being rebooted.
if grep -q 'aether\.boot=stay' /proc/cmdline 2>/dev/null || [ -e /run/aether-boot-stay ] || [ -e /etc/aether/no-auto-reboot ]; then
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
if ! journalctl -b -u "$JOURNAL_UNIT_SHELL" --no-pager 2>/dev/null | grep -q 'AETHER_SHELL_LAYER_HOST'; then
    problems="$problems shell-never-connected"
fi
if ! journalctl -b -u "$JOURNAL_UNIT_SHELL" --no-pager 2>/dev/null | grep -q 'AETHER_SHELL_LAYER_PAINT\|AETHER_SHELL_LAYER_RUN'; then
    problems="$problems shell-never-painted"
fi

if [ -z "$problems" ]; then
    say "aether-desktop-health: desktop evidence is healthy (frames>=${MIN_FRAMES}, client mapped, layers, shell painted, log fresh)."
    exit 0
fi

say "aether-desktop-health: unhealthy —$problems"
if [ -x "$FAIRSAFE" ]; then
    # The failsafe prints, writes the ESP evidence, sets the boot target and
    # reboots (unless a stay flag appeared meanwhile).
    exec "$FAIRSAFE" "desktop health gate:$problems"
fi
say "aether-desktop-health: $FAIRSAFE is missing; nothing was changed."
exit 1
