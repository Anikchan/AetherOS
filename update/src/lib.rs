//! A/B update slots, health checks and rollback (P9-T01/T02), plus image
//! checksum verification for Personal Edition builds (P9-T05).
//!
//! The model is deliberately independent of RAUC: RAUC performs the image
//! write, this module decides which slot is active, when an update may be
//! installed, and when to roll back. A failed health check or too many boot
//! attempts on a pending slot returns to the last good slot.
//!
//! Every check that can refuse an update runs in [`preflight`]/[`plan_update`]
//! against a read-only view of the state, so a rejected update never writes a
//! slot or the state file. The state file is replaced atomically, so losing
//! power mid-update cannot leave a half-written state behind.

pub mod checksum;
pub mod health;
pub mod rauc;

pub use checksum::{
    digest_eq, parse_sums, render_sums, sha256_file, sha256_file_with_size, sha256_reader,
    sidecar_path, verify_sidecar, verify_sums_text, ChecksumEntry, ChecksumError,
    ChecksumVerification,
};
pub use health::{
    default_probes, run_probes, HealthAction, HealthPolicy, HealthProbe, HealthReport,
    HealthService, ProbeKind, ProbeOutcome, RollbackReason,
};
pub use rauc::{
    bootname, bundle_manifest, parse_status, sync_state, validate_system_conf, RaucCommand,
    RaucError, RaucSlot, RaucStatus, MANIFEST_TEMPLATE, SYSTEM_CONF,
};

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotId {
    A,
    B,
}

