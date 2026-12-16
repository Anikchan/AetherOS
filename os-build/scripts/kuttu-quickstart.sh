#!/usr/bin/env bash
# kuttu-quickstart.sh — run Kuttu-OS and resume work on a Mac without the Dell.
#
# Usage:
#   kuttu-quickstart.sh [all|preview|boot|work|status|image] [options]
#
#   all       Render the desktop preview, start the opencode resume session,
#             and print how to boot the image in another terminal (default).
#   preview   Render the Kuttu desktop shell surfaces on the macOS host and open
#             the desktop PNG. No VM, no Dell (takes a few seconds).
#   boot      Boot the newest green Kuttu-OS image in QEMU (TCG, x86-64) with an
#             interactive serial console. First run downloads/caches the image.
#   work      Resume the last opencode session in this repo (or start one with
#             the resume prompt). Pass --new to force a fresh session.
#   status    Print repo/build/image state.
#   image     Only ensure the QEMU image is downloaded and cached.
#
# Options:
#   --image PATH     use a local kuttuos-efi.img instead of downloading
#   --run RUN_ID     pin a GitHub Actions buildroot-build run
#   --no-download    fail instead of downloading if no cached image exists
#   --new            work: start a new opencode session instead of --continue
#   --print-prompt   work: print the resume prompt and exit
#
# The Dell is not required: `preview` uses the macOS host renderer, `boot`
# uses QEMU console/SSH. QEMU's emulated VGA has no DRM driver in this image,
# so the graphical session is skipped under QEMU (use `preview` for UI, and
# the Dell for real DRM desktop rounds).

set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CACHE="$REPO/os-build/.cache/kuttu-images"
PREVIEW_DIR="$REPO/os-build/.cache/kuttu-preview"
GH_REPO="${KUTTU_GH_REPO:-Anikchan/AetherOS}"
QEMU_BIN="${QEMU_BIN:-qemu-system-x86_64}"
SSH_PORT="${KUTTU_QEMU_SSH_PORT:-2222}"
OVMF="${OVMF:-$(brew --prefix qemu 2>/dev/null || true)/share/qemu/edk2-x86_64-code.fd}"
KERNEL_APPEND_EXTRA="kuttu.boot=stay net.ifnames=0"

RESUME_PROMPT='Resume Kuttu-OS work per AGENTS.md. The Dell laptop is unavailable, so work on host/CI tasks only: read docs/2026/11/16/os-project/03-roadmap-plan.md (section 4 tracker) and docs/2026/11/17/os-implementation/plan.md, pick the next startable task whose dependencies are Done and that needs no Dell, mark it In progress, implement and verify it, update the tracker and plan docs, then commit and push with the task ID. Use os-build/scripts/kuttu-quickstart.sh preview / boot to exercise the UI and the QEMU image while the Dell is away.'

say()  { printf '\033[1m== %s\033[0m\n' "$*"; }
info() { printf '   %s\n' "$*"; }
die()  { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing command: $1${2:+ ($2)}"
}

find_image() {
  # $1 = run id (optional); prints efi image path, sets IMG and KERNEL globals.
  local run="${1:-}" dir img
  if [ -n "${IMAGE_OVERRIDE:-}" ]; then
    [ -f "$IMAGE_OVERRIDE" ] || die "--image not found: $IMAGE_OVERRIDE"
    IMG="$IMAGE_OVERRIDE"
    KERNEL="${KERNEL_OVERRIDE:-$(dirname "$IMG")/bzImage}"
    return 0
  fi
  if [ -n "$run" ] && [ -d "$CACHE/$run" ]; then
    img="$(find "$CACHE/$run" -name kuttuos-efi.img -type f | head -1)"
    if [ -n "$img" ]; then
      IMG="$img"; KERNEL="$(dirname "$img")/bzImage"; RUN_ID="$run"; return 0
    fi
  fi
  # newest cached run by modification time
  img="$(find "$CACHE" -name kuttuos-efi.img -type f 2>/dev/null | xargs -I{} stat -f '%m %N' {} 2>/dev/null | sort -rn | head -1 | cut -d' ' -f2-)"
  if [ -n "$img" ] && [ -f "$img" ]; then
    IMG="$img"; KERNEL="$(dirname "$img")/bzImage"
    RUN_ID="$(printf '%s' "$img" | sed -n "s|^$CACHE/\([^/]*\)/.*|\1|p")"
    return 0
  fi
  return 1
}

