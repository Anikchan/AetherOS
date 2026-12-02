# `aether-agent` — on-device end-to-end regression runner

- Date: 2026-12-02
- Owner demand: *"I want complete automated testing, autonomous development and
  agent in the OS for regression testing of both UI and backend along with
  features. If required, prepare an agent which can run on the OS for the time
  being to test the UI end to end."*
- Scope: the UI half of `docs/REGRESSION.md` R01–R15, driven by one POSIX-sh
  binary on the running image. The backend/guard half stays the crate tests and
  selftests already wired into `ci-local.sh` / `ci.yml`.

## 1. What ships

| Path | Purpose |
| --- | --- |
| `os-build/board/aetheros/overlay/usr/bin/aether-agent` | The runner, installed at `/usr/bin/aether-agent`. POSIX `sh`, no host tools beyond busybox (`awk`, `od`, `sed`, `grep`, `journalctl`). |
| `os-build/scripts/aether-agent-selfcheck.sh` | Host self-check: parses both scripts, checks `--list` covers R01–R15, checks `--only`, then runs the shipped runner end to end against a fake device. |
| `os-build/scripts/ci-local.sh` | New gate: `aether-agent self-check (fixture device)`. |
| `.github/workflows/ci.yml` | New step: `aether-agent self-check (on-device regression runner)`. |
| `docs/REGRESSION.md` | Every row now names `aether-agent --only R##` as its on-device check, plus section 5 “Running the agent on the device”. |

The runtime channel is the compositor's `/run/aether/agent.fifo`, one command per
line: `move <x> <y>`, `click <1|2|3>`, `key <evdev>`, `keydown <evdev>`,
`keyup <evdev>`, `dump <path>`, `ping`, `sleep <ms>`. The runner treats a missing
`AETHER_COMPOSITOR_AGENT: cmd=… state=ok` line as a failure of that check after
a bounded timeout, so a channel that is not landed yet reports
`channel=absent` instead of hanging.

## 2. The suite and what each check proves

| ID | Check | Proof (evidence the runner asserts) | Bounded wait |
| --- | --- | --- | --- |
| R01 | pointer latency | 40 `move`s ≈1 s; no `AETHER_COMPOSITOR_FRAME_SLOW` with `total_ms > 40` in the window; `PRESENT_SUMMARY presents ≥ 20` | 5 s acks, 8 s summary |
| R02 | dock click opens an app | `AETHER_SHELL_ACTIVATE: surface=dock item=…` + `CLIENT_MAPPED`/`XDG_TOPLEVEL`/`WM_WINDOW` | 2 s per tile, 3 s window |
| R03 | typing reaches the app | dock-app opens, `l s Return` sent, `AETHER_COMPOSITOR_FOCUS: surface=window-*` (not a layer) | 3 s |
| R04 | right click context menu | `AETHER_COMPOSITOR_CONTEXT: target=desktop` + `AETHER_SHELL_CONTEXT: target=desktop action=open rows=…` | 3 s |
| R05 | menus open and a row acts | `AETHER_SHELL_START_MENU: action=open`, `AETHER_SHELL_MENU: menu=… action=open`, `… item=… action=…` | 2–3 s |
| R06 | tray items open panels | `AETHER_SHELL_TRAY: item=… action=open` | 2 s per candidate |
| R07 | brightness slider | `AETHER_SHELL_BRIGHTNESS: value=…` + `/sys/class/backlight/*/brightness` changed; original value restored | 3 s |
| R08 | click outside closes | panel opened, wallpaper click, `AETHER_SHELL_DISMISS: source=desktop` | 3 s |
| R09 | spotlight rows | launcher opens, `dump` PPM, ≥6 text rows in the launcher band | 3 s + dump |
| R10 | power rows enabled | `AETHER_SHELL_MENU: menu=AetherOS item=Restart… action=highlight` and `Shut Down…` — never presses Enter | 2 s |
| R11 | dock icon colours | `dump` PPM, ≥4 distinct hue buckets in the dock band | dump |
| R12 | idle presents | 6 s idle, `PRESENT_SUMMARY full=0 empty>0` | 8 s |
| R13 | health gate | `journalctl -b -u aether-desktop-health` contains `desktop evidence is healthy` | immediate |
| R14 | failsafe → Ubuntu first | `aether-boot-switch status` `BootOrder` first index resolves to a label containing `Ubuntu` | immediate |
| R15 | freezer | `aether-freezer status` exits 0; a test sleeper in a temp cgroup flips `cgroup.freeze` 0→1→0 via `freeze`/`thaw` | immediate |

