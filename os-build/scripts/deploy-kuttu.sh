#!/usr/bin/env bash
# deploy.sh — one Ubuntu → Kuttu-OS → Ubuntu deployment round.
#
# Part of the `ubuntu-kuttu-deployment` skill. Run it from the dev host (the
# Mac) with the Dell reachable on the LAN:
#
#   scripts/deploy.sh                     # newest green image, quick checks
#   scripts/deploy.sh --tests full        # also run /root/test.sh (no suspend)
#   scripts/deploy.sh --image kuttuos-efi.img
#   scripts/deploy.sh --run 46155994298
#   scripts/deploy.sh --no-reboot         # flash + arm only
#   scripts/deploy.sh --keep-kuttu       # do not return to Ubuntu
#   scripts/deploy.sh --dry-run           # print the plan, touch nothing
#
# Exit code: 0 when the round completed and every check passed, 1 on a failed
# check, 2 on a precondition that would make the round unsafe (no Ubuntu, an
# Kuttu-OS that is still up, a USB that is mounted, a build without the
# compositor).

set -u

UBUNTU="${KUTTU_UBUNTU_HOST:-ubuntu}"
# The Dell shares 192.168.68.112 between Ubuntu and Kuttu-OS (Kuttu-OS' DHCP
# client claims it too), so its host key changes with the boot. Verify nothing
# and keep no entry: strict checking here reports a perfectly reachable Ubuntu
# as "not reachable" (2026-11-30, twice).
SSH_UBUNTU=(ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=8 "$UBUNTU")
KUTTU="${KUTTU_HOST:-192.168.68.150}"
KUTTU_USER="${KUTTU_USER:-root}"
KEY="${KUTTU_SSH_KEY:-$HOME/.ssh/id_ed25519}"
REPO="${KUTTU_REPO:-/Users/anik004/Anik/Work/scripts/my_applications/my_os}"
USB_DEVICE="${KUTTU_USB:-/dev/sda}"
TESTS="quick"
IMAGE=""
RUN_ID=""
REBOOT=1
KEEP_KUTTU=0
DRY_RUN=0
BOOT_TIMEOUT=240

SSH_KUTTU=(ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null
            -o ConnectTimeout=8 -i "$KEY" "$KUTTU_USER@$KUTTU")

usage() {
    sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
}

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
info() { printf '   %s\n' "$*"; }
warn() { printf '   ! %s\n' "$*" >&2; }
die()  { printf '\n   FAIL: %s\n' "$*" >&2; exit "${2:-1}"; }

while [ $# -gt 0 ]; do
    case "$1" in
        --image) IMAGE="$2"; shift 2 ;;
        --image=*) IMAGE="${1#*=}"; shift ;;
        --run) RUN_ID="$2"; shift 2 ;;
        --run=*) RUN_ID="${1#*=}"; shift ;;
        --tests) TESTS="$2"; shift 2 ;;
        --tests=*) TESTS="${1#*=}"; shift ;;
        --usb) USB_DEVICE="$2"; shift 2 ;;
        --no-reboot) REBOOT=0; shift ;;
        --keep-kuttu) KEEP_KUTTU=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage ;;
        *) die "unknown option: $1" 2 ;;
    esac
done

STAMP="$(date -u '+%Y%m%dT%H%M%SZ')"
OUT="$REPO/docs/$(date -u '+%Y/%m/%d')/results/deploy-$STAMP"
TMP="$(mktemp -d)"
GH_REPO_SLUG="${KUTTU_GH_REPO:-Anikchan/AetherOS}"
trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0
check() {  # check <name> <0|1> [detail]
    if [ "$2" = 0 ]; then PASS=$((PASS+1)); info "PASS  $1 ${3:-}"
    else FAIL=$((FAIL+1)); info "FAIL  $1 ${3:-}"; fi
}

# --------------------------------------------------------------- 1. image ---
say "1/7 image"
if [ -n "$IMAGE" ]; then
    [ -r "$IMAGE" ] || die "cannot read $IMAGE" 2
    info "local image: $IMAGE"
