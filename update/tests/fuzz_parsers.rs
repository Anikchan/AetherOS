//! P9-T06 — deterministic fuzz campaign for the update parsers.
//!
//! The four untrusted inputs an update touches are the state file, the
//! `SHA256SUMS` sidecar, the `rauc status --output-format=json` document and the
//! TOML manifest. All four are mutated here from valid fixtures with a
//! fixed-seed LCG, so the campaign is byte-identical on every host and runs in
//! seconds inside `cargo test -p aether-update` (no external fuzzer, no corpus
//! on disk, no nightly toolchain).
//!
//! Every mutated input must satisfy the same contract:
//!
//! 1. **no panic** — a panic fails the test by unwinding out of the harness;
//! 2. **typed errors** — a rejection is an `io::Error`/`UpdateError`/
//!    `ChecksumError`/`RaucError`, never a silent success;
//! 3. **no writes on rejection** — a refused input leaves the state, the slot
//!    map and the file on disk exactly as they were.
//!
//! Input classes: byte flips, truncation, deletions, duplicated spans
//! (duplicate keys), huge numeric runs (absurd lengths/counters), multibyte
//! characters at fixed byte offsets, non-UTF-8 bytes, path traversal filenames,
//! and fully random noise. `AETHER_FUZZ_ITERS` overrides the per-class count.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use aether_update::checksum::{verify_sums_text, ChecksumError};
use aether_update::rauc::{parse_status, sync_state, RaucError};
use aether_update::{
    health_check, install, on_boot, parse_sums, plan_update, preflight, render_sums,
    rollback, stage_pending, ChecksumEntry, SlotState, UpdateError, UpdateManifest, UpdateState,
};

/// Fixed seed: the campaign must replay exactly on every run and every host.
const SEED: u64 = 0xA37E_5EED_0000_0001;
/// Mutations per input class when `AETHER_FUZZ_ITERS` is unset.
const DEFAULT_ITERS: usize = 5_000;

const STATUS_JSON: &str = r#"{
  "compatible": "aetheros",
  "booted": "rootfs.0",
  "slots": {
    "rootfs.0": {"class":"rootfs","device":"/dev/disk/by-partlabel/aetheros-a","type":"raw","bootname":"A","state":"booted","status":"ok","boot_good":true},
    "rootfs.1": {"class":"rootfs","device":"/dev/disk/by-partlabel/aetheros-b","type":"raw","bootname":"B","state":"inactive","status":"ok","boot_good":null}
  }
}"#;

const DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound.max(1) as u64) as usize
    }
}

