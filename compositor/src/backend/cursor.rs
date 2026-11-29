//! Built-in software cursor.
//!
//! The shell is a layer-shell client: it paints chrome and never calls
//! `wl_pointer.set_cursor`, and a freshly started compositor has no client
//! cursor surface at all. Without a fallback the panel shows no pointer, which
//! is what the 2026-11-29 device run looked like — the touchpad worked
//! (`AETHER_COMPOSITOR_POINTER` lines) but nothing moved on screen.
//!
//! The bitmap is a 12×19 arrow drawn from a literal mask: an opaque black
//! outline with a white fill, transparent elsewhere, hotspot at the top-left
//! pixel (the tip). It is uploaded once per backend as a
//! [`MemoryRenderBuffer`] and drawn with [`Kind::Cursor`], so moving the pointer
//! only damages the cursor box ([`AetherCompositor::damage_pointer`]).
//!
//! [`Kind::Cursor`]: smithay::backend::renderer::element::Kind::Cursor

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Buffer, Rectangle, Size, Transform};

/// Width of the cursor bitmap in buffer pixels.
pub const WIDTH: i32 = 12;
/// Height of the cursor bitmap in buffer pixels.
pub const HEIGHT: i32 = 19;

/// Outline (`X`), fill (`W`) and transparent (`.`) per row, top row first.
const ARROW: [&str; 19] = [
    "X...........",
    "XX..........",
    "XWX.........",
    "XWWX........",
    "XWWWX.......",
    "XWWWWX......",
    "XWWWWWX.....",
    "XWWWWWWX....",
    "XWWWWWWWX...",
    "XWWWWWWWWX..",
    "XWWWWWWWWWX.",
    "XWWWWWWWWXX.",
    "XWWWWWX.....",
    "XWWXWWX.....",
    "XWX.XWWX....",
    "XX..XWWX....",
    "X....XWWX...",
    ".....XWWX...",
    "......XX....",
];

/// The arrow as `Abgr8888` bytes, i.e. `R, G, B, A` in memory order.
pub fn arrow_rgba() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for row in ARROW {
        for column in row.chars() {
            let (r, g, b, a) = match column {
                'X' => (10, 10, 12, 255),
                'W' => (245, 246, 250, 255),
                _ => (0, 0, 0, 0),
            };
            pixels.extend_from_slice(&[r, g, b, a]);
        }
    }
    pixels
}

/// The arrow as a render buffer, uploaded once and reused for every frame.
pub fn buffer() -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        &arrow_rgba(),
        Fourcc::Abgr8888,
        Size::<i32, Buffer>::from((WIDTH, HEIGHT)),
        1,
        Transform::Normal,
        // No opaque region: the arrow is mostly transparent, and claiming
        // opacity would hide the surface under the cursor box.
        None::<Vec<Rectangle<i32, Buffer>>>,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_is_rectangular() {
        assert_eq!(ARROW.len() as i32, HEIGHT);
        for (index, row) in ARROW.iter().enumerate() {
            assert_eq!(row.chars().count() as i32, WIDTH, "row {index}: {row}");
        }
    }

    #[test]
    fn the_tip_is_opaque_black_and_the_corner_is_transparent() {
        let pixels = arrow_rgba();
        assert_eq!(pixels.len(), (WIDTH * HEIGHT * 4) as usize);
        assert_eq!(&pixels[..4], &[10, 10, 12, 255], "the hotspot pixel");
        // Top-right corner (row 0, last column) is `.`.
        let corner = ((WIDTH - 1) * 4) as usize;
        assert_eq!(&pixels[corner..corner + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn the_body_is_filled_white() {
        let pixels = arrow_rgba();
        // Row 10, column 5 is `W`: inside the body.
        let index = ((10 * WIDTH + 5) * 4) as usize;
        assert_eq!(&pixels[index..index + 4], &[245, 246, 250, 255]);
    }
}