impl SlotId {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotState {
    /// Running slot.
    Active,
    /// Contains a good, older image.
    Good,
    /// Newly written, not yet confirmed.
    Pending,
    /// Failed to boot or failed health checks.
    Bad,
    /// Empty slot.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub id: SlotId,
    pub version: Option<String>,
    pub state: SlotState,
    pub checksum: Option<String>,
}

impl Slot {
    pub fn empty(id: SlotId) -> Self {
        Self {
            id,
            version: None,
            state: SlotState::Empty,
            checksum: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub image_sha256: String,
    /// Checksum-signature placeholder; the signing pipeline is deferred.
    #[serde(default)]
    pub signature: Option<String>,
    /// Refuse to downgrade below this version.
    #[serde(default)]
    pub min_version: Option<String>,
    #[serde(default)]
    pub notes: String,
}

impl UpdateManifest {
    /// Parse the TOML manifest the release pipeline ships next to an image.
    ///
    /// The manifest is untrusted input: a malformed or hostile file becomes an
    /// [`UpdateError::InvalidManifest`] and is never handed to
    /// [`plan_update`]/[`install`]. The fields the state machine relies on are
    /// checked here so an empty version can never be compared as `0.0.0` and a
    /// malformed digest can never be compared as if it were a checksum.
    pub fn parse(text: &str) -> Result<Self, UpdateError> {
        let manifest: Self = toml::from_str(text)
            .map_err(|error| UpdateError::InvalidManifest(error.to_string()))?;
        if manifest.version.trim().is_empty() {
            return Err(UpdateError::InvalidManifest("version is empty".into()));
        }
        if manifest.image_sha256.len() != 64
            || !manifest.image_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(UpdateError::InvalidManifest(format!(
                "image_sha256 is not 64 hexadecimal characters: {}",
                manifest.image_sha256
            )));
        }
        Ok(manifest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    pub active: SlotId,
    pub slots: BTreeMap<String, Slot>,
    pub boot_attempts: u32,
    pub max_boot_attempts: u32,
    pub last_good_version: Option<String>,
    pub update_in_progress: bool,
    /// Health-check attempts for the running pending slot (P9-T02).
    #[serde(default)]
    pub health_attempts: u32,
    /// Unix time of the last health check (P9-T02).
    #[serde(default)]
    pub last_health_at: Option<u64>,
}

impl Default for UpdateState {
    fn default() -> Self {
        let mut slots = BTreeMap::new();
        let mut a = Slot::empty(SlotId::A);
        // The running system always has one active slot, even before a
        // version is recorded.
        a.state = SlotState::Active;
        slots.insert("a".into(), a);
        slots.insert("b".into(), Slot::empty(SlotId::B));
        Self {
            active: SlotId::A,
            slots,
            boot_attempts: 0,
            max_boot_attempts: 3,
            last_good_version: None,
            update_in_progress: false,
            health_attempts: 0,
            last_health_at: None,
        }
    }
}

impl UpdateState {
    fn slot(&self, id: SlotId) -> Option<&Slot> {
        self.slots.get(if id == SlotId::A { "a" } else { "b" })
    }

    fn slot_mut(&mut self, id: SlotId) -> &mut Slot {
        self.slots
            .entry(if id == SlotId::A { "a".into() } else { "b".into() })
            .or_insert_with(|| Slot::empty(id))
    }

    pub fn active_slot(&self) -> Option<&Slot> {
        self.slot(self.active)
    }

    pub fn inactive_slot(&self) -> Option<&Slot> {
        self.slot(self.active.other())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        Self::parse(&text)
    }

    /// Parse a state file already in memory.
    ///
    /// The file is untrusted (a bad shutdown, a hand edit, a hostile write), so
    /// the decoded value is validated before the state machine sees it: every
    /// `a`/`b` entry must carry the matching [`SlotId`] and the active slot must
    /// exist. Without that, a file with a duplicate `slots` key or a missing
    /// active slot would make [`rollback`] rewrite the wrong slot.
    pub fn parse(text: &str) -> io::Result<Self> {
        let state: Self = serde_json::from_str(text)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        state.validate()?;
        Ok(state)
    }

    fn validate(&self) -> io::Result<()> {
        for (key, slot) in &self.slots {
            let expected = match key.as_str() {
                "a" => Some(SlotId::A),
                "b" => Some(SlotId::B),
                _ => continue,
            };
            if expected != Some(slot.id) {
                return Err(invalid_data(format!(
                    "slot {key} carries id {:?}",
                    slot.id
                )));
            }
        }
        if self.slot(self.active).is_none() {
            return Err(invalid_data(format!(
                "active slot {:?} is missing from the slot map",
                self.active
            )));
        }
        Ok(())
    }

    /// Replace the state file atomically.
    ///
    /// The new state is written to a sibling temporary file, flushed to disk,
    /// and renamed over the old one. A power loss therefore leaves either the
    /// old or the new state, never a truncated file that would make the slot
    /// layout unknown.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut text = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        text.push('\n');
        let temp = temp_path(path);
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temp, path)?;
        // Make the rename durable as well; unsupported on some filesystems, so
        // a failure here is not fatal.
        if let Some(parent) = path.parent() {
            if let Ok(dir) = fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        Ok(())
    }
}

/// Temporary file used while replacing `path`.
fn temp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".tmp");
    PathBuf::from(name)
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("checksum mismatch: manifest {expected}, image {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("signature is not valid")]
    BadSignature,
    #[error("update {new} is older than the installed {installed}")]
    Downgrade { new: String, installed: String },
    #[error("invalid update manifest: {0}")]
    InvalidManifest(String),
    #[error("the inactive slot is not writable: {0}")]
    NoInactiveSlot(String),
    #[error("no good slot to roll back to")]
    NoRollbackTarget,
    #[error("an update is already in progress; confirm or roll it back first")]
    UpdateInProgress,
    #[error(transparent)]
    Checksum(#[from] ChecksumError),
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
}

fn invalid_data(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn map_checksum(error: ChecksumError) -> UpdateError {
    match error {
        ChecksumError::Mismatch {
            expected, actual, ..
        } => UpdateError::ChecksumMismatch { expected, actual },
        other => UpdateError::Checksum(other),
    }
}

/// Everything the state machine must know before an update may touch a slot.
///
/// Read-only: a refusal here leaves both the state and the inactive slot
/// untouched.
pub fn preflight(state: &UpdateState, manifest: &UpdateManifest) -> Result<(), UpdateError> {
    if let Some(min) = &manifest.min_version {
        if version_cmp(&manifest.version, min) == std::cmp::Ordering::Less {
            return Err(UpdateError::Downgrade {
                new: manifest.version.clone(),
                installed: min.clone(),
            });
        }
    }
    if let Some(active) = state.active_slot() {
        if let Some(version) = &active.version {
            if version_cmp(&manifest.version, version) == std::cmp::Ordering::Less {
                return Err(UpdateError::Downgrade {
                    new: manifest.version.clone(),
                    installed: version.clone(),
                });
            }
        }
    }
    if state.update_in_progress {
        return Err(UpdateError::UpdateInProgress);
    }
    Ok(())
}

/// Compare dotted versions numerically.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |value: &str| -> Vec<u64> {
        value
            .trim_start_matches('v')
            .split(['.', '-', '+'])
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let left = parse(a);
    let right = parse(b);
    for index in 0..left.len().max(right.len()) {
        match left
            .get(index)
            .copied()
            .unwrap_or(0)
            .cmp(&right.get(index).copied().unwrap_or(0))
        {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// Stage an update into the inactive slot.
pub fn install(
    state: &mut UpdateState,
    manifest: &UpdateManifest,
    image_sha256: &str,
    signature_valid: bool,
) -> Result<(), UpdateError> {
    if !digest_eq(image_sha256, &manifest.image_sha256) {
        return Err(UpdateError::ChecksumMismatch {
            expected: manifest.image_sha256.clone(),
            actual: image_sha256.to_string(),
        });
    }
    if manifest.signature.is_some() && !signature_valid {
        return Err(UpdateError::BadSignature);
    }
    preflight(state, manifest)?;

    let target = state.active.other();
    let slot = state.slot_mut(target);
    slot.version = Some(manifest.version.clone());
    slot.state = SlotState::Pending;
    slot.checksum = Some(manifest.image_sha256.to_ascii_lowercase());
    state.update_in_progress = true;
    state.boot_attempts = 0;
    state.health_attempts = 0;
    state.last_health_at = None;
    Ok(())
}

/// A verified, not yet applied update (dry run).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePlan {
    pub version: String,
    /// Slot the image would be written to.
    pub target: SlotId,
    /// Image file name as it appears in the manifest.
    pub image: String,
    pub image_size: u64,
    pub image_sha256: String,
    /// Checks that passed, in the order they ran (`manifest`, then the sidecar
    /// path when one was supplied).
    pub verified: Vec<String>,
    /// The manifest carries a signature, so `install` needs proof it verified.
    pub signature_required: bool,
}

impl UpdatePlan {
    /// One deterministic line for logs and dry-run output.
    pub fn render(&self) -> String {
        format!(
            "PLAN version={} target={} image={} size={} sha256={} verified={} signature={}",
            self.version,
            match self.target {
                SlotId::A => "a",
                SlotId::B => "b",
            },
            self.image,
            self.image_size,
            self.image_sha256,
            if self.verified.is_empty() {
                "none".to_string()
            } else {
                self.verified.join(",")
            },
            if self.signature_required {
                "required"
            } else {
                "absent"
            }
        )
    }
}

/// Verify an image and decide whether it may be installed — without touching
/// the state or the inactive slot.
///
/// The image is hashed once, streaming, and must match the manifest digest. When
/// `sums` is given the published sidecar must also verify and must agree with the
/// manifest, which is what "checksum verified" means for a Personal Edition
/// download (P9-T05). Signing is deferred, so a signature can only be recorded
/// as required here; `install` refuses without a verified one.
pub fn plan_update(
    state: &UpdateState,
    manifest: &UpdateManifest,
    image: &Path,
    sums: Option<&Path>,
) -> Result<UpdatePlan, UpdateError> {
    let filename = image
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| {
            UpdateError::Checksum(ChecksumError::NoFileName(image.display().to_string()))
        })?;
    let (digest, size) = checksum::sha256_file_with_size(image)?;
    if size == 0 {
        return Err(UpdateError::Checksum(ChecksumError::EmptyImage(
            image.display().to_string(),
        )));
    }
    if !digest_eq(&digest, &manifest.image_sha256) {
        return Err(UpdateError::ChecksumMismatch {
            expected: manifest.image_sha256.clone(),
            actual: digest,
        });
    }
    let mut verified = vec!["manifest".to_string()];
    if let Some(sums) = sums {
        let verification = checksum::verify_sidecar(image, sums).map_err(map_checksum)?;
        if !digest_eq(&verification.expected, &manifest.image_sha256) {
            return Err(UpdateError::ChecksumMismatch {
                expected: manifest.image_sha256.clone(),
                actual: verification.expected,
            });
        }
        verified.push(verification.source);
    }
    preflight(state, manifest)?;
    Ok(UpdatePlan {
        version: manifest.version.clone(),
        target: state.active.other(),
        image: filename,
        image_size: size,
        image_sha256: digest,
        verified,
        signature_required: manifest.signature.is_some(),
    })
}

/// Mark the inactive slot pending after RAUC has written it (P9-T01).
///
/// RAUC owns the image write, so there is no manifest to compare against here;
/// the bootloader and `rauc status` are the source of truth on the next boot.
pub fn stage_pending(state: &mut UpdateState, slot: SlotId) -> Result<(), UpdateError> {
    if slot == state.active {
        return Err(UpdateError::NoInactiveSlot(
            "cannot stage the running slot".into(),
        ));
    }
    if state.update_in_progress {
        return Err(UpdateError::UpdateInProgress);
    }
    let entry = state.slot_mut(slot);
    entry.state = SlotState::Pending;
    state.update_in_progress = true;
    state.boot_attempts = 0;
    state.health_attempts = 0;
    state.last_health_at = None;
    Ok(())
}

/// Switch to the inactive slot after a successful write.
pub fn activate_pending(state: &mut UpdateState) -> Result<(), UpdateError> {    let target = state.active.other();
    let slot = state
        .slot(target)
        .ok_or_else(|| UpdateError::NoInactiveSlot("missing slot".into()))?
        .clone();
    if slot.state != SlotState::Pending {
        return Err(UpdateError::NoInactiveSlot(
            "the inactive slot has no pending image".into(),
        ));
    }
    state.active = target;
    state.boot_attempts = 0;
    state.health_attempts = 0;
    state.last_health_at = None;
    Ok(())
}

/// Called by the boot service when a pending slot starts.
///
/// More than `max_boot_attempts` starts without a health pass rolls back.
pub fn on_boot(state: &mut UpdateState) -> Result<bool, UpdateError> {
    let active = state
        .slot(state.active)
        .cloned()
        .ok_or_else(|| UpdateError::NoInactiveSlot("missing active slot".into()))?;
    if active.state != SlotState::Pending {
        // A confirmed slot starts normally.
        return Ok(false);
    }
    // Saturating: a hand-edited or hostile state file can carry u32::MAX here,
    // and the counter must not wrap (debug) or overflow (release) on the next
    // boot attempt (P9-T06 fuzz find).
    state.boot_attempts = state.boot_attempts.saturating_add(1);
    if state.boot_attempts > state.max_boot_attempts {
        rollback(state)?;
        return Ok(true);
    }
    Ok(false)
}

/// Health check result for the running pending slot.
pub fn health_check(state: &mut UpdateState, passed: bool) -> Result<bool, UpdateError> {
    let active = state
        .slot(state.active)
        .cloned()
        .ok_or_else(|| UpdateError::NoInactiveSlot("missing active slot".into()))?;
    if active.state != SlotState::Pending {
        return Ok(false);
    }
    if passed {
        let version = active.version.clone();
        let slot = state.slot_mut(state.active);
        slot.state = SlotState::Active;
        // Keep the previous slot as the rollback target.
        let previous = state.active.other();
        let previous_slot = state.slot_mut(previous);
        if previous_slot.state == SlotState::Active
            || previous_slot.state == SlotState::Pending
        {
            previous_slot.state = SlotState::Good;
        }
        state.last_good_version = version;
        state.update_in_progress = false;
        state.boot_attempts = 0;
        state.health_attempts = 0;
        state.last_health_at = None;
        Ok(false)
    } else {
        rollback(state)?;
        Ok(true)
    }
}

/// Return to the last good slot.
pub fn rollback(state: &mut UpdateState) -> Result<(), UpdateError> {
    let other = state.active.other();
    let candidate = state.slot(other).cloned();
    let rollback_to = match candidate {
        Some(slot) if matches!(slot.state, SlotState::Good | SlotState::Active) => Some(slot.id),
        _ => None,
    };
    let target = rollback_to.ok_or(UpdateError::NoRollbackTarget)?;

    let failed = state.active;
    {
        let failed_slot = state.slot_mut(failed);
        failed_slot.state = SlotState::Bad;
    }
    state.active = target;
    {
        let good = state.slot_mut(target);
        good.state = SlotState::Active;
    }
    state.boot_attempts = 0;
    state.update_in_progress = false;
    state.health_attempts = 0;
    state.last_health_at = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aether-update-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(version: &str) -> UpdateManifest {
        UpdateManifest {
            version: version.into(),
            image_sha256: "abc123".into(),
            signature: None,
            min_version: None,
            notes: String::new(),
        }
    }

    fn seeded() -> UpdateState {
        let mut state = UpdateState::default();
        {
            let slot = state.slot_mut(SlotId::A);
            slot.version = Some("1.0.0".into());
            slot.state = SlotState::Active;
            slot.checksum = Some("old".into());
        }
        state.last_good_version = Some("1.0.0".into());
        state
    }

    #[test]
    fn install_writes_pending_to_the_inactive_slot() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        let slot = state.inactive_slot().unwrap();
        assert_eq!(slot.state, SlotState::Pending);
        assert_eq!(slot.version.as_deref(), Some("1.1.0"));
        assert_eq!(state.active, SlotId::A);
    }

    #[test]
    fn checksum_and_signature_failures_stop_the_update() {
        let mut state = seeded();
        assert!(matches!(
            install(&mut state, &manifest("1.1.0"), "wrong", true),
            Err(UpdateError::ChecksumMismatch { .. })
        ));
        let mut signed = manifest("1.1.0");
        signed.signature = Some("deadbeef".into());
        assert!(matches!(
            install(&mut state, &signed, "abc123", false),
            Err(UpdateError::BadSignature)
        ));
        assert_eq!(state.inactive_slot().unwrap().state, SlotState::Empty);
    }

    #[test]
    fn downgrades_are_rejected() {
        let mut state = seeded();
        assert!(matches!(
            install(&mut state, &manifest("0.9.0"), "abc123", true),
            Err(UpdateError::Downgrade { .. })
        ));
    }

    #[test]
    fn too_many_failed_boots_roll_back() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        activate_pending(&mut state).unwrap();
        assert_eq!(state.active, SlotId::B);
        assert!(!on_boot(&mut state).unwrap());
        assert!(!on_boot(&mut state).unwrap());
        assert!(!on_boot(&mut state).unwrap());
        assert!(on_boot(&mut state).unwrap(), "fourth boot must roll back");
        assert_eq!(state.active, SlotId::A);
        assert_eq!(state.active_slot().unwrap().state, SlotState::Active);
        assert_eq!(state.slot(SlotId::B).unwrap().state, SlotState::Bad);
    }

    #[test]
    fn successful_health_check_confirms_the_update() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        activate_pending(&mut state).unwrap();
        on_boot(&mut state).unwrap();
        assert!(!health_check(&mut state, true).unwrap());
        assert_eq!(state.active_slot().unwrap().state, SlotState::Active);
        assert_eq!(
            state.slot(SlotId::A).unwrap().state,
            SlotState::Good,
            "previous slot becomes the rollback target"
        );
        assert!(!state.update_in_progress);
    }

