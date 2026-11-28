# Results — Shell device robustness: reconnect, keepalive, crash markers

- Date: 2026-11-29
- Scope: `shell/**` (`--connect` host) — reconnect, watchdog keepalive,
  crash-safety markers, and a blank-canvas regression the reconnect exposed.
- Crate: `aether-shell` (`shell/src/{main,wayland,supervise,paint,lib}.rs`,
  `shell/tests/supervise.rs`).
- Status: **implemented and verified locally** (headless compositor on the
  macOS dev host); the device checks below are the acceptance run for the Dell.

## 1. What was wrong on the device

| Symptom | Cause | Fix |
| --- | --- | --- |
| Compositor restart → the shell process exits, `Restart=always` repaints the whole desktop | `--connect` treated every socket failure as fatal | Detect the closed socket, reconnect with bounded backoff, keep the Slint tree |
| `AETHER_COMPOSITOR_SHELL_WATCHDOG: state=timeout` on an idle desktop | The host only commits when Slint is dirty; a static desktop commits nothing, and the watchdog (`AETHER_COMPOSITOR_SHELL_WATCHDOG_MS`, default 5000) expires | Re-commit the mapped surfaces with a 1×1 damage every 2 s (no attach, no repaint) |
| A dying host left no reason in the journal | Errors and panics printed only to the shell's own stderr | `AETHER_SHELL_HOST_ERROR: <why>` on stderr before every non-zero exit, plus a panic hook with the same marker |

## 2. Logic

### 2.1 Reconnect (`shell/src/supervise.rs`, `shell/src/main.rs`)

`ReconnectPolicy::default()`: `max_attempts=4`, `base_delay=300 ms`,
`max_delay=4 s`, `healthy_after=60 s`.

- `delay(attempt) = min(base * 2^(attempt-1), max_delay)` →
  300, 600, 1200, 2400 ms (4.5 s of backoff in total).
- `decide(failed, lived)`: a session that lived at least `healthy_after`
  zeroes the budget first, so a compositor restart after hours of uptime
  reconnects as attempt 1 instead of inheriting old failures.
- Every retry logs exactly one line before sleeping:

  ```
  AETHER_SHELL_RECONNECT: attempt=<n> after_ms=<...> reason=<why>
  ```

- After `max_attempts` failures the host prints
  `AETHER_SHELL_HOST_ERROR: <why> (gave up after <n> reconnect attempts)` and
  exits 1, so `aether-shell.service` (`StartLimitBurst=3`,
  `StartLimitIntervalSec=120`) takes over.

Error classification (the host error strings carry a stable prefix,
`supervise::loss_of` matches it):

| Class | Source | Action |
| --- | --- | --- |
| `disconnected:` | `WaylandError::Io` from a roundtrip, `ConnectError` from `connect_to_env` (socket gone) | reconnect with backoff |
| `protocol error:` | `WaylandError::Protocol` or `DispatchError::BadMessage` (this client broke the protocol, e.g. a malformed/failed request) | marker + exit 1, no retry (a retry would repeat the bug) |
| anything else | a missing global (`no wl_shm`), a surface the compositor never configured, an SHM file that cannot be created | marker + exit 1, no retry |

### 2.2 Keepalive (`supervise::KeepaliveClock`, `LayerHost::keepalive`)

- `KEEPALIVE_INTERVAL = 2 s` (the watchdog default is 5 s, so one late frame
  cannot produce a false stall), `KEEPALIVE_LOG_INTERVAL = 60 s`.
- `note_activity(now)` is called for every frame the host really painted, so a
  busy desktop never sends a keepalive.
- When the last commit is `>= 2 s` old, `LayerHost::keepalive()` re-commits
  every **mapped** surface with `damage_buffer(0, 0, 1, 1)`, a
  `wl_surface.frame` request and **no attach** — the compositor re-presents one
  pixel, the existing buffer stays, nothing is repainted, no buffer is replaced.
  Surfaces with an outstanding frame callback are skipped (a compositor that is
  answering callbacks is already alive).
- Marker, at most once a minute:

  ```
  AETHER_SHELL_KEEPALIVE: n=<1,2,3…>
  ```

- `AETHER_SHELL_LAYER_RUN` gained `keepalives=<surface commits>` at the end of
  the line (previously `commits=` counted only painted commits; that number is
  unchanged, which is why the idle-pacing test still reads `paints=1 commits=3`).

### 2.3 Crash safety (`shell/src/main.rs`, `supervise::{error_line, panic_line}`)

- `install_host_error_hook()` is installed before the first surface is created:
  every panic prints `AETHER_SHELL_HOST_ERROR: panic: <message>` (one line,
  newlines folded) and the process still unwinds and exits 101.
- Every non-retryable host failure prints
  `AETHER_SHELL_HOST_ERROR: <why>` and exits 1.
- A reconnect that runs out of attempts prints the same marker (see 2.1).

### 2.4 Regression found while testing the reconnect

