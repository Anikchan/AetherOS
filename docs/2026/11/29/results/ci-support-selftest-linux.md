# Open defect: the support-bundle self-test fails on the Linux runner

- Date: 2026-11-29
- Status: **open**, recorded rather than guessed at
- CI run: 46231055001, step "Boot-switch and support-bundle self-tests"

`os-build/test/support-selftest.sh` passes on macOS (**42 passed, 0 failed**) and
fails on the Ubuntu runner. The failing cases are the *member content* checks;
the bundle itself is created and the member list is correct:

```
ok  6 - bundle created under /var/log
ok  7 - bundle has the expected member list
not ok  8 - proc cmdline captured
         got [], expected [root=PARTUUID=deadbeef aether.boot=stay console=ttyS0]
not ok  9 - os-release captured
not ok 10 - ui-build captured
not ok 11 - drivers listed        missing [aether_compositor]
not ok 12 - unit status captured  missing [aether-session.service loaded active running]
not ok 13 - journalctl boot log captured  missing [journal line]
ok 14 - journal is bounded to 5000 lines
```

## What this tells us

- The collector runs and produces a bundle with the right members (6, 7, 14 pass),
  so the failure is in how the harness reads members back, or in what the stubs
  wrote into the fake root — not in the tar packaging itself.
- `not ok 11` says the *drivers* member exists but lacks the stub's `lsmod` line,
  while `not ok 12` says the unit-status member lacks the `systemctl` stub line.
  Both are produced by stubs in `$T/bin`, so the suspicion is the
  `member()` helper (`tar -xzOf "$1" --include="*/$2"`, a GNU-only include
  pattern) or the stub `PATH` resolution on Linux, not the collector.
- `not ok 8/9/10` read files written directly into the fake root, so a second
  candidate is the `AETHER_SUPPORT_ROOT` prefix handling on a host where the real
  `/proc` and `/etc` exist.

## Next step (for the next session)

Reproduce in a Linux container (`docker run rust:1.100-bookworm` is already used
by another suite), then either:
1. replace `member()` with a portable `tar -tzf | filter | tar -xzOf -` sequence,
   or
2. set `AETHER_SUPPORT_ROOT` explicitly for every capture path and assert with
   `grep -F` on the extracted file.

The product is not affected: on the Dell, `aether-support` produced a bundle with
all 23 members and redacted output (2026-11-28 run). This is a harness portability
bug in a diagnostic tool's self-test.