ensure_image() {
  local run="${1:-}" zip art_url token dir
  if find_image "$run"; then
    [ -f "$KERNEL" ] || die "bzImage missing next to $IMG"
    return 0
  fi
  if [ "${NO_DOWNLOAD:-0}" = 1 ]; then
    die "no cached Kuttu-OS image; run without --no-download (needs gh auth)"
  fi
  need_cmd gh "GitHub CLI, authenticated"
  need_cmd curl
  need_cmd unzip
  say "Fetching latest green Kuttu-OS image"
  run="${run:-$(gh run list -R "$GH_REPO" -w buildroot-build --limit 20 \
          --json databaseId,conclusion \
          -q '[.[] | select(.conclusion=="success")][0].databaseId')}"
  [ -n "$run" ] || die "no successful buildroot-build run found in $GH_REPO"
  info "build run: $run"
  mkdir -p "$CACHE/$run"
  if find_image "$run"; then return 0; fi
  zip="$CACHE/$run.zip"
  art_url="$(gh api "repos/$GH_REPO/actions/runs/$run/artifacts" \
              --jq '.artifacts[] | select(.name=="kuttuos-images") | .archive_download_url' 2>/dev/null | head -1)"
  [ -n "$art_url" ] || die "run $run has no kuttuos-images artifact"
  token="$(gh auth token 2>/dev/null || true)"
  if [ -n "$token" ]; then
    curl -fL --retry 6 --retry-all-errors --retry-delay 3 -C - \
      -H "Authorization: Bearer $token" "$art_url" -o "$zip"
  else
    gh api "repos/$GH_REPO/actions/artifacts/${art_url##*/}" > "$zip" 2>/dev/null || \
      curl -fL --retry 6 -C - "$art_url" -o "$zip"
  fi
  unzip -o -q "$zip" -d "$CACHE/$run"
  rm -f "$zip"
  if ! find_image "$run"; then
    die "downloaded run $run but kuttuos-efi.img was not found"
  fi
  { printf 'run=%s\n' "$run"; printf 'sha256=%s\n' "$(shasum -a 256 "$IMG" | cut -d' ' -f1)"; printf 'fetched=%s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')"; } > "$CACHE/$run/meta.txt"
  info "cached: $IMG"
}

cmd_preview() {
  local out="$PREVIEW_DIR"
  say "Rendering Kuttu-OS desktop shell on this Mac"
  need_cmd cargo "Rust toolchain"
  mkdir -p "$out"
  if [ ! -x "$REPO/target/debug/kuttu-shell" ]; then
    info "building kuttu-shell (first run only)..."
    (cd "$REPO" && cargo build -p kuttu-shell >/dev/null)
  fi
  (cd "$REPO" && ./target/debug/kuttu-shell --render "$out" >/dev/null)
  info "preview written to: $out"
  ls -1 "$out"/shell-*.png | sed 's/^/   /'
  if [ "$(uname -s)" = Darwin ] && command -v open >/dev/null 2>&1; then
    open "$out/shell-desktop.png" 2>/dev/null || true
  fi
  info "open $out/shell-desktop.png to view the desktop"
}

cmd_boot() {
  local run="${1:-}"
  need_cmd "$QEMU_BIN" "brew install qemu"
  ensure_image "$run"
  local root_arg
  root_arg="$(find "$(dirname "$IMG")" "$CACHE" -name grub.cfg -type f 2>/dev/null | xargs grep -h -o 'root=PARTUUID=[^ ]*' 2>/dev/null | head -1 || true)"
  [ -n "$root_arg" ] || root_arg="root=PARTUUID=9f8e7d6c-1a2b-4c3d-8e4f-5a6b7c8d9e0f"
  say "Booting Kuttu-OS in QEMU (TCG x86-64)"
  info "image: $IMG (run ${RUN_ID:-local})"
  info "console login: root (no password)"
  info "SSH port forward: 127.0.0.1:$SSH_PORT -> guest 22 (after boot, ~30 s)"
  info "quit QEMU: Ctrl-A X"
  info "note: QEMU has no DRM driver in this image, so the graphical session is skipped; use 'preview' for the UI and the Dell for DRM rounds."
  exec "$QEMU_BIN" \
    -m 2048 -smp 2 -accel tcg,thread=multi -nographic -no-reboot \
    -drive "file=$IMG,format=raw,if=virtio" \
    -kernel "$KERNEL" \
    -append "$root_arg rootfstype=squashfs rootwait console=ttyS0,115200n8 $KERNEL_APPEND_EXTRA" \
    -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$SSH_PORT-:22" \
    -device virtio-net-pci,netdev=n0
}

