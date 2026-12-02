//! Right-click context menu: the model, the marker lines, the pixels.
//!
//! Owner bug (2026-12-01): "Right click does not work."
//!
//! The compositor forwards every button to the surface under the pointer and,
//! for the right button, publishes what it hit:
//! `AETHER_COMPOSITOR_CONTEXT: target=<window|desktop|dock> x=<x> y=<y>`.
//! [`crate::wayland::LayerHost`] reads that line from the compositor journal
//! (the same journal the interactive host already follows), opens this menu at
//! the pointer and paints it in its own lazy layer surface
//! `aether-shell-context` (the `aether-shell-menu` dropdown pattern: a real
//! committed layer surface, never the 28 px menu bar).
//!
//! Why a small Rust painter instead of the Slint scene: `shell/ui/**` is owned
//! by another in-flight session (menu-bar work). The menu therefore reuses the
//! design's colours and row height directly, and can be swapped for a
//! `MenuSurface` component later without changing this module's state machine
//! or markers. The panel is drawn on the CPU (a few hundred pixels of rows), so
//! it costs nothing on the compositor's frame path.

/// Layer-shell namespace of the menu surface (matches `layers::specs`).
pub const CONTEXT_NAMESPACE: &str = "aether-shell-context";
/// Width of the menu surface and panel (logical pixels).
pub const CONTEXT_WIDTH: i32 = 240;
/// Height of the menu surface: the tallest menu (4 rows) plus padding and
/// headroom. The panel itself is only as tall as its rows; the rest of the
/// surface stays transparent.
pub const CONTEXT_HEIGHT: i32 = 240;
/// One row, like `Tokens.radius-menu`'s 28 px design row.
pub const ROW_HEIGHT: i32 = 28;
/// Panel padding around the rows.
pub const PANEL_PADDING: i32 = 4;

/// Esc is the dismiss key for the context menu. The host handles it before
/// `keys::dispatch` so it cannot close an overlay instead (the owner's "esc
/// does not close pop up/modals"); kept pure so the routing rule has a test
/// without booting a compositor.
pub fn escape_dismisses_context(evdev: u32, context_open: bool) -> bool {
    evdev == 1 && context_open
}

/// What the right click was over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextTarget {
    /// A managed app window (Close / Minimize / Maximize / About).
    Window,
    /// Empty desktop space (Open Terminal / Settings).
    Desktop,
    /// A dock tile (Open / New Window).
    Dock,
}

impl ContextTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            ContextTarget::Window => "window",
            ContextTarget::Desktop => "desktop",
            ContextTarget::Dock => "dock",
        }
    }

    pub fn from_marker(value: &str) -> Option<ContextTarget> {
        match value {
            "window" => Some(ContextTarget::Window),
            "desktop" => Some(ContextTarget::Desktop),
            "dock" => Some(ContextTarget::Dock),
            _ => None,
        }
    }

    /// The menu rows, in the order they are painted.
    pub fn rows(self) -> &'static [&'static str] {
        match self {
            ContextTarget::Window => &["Close", "Minimize", "Maximize", "About"],
            ContextTarget::Desktop => &["Open Terminal", "Settings"],
            ContextTarget::Dock => &["Open", "New Window"],
        }
    }
}

/// One open menu: where it is, what it is for, and which row is hovered.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenu {
    target: ContextTarget,
    /// Surface origin in output logical coordinates.
    position: (i32, i32),
    /// Hovered row (`-1` when the pointer is not over a row).
    selected: i32,
}

impl ContextMenu {
    /// Open at `(x, y)`, clamped so the panel stays inside `output`.
    pub fn open(target: ContextTarget, x: i32, y: i32, output: (i32, i32)) -> ContextMenu {
        let height = panel_height(target);
        let max_x = (output.0 - CONTEXT_WIDTH).max(0);
        let max_y = (output.1 - height).max(0);
        ContextMenu {
            target,
            position: (x.clamp(0, max_x), y.clamp(0, max_y)),
            selected: -1,
        }
    }

    pub fn target(&self) -> ContextTarget {
        self.target
    }

    pub fn position(&self) -> (i32, i32) {
        self.position
    }

    pub fn selected(&self) -> i32 {
        self.selected
    }

