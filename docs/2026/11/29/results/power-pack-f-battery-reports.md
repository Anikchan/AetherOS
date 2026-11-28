# P7-PK-T03 — Pack F battery reports (BAT-10) — D6

Date: 2026-11-29 (session: power/lifecycle subagent, shared worktree)
Territory: `powerd/**`, `lifecycled/**`, this results file.

## 1. Task picked and why

`P7-PK-T03` — **Pack F: battery reports (text reports, long history)**, "Done
when: BAT-10 works".

Why this one:

- P5-T01..T17 already have code + tests in `lifecycled/` and `powerd/`; their
  remaining items are hardware gates (G-TM1, G-BAT1/2, 72 h soak), not
  implementable on this host.
- Inside P5/P7-PK, Pack D (advanced monitoring) was wired 2026-11-27, Pack E
  (screen-time limits) and Pack G (storage analyzer) landed earlier, and the
  tracker explicitly records **"Pack F pending"**. Nothing in the pack needs
  `apps/taskmanager/**`, so it is startable.
- It is data + export logic, which is exactly the power daemon's territory:
  `powerd/src/report.rs`, `powerd/src/analytics.rs`, the two `powerd` binaries.

Not touched: `apps/taskmanager/**` (apps session), `apps/sandbox/**` (done),
the roadmap tracker and addendum F15 (shared docs, another session owns them).

## 2. Acceptance criteria (from F14 / F15)

| ID | Criterion |
| --- | --- |
| BAT-10 | Text report of BAT-01..BAT-09 for a chosen period (F7 PWR-14). |
| F15 Pack F | "Full text reports and long session history": sessions beyond the core 30 days are kept (F14 section 3: 2 years), and the report can be run for any period. |
| F14 §4 | Missing values say "Not reported by this battery"; derived values are labelled "Estimate"; history gaps are shown as gaps, never as zero use. |
| F14 §3 | Core: sessions 30 days, daily rows 5 years. Pack F: sessions 730 days. |

## 3. What was implemented

`powerd/src/report.rs` (new, Pack F):

- `ReportPeriod { from, to }` with `last_days(now, n)`, `all(now)` and clamping
  (reversed ranges cannot silently produce an empty report).
- `render(&BatteryAnalytics, ReportPeriod, now) -> String`, one section per
  battery item:
  - **BAT-01/02/03** cycle count (with source), health, estimated cycles
    labelled `(Estimate, total discharged energy / full capacity)`.
  - **BAT-02** health trend, one row per day, plus a "Data gaps" line that
    lists the days in the period without samples and states that gaps are not
    zero use. A window ending exactly at midnight does not count the boundary
    day as a gap.
  - **BAT-04** every charge/discharge session in the period (start/end, start
    and end percentage, average power, energy) and total discharged Wh.
  - **BAT-05** daily temperature min/max/average.
  - **BAT-06** minutes above 80 %, times charged to 100 %, and charge-limit
    use (days in use + lowest limit).
  - **BAT-07** time-remaining accuracy per discharge session (estimate at
    session start vs real duration) and the mean error, labelled `(Estimate)`.
  - **BAT-08** energy by app in the period, highest first, top 10.
  - **BAT-09** standby drain per day and the total.
- UTC date/time formatting without a new dependency (Howard Hinnant civil
  algorithm), unit-tested against known dates (1970-01-01, 2000-02-29,
  2024-12-31, 2026-11-29).
- Retention notice in the header: `sessions kept 30 days (core)` or
  `sessions kept 730 days (Pack F long history)`, and an explicit
  "earlier sessions are not kept in core. Install Pack F for up to 2 years"
  note when the requested window starts before the retained history.

`powerd/src/analytics.rs`:

- `BatterySample` gains `remaining_est_secs` (time-left estimate at the sample,
  from the smoothed estimator) and `charge_limit` (the limit actually in
  force). Both `#[serde(default)]`, so stores written by earlier builds load.
- `Session` gains `start_estimate_secs` (estimate when the session opened);
  `DailyBattery` gains `charge_limit_applied` / `charge_limit_min`.
- Retention: `CORE_SESSION_RETENTION_DAYS = 30`, `PACK_F_SESSION_RETENTION_DAYS
  = 730`, `DAILY_RETENTION_DAYS = 5 * 365`; `session_retention_days()`,
  `set_session_retention_days()`, `long_history()`, and `prune(now)` which
  drops sessions/daily rows outside the window and returns the number of
  sessions removed.
