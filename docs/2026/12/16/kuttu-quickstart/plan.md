# Kuttu-OS quickstart — run and resume work without the Dell

- **Date:** 2026-12-16
- **Goal:** a single command to run/preview Kuttu-OS on the Mac and resume the opencode work session, since the Dell laptop is not available for device rounds.
- **Script:** `os-build/scripts/kuttu-quickstart.sh`
- **Double-click wrapper:** `Kuttu-Quickstart.command` (runs `all`)

## What it does

| Command | Behaviour |
| --- | --- |
| `all` (default) | Renders the desktop shell preview on the Mac, opens the desktop PNG, then resumes the most recent opencode session in this repo with the Kuttu-OS resume prompt. |
| `preview` | Builds (if needed) and runs `kuttu-shell --render` on the macOS host, writing all shell surfaces to `os-build/.cache/kuttu-preview/` and opening `shell-desktop.png`. No VM or Dell needed. |
| `boot` | Boots the newest green `buildroot-build` image in QEMU (TCG x86-64) with an interactive serial console: log in as `root` (no password), SSH forwarded on `127.0.0.1:2222`. The image is downloaded once from GitHub Actions and cached under `os-build/.cache/kuttu-images/<run-id>/`. Quit with `Ctrl-A X`. |
| `work` | Resumes the last opencode session (`opencode --continue --prompt ...`); `--new` starts a fresh one. `--print-prompt` prints the prompt only. |
| `image` | Downloads/caches the newest green image without booting. |
| `status` | Shows repo HEAD, cached image/run, QEMU state and opencode sessions. |

Options: `--image PATH`, `--run RUN_ID`, `--no-download`, `--new`, `--print-prompt`.

## Why QEMU-only has no graphical session

The image's kernel ships DRM drivers for the Dell's Intel i915 and AMD amdgpu plus `simpledrm`; it has no DRM driver for QEMU's emulated VGA (`std`/bochs), so `/dev/dri` is absent and `kuttu-session.service` skips cleanly (`ConditionPathExists=/dev/dri`). The boot is still a real Kuttu-OS userspace: systemd, freeze service, networking, SSH, console. `kuttu.boot=stay` keeps the failsafe from rebooting the VM into a missing Ubuntu entry. Use `preview` for the desktop UI and the Dell for real DRM/agent rounds.

## Verification

- `bash -n os-build/scripts/kuttu-quickstart.sh` — passes.
- `preview` — rendered 10 shell PNGs on the M3 Mac (1440×900 desktop etc.).
- `boot` — downloaded run `48566449169` (cache key `182d3ff`, 298 MB `kuttuos-efi.img`), booted to `buildroot login:` in ~23 s, `root` logs in with no password; scripted `boot` run reached `root` shell and ran `uname -a` in 23.5 s wall time (`Linux buildroot 6.18.0 ... x86_64`); SSH to `127.0.0.1:2222` returned the same; `/dev/dri` absent as expected.
- `status` / `work --print-prompt` — print repo HEAD, cached image run, opencode session list and the resume prompt.

## Usage

```sh
cd /Users/anik004/anik/work/scripts/my_applications/my_os
os-build/scripts/kuttu-quickstart.sh preview     # desktop preview on Mac
os-build/scripts/kuttu-quickstart.sh boot        # full Kuttu-OS console in QEMU
os-build/scripts/kuttu-quickstart.sh work        # resume opencode session
os-build/scripts/kuttu-quickstart.sh all         # preview + resume session
```

Or double-click `Kuttu-Quickstart.command` in Finder.