cmd_work() {
  local mode="continue"
  [ "${WORK_NEW:-0}" = 1 ] && mode="new"
  if [ "${PRINT_PROMPT:-0}" = 1 ]; then
    printf '%s\n' "$RESUME_PROMPT"
    return 0
  fi
  say "Resuming Kuttu-OS work in opencode"
  need_cmd opencode
  if [ "$mode" = new ]; then
    info "new session with the resume prompt"
    exec opencode --prompt "$RESUME_PROMPT" "$REPO"
  fi
  local sessions
  sessions="$(cd "$REPO" && opencode session list 2>/dev/null | head -1 || true)"
  if [ -n "$sessions" ]; then
    info "continuing the most recent session in $REPO"
    exec opencode --continue --prompt "$RESUME_PROMPT" "$REPO"
  else
    info "no previous session found; starting a new one with the resume prompt"
    exec opencode --prompt "$RESUME_PROMPT" "$REPO"
  fi
}

cmd_status() {
  say "Kuttu-OS quickstart status"
  info "repo: $(cd "$REPO" && git rev-parse --abbrev-ref HEAD 2>/dev/null) @ $(cd "$REPO" && git log -1 --format='%h %s' 2>/dev/null)"
  if (cd "$REPO" && git diff --quiet && git diff --cached --quiet); then
    info "working tree: clean (untracked logs aside)"
  else
    info "working tree: has uncommitted changes"
  fi
  if find_image >/dev/null 2>&1; then
    info "cached image: $IMG (run ${RUN_ID:-?})"
  else
    info "cached image: none (the 'boot' command will download the latest green build)"
  fi
  if command -v qemu-system-x86_64 >/dev/null 2>&1; then
    info "qemu: $(qemu-system-x86_64 --version | head -1)"
  else
    info "qemu: not installed"
  fi
  if command -v opencode >/dev/null 2>&1; then
    info "opencode: $(opencode --version 2>/dev/null || echo present)"
    (cd "$REPO" && opencode session list 2>/dev/null | head -3 | sed 's/^/   session: /') || true
  fi
  if pgrep -f "qemu-system-x86_64.*kuttuos" >/dev/null 2>&1; then
    info "qemu: Kuttu-OS VM is running"
  else
    info "qemu: no Kuttu-OS VM running"
  fi
}

cmd_all() {
  cmd_preview
  say "Starting the opencode resume session"
  info "(the QEMU console needs its own terminal: run '$0 boot' in another tab while you work)"
  cmd_work
}

main() {
  local action="all"
  local run=""
  while [ $# -gt 0 ]; do
    case "$1" in
      all|preview|boot|work|status|image) action="$1"; shift ;;
      --image) IMAGE_OVERRIDE="$2"; shift 2 ;;
      --image=*) IMAGE_OVERRIDE="${1#*=}"; shift ;;
      --run) run="$2"; shift 2 ;;
      --run=*) run="${1#*=}"; shift ;;
      --no-download) NO_DOWNLOAD=1; shift ;;
      --new) WORK_NEW=1; shift ;;
      --print-prompt) PRINT_PROMPT=1; shift ;;
      -h|--help) sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
      *) die "unknown option: $1 (try --help)" ;;
    esac
  done
  case "$action" in
    all) cmd_all ;;
    preview) cmd_preview ;;
    boot) cmd_boot "$run" ;;
    work) cmd_work ;;
    status) cmd_status ;;
    image) need_cmd gh; ensure_image "$run"; info "image: $IMG (run ${RUN_ID:-?})" ;;
  esac
}

main "$@"
