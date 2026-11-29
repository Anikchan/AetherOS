# Blocker: the device is not reachable from the build host

- Date: 2026-11-30, ~03:05 IST
- Task: flash and verify image build `46310075408` (commit `beb051e`)
- State: **blocked on the network path to the Dell**, not on code.

## What happened

The deployment round started at 02:53 IST and failed in preflight:

```
== 1/7 image
   PASS  build ships all three session binaries
   sha256: 9e51318fee91eba1f756b944636c5782f498931c862311c43014f19c6eaa2e2e
== 2/7 preflight
   FAIL: Ubuntu (ubuntu) is not reachable — boot the internal disk first 2
```

The flashing step never ran, so the stick still holds the previous image.

## Why

The build host's only IPv4 address is now `192.168.0.2/24` (gateway
`192.168.0.1`); the Dell and the `ubuntu` alias live on `192.168.68.0/24`:

```
~/.ssh/config: Host ubuntu -> 192.168.68.112
ping 192.168.68.112 / .150 / .68.1   -> 100 % packet loss
scan of 192.168.0.0/24:22            -> only 192.168.0.1
mDNS anik-Inspiron-5402.local        -> no answer
```

The host that reached the Dell earlier was on the `192.168.68.0/24` network; it
has since moved, so **no route to the machine exists from here**.

## What is needed

One of:

1. put the build host back on the `192.168.68.0/24` network (or route to it), or
2. connect the Dell to the current network and report its address, or
3. run the deployment from a host that can reach `192.168.68.112`.

Then a single command completes the round:

```
~/.config/opencode/skills/ubuntu-aether-deployment/scripts/deploy.sh \
    --run 46310075408 --tests quick
```

## Warning until the flash happens

The stick still carries the previous image, whose desktop health gate
mis-classifies a healthy desktop (`shell-never-connected shell-never-painted`)
and whose ESP counter is already `count=2`. Booting AetherOS from it returns to
Ubuntu by itself after roughly a minute. The new build fixes the gate
(`beb051e`) and reflashing wipes the counter, so this is a one-flash fix.

## What is already verified for this build

- CI: `AETHER_UI_IMAGE: RESULT: ok`, `aether-compositor built with the drm
  feature`, `session binaries installed: 3/3`.
- Host gates on `beb051e`: `cargo test -p aether-compositor` (106 lib + suites),
  `cargo test -p aether-shell` (all suites, including the handshake test),
  `check-linux-target.sh`, `check-shaders.sh`, `kms-checklist.sh --selftest`
  (13 cases) and the four graded fixtures, `safe-mode-selftest.sh` (67),
  `boot-switch-selftest.sh` (251), `support-selftest.sh` (42).
