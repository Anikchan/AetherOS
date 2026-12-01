#!/bin/sh
# taskmanager-accuracy-selftest.sh — prove the Activity Manager's resource
# numbers are measurements, not guesses.
#
# What it covers (the owner's requirement: "a task manager with accurate
# resource utilization details"):
#
#   1. --accuracy-contract publishes the CPU formula, the tick rate, the memory
#      sources, the frozen source and the sort keys (what "accurate" means).
#   2. --json carries the same formula *with the window it was measured over*,
#      plus RSS and PSS per row.
#   3. A process that pins one core reads 100 % ± 10 points, measured through
#      the shipped sampler over a real 1 s window.
#   4. The memory column matches the child's own VmRSS within 5 %.
#   5. A frozen cgroup shows up on the row (cgroup.freeze = 1), because a frozen
#      app is otherwise invisible.
#   6. --sort memory orders by memory, the text footer states the formula, and
#      the CSV export carries the new columns.
#
# Two hosts, one script, one code path: every case runs the shipped binary. Only
# the roots differ.
#   * Linux: --proc-root /proc --sys-root /sys, i.e. the live kernel.
#   * A host without /proc (the macOS dev machine): --proc-root <fixture>, with
#     a ticker that advances the fixture's utime at the kernel's 100 Hz, so the
#     sampler still measures a delta over a window instead of reading a constant.
#
# Usage: os-build/test/taskmanager-accuracy-selftest.sh
# Exit: 0 all cases pass, 1 a case failed.

set -u

SELF_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO=$(CDPATH= cd -- "$SELF_DIR/../.." && pwd)
BIN="$REPO/target/debug/aether-taskmanager"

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
    return 0
}

expect_has() { # desc text needle
    if printf '%s\n' "$2" | grep -Fq -- "$3"; then ok "$1"; else bad "$1" "missing [$3]"; fi
}

# json_pid_field JSON PID FIELD — one field of one row, empty when absent.
json_pid_field() {
    printf '%s' "$1" | python3 -c '
import json, sys
payload = json.load(sys.stdin)
pid, field = int(sys.argv[1]), sys.argv[2]
for row in payload.get("rows", []):
    if row.get("pid") == pid:
        value = row.get(field)
        print("" if value is None else value)
        break
' "$2" "$3"
}

# json_accuracy JSON FIELD
json_accuracy() {
    printf '%s' "$1" | python3 -c '
import json, sys
print(json.load(sys.stdin)["accuracy"][sys.argv[1]])
' "$2"
}

within() { # value expected tolerance
    python3 -c "import sys; sys.exit(0 if abs(float('$1') - float('$2')) <= float('$3') else 1)"
}

within_percent() { # value expected fraction
    python3 -c "
import sys
value, expected, fraction = float('$1'), float('$2'), float('$3')
sys.exit(0 if expected > 0 and abs(value - expected) / expected <= fraction else 1)"
}

T=""
TICKER=""
CHILD=""
cleanup() {
    [ -n "$TICKER" ] && kill "$TICKER" 2>/dev/null
    [ -n "$CHILD" ] && kill "$CHILD" 2>/dev/null
    [ -n "$T" ] && rm -rf "$T"
    wait 2>/dev/null
    return 0
}
trap cleanup EXIT INT TERM

printf 'taskmanager-accuracy-selftest: building aether-taskmanager\n'
# Always build: a stale target/debug binary would test last week's sampler.
if ! ( cd "$REPO" && cargo build -q -p aether-taskmanager ); then
    echo "FAIL: cargo build -p aether-taskmanager" >&2
    exit 1
fi
T=$(mktemp -d "${TMPDIR:-/tmp}/aether-tm-accuracy.XXXXXX")

# ---------------------------------------------------------------------------
# 1. The contract: what "accurate" means, published for the shell
# ---------------------------------------------------------------------------
CONTRACT=$("$BIN" --accuracy-contract)
expect_has "--accuracy-contract states the CPU formula" "$CONTRACT" "utime+stime"
expect_has "--accuracy-contract states the one-core convention" "$CONTRACT" "one busy core reads 100 %"
expect_has "--accuracy-contract names the process memory sources" "$CONTRACT" "smaps_rollup"
expect_has "--accuracy-contract names meminfo" "$CONTRACT" "/proc/meminfo MemTotal and MemAvailable"
expect_has "--accuracy-contract names the cgroup memory files" "$CONTRACT" "memory.current"
expect_has "--accuracy-contract names the frozen marker" "$CONTRACT" "cgroup.freeze"
expect_has "--accuracy-contract publishes the sort keys" "$CONTRACT" '"cpu",'
expect_has "--accuracy-contract publishes the window" "$CONTRACT" '"sample_window_secs": 1.0'

