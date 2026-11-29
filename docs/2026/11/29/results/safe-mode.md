# Results — Safe-mode retry: one bad render must not leave the machine looking dead

- Date: 2026-11-29
- Scope: the session wrapper, the desktop health gate and the two units that
  drive them. No changes to `compositor/**`, `shell/**` or `apps/**`.
- Status: **implemented and verified on the host** (`os-build/test/safe-mode-selftest.sh`,
  65/65). Device acceptance still to be run on the Dell (section 7).

## 1. The hole this closes

The desktop that booted on 2026-11-29 was `active`, the wallpaper rendered, and
the chrome (menu bar, dock) did not. Unit state says "fine", a human says "the
machine is dead". The auto-failsafe chain had exactly one answer to that: jump
to Ubuntu. That is the right end state after a real failure, but it is a bad
*first* answer — one effect-path regression costs a full round trip instead of a
retry with the expensive effects switched off.

So the gate now has two attempts, not one:

1. first unhealthy boot → record it, **do not reboot**; the next boot runs the
   compositor with the cheap effect tier,
2. still unhealthy in safe mode → the existing failsafe (ESP evidence,
   BootOrder to Ubuntu, reboot).

There is no third mode.

## 2. State machine

Counter state lives on the ESP (`<esp>/aether-safe-mode`), so it is the only
thing that distinguishes the two attempts. `count` is clamped at 2.

| State | `count` | What the next boot does | Gate behaviour when unhealthy |
| --- | --- | --- | --- |
| NORMAL | 0 | full effect tier | write `count=1`, **no reboot**, exit 1 |
| SAFE (attempt 1) | 1 | `AETHER_COMPOSITOR_EFFECT_TIER=minimal`, logs `AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=1` | write `count=2`, exec the failsafe, exit 1 |
| FAILSAFE (attempt 2) | 2 | same safe-mode boot (attempt 2) | write `count=2` (clamped), exec the failsafe, exit 1 |

Transitions:

```
                 healthy                                   healthy
  NORMAL(count 0) --------> NORMAL(count 0)   SAFE(count 1) --------> NORMAL(count 0)
        |                                          ^   |
        | unhealthy (timer run 1 of this boot)     |   | unhealthy in safe mode
        |                                          |   v
        +--> SAFE(count 1), no reboot, armed ------+  FAILSAFE(count 2) -> Ubuntu
                     (later timer runs of the same boot: no-op)
```

Loop protection, all three of them:

- **Same boot, same cause.** The wrapper writes `/run/aether-boot-mode` at start
  (`mode`, `count`, `counted=0`); the gate flips `counted=1` when it records a
  boot. The 2-minute timer firing again in the same boot therefore logs
  `already counted on this boot` and does not escalate — without this, the arm
  in step 1 would be undone by the timer two minutes later and the safe-mode
  boot would never happen.
- **Counter ceiling.** `count` never exceeds 2, so repeated AetherOS attempts
  cannot invent a third mode; every attempt still gets exactly one safe-mode
  boot before the failsafe.
- **No counter, no silent loop.** If the counter cannot be written at all
  (unwritable/unmounted ESP), the gate escalates immediately instead of arming a
  retry that would not survive the reboot.

## 3. Where the counter lives (and why not `/run`)

The brief said `/run` (or `/var`). Both are **tmpfs on this image**
(`os-build/board/aetheros/overlay/etc/fstab`: `tmpfs /var tmpfs ...`,
`tmpfs /home ...`; `/run` is tmpfs by definition), so a counter there is cleared
at every boot and `count` could never reach 1 — the retry would never fire and
the escalation in requirement 5 would be unreachable.

The counter therefore lives where `aether-boot-switch` already keeps its armed
marker, for exactly the same reason: the USB ESP is the only store that survives
a reboot.

