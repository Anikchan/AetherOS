# P9-T06 — Deterministic fuzz campaign for the update parsers

- Date: 2026-11-29
- Session: S-dev (subagent, `update/**` + CI territory)
- Scope: `update/**`, `.github/workflows/ci.yml`, `os-build/scripts/ci-local.sh`,
  this D6. No other `os-build/` file, no `installer/**` change was needed.
- Roadmap task: `docs/2026/11/16/os-project/03-roadmap-plan.md` §P9-T06 —
  "Security review and fuzzing of installer, package service, Android container
  bridge, and `nexa-lifecycled`" (update parsers slice; the installer and pkg
  campaigns already exist as `installer/tests/fuzz_inputs.rs` and
  `apps/pkg/tests/fuzz_inputs.rs`).

## Acceptance criteria and how they are met

| Criterion | Evidence |
|---|---|
| Deterministic campaign with a fixed seed and a bounded iteration count | `update/tests/fuzz_parsers.rs`: `SEED = 0xA37E_5EED_0000_0001`, `DEFAULT_ITERS = 5_000` per class, `AETHER_FUZZ_ITERS` overrides. Same seed → same inputs on every host, no corpus on disk, no external fuzzer, no nightly toolchain |
| Thousands of mutated inputs from valid fixtures | 4 mutation classes × 5 000 = **20 000** in-memory inputs per default run (plus 200 file-level state loads); the CI gate raises it to 4 × 10 000 = **40 000**. Mutation kinds: byte flips, truncation, span deletion, span duplication (duplicate keys), huge digit runs (absurd lengths/counters/versions), char swaps, multibyte characters, `../../etc/shadow` fragments, pure noise, non-UTF-8 bytes |
| No panic | A panic unwinds out of the harness and fails the test. Two real panics were found and fixed (bugs 1 and 2 below) |
| Errors are typed (`UpdateError` and friends) | State: `io::ErrorKind::InvalidData`; sums: `ChecksumError` (wrapped by `UpdateError::Checksum`); RAUC: `RaucError`; manifest: `UpdateError::InvalidManifest`. Every rejection branch also formats the error to prove `Display` never panics |
| A rejected input never writes state or a slot | `drive_state_machine` clones the state before `install`/`transition` and asserts byte equality on every `Err`; a dedicated test loads 200 mutated state files from disk and asserts the file bytes and the absence of a `.tmp` sibling |
| Runs in CI in seconds | 0.18 s in-test / 1 s wall for 40 000 inputs (debug build, macOS arm64); the default 20 000 runs in 0.09 s |
| `cargo test -p aether-update` stays green | 72 tests pass (was 58: 52 lib + 3 + 3; now 58 lib + 8 fuzz + 3 + 3). No test was removed or loosened |

## Bugs found and fixed

### 1. Panic — `parse_sums` sliced a `&str` at a byte offset inside a character

- Input: a checksum line of **63 ASCII bytes followed by `é`** (two bytes at
  63..65), so byte 64 — the digest/separator boundary — falls inside the
  character.
- Symptom: `thread panicked at core/src/str/mod.rs: end byte index 64 is not a
  char boundary; it is inside 'é'`. A downloading client that feeds a hostile or
  damaged `SHA256SUMS` file aborts instead of reporting a bad checksum.
- Fix: `line.split_at_checked(64)`; a non-boundary split is `ChecksumError::
  Malformed` like every other unusable line (`update/src/checksum.rs`).
- Regression tests: `a_multibyte_character_at_the_digest_boundary_is_rejected_not_a_panic`
  (unit, in `checksum.rs`) and the named fixture in
  `hostile_fixtures_are_rejected_by_name` (fuzz suite).

### 2. Panic — `on_boot` overflowed on a saturated boot counter

- Input: state file with `"boot_attempts": 4294967295` on a pending active slot.
- Symptom: `attempt to add with overflow` (debug) / wrap to 0 (release) at
  `state.boot_attempts += 1`. The same pattern existed for `health_attempts` in
  `HealthService::evaluate`.
- Fix: `saturating_add` in both places (`update/src/lib.rs`, `update/src/health.rs`),
  with a comment naming the untrusted source.
- Regression tests: `a_saturated_boot_attempt_counter_rolls_back_instead_of_overflowing`,
  `a_saturated_health_attempt_counter_does_not_overflow`, and the saturated
  fixtures in the fuzz suite (both a normal budget → immediate rollback, and a
  saturated budget → counter saturates, never wraps).

### 3. Wrong accept — an empty manifest version compared equal to `0.0.0`

- Input: `version = ""` in `manifest.toml`. `version_cmp("", "0.0.0")` was
  `Equal` because every unparsable component decays to `0`, so an empty version
  passed the downgrade gate on a fresh system and was then recorded as the
  installed version — after which *any* version compares as an upgrade.
- Fix: the manifest parser now rejects it. The TOML parse that used to live
  inline in `aether-update` (twice) is now a library function,
  `UpdateManifest::parse`, returning `UpdateError::InvalidManifest` for a
  malformed file, an empty version, or an `image_sha256` that is not 64
  hexadecimal characters. The CLI's `install` and `plan` both call it, so the
  fuzzed entry point is the one production uses.
- Regression tests: `a_manifest_with_an_empty_version_or_short_digest_is_rejected`
  plus the manifest class of the campaign (every accepted manifest is asserted
  to have a non-empty version and a 64-hex digest).

### 4. Wrong accept — a state file could disagree with itself

- Input: duplicate `slots` key (`"a"` twice) whose last value carries
  `"id":"b"`, or an `active` slot missing from the map.
- Symptom: `serde_json` decodes a map last-wins, so `rollback` could compute its
  target from a slot entry whose id does not match the key it was stored under —
  the state machine then rewrites the wrong slot. A missing active slot made
  `active_slot()` return `None` in paths that assume a running slot.