# ---------------------------------------------------------------------------
# 2. Choose the roots and the loaded process
# ---------------------------------------------------------------------------
LOAD_PID=""
EXPECTED_RSS=""
EXPECTED_PSS=""

if [ -e /proc/self/stat ]; then
    HOST=live
    PROC_ROOT=/proc
    SYS_ROOT=/sys
    echo "host: Linux /proc — measuring the live kernel"
    /bin/sh -c 'while :; do :; done' &
    LOAD_PID=$!
    CHILD=$LOAD_PID
    sleep 0.2
else
    HOST=fixture
    PROC_ROOT="$T/proc"
    SYS_ROOT="$T/sys"
    echo "host: $(uname -s) without /proc — measuring the shipped sampler over a fixture tree"
    mkdir -p "$PROC_ROOT/424242" "$SYS_ROOT/fs/cgroup"
    mkdir -p "$SYS_ROOT/fs/cgroup/aether.slice/aether-apps.slice/aether-app-fixture.scope"
    LOAD_PID=424242
    # The fixture child: 8 MiB resident, 6 MiB unique (PSS), frozen cgroup.
    printf 'Uid:\t1000\t1000\t1000\t1000\nVmRSS:\t  8388608 kB\nThreads:\t1\nvoluntary_ctxt_switches:\t0\n' \
        > "$PROC_ROOT/424242/status"
    printf '00400000-7ffd0000 r-xp 00000000 00:00 0\nRss:  8388608 kB\nPss:  6291456 kB\n' \
        > "$PROC_ROOT/424242/smaps_rollup"
    printf 'fixture-load --busy' > "$PROC_ROOT/424242/cmdline"
    printf '0::/aether.slice/aether-apps.slice/aether-app-fixture.scope\n' \
        > "$PROC_ROOT/424242/cgroup"
    printf '1\n' \
        > "$SYS_ROOT/fs/cgroup/aether.slice/aether-apps.slice/aether-app-fixture.scope/cgroup.freeze"
    printf '67108864\n' > "$SYS_ROOT/fs/cgroup/memory.current"
    printf 'max\n' > "$SYS_ROOT/fs/cgroup/memory.max"
    printf 'MemTotal:       16384000 kB\nMemAvailable:    8192000 kB\nCached:\t2048000 kB\n' \
        > "$PROC_ROOT/meminfo"
    printf 'cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\n' > "$PROC_ROOT/stat"
    printf '12345.67 89012.34\n' > "$PROC_ROOT/uptime"
    EXPECTED_RSS=$((8388608 * 1024))
    EXPECTED_PSS=$((6291456 * 1024))
    # The ticker derives utime from its own monotonic clock at exactly 100 Hz, so
    # the fixture's CPU share is one full core no matter how long the window runs
    # or how much a sleep overshoots: delta ticks = 100 × window, ±1.
    python3 - "$PROC_ROOT/424242/stat" <<'PY' &
import os, sys, time
path = sys.argv[1]
start = time.monotonic()
while time.monotonic() - start < 60:
    ticks = int((time.monotonic() - start) * 100)
    tmp = path + ".tmp"
    with open(tmp, "w") as handle:
        handle.write(
            "424242 (fixture-load) R 1 424242 424242 0 -1 0 0 0 0 0 %d 0 0 0 20 0 1 0 0 0\n" % ticks
        )
    os.replace(tmp, path)
    time.sleep(0.01)
PY
    TICKER=$!
    sleep 0.2
fi

# ---------------------------------------------------------------------------
# 3. One sampled snapshot through the shipped sampler
# ---------------------------------------------------------------------------
JSON=$("$BIN" --once --json --sample-window 1 --proc-root "$PROC_ROOT" --sys-root "$SYS_ROOT" 2>/dev/null)

CPU=$(json_pid_field "$JSON" "$LOAD_PID" cpu_percent)
RSS=$(json_pid_field "$JSON" "$LOAD_PID" memory_rss_bytes)
PSS=$(json_pid_field "$JSON" "$LOAD_PID" memory_pss_bytes)
FROZEN=$(json_pid_field "$JSON" "$LOAD_PID" cgroup_frozen)
WINDOW=$(json_accuracy "$JSON" window_secs)
FORMULA=$(json_accuracy "$JSON" cpu_formula)