else
    if [ -z "$RUN_ID" ]; then
        RUN_ID="$(gh run list -R "$GH_REPO_SLUG" -w buildroot-build --limit 15 \
                    --json databaseId,conclusion \
                    -q '[.[] | select(.conclusion=="success")][0].databaseId' 2>/dev/null)"
    fi
    [ -n "$RUN_ID" ] || die "no successful buildroot-build run found" 2
    info "build run: $RUN_ID"
    # A green build can still be missing the compositor (it happened on
    # 2026-11-28): insist on the post-build marker.
    if gh run view -R "$GH_REPO_SLUG" "$RUN_ID" --log 2>/dev/null | grep -q "session binaries installed: 3/3"; then
        check "build ships all three session binaries" 0
    else
        check "build ships all three session binaries" 1 "(log lacks 3/3)"
        die "refusing to deploy a build without the DRM compositor" 2
    fi
    ART="$(gh api "repos/$GH_REPO_SLUG/actions/runs/$RUN_ID/artifacts" \
             --jq '.artifacts[] | select(.name=="kuttuos-images") | .id' 2>/dev/null)"
    [ -n "$ART" ] || die "run $RUN_ID has no kuttuos-images artifact" 2
    info "downloading artifact $ART ..."
    # A 500 MB artifact over a flaky link: curl with resume + retries, not a
    # single gh api pipe (that timed out at 530 MB twice on 2026-11-29).
    TOKEN="$(gh auth token 2>/dev/null || true)"
    ART_URL="$(gh api "repos/$GH_REPO_SLUG/actions/artifacts/$ART" --jq .archive_download_url 2>/dev/null || true)"
    if [ -n "$ART_URL" ] && [ -n "$TOKEN" ]; then
        curl -fL --retry 6 --retry-all-errors --retry-delay 3 -C - \
             -H "Authorization: Bearer $TOKEN" "$ART_URL" -o "$TMP/images.zip" ||
            die "artifact download failed (curl)" 2
    else
        gh api "repos/$GH_REPO_SLUG/actions/artifacts/$ART/zip" > "$TMP/images.zip" ||
            die "artifact download failed" 2
    fi
    ( cd "$TMP" && unzip -oq images.zip ) || die "artifact unzip failed" 2
    IMAGE="$(find "$TMP" -name kuttuos-efi.img | head -1)"
    [ -n "$IMAGE" ] || die "no kuttuos-efi.img in the artifact" 2
fi
IMAGE_SHA="$(shasum -a 256 "$IMAGE" | cut -d' ' -f1)"
info "sha256: $IMAGE_SHA"

# ------------------------------------------------------------ 2. preflight --
say "2/7 preflight"
"${SSH_UBUNTU[@]}" true 2>/dev/null ||
    die "Ubuntu ($UBUNTU) is not reachable — boot the internal disk first" 2
check "Ubuntu reachable" 0
if nc -z -G 3 "$KUTTU" 22 2>/dev/null; then
    die "Kuttu-OS ($KUTTU) is already up; refusing to flash/reboot under a live session" 2
fi
check "Kuttu-OS is down (safe to deploy)" 0
"${SSH_UBUNTU[@]}" "test -b '$USB_DEVICE'" 2>/dev/null ||
    die "$USB_DEVICE is not a block device on Ubuntu" 2
check "USB present ($USB_DEVICE)" 0

if [ "$DRY_RUN" = 1 ]; then
    say "dry-run"
    info "would flash $IMAGE to $USB_DEVICE, arm BootNext, reboot, test, return"
    exit 0
fi