    pub fn rows(&self) -> &'static [&'static str] {
        self.target.rows()
    }

    pub fn height(&self) -> i32 {
        panel_height(self.target)
    }

    /// Row under a surface-local pointer position, if any.
    pub fn hit(&self, local: (f64, f64)) -> Option<usize> {
        let x = local.0;
        let y = local.1;
        if x < PANEL_PADDING as f64
            || x >= (CONTEXT_WIDTH - PANEL_PADDING) as f64
            || y < PANEL_PADDING as f64
        {
            return None;
        }
        let row = ((y - PANEL_PADDING as f64) / ROW_HEIGHT as f64).floor();
        let index = row as usize;
        if index < self.rows().len()
            && (y as i32) < PANEL_PADDING + ROW_HEIGHT * self.rows().len() as i32
        {
            Some(index)
        } else {
            None
        }
    }

    /// Update the hovered row; returns whether it changed (so the host knows
    /// whether to repaint).
    pub fn hover(&mut self, local: (f64, f64)) -> bool {
        let selected = self.hit(local).map(|row| row as i32).unwrap_or(-1);
        if selected == self.selected {
            return false;
        }
        self.selected = selected;
        true
    }

    /// `AETHER_SHELL_CONTEXT: target=<target> action=open x=<x> y=<y> rows=<n>`
    pub fn open_line(&self) -> String {
        format!(
            "AETHER_SHELL_CONTEXT: target={} action=open x={} y={} rows={}",
            self.target.as_str(),
            self.position.0,
            self.position.1,
            self.rows().len()
        )
    }

    /// `AETHER_SHELL_CONTEXT: target=<target> item=<row>`
    pub fn choose_line(&self, row: usize) -> Option<String> {
        self.rows().get(row).map(|item| {
            format!(
                "AETHER_SHELL_CONTEXT: target={} item={item}",
                self.target.as_str()
            )
        })
    }

    /// `AETHER_SHELL_CONTEXT: target=<target> action=dismiss`
    pub fn dismiss_line(&self) -> String {
        format!(
            "AETHER_SHELL_CONTEXT: target={} action=dismiss",
            self.target.as_str()
        )
    }
}

/// Panel height for a target: one 28 px row per item plus 4 px padding.
pub fn panel_height(target: ContextTarget) -> i32 {
    PANEL_PADDING * 2 + ROW_HEIGHT * target.rows().len() as i32
}

/// Parse the compositor's right-click marker.
///
/// `AETHER_COMPOSITOR_CONTEXT: target=<window|desktop|dock> x=<x> y=<y> …`
/// → the target and the pointer position in output logical coordinates.
pub fn parse_compositor_line(line: &str) -> Option<(ContextTarget, i32, i32)> {
    let rest = line.split_once("AETHER_COMPOSITOR_CONTEXT:")?.1;
    let mut target = None;
    let mut x = None;
    let mut y = None;
    for field in rest.split_whitespace() {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        match key {
            "target" => target = ContextTarget::from_marker(value),
            "x" => x = value.parse::<i32>().ok(),
            "y" => y = value.parse::<i32>().ok(),
            _ => {}
        }
    }
    Some((target?, x?, y?))
}

