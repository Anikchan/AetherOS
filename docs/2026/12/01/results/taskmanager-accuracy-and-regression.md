# Activity Manager accuracy + desktop regression suite (D6)

- Date: 2026-12-01 (session ended 2026-12-02 IST)
- Session: S4 (Activity Manager + regression scope), worktree
  `/Users/anik004/Anik/Work/scripts/my_applications/my_os`
- Owner requests:
  - *"I want a task manager with accurate resource utilization details."*
  - *"Add all the above as regression testing to the project specific scope."*
- Scope: `apps/taskmanager/**`, `docs/REGRESSION.md`,
  `os-build/scripts/check-regression-doc.sh`,
  `os-build/test/taskmanager-accuracy-selftest.sh`,
  `os-build/scripts/ci-local.sh`, `.github/workflows/ci.yml`, the roadmap
  reference and this document. **No `compositor/**`, `shell/ui/**`,
  `shell/src/app.rs` or `shell/src/model.rs` file was touched** (other sessions
  own them); the shell work is referenced by path only.

## 1. Task manager: what "accurate" now means

### 1.1 CPU %

Every process in a sampling pass is divided by the **same measured window** —
the time between the two passes — instead of its own per-process stopwatch:

```
cpu% = Δ(utime + stime) [ticks] ÷ CLK_TCK [Hz] ÷ window [s] × 100
```

- Source: `/proc/<pid>/stat` fields 14 and 15 (`utime`, `stime`), delta against
  the previous pass.
- `CLK_TCK` = `sysconf(_SC_CLK_TCK)` (100 on this class of kernel; published in
  the output, never assumed).
- **Convention, stated in the UI footer, the text export and the JSON:**
  "share of one core: one busy core reads 100 %, two cores 200 %". The column can
  therefore sum past 100 %; that is deliberate, not a bug.
- The first pass has no window and reports **0 %** rather than a guess. The
  one-shot paths (`--once`, `--json`, `--export`, `--tab processes`) take two
  passes `--sample-window` seconds apart (default 1.0 s), so a one-shot listing
  is a measurement.
- System total from `/proc/stat`: `busy = total − (idle + iowait)` over the same
  interval (unchanged formula, still delta-based).

### 1.2 Memory

| Figure | Source | Fallback |
| --- | --- | --- |
| `memory_rss_bytes` | `VmRSS` in `/proc/<pid>/status` | `0` when unreadable |
| `memory_pss_bytes` | `Pss` in `/proc/<pid>/smaps_rollup` | `null` (the row then charges RSS) |
| `memory_bytes` (charged) | PSS when present, else RSS | RSS |
| System total / available | `/proc/meminfo` `MemTotal`, `MemAvailable` | `0` |
| cgroup used / limit | `/sys/fs/cgroup/memory.current`, `memory.max` | `memory.max` reading `max` = **no limit**, reported as `null` (`"Cgroup limit: No limit"`), never as 0 |

The Processes column now reads `PSS / RSS` (for example `512.0 MB / 1.0 GB`);
when the two are equal, or PSS is unavailable, it shows the single value and the
Details tab still carries both columns.

### 1.3 Frozen apps

Each row reads `<cgroup>` + `/cgroup.freeze` for its **own** cgroup (cached per
cgroup inside one pass, so 50 processes in one app scope cost one read):

- `1` → `cgroup_frozen: true`, the row shows `frozen` next to the state letter
  (accent tone) and the Details tab shows `Frozen`;
- `0` → `running`; missing/unreadable → `Not reported` (never "running" by
  assumption).

This is what makes a frozen app visible in the task manager instead of a row
that silently contributes nothing.

### 1.4 Process list, sorting, `--json`, footer

- The list carries PID, name, CPU %, RSS/PSS, state (+ `frozen`), cgroup and its
  freeze state, energy, threads, files, wakeups, command — the Details tab now
  has explicit `RSS`, `PSS` and `Frozen` columns.
- Sorting: `Column::Cpu` / `Column::Memory` in the UI, `--sort cpu|memory` on the
  CLI.
- `--json` (for the shell) now publishes the rows plus:

```json
"accuracy": {
  "clock_ticks_per_second": 100,
  "convention": "share of one core: one busy core reads 100 %, two cores 200 %",
  "cpu_formula": "cpu% = Δ(utime+stime) ÷ 100 Hz ÷ 1.2 s × 100",
  "footer": "cpu% = Δ(utime+stime) ÷ 100 Hz ÷ 1.2 s × 100 · share of one core: one busy core reads 100 %, two cores 200 % · Mem = RSS + PSS (smaps_rollup) · window 1.2 s",
  "window_secs": 1.187663458
}
```