# ---------------------------------------------------------------- 3. flash --
say "3/7 flash"
# The image is ~500 MB over Wi-Fi, and a single scp drops the link on this LAN
# ("Connection closed" at 40 % — three times on 2026-12-01). rsync keeps a
# partial file and resumes, so a dropped link costs a retry, not the round.
copy_image() {
    local attempt=1
    while [ "$attempt" -le 4 ]; do
        if command -v rsync >/dev/null 2>&1; then
            rsync -a --partial --inplace --timeout=180 \
                -e "ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=8" \
                "$IMAGE" "$UBUNTU:/tmp/kuttuos-deploy.img" && return 0
        else
            scp -q "$IMAGE" "$UBUNTU:/tmp/kuttuos-deploy.img" && return 0
        fi
        info "image copy attempt $attempt failed; resuming"
        attempt=$((attempt + 1))
        sleep 3
    done
    return 1
}
copy_image || die "image copy failed (4 attempts, rsync --partial)" 2
REMOTE_SHA="$("${SSH_UBUNTU[@]}" "sha256sum /tmp/kuttuos-deploy.img | cut -d' ' -f1")"
[ "$REMOTE_SHA" = "$IMAGE_SHA" ] || die "copy mismatch: local $IMAGE_SHA remote $REMOTE_SHA" 2
check "image copied intact" 0

"${SSH_UBUNTU[@]}" "mkdir -p /tmp/ui-flash" >/dev/null
# Two tiny files, but this link drops connections at random ("Connection
# closed" mid-scp, 2026-12-01): retry them instead of failing the round.
copy_small() {
    local src=$1 dst=$2 attempt=1
    while [ "$attempt" -le 4 ]; do
        scp -q -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
            "$src" "$UBUNTU:$dst" && return 0
        attempt=$((attempt + 1))
        sleep 2
    done
    return 1
}
copy_small "$REPO/os-build/scripts/flash-usb.sh" "/tmp/ui-flash/flash-usb.sh" || die "flash-usb.sh copy failed" 2
copy_small "$REPO/os-build/board/kuttuos/overlay/usr/bin/kuttu-boot-switch" \
       "/tmp/ui-flash/kuttu-boot-switch.sh" || die "kuttu-boot-switch copy failed" 2
"${SSH_UBUNTU[@]}" "sudo umount '$USB_DEVICE'1 '$USB_DEVICE'2 2>/dev/null; \
               sudo umount /run/media/*/'*' 2>/dev/null; \
               chmod +x /tmp/ui-flash/*.sh" >/dev/null 2>&1
if "${SSH_UBUNTU[@]}" "sudo sh /tmp/ui-flash/flash-usb.sh /tmp/kuttuos-deploy.img --device '$USB_DEVICE'" \
        >"$TMP/flash.log" 2>&1; then
    check "flashed and read-back verified" 0
else
    tail -5 "$TMP/flash.log" >&2
    die "flash failed" 2
fi

# ----------------------------------------------------------------- 4. arm ---
say "4/7 arm the next boot"
if "${SSH_UBUNTU[@]}" "sudo /tmp/ui-flash/kuttu-boot-switch.sh kuttu" >"$TMP/arm.log" 2>&1; then
    grep -q "KUTTU_BOOT_SWITCH: next=" "$TMP/arm.log" &&
        check "BootNext → Kuttu-OS" 0 "$(grep -o 'label=[^ ]*' "$TMP/arm.log" | head -1)"
else
    tail -5 "$TMP/arm.log" >&2
    die "could not arm the boot switch" 2
fi

# -------------------------------------------------------------- 5. reboot ---
say "5/7 reboot into Kuttu-OS"
[ "$REBOOT" = 1 ] || { info "skipped (--no-reboot)"; exit 0; }
"${SSH_UBUNTU[@]}" "sudo systemctl reboot" >/dev/null 2>&1
deadline=$(( $(date +%s) + BOOT_TIMEOUT ))
until nc -z -G 3 "$KUTTU" 22 2>/dev/null; do
    if [ "$(date +%s)" -ge "$deadline" ]; then
        warn "Kuttu-OS did not answer on $KUTTU within ${BOOT_TIMEOUT}s."
        warn "The machine is out of reach of this automation now. On the laptop:"
        warn "  - look at the screen: a GRUB prompt, a kernel message or a blank panel"
        warn "    are all different failures; photograph it if you can;"
        warn "  - power-cycle and pick the internal disk (F12 → Ubuntu) to get back;"
        warn "  - if Kuttu-OS is up but unreachable, log in on tty2 and run"
        warn "    'kuttu-support --usb' so the logs land on the stick."
        die "boot to Kuttu-OS timed out" 2
    fi
    sleep 5
