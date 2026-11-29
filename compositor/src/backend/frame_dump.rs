//! One-shot diagnostic frame dump — **not** a feature.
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
//!   follows the initial modeset/setup frames). The dump happens **once**;
//!   after the file is written the backend stops checking, so an unset (or
//!   satisfied) variable costs nothing at all.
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
/// Frame index used when [`AFTER_ENV`] is unset or unparsable.
pub const DEFAULT_AFTER: u64 = 2;

/// One pending frame dump, created from the environment.
#[derive(Debug, Clone)]
pub struct FrameDump {
    path: PathBuf,
    after: u64,
    written: bool,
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
        Some(Self {
            path: PathBuf::from(path),
            after,
            written: false,
        })
    }

    /// The one-time marker printed at start-up, so a log says whether a dump
    /// was requested even when the run never reached the frame.
    pub fn enabled_marker(&self) -> String {
        format!(
            "AETHER_COMPOSITOR_DUMP_FRAME: enabled path={} frame_after={}",
            self.path.display(),
            self.after
        )
    }

    /// True while the dump is still owed and `index` has reached the target.
    pub fn should_dump(&self, index: u64) -> bool {
        !self.written && index >= self.after
    }

    /// Stop trying after a failed dump: the one-shot diagnostic must not retry
    /// (and re-log) on every following frame.
    pub fn give_up(&mut self) {
        self.written = true;
    }

    /// The path the PPM is (or was) written to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write the composed image once and stop dumping.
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
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| format!("create {}: {err}", parent.display()))?;
            }
        }
        let file = File::create(&self.path)
            .map_err(|err| format!("create {}: {err}", self.path.display()))?;
        let mut writer = BufWriter::new(file);
        writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .map_err(|err| format!("write {}: {err}", self.path.display()))?;
        self.written = true;
        Ok(format!(
            "AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path={} frame={frame} size={}x{} bytes={}",
            self.path.display(),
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
}