After a reconnect the second `LayerPainter` starts with a transparent canvas,
but Slint's window is process-global and was already rendered, so
`draw_if_needed` skipped the render and the menu bar and dock came back
**blank** (measured mean pixel value 0.00 vs 6.96/10.76 in the healthy session)
until something else dirtied those regions. `LayerPainter::new` now calls
`ui.window().request_redraw()` before its first paint, which fills the new
canvas from a full render (measured 6.96/10.89 after the fix).

## 3. Tests

```
cargo test -p aether-shell -p aether-ui      # 203 passed, 0 failed (195 before + 8 new)
cargo test -p aether-shell --test supervise  # 8 passed
```

New pure-logic tests (`shell/tests/supervise.rs`, no socket):

| Test | Proves |
| --- | --- |
| `reconnect_delays_double_up_to_the_cap` | 300/600/1200/2000/2000/2000 ms with a 2 s cap |
| `reconnect_retries_then_gives_up_after_the_bounded_attempts` | attempts are 1-based, every attempt inside the budget retries, the failure after the last attempt gives up |
| `a_healthy_session_resets_the_reconnect_budget` | `lived >= healthy_after` restarts at attempt 1; `healthy_after - 1 ms` does not |
| `a_fresh_failure_after_a_long_session_starts_at_attempt_one` | first failure waits `base_delay` |
| `keepalive_is_quiet_while_the_shell_commits` | no keepalive before the first paint; a commit 200 ms ago keeps it idle |
| `keepalive_fires_after_the_interval_and_logs_at_most_once_a_minute` | one keepalive per 2 s, counter monotonic, exactly one log line in the first minute, the next one after 60 s |
| `error_strings_are_classified_for_the_supervisor` | `disconnected:` / `protocol error:` / fatal classification |
| `the_markers_carry_the_bounded_attempt_and_the_reason` | exact `AETHER_SHELL_RECONNECT` shape, single-line `AETHER_SHELL_HOST_ERROR` / `AETHER_SHELL_HOST_ERROR: panic:` |

The existing end-to-end suite still passes unchanged, including
`frames_follow_the_compositor_and_idle_shell_does_nothing`
(`paints=1 commits=3`, `buffers_released=0`) and
`a_missing_socket_is_an_error_not_a_hang` (still fails with
`cannot connect to wayland-does-not-exist`, now after the bounded 4.5 s of
retries instead of immediately).

## 4. Local end-to-end verification (headless compositor, macOS dev host)

Binary under test: `target/debug/aether-compositor` (headless) +
`target/debug/aether-shell`, private `XDG_RUNTIME_DIR`.

### 4.1 Keepalive greps the watchdog out of an idle desktop

`aether-shell --connect --hold-ms 9000` against a live compositor:

```
AETHER_SHELL_KEEPALIVE: n=1
AETHER_SHELL_LAYER_RUN: paints=1 commits=3 unmaps=0 keys=0 pointers=0 focus=none keepalives=12 elapsed_ms=9748
grep -c SHELL_WATCHDOG compositor.log -> 0
```

`keepalives=12` = 4 keepalive events (at 2/4/6/8 s) × the 3 mapped boot
surfaces. Control run with the same compositor but `--hold-ms 400` (the shell
stops committing, then idles for 9 s):

```
AETHER_COMPOSITOR_SHELL_WATCHDOG: state=timeout idle_ms=5009 timeout_ms=5000 timeouts=1
```

so the watchdog is armed and would report a stalled shell — the zero above is
caused by the keepalive, not by a dormant watchdog.

### 4.2 Reconnect after a compositor crash

Compositor killed with `SIGKILL` at t=3 s, a new one started 0.2 s later:

```
AETHER_SHELL_RECONNECT: attempt=1 after_ms=300 reason=disconnected: Wayland roundtrip failed: Backend error: Io error: Broken pipe (os error 32)
AETHER_SHELL_LAYER_RUN: paints=1 commits=3 unmaps=0 keys=0 pointers=0 focus=none keepalives=12
exit code 0
```

The second session re-created all three boot surfaces (6 `AETHER_SHELL_LAYER_CONFIGURE`
lines) and repainted them with their real pixels (section 2.4).

### 4.3 Give-up path

Compositor killed and never restarted:

```
AETHER_SHELL_RECONNECT: attempt=1 after_ms=300  reason=disconnected: … Broken pipe (os error 32)
AETHER_SHELL_RECONNECT: attempt=2 after_ms=600  reason=disconnected: cannot connect to wayland-0: Could not find wayland compositor
AETHER_SHELL_RECONNECT: attempt=3 after_ms=1200 reason=disconnected: cannot connect to wayland-0: Could not find wayland compositor
AETHER_SHELL_RECONNECT: attempt=4 after_ms=2400 reason=disconnected: cannot connect to wayland-0: Could not find wayland compositor
AETHER_SHELL_HOST_ERROR: disconnected: cannot connect to wayland-0: Could not find wayland compositor (gave up after 4 reconnect attempts)
exit code 1
```