    #[test]
    fn failed_health_check_rolls_back() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        activate_pending(&mut state).unwrap();
        assert!(health_check(&mut state, false).unwrap());
        assert_eq!(state.active, SlotId::A);
    }

    #[test]
    fn rollback_without_a_good_slot_fails() {
        let mut state = UpdateState::default();
        assert!(matches!(
            rollback(&mut state),
            Err(UpdateError::NoRollbackTarget)
        ));
    }

    #[test]
    fn state_round_trips() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        let dir = std::env::temp_dir().join(format!("aether-update-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        state.save(&path).unwrap();
        let loaded = UpdateState::load(&path).unwrap();
        assert_eq!(loaded, state);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn staging_the_inactive_slot_marks_it_pending() {
        let mut state = seeded();
        stage_pending(&mut state, SlotId::B).unwrap();
        assert_eq!(state.slots.get("b").unwrap().state, SlotState::Pending);
        assert!(state.update_in_progress);
        assert!(matches!(
            stage_pending(&mut state, SlotId::A),
            Err(UpdateError::NoInactiveSlot(_))
        ));
    }

    #[test]
    fn a_second_update_is_refused_while_one_is_pending() {
        let mut state = seeded();
        install(&mut state, &manifest("1.1.0"), "abc123", true).unwrap();
        assert!(matches!(
            install(&mut state, &manifest("1.2.0"), "abc123", true),
            Err(UpdateError::UpdateInProgress)
        ));
        assert!(matches!(
            stage_pending(&mut state, SlotId::B),
            Err(UpdateError::UpdateInProgress)
        ));
        assert_eq!(state.inactive_slot().unwrap().version.as_deref(), Some("1.1.0"));
    }

    #[test]
    fn version_compare_is_numeric() {
        assert!(version_cmp("1.10", "1.9") == std::cmp::Ordering::Greater);
        assert!(version_cmp("2.0", "2.0.0") == std::cmp::Ordering::Equal);
    }

    /// Write an image plus a signed-off manifest and matching sidecar.
    fn published_image(dir: &Path, version: &str, bytes: &[u8]) -> (UpdateManifest, PathBuf, PathBuf) {
        let image = dir.join("aetheros-rootfs.squashfs");
        fs::write(&image, bytes).unwrap();
        let digest = checksum::sha256_file(&image).unwrap();
        let sums = checksum::sidecar_path(&image);
        fs::write(
            &sums,
            checksum::render_sums(&[ChecksumEntry {
                digest: digest.clone(),
                filename: "aetheros-rootfs.squashfs".into(),
            }])
            .unwrap(),
        )
        .unwrap();
        let mut manifest = manifest(version);
        manifest.image_sha256 = digest;
        (manifest, image, sums)
    }

    #[test]
    fn plan_verifies_image_and_sidecar_without_touching_state() {
        let dir = temp_dir("plan-ok");
        let (manifest, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        let state = seeded();
        let before = state.clone();
        let plan = plan_update(&state, &manifest, &image, Some(&sums)).unwrap();
        assert_eq!(plan.target, SlotId::B);
        assert_eq!(plan.image_size, 12);
        assert_eq!(plan.verified, vec!["manifest".to_string(), sums.display().to_string()]);
        assert!(!plan.signature_required);
        assert!(plan.render().starts_with("PLAN version=1.1.0 target=b image=aetheros-rootfs.squashfs"));
        assert_eq!(state, before, "planning must not mutate the slot state");
        assert_eq!(state.inactive_slot().unwrap().state, SlotState::Empty);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tampered_image_is_refused_and_leaves_the_state_file_unchanged() {
        let dir = temp_dir("plan-tamper");
        let (manifest, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        fs::write(&image, b"rootfs bytez").unwrap();
        let state = seeded();
        let state_path = dir.join("update-state.json");
        state.save(&state_path).unwrap();
        let before = fs::read(&state_path).unwrap();
        let error = plan_update(&state, &manifest, &image, Some(&sums)).unwrap_err();
        assert!(matches!(error, UpdateError::ChecksumMismatch { .. }), "{error}");
        assert_eq!(fs::read(&state_path).unwrap(), before);
        assert_eq!(state.inactive_slot().unwrap().state, SlotState::Empty);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_sidecar_that_disagrees_with_the_manifest_is_refused() {
        let dir = temp_dir("plan-sums");
        let (manifest, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        let other = checksum::sha256_file(&sums).unwrap();
        fs::write(
            &sums,
            checksum::render_sums(&[ChecksumEntry {
                digest: other,
                filename: "aetheros-rootfs.squashfs".into(),
            }])
            .unwrap(),
        )
        .unwrap();
        let state = seeded();
        let error = plan_update(&state, &manifest, &image, Some(&sums)).unwrap_err();
        assert!(matches!(error, UpdateError::ChecksumMismatch { .. }), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_sidecar_fails_closed() {
        let dir = temp_dir("plan-nosidecar");
        let (manifest, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        fs::remove_file(&sums).unwrap();
        let state = seeded();
        let error = plan_update(&state, &manifest, &image, Some(&sums)).unwrap_err();
        assert!(matches!(error, UpdateError::Checksum(ChecksumError::Io(_))), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_image_is_refused() {
        let dir = temp_dir("plan-empty");
        let image = dir.join("aetheros-rootfs.squashfs");
        fs::write(&image, b"").unwrap();
        let state = seeded();
        let mut manifest = manifest("1.1.0");
        manifest.image_sha256 =
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into();
        let error = plan_update(&state, &manifest, &image, None).unwrap_err();
        assert!(matches!(error, UpdateError::Checksum(ChecksumError::EmptyImage(_))), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_refuses_a_downgrade_and_an_update_already_in_progress() {
        let dir = temp_dir("plan-policy");
        let (lower, image, sums) = published_image(&dir, "0.9.0", b"rootfs bytes");
        let mut state = seeded();
        assert!(matches!(
            plan_update(&state, &lower, &image, Some(&sums)),
            Err(UpdateError::Downgrade { .. })
        ));
        let (higher, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        state.update_in_progress = true;
        assert!(matches!(
            plan_update(&state, &higher, &image, Some(&sums)),
            Err(UpdateError::UpdateInProgress)
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn uppercase_manifest_digests_are_accepted() {
        let dir = temp_dir("plan-case");
        let (mut manifest, image, sums) = published_image(&dir, "1.1.0", b"rootfs bytes");
        manifest.image_sha256 = manifest.image_sha256.to_ascii_uppercase();
        let state = seeded();
        let plan = plan_update(&state, &manifest, &image, Some(&sums)).unwrap();
        assert!(plan.image_sha256.chars().all(|c| !c.is_ascii_uppercase()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn save_replaces_the_file_atomically_and_leaves_no_temp() {
        let dir = temp_dir("save-atomic");
        let path = dir.join("state.json");
        let first = seeded();
        first.save(&path).unwrap();
        let mut second = first.clone();
        second.active = SlotId::B;
        second.save(&path).unwrap();
        assert_eq!(UpdateState::load(&path).unwrap(), second);
        assert!(!temp_path(&path).exists(), "the temp file is renamed, not left behind");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn power_loss_mid_save_keeps_the_previous_state() {
        let dir = temp_dir("save-crash");
        let path = dir.join("state.json");
        let good = seeded();
        good.save(&path).unwrap();
        // Simulate power loss after the temp file was written but before the
        // rename: a truncated temp file is left behind.
        fs::write(temp_path(&path), b"{\"active\": \"b\", \"slot").unwrap();
        assert_eq!(UpdateState::load(&path).unwrap(), good);
        // The next save overwrites the stale temp and succeeds.
        let mut next = good.clone();
        next.active = SlotId::B;
        next.save(&path).unwrap();
        assert_eq!(UpdateState::load(&path).unwrap(), next);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_truncated_state_file_is_an_error_not_a_fresh_state() {
        let dir = temp_dir("save-truncated");
        let path = dir.join("state.json");
        fs::write(&path, b"{\"active\": \"a\", \"slo").unwrap();
        let error = UpdateState::load(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let _ = fs::remove_dir_all(dir);
    }

    /// P9-T06 fuzz regression: `boot_attempts: 4294967295` in the state file
    /// made `on_boot` panic with "attempt to add with overflow".
    #[test]
    fn a_saturated_boot_attempt_counter_rolls_back_instead_of_overflowing() {
        let json = format!(
            r#"{{"active":"a","slots":{{
                 "a":{{"id":"a","version":"1.0.0","state":"pending","checksum":null}},
                 "b":{{"id":"b","version":"1.0.0","state":"good","checksum":null}}}},
               "boot_attempts":{},"max_boot_attempts":3,"last_good_version":"1.0.0",
               "update_in_progress":true,"health_attempts":{},"last_health_at":null}}"#,
            u32::MAX,
            u32::MAX
        );
        let mut state = UpdateState::parse(&json).expect("a saturated counter is still a valid state");
        assert_eq!(state.boot_attempts, u32::MAX);
        let rolled_back = on_boot(&mut state).expect("no overflow");
        assert!(rolled_back, "u32::MAX attempts is far past max_boot_attempts");
        assert_eq!(state.active, SlotId::B);
    }

    /// P9-T06 fuzz regression: a duplicate `slots` key decodes last-wins, so the
    /// surviving entry can carry the other slot's id.
    #[test]
    fn a_state_slot_whose_id_disagrees_with_its_key_is_rejected() {
        let json = r#"{"active":"a","slots":{
            "a":{"id":"a","version":null,"state":"active","checksum":null},
            "a":{"id":"b","version":null,"state":"empty","checksum":null},
            "b":{"id":"b","version":null,"state":"empty","checksum":null}},
          "boot_attempts":0,"max_boot_attempts":3,"last_good_version":null,
          "update_in_progress":false,"health_attempts":0,"last_health_at":null}"#;
        let error = UpdateState::parse(json).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("slot a carries id"), "{error}");
    }

    #[test]
    fn a_state_without_its_active_slot_is_rejected() {
        let json = r#"{"active":"b","slots":{
            "a":{"id":"a","version":null,"state":"active","checksum":null}},
          "boot_attempts":0,"max_boot_attempts":3,"last_good_version":null,
          "update_in_progress":false,"health_attempts":0,"last_health_at":null}"#;
        let error = UpdateState::parse(json).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("active slot"), "{error}");
    }

    /// P9-T06 fuzz regression: `version = ""` compared equal to `0.0.0`, so it
    /// slipped past the downgrade gate on a fresh install.
    #[test]
    fn a_manifest_with_an_empty_version_or_short_digest_is_rejected() {
        let digest = "a".repeat(64);
        assert!(matches!(
            UpdateManifest::parse(&format!("version = \"\"\nimage_sha256 = \"{digest}\"")),
            Err(UpdateError::InvalidManifest(_))
        ));
        assert!(matches!(
            UpdateManifest::parse("version = \"1.0.0\"\nimage_sha256 = \"abc\"\n"),
            Err(UpdateError::InvalidManifest(_))
        ));
        let parsed = UpdateManifest::parse(&format!(
            "version = \"1.0.0\"\nimage_sha256 = \"{digest}\"\nnotes = \"n\"\n"
        ))
        .expect("a well-formed manifest parses");
        assert_eq!(parsed.version, "1.0.0");
        assert_eq!(parsed.notes, "n");
    }
}