/// Paint one menu as premultiplied BGRA bytes (`B, G, R, A`, what the shell's
/// SHM buffers take). Returns the surface size in physical pixels.
pub fn paint(menu: &ContextMenu, scale: i32, out: &mut Vec<u8>) -> (u32, u32) {
    let scale = scale.max(1);
    let width = (CONTEXT_WIDTH * scale) as usize;
    let height = (CONTEXT_HEIGHT * scale) as usize;
    out.clear();
    out.resize(width * height * 4, 0);

    let mut put = |x: i32, y: i32, colour: [u8; 4]| {
        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
            return;
        }
        let offset = (y as usize * width + x as usize) * 4;
        out[offset..offset + 4].copy_from_slice(&colour);
    };

    // Panel: rounded rectangle at the surface origin.
    let panel_height_px = menu.height() * scale;
    let radius = 10 * scale;
    let panel = [27u8, 21, 18, 255]; // #12151B
    let edge = [58u8, 47, 42, 255]; // #2A2F3A
    for y in 0..panel_height_px {
        for x in 0..(CONTEXT_WIDTH * scale) {
            if !rounded_inside(x, y, CONTEXT_WIDTH * scale, panel_height_px, radius) {
                continue;
            }
            let on_edge = !rounded_inside(
                x,
                y,
                CONTEXT_WIDTH * scale - 1,
                panel_height_px - 1,
                radius - 1,
            ) || x == 0
                || y == 0;
            put(x, y, if on_edge { edge } else { panel });
        }
    }

    // Rows: a hover fill and an all-caps label (a 5x7 font at 2x).
    let text = [0xF7u8, 0xF4, 0xF2, 255]; // #F2F4F7
    let hover = [0x30u8, 0x22, 0x1C, 255]; // #1C2230
    for (index, label) in menu.rows().iter().enumerate() {
        let row_y = PANEL_PADDING + ROW_HEIGHT * index as i32;
        if menu.selected() == index as i32 {
            for y in (row_y * scale)..((row_y + ROW_HEIGHT) * scale) {
                for x in (PANEL_PADDING * scale)..((CONTEXT_WIDTH - PANEL_PADDING) * scale) {
                    put(x, y, hover);
                }
            }
        }
        draw_text(
            &mut put,
            label,
            PANEL_PADDING * scale + 8 * scale,
            row_y * scale + (ROW_HEIGHT - 14) / 2 * scale,
            2 * scale,
            text,
        );
    }

    ((CONTEXT_WIDTH * scale) as u32, (CONTEXT_HEIGHT * scale) as u32)
}

fn rounded_inside(x: i32, y: i32, width: i32, height: i32, radius: i32) -> bool {
    if x < 0 || y < 0 || x >= width || y >= height {
        return false;
    }
    let radius = radius.max(0);
    let cx = if x < radius {
        radius
    } else if x >= width - radius {
        width - radius - 1
    } else {
        return true;
    };
    let cy = if y < radius {
        radius
    } else if y >= height - radius {
        height - radius - 1
    } else {
        return true;
    };
    let dx = (x - cx) as i64;
    let dy = (y - cy) as i64;
    dx * dx + dy * dy <= (radius as i64) * (radius as i64)
}

/// Draw an all-caps label with the built-in 5x7 font, scaled by `scale`.
fn draw_text(
    put: &mut impl FnMut(i32, i32, [u8; 4]),
    text: &str,
    x: i32,
    y: i32,
    scale: i32,
    colour: [u8; 4],
) {
    let mut cursor = x;
    for character in text.chars() {
        let glyph = glyph(character.to_ascii_uppercase());
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        put(
                            cursor + column * scale + dx,
                            y + row as i32 * scale + dy,
                            colour,
                        );
                    }
                }
            }
        }
        cursor += 6 * scale;
    }
}

