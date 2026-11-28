# P9-T05 — Image checksums for Personal Edition builds

- Date: 2026-11-29
- Session: S-dev (subagent, update/security territory)
- Scope: `update/**` (+ this D6); no `os-build/`, `apps/`, `compositor/`, `shell/` files touched
- Roadmap task: `docs/2026/11/16/os-project/03-roadmap-plan.md` §P9-T05
  "Checksums for Personal Edition images; signing pipeline deferred — Done when:
  Checksum verified"

## Acceptance criteria and how they are met

| Criterion | Evidence |
|---|---|
| Checksum generation for a Personal Edition image artifact | `aether-update checksum-create --image IMG` writes the GNU sidecar `IMG.sha256` (`<digest>  <basename>`) and prints `CHECKSUM_CREATED … sha256=… size=…` |
| Checksum verification ("Checksum verified") | `aether-update checksum-verify --image IMG` → `CHECKSUM_OK … sha256=… size=… source=…`; a truncated or tampered image exits 1 with `CHECKSUM_FAILED` |
| Sidecar format interoperates with the build-side script | the sidecar written by the crate is verified by `os-build/scripts/image-checksum.sh verify` (transcript below), and the crate parses GNU `sha256sum`/`shasum` output (`<digest>  name` and `*name` binary marker, uppercase digests normalized) |
| Verification actually gates the update | `aether-update install --sums FILE` runs every check read-only first (`plan_update`); on mismatch, missing sidecar, empty image, sidecar/manifest disagreement, downgrade or an update already in progress it exits 1 before the inactive slot or the state file is written |
| Signing pipeline stays deferred (no false authenticity claim) | `UpdateManifest.signature` remains optional and is only *required* (`signature=required`) when present; the crate refuses a signature-bearing manifest without proof. Integrity ≠ authenticity is documented in `update/src/checksum.rs` and `update/config/README.md`: the authenticity layer is the RAUC bundle CMS signature |
| A failed update must never leave the system unbootable | no new state transitions were introduced; the existing state machine's rollback paths are untouched. The checksum gate only *reduces* what can reach a slot. The state file is now replaced atomically, so a power loss while recording an update leaves the previous state |

## Implementation

`update/src/checksum.rs` (new, 12 unit tests)

- `sha256_reader` / `sha256_file` / `sha256_file_with_size`: streamed SHA-256 in
  64 KiB chunks. The previous `sha256_file` read the whole image into memory
  (`fs::read`), which cannot verify a multi-gigabyte Personal Edition image.
- `parse_sums` / `render_sums`: GNU `sha256sum` format, fail-closed (a file with
  any malformed line is rejected rather than silently partially trusted), digest
  normalized to lowercase, `*` binary marker accepted, paths reduced to basenames
  when matching.
- `verify_sidecar` / `verify_sums_text` → `ChecksumVerification { expected,
  actual, size, source }`; mismatch, missing entry, empty image and parse errors
  are typed `ChecksumError` values, never a silent `false`.
- `sidecar_path` (`IMG` → `IMG.sha256`) and `digest_eq` (case-insensitive digest
  comparison — a manifest with uppercase hex previously failed a `!=` check).

`update/src/lib.rs`

- `preflight(state, manifest)`: the downgrade / already-in-progress policy checks
  extracted from `install`, so a dry run and the real install share one source of
  truth. `install` now calls it and compares digests with `digest_eq`.
- `plan_update(state, manifest, image, sums) -> UpdatePlan`: hashes the image
  once (streamed), requires the manifest digest match, and when a sidecar is
  supplied requires it to verify *and* agree with the manifest. Holds a read-only
  `&UpdateState`, so it cannot mutate. `UpdatePlan::render()` emits one
  deterministic `PLAN …` line.
- `UpdateState::save` is atomic: write `state.json.tmp` → `fsync` → `rename` →
  `fsync` the directory. Power loss leaves the old or the new state, never a
  truncated one. `load` still reports a corrupt file as an error instead of
  silently treating it as fresh.
- `UpdateError::Checksum(#[from] ChecksumError)`; a checksum mismatch is still
  reported as `UpdateError::ChecksumMismatch` so existing callers keep their
  error contract.

`update/src/bin/aether-update.rs`

- new `plan`, `checksum-create`, `checksum-verify` commands and a `--sums FILE`
  option on `install`. These four are read-only on state; `plan` prints
  `PLAN …` + `PLAN_OK` and writes nothing. `install` prints the plan line, then
  the existing `STAGED …` line (output contract preserved).

`update/tests/checksum_gate.rs` (new, 3 integration tests, drives the real
binary through `CARGO_BIN_EXE_aether-update`)

1. `cli_publishes_and_verifies_a_personal_edition_artifact` — 200 KiB image
   (crosses several read buffers): create sidecar → parse it → verify → truncate
   the image to 1 KiB → verify fails.