expect_has "--json states the formula with the measured window" "$FORMULA" "utime+stime"
if [ -n "$WINDOW" ] && within "$WINDOW" 1.0 0.35; then
    ok "--json reports the measured window ($WINDOW s, expected 1.0 ± 0.35)"
else
    bad "--json reports a measured window" "got [$WINDOW]"
fi

if [ -n "$CPU" ] && within "$CPU" 100 10; then
    ok "a process pinning one core reads $CPU % (expected 100 ± 10)"
else
    bad "a process pinning one core reads 100 % ± 10" "got [$CPU] over $WINDOW s"
fi

if [ -n "$RSS" ]; then
    if [ "$HOST" = fixture ]; then
        OWN=$EXPECTED_RSS
    else
        OWN=$(awk '/^VmRSS:/ {print $2}' "/proc/$LOAD_PID/status" 2>/dev/null)
        OWN=$((OWN * 1024))
    fi
    if [ "$OWN" -gt 0 ] && within_percent "$RSS" "$OWN" 0.05; then
        ok "RSS $RSS matches the child's own VmRSS ($OWN) within 5 %"
    else
        bad "RSS matches the child's own figure within 5 %" "sampled [$RSS], child [$OWN]"
    fi
else
    bad "the sampler reported RSS" "no row for pid $LOAD_PID"
fi

if [ "$HOST" = fixture ]; then
    if [ "$PSS" = "$EXPECTED_PSS" ]; then
        ok "PSS comes from smaps_rollup and is charged over RSS"
    else
        bad "PSS comes from smaps_rollup" "got [$PSS], expected [$EXPECTED_PSS]"
    fi
    case "$FROZEN" in
        True|true) ok "a frozen cgroup reads cgroup_frozen = true on the row" ;;
        *) bad "a frozen cgroup is visible on the row" "got [$FROZEN]" ;;
    esac
    expect_has "the cgroup memory block is reported" "$JSON" '"cgroup_memory"'
    expect_has "memory.max = max reports no limit" "$JSON" '"max_bytes": null'
else
    # A live kernel needs a writable cgroup to freeze: root only, so the frozen
    # assertion on this host is the one in tests/accuracy.rs (fixture) and the
    # device round. Say so instead of pretending it passed.
    echo "skipped: live cgroup.freeze assertion needs a writable cgroup (root); fixture + unit tests cover it"
fi

# ---------------------------------------------------------------------------
# 4. Sorting, the footer sentence and the export columns
# ---------------------------------------------------------------------------
TOP=$("$BIN" --once --limit 1 --sample-window 1 --sort memory \
    --proc-root "$PROC_ROOT" --sys-root "$SYS_ROOT" 2>/dev/null)
expect_has "--sort memory names a Memory column with PSS/RSS" "$TOP" "Memory PSS/RSS"
expect_has "the text footer states the formula" "$TOP" "cpu% = "
expect_has "the text footer states the convention" "$TOP" "one busy core reads 100 %"
expect_has "the text footer names the memory sources" "$TOP" "smaps_rollup"

MEM_TOP=$(json_pid_field \
    "$("$BIN" --once --json --sample-window 0 --sort memory --proc-root "$PROC_ROOT" --sys-root "$SYS_ROOT" 2>/dev/null)" \
    "$LOAD_PID" memory_rss_bytes)
if [ -n "$MEM_TOP" ]; then
    ok "--sort memory keeps the loaded process in the report"
else
    bad "--sort memory keeps the loaded process in the report" "no row for $LOAD_PID"
fi

"$BIN" --once --sample-window 0 --export "$T/rows.csv" --format csv \
    --proc-root "$PROC_ROOT" --sys-root "$SYS_ROOT" > /dev/null 2>&1
HEADER=$(head -1 "$T/rows.csv" 2>/dev/null)
expect_has "--export csv carries cpu_percent" "$HEADER" "cpu_percent"
expect_has "--export csv carries memory_rss_bytes" "$HEADER" "memory_rss_bytes"
expect_has "--export csv carries memory_pss_bytes" "$HEADER" "memory_pss_bytes"
expect_has "--export csv carries cgroup_frozen" "$HEADER" "cgroup_frozen"

printf '\n%s: %d passed, %d failed\n' "taskmanager-accuracy-selftest" "$pass" "$fail"
[ "$fail" -eq 0 ] || exit 1
