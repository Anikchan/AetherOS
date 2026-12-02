//! Diagnostic frame dump — **not** a feature.
//!
//! On the 2026-11-29 image the DRM backend ran with every marker green
//! (`GLASS_SHADER: programs=3`, `LAYER_SURFACE` lines, `FRAME` markers, page
//! flips) while the panel showed a dark, patchy desktop: the markers describe
//! the *plan*, they cannot show the *pixels*. This module turns the composed
//! output into a file so the pixels can be inspected off the device.
//!
//! Env:
//!
//! - `AETHER_COMPOSITOR_DUMP_FRAME=<path>` — enable the dump, write a binary
//!   PPM (`P6`) to `<path>`.
//! - `AETHER_COMPOSITOR_DUMP_FRAME_AFTER=<n>` — dump the composed image of the
//!   first frame whose index is `>= n` (default 2, i.e. the first frame that
//!   follows the initial modeset/setup frames).
//! - `AETHER_COMPOSITOR_DUMP_FRAME_EVERY=<n>` — dump a *sequence*: one image
//!   every `n` frames starting at `AFTER` (default 0 = one image). A sequence
//!   writes `<path>`'s stem with `-<frame index>` before the extension, so a
//!   blink that alternates between frames is visible by comparing images.
//! - `AETHER_COMPOSITOR_DUMP_FRAME_COUNT=<n>` — how many images a sequence
//!   writes (default 1 when `EVERY` is 0, otherwise 24).
//!
//! Markers: `AETHER_COMPOSITOR_DUMP_FRAME: enabled path=… frame_after=…`,
//! `AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path=… frame=… size=WxH bytes=…` and
//! `AETHER_COMPOSITOR_DUMP_FRAME_FAILED: reason=…`.
//!
//! The PPM encoder is plain Rust (no image crate, no new dependency) and lives
//! here rather than in the GL path so `cargo test -p aether-compositor` covers
//! it on the dev host, where the DRM backend does not compile.
//!
//! **This is diagnostic plumbing.** It is not a screenshot API, it does not
//! keep a frame history, and it is not wired to any protocol.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Env var holding the PPM path that enables the dump.
pub const PATH_ENV: &str = "AETHER_COMPOSITOR_DUMP_FRAME";
/// Env var holding the frame index to dump (default 2).
pub const AFTER_ENV: &str = "AETHER_COMPOSITOR_DUMP_FRAME_AFTER";
/// Env var holding the stride of a dump sequence (0 = single image).
pub const EVERY_ENV: &str = "AETHER_COMPOSITOR_DUMP_FRAME_EVERY";
/// Env var holding how many images a sequence writes.
pub const COUNT_ENV: &str = "AETHER_COMPOSITOR_DUMP_FRAME_COUNT";
/// Frame index used when [`AFTER_ENV`] is unset or unparsable.
pub const DEFAULT_AFTER: u64 = 2;
/// Images written by a sequence when [`COUNT_ENV`] is unset.
pub const DEFAULT_SEQUENCE: u64 = 24;

/// One pending frame dump, created from the environment.
#[derive(Debug, Clone)]
pub struct FrameDump {
    path: PathBuf,
    after: u64,
    every: u64,
    remaining: u64,
    written: u64,
}

impl FrameDump {
    /// Read the environment. `None` (and no work later) when the path is unset,
    /// empty or duplicates the switch-off value `0`/`off`/`none`.
    pub fn from_env() -> Option<Self> {
        let value = std::env::var(PATH_ENV).ok()?;
        let path = value.trim();
        if path.is_empty()
            || matches!(
                path.to_ascii_lowercase().as_str(),
                "0" | "off" | "none" | "false"
            )
        {
            return None;
        }
        let after = std::env::var(AFTER_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_AFTER);
        let every = std::env::var(EVERY_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let count = std::env::var(COUNT_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(if every > 0 { DEFAULT_SEQUENCE } else { 1 })
            .max(1);
        Some(Self {
            path: PathBuf::from(path),
            after,
            every,
            remaining: count,
            written: 0,
        })
    }

    /// A one-shot dump to an explicit path, independent of the environment.
    ///
    /// This is the agent channel's `dump <path>`: it must write exactly one PPM
    /// on the next presented frame and must not inherit the `AFTER`/`EVERY`
    /// cadence an operator configured for the boot-time dump.
    pub fn one_shot(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            after: 0,
            every: 0,
            remaining: 1,
            written: 0,
        }
    }

    /// The one-time marker printed at start-up, so a log says whether a dump
    /// was requested even when the run never reached the frame.
    pub fn enabled_marker(&self) -> String {
        format!(
            "AETHER_COMPOSITOR_DUMP_FRAME: enabled path={} frame_after={} every={} count={}",
            self.path.display(),
            self.after,
            self.every,
            self.remaining
        )
    }

    /// True while the dump still owes an image for `index`.
    pub fn should_dump(&self, index: u64) -> bool {
        if self.remaining == 0 || index < self.after {
            return false;
        }
        if self.every == 0 {
            // One shot: the first frame at or after `after`.
            return self.written == 0;
        }
        (index - self.after) % self.every == 0
    }

    /// Stop trying after a failed dump: a failed diagnostic must not retry
    /// (and re-log) on every following frame.
    pub fn give_up(&mut self) {
        self.remaining = 0;
    }

    /// The path the PPM is (or was) written to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file a given frame is written to. A single dump keeps the exact
    /// configured path; a sequence puts the frame index before the extension.
    fn path_for(&self, frame: u64) -> PathBuf {
        if self.every == 0 {
            return self.path.clone();
        }
        let stem = self
            .path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "frame".to_string());
        let name = match self.path.extension() {
            Some(ext) => format!("{stem}-{frame}.{}", ext.to_string_lossy()),
            None => format!("{stem}-{frame}"),
        };
        self.path.with_file_name(name)
    }