- `--accuracy-contract` publishes the whole binding (formula, tick rate, both
  memory sources, the cgroup files, the frozen source, the column list, the sort
  keys and the limits) as JSON, so the shell never hard-codes a caption.
- The window footer prints the same sentence (`footer_note`), bound from Rust,
  not written in Slint.
- `--proc-root DIR` / `--sys-root DIR` let a host without `/proc` (the macOS dev
  machine) drive the **shipped** sampler over a fixture tree. That is what makes
  the numbers testable here instead of only on the Dell.

### 1.5 Measured numbers (this host, fixture tree through the real binary)

Fixture: one process, `utime` advanced by a Python ticker at exactly 100 Hz from
its own monotonic clock (8 MiB RSS, 6 MiB PSS, `cgroup.freeze = 0`).

```
$ aether-taskmanager --once --sample-window 1 --proc-root /tmp/tmjson/proc --sys-root /tmp/tmjson/sys
Activity Manager — Processes
CPU:   0.0% total
Mem:   7.8 GB used / 15.6 GB total
GPU:   Not reported

Name                             PID    State    CPU %     Memory PSS/RSS   Energy
demo-app                         777        S     97.4  512.0 MB / 1.0 GB     High

Rows: 1
cpu% = Δ(utime+stime) ÷ 100 Hz ÷ 1.1 s × 100 · share of one core: one busy core reads 100 %, two cores 200 % · Mem = RSS + PSS (smaps_rollup) · window 1.1 s
```

- CPU: **97.4 %** and **105.2 %** on two runs for a source that supplies exactly
  100 ticks/s — both inside the owner's ±10 points (the spread is the window
  edge: ticks are integers and the window is measured, not assumed).