- Period queries for the report: `sessions_between`, `daily_between`,
  `energy_by_app_between`, `earliest_activity_at`, `latest_sample`.
- Manual `Default` keeps the 30-day window and a 30-day minute sample buffer.

`powerd/src/daemon.rs`:

- `PowerdConfig.report_pack` (default `false`) selects the retention window on
  load, so a store written by core is immediately pruned to 30 days and a Pack F
  store keeps 730 days.
- `persist()` applies `prune(epoch)` on the existing 300 s cadence — no new
  timer, no new process, matching the F15 "0 idle cost when not in use".
- `tick()` records the charge limit in force on every sample (BAT-06) and keeps
  passing the smoothed estimate through `BatterySample::from_status` (BAT-07).

`powerd/src/bin/`:

- `aether-power-report`: `--days N`, `--from EPOCH [--to EPOCH]`, `--json`,
  `--state PATH`; `--days` and `--from` are mutually exclusive; a missing store
  exits 1 with "missing history is reported, not invented". The raw `--json`
  dump is unchanged.
- `aether-powerd`: `--pack-f` flag and `report_pack = true` in
  `powerd.toml`. Fix while verifying: setting `state_dir` in the config now also
  re-homes `battery-history.json`, `screen-time.json` and
  `pack-d-network.json` (previously only the Pack D file followed `state_dir`,
  so a configured `state_dir` silently wrote history to `$HOME`).

`powerd/README.md`: Pack F status row, new commands, `report_pack` config key,
retention text. No change needed in `lifecycled/` for this task.

## 4. Verification on this host (macOS, no battery)

```
$ cargo test -p aether-powerd -p aether-lifecycled
 aether-lifecycled lib      69 passed; 0 failed
 aether-lifecycled protocol  2 passed; 0 failed
 aether-powerd lib          88 passed; 0 failed   (was 73 before this task)
 other targets               0 tests
```

New powerd tests (15): 10 in `report` (BAT-01..09 coverage, period filtering,
gaps-not-zero, "Not reported" wording, BAT-07 accuracy from the recorded
estimate, BAT-06 charge-limit days, core vs Pack F retention text, empty store,
date formatting), 3 in `analytics` (old-store JSON without the new fields still
loads, prune window core vs Pack F, plus the existing round trip), 2 in `daemon`
(`report_pack` selects 30 vs 730 days, `persist` prunes a 40-day session and
keeps the 1-day one), 1 in `daemon` (`tick` records the charge limit in force).

Cross-crate check: `cargo test -p aether-taskmanager --lib` → 69 passed
(the app session's Activity Manager reads `BatteryAnalytics`; no signature
changed).

CLI smoke test with a synthetic 3-day store (one intentional gap day, one
discharge session with a 4 h estimate and a 3 h real duration, one charge-limit
day, two apps):

```
$ ./target/debug/aether-power-report --state /tmp/aether-fixture-battery.json --days 3
AetherOS battery report (F14 BAT-10)
====================================
Generated: 2026-11-28 21:36 UTC
Period: 2026-11-25 21:36 to 2026-11-28 21:36 UTC (3 days)
Retention: sessions kept 30 days (core); install Pack F for up to 2 years
History starts: 2026-11-25 00:00 UTC
Data gaps: 2 day(s) without samples: 2026-11-26, 2026-11-28
  Gaps are shown as gaps, not as zero use (F14 section 4).

Battery (BAT-01 to BAT-03)
  Cycle count: 142 (reported by the battery)
  Estimated cycles: 0.6 (Estimate, total discharged energy / full capacity)
  Battery health: 87.5% (latest report)

Health trend (BAT-02, one point per day)
  2026-11-25  87.5%
  2026-11-27  87.5%

Charge and discharge sessions (BAT-04, BAT-07)
  Discharge 2026-11-26 06:36 -> 2026-11-26 09:36  start 90.0% end 60.0%  avg 11.0 W  energy 33.00 Wh  estimate at start 4h 00m, actual 3h 00m, error 33.3%
  Discharged in period: 33.00 Wh across 1 discharge session(s)
  Time-remaining accuracy: 1 session(s) with an estimate, mean error 33.3% (Estimate)

Charging habits (BAT-06)
  Time above 80%: 70 min
  Charged to 100%: 1 time(s)
  Charge limit in use: 1 day(s), lowest 80%

Temperature (BAT-05, daily min/max/average)
  2026-11-25  min 28.0 °C  max 34.0 °C  avg 31.0 °C
  2026-11-27  min 28.0 °C  max 34.0 °C  avg 31.0 °C

Standby drain (BAT-09, screen off)
  2026-11-25  4.5% / 6.50 Wh
  2026-11-27  4.5% / 6.50 Wh
  Total: 9.0% / 13.00 Wh

Energy by app (BAT-08)
  org.aether.Browser: 12.40 Wh
  org.aether.Mail: 3.10 Wh
```