/// 5x7 glyphs, rows top to bottom, bit 4 is the leftmost column.
fn glyph(character: char) -> [u8; 7] {
    match character {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        ' ' => [0; 7],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_has_the_menu_the_owner_asked_for() {
        assert_eq!(
            ContextTarget::Window.rows(),
            &["Close", "Minimize", "Maximize", "About"]
        );
        assert_eq!(
            ContextTarget::Desktop.rows(),
            &["Open Terminal", "Settings"]
        );
        assert_eq!(ContextTarget::Dock.rows(), &["Open", "New Window"]);
        assert_eq!(ContextTarget::Window.as_str(), "window");
        assert_eq!(ContextTarget::Desktop.as_str(), "desktop");
        assert_eq!(ContextTarget::Dock.as_str(), "dock");
    }

    #[test]
    fn the_compositor_marker_is_parsed_with_the_pointer_position() {
        assert_eq!(
            parse_compositor_line(
                "AETHER_COMPOSITOR_CONTEXT: target=window x=500 y=300 surface=window-0"
            ),
            Some((ContextTarget::Window, 500, 300))
        );
        assert_eq!(
            parse_compositor_line("noise\nAETHER_COMPOSITOR_CONTEXT: target=desktop x=10 y=20"),
            Some((ContextTarget::Desktop, 10, 20))
        );
        assert_eq!(
            parse_compositor_line("AETHER_COMPOSITOR_CONTEXT: target=nope x=1 y=2"),
            None
        );
        assert_eq!(parse_compositor_line("AETHER_COMPOSITOR_POINTER: ..."), None);
    }

    #[test]
    fn the_menu_is_clamped_inside_the_output() {
        let menu = ContextMenu::open(ContextTarget::Window, 1900, 1070, (1920, 1080));
        assert_eq!(menu.position(), (1680, 1080 - 120));
        let menu = ContextMenu::open(ContextTarget::Desktop, -20, -5, (1920, 1080));
        assert_eq!(menu.position(), (0, 0));
    }

    #[test]
    fn rows_are_hit_by_their_own_height() {
        let menu = ContextMenu::open(ContextTarget::Window, 100, 100, (1920, 1080));
        // Row 0 starts after the 4 px panel padding.
        assert_eq!(menu.hit((20.0, 5.0)), Some(0));
        assert_eq!(menu.hit((20.0, 33.0)), Some(1));
        assert_eq!(menu.hit((20.0, 3.0)), None, "panel padding");
        assert_eq!(menu.hit((20.0, 116.0)), None, "below the four rows");
        assert_eq!(menu.hit((2.0, 20.0)), None, "left padding");
    }

    #[test]
    fn hover_reports_a_change_only_when_the_row_changes() {
        let mut menu = ContextMenu::open(ContextTarget::Dock, 100, 100, (1920, 1080));
        assert!(menu.hover((20.0, 10.0)));
        assert!(!menu.hover((30.0, 12.0)));
        assert!(menu.hover((20.0, 40.0)));
        assert_eq!(menu.selected(), 1);
    }

    #[test]
    fn escape_dismisses_an_open_context_menu_before_any_overlay() {
        // The host checks this before `keys::dispatch`; Esc must close the
        // context menu, not an overlay underneath it (2026-12-02).
        assert!(escape_dismisses_context(1, true));
        assert!(!escape_dismisses_context(1, false), "nothing to dismiss");
        assert!(!escape_dismisses_context(15, true), "Tab is not Esc");
    }

    #[test]
    fn marker_lines_name_the_target_and_the_row() {
        let menu = ContextMenu::open(ContextTarget::Dock, 600, 900, (1920, 1080));
        assert_eq!(
            menu.open_line(),
            "AETHER_SHELL_CONTEXT: target=dock action=open x=600 y=900 rows=2"
        );
        assert_eq!(
            menu.choose_line(1).unwrap(),
            "AETHER_SHELL_CONTEXT: target=dock item=New Window"
        );
        assert_eq!(
            menu.dismiss_line(),
            "AETHER_SHELL_CONTEXT: target=dock action=dismiss"
        );
    }

    #[test]
    fn the_panel_paints_rows_and_text_with_the_design_colours() {
        let mut menu = ContextMenu::open(ContextTarget::Desktop, 100, 100, (1920, 1080));
        menu.hover((20.0, 40.0)); // second row
        let mut pixels = Vec::new();
        let (width, height) = paint(&menu, 1, &mut pixels);
        assert_eq!((width, height), (240, 240));

        let at = |x: usize, y: usize| {
            let offset = (y * width as usize + x) * 4;
            [
                pixels[offset],
                pixels[offset + 1],
                pixels[offset + 2],
                pixels[offset + 3],
            ]
        };
        // The top-left corner is outside the rounded panel: transparent.
        assert_eq!(at(0, 0), [0, 0, 0, 0]);
        // The panel is opaque dark chrome.
        assert_eq!(at(120, 30)[3], 255);
        assert!(at(120, 60)[0] < 40, "dark panel: {:?}", at(120, 60));
        // The hovered row is lighter than the plain row (sampled past the label).
        let hovered = at(220, PANEL_PADDING as usize + ROW_HEIGHT as usize + 14);
        let plain = at(220, PANEL_PADDING as usize + 14);
        assert!(
            hovered[0] > plain[0],
            "the hovered row is highlighted: {hovered:?} vs {plain:?}"
        );
        // Text pixels are bright somewhere on the first row.
        let bright = (PANEL_PADDING..PANEL_PADDING + ROW_HEIGHT)
            .any(|y| (8..200).any(|x| at(x as usize, y as usize)[0] > 200));
        assert!(bright, "the row label is painted");
        // The surface below the panel is transparent (it is 240 px tall).
        assert_eq!(at(120, 200), [0, 0, 0, 0]);
    }
}