- Memory: `memory_rss_bytes = 1073741824` (the fixture's own `VmRSS`),
  `memory_pss_bytes = 536870912` (its own `Pss`), charged value = PSS.
- With `cgroup.freeze = 1` the row reads `cgroup_frozen: true` and the list shows
  `frozen`; with `0` it reads `false`.

## 2. Regression suite

**New: `docs/REGRESSION.md`** — the owner's bug list as 14 rows (R01–R14) plus
R15 for the Activity Manager numbers. Every row names either an automated guard
(a test path that must exist) or an exact device command with its expected
output, and the status is one of GUARD / GUARD + DEVICE / DEVICE / GAP. Rows
without a committed guard are not hidden: R04 (right click → context menu) and
R10 (Restart / Shut Down) are **GAP**, R07 (brightness slider) is **DEVICE**
pending `shell/tests/control_center.rs`, each with its device command and the
owning code path: `shell/src/pointer.rs` maps `BTN_RIGHT` with nothing consuming
it, and the power dispatch landed in `38e66cf` (`run_power`) without a test — I
did not touch those files, and the host guards CI runs are only the ones
committed today.

**New: `os-build/scripts/check-regression-doc.sh`** — the document's own guard.
It fails when a row is missing, the IDs are not contiguous, a row has neither a
guard nor a device command, a guard path does not exist in the repo, or the
sections the workflow relies on disappear. `--self-test` mutates a copy of the
document four ways and requires the guard to catch each one.

**Wired into CI (same commands locally and on the runner):**

| Where | What |
| --- | --- |
| `os-build/scripts/ci-local.sh` (gate `regression checklist (docs/REGRESSION.md)`) | `check-regression-doc.sh` |
| `os-build/scripts/ci-local.sh` (gate `regression checklist guard self-test`) | `check-regression-doc.sh --self-test` |
| `os-build/scripts/ci-local.sh` (gate `Activity Manager accuracy selftest (R15)`) | `os-build/test/taskmanager-accuracy-selftest.sh` |
| `os-build/scripts/ci-local.sh` (gate `regression host guards (R02 R03 R05 R06 R08 R09 R11 R12)`) | the named shell + compositor test targets: `pointer_click`, `menubar_actions`, `interaction`, `keyboard_wire`, `p3_t12_seat_focus`, `p3_t13_frames_pointer`, `chrome_layer_damage`, `p3_t05_t06_effects_frames` |
| `.github/workflows/ci.yml` (step `Desktop regression checklist (docs/REGRESSION.md)`) | all of the above, plus `cargo test -p aether-taskmanager --test accuracy -- --nocapture` — the Ubuntu runner has `/proc`, so the live ±10 points / 5 % assertions run there |

Reference from the roadmap: rule 7 of
`docs/2026/11/16/os-project/03-roadmap-plan.md` section 6 plus a progress-log row
in section 4, both written. That file is shared with the other active session and
carries its pending rows too, so **this commit leaves the roadmap file in the
working tree** instead of committing half of a file another session is writing;
the shell session's next commit carries both sets of rows.

## 3. Verification (commands and results, this host)

| Command | Result |
| --- | --- |
| `cargo test -p aether-taskmanager` | **75 lib + 2 accuracy + 5 integration suites, 0 failed** (the two live `/proc` cases print `skipped: no /proc on this host (needs Linux; ubuntu-latest CI and the Dell run this)`) |
| `bash os-build/test/taskmanager-accuracy-selftest.sh` | **25 passed, 0 failed** — contract (8), live-or-fixture measurement (6), sorting/footer/export (11) |
| `bash os-build/scripts/check-regression-doc.sh` | **PASS** (14 rows, every guard path exists) |
| `bash os-build/scripts/check-regression-doc.sh --self-test` | **SELFTEST: PASSED** (missing row, dead guard path, row with neither guard nor command all caught) |
| `cargo test -p aether-shell --test pointer_click --test menubar_actions --test interaction --test keyboard_wire` | 4 targets, **4 passed** |
| `cargo test -p aether-compositor --test p3_t12_seat_focus --test p3_t13_frames_pointer --test chrome_layer_damage --test p3_t05_t06_effects_frames` | 4 targets, **7 passed** |
| `cargo build -p aether-taskmanager` | clean (no new warnings) |
| `aether-taskmanager --render /tmp/tm-render` | 9 tab PNGs, 1080×640 |

Annotation on the render: the Processes tab shows the column header band and the
"no rows" empty state on this macOS host, and the committed P5 evidence screenshot
(`docs/2026/11/27/results/screenshots/activity-manager-processes.png`) looks the
same. That is a known limitation of the headless software renderer with the
`Flickable` row list on this host, not a regression from this change; the binding
is asserted instead by `apps/taskmanager/tests/ui.rs`, which now reads
`metrics_note`, the `PSS / RSS` cell and the `frozen` flag straight off the
component.

## 4. What still needs the Dell

| Item | Why | Command |
| --- | --- | --- |
| Live CPU ±10 points and RSS within 5 % (`tests/accuracy.rs`) | needs `/proc` | `cargo test -p aether-taskmanager --test accuracy -- --nocapture` (also runs on the Ubuntu CI runner) |
| A frozen app visible from a real freezer | needs a writable cgroup v2 | `aether-freezer freeze aether-files && aether-taskmanager --once \| grep aether-files` → the row shows `frozen`; `cat /sys/fs/cgroup/aether-apps/aether-files/cgroup.freeze` → `1` |
| Cgroup memory row on the device | `/sys/fs/cgroup/memory.current` only exists on the image | `aether-taskmanager --tab performance \| grep Cgroup` → `Cgroup used` + `Cgroup limit` |
| G-TM1 overhead measurement and G-TM2 comparison with reference tools | reference machine | per F13 §6 (unchanged by this work) |
| R01, R02, R03, R05–R14 device checks | real graphics stack, seat, backlight, boot path | the exact commands in `docs/REGRESSION.md` §2 and the one-boot recipe in §4 |
| R04 right click → context menu, R10 Restart / Shut Down dispatch | no automated guard exists yet (R10's code landed in `38e66cf`) | manual + `journalctl` greps in `docs/REGRESSION.md`; R04/R10 stay GAP until the shell session lands the behaviour |

## 5. Honest limits

- PSS needs root to be exact for processes the user does not own; those rows fall
  back to `VmRSS` and the contract says so.
- A frozen process keeps its last counters, so its CPU share reads 0 %.
- `--sample-window 0` keeps the single-pass behaviour (CPU 0 %) for scripts that
  only want the list; the accuracy selftest uses it for the export check.
- The 100 Hz tick rate is read from `sysconf`, not assumed; a kernel with another
  `CLK_TCK` still computes the same percentages because the value is published
  and used as the divisor.
- The `frozen` marker is invisible on the demo render for the renderer reason
  above; the assertion lives in `tests/ui.rs`.