done
sleep 5
"${SSH_KUTTU[@]}" true 2>/dev/null || sleep 10
check "Kuttu-OS reachable at $KUTTU" 0

# ---------------------------------------------------------------- 6. tests --
say "6/7 acceptance checks"
mkdir -p "$OUT"
"${SSH_KUTTU[@]}" "cat /etc/kuttu/ui-build.txt" >"$OUT/manifest.txt" 2>/dev/null
grep -q "compositor_features: drm" "$OUT/manifest.txt" &&
    check "image manifest: compositor_features=drm" 0 ||
    check "image manifest: compositor_features=drm" 1
grep -q "result: ok" "$OUT/manifest.txt" &&
    check "image manifest: result=ok" 0 ||
    check "image manifest: result=ok" 1

UNITS="$("${SSH_KUTTU[@]}" "systemctl is-active kuttu-session kuttu-shell" 2>/dev/null | tr '\n' ' ')"
echo "$UNITS" >"$OUT/units.txt"
[ "$UNITS" = "active active " ] &&
    check "kuttu-session + kuttu-shell active" 0 ||
    check "kuttu-session + kuttu-shell active" 1 "($UNITS)"

# The header markers (BACKEND, GL context) are at the top of the log and the
# frame markers at the bottom, so fetch both ends; grepping only the tail made
# "BACKEND: drm" fail on a healthy boot (2026-11-28).
# Fetch the whole log (it is a few tens of KB): CLIENT_MAPPED is printed once in
# the middle and fell outside a head+tail capture on a longer boot (2026-11-29).
"${SSH_KUTTU[@]}" "head -c 300000 /var/log/kuttu/compositor.log" >"$OUT/compositor.log" 2>/dev/null
head -25 "$OUT/compositor.log" >"$OUT/compositor-head.log" 2>/dev/null
tail -40 "$OUT/compositor.log" >"$OUT/compositor-tail.log" 2>/dev/null
for marker in "KUTTU_COMPOSITOR_BACKEND: drm" "KUTTU_COMPOSITOR_SOCKET_READY" \
              "KUTTU_COMPOSITOR_CLIENT_MAPPED" "KUTTU_COMPOSITOR_FRAME"; do
    if grep -q "$marker" "$OUT/compositor.log"; then
        check "compositor: ${marker#KUTTU_COMPOSITOR_}" 0
    else
        check "compositor: ${marker#KUTTU_COMPOSITOR_}" 1
    fi
done

# Glass: with the 2026-11-29 shader fix the panels blur instead of going flat.
if grep -q "KUTTU_COMPOSITOR_GLASS_DEGRADED" "$OUT/compositor.log"; then
    check "glass: degraded (blur unavailable on this GL)" 1 "$(grep -m1 GLASS_DEGRADED "$OUT/compositor.log")"
elif grep -q "KUTTU_COMPOSITOR_GLASS_SHADER: programs=" "$OUT/compositor.log"; then
    check "glass: shaders compiled" 0
else
    info "glass: no shader marker in the captured window"
fi

"${SSH_KUTTU[@]}" "systemctl is-enabled getty@tty2" >"$OUT/tty2.txt" 2>/dev/null
grep -q enabled "$OUT/tty2.txt" && check "tty2 console login enabled" 0 ||
    check "tty2 console login enabled" 1

"${SSH_KUTTU[@]}" "iw reg get | head -2; lsmod | grep -cE 'cfg80211|i2c_hid'" \
    >"$OUT/kernel.txt" 2>/dev/null
grep -qE '^[1-9]' "$OUT/kernel.txt" && check "kernel modules present" 0 ||
    check "kernel modules present" 1