- Fix: `UpdateState::parse` validates the decoded value (each `a`/`b` entry must
  carry the matching `SlotId`; the active slot must exist) and `load` delegates
  to it. Unknown extra slot keys are tolerated so a future layout is not
  rejected.
- Regression tests: `a_state_slot_whose_id_disagrees_with_its_key_is_rejected`,
  `a_state_without_its_active_slot_is_rejected`, and the state class of the
  campaign (every accepted state must round-trip through
  `serde_json::to_string` → `parse` unchanged).

### Documented asymmetry (not a bug, not fixed)

`parse_sums` accepts a `\r` *inside* a filename (one GNU line, faithful to
`sha256sum`), while `render_sums` refuses it (`ChecksumError::InvalidFileName`)
because re-emitting it would be ambiguous. The campaign asserts exactly that:
either the accepted entries re-render and re-parse identically, or the writer
refuses with the typed error.

## Runtime and coverage

```
$ AETHER_FUZZ_ITERS=10000 cargo test -p aether-update --test fuzz_parsers -- --nocapture
fuzz: sums class, 10000 mutations, 3276 accepted
fuzz: rauc status class, 10000 mutations, 2644 accepted
fuzz: manifest class, 10000 mutations, 1123 accepted
fuzz: state class, 10000 mutations, 1315 accepted
test result: ok. 8 passed; 0 failed; ... finished in 0.18s
fuzz campaign: 10000 mutations per class, 1s wall
```

| Input class | Target | Default | CI gate |
|---|---|---|---|
| `state.json` (key order, duplicate keys, counters, ids, non-UTF-8) | `UpdateState::parse` / `load`, then the whole state machine | 5 000 | 10 000 |
| `SHA256SUMS` (gnu `  ` / ` *` separators, multibyte boundaries, traversal names, 1 MiB lines) | `parse_sums`, `render_sums`, `verify_sums_text` | 5 000 | 10 000 |
| `rauc status --output-format=json` | `parse_status` → `sync_state` | 5 000 | 10 000 |
| `manifest.toml` | `UpdateManifest::parse` → `preflight` | 5 000 | 10 000 |
| file-level state loads (bytes written to a real file) | `UpdateState::load` | 200 | 200 |

Total ~20 000 mutated inputs by default, ~40 000 in CI, ≤ 1 s wall including
cargo.

## CI wiring

- `.github/workflows/ci.yml`: new step **"Update parser fuzz campaign (P9-T06)"**
  right after the test summary, `AETHER_FUZZ_ITERS=10000 … -- --nocapture` so the
  per-class counts land in the log (a green step that ran 0 iterations is
  visible).
- `os-build/scripts/ci-local.sh`: new gate **"P9-T06 update fuzz campaign (fixed
  seed)"** in section 5b (runs in the full and `--fast` modes, after the
  host-gated suites). It prints the counts, the per-class wall time and writes
  `target/ci-local/fuzz-update.log`.
- The campaign is also a normal test target, so `cargo test --workspace
  --all-targets` already runs the default 20 000 inputs everywhere.

## Verification log

```
$ cargo test -p aether-update
   58 passed (lib) + 3 (checksum_gate) + 8 (fuzz_parsers) + 3 (rauc_flow) = 72, 0 failed
$ cargo test -p aether-update --test fuzz_parsers            # default 5 000/class
   8 passed; finished in 0.09s
$ bash -n os-build/scripts/ci-local.sh                       # syntax OK
$ ruby -ryaml -e 'YAML.load_file(".github/workflows/ci.yml")' # yaml OK
$ LIBRARY_PATH=/opt/homebrew/lib cargo build --workspace      # Finished (see note)
```

Note on the workspace build: `cargo build --workspace` needs
`LIBRARY_PATH=/opt/homebrew/lib` on this macOS host for `libxkbcommon`
(a pre-existing requirement already documented in `ci-local.sh`); without it the
`aether-compositor` link fails, unrelated to this change.

## What remains (honest gaps)

1. **Real RAUC bundle / CMS fuzzing is not possible yet.** The signed `.raucb`
   container, the `manifest.raucm` header and the CMS `signature` are parsed by
   RAUC and OpenSSL, not by this crate; fuzzing them needs the production CMS
   tooling (`rauc bundle --cert/--key`, a throwaway cert chain) which the
   Personal Edition deliberately does not ship. `update/src/rauc.rs` is covered
   only at the boundary it owns: the `rauc status` JSON it consumes.
2. **`bundle_manifest` does not sanitise its arguments.** A `--version` or
   `--description` containing newlines injects extra keys into the rendered
   `manifest.raucm`. It is not reachable by the parsers and renders from our own
   release pipeline, and RAUC signs the finished bundle, so it cannot survive
   signing; making it fallible would change the CLI contract. Recorded as
   follow-up rather than fixed here to keep the change minimal.
3. **The TOML parser itself** (`toml 1.2.1`) is fuzzed only through
   `UpdateManifest::parse`; its internal panics are the dependency's concern.
   `cargo-fuzz` with libFuzzer and a coverage-guided corpus would be the next
   step if the update path ever accepts a manifest from an untrusted origin.
4. **No crash corpus persistence.** Reproducing a find is a matter of the fixed
   seed plus the named fixture in the suite, not a stored corpus file; if a find
   needs more than the mutation set produces, the fixture list in
   `hostile_fixtures_are_rejected_by_name` is where it belongs.
5. The installer (`installer/tests/fuzz_inputs.rs`) and package service
   (`apps/pkg/tests/fuzz_inputs.rs`) campaigns are unchanged and still cover
   their own parsers; a single workspace-wide fuzz gate could unify the three
   later.
