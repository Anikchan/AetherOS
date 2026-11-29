//! Image checksums for Personal Edition builds (P9-T05).
//!
//! Signing is deferred to the public release, so this module covers integrity
//! only: a streamed SHA-256 of the image, the GNU `sha256sum` sidecar format
//! (`<digest>  <filename>`, the exact shape `os-build/scripts/image-checksum.sh`
//! writes), and verification of an image against that sidecar.
//!
//! Integrity is not authenticity. A sidecar that travels with the image detects
//! corruption and truncated downloads, not tampering; the authenticity layer is
//! the RAUC bundle CMS signature (`rauc bundle --cert/--key`), which stays
//! deferred for the Personal Edition.
//!
//! Hashes are streamed in fixed-size chunks so a multi-gigabyte image never has
//! to fit in memory before it can be verified.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Read buffer for image hashing.
pub const CHUNK_BYTES: usize = 64 * 1024;

/// Suffix of the sidecar file written next to an image.
pub const SIDECAR_SUFFIX: &str = ".sha256";

#[derive(Debug, Error)]
pub enum ChecksumError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("malformed checksum on line {line}: {text}")]
    Malformed { line: usize, text: String },
    #[error("digest is not 64 hexadecimal characters: {value}")]
    BadDigest { value: String },
    #[error("{file} has no SHA-256 entry for {image}")]
    MissingEntry { file: String, image: String },
    #[error("checksum mismatch for {image}: expected {expected}, actual {actual}")]
    Mismatch {
        image: String,
        expected: String,
        actual: String,
    },
    #[error("image path has no file name: {0}")]
    NoFileName(String),
    #[error("file name cannot be written to a checksum line: {0}")]
    InvalidFileName(String),
    #[error("image is empty: {0}")]
    EmptyImage(String),
}

/// SHA-256 of a byte stream, read in [`CHUNK_BYTES`] blocks.
pub fn sha256_reader(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// SHA-256 of a file, streamed.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    sha256_reader(fs::File::open(path)?)
}

/// SHA-256 and size of a file, read in a single pass.
pub fn sha256_file_with_size(path: &Path) -> io::Result<(String, u64)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), size))
}

/// Compare two digests, ignoring case (manifest files are hand-edited).
pub fn digest_eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// One line of a GNU-format checksum file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumEntry {
    /// Lowercase hexadecimal SHA-256.
    pub digest: String,
    pub filename: String,
}

/// The sidecar path for an image (``rootfs.squashfs.sha256``).
pub fn sidecar_path(image: &Path) -> PathBuf {
    let mut name = OsString::from(image.as_os_str());
    name.push(SIDECAR_SUFFIX);
    PathBuf::from(name)
}

fn normalize_digest(value: &str) -> Result<String, ChecksumError> {
    let trimmed = value.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ChecksumError::BadDigest {
            value: trimmed.to_string(),
        });
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Parse a GNU `sha256sum` file (`<digest>  <file>` or `<digest> *<file>`).
///
/// Blank lines are skipped; anything else that is not a well-formed entry is an
/// error, because a checksum file that silently drops lines verifies nothing.
pub fn parse_sums(text: &str) -> Result<Vec<ChecksumEntry>, ChecksumError> {
    let mut entries = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches(['\r', ' ', '\t']);
        if line.trim().is_empty() {
            continue;
        }
        let malformed = || ChecksumError::Malformed {
            line: index + 1,
            text: raw.to_string(),
        };
        if line.len() < 66 {
            return Err(malformed());
        }
        // Byte 64 is only a valid split point when it falls on a character
        // boundary: a multibyte character can straddle it (P9-T06 fuzz find).
        let Some((digest, rest)) = line.split_at_checked(64) else {
            return Err(malformed());
        };
        let filename = rest
            .strip_prefix("  ")
            .or_else(|| rest.strip_prefix(" *"))
            .ok_or_else(malformed)?;
        if filename.is_empty() {
            return Err(malformed());
        }
        entries.push(ChecksumEntry {
            digest: normalize_digest(digest)?,
            filename: filename.to_string(),
        });
    }
    Ok(entries)
}

