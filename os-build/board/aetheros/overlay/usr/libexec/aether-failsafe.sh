#!/bin/sh
# aether-failsafe.sh — auto-failsafe part 2: when AetherOS cannot start the
# graphical session, hand the next boot back to the internal disk, leave the
# evidence on the USB ESP, and reboot. Ubuntu then comes up, the image can be
# fixed and flashed again, and the loop continues without a human.
#
# Called by aether-session-failsafe.service (OnFailure= of aether-session).
#
# Opt out (any one is enough):
#   - `aether.boot=stay` on the kernel command line
#   - /run/aether-boot-stay            (one boot: aether-boot-switch stay)
#   - /etc/aether/no-auto-reboot       (persistent, for debugging on the box)
#
# Exit codes: 0 done (rebooted or deliberately stayed), 1 the reboot target could
# not be set and no bundle was written (the console message stays visible).

set -eu

REASON="${1:-graphical session failed}"
ESP_DEV="${AETHER_ESP_DEV:-/dev/sda1}"
ESP_MNT="${AETHER_ESP_MNT:-/run/aether-esp}"
LOG=/var/log/aether-boot.log
STAMP="$(date -u '+%Y%m%dT%H%M%SZ')"

say() { printf '%s\n' "$*" | tee -a "$LOG" 2>/dev/null || printf '%s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

say "aether-failsafe: $REASON"

stay=0
if grep -q 'aether\.boot=stay' /proc/cmdline 2>/dev/null; then
    say "aether-failsafe: aether.boot=stay is on the command line; staying."
    stay=1
fi
[ -e /run/aether-boot-stay ] && { say "aether-failsafe: /run/aether-boot-stay present; staying."; stay=1; }
[ -e /etc/aether/no-auto-reboot ] && { say "aether-failsafe: /etc/aether/no-auto-reboot present; staying."; stay=1; }

# --- evidence on the ESP: the only store that survives into Ubuntu -----------
write_evidence() {
    mkdir -p "$ESP_MNT"
    if ! mount -o rw "$ESP_DEV" "$ESP_MNT" 2>/dev/null; then
        if ! mount -o rw -t vfat "$ESP_DEV" "$ESP_MNT" 2>/dev/null; then
            say "aether-failsafe: could not mount the ESP ($ESP_DEV); no evidence written"
            return 1
        fi
    fi
    {
        printf 'reason=%s\n' "$REASON"
        printf 'utc=%s\n' "$STAMP"
        printf 'kernel=%s\n' "$(uname -r)"
        printf 'manifest=%s\n' "$(tr '\n' ';' </etc/aether/ui-build.txt 2>/dev/null || echo none)"
        printf 'session=\n'
        systemctl status aether-session --no-pager -l 2>&1 | head -25
        printf 'journal=\n'
        journalctl -b -u aether-session -u aether-shell --no-pager 2>&1 | tail -60
    } >"$ESP_MNT/aether-fallback.txt" 2>&1
    sync
    umount "$ESP_MNT" 2>/dev/null || umount -l "$ESP_MNT" 2>/dev/null || true
    # The full bundle is much more useful than the tail above; aether-support
    # mounts the ESP itself, so it runs after this mount is released.
    if have aether-support; then
        AETHER_SUPPORT_ESP="$ESP_DEV" aether-support --usb >>"$LOG" 2>&1 || \
            say "aether-failsafe: aether-support --usb failed (the marker file is still written)"
    fi
    say "aether-failsafe: evidence written to $ESP_DEV (aether-fallback.txt + bundle)"
    return 0
}

if [ "$stay" = 1 ]; then
    write_evidence || true
    say "aether-failsafe: not rebooting (stay requested). Fix from tty2/SSH, then reboot."
    exit 0
fi

write_evidence || true

# --- hand the boot back to Ubuntu and reboot --------------------------------
# Both mechanisms on purpose: BootOrder (persistent) so a reset or a lost
# BootNext cannot loop back into a broken AetherOS, and BootNext as the
# immediate one-shot. The persistent write is what makes the failsafe survive
# a hang that never reaches this line (2026-11-29 field report: "the failsafe
# did not revert to Ubuntu").
if have aether-boot-switch; then
    if aether-boot-switch ubuntu --persistent >>"$LOG" 2>&1; then
        say "aether-failsafe: boot order and next boot -> Ubuntu"
    elif aether-boot-switch ubuntu >>"$LOG" 2>&1; then
        say "aether-failsafe: next boot -> Ubuntu (persistent write unavailable)"
    else
        say "aether-failsafe: could not set the boot target (firmware/BootOrder will decide)"
    fi
fi

say "aether-failsafe: rebooting into Ubuntu in 5 s (power off now to stay)"
sleep 5
sync
systemctl reboot 2>/dev/null || reboot -f 2>/dev/null || echo b >/proc/sysrq-trigger 2>/dev/null || true
exit 0
