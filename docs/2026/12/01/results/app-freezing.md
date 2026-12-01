# App freezing — iOS-style background suspension (D6)

Date: 2026-12-01
Owner request: "ios like process management and freezing to make RAM usage
optimised at it's best" — apps that are open but not in use are frozen, and
return instantly when the user comes back.

Status: implemented and host-verified. Device behaviour is **not** claimed; the
device-gated list at the end says exactly what needs the Dell.

## What shipped

| Path | Purpose |
| --- | --- |
| `apps/freezer/src/lib.rs` | Policy + cgroup writes + markers, unit-tested without cgroups (`aether-freezer` crate) |
| `apps/freezer/src/main.rs` | `aether-freezer daemon` loop, Unix-socket protocol, `status/freeze/thaw/adopt/active` CLI |
| `apps/freezer/Cargo.toml` | Workspace member `aether-freezer` |
| `shell/src/spawn.rs` | `Spawner::spawn_for` + freezer protocol client: adopt the child pid, signal activation; `AETHER_FREEZER_DISABLE` opt-out |
| `os-build/board/aetheros/overlay/etc/systemd/system/aether-freezer.service` | Image unit (policy env, own runtime dir, independent of the session) |
| `os-build/board/aetheros/overlay/etc/systemd/system/multi-user.target.wants/aether-freezer.service` | Enablement symlink |
| `os-build/buildroot/ui/binaries.txt` | Installs `aether-freezer` (best effort, like the apps) |
| `os-build/scripts/check-ui-image.sh` | Unit/policy-env/enablement/binary assertions |
| `os-build/test/freezer-selftest.sh` | 29-case host selftest against a fake cgroup root |

## Policy (defaults)

| Setting | Default | Env override |
| --- | --- | --- |
| Idle window | **120 s** | `AETHER_FREEZER_IDLE_SECS` |
| Policy tick | 500 ms | `AETHER_FREEZER_TICK_MS` |
| cgroup subtree | `/sys/fs/cgroup/aether-apps` | `AETHER_FREEZER_CGROUP_ROOT` |
| Control socket | `/run/aether-freezer/freezer.sock` | `AETHER_FREEZER_SOCKET` |
| Compositor journal | `/var/log/aether/compositor.log` | `AETHER_FREEZER_JOURNAL` |
| Shell opt-out | unset | `AETHER_FREEZER_DISABLE=1` |

Rules, all in `apps/freezer/src/lib.rs` so they are unit-tested:

1. An adopted app is frozen (`cgroup.freeze` = 1) once it has been neither
   focused nor active for the idle window.
2. Focus is ownership of the keyboard: activated by the shell (launch/raise) and
   released by the compositor's layer-surface markers (see below). A focused app
   is **never** frozen, not even by `aether-freezer freeze`.
3. CPU growth in `/proc/<pid>/stat` counts as activity, so a background app that
   is really working is not frozen out from under the user.
4. Protected ids are never adopted and never frozen: `aether-shell`,
   `aether-shell-host`, `aether-compositor`, `aether-greeter`, `aether-session`,
   `aether-session-rescue`, `aether-session-failsafe`, `aether-freezer`.
5. A cgroup write failure (`cgroup.freeze` unwritable, read-only hierarchy) is
   reported **once** per app and the app is marked `unfreezable`; the tick loop
   does not retry it. `active`/`thaw` clears the mark for a retry.
6. Every write is read back: a "successful" write that does not read back as the
   requested value is an error, never a reported freeze.
7. Apps whose processes are gone are pruned (and their cgroup dir removed) when
   `/proc` is available, so a frozen cgroup never outlives its app and stale
   focus cannot pin an old id forever.

## cgroup layout

```text
/sys/fs/cgroup/aether-apps/            created by the daemon at startup
/sys/fs/cgroup/aether-apps/aether-files/
    cgroup.procs    one pid per adopt (the shell's child)
    cgroup.freeze   1 = frozen, 0 = running (kernel cgroup v2 freezer)
```

Freezing is the kernel freezer, not `SIGSTOP`: the app keeps its RAM and file
descriptors and is scheduled again on `0` (instant resume), while it consumes no
CPU. The daemon writes both files with plain single-value writes, the same as
`echo 1 > cgroup.freeze`.

## Protocol (shell ↔ daemon)

Newline over the Unix socket; the shell only sends, the CLI sends and reads:

```text
adopt <id> <pid>   place a child in the app's cgroup (cgroup membership only)
active <id>        the user is looking at / returning to <id> (thaw + focus)
freeze <id>        manual freeze (refused for the focused app)
thaw <id>          manual thaw
status [--json]    Activity Manager view (daemon state)
ping | shutdown    liveness / unit stop
```

Ids are validated against `aether-*` launcher grammar on both sides (alnum plus
`-_.`, max 64 chars, no leading dot), so a protocol line cannot name a path or a
second request.

## Focus signals

* **Shell activation** — `ShellController` spawns on launch and on dock
  activation (`shell/src/spawn.rs` `ProcessSpawner::spawn_for`). Every start
  sends `adopt <id> <pid>` **and** `active <id>`; the real child pid comes from
  `Command::spawn()`. Tests keep the old `Spawner` seam (the default
  `spawn_for` calls `spawn`), so no test needs cgroups.