/// Render entries in the GNU format `sha256sum` and `image-checksum.sh` use.
pub fn render_sums(entries: &[ChecksumEntry]) -> Result<String, ChecksumError> {
    let mut out = String::new();
    for entry in entries {
        if entry.filename.contains(['\n', '\r']) {
            return Err(ChecksumError::InvalidFileName(entry.filename.clone()));
        }
        out.push_str(&normalize_digest(&entry.digest)?);
        out.push_str("  ");
        out.push_str(&entry.filename);
        out.push('\n');
    }
    Ok(out)
}

/// Result of verifying an image against a checksum source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumVerification {
    pub filename: String,
    /// Hex digest that was expected.
    pub expected: String,
    /// Hex digest that was computed from the image.
    pub actual: String,
    pub size: u64,
    /// Where the expected digest came from (sidecar path or `manifest`).
    pub source: String,
}

impl ChecksumVerification {
    pub fn verified(&self) -> bool {
        digest_eq(&self.expected, &self.actual)
    }
}

/// Verify `image` against a GNU checksum file. Fails closed.
pub fn verify_sidecar(image: &Path, sums_path: &Path) -> Result<ChecksumVerification, ChecksumError> {
    let text = fs::read_to_string(sums_path)?;
    verify_sums_text(image, &text, &sums_path.display().to_string())
}