| File | Store | Writer | Reader |
| --- | --- | --- | --- |
| `<esp>/aether-safe-mode` (`count=`, `updated_utc=`) | ESP, `/dev/sda1`, mounted read-only by the wrapper and read-write by the gate for one write | `aether-desktop-health.sh` | `aether-session` |
| `/run/aether-boot-mode` (`mode=`, `count=`, `counted=`, `updated_utc=`) | tmpfs, per boot, for inspection | `aether-session`, then `aether-desktop-health.sh` (`counted=1`) | `aether-desktop-health.sh` |

Both scripts mount through `findmnt` first (a mount another unit already holds is
reused), mount read-only unless a write is actually needed, unmount what they
mounted, and time-box the `mount` call with `timeout` where the image has it.
Every failure degrades to "no history": the desktop always starts.

## 4. Changes

| File | Change |
| --- | --- |
| `overlay/usr/bin/aether-session` | reads the ESP counter, writes `/run/aether-boot-mode`, exports `AETHER_COMPOSITOR_EFFECT_TIER=minimal` and logs `AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=<n>` when the counter is ≥1. Adds `AETHER_COMPOSITOR`, `AETHER_ROOT`, `AETHER_ESP_*` overrides for the selftest |
| `overlay/usr/libexec/aether-desktop-health.sh` | two-attempt logic: health evidence unchanged; `counted` guard, counter write (0/1/2), escalation only on a safe-mode boot or an unwritable counter |
| `overlay/etc/systemd/system/aether-desktop-health.service` | documents the two attempts and the counter (no unit directive changed) |
| `overlay/etc/systemd/system/aether-session.service` | documents that the wrapper may start in safe mode (no unit directive changed) |
| `os-build/test/safe-mode-selftest.sh` | new: 65-case TAP-style selftest (fake root, fake ESP, stubbed `systemctl`/`journalctl`, stub compositor and failsafe) |
| `.github/workflows/ci.yml`, `os-build/scripts/ci-local.sh` | run the selftest next to the other shell selftests |
| `os-build/scripts/check-ui-image.sh` | the wrapper's `exec` assertion now proves both halves of the override: `COMPOSITOR=${AETHER_COMPOSITOR:-/usr/bin/aether-compositor}` and `exec "$COMPOSITOR"` (the old literal grep would have passed on a wrapper that never execs anything) |

Log contract:

```
AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=<1|2>   (wrapper, compositor log + journal)
AETHER_DESKTOP_HEALTH: SAFE_MODE armed count=1 attempt=1 — ...      (gate, no reboot)
AETHER_DESKTOP_HEALTH: SAFE_MODE escalated count=2 attempt=2 — ...  (gate, failsafe)
AETHER_DESKTOP_HEALTH: SAFE_MODE cleared count=0 — ...              (gate, healthy)
AETHER_DESKTOP_HEALTH: SAFE_MODE count=<n> already counted on this boot; ... (gate, same boot)
```

`AETHER_COMPOSITOR_EFFECT_TIER` is the compositor's own contract
(`compositor/src/lib.rs`: `full | reduced | minimal`, default `full`); the
minimal tier is the one without glass/blur, and the compositor logs
`AETHER_COMPOSITOR_EFFECT_TIER: minimal` when it comes up in it.

## 5. Opt-outs (unchanged flags, all still win)

| Flag | Effect |
| --- | --- |
| `aether.boot=stay` on the kernel command line | the gate exits 2 before counting: no counter, no safe mode arm, no reboot |
| `/run/aether-boot-stay` (`aether-boot-switch stay`) | same, one boot |
| `/etc/aether/no-auto-reboot` | same, persistent |

A stay flag suppresses the *automatic action* (arming counts as an action, and
escalation is a reboot). Debugging from tty2/SSH therefore keeps the boot in the
state you left it.

## 6. Verification (host)