2. `a_bad_download_is_refused_without_writing_state_or_the_inactive_slot` —
   dry run writes no state file; tampered image → `update refused`, no state
   file; restored image installs to slot B `Pending` with active still A; a
   second update is refused with the state file byte-identical; a missing sidecar
   fails closed even though the manifest digest matches.
3. `library_plan_reports_the_checksum_sources_it_verified` — plan reports
   `verified = ["manifest", <sidecar>]`, the streamed size, target B and
   `signature=absent`.

## Verification output

```text
$ cargo test -p aether-update
running 52 tests            # lib: state machine + checksum module
test result: ok. 52 passed; 0 failed; 0 ignored
running 3 tests             # tests/checksum_gate.rs
test result: ok. 3 passed; 0 failed
running 3 tests             # tests/rauc_flow.rs
test result: ok. 3 passed; 0 failed
```

`cargo clippy -p aether-update --all-targets`: no warnings (the crate's only
pre-existing warning, `useless_format` in `UpdateState::slot`, was fixed in the
same file while adding `digest_eq` call sites).

Live CLI transcript (temp dir, 200 000-byte image, real SHA-256):

```text
$ aether-update checksum-create --image aetheros-personal-1.0.img
CHECKSUM_CREATED …/aetheros-personal-1.0.img.sha256 sha256=f4d755c7b72066ca31c9812004daa7294326cda9a489c36baa6b4dd5b4c643f9 size=200000

$ cat aetheros-personal-1.0.img.sha256
f4d755c7b72066ca31c9812004daa7294326cda9a489c36baa6b4dd5b4c643f9  aetheros-personal-1.0.img

$ os-build/scripts/image-checksum.sh verify aetheros-personal-1.0.img
CHECKSUM_OK …/aetheros-personal-1.0.img

$ aether-update checksum-verify --image aetheros-personal-1.0.img
CHECKSUM_OK aetheros-personal-1.0.img sha256=f4d755c7… size=200000 source=…/aetheros-personal-1.0.img.sha256

$ aether-update plan --manifest manifest.toml --image … --sums … --state state.json
PLAN version=1.0.0 target=b image=aetheros-personal-1.0.img size=200000 sha256=f4d755c7… verified=manifest,…/aetheros-personal-1.0.img.sha256 signature=absent
PLAN_OK
(exact exit 0; state.json is not created — `ls` shows only image, sidecar, manifest)

$ aether-update install --manifest manifest.toml --image … --sums … --state state.json
PLAN … signature=absent
STAGED 1.0.0 checksum=f4d755c7…

$ printf 'x' >> aetheros-personal-1.0.img && aether-update install … --sums … --state state.json
update refused: checksum mismatch: manifest f4d755c7…, image 51958847…
exit 1   # slot B stays pending from the earlier good install; nothing else moved
```

## Hardware / keys gated remainder (what a device or CI run must still prove)

1. **Real Personal Edition artifact.** `os-build` must publish
   `aetheros-personal-<version>.img` (+ ISO) and its `SHA256SUMS` with
   `os-build/scripts/image-checksum.sh create`, then the release check is
   `aether-update checksum-verify --image <artifact>` on the built image. That
   needs a completed S1 image build; nothing in this crate blocks it.
2. **Verification on the installed system.** `aether-update plan --manifest …
   --image … --sums …` on the Dell over SSH (image at
   `/var/cache/aether/`) proves the gate with real slot devices
   (`/dev/disk/by-partlabel/aetheros-a|b` present) rather than a temp dir.
3. **A/B write on hardware.** The download → verify → `rauc install` path into
   the inactive partition, followed by the pending → health-pass handshake, is
   still hardware-gated: `rauc install` needs the real bundle and a writable
   `aetheros-b`, and confirming the slot needs a reboot. Command for the device
   run: `aether-update checksum-verify --image /var/cache/aether/X.img &&
   aether-update install --manifest … --image … --sums … && rauc status`.
4. **Power-loss drill.** Pull power during `aether-update install` /
   `health-pass` and confirm the system still boots the last good slot. The
   atomic-save property is unit-tested (simulated truncated temp file); the
   physical drill needs the Dell.
5. **Signing pipeline (deferred by design).** No production keys are used or
   required here. When the signed pipeline lands at public release, the RAUC
   bundle CMS certificate replaces this integrity-only layer as the
   authenticity check; `UpdateManifest.signature` + `signature=required` in the
   plan output are the hook.

## Reproduce

```bash
cargo test -p aether-update
T=$(mktemp -d); head -c 200000 /dev/urandom > "$T/aetheros-personal-1.0.img"
target/debug/aether-update checksum-create --image "$T/aetheros-personal-1.0.img"
target/debug/aether-update checksum-verify --image "$T/aetheros-personal-1.0.img"
```