/// Verify `image` against checksum text already in memory.
pub fn verify_sums_text(
    image: &Path,
    text: &str,
    source: &str,
) -> Result<ChecksumVerification, ChecksumError> {
    let filename = image
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| ChecksumError::NoFileName(image.display().to_string()))?;
    let entries = parse_sums(text)?;
    let entry = entries
        .iter()
        .find(|entry| {
            entry.filename == filename
                || Path::new(&entry.filename)
                    .file_name()
                    .map(|name| name == filename.as_str())
                    .unwrap_or(false)
        })
        .ok_or_else(|| ChecksumError::MissingEntry {
            file: source.to_string(),
            image: filename.clone(),
        })?;
    let (actual, size) = sha256_file_with_size(image)?;
    if size == 0 {
        return Err(ChecksumError::EmptyImage(image.display().to_string()));
    }
    let verification = ChecksumVerification {
        filename,
        expected: entry.digest.clone(),
        actual,
        size,
        source: source.to_string(),
    };
    if !verification.verified() {
        return Err(ChecksumError::Mismatch {
            image: verification.filename,
            expected: verification.expected,
            actual: verification.actual,
        });
    }
    Ok(verification)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aether-checksum-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn streaming_hash_matches_one_shot_hash_across_chunk_boundaries() {
        let bytes: Vec<u8> = (0..(CHUNK_BYTES * 3 + 7)).map(|index| index as u8).collect();
        let streamed = sha256_reader(Cursor::new(bytes.clone())).unwrap();
        let one_shot = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(streamed, one_shot);
    }

    #[test]
    fn known_vectors_match_gnu_sha256sum() {
        assert_eq!(
            sha256_reader(Cursor::new(Vec::new())).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_reader(Cursor::new(b"abc".to_vec())).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_gnu_and_binary_marker_lines() {
        let text = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.img\n\
                    BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD *b.img\n\
                    \n";
        let entries = parse_sums(text).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].filename, "a.img");
        assert_eq!(entries[0].digest, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(entries[1].filename, "b.img");
        assert_eq!(
            entries[1].digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "uppercase digests are normalized"
        );
    }

    #[test]
    fn a_short_or_unseparated_line_is_rejected() {
        for text in [
            "ba7816bf  a.img\n",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad a.img\n",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz  a.img\n",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  \n",
        ] {
            let error = parse_sums(text).unwrap_err();
            assert!(
                matches!(
                    error,
                    ChecksumError::Malformed { .. } | ChecksumError::BadDigest { .. }
                ),
                "unexpected error for {text:?}: {error}"
            );
        }
    }

    /// P9-T06 fuzz regression: 63 ASCII bytes followed by `é` puts the digest
    /// boundary (byte 64) inside a two-byte character; `str::split_at` used to
    /// panic instead of rejecting the line.
    #[test]
    fn a_multibyte_character_at_the_digest_boundary_is_rejected_not_a_panic() {
        let text = format!("{}é  a.img\n", "a".repeat(63));
        let error = parse_sums(&text).expect_err("a non-boundary split must be rejected");
        assert!(matches!(error, ChecksumError::Malformed { line: 1, .. }), "{error}");
    }

    #[test]
    fn rendered_sums_parse_back() {
        let entries = vec![ChecksumEntry {
            digest: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".into(),
            filename: "aetheros.img".into(),
        }];
        let text = render_sums(&entries).unwrap();
        assert_eq!(
            text,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  aetheros.img\n"
        );
        assert_eq!(
            parse_sums(&text).unwrap(),
            vec![ChecksumEntry {
                digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
                filename: "aetheros.img".into(),
            }]
        );
    }

    #[test]
    fn sidecar_path_appends_the_suffix() {
        assert_eq!(
            sidecar_path(Path::new("/tmp/aetheros.img")),
            PathBuf::from("/tmp/aetheros.img.sha256")
        );
    }

    #[test]
    fn verification_passes_and_reports_the_source() {
        let dir = temp_dir("pass");
        let image = dir.join("aetheros.img");
        fs::write(&image, b"image bytes").unwrap();
        let digest = sha256_file(&image).unwrap();
        let sums = sidecar_path(&image);
        fs::write(
            &sums,
            render_sums(&[ChecksumEntry {
                digest: digest.clone(),
                filename: "aetheros.img".into(),
            }])
            .unwrap(),
        )
        .unwrap();
        let verification = verify_sidecar(&image, &sums).unwrap();
        assert!(verification.verified());
        assert_eq!(verification.size, 11);
        assert_eq!(verification.source, sums.display().to_string());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tampered_image_is_a_mismatch() {
        let dir = temp_dir("tamper");
        let image = dir.join("aetheros.img");
        fs::write(&image, b"image bytes").unwrap();
        let digest = sha256_file(&image).unwrap();
        fs::write(&image, b"image bytez").unwrap();
        let error = verify_sums_text(
            &image,
            &format!("{digest}  aetheros.img\n"),
            "fixture",
        )
        .unwrap_err();
        assert!(matches!(error, ChecksumError::Mismatch { .. }), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_image_missing_from_the_sums_file_fails_closed() {
        let dir = temp_dir("missing");
        let image = dir.join("aetheros.img");
        fs::write(&image, b"image bytes").unwrap();
        let error = verify_sums_text(
            &image,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  other.img\n",
            "fixture",
        )
        .unwrap_err();
        assert!(matches!(error, ChecksumError::MissingEntry { .. }), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_empty_image_is_rejected() {
        let dir = temp_dir("empty");
        let image = dir.join("aetheros.img");
        fs::write(&image, b"").unwrap();
        let error = verify_sums_text(
            &image,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  aetheros.img\n",
            "fixture",
        )
        .unwrap_err();
        assert!(matches!(error, ChecksumError::EmptyImage(_)), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_path_qualified_entry_matches_the_basename() {
        let dir = temp_dir("path");
        let image = dir.join("aetheros.img");
        fs::write(&image, b"image bytes").unwrap();
        let digest = sha256_file(&image).unwrap();
        let verification = verify_sums_text(
            &image,
            &format!("{digest}  dist/aetheros.img\n"),
            "fixture",
        )
        .unwrap();
        assert_eq!(verification.filename, "aetheros.img");
        let _ = fs::remove_dir_all(dir);
    }
}