```
$ sh -n os-build/board/aetheros/overlay/usr/bin/aether-session
$ sh -n os-build/board/aetheros/overlay/usr/libexec/aether-desktop-health.sh
$ bash os-build/test/safe-mode-selftest.sh
# TAP-ish selftest for the safe-mode retry
ok  1 - sh -n aether-session
ok  2 - bash -n aether-session
ok  3 - sh -n aether-desktop-health.sh
ok  4 - bash -n aether-desktop-health.sh
ok  5 - the health unit runs the gate
ok  6 - first boot healthy: exit 0
ok  7 - first boot healthy: says so
ok  8 - first boot healthy: SAFE_MODE is off
ok  9 - first boot healthy: no counter file is created
ok 10 - first boot healthy: no failsafe
ok 11 - healthy after a failure: exit 0
ok 12 - healthy after a failure: counter cleared to 0
ok 13 - healthy after a failure: the clear is logged
ok 14 - healthy after a failure: no failsafe
ok 15 - unhealthy normal boot: exit 1 (armed, no reboot)
ok 16 - unhealthy normal boot: counter is 1
ok 17 - unhealthy normal boot: armed, no reboot
ok 18 - unhealthy normal boot: names the next-boot tier
ok 19 - unhealthy normal boot: no failsafe
ok 20 - unhealthy normal boot: this boot is marked counted
ok 21 - second timer run in the same boot: exit 1
ok 22 - second timer run in the same boot: refuses to escalate
ok 23 - second timer run in the same boot: counter stays 1
ok 24 - second timer run in the same boot: no failsafe
ok 25 - next boot: the wrapper starts the compositor
ok 26 - next boot: safe-mode marker in the log
ok 27 - next boot: compositor gets the minimal tier
ok 28 - next boot: the record says mode=safe
ok 29 - next boot: the record carries the attempt
ok 30 - next boot: the record starts uncounted
ok 31 - safe-mode boot still unhealthy: the gate handed over
ok 32 - safe-mode boot still unhealthy: counter is 2
ok 33 - safe-mode boot still unhealthy: escalated
ok 34 - safe-mode boot still unhealthy: says where it goes
ok 35 - safe-mode boot still unhealthy: failsafe invoked
ok 36 - safe-mode boot still unhealthy: the failsafe got the reason
ok 37 - counter 2: still safe mode (no third mode)
ok 38 - counter 2: still the minimal tier
ok 39 - healthy safe-mode boot: exit 0
ok 40 - healthy safe-mode boot: counter cleared
ok 41 - boot after the clear: no safe-mode marker
ok 42 - boot after the clear: default tier
ok 43 - normal boot: wrapper exits 0
ok 44 - normal boot: no safe-mode marker
ok 45 - normal boot: default tier
ok 46 - normal boot: the record says mode=normal
ok 47 - normal boot: the record says count=0
ok 48 - stay via cmdline: exit 2
ok 49 - stay via cmdline: is logged
ok 50 - stay via cmdline: no counter written
ok 51 - stay via cmdline: no failsafe
ok 52 - stay via flag: exit 2
ok 53 - stay via flag: no counter written
ok 54 - stay via flag: no failsafe
ok 55 - stay via /etc/aether/no-auto-reboot: exit 2
ok 56 - stay via /etc/aether/no-auto-reboot: no counter written
ok 57 - stay via no-auto-reboot: no failsafe
ok 58 - unwritable counter: the gate handed over to the failsafe
ok 59 - unwritable counter: explains itself
ok 60 - unwritable counter: escalates at once
ok 61 - corrupt counter: wrapper still starts
ok 62 - corrupt counter: normal boot
ok 63 - corrupt counter: record says count=0
ok 64 - count=9: clamped to attempt 2
ok 65 - count=9: the record is clamped

65 passed, 0 failed
```

Regression checks that must stay green and were re-run:

