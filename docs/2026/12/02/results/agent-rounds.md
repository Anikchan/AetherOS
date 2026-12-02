# On-device agent rounds: what the automation found (3 runs)

- Date: 2026-12-02, image `6fd990fa` (build `46867143066`, commit `7c1a89b`)
- The runner: `/usr/bin/aether-agent`, protocol `/run/aether/agent.fifo`
  (`move`, `click 1|2|3`, `key`, `dump`, `ping`, `sleep`)

## The automation works and it found real bugs

| Round | Result | What it exposed |
| --- | --- | --- |
| 1 | passed=3 failed=1 skipped=11, `channel=unresponsive` | the agent read the unit journal, but the compositor's stdout goes to `/var/log/aether/compositor.log` (the unit redirects it) — every channel check skipped |
| 2 | passed=4 failed=11, `presents=3 for 40 moves` | the channel's `move` changed the pointer position **without damaging**, so no frame was due; a click's press and release were sent in the same call and the client saw only the press; the shell was started **without `--journal`**, so the context-menu marker never reached it |
| 3 | passed=4 failed=11, `presents=14`, `FRAME_SLOW>40ms=2` | the release is now delivered (queued 20 ms and serialised), moves present, and the shell activates menu titles — but several checks are still mis-sequenced or mis-calibrated |

## What the third run proves about the OS (from the same boot's logs)

- **Dock clicks launch apps**: `AETHER_COMPOSITOR_FRAME … windows=7` after the
  agent clicked dock tiles; the `ACTIVATE` lines are there, the runner's offset
  match missed them.
- **Menu bar works**: `AETHER_SHELL_MENU: menu=Edit action=open`,
  `AETHER_SHELL_ACTIVATE: surface=menubar item=Edit` (same for View/Window), and
  a row action (`item=close`).
- **Pointer frames are cheap**: `damage_px=1024 render_ms=2.5 tier=minimal` for
  a cursor-sized frame, i.e. the latency work is doing its job.
- **Health gate healthy**, `BootOrder` Ubuntu-first (`0005`), freezer
  freeze/thaw flips `cgroup.freeze` (R15 passed).
- **The shell restarted once** (`NRestarts=1`) during the run: that is the
  "flash at the bottom then stuck" the owner reported, now reproduced by the
  agent. The restart is what the next round must eliminate (crash signature).

## Runner defects found and fixed this round

- `move` now damages the pointer (R01 presents 3 → 14).
- click releases are queued 20 ms out and any pending release is drained before
  a new press (a right press could pair with a left release).
- the compositor log is read directly and placed **last** in the snapshot, so a
  growing shell journal cannot push new lines below the offset.
- R05 sends Esc first (the logo toggles), R11 moves before `dump` (an idle
  desktop presents nothing), tray x candidates use the measured centres.

## Still failing and why it matters

| Check | Root cause observed |
| --- | --- |
| R02 dock | the clicks launch apps (7 windows) but the runner's `wait_text` offset never matches the `ACTIVATE` line — an assertion bug, not an OS bug |
| R03 typing | blocked on R02 (no dock item recorded) |
| R04 right click | the compositor reports the context target; the shell logs nothing for the *desktop* target yet |
| R05 logo | a click that opens an overlay loses its **release** to the newly mapped surface, so the click never completes — real, and it also explains "clicking an icon sometimes does nothing" |
| R06/R07/R08/R09/R10 | downstream of R05 (no panel opens from the tray candidates the runner tries) |
| R11 dump | the one-shot dump needs a presented frame; the `move` nudge is in, the wait is still too short |
| R01 | two frames in the motion burst exceed 40 ms (softpipe) |

## Next session, in order

1. **Fix the lost release**: open overlay panels on *release*, and make the
   dismiss surface input-transparent (or route a click on the background layer
   to the shell as the dismiss action). This is the single fix behind R05–R10
   and the owner's "click does nothing".
2. **Find the shell restart**: `NRestarts=1` during the agent run; capture the
   panic (the journal has no message, so it needs `RUST_BACKTRACE` and a
   `Restart=on-failure` marker in the unit).
3. **Fix the runner's offsets**: compare per-source offsets (journal vs file)
   instead of one concatenated line number; then R02/R06 should pass without OS
   changes.
4. Re-calibrate R06/R07 tray coordinates from the live `LAYER_CONFIGURE`.