fn iterations() -> usize {
    std::env::var("AETHER_FUZZ_ITERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value: &usize| *value > 0)
        .unwrap_or(DEFAULT_ITERS)
}

/// Characters that break JSON, TOML, the GNU checksum format, or UTF-8 slicing.
const HOSTILE: &[char] = &[
    '{', '}', '[', ']', ':', ',', '"', '\\', '/', '\'', '=', '.', '*', '%', '\0', '\n', '\r', '\t',
    '\u{7f}', 'é', 'ß', '運', '🎉', '9', '0', '-', '@',
];

fn sums_text() -> String {
    format!("{DIGEST}  aetheros-rootfs.squashfs\n")
}

fn state_text() -> String {
    serde_json::to_string(&UpdateState::default()).expect("the default state serializes")
}

fn manifest_text() -> String {
    format!("version = \"1.1.0\"\nimage_sha256 = \"{DIGEST}\"\nnotes = \"fixture\"\n")
}

/// One structural mutation of `base`.
///
/// Working on `Vec<char>` keeps every edit on a character boundary, so the fuzz
/// loop itself can never panic; boundary sensitivity is then injected
/// deliberately (case 6) because the parsers slice by *byte* index.
fn mutate(lcg: &mut Lcg, base: &str) -> String {
    let mut chars: Vec<char> = base.chars().collect();
    let len = chars.len();
    match lcg.below(10) {
        // 0: flip one character to a hostile one.
        0 if len > 0 => chars[lcg.below(len)] = HOSTILE[lcg.below(HOSTILE.len())],
        // 1: truncate.
        1 if len > 0 => chars.truncate(lcg.below(len)),
        // 2: delete a span (covers a missing key, a severed brace, a broken line).
        2 if len > 1 => {
            let start = lcg.below(len);
            let end = start + 1 + lcg.below(len - start);
            chars.drain(start..end.min(len));
        }
        // 3: duplicate a span in place — the source of duplicate JSON/TOML keys.
        3 if len > 0 => {
            let start = lcg.below(len);
            let end = start + 1 + lcg.below(len - start);
            let span: Vec<char> = chars[start..end.min(len)].to_vec();
            let at = end.min(len);
            for (offset, character) in span.into_iter().enumerate() {
                chars.insert(at + offset, character);
            }
        }
        // 4: absurd numeric run — huge lengths, huge counters, huge versions.
        4 => {
            let digits = vec!['9'; 1 + lcg.below(40)];
            let at = lcg.below(len + 1);
            for (offset, digit) in digits.into_iter().enumerate() {
                chars.insert(at + offset, digit);
            }
        }
        // 5: swap two characters (a typo-shaped mutation).
        5 if len > 1 => {
            let a = lcg.below(len);
            let b = lcg.below(len);
            chars.swap(a, b);
        }
        // 6: multibyte character at a byte offset a parser may slice at.
        6 => {
            let at = lcg.below(len + 1);
            let character = ['é', '運', '🎉'][lcg.below(3)];
            chars.insert(at, character);
            let extra = 1 + lcg.below(3);
            for _ in 0..extra {
                let at = lcg.below(chars.len() + 1);
                chars.insert(at, character);
            }
        }
        // 7: path traversal fragment.
        7 => {
            let at = lcg.below(len + 1);
            for (offset, character) in "../../etc/shadow".chars().enumerate() {
                chars.insert(at + offset, character);
            }
        }
        // 8: pure noise from the hostile alphabet.
        8 => {
            let length = lcg.below(512);
            chars = (0..length).map(|_| HOSTILE[lcg.below(HOSTILE.len())]).collect();
        }
        // 9 (and every unreachable arm above): append a hostile character.
        _ => chars.push(HOSTILE[lcg.below(HOSTILE.len())]),
    }
    chars.into_iter().collect()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aether-update-fuzz-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 64-byte image so hashing stays cheap inside the loop.
fn write_image(path: &Path) -> String {
    fs::write(path, (0..64u8).collect::<Vec<u8>>()).unwrap();
    aether_update::sha256_file(path).unwrap()
}

/// Exercise the state machine on whatever the parser accepted.
///
/// Nothing here may panic, and every refusal must leave `state` untouched.
fn drive_state_machine(state: &UpdateState, image: &Path, digest: &str) {
    let manifest = UpdateManifest {
        version: "9.9.9".into(),
        image_sha256: digest.into(),
        signature: None,
        min_version: None,
        notes: String::new(),
    };

    // Read-only gates: cannot write by construction, must only report.
    let before = state.clone();
    if let Err(error) = preflight(state, &manifest) {
        assert_eq!(*state, before, "a refused preflight changed the state");
        let _ = error.to_string();
    }

    // Dry run: verifies the image and the slot policy, writes nothing.
    match plan_update(state, &manifest, image, None) {
        Ok(plan) => {
            assert!(!plan.image_sha256.is_empty());
            let _ = plan.render();
        }
        Err(error) => {
            assert_eq!(*state, before, "a refused plan changed the state: {error}");
            let _ = error.to_string();
        }
    }

    // Mutating transitions: on an error the state must be byte-identical.
    let mut mutated = state.clone();
    if let Err(error) = install(&mut mutated, &manifest, digest, true) {
        assert_eq!(mutated, *state, "a refused install wrote a slot: {error}");
    }
    for (step, outcome) in [
        ("on_boot", on_boot(&mut mutated).map(|rolled_back| rolled_back.to_string())),
        ("health-pass", health_check(&mut mutated, true).map(|rolled_back| rolled_back.to_string())),
        ("health-fail", health_check(&mut mutated, false).map(|rolled_back| rolled_back.to_string())),
        (
            "activate",
            aether_update::activate_pending(&mut mutated).map(|()| String::new()),
        ),
        ("rollback", rollback(&mut mutated).map(|()| String::new())),
        (
            "stage-b",
            stage_pending(&mut mutated, aether_update::SlotId::B).map(|()| String::new()),
        ),
    ] {
        match outcome {
            Ok(_) => {}
            Err(error) => {
                let _ = format!("{step}: {error}");
            }
        }
    }
    for slot in mutated.slots.values() {
        assert!(
            matches!(
                slot.state,
                SlotState::Active | SlotState::Good | SlotState::Pending | SlotState::Bad | SlotState::Empty
            ),
            "a decoded slot state is always one of the five"
        );
    }
}

#[test]
fn state_parser_never_panics_and_rejects_with_io_errors() {
    let dir = temp_dir("state");
    let image = dir.join("aetheros-rootfs.squashfs");
    let digest = write_image(&image);
    let base = state_text();
    let mut lcg = Lcg::new(SEED);
    let mut accepted = 0usize;
    for _ in 0..iterations() {
        let text = mutate(&mut lcg, &base);
        match UpdateState::parse(&text) {
            Ok(state) => {
                accepted += 1;
                drive_state_machine(&state, &image, &digest);
                // Round-tripping an accepted state must stay accepted.
                let rendered =
                    serde_json::to_string(&state).expect("an accepted state serializes");
                let reloaded = UpdateState::parse(&rendered).expect("a saved state reloads");
                assert_eq!(reloaded, state, "state round-trip changed the value");
            }
            Err(error) => {
                assert_eq!(
                    error.kind(),
                    io::ErrorKind::InvalidData,
                    "a rejected state file is InvalidData: {error} (input {text:?})"
                );
                let _ = error.to_string();
            }
        }
    }
    assert!(accepted > 0, "the campaign must accept at least one mutation");
    println!("fuzz: state class, {} mutations, {accepted} accepted", iterations());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_rejected_state_file_is_never_rewritten_on_disk() {
    let dir = temp_dir("state-file");
    let path = dir.join("state.json");
    let temp = dir.join("state.json.tmp");
    let base = state_text();
    let mut lcg = Lcg::new(SEED ^ 0x5151);
    for _ in 0..200 {
        let text = mutate(&mut lcg, &base);
        fs::write(&path, &text).unwrap();
        let before = fs::read(&path).unwrap();
        if UpdateState::load(&path).is_err() {
            assert_eq!(fs::read(&path).unwrap(), before, "load rewrote a rejected file");
            assert!(!temp.exists(), "load left a temp file next to a rejected state");
        }
    }
    // Non-UTF-8 bytes are a typed i/o error at the file boundary, not a panic.
    fs::write(&path, [0x7b, 0x22, 0xff, 0xfe, 0x00, 0x7d]).unwrap();
    let error = UpdateState::load(&path).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn sums_parser_never_panics_and_only_accepts_gnu_lines() {
    let dir = temp_dir("sums");
    let image = dir.join("aetheros-rootfs.squashfs");
    let _ = write_image(&image);
    let base = sums_text();
    let mut lcg = Lcg::new(SEED ^ 0x1337);
    let mut accepted = 0usize;
    for _ in 0..iterations() {
        let text = mutate(&mut lcg, &base);
        match parse_sums(&text) {
            Ok(entries) => {
                accepted += 1;
                for entry in &entries {
                    // A "wrong accept" would be a digest that is not a digest.
                    assert_eq!(entry.digest.len(), 64, "accepted a non-digest: {entry:?}");
                    assert!(
                        entry.digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
                        "accepted a non-hex digest: {entry:?}"
                    );
                    assert!(entry.digest.chars().all(|c| !c.is_ascii_uppercase()), "digest is normalized");
                    assert!(!entry.filename.is_empty(), "accepted an empty filename");
                }
                // The writer is deliberately stricter than the reader: a
                // filename carrying `\r` parses (one GNU line) but cannot be
                // re-emitted without ambiguity.
                match render_sums(&entries) {
                    Ok(rendered) => {
                        let reparsed = parse_sums(&rendered).expect("a rendered file parses back");
                        assert_eq!(reparsed, entries, "sums round-trip changed the entries");
                    }
                    Err(error) => assert!(
                        matches!(error, ChecksumError::InvalidFileName(_)),
                        "re-rendering an accepted entry failed for another reason: {error}"
                    ),
                }
            }
            Err(error) => {
                let _ = error.to_string();
            }
        }
        // Verification is the write-free consumer of the same parser.
        match verify_sums_text(&image, &text, "fuzz") {
            Ok(verification) => assert_eq!(verification.filename, "aetheros-rootfs.squashfs"),
            Err(error) => {
                let _ = error.to_string();
            }
        }
    }
    assert!(accepted > 0, "the campaign must accept at least one mutation");
    println!("fuzz: sums class, {} mutations, {accepted} accepted", iterations());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_path_traversal_entry_is_only_compared_never_opened() {
    let dir = temp_dir("traversal");
    let image = dir.join("aetheros-rootfs.squashfs");
    let digest = write_image(&image);
    // The traversal never reaches the filesystem: the entry name is compared
    // against the image's basename, so this is a plain mismatch.
    let text = format!("{digest}  ../../../etc/shadow\n");
    let error = verify_sums_text(&image, &text, "fixture").unwrap_err();
    assert!(matches!(error, ChecksumError::MissingEntry { .. }), "{error}");
    // A traversal that *does* name the image resolves by basename only.
    let text = format!("{digest}  ../../tmp/../aetheros-rootfs.squashfs\n");
    let verification = verify_sums_text(&image, &text, "fixture").expect("basename match");
    assert_eq!(verification.expected, digest);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn rauc_status_parser_never_panics() {
    let base = STATUS_JSON.to_string();
    let mut lcg = Lcg::new(SEED ^ 0x2468);
    let mut accepted = 0usize;
    for _ in 0..iterations() {
        let text = mutate(&mut lcg, &base);
        match parse_status(&text) {
            Ok(status) => {
                accepted += 1;
                // Whatever decoded must drive a consistent sync.
                let mut state = UpdateState::default();
                sync_state(&mut state, &status);
                assert_eq!(state.active, status.booted);
                assert!(state.slots.contains_key("a") && state.slots.contains_key("b"));
                assert!(matches!(status.booted, aether_update::SlotId::A | aether_update::SlotId::B));
            }
            Err(error) => {
                assert!(
                    matches!(error, RaucError::Json(_) | RaucError::NoBootedSlot | RaucError::UnknownBootname(_)),
                    "{error}"
                );
                let _ = error.to_string();
            }
        }
    }
    // Deep nesting must be a typed error (serde's recursion limit), not a
    // stack overflow: 5_000 nested arrays is far past the limit.
    let deep = format!("{}{}", "[".repeat(5_000), "]".repeat(5_000));
    assert!(matches!(parse_status(&deep), Err(RaucError::Json(_))));
    assert!(accepted > 0, "the campaign must accept at least one mutation");
    println!("fuzz: rauc status class, {} mutations, {accepted} accepted", iterations());
}

#[test]
fn manifest_parser_never_panics_and_rejects_bad_fields() {
    let base = manifest_text();
    let mut lcg = Lcg::new(SEED ^ 0xBEEF);
    let mut accepted = 0usize;
    for _ in 0..iterations() {
        let text = mutate(&mut lcg, &base);
        match UpdateManifest::parse(&text) {
            Ok(manifest) => {
                accepted += 1;
                assert!(!manifest.version.trim().is_empty(), "accepted an empty version");
                assert_eq!(manifest.image_sha256.len(), 64, "accepted a short digest");
                assert!(
                    manifest.image_sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
                    "accepted a non-hex digest"
                );
                // A parsed manifest must be safe to hand to the state machine.
                let state = UpdateState::default();
                let before = state.clone();
                match preflight(&state, &manifest) {
                    Ok(()) | Err(_) => assert_eq!(state, before),
                }
            }
            Err(error) => {
                assert!(
                    matches!(error, UpdateError::InvalidManifest(_)),
                    "a rejected manifest is a typed error: {error} (input {text:?})"
                );
                let _ = error.to_string();
            }
        }
    }
    assert!(accepted > 0, "the campaign must accept at least one mutation");
    println!("fuzz: manifest class, {} mutations, {accepted} accepted", iterations());
}

#[test]
fn hostile_fixtures_are_rejected_by_name() {
    // Every input below is a named regression: it either used to panic or
    // would have been accepted as a valid update source.

    // 63 ASCII bytes + a two-byte character straddling byte 64.
    let boundary = format!("{}é  a.img\n", "a".repeat(63));
    assert!(matches!(parse_sums(&boundary), Err(ChecksumError::Malformed { .. })));

    // A digest made of multibyte characters (64 bytes, 32 characters).
    let multibyte = format!("{}  a.img\n", "é".repeat(32));
    assert!(matches!(parse_sums(&multibyte), Err(ChecksumError::BadDigest { .. })));

    // Absurd counters from the state file: with a normal budget the saturated
    // counter rolls back immediately ...
    let saturated = r#"{"active":"a","slots":{
        "a":{"id":"a","version":"1.0.0","state":"pending","checksum":null},
        "b":{"id":"b","version":null,"state":"good","checksum":null}},
      "boot_attempts":4294967295,"max_boot_attempts":3,"last_good_version":null,
      "update_in_progress":true,"health_attempts":4294967295,"last_health_at":18446744073709551615}"#;
    let mut state = UpdateState::parse(saturated).expect("saturated counters still parse");
    assert!(on_boot(&mut state).unwrap(), "a saturated counter rolls back");
    assert_eq!(state.boot_attempts, 0, "rollback resets the counter");

    // ... and with a saturated budget it never wraps either, it just stays put.
    let saturated_budget = saturated.replace(
        r#""max_boot_attempts":3"#,
        r#""max_boot_attempts":4294967295"#,
    );
    let mut state = UpdateState::parse(&saturated_budget).expect("a saturated budget parses");
    assert!(!on_boot(&mut state).unwrap(), "no rollback without a budget to exceed");
    assert_eq!(state.boot_attempts, u32::MAX, "the counter saturates, never wraps");

    // Duplicate keys: last-wins decoding must not smuggle a slot id.
    let duplicate = r#"{"active":"a","slots":{
        "a":{"id":"a","version":null,"state":"active","checksum":null},
        "a":{"id":"b","version":null,"state":"empty","checksum":null},
        "b":{"id":"b","version":null,"state":"empty","checksum":null}},
      "boot_attempts":0,"max_boot_attempts":3,"last_good_version":null,
      "update_in_progress":false,"health_attempts":0,"last_health_at":null}"#;
    assert!(UpdateState::parse(duplicate).is_err());

    // Huge single line: 64 hex + a 1 MiB filename is a parse, not a panic.
    let huge = format!("{DIGEST}  {}\n", "x".repeat(1024 * 1024));
    let entries = parse_sums(&huge).expect("a huge filename is still a line");
    assert_eq!(entries[0].filename.len(), 1024 * 1024);

    // Empty manifest fields.
    assert!(matches!(
        UpdateManifest::parse("version = \"\"\nimage_sha256 = \"\""),
        Err(UpdateError::InvalidManifest(_))
    ));

    // Non-UTF-8 sidecar text cannot even reach the parser, and the file-level
    // entry point reports it as a typed i/o error.
    let dir = temp_dir("hostile");
    let sums = dir.join("sums.txt");
    fs::write(&sums, [0xff, 0xfe, 0x00, 0x0a]).unwrap();
    let image = dir.join("aetheros-rootfs.squashfs");
    let _ = write_image(&image);
    assert!(matches!(
        aether_update::verify_sidecar(&image, &sums),
        Err(ChecksumError::Io(_))
    ));

    // A literal impossible length in the manifest is a typed error too.
    assert!(UpdateManifest::parse(&format!(
        "version = \"1.0.0\"\nimage_sha256 = \"{}\"",
        "0".repeat(4096)
    ))
    .is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_accepted_checksum_entry_cannot_escape_the_checksum_format() {
    // `render_sums` is the writer side of the same format: a filename that
    // would split the line has to be refused, never emitted.
    for name in ["a\nb", "a\rb"] {
        let error = render_sums(&[ChecksumEntry {
            digest: DIGEST.into(),
            filename: name.into(),
        }])
        .unwrap_err();
        assert!(matches!(error, ChecksumError::InvalidFileName(_)), "{error}");
    }
}
