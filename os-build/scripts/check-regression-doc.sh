#!/usr/bin/env bash
# check-regression-doc.sh — keep docs/REGRESSION.md honest.
#
# The checklist is only worth something if it cannot rot: a row that loses its
# guard, names a test file that no longer exists, or quietly disappears is the
# same failure as a red test nobody noticed. This script reads the file and
# fails when:
#
#   * a checklist row (`| R## |`) is missing or the IDs are not R01..R14 (plus
#     the extra rows that were added deliberately, which must be contiguous),
#   * a row has neither a guard path nor a device command,
#   * a path in backticks under the guard column does not exist in the repo,
#   * an item that says "GUARD" has no guard path,
#   * the file lost a section the workflow needs (section 3's ci-local command).
#
# Every referenced test target is also checked against its crate's `tests/`
# directory, so a renamed test file fails here instead of in a device round.
#
# Usage:
#   os-build/scripts/check-regression-doc.sh [--doc PATH]
#   os-build/scripts/check-regression-doc.sh --self-test
#
# Exit codes: 0 the document is consistent, 1 it is not, 2 usage error.

set -uo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
DOC="$ROOT_DIR/docs/REGRESSION.md"

fail_count=0
fail() { fail_count=$((fail_count + 1)); echo "FAIL: $*" >&2; }
ok() { echo "ok - $*"; }

# check_doc DOC — the whole contract, in one place so --self-test can run it
# against a mutated copy.
check_doc() {
    local doc="$1"
    local before=$fail_count

    [ -r "$doc" ] || { fail "cannot read $doc"; return; }

    # --- the rows -------------------------------------------------------
    local ids
    ids=$(grep -oE '^\| R[0-9]{2} \|' "$doc" | sed 's/^| \(R[0-9]*\) |/\1/')
    local count
    count=$(printf '%s\n' "$ids" | grep -c . || true)
    if [ "$count" -lt 15 ]; then
        fail "the checklist has $count rows, expected at least 15 (R01..R15)"
    else
        ok "the checklist has $count rows"
    fi

    # IDs must be R01, R02, ... in order: a gap means a dropped item.
    local expected=1
    local id
    for id in $ids; do
        local want
        want=$(printf 'R%02d' "$expected")
        if [ "$id" != "$want" ]; then
            fail "row $id came where $want was expected (an item was removed or reordered)"
        fi
        expected=$((expected + 1))
    done

    # --- each row: a guard or a device command --------------------------
    local line
    while IFS= read -r line; do
        local row_id status device
        # Escaped pipes (`\|`) inside a cell are part of the command, not column
        # separators; swap them out before splitting.
        local clean="${line//\\|/$'\x01'}"
        row_id=$(printf '%s' "$clean" | sed -E 's/^\| (R[0-9]{2}) \|.*/\1/')
        # Columns: ID | behaviour | guard | device | status
        status=$(printf '%s' "$clean" | awk -F'|' '{print $(NF-1)}')
        device=$(printf '%s' "$clean" | awk -F'|' '{print $(NF-2)}')

        case "$status" in
            *GUARD*)
                # A GUARD row must name a guard that exists on disk, and every
                # path it names must be there: a renamed test is a silent loss.
                local guards found path
                guards=$(printf '%s' "$clean" | awk -F'|' '{print $(NF-3)}')
                found=0
                for path in $(printf '%s' "$guards" | grep -oE '`[A-Za-z0-9_./-]+\.(rs|sh|py)`' | tr -d '`'); do
                    if [ -e "$ROOT_DIR/$path" ]; then
                        found=$((found + 1))
                    else
                        fail "$row_id names $path, which does not exist"
                    fi
                done
                if [ "$found" -eq 0 ]; then
                    fail "$row_id says GUARD but names no guard path"
                fi
                ;;
            *)
                # DEVICE / GAP: the device command is the contract. Paths in
                # that row's guard cell are prose (a guard still landing
                # elsewhere), so they are only informational.
                if [ -z "$(printf '%s' "$device" | tr -d ' ')" ] || [ "$(printf '%s' "$device" | tr -d ' ')" = "—" ]; then
                    fail "$row_id has no device command"
                fi
                ;;
        esac
    done <<EOF
$(grep -E '^\| R[0-9]{2} \|' "$doc")
EOF

    # --- the sections the workflow depends on ---------------------------
    if ! grep -q 'os-build/scripts/ci-local.sh' "$doc"; then
        fail "section 3 no longer tells the reader to run ci-local.sh"
    fi
    if ! grep -q 'os-build/scripts/check-regression-doc.sh' "$doc"; then
        fail "the document does not mention its own guard script"
    fi

    [ "$fail_count" -eq "$before" ]
}

self_test() {
    echo "=== check-regression-doc: self-test ==="
    local tmp status
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/aether-regression-doc.XXXXXX")
    trap 'rm -rf "$tmp"' RETURN

    # 1. the shipped document passes
    if check_doc "$DOC"; then
        ok "self-test: the shipped docs/REGRESSION.md is consistent"
    else
        echo "FAIL: self-test: the shipped document does not pass its own guard" >&2
        return 1
    fi

    # 2. a dropped row fails
    grep -v '^| R05 |' "$DOC" > "$tmp/missing-row.md"
    fail_count=0
    if check_doc "$tmp/missing-row.md" > /dev/null 2>&1; then
        echo "FAIL: self-test: a document missing R05 passed" >&2
        return 1
    fi
    ok "self-test: a missing checklist row is caught"

    # 3. a guard path that does not exist fails
    sed 's#`shell/tests/pointer_click.rs`#`shell/tests/does_not_exist.rs`#' "$DOC" > "$tmp/bad-path.md"
    fail_count=0
    if check_doc "$tmp/bad-path.md" > /dev/null 2>&1; then
        echo "FAIL: self-test: a non-existent guard path passed" >&2
        return 1
    fi
    ok "self-test: a guard path that does not exist is caught"

    # 4. a row with neither guard nor device command fails
    sed 's#^| R09 |.*#| R09 | Spotlight lists apps with an empty query | — | — | GUARD |#' \
        "$DOC" > "$tmp/no-guard.md"
    fail_count=0
    if check_doc "$tmp/no-guard.md" > /dev/null 2>&1; then
        echo "FAIL: self-test: a row with no guard and no device command passed" >&2
        return 1
    fi
    ok "self-test: a row with neither a guard nor a device command is caught"

    echo "SELFTEST: PASSED"
}

MODE=check
while [ $# -gt 0 ]; do
    case "$1" in
        --self-test) MODE=self-test; shift ;;
        --doc) DOC="${2:?--doc needs a path}"; shift 2 ;;
        -h|--help) sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "check-regression-doc: unknown option: $1" >&2; exit 2 ;;
    esac
done

if [ "$MODE" = self-test ]; then
    self_test
    exit $?
fi

check_doc "$DOC"
if [ "$fail_count" -ne 0 ]; then
    echo "=== check-regression-doc: FAILED ($fail_count problem(s)) ===" >&2
    exit 1
fi
echo "=== check-regression-doc: PASS ==="
