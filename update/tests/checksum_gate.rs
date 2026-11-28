//! Integration test for the P9-T05 checksum gate.
//!
//! Publishes an artifact the way a Personal Edition build does — an image plus
//! its `SHA256SUMS` sidecar — then walks the real CLI: create → verify → dry-run
//! plan → install. Every refusal is asserted to leave the state file byte for
//! byte unchanged and the inactive slot empty, so a bad or truncated download
//! can never half-install.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use aether_update::{
    parse_sums, plan_update, sha256_file_with_size, sidecar_path, SlotId, SlotState, UpdateManifest,
    UpdateState,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aether-checksum-gate-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_aether-update"))
        .args(args)
        .output()
        .expect("run aether-update");
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), text)
}

/// A 200 KiB image so the streamed hash crosses several read buffers.
fn write_image(path: &Path) {
    let bytes: Vec<u8> = (0..(200 * 1024)).map(|index| (index % 251) as u8).collect();
    fs::write(path, bytes).unwrap();
}

fn write_manifest(path: &Path, version: &str, digest: &str) {
    fs::write(
        path,
        format!("version = \"{version}\"\nimage_sha256 = \"{digest}\"\nnotes = \"fixture\"\n"),
    )
    .unwrap();
}

#[test]
fn cli_publishes_and_verifies_a_personal_edition_artifact() {
    let dir = temp_dir("cli");
    let image = dir.join("aetheros-personal-1.0.img");
    write_image(&image);

    let (ok, out) = cli(&["checksum-create", "--image", image.to_str().unwrap()]);
    assert!(ok, "checksum-create failed: {out}");
    assert!(out.contains("CHECKSUM_CREATED"), "{out}");
    let sidecar = sidecar_path(&image);
    assert!(sidecar.exists(), "sidecar {sidecar:?} not written");

    // The sidecar must be readable by every GNU-format consumer, including the
    // build script that writes them.
    let entries = parse_sums(&fs::read_to_string(&sidecar).unwrap()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].filename, "aetheros-personal-1.0.img");
    let (digest, size) = sha256_file_with_size(&image).unwrap();
    assert_eq!(digest, entries[0].digest);
    assert_eq!(size, 200 * 1024);

    let (ok, out) = cli(&["checksum-verify", "--image", image.to_str().unwrap()]);
    assert!(ok, "checksum-verify failed: {out}");
    assert!(out.contains("CHECKSUM_OK"), "{out}");

    // A truncated download is caught before anything is planned.
    fs::write(&image, vec![0u8; 1024]).unwrap();
    let (ok, out) = cli(&["checksum-verify", "--image", image.to_str().unwrap()]);
    assert!(!ok, "a truncated image must fail: {out}");
    assert!(out.contains("CHECKSUM_FAILED"), "{out}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_bad_download_is_refused_without_writing_state_or_the_inactive_slot() {
    let dir = temp_dir("cli-refuse");
    let image = dir.join("aetheros-personal-1.1.img");
    let state_path = dir.join("update-state.json");
    let manifest_path = dir.join("manifest.toml");
    write_image(&image);
    let (digest, _) = sha256_file_with_size(&image).unwrap();
    write_manifest(&manifest_path, "1.1.0", &digest);
    assert!(cli(&["checksum-create", "--image", image.to_str().unwrap()]).0);
    let sums = sidecar_path(&image);

    // Dry run on a good artifact: plan only, no state file.
    let (ok, out) = cli(&[
        "plan",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--sums",
        sums.to_str().unwrap(),
        "--state",
        state_path.to_str().unwrap(),
    ]);
    assert!(ok, "plan failed: {out}");
    assert!(out.contains("PLAN version=1.1.0 target=b"), "{out}");
    assert!(out.contains("PLAN_OK"), "{out}");
    assert!(!state_path.exists(), "a dry run must not write state");

    // Tampered image: refused, still no state file.
    fs::write(&image, b"corrupted").unwrap();
    let (ok, out) = cli(&[
        "install",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--sums",
        sums.to_str().unwrap(),
        "--state",
        state_path.to_str().unwrap(),
    ]);
    assert!(!ok, "tampered install must fail: {out}");
    assert!(out.contains("update refused"), "{out}");
    assert!(!state_path.exists(), "a refused install must not write state");

    // Restore the artifact and install for real.
    write_image(&image);
    let (ok, out) = cli(&[
        "install",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--sums",
        sums.to_str().unwrap(),
        "--state",
        state_path.to_str().unwrap(),
    ]);
    assert!(ok, "install failed: {out}");
    assert!(out.contains("STAGED 1.1.0"), "{out}");
    let installed = UpdateState::load(&state_path).unwrap();
    assert_eq!(installed.slots["b"].state, SlotState::Pending);
    assert_eq!(installed.active, SlotId::A, "the running slot is untouched");

    // A second update while one is pending is refused and leaves no trace.
    let before = fs::read(&state_path).unwrap();
    let (ok, out) = cli(&[
        "install",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--sums",
        sums.to_str().unwrap(),
        "--state",
        state_path.to_str().unwrap(),
    ]);
    assert!(!ok, "a concurrent update must be refused: {out}");
    assert!(out.contains("already in progress"), "{out}");
    assert_eq!(fs::read(&state_path).unwrap(), before);

    // A missing sidecar fails closed even when the manifest digest matches.
    fs::remove_file(&sums).unwrap();
    let (ok, out) = cli(&[
        "plan",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--sums",
        sums.to_str().unwrap(),
        "--state",
        state_path.to_str().unwrap(),
    ]);
    assert!(!ok, "a missing sidecar must fail: {out}");
    assert!(out.contains("i/o error") || out.contains("update failed"), "{out}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn library_plan_reports_the_checksum_sources_it_verified() {
    let dir = temp_dir("lib");
    let image = dir.join("rootfs.squashfs");
    write_image(&image);
    let (digest, size) = sha256_file_with_size(&image).unwrap();
    let sums = sidecar_path(&image);
    fs::write(
        &sums,
        format!("{digest}  rootfs.squashfs\n"),
    )
    .unwrap();
    let manifest = UpdateManifest {
        version: "2.0.0".into(),
        image_sha256: digest.clone(),
        signature: None,
        min_version: None,
        notes: String::new(),
    };
    let state = UpdateState::default();
    let plan = plan_update(&state, &manifest, &image, Some(&sums)).unwrap();
    assert_eq!(plan.image_size, size);
    assert_eq!(plan.image_sha256, digest);
    assert_eq!(plan.target, SlotId::B);
    assert_eq!(plan.verified.len(), 2, "{:?}", plan.verified);
    assert_eq!(plan.verified[0], "manifest");
    let rendered = plan.render();
    assert!(rendered.contains("sha256="), "{rendered}");
    assert!(rendered.contains("signature=absent"), "{rendered}");
    let _ = fs::remove_dir_all(dir);
}
