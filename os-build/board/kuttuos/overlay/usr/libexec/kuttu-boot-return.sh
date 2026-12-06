#!/bin/sh
# kuttu-boot-return — one-shot systemd job on Kuttu-OS (every boot).
#
# Hands the *next* boot back to the internal disk (Ubuntu) exactly once, so the
# Dell ping-pongs between Ubuntu and the Kuttu-OS USB stick without pressing
# F12:
#
#   Ubuntu:   kuttu-boot-switch kuttu && reboot   -> Kuttu-OS (one boot)
#   Kuttu-OS: this unit sets BootNext -> Ubuntu
#   reboot                                          -> Ubuntu
#
# Persistent variant: `kuttu-boot-switch kuttu --persistent` puts Kuttu-OS first
# in BootOrder and arms it with a marker on the ESP (<esp>/kuttu-boot-mode),
# which is the only store both systems can see (Kuttu-OS keeps /var on tmpfs, so
# a record under /var/lib written from Ubuntu is invisible here). When that
# marker is present this unit restores the recorded order instead of writing
# BootNext, then deletes the marker. When it is absent the boot table is left
# alone: Kuttu-OS first without a marker is the owner's choice, not ours.
# The trade-off of the persistent mode lives in
# docs/2026/11/28/results/boot-switch-ubuntu-kuttuos.md (if Kuttu-OS dies before
# restoring, the machine keeps booting Kuttu-OS).
#
# The switch itself lives in /usr/bin/kuttu-boot-switch (one implementation,
# shared with the Ubuntu host helper). BootNext is deleted by the firmware once
# it has been used, so a failure here can never loop, and BootOrder is only
# touched when a restore record exists (every write is verified and rolled back
# on a mismatch).
#
# Opt out for this boot only:
#   - add kuttu.boot=stay to the kernel command line, or
#   - run: kuttu-boot-switch stay   (creates /run/kuttu-boot-stay)
#
# Exit status: 0 for "did it" and for every documented no-op (only one OS
# entry, no Ubuntu entry, efibootmgr missing, stay requested); 1 only when a
# BootNext write was attempted and could not be confirmed.
#
# Environment overrides (used by os-build/test/boot-switch-selftest.sh):
#   KUTTU_SWITCH   path to kuttu-boot-switch (default /usr/bin/kuttu-boot-switch)
#   KUTTU_RUN_DIR  stay-flag directory (default /run)
#   KUTTU_CMDLINE  kernel command line file (default /proc/cmdline)
#   KUTTU_LOG      log file, "-" disables it (default /var/log/kuttu-boot.log)

set -u

SWITCH=${KUTTU_SWITCH:-/usr/bin/kuttu-boot-switch}
RUN_DIR=${KUTTU_RUN_DIR:-/run}
STAY_FLAG=$RUN_DIR/kuttu-boot-stay
CMDLINE=${KUTTU_CMDLINE:-/proc/cmdline}
LOG=${KUTTU_LOG-/var/log/kuttu-boot.log}
PROG=kuttu-boot-return

# Journal (stdout/stderr, captured by systemd) plus a file the owner can read
# without journalctl. A failed file write is never fatal.
logfile() {
    [ -n "$LOG" ] && [ "$LOG" != "-" ] || return 0
    { printf '%s %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "$1" >>"$LOG"; } 2>/dev/null || true
}

log() {
    line="$PROG: $*"
    printf '%s\n' "$line"
    logfile "$line"
}

# 1. explicit opt-out on the kernel command line.
if [ -r "$CMDLINE" ]; then
    cmdline=$(cat "$CMDLINE" 2>/dev/null) || cmdline=""
    case " $cmdline " in
        *" kuttu.boot=stay "*)
            log "kuttu.boot=stay on the kernel command line; the next boot is left as it is."
            exit 0
            ;;
    esac
fi

# 2. explicit opt-out for this boot (kuttu-boot-switch stay).
if [ -e "$STAY_FLAG" ]; then
    log "stay flag present ($STAY_FLAG); the next boot is left as it is."
    exit 0
fi

# 3. degraded: no efibootmgr / no switch installed -> documented no-op.
if ! command -v "$SWITCH" >/dev/null 2>&1; then
    log "boot switch not installed ($SWITCH); nothing to do."
    exit 0
fi

# The switch's own output is already structured; keep its marker line verbatim
# so `grep '^KUTTU_BOOT_SWITCH:'` works on both the journal and the log file.
relay() {
    printf '%s\n' "$1" | while IFS= read -r line; do
        [ -n "$line" ] || continue
        case "$line" in
            KUTTU_BOOT_SWITCH:*)
                printf '%s\n' "$line"
                logfile "$line"
                ;;
            *)
                log "$line"
                ;;
        esac
    done
}

ORDER_FILE=${KUTTU_STATE_DIR:-/var/lib/kuttu-boot}/original-order

# 4. persistent mode: an armed marker on the ESP means a --persistent switch was
# made from Ubuntu. Undo the order change instead of arming another BootNext, so
# the machine returns to Ubuntu and the table is what it was before the round.
# The switch reads the marker (read-only mount) and removes it (read-write for
# that one operation, then unmount), so this unit never touches the ESP itself.
mode=$("$SWITCH" mode 2>/dev/null | sed -n 's/^KUTTU_BOOT_MODE: //p')
case "$mode" in
    persistent)
        log "persistent BootOrder in effect (first entry is Kuttu-OS); restoring the internal-disk order."
        if [ -e "$ORDER_FILE" ]; then
            log "restore record (convenience copy): $ORDER_FILE"
        fi
        out=$("$SWITCH" ubuntu --persistent 2>&1)
        rc=$?
        relay "$out"
        case "$rc" in
            0)
                log "persistent switch undone: the internal disk is first again."
                exit 0
                ;;
            *)
                log "persistent restore did not complete (exit $rc); falling back to a one-shot BootNext return."
                ;;
        esac
        ;;
    owner)
        log "Kuttu-OS is first in BootOrder and no armed marker is on the ESP: that is the owner's choice."
        log "left the boot table alone (use 'kuttu-boot-switch ubuntu --persistent' to change it)."
        exit 0
        ;;
    *)
        # Not persistent. A record left on disk is stale (the order no longer
        # points at Kuttu-OS), so drop it; otherwise it would sit there for ever.
        if [ -e "$ORDER_FILE" ]; then
            if rm -f "$ORDER_FILE" 2>/dev/null; then
                log "stale restore record removed (BootOrder no longer starts with Kuttu-OS)."
            fi
        fi
        ;;
esac

out=$("$SWITCH" ubuntu 2>&1)
rc=$?
relay "$out"

case "$rc" in
    0) log "next boot handed back to the internal disk (BootNext)." ;;
    1) log "no internal-disk entry to return to (or only one OS entry exists); nothing written." ;;
    3) log "efibootmgr or the boot table is unavailable; nothing written (build with BR2_PACKAGE_EFIBOOTMGR=y)." ;;
    4) log "the write was not confirmed; check 'kuttu-boot-switch status' on the next boot."
       exit 1 ;;
    *) log "unexpected exit $rc from $SWITCH; nothing was assumed."
       exit 1 ;;
esac

exit 0