    /// Write one composed image and account for it.
    ///
    /// `rgba` is `width * height * 4` bytes (`R, G, B, A`), the layout
    /// `glReadPixels(GL_RGBA, GL_UNSIGNED_BYTE)` produces; `flipped` marks a
    /// buffer whose first row is the bottom row of the image (what GL returns),
    /// which the encoder flips so the PPM is top-down like every other image
    /// tool expects.
    pub fn write(
        &mut self,
        size: (i32, i32),
        rgba: &[u8],
        flipped: bool,
        frame: u64,
    ) -> Result<String, String> {
        let bytes = ppm_from_rgba(size, rgba, flipped)?;
        let path = self.path_for(frame);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| format!("create {}: {err}", parent.display()))?;
            }
        }
        let file = File::create(&path)
            .map_err(|err| format!("create {}: {err}", path.display()))?;
        let mut writer = BufWriter::new(file);
        writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .map_err(|err| format!("write {}: {err}", path.display()))?;
        self.written += 1;
        self.remaining = self.remaining.saturating_sub(1);
        Ok(format!(
            "AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path={} frame={frame} size={}x{} bytes={}",
            path.display(),
            size.0,
            size.1,
            bytes.len()
        ))
    }
}

/// Encode `rgba` as a binary PPM (`P6`) of `size`.
///
/// Alpha is dropped (a PPM has none); the scanout format is opaque anyway, so
/// this loses nothing and keeps the file readable by every image tool.
pub fn ppm_from_rgba(size: (i32, i32), rgba: &[u8], flipped: bool) -> Result<Vec<u8>, String> {
    let (width, height) = size;
    if width <= 0 || height <= 0 {
        return Err(format!("frame dump has an empty size {width}x{height}"));
    }
    let pixels = width as usize * height as usize;
    if rgba.len() < pixels * 4 {
        return Err(format!(
            "frame dump got {} bytes for {width}x{height} RGBA ({})",
            rgba.len(),
            pixels * 4
        ));
    }
    let header = format!("P6\n{width} {height}\n255\n");
    let mut out = Vec::with_capacity(header.len() + pixels * 3);
    out.extend_from_slice(header.as_bytes());
    for row in 0..height as usize {
        // GL reads bottom-up; a PPM is top-down.
        let source_row = if flipped {
            height as usize - 1 - row
        } else {
            row
        };
        let start = source_row * width as usize * 4;
        for column in 0..width as usize {
            let offset = start + column * 4;
            out.extend_from_slice(&rgba[offset..offset + 3]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(after: u64, every: u64, count: u64) -> FrameDump {
        FrameDump {
            path: PathBuf::from("/tmp/aether.ppm"),
            after,
            every,
            remaining: count,
            written: 0,
        }
    }

    #[test]
    fn ppm_is_a_binary_p6_with_a_top_down_scanline() {
        // 2x1: red, green. GL hands this back bottom-up (one row, so the flip
        // is invisible here); the next test covers the flip itself.
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
        let ppm = ppm_from_rgba((2, 1), &rgba, false).expect("encode");
        assert_eq!(&ppm[..11], b"P6\n2 1\n255\n");
        assert_eq!(&ppm[11..], &[255, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn flipped_buffers_are_written_top_down() {
        // 1x2 image: top row white, bottom row black. GL returns the bottom row
        // first, so `flipped` must write black *after* white.
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255];
        let ppm = ppm_from_rgba((1, 2), &rgba, true).expect("encode");
        assert_eq!(&ppm[..11], b"P6\n1 2\n255\n");
        assert_eq!(&ppm[11..], &[255, 255, 255, 0, 0, 0]);
    }

    #[test]
    fn a_short_buffer_is_an_error_not_a_short_file() {
        let err = ppm_from_rgba((4, 4), &[0, 0, 0, 0], false).expect_err("must reject");
        assert!(err.contains("64"), "{err}");
    }

    #[test]
    fn an_empty_size_is_an_error() {
        assert!(ppm_from_rgba((0, 1080), &[], false).is_err());
    }

    #[test]
    fn a_single_dump_happens_once_at_the_target_frame() {
        let dump = dump(4, 0, 1);
        assert!(!dump.should_dump(3));
        assert!(dump.should_dump(4));
        assert!(dump.should_dump(9), "still owed until it is written");
    }

    #[test]
    fn a_sequence_dumps_every_stride_and_stops_at_the_count() {
        let mut dump = dump(2, 2, 3);
        assert_eq!(dump.path_for(6), PathBuf::from("/tmp/aether-6.ppm"));
        for index in [2u64, 3, 4, 5, 6] {
            assert_eq!(dump.should_dump(index), index % 2 == 0, "frame {index}");
        }
        for index in [2u64, 4, 6] {
            let marker = dump
                .write((1, 1), &[1, 2, 3, 255], false, index)
                .expect("write");
            assert!(marker.contains(&format!("frame={index}")), "{marker}");
        }
        assert_eq!(dump.remaining, 0);
        assert!(!dump.should_dump(8), "the count is exhausted");
    }

    #[test]
    fn a_given_up_dump_never_writes_again() {
        let mut dump = dump(2, 1, 4);
        dump.give_up();
        assert!(!dump.should_dump(2));
    }
}
