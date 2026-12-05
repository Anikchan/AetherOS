#!/usr/bin/env bash
# aether-agent-selfcheck.sh — prove the on-device regression runner without a device.
#
# aether-agent drives the live desktop over /run/aether/agent.fifo and then
# asserts the journal markers each interaction must leave. That cannot run in
# CI, but the runner itself can: this script builds a fake device (a FIFO
# "compositor" that answers every protocol command with the same
# `AETHER_COMPOSITOR_AGENT: cmd=… state=ok` line the real one logs, a fake
# journalctl, a fake aether-freezer and a temp sysfs backlight tree) and runs
# the shipped overlay script end to end.
#
# It checks what a host can actually prove:
#   1. `sh -n` parses both scripts.
#   2. `--list` names R01..R20 exactly once, in order.
#   3. `--only` runs only the named checks; an unknown option exits 2.
#   4. The fixture run finishes with passed=15 failed=0 skipped=5 (R16-R20
#      are live-desktop stall checks).
#   5. Every command the runner wrote is one of the protocol verbs, so it
#      cannot invent a device command the compositor does not implement.
#
# Usage: os-build/scripts/aether-agent-selfcheck.sh [-v]
# Exit: 0 all cases pass, 1 a case failed.

set -uo pipefail

SELF_DIR=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$SELF_DIR/../.." && pwd)
AGENT="$ROOT/os-build/board/aetheros/overlay/usr/bin/aether-agent"
VERBOSE=${1:-}

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok %2d - %s\n' "$((pass + fail))" "$1"; }
bad() { fail=$((fail + 1)); printf 'not ok %2d - %s\n' "$((pass + fail))" "$1"; [ -n "${2:-}" ] && printf '         %s\n' "$2"; }

T=$(mktemp -d "${TMPDIR:-/tmp}/aether-agent-selfcheck.XXXXXX")
READER=""
TICKER=""
cleanup() {
    [ -n "$READER" ] && kill "$READER" 2>/dev/null
    [ -n "$TICKER" ] && kill "$TICKER" 2>/dev/null
    wait 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT HUP INT TERM

# --- 1. parse --------------------------------------------------------------
printf '=== aether-agent-selfcheck ===\n'
if sh -n "$AGENT" 2>"$T/parse.err"; then
    ok "sh -n os-build/board/aetheros/overlay/usr/bin/aether-agent"
else
    bad "the overlay script does not parse" "$(cat "$T/parse.err")"
fi
if bash -n "$SELF_DIR/aether-agent-selfcheck.sh" 2>"$T/self.err"; then
    ok "bash -n os-build/scripts/aether-agent-selfcheck.sh"
else
    bad "the self-check does not parse" "$(cat "$T/self.err")"
fi

# --- 2. --list covers R01..R20 exactly ------------------------------------
LIST_OUT=$("$AGENT" --list 2>&1 || true)
EXPECTED=$(for n in $(seq 1 20); do printf 'R%02d\n' "$n"; done)
GOT=$(printf '%s\n' "$LIST_OUT" | sed -n 's/^\(R[0-9][0-9]\)  .*/\1/p')
if [ "$GOT" = "$EXPECTED" ]; then
    ok "--list names R01..R20 once each, in order"
else
    bad "--list does not cover R01..R20 exactly" "got: $(printf '%s' "$GOT" | tr '\n' ' ')"
fi
NAMES=$(printf '%s\n' "$LIST_OUT" | sed -n 's/^R[0-9][0-9]  //p' | grep -c . || true)
if [ "$NAMES" -eq 20 ]; then ok "--list prints a name for every row"; else bad "--list has $NAMES names, want 20"; fi

# --- 3. argument parsing ---------------------------------------------------
"$AGENT" --definitely-not-an-option >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 2 ]; then ok "an unknown option exits 2"; else bad "an unknown option exited $rc, want 2"; fi
"$AGENT" --only R99 >/dev/null 2>&1
rc=$?
if [ "$rc" -eq 2 ]; then ok "an unknown --only id exits 2"; else bad "--only R99 exited $rc, want 2"; fi

# --- fixture device -------------------------------------------------------
BIN="$T/bin"; mkdir -p "$BIN"
LOG="$T/session.log"; HEALTH="$T/health.log"
FIFO="$T/agent.fifo"; CMDLOG="$T/commands.log"; FRAME="$T/frame.ppm"
CG="$T/cg"; SYS="$T/sys/class/backlight/intel_backlight"
mkdir -p "$CG" "$SYS"
printf '400\n' >"$SYS/brightness"
printf '1000\n' >"$SYS/max_brightness"
: >"$LOG"
: >"$CMDLOG"
printf 'aether-desktop-health[42]: desktop evidence is healthy (checks=9)\n' >"$HEALTH"