### 4.4 Protocol-error path

A fake Wayland server answered the registry roundtrip with a malformed message:

```
AETHER_SHELL_HOST_ERROR: protocol error: wl_registry failed: Backend error: Protocol error 0 on object @0: Malformed Wayland message.
exit code 1, no AETHER_SHELL_RECONNECT line
```

## 5. Device checks (Dell, after the next image with this commit)

1. **Idle desktop is not reported as stalled** — leave the desktop alone for
   two minutes, then:

   ```
   journalctl -u aether-shell --no-pager | grep AETHER_SHELL_
   grep -c SHELL_WATCHDOG /var/log/aether/compositor.log
   ```

   Expect `AETHER_SHELL_KEEPALIVE: n=1`, `n=2`, … (about one a minute) in the
   journal, `AETHER_SHELL_LAYER_RUN … keepalives=<n>` if the host exits, and
   **0** `SHELL_WATCHDOG: state=timeout` lines for the idle period.

2. **Compositor restart is survived** — prove the reconnect instead of a
   systemd restart (stop the *compositor* service only, which
   `PartOf=aether-session.service` would normally drag the shell down with;
   if the shell was stopped as well, start it again and treat the reconnect
   marker as "not exercised"):

   ```
   systemctl restart aether-session.service
   sleep 3
   journalctl -u aether-shell --no-pager | grep AETHER_SHELL_RECONNECT
   ```

   Expect `AETHER_SHELL_RECONNECT: attempt=1 after_ms=300 reason=disconnected: …`
   and a shell pid that did not change (`systemctl show -p MainPID aether-shell`).
   The cleanest in-process check is to kill the compositor without systemd:
   `pkill -9 aether-compositor`, then `systemctl start aether-session.service`
   within 4 s; the shell must log the reconnect and repaint by itself.

3. **Give-up leaves a reason** — kill the compositor and keep it down:

   ```
   journalctl -u aether-shell --no-pager | grep AETHER_SHELL_HOST_ERROR
   systemctl status aether-shell --no-pager | tail -5
   ```

   Expect one `AETHER_SHELL_HOST_ERROR: disconnected: … (gave up after 4
   reconnect attempts)` before the unit's start limit stops it. The same marker
   reaches the failsafe evidence through `journalctl -u aether-shell` in
   `aether-failsafe.sh` (`/var/log/aether-boot.log` and the
   `aether-fallback.txt` journal tail on the ESP).

4. **No shell-owned watchdog restarts** — `journalctl -u aether-shell` must
   show no `Scheduled restart job` caused by `SHELL_WATCHDOG` during normal
   idle use.

5. **A crash prints its reason** — check that a panic/abort leaves
   `AETHER_SHELL_HOST_ERROR: panic: …` in the journal (for example right after
   a `kill -ABRT`, if the abort hook is reachable; a `kill -9` obviously cannot
   log).

## 6. Files changed

| Path | Purpose |
| --- | --- |
| `shell/src/supervise.rs` (new) | `ReconnectPolicy`, `KeepaliveClock`, error classes, `AETHER_SHELL_RECONNECT` / `AETHER_SHELL_KEEPALIVE` / `AETHER_SHELL_HOST_ERROR` formatting |
| `shell/src/main.rs` | `--connect` reconnect loop, panic hook, `--hold-ms` default 24 h, usage text |
| `shell/src/wayland.rs` | classified host errors (`dispatch_loss`), `LayerHost::keepalive`, keepalive in `run`, `RunStats::keepalives` |
| `shell/src/paint.rs` | request the redraw that fills a reconnected host's fresh canvas |
| `shell/src/lib.rs` | module + re-exports + doc |
| `shell/tests/supervise.rs` (new) | 8 pure-logic tests |

## 7. Notes / remaining risk

- `os-build/board/aetheros/overlay/etc/systemd/system/aether-shell.service`
  still says "The host exits cleanly after --hold-ms (24 h), so restart on any
  exit"; with this change a lost socket is handled in-process first and the
  unit's restart only happens after the bounded give-up. The comment is outside
  this task's territory — update it in the next `os-build` pass.
- `PartOf=aether-session.service` means a `systemctl restart aether-session`
  stops the shell too, so the in-process reconnect matters for a compositor
  that dies on its own (crash, DRM reset) rather than for a unit restart.
- A reconnect starts a fresh `--hold-ms` window; the journal therefore shows one
  `AETHER_SHELL_LAYER_RUN` line per session.
- The keepalive costs one 1×1 commit per mapped surface every 2 s (30 events ×
  the 3 boot surfaces = 90 tiny commits a minute) and **no** pixel repaint, no
  buffer replacement (`buffers_released` stays at 0 for an idle session).
- `wayland-backend` prints one raw `Io error: Broken pipe (os error 32)` line to
  stderr on the disconnect that precedes a successful reconnect; it has no
  marker and is harmless, but it is expected in the journal.