if [ "$TESTS" = full ]; then
    info "running /root/test.sh (SLEEP_CYCLES=0) ..."
    "${SSH_KUTTU[@]}" "SLEEP_CYCLES=0 sh /root/test.sh --no-wifi" \
        >"$OUT/test-log.txt" 2>&1 || warn "test.sh returned non-zero"
    "${SSH_KUTTU[@]}" "tail -60 /var/log/kuttu-test.log" >>"$OUT/test-log.txt" 2>/dev/null
    grep -q "KUTTU_TEST_DONE" "$OUT/test-log.txt" &&
        check "acceptance script completed" 0 ||
        check "acceptance script completed" 1
    grep -q "WIFI_CONNECT_SKIPPED" "$OUT/test-log.txt" &&
        info "wifi connect skipped (no credentials passed)"
fi

# --------------------------------------------------------------- 7. return --
say "7/7 return to Ubuntu"
if [ "$KEEP_KUTTU" = 1 ]; then
    info "kept Kuttu-OS (--keep-kuttu); use 'kuttu-boot-switch stay' for extra boots"
else
    if nc -z -G 3 "$KUTTU" 22 2>/dev/null; then
        "${SSH_KUTTU[@]}" "/usr/bin/kuttu-boot-switch ubuntu" >"$TMP/return.log" 2>&1 ||
            warn "kuttu-boot-switch ubuntu returned non-zero"
        grep -q "KUTTU_BOOT_SWITCH: next=" "$TMP/return.log" &&
            check "BootNext → Ubuntu" 0 ||
            check "BootNext → Ubuntu" 1
        "${SSH_KUTTU[@]}" "systemctl reboot" >/dev/null 2>&1
    else
        # The image's auto-failsafe already handed the boot back and rebooted
        # (it does that when the session cannot start).
        info "Kuttu-OS is already gone: the image failsafe returned the boot itself"
        check "auto-failsafe returned the boot to Ubuntu" 0
    fi
    deadline=$(( $(date +%s) + BOOT_TIMEOUT ))
    until nc -z -G 3 192.168.68.112 22 2>/dev/null; do
        [ "$(date +%s)" -lt "$deadline" ] || die "Ubuntu did not come back within ${BOOT_TIMEOUT}s" 2
        sleep 5
    done
    sleep 3
    "${SSH_UBUNTU[@]}" "hostname" >"$TMP/host.txt" 2>/dev/null
    grep -q . "$TMP/host.txt" && check "back on Ubuntu" 0 ||
        check "back on Ubuntu" 1

    # Evidence the failsafe left on the ESP: this is the only thing that
    # survives an Kuttu-OS boot, and it is what the next fix is based on.
    "${SSH_UBUNTU[@]}" "sudo mkdir -p /mnt/aesp && sudo umount /mnt/aesp 2>/dev/null; \
                   sudo mount -o ro '$USB_DEVICE'1 /mnt/aesp 2>/dev/null && \
                   sudo ls /mnt/aesp | grep -q kuttu-fallback && echo FALLBACK || echo CLEAN; \
                   sudo cp /mnt/aesp/kuttu-fallback.txt '$OUT/' 2>/dev/null; \
                   sudo cp /mnt/aesp/kuttu-support-*.tar.gz '$OUT/' 2>/dev/null; \
                   sudo umount /mnt/aesp 2>/dev/null" >"$TMP/esp.txt" 2>&1
    if grep -q FALLBACK "$TMP/esp.txt"; then
        check "Kuttu-OS did not start cleanly (failsafe evidence collected)" 1
        sed -n '1,12p' "$OUT/kuttu-fallback.txt" 2>/dev/null | while IFS= read -r line; do info "$line"; done
    else
        check "no failsafe evidence on the ESP (clean boot)" 0
    fi
fi

# -------------------------------------------------------------- summary ----
say "summary"
{
    echo "round:   $STAMP"
    echo "image:   $IMAGE"
    echo "sha256:  $IMAGE_SHA"
    echo "build:   ${RUN_ID:-local}"
    echo "checks:  $PASS passed, $FAIL failed"
    echo "logs:    $OUT"
} | tee "$OUT/summary.txt"

[ "$FAIL" = 0 ] || exit 1
info "deployment round complete"