cat >"$BIN/journalctl" <<'SH'
#!/bin/sh
unit=aether-session
for a in "$@"; do
    case "$a" in
        aether-desktop-health) unit=aether-desktop-health ;;
        aether-session) unit=aether-session ;;
    esac
done
if [ "$unit" = aether-desktop-health ]; then
    cat "$FIXTURE/health.log"
else
    cat "$FIXTURE/session.log"
fi
SH

cat >"$BIN/aether-boot-switch" <<'SH'
#!/bin/sh
cat <<EOF
AetherOS boot switch
  BootCurrent : 0001
  BootNext    : none (none)
  BootOrder   : 0001,0000
  Mode        : default (BootOrder governs)
  Entries     :
    0000 on AetherOS
    0001 on Ubuntu
EOF
exit 0
SH

cat >"$BIN/aether-freezer" <<'SH'
#!/bin/sh
cmd=${1:-}
case "$cmd" in
    status)
        echo "aether-freezer: 0 apps, idle 0s"
        exit 0
        ;;
    freeze|thaw)
        id=${2:?id}
        root=${AETHER_FREEZER_CGROUP_ROOT:?root}
        val=1
        [ "$cmd" = thaw ] && val=0
        mkdir -p "$root/$id"
        printf '%s\n' "$val" >"$root/$id/cgroup.freeze"
        echo "state=$( [ "$val" = 1 ] && echo frozen || echo thawed ) reason=manual"
        exit 0
        ;;
esac
exit 2
SH
chmod +x "$BIN/journalctl" "$BIN/aether-boot-switch" "$BIN/aether-freezer"

# The fake compositor: consume one protocol line, echo the same ack the real
# compositor logs, then append the effect markers the check under test needs.
cat >"$BIN/fixture-compositor" <<'SH'
#!/bin/sh
LOG=${FIXTURE:?}/session.log
CMDLOG=${FIXTURE:?}/commands.log
px=0; py=0; menu=0; tray=0; inapp=0; downs=0; startmenu=0
rows="About AetherOS|Settings…|Lock Screen|Sleep|Restart…|Shut Down…"
mark() { printf '%s\n' "$*" >>"$LOG"; }
summary() { mark "AETHER_COMPOSITOR_PRESENT_SUMMARY: window_ms=5000 presents=$1 fps=12.0 empty=3 full=0 avg_render_ms=1.0 max_render_ms=2.0 motions=0 buttons=0"; }
while IFS= read -r line; do
    printf '%s\n' "$line" >>"$CMDLOG"
    verb=${line%% *}
    rest=""
    [ "$verb" != "$line" ] && rest=${line#* }
    mark "AETHER_COMPOSITOR_AGENT: cmd=$verb state=ok"
    case "$verb" in
        ping) : ;;
        move) px=${rest%% *}; py=${rest#* } ;;
        click)
            b=${rest:-1}
            if [ "$b" = 3 ]; then
                mark "AETHER_COMPOSITOR_CONTEXT: target=desktop x=$px y=$py surface=aether-shell-background"
                mark "AETHER_SHELL_CONTEXT: target=desktop action=open x=$px y=$py rows=2"
            elif [ "$py" -ge 1000 ]; then
                mark "AETHER_SHELL_ACTIVATE: surface=dock item=terminal"
                mark "AETHER_COMPOSITOR_CLIENT_MAPPED"
                mark "AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel"
                inapp=1
            elif [ "$py" -lt 28 ] && [ "$px" -lt 40 ]; then
                if [ "$startmenu" = 1 ]; then
                    startmenu=0
                    mark "AETHER_SHELL_START_MENU: action=close"
                else
                    startmenu=1
                    mark "AETHER_SHELL_START_MENU: action=open"
                fi
            elif [ "$py" -lt 28 ] && [ "$px" -ge 90 ] && [ "$px" -le 420 ]; then
                if [ "$menu" = 1 ]; then
                    menu=0
                    mark "AETHER_SHELL_MENU: menu=AetherOS action=close"
                else
                    menu=1; downs=0
                    mark "AETHER_SHELL_MENU: menu=AetherOS action=open"
                fi
            elif [ "$py" -lt 28 ] && [ "$px" -gt 1600 ]; then
                tray=1
                mark "AETHER_SHELL_TRAY: item=sound action=open"
            elif [ "$menu" = 1 ] && [ "$py" -ge 28 ] && [ "$py" -lt 268 ] \
                    && [ "$px" -ge 90 ] && [ "$px" -lt 450 ]; then
                # The first row of the dropdown panel (240 px wide, 28 px rows,
                # 4 px padding) is centred at y=46: the click-row path R05 uses.
                row=$(( (py - 32) / 28 ))
                item=$(printf '%s' "$rows" | cut -d'|' -f$((row + 1)))
                [ -n "$item" ] || item="About AetherOS"
                mark "AETHER_SHELL_MENU: menu=AetherOS item=$item action=about"
                menu=0
            elif [ "$px" -gt 1700 ] && [ "$px" -lt 1800 ] && [ "$py" -gt 250 ] && [ "$py" -lt 300 ]; then
                printf '1000\n' >"${FIXTURE:?}/sys/class/backlight/intel_backlight/brightness"
                mark "AETHER_SHELL_BRIGHTNESS: value=100 result=external"
            elif [ "$tray" = 1 ] && [ "$px" -lt 400 ] && [ "$py" -gt 400 ]; then
                tray=0
                mark "AETHER_SHELL_DISMISS: source=desktop closed=overlay=control-center"
            fi
            ;;
        key)
            code=$rest
            case "$code" in
                1) menu=0; tray=0 ;;
                28)
                    if [ "$menu" = 1 ]; then
                        mark "AETHER_SHELL_MENU: menu=AetherOS item=About AetherOS action=about"
                        menu=0
                    fi
                    ;;
                57)
                    mark "AETHER_COMPOSITOR_FOCUS: surface=aether-shell-launcher reason=layer"
                    mark "AETHER_SHELL_START_MENU: action=open"
                    ;;
                108)
                    if [ "$menu" = 1 ]; then
                        downs=$((downs + 1))
                        item=$(printf '%s' "$rows" | cut -d'|' -f"$downs")
                        [ -n "$item" ] || item="Shut Down…"
                        mark "AETHER_SHELL_MENU: menu=AetherOS item=$item action=highlight"
                    fi
                    ;;
            esac
            ;;
        dump)
            if command -v python3 >/dev/null 2>&1; then
                python3 - "$rest" <<'PY'