Pack F end to end on the CLI (no battery needed, only the config path):

```
$ printf 'state_dir = "/tmp/aether-powerd-smoke"\nreport_pack = true\n' > /tmp/aether-powerd-smoke/powerd.toml
$ ./target/debug/aether-powerd --once --dry-run --config /tmp/aether-powerd-smoke/powerd.toml
$ grep -o '"session_retention_days": [0-9]*' /tmp/aether-powerd-smoke/battery-history.json
"session_retention_days": 730
$ ./target/debug/aether-power-report --state /tmp/aether-powerd-smoke/battery-history.json | sed -n 5p
Retention: sessions kept 730 days (Pack F long history)
$ # same run without report_pack:
"session_retention_days": 30
Retention: sessions kept 30 days (core); install Pack F for up to 2 years
```

`--json`, `--from/--to`, `--help`, the `--days`/`--from` conflict (exit 2) and
the missing-store path (exit 1) were exercised in the same smoke run.

## 5. What remains hardware-gated (Dell: `ssh root@192.168.68.150`)

| Item | Why gated | Proof command / marker |
| --- | --- | --- |
| BAT-AC-01 cycle count matches the system report (G-BAT4) | Needs real battery firmware | `ssh root@192.168.68.150 'cat /sys/class/power_supply/BAT0/cycle_count'` vs `aether-power-report --days 1` line `Cycle count: <N> (reported by the battery)` |
| BAT-AC-03 sessions match percentage changes within 1 % | Needs a real charge/discharge run | `aether-power-report --days 1`, compare `start/end` percentages with `upower -i $(upower -e \| grep BAT)` deltas |
| BAT-AC-05 standby drain within 1 % over 8 h lid closed | Needs the real lid | one night closed, then `aether-power-report --days 1`, `Standby drain` total vs battery percentage drop |
| BAT-AC-02 health one point per day with no gaps while on (G-BAT5) | Needs days of uptime | `grep -c` health rows over several days in `aether-power-report` |
| Pack F install/remove (G-OPT2), settings toggle | Settings UI is S3's territory; the pack side is `report_pack` | `aether-powerd --pack-f --once` then `grep session_retention_days /var/lib/aether/powerd/battery-history.json` → `730`; uninstall → `30` |
| 2-year session history | Real time, cannot be fast-forwarded | retention/prune proven by unit tests; on device the marker is `Retention: sessions kept 730 days (Pack F long history)` |
| F15 cost statement "about 10 MB while generating" | Needs a real 2-year store to measure | `aether-power-report --days 730` peak RSS on the Dell after history accumulates |

Log markers to look for on the device: `Retention: sessions kept 730 days (Pack F
long history)`, `Data gaps: ...` (never a zero-use line), and the
`(Estimate, ...)` label on BAT-03/BAT-07 values.

## 6. Known limits / follow-ups

- Health trend and daily rows are stored per UTC day (`analytics::DAY_SECS`);
  the UI may offset for display. Unchanged from P5-T16.
- The report tool reads the store, not the live daemon; a running daemon writes
  every 300 s, so the newest 5 minutes can be missing.
- `report_pack` is a config flag on `aether-powerd`; wiring it to the Settings →
  Features toggle (F15 Pack F install/remove) belongs to the features/settings
  session. The daemon key is `report_pack`, the flag is `--pack-f`.
- Roadmap tracker (`03-roadmap-plan.md` §4) and addendum F15 status need the
  coordinator to mark Pack F / P7-PK-T03 Done; this session did not edit shared
  docs.
