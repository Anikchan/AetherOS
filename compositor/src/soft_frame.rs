//! Headless software frame dump — **diagnostic plumbing** (2026-11-29).
//!
//! The DRM backend dumps the real scanout buffer (`backend::frame_dump`). The
//! headless backend has no GPU at all, so it cannot produce that image — but the
//! field bug it was added for turned out to be *backend independent*: the
//! compositor never built a render element from a client buffer
//! (`on_commit_buffer_handler` was missing), so every DRM frame was black while
//! every marker was green. The same element plan is what decides the headless
//! composition, and the headless backend runs on the dev host and in CI.
//!
//! This module rasterises that plan on the CPU, back to front, into one RGBA
//! canvas, so `AETHER_COMPOSITOR_DUMP_FRAME` produces a PPM **here too**:
//! `tests/` can then assert that a mapped layer surface's pixels reach the
//! composed output with no GPU, no KMS and no device.
//!
//! Scope: `wl_shm` buffers only (the shell and every test client), nearest
//! sample, `Argb8888`/`Xrgb8888`, no transform. A surface it cannot read is left
//! out and reported by the caller, exactly like the DRM path skips a surface
//! whose element could not be built. It is a picture of the plan, not a
//! reference rasteriser — never use it as an acceptance oracle for colours or
//! blending, only for presence and placement.

use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::Transform;
use smithay::wayland::compositor::with_states;
use smithay::wayland::shm::with_buffer_contents;

use crate::wm::Rect;

/// One composed frame in CPU memory, RGBA8888, top-down rows.
pub struct SoftFrame {
    width: i32,
    height: i32,
    rgba: Vec<u8>,
}

impl SoftFrame {
    /// Opaque black canvas of `size` (the compositor's own clear colour).
    pub fn new(size: (i32, i32)) -> Self {
        let (width, height) = (size.0.max(1), size.1.max(1));
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 0xff;
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// RGBA8888 pixels, top-down (`frame_dump::ppm_from_rgba` takes this as-is).
    pub fn pixels(&self) -> &[u8] {
        &self.rgba
    }

    /// Pixel at output coordinates, `(r, g, b)`.
    pub fn pixel(&self, x: i32, y: i32) -> Option<(u8, u8, u8)> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        let offset = ((y * self.width + x) * 4) as usize;
        Some((
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
        ))
    }

    /// Number of distinct colours in the canvas (a black frame has one).
    pub fn distinct_colors(&self) -> std::collections::HashSet<(u8, u8, u8)> {
        self.rgba
            .chunks_exact(4)
            .map(|pixel| (pixel[0], pixel[1], pixel[2]))
            .collect()
    }

    /// Alpha-blend one surface's `wl_shm` buffer into `rect` (output logical px).
    ///
    /// Returns the buffer size `(w, h)` that was drawn, or `None` when the
    /// surface has no readable shm buffer (no buffer yet, a dmabuf, a transform
    /// this diagnostic does not handle, or a format other than
    /// `Argb8888`/`Xrgb8888`).
    pub fn draw_surface(&mut self, rect: Rect, surface: &WlSurface) -> Option<(i32, i32)> {
        if rect.w <= 0 || rect.h <= 0 {
            return None;
        }
        let (buffer, size) = with_states(surface, |states| {
            let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
            let data = data.lock().ok()?;
            if data.buffer_transform() != Transform::Normal {
                return None;
            }
            let size = data.buffer_size()?;
            Some((data.buffer().cloned()?, size))
        })?;
        let drawn = with_buffer_contents(&*buffer, |ptr, len, data| {
            if !matches!(
                data.format,
                wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888
            ) {
                return None;
            }
            if data.stride <= 0 || data.width <= 0 || data.height <= 0 {
                return None;
            }
            // SAFETY: the pool maps at least `len` bytes and the bounds check
            // below keeps every read inside that slice.
            let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
            let opaque = data.format == wl_shm::Format::Xrgb8888;
            let offset = data.offset.max(0) as usize;
            for dy in 0..rect.h {
                let sy = (dy as i64 * data.height as i64 / rect.h as i64) as i32;
                let out_y = rect.y + dy;
                if out_y < 0 || out_y >= self.height {
                    continue;
                }
                for dx in 0..rect.w {
                    let sx = (dx as i64 * data.width as i64 / rect.w as i64) as i32;
                    let out_x = rect.x + dx;
                    if out_x < 0 || out_x >= self.width {
                        continue;
                    }
                    let source = offset
                        + sy as usize * data.stride as usize
                        + sx as usize * 4;
                    if source + 4 > bytes.len() {
                        continue;
                    }
                    let b = bytes[source] as u32;
                    let g = bytes[source + 1] as u32;
                    let r = bytes[source + 2] as u32;
                    let a = if opaque { 255 } else { bytes[source + 3] as u32 };
                    if a == 0 {
                        continue;
                    }
                    let target = ((out_y * self.width + out_x) * 4) as usize;
                    // Premultiplied source over the canvas.
                    let blend = |source: u32, destination: u32| -> u8 {
                        ((source + destination * (255 - a) / 255).min(255)) as u8
                    };
                    self.rgba[target] = blend(r, self.rgba[target] as u32);
                    self.rgba[target + 1] = blend(g, self.rgba[target + 1] as u32);
                    self.rgba[target + 2] = blend(b, self.rgba[target + 2] as u32);
                    self.rgba[target + 3] = 0xff;
                }
            }
            Some((size.w, size.h))
        });
        drawn.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_canvas_is_opaque_black() {
        let frame = SoftFrame::new((4, 3));
        assert_eq!(frame.pixels().len(), 4 * 3 * 4);
        assert_eq!(frame.pixel(0, 0), Some((0, 0, 0)));
        assert_eq!(frame.distinct_colors().len(), 1);
        for pixel in frame.pixels().chunks_exact(4) {
            assert_eq!(pixel[3], 0xff, "the canvas must start opaque");
        }
    }

    #[test]
    fn an_empty_size_still_yields_a_usable_canvas() {
        let frame = SoftFrame::new((0, 0));
        assert_eq!((frame.width(), frame.height()), (1, 1));
        assert_eq!(frame.pixel(0, 0), Some((0, 0, 0)));
        assert_eq!(frame.pixel(1, 0), None);
    }
}