import sys
p = sys.argv[1]
W, H = 1920, 1080
buf = bytearray(W * H * 3)
def px(x, y, r, g, b):
    o = (y * W + x) * 3
    buf[o], buf[o+1], buf[o+2] = r, g, b
x0, y0 = (W - 640) // 2, (H - 420) // 2
for i in range(8):
    for y in range(y0 + 40 + i * 40, y0 + 43 + i * 40):
        for x in range(x0 + 40, x0 + 600):
            px(x, y, 240, 240, 240)
dx0 = (W - 720) // 2
for i, c in enumerate([(80, 140, 255), (80, 220, 140), (255, 180, 80), (170, 120, 255)]):
    tx = dx0 + 261 + i * 66
    for x in range(tx - 24, tx + 24):
        for y in range(H - 64 + 8, H - 64 + 56):
            px(x, y, *c)
with open(p, "wb") as f:
    f.write(b"P6\n%d %d\n255\n" % (W, H))
    f.write(buf)
PY
            fi
            ;;
    esac
done
SH
chmod +x "$BIN/fixture-compositor"

mkfifo "$FIFO"
export FIXTURE="$T"
# A FIFO reader sees EOF when the agent closes its end, so reopen it for the
# next run instead of letting the fixture die after one invocation.
(
    trap 'kill "$child" 2>/dev/null; exit 0' TERM INT
    while :; do
        "$BIN/fixture-compositor" <"$FIFO" &
        child=$!
        wait "$child"
        sleep 0.1
    done
) &
READER=$!
(
    while :; do
        sleep 2
        printf 'AETHER_COMPOSITOR_PRESENT_SUMMARY: window_ms=2000 presents=60 fps=30.0 empty=3 full=0 avg_render_ms=1.0 max_render_ms=2.0 motions=0 buttons=0\n' >>"$LOG"
    done
) &
TICKER=$!