Timeouts: `AETHER_AGENT_TIMEOUT` (default 3 s) for one marker; R01’s summary
window 8 s; R12’s idle window 8 s (`AETHER_AGENT_IDLE_WAIT`). Every loop is
bounded; there is no unbounded `read` or `wait`.

## 3. Live-desktop safety

- Never reboots, powers off or suspends. R10 only reads `highlight` markers and
  deliberately does not press Enter.
- Restores the backlight value it read before R07.
- Ends with `Esc` ×3 and parks the pointer at (1,1), closing whatever it opened.
- R15 removes its test cgroup and kills its sleeper on success, failure, `INT`
  and `TERM` (trap).
- A missing channel, log line, dump or tool becomes `SKIP`/`FAIL`, never a hang.

## 4. What it cannot prove

- **Pixels it does not look at.** R09 counts bright rows and R11 counts hue
  buckets in two bands of a PPM dump. It does not compare icons to the design,
  measure contrast, or read text; a wrong glyph with the right brightness passes.
- **Physical-only paths.** A real power-off, a real reboot, a firmware
  hand-back, a physical two-finger right click, a Wi-Fi join with the owner’s
  passphrase and the panel’s actual dimming are not exercised. R14 asserts the
  `BootOrder` the firmware reports, not that the next boot happened.
- **Timing under load.** R01 measures the idle desktop. A slow frame caused by
  something else running is reported, but the check cannot attribute the cause.
- **The runtime channel itself.** The producer is the compositor session’s work.
  The runner verifies the protocol’s observable effects; it cannot prove the
  channel is wired correctly beyond the markers the compositor logs.
- **Backend numbers** (R15’s CPU/RSS formula) are the crate/CI half, not this
  runner; R15 here only proves manual freeze/thaw reaches the cgroup.

## 5. Verification (host, no device)

```
$ sh -n os-build/board/aetheros/overlay/usr/bin/aether-agent && \
  bash -n os-build/scripts/aether-agent-selfcheck.sh
$ os-build/board/aetheros/overlay/usr/bin/aether-agent --list
R01  pointer latency
…
R15  freezer reachable and manual freeze/thaw flips cgroup.freeze
$ os-build/scripts/aether-agent-selfcheck.sh
=== aether-agent-selfcheck ===
ok  1 - sh -n os-build/board/aetheros/overlay/usr/bin/aether-agent
ok  2 - bash -n os-build/scripts/aether-agent-selfcheck.sh
ok  3 - --list names R01..R15 once each, in order
ok  4 - --list prints a name for every row
ok  5 - an unknown option exits 2
ok  6 - an unknown --only id exits 2
ok  7 - --only R03,R04 runs and passes those two
ok  8 - --only R03,R04 leaves R01 out
ok  9 - the fixture run exits 0
ok 10 - the fixture run reports passed=15 failed=0 skipped=0
ok 11 - the fixture run printed no FAIL rows
ok 12 - R01 pointer-latency assertions run against the fixture log
ok 13 - every command written is a documented protocol verb (94 commands)
ok 14 - R07 restored the backlight value
=== aether-agent-selfcheck: PASS (14 cases) ===
```

`bash os-build/scripts/check-regression-doc.sh` → PASS, and
`bash os-build/scripts/check-image-capabilities.sh --strict` → OK, confirm the
new overlay script did not break the document or the image tool contract.

## 6. The exact on-device command

```bash
aether-agent
```

Expected tail:

```
AETHER_AGENT: channel=present fifo=/run/aether/agent.fifo screen=1920x1080
PASS  R01  pointer latency  moves=40 presents=… slow=0 full=0
…
AETHER_AGENT: passed=15 failed=0 skipped=0
```

Debug a single row with `aether-agent --only R03,R04`; list ids with
`aether-agent --list`. Exit status 0 = no failure, 1 = a row failed, 2 = usage.