```
$ bash os-build/test/boot-switch-selftest.sh      -> 251 passed, 0 failed
$ bash os-build/test/support-selftest.sh          ->  42 passed, 0 failed
$ bash os-build/scripts/check-image-capabilities.sh --strict
check-image-capabilities: OK — no unguarded use of image-absent tools in 8 file(s) [pgrep script]
$ bash os-build/scripts/check-ui-image.sh
check-ui-image: 95 passed, 0 failed, 0 note(s)
```

Unreadable ESP is a normal boot (manual check, wrapper only):

```
$ AETHER_ROOT=$T/root AETHER_ESP_DEV=/dev/no-such-esp AETHER_ESP_MNT=$T/mnt \
  AETHER_COMPOSITOR=$T/comp sh overlay/usr/bin/aether-session
COMPOSITOR: tier=unset
rc=0
mode=normal / count=0 / counted=0
```

## 7. Device acceptance (Dell)

Fresh boot with the real ESP, after flashing this image:

```sh
# 1. normal boot: the wrapper records the boot and does not use the safe tier
grep -E 'AETHER_COMPOSITOR_EFFECT_TIER' /var/log/aether/compositor.log
cat /run/aether-boot-mode                       # mode=normal count=0 counted=0
sudo mount -o ro /dev/sda1 /mnt && cat /mnt/aether-safe-mode; sudo umount /mnt

# 2. force the first attempt: break the render path (or wait for a real
#    regression), let the health timer run, and confirm nothing reboots
sudo systemctl start aether-desktop-health.service
journalctl -b -u aether-desktop-health --no-pager | grep SAFE_MODE
#   AETHER_DESKTOP_HEALTH: SAFE_MODE armed count=1 attempt=1 — no reboot; ...
sudo mount -o ro /dev/sda1 /mnt && cat /mnt/aether-safe-mode; sudo umount /mnt   # count=1

# 3. the timer must not count the same boot twice
sudo systemctl start aether-desktop-health.service
journalctl -b -u aether-desktop-health --no-pager | grep SAFE_MODE | tail -1
#   ... SAFE_MODE count=1 already counted on this boot; ...

# 4. next boot comes up in safe mode
grep AETHER_SESSION_SAFE_MODE /var/log/aether/compositor.log
#   AETHER_SESSION_SAFE_MODE: reason=previous-unhealthy attempt=1
grep 'AETHER_COMPOSITOR_EFFECT_TIER' /var/log/aether/compositor.log   # EFFECT_TIER: minimal
cat /run/aether-boot-mode                                             # mode=safe count=1

# 5. still unhealthy in safe mode -> the failsafe takes over (and the machine
#    is on Ubuntu after the reboot; the evidence is on the ESP)
grep SAFE_MODE /var/log/aether-boot.log        # after the reboot, from Ubuntu:

# 6. opt-out still wins: with any stay flag the gate exits 2
sudo touch /etc/aether/no-auto-reboot
sudo systemctl start aether-desktop-health.service; echo "exit=$?"      # exit=2
sudo rm /etc/aether/no-auto-reboot
```

`systemctl status aether-desktop-health.service` shows the last run; the state
machine is visible in `/run/aether-boot-mode` (this boot) and
`<esp>/aether-safe-mode` (the next boot).

## 8. Risks / notes

- The wrapper mounts the ESP read-only at start (a few milliseconds on the USB
  stick the machine booted from). It reuses a mount another unit holds, unmounts
  only its own, and treats any mount failure as "no history" — a failed ESP
  mount cannot stop the desktop.
- The counter is written only when it changes (a healthy boot with nothing
  recorded writes nothing), so the gate does not put a periodic write on the
  stick every 2 minutes.
- Escalation keeps the existing behaviour, including `exec`: the gate's process
  becomes the failsafe, so the unit's exit status is the failsafe's.
- If the compositor never honours `AETHER_COMPOSITOR_EFFECT_TIER=minimal`, the
  safe-mode boot renders exactly like a normal one — the retry then simply
  escalates one boot later, which is still bounded by the two-attempt ceiling.