agent_env() {
    FIXTURE="$T" \
    PATH="$BIN:$PATH" \
    AETHER_AGENT_FIFO="$FIFO" \
    AETHER_AGENT_JOURNAL_CMD="journalctl -b -u aether-session --no-pager -o cat" \
    AETHER_AGENT_FIXTURE_LOG=1 \
    AETHER_AGENT_HEALTH_CMD="journalctl -b -u aether-desktop-health --no-pager -o cat" \
    AETHER_AGENT_SYSFS="$T" \
    AETHER_AGENT_BOOT_SWITCH="$BIN/aether-boot-switch" \
    AETHER_AGENT_FREEZER="$BIN/aether-freezer" \
    AETHER_AGENT_CGROUP_ROOT="$CG" \
    AETHER_AGENT_TIMEOUT=2 \
    AETHER_AGENT_IDLE_WAIT=6 \
    AETHER_AGENT_DUMP="$FRAME" \
    "$@"
}

# --- 3b. --only runs only the named checks --------------------------------
ONLY_OUT=$(agent_env "$AGENT" --only R03,R04 2>&1 || true)
if printf '%s\n' "$ONLY_OUT" | grep -q '^PASS  R03' && printf '%s\n' "$ONLY_OUT" | grep -q '^PASS  R04'; then
    ok "--only R03,R04 runs and passes those two"
else
    bad "--only R03,R04 did not pass" "$(printf '%s\n' "$ONLY_OUT" | tail -3)"
fi
if printf '%s\n' "$ONLY_OUT" | grep -q 'R01'; then
    bad "--only R03,R04 also ran R01"
else
    ok "--only R03,R04 leaves R01 out"
fi

# --- 4. the full fixture run ---------------------------------------------
: >"$LOG"
: >"$CMDLOG"
printf '400\n' >"$SYS/brightness"
RUN_OUT=$(agent_env "$AGENT" 2>&1)
RUN_RC=$?
if [ "$VERBOSE" = "-v" ]; then printf '%s\n' "$RUN_OUT"; fi
printf '%s\n' "$RUN_OUT" >"$T/run.out"

VERDICT=$(printf '%s\n' "$RUN_OUT" | grep '^AETHER_AGENT: passed=' | tail -1)
if [ "$RUN_RC" -eq 0 ]; then ok "the fixture run exits 0"; else bad "the fixture run exited $RUN_RC"; fi
if [ "$VERDICT" = "AETHER_AGENT: passed=15 failed=0 skipped=5" ]; then
    ok "the fixture run reports passed=15 failed=0 skipped=5 (live-only stall/soak checks)"
else
    bad "unexpected verdict" "$VERDICT"
fi
if printf '%s\n' "$RUN_OUT" | grep -q '^FAIL'; then
    bad "the fixture run printed FAIL rows" "$(printf '%s\n' "$RUN_OUT" | grep '^FAIL' | head -3)"
else
    ok "the fixture run printed no FAIL rows"
fi
if printf '%s\n' "$RUN_OUT" | grep -q '^PASS  R01'; then
    ok "R01 pointer-latency assertions run against the fixture log"
else
    bad "R01 did not pass against the fixture"
fi

# --- 5. only protocol verbs were written ---------------------------------
INVALID=$(awk 'NF && $1 != "move" && $1 != "click" && $1 != "key" && $1 != "keydown" \
    && $1 != "keyup" && $1 != "dump" && $1 != "ping" && $1 != "sleep" { print }' "$CMDLOG")
if [ -z "$INVALID" ]; then
    ok "every command written is a documented protocol verb ($(wc -l <"$CMDLOG" | tr -d ' ') commands)"
else
    bad "the runner wrote an undocumented command" "$(printf '%s\n' "$INVALID" | head -3)"
fi

# The backlight must be restored even though the check changed it.
if [ "$(tr -d ' \n' <"$SYS/brightness")" = 400 ]; then
    ok "R07 restored the backlight value"
else
    bad "the backlight was left at $(cat "$SYS/brightness"), want 400"
fi

# --- verdict --------------------------------------------------------------
echo
if [ "$fail" -ne 0 ]; then
    echo "=== aether-agent-selfcheck: FAILED ($fail case(s), log $T/run.out) ==="
    # Keep the temp tree for diagnosis on failure.
    trap - EXIT
    [ -n "$READER" ] && kill "$READER" 2>/dev/null
    [ -n "$TICKER" ] && kill "$TICKER" 2>/dev/null
    exit 1
fi
echo "=== aether-agent-selfcheck: PASS ($pass cases) ==="
exit 0