* **Compositor focus release** — `AETHER_COMPOSITOR_SEAT_FOCUS:
  surface=exclusive|on_demand layer=<ns>` (a layer surface, e.g. the dock or the
  launcher took the keyboard) or `surface=none` means no app window is on
  screen. The daemon tails the compositor journal and clears focus, which starts
  the idle window for the app that just left the screen. `surface=yes` (an app
  toplevel has focus) deliberately does not clear anything.

### Known limitation (honest)

The compositor identifies toplevels as `window-<n>`, not by app id, and the
shell's `active_app` lives only inside the running shell process. So:

* Clicking an app's **window** (rather than its dock/launcher item) is not an
  app-identified focus signal. A frozen app whose window is clicked is thawed
  only when its dock/launcher item is used, or by `aether-freezer active <id>`.
* `shell/src/app.rs` is owned by another session right now; the wiring therefore
  lives at the spawn seam. When `app.rs` is free, sending `active <id>` from
  `activate_window`/`launch` (and `active none` when no window is active) removes
  both caveats without changing the freezer.

## Markers

```text
AETHER_FREEZER: app=<id> pid=<n> state=frozen|thawed reason=idle|focus|manual
AETHER_FREEZER: app=<id> pid=<n> state=adopted reason=spawn
AETHER_FREEZER: app=<id> pid=<n> state=error reason=unwritable-cgroup error=<text>
AETHER_FREEZER: app=<id> pid=<n> state=error reason=adopt-failed error=<text>
AETHER_FREEZER: app=<id> pid=0 state=error reason=exited error=process gone
AETHER_FREEZER_DAEMON: ready root=<path> idle_secs=<n> socket=<path> journal=<path>
AETHER_FREEZER_FOCUS: state=none source=compositor
```

## Verification run (this host, macOS dev box)

```text
$ cargo test -p aether-freezer
test result: ok. 14 passed (lib policy/cgroup tests)
test result: ok. 5 passed (CLI/daemon protocol tests)

$ cargo test -p aether-shell --lib
test result: ok. 164 passed; 0 failed
$ cargo test -p aether-shell --lib spawn::
test result: ok. 6 passed; 0 failed (includes the freezer adopt/active test)

$ sh -n os-build/test/freezer-selftest.sh     # parses
$ sh -n os-build/scripts/check-ui-image.sh    # parses
$ sh os-build/test/freezer-selftest.sh
freezer-selftest: 29 passed, 0 failed

$ sh os-build/scripts/check-ui-image.sh
check-ui-image: 105 passed, 0 failed, 0 note(s)
  (includes: unit present, all five policy Environment lines, enablement
   symlink, workspace provides aether-freezer, binary installed)
```

The selftest covers: adopt writes `cgroup.procs`; idle freeze after the window
with `reason=idle`; `active` thaws synchronously with `reason=focus`; a focused
app never freezes; `surface=yes` does not clear focus; dock/none markers do;
shell/compositor ids are refused and get no cgroup; manual freeze/thaw
(`reason=manual`) and the focused refusal; `status --json`; an unwritable cgroup
reported exactly once and not retried; the daemon stays alive; the offline
`status` fallback reads the cgroup tree without the daemon.

## Device acceptance (needs the Dell)

Not tested on hardware. Run these over SSH at 192.168.68.150 after deploying:

```sh
# 1. unit is active and the hierarchy exists
systemctl is-active aether-freezer
ls -l /sys/fs/cgroup/aether-apps

# 2. open Files and Terminal from the dock, then go back to the dock/desktop
aether-freezer status
ps -o pid,rss,stat,comm -p "$(cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.procs)"

# 3. after ~120 s with no interaction with Files
cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.freeze      # 1
journalctl -b -u aether-freezer | grep 'AETHER_FREEZER: app=aether-files'
journalctl -b -u aether-freezer | grep 'AETHER_FREEZER_FOCUS: state=none'

# 4. CPU is zero while frozen (both samples identical)
awk '{print $14+$15}' /proc/$(cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.procs)/stat
sleep 5
awk '{print $14+$15}' /proc/$(cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.procs)/stat

# 5. return via the dock: thaw is logged before the app repaints
aether-freezer active aether-files
cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.freeze      # 0
journalctl -b -u aether-freezer | grep 'reason=focus'

# 6. RAM: compare RSS with the app frozen and after a few minutes of pressure
ps -o rss= -p "$(cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.procs)"
```

Honest expectation for step 6: `cgroup.freeze` stops scheduling, it does not by
itself unmap pages. RSS usually stays and the pages become reclaimable under
memory pressure; without swap a large idle app will not hand RAM back until the
kernel needs it. The guaranteed saving is CPU and wakeups (battery), plus the
kernel's ability to reclaim the frozen app's page cache under pressure. If the
owner wants RSS to drop deterministically, the next step is `memory.reclaim` on
freeze plus swap/zram — that trades resume latency for RAM and is a separate
decision, not smuggled into this version.

Also device-gated: the cgroup v2 freezer actually stopping a Slint app, the
compositor journal path/markers on the built image, unit enablement in the built
rootfs, and resume latency measured end to end. None of that is claimed here.
