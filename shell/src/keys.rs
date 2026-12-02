//! XKB keysym → shell action, the one path keyboard input takes (F1 SHL-18).
//!
//! `wl_keyboard.key.key` is the **evdev keycode** itself — no offset. A keysym
//! comes from running the XKB keycode, `evdev + 8` ([`xkb_keycode`]), through
//! the keymap; this module compiles that keymap with **libxkbcommon** (the same
//! parser the compositor uses) from the layout the user configured, and keeps a
//! built-in `us` table only as the last-resort fallback. The rest of the chain is
//! the shell's side of the contract: keycode → keysym →
//! [`ShellController::handle_key`] (or `handle_shortcut` when Super is held), the
//! same entry points the Slint surfaces call.
//!
//! The layout comes from the first of: `--keymap <layout> [variant]`, the
//! `AETHER_SHELL_KEYMAP="<layout> [variant]"` environment override,
//! `/etc/default/keyboard` (`XKBLAYOUT` / `XKBVARIANT`, the file the installer
//! and `dpkg-reconfigure keyboard-configuration` write), then `us`. The choice is
//! logged once, before the first key is translated (`AETHER_SHELL_KEYMAP: …`),
//! so the journal says which layout the session actually runs.
//!
//! [`crate::wayland`] feeds the events it reads off `wl_keyboard` into
//! [`dispatch`], and `shell/tests/keyboard_wire.rs` drives [`dispatch`] with the
//! same evdev values, so the test and the host run one code path. Keys the shell
//! does not own return `handled = false` and are left for the focused app.

use std::sync::OnceLock;

use xkbcommon::xkb;

use crate::kbdnav::Surface;
use crate::ShellController;

/// `wl_keyboard.modifiers.mods_depressed` bit for Shift (XKB state mask).
pub const MOD_SHIFT: u32 = 1 << 0;
/// `wl_keyboard.modifiers.mods_depressed` bit for Mod4 (Super).
pub const MOD_MOD4: u32 = 1 << 6;

/// XKB keycodes are evdev codes plus this offset (`evdev + 8`). The offset is
/// *not* on the wire: `wl_keyboard.key.key` is the evdev code.
pub const XKB_KEYCODE_OFFSET: u32 = 8;

/// XKB keycode for an evdev key (`evdev + 8`). A keysym is
/// `keymap(xkb_keycode(evdev))`; [`Keymap`] is that map for the configured
/// layout.
pub fn xkb_keycode(evdev: u32) -> u32 {
    evdev + XKB_KEYCODE_OFFSET
}

/// XKB keysym values (`xkbcommon-keysyms.h`) the shell binds.
pub const XKB_ESCAPE: u32 = 0xff1b;
pub const XKB_BACKSPACE: u32 = 0xff08;
pub const XKB_TAB: u32 = 0xff09;
pub const XKB_ISO_LEFT_TAB: u32 = 0xfe20;
pub const XKB_RETURN: u32 = 0xff0d;
pub const XKB_KP_ENTER: u32 = 0xff8d;
pub const XKB_SPACE: u32 = 0x0020;
pub const XKB_LEFT: u32 = 0xff51;
pub const XKB_UP: u32 = 0xff52;
pub const XKB_RIGHT: u32 = 0xff53;
pub const XKB_DOWN: u32 = 0xff54;

/// The rules/model the compositor uses for the same keymap.
const XKB_RULES: &str = "evdev";
const XKB_MODEL: &str = "pc105";

/// The file the installer / `keyboard-configuration` writes the layout to.
pub const KEYBOARD_CONFIG: &str = "/etc/default/keyboard";
/// Overrides [`KEYBOARD_CONFIG`]: `"<layout> [variant]"` (`"de nodeadkeys"`).
pub const KEYMAP_ENV: &str = "AETHER_SHELL_KEYMAP";

/// Where the resolved keymap came from, for the `AETHER_SHELL_KEYMAP` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeymapSource {
    /// `aether-shell --keymap <layout> [variant]` (acceptance harness).
    Flag,
    /// `AETHER_SHELL_KEYMAP` in the environment.
    Env,
    /// `XKBLAYOUT` / `XKBVARIANT` in [`KEYBOARD_CONFIG`].
    File,
    /// The built-in default, `us`.
    Default,
}

impl KeymapSource {
    pub fn as_str(self) -> &'static str {
        match self {
            KeymapSource::Flag => "flag",
            KeymapSource::Env => "env",
            KeymapSource::File => "file",
            KeymapSource::Default => "default",
        }
    }
}

/// One key the shell owns, on the resolved layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEntry {
    /// evdev keycode, exactly as `wl_keyboard.key.key` carries it.
    pub evdev: u32,
    /// Unshifted keysym the layout produces (XKB level 0).
    pub keysym: u32,
    /// Shifted keysym (XKB level 1); the unshifted one when the key has no
    /// second level (`Return`, the arrows, …).
    pub shift_keysym: u32,
    /// Binding name the controller understands (`q`, `enter`, `space`, …).
    pub name: String,
}

/// The resolved keymap: which keys the shell owns and what the configured
/// layout produces for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    pub layout: String,
    pub variant: String,
    pub source: KeymapSource,
    /// One row per owned evdev keycode, sorted by keycode.
    pub entries: Vec<KeyEntry>,
}

impl Keymap {
    /// Compile `layout[variant]` with libxkbcommon. `None` when the layout does
    /// not exist (typo, missing `xkeyboard-config`) or xkbcommon has no data.
    pub fn from_names(layout: &str, variant: &str, source: KeymapSource) -> Option<Keymap> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let compiled = xkb::Keymap::new_from_names(
            &context,
            XKB_RULES,
            XKB_MODEL,
            layout,
            variant,
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )?;
        Some(Keymap {
            layout: layout.to_string(),
            variant: variant.to_string(),
            source,
            entries: entries_from(&compiled),
        })
    }

    /// The built-in `us` table, used only when xkbcommon cannot compile a keymap
    /// at all (no `xkeyboard-config` on the host).
    pub fn builtin_us() -> Keymap {
        let mut entries: Vec<KeyEntry> = BUILTIN_US
            .iter()
            .map(|&(evdev, keysym, name)| KeyEntry {
                evdev,
                keysym,
                shift_keysym: shift_of(keysym),
                name: name.to_string(),
            })
            .collect();
        // Parsed maps come out of xkbcommon in keycode order; keep the fallback
        // identical in shape.
        entries.sort_by_key(|entry| entry.evdev);

        Keymap {
            layout: "us".to_string(),
            variant: String::new(),
            source: KeymapSource::Default,
            entries,
        }
    }

    /// The keysym an evdev keycode produces, `shift` applying level 1.
    pub fn keysym(&self, evdev: u32, shift: bool) -> Option<u32> {
        let entry = self.entries.iter().find(|entry| entry.evdev == evdev)?;
        Some(if shift {
            entry.shift_keysym
        } else {
            entry.keysym
        })
    }

    /// The binding name for an evdev keycode, in controller terms.
    pub fn binding(&self, evdev: u32, shift: bool) -> Option<String> {
        let entry = self.entries.iter().find(|entry| entry.evdev == evdev)?;
        if shift && entry.name == "tab" {
            return Some("shift+tab".to_string());
        }
        Some(entry.name.clone())
    }

    /// `AETHER_SHELL_KEYMAP: layout=<l> variant=<v> source=<s>`, logged once
    /// before the first key is translated.
    pub fn line(&self) -> String {
        format!(
            "AETHER_SHELL_KEYMAP: layout={} variant={} source={}",
            self.layout,
            variant_label(&self.variant),
            self.source.as_str()
        )
    }

    /// `AETHER_SHELL_KEYMAP_KEY: …`, one line per owned key (`--keymap-check`).
    pub fn rows(&self) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            out.push_str(&format!(
                "AETHER_SHELL_KEYMAP_KEY: evdev={} xkb={} keysym=0x{:04x} \
                 shift_keysym=0x{:04x} name={}\n",
                entry.evdev,
                xkb_keycode(entry.evdev),
                entry.keysym,
                entry.shift_keysym,
                entry.name
            ));
        }
        out
    }
}

/// The keys the shell owns on the built-in `us` layout: evdev keycode, unshifted
/// keysym and the binding name the controller understands.
const BUILTIN_US: &[(u32, u32, &str)] = &[
    (1, XKB_ESCAPE, "escape"),
    (14, XKB_BACKSPACE, "backspace"),
    (15, XKB_TAB, "tab"),
    (28, XKB_RETURN, "enter"),
    (96, XKB_KP_ENTER, "enter"),
    (57, XKB_SPACE, "space"),
    (103, XKB_UP, "up"),
    (105, XKB_LEFT, "left"),
    (106, XKB_RIGHT, "right"),
    (108, XKB_DOWN, "down"),
    (16, 0x0071, "q"),
    (17, 0x0077, "w"),
    (18, 0x0065, "e"),
    (19, 0x0072, "r"),
    (20, 0x0074, "t"),
    (21, 0x0079, "y"),
    (22, 0x0075, "u"),
    (23, 0x0069, "i"),
    (24, 0x006f, "o"),
    (25, 0x0070, "p"),
    (30, 0x0061, "a"),
    (31, 0x0073, "s"),
    (32, 0x0064, "d"),
    (33, 0x0066, "f"),
    (34, 0x0067, "g"),
    (35, 0x0068, "h"),
    (36, 0x006a, "j"),
    (37, 0x006b, "k"),
    (38, 0x006c, "l"),
    (44, 0x007a, "z"),
    (45, 0x0078, "x"),
    (46, 0x0063, "c"),
    (47, 0x0076, "v"),
    (48, 0x0062, "b"),
    (49, 0x006e, "n"),
    (50, 0x006d, "m"),
];

/// The built-in shift level: Shift+Tab is BackTab and Shift+<letter> is the
/// capital. Parsed keymaps use their own level 1 instead.
fn shift_of(keysym: u32) -> u32 {
    match keysym {
        XKB_TAB => XKB_ISO_LEFT_TAB,
        0x0061..=0x007a => keysym - 0x20,
        _ => keysym,
    }
}

/// The binding name for a keysym, or `None` when the shell does not own it.
/// Letters are named by the letter they produce, so the name follows the layout
/// (`z` on `de` is the key labelled Y) exactly like an XCU shortcut does.
fn binding_name(keysym: u32) -> Option<String> {
    let name = match keysym {
        XKB_ESCAPE => "escape",
        XKB_BACKSPACE => "backspace",
        XKB_TAB | XKB_ISO_LEFT_TAB => "tab",
        XKB_RETURN | XKB_KP_ENTER => "enter",
        XKB_SPACE => "space",
        XKB_UP => "up",
        XKB_LEFT => "left",
        XKB_RIGHT => "right",
        XKB_DOWN => "down",
        0x0061..=0x007a => return char::from_u32(keysym).map(|letter| letter.to_string()),
        _ => return None,
    };
    Some(name.to_string())
}

/// Read the owned keys out of a compiled keymap: every keycode whose unshifted
/// keysym the shell understands, at level 0 and level 1.
fn entries_from(keymap: &xkb::Keymap) -> Vec<KeyEntry> {
    let first = keymap.min_keycode().raw().max(XKB_KEYCODE_OFFSET + 1);
    let last = keymap.max_keycode().raw();
    let mut entries = Vec::new();
    for keycode in first..=last {
        let evdev = keycode - XKB_KEYCODE_OFFSET;
        let level0 = keymap.key_get_syms_by_level(xkb::Keycode::new(keycode), 0, 0);
        let Some(keysym) = level0.first().map(|keysym| keysym.raw()) else {
            continue;
        };
        let Some(name) = binding_name(keysym) else {
            continue;
        };
        let level1 = keymap.key_get_syms_by_level(xkb::Keycode::new(keycode), 0, 1);
        let shift_keysym = level1
            .first()
            .map(|keysym| keysym.raw())
            .filter(|keysym| *keysym != 0)
            .unwrap_or(keysym);
        entries.push(KeyEntry {
            evdev,
            keysym,
            shift_keysym,
            name,
        });
    }
    entries
}

/// `none` keeps the marker readable when no variant is requested.
fn variant_label(variant: &str) -> &str {
    if variant.is_empty() {
        "none"
    } else {
        variant
    }
}

/// `"de nodeadkeys"` → the layout and the (optional) variant.
fn spec_parts(spec: &str, fallback_variant: &str) -> (String, String) {
    let mut parts = spec.split_whitespace();
    let layout = parts.next().unwrap_or("us").to_string();
    let variant = parts.next().unwrap_or(fallback_variant).to_string();
    (layout, variant)
}

/// `XKBLAYOUT`/`XKBVARIANT` out of an `/etc/default/keyboard`-style file. A
/// comma-separated list (`us,de`) keeps its first group: the shell compiles one
/// layout, the one the session starts on.
pub fn parse_default_keyboard(text: &str) -> (Option<String>, Option<String>) {
    let mut layout = None;
    let mut variant = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches(|character| character == '"' || character == '\'');
        if value.is_empty() {
            continue;
        }
        let value = value.split(',').next().unwrap_or(value).to_string();
        match key.trim() {
            "XKBLAYOUT" => layout = Some(value),
            "XKBVARIANT" => variant = Some(value),
            _ => {}
        }
    }
    (layout, variant)
}

/// Resolve the request from the environment and the image's keyboard file,
/// defaulting to `us`. Pure, so the precedence is testable without touching the
/// host the test runs on.
pub fn request_from(env: Option<&str>, file: Option<&str>) -> (String, String, KeymapSource) {
    if let Some(spec) = env.map(str::trim).filter(|spec| !spec.is_empty()) {
        let (layout, variant) = spec_parts(spec, "");
        return (layout, variant, KeymapSource::Env);
    }
    if let Some((Some(layout), variant)) = file.map(parse_default_keyboard) {
        return (layout, variant.unwrap_or_default(), KeymapSource::File);
    }
    ("us".to_string(), String::new(), KeymapSource::Default)
}

/// The live request: `AETHER_SHELL_KEYMAP`, then `/etc/default/keyboard`, then
/// `us`.
pub fn request() -> (String, String, KeymapSource) {
    let env = std::env::var(KEYMAP_ENV).ok();
    let file = std::fs::read_to_string(KEYBOARD_CONFIG).ok();
    request_from(env.as_deref(), file.as_deref())
}

/// Compile the requested layout, falling back to `us` — and then to the built-in
/// table — with the warning markers that say why.
pub fn resolve(layout: &str, variant: &str, source: KeymapSource) -> (Keymap, Vec<String>) {
    let mut warnings = Vec::new();
    if let Some(keymap) = Keymap::from_names(layout, variant, source) {
        return (keymap, warnings);
    }
    warnings.push(format!(
        "AETHER_SHELL_KEYMAP_WARNING: layout={layout} variant={} source={} \
         fallback=us reason=compile-failed",
        variant_label(variant),
        source.as_str()
    ));
    match Keymap::from_names("us", "", KeymapSource::Default) {
        Some(keymap) => (keymap, warnings),
        None => {
            warnings.push(
                "AETHER_SHELL_KEYMAP_WARNING: layout=us fallback=builtin \
                 reason=xkb-data-unavailable"
                    .to_string(),
            );
            (Keymap::builtin_us(), warnings)
        }
    }
}

static KEYMAP: OnceLock<Keymap> = OnceLock::new();

/// The process keymap, resolved and logged once.
pub fn keymap() -> &'static Keymap {
    KEYMAP.get_or_init(|| {
        let (layout, variant, source) = request();
        let (keymap, warnings) = resolve(&layout, &variant, source);
        for warning in warnings {
            println!("{warning}");
        }
        println!("{}", keymap.line());
        keymap
    })
}

/// Resolve the keymap at startup instead of on the first key, so the
/// `AETHER_SHELL_KEYMAP` marker is in the journal before any input arrives.
pub fn init_keymap() -> &'static Keymap {
    keymap()
}

/// `--keymap <layout> [variant]`: the acceptance harness's override, the
/// strongest source. Returns the keymap in force (an earlier resolution wins).
pub fn override_keymap(layout: &str, variant: &str) -> &'static Keymap {
    let (layout, variant) = spec_parts(layout, variant);
    if KEYMAP.get().is_some() {
        return keymap();
    }
    let (resolved, warnings) = resolve(&layout, &variant, KeymapSource::Flag);
    let applied = KEYMAP.set(resolved).is_ok();
    let keymap = keymap();
    if applied {
        for warning in warnings {
            println!("{warning}");
        }
        println!("{}", keymap.line());
    }
    keymap
}

/// One key press, in the terms `wl_keyboard` delivers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    /// evdev keycode, exactly as `wl_keyboard.key.key` carries it.
    pub evdev: u32,
    pub shift: bool,
    pub super_key: bool,
}

impl KeyInput {
    /// `wl_keyboard.key.key` (the evdev code, not `evdev + 8`) plus
    /// `wl_keyboard.modifiers.mods_depressed`.
    pub fn from_wire(keycode: u32, mods_depressed: u32) -> KeyInput {
        KeyInput {
            evdev: keycode,
            shift: mods_depressed & MOD_SHIFT != 0,
            super_key: mods_depressed & MOD_MOD4 != 0,
        }
    }
}

/// What one key press did, for the host log (`AETHER_SHELL_KEY`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    pub evdev: u32,
    /// Keysym the evdev keycode maps to on the configured layout.
    pub keysym: Option<u32>,
    /// Binding name handed to the controller (`tab`, `shift+tab`, `super+space`).
    pub binding: Option<String>,
    pub handled: bool,
    /// Layer surface that holds `wl_keyboard` focus, i.e. the one the
    /// compositor sent the key to (`None` when the host has not been told).
    pub surface: Option<&'static str>,
    /// The shell's own focus ring after the event, so the log shows the move.
    pub ring: Surface,
    /// Where the key went: `shell` (consumed here), `app` (left for the focused
    /// toplevel) or `none` (the shell holds the keyboard but has no use for it).
    pub target: &'static str,
}

impl KeyEvent {
    /// `AETHER_SHELL_KEY: …` marker line. `focus=` is the surface that received
    /// the key (it matches the compositor's `SEAT_FOCUS … layer=`); `ring=` is
    /// the shell's focus ring after the event; `target=` is the routing
    /// decision (`shell` / `app` / `none`).
    pub fn line(&self) -> String {
        format!(
            "AETHER_SHELL_KEY: evdev={} keysym={} binding={} handled={} focus={} ring={} target={}",
            self.evdev,
            self.keysym
                .map(|keysym| format!("0x{keysym:04x}"))
                .unwrap_or_else(|| "none".to_string()),
            self.binding.as_deref().unwrap_or("none"),
            self.handled,
            self.surface.unwrap_or("none"),
            self.ring.as_str(),
            self.target
        )
    }
}

/// The keysym an evdev keycode produces on the process keymap (shift applies
/// level 1).
pub fn keysym(evdev: u32, shift: bool) -> Option<u32> {
    keymap().keysym(evdev, shift)
}

/// The binding name for an evdev keycode on the process keymap.
pub fn binding(evdev: u32, shift: bool) -> Option<String> {
    keymap().binding(evdev, shift)
}

/// Feed one key press through the shared path: keycode → keysym → the
/// controller entry point the Slint surfaces use. Super+<key> goes to
/// `handle_shortcut` (Super+Space opens the launcher, Super+L locks, …);
/// everything else goes to `handle_key`.
pub fn dispatch(
    controller: &ShellController,
    input: KeyInput,
    surface: Option<&'static str>,
) -> KeyEvent {
    dispatch_with(keymap(), controller, input, surface)
}

/// [`dispatch`] against an explicit keymap (tests drive a `de`/`fr` layout
/// without replacing the process keymap).
pub fn dispatch_with(
    keymap: &Keymap,
    controller: &ShellController,
    input: KeyInput,
    surface: Option<&'static str>,
) -> KeyEvent {
    let keysym = keymap.keysym(input.evdev, input.shift);
    let name = keymap.binding(input.evdev, input.shift);
    // Where does this key belong? A shell panel/menu that is open owns the
    // keyboard: its search/password fields and its navigation consume the key.
    // With no shell surface open the key belongs to the focused toplevel, so
    // the shell must not eat it (2026-12-02 owner report: "not able to type in
    // terminal" — Space, Enter, Tab and the arrows were swallowed here). Super
    // shortcuts stay global either way.
    let shell_owns_keyboard = controller.shell_owns_keyboard();
    let (binding, handled) = match name {
        Some(name) if input.super_key && !matches!(name.as_str(), "tab" | "shift+tab") => {
            let shortcut = format!("super+{name}");
            let handled = controller.handle_shortcut(&shortcut);
            (Some(shortcut), handled)
        }
        Some(name) if shell_owns_keyboard => {
            let handled = controller.handle_key(&name);
            (Some(name), handled)
        }
        Some(name) => (Some(name), false),
        None => (None, false),
    };
    let target = if handled {
        "shell"
    } else if shell_owns_keyboard {
        "none"
    } else {
        "app"
    };
    KeyEvent {
        evdev: input.evdev,
        keysym,
        binding,
        handled,
        surface,
        ring: controller.focus().surface,
        target,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The explicit `us` keymap (not the process keymap, which a developer's
    /// `AETHER_SHELL_KEYMAP` could override).
    fn us() -> Keymap {
        Keymap::from_names("us", "", KeymapSource::Default).unwrap_or_else(Keymap::builtin_us)
    }

    /// A layout that needs `xkeyboard-config`; the test is skipped — loudly, and
    /// only on a host without the data files — rather than failing the suite.
    fn layout(layout: &str, variant: &str) -> Option<Keymap> {
        let keymap = Keymap::from_names(layout, variant, KeymapSource::File);
        if keymap.is_none() {
            eprintln!(
                "skipped: xkbcommon has no xkeyboard-config data for layout {layout} on this host"
            );
        }
        keymap
    }

    #[test]
    fn the_wire_carries_the_evdev_code_not_the_xkb_code() {
        // `wl_keyboard.key.key` is the evdev code: an injected evdev 15 stays 15
        // here (it used to be read as 15 - 8 = 7, shifting every key).
        let input = KeyInput::from_wire(15, MOD_SHIFT);
        assert_eq!(input.evdev, 15);
        assert!(input.shift);
        assert!(!input.super_key);
        assert_eq!(KeyInput::from_wire(28, 0).evdev, 28);
        assert!(
            KeyInput::from_wire(125, MOD_MOD4).super_key,
            "Super is Mod4"
        );
        // A keymap is indexed with the XKB keycode: evdev + 8.
        assert_eq!(xkb_keycode(15), 23);
        assert_eq!(xkb_keycode(1), 9);
    }

    #[test]
    fn the_offset_rule_is_evdev_plus_eight() {
        // The rule the compositor and the shell must agree on, asserted on every
        // key the shell owns: a code read as `evdev + 7` or `evdev + 9` would
        // shift the whole keyboard (evdev 15 read as 7, 28 as 20).
        for entry in &us().entries {
            assert_eq!(xkb_keycode(entry.evdev), entry.evdev + 8);
            assert_eq!(xkb_keycode(entry.evdev), entry.evdev + XKB_KEYCODE_OFFSET);
            assert_ne!(xkb_keycode(entry.evdev), entry.evdev + 7);
        }
    }

    #[test]
    fn injected_evdev_codes_map_to_the_expected_keysyms() {
        // The three codes the compositor's headless injection replays.
        assert_eq!(keysym(15, false), Some(XKB_TAB), "evdev 15 (KEY_TAB)");
        assert_eq!(keysym(28, false), Some(XKB_RETURN), "evdev 28 (KEY_ENTER)");
        assert_eq!(keysym(1, false), Some(XKB_ESCAPE), "evdev 1 (KEY_ESC)");
        assert_eq!(binding(15, false).as_deref(), Some("tab"));
        assert_eq!(binding(28, false).as_deref(), Some("enter"));
        assert_eq!(binding(1, false).as_deref(), Some("escape"));
        assert_eq!(keysym(7, false), None, "7 is not a key the shell owns");
    }

    #[test]
    fn keysyms_follow_the_us_layout() {
        let us = us();
        assert_eq!(us.keysym(15, false), Some(XKB_TAB));
        assert_eq!(
            us.keysym(15, true),
            Some(XKB_ISO_LEFT_TAB),
            "Shift+Tab is BackTab"
        );
        assert_eq!(us.keysym(28, false), Some(XKB_RETURN));
        assert_eq!(us.keysym(57, false), Some(XKB_SPACE));
        assert_eq!(us.keysym(30, false), Some(0x0061));
        assert_eq!(us.keysym(30, true), Some(0x0041), "Shift+A is 'A'");
        assert_eq!(us.keysym(16, false), Some(0x0071), "evdev 16 (KEY_Q)");
        assert_eq!(us.binding(16, false).as_deref(), Some("q"));
        assert_eq!(us.keysym(113, false), None, "a key the shell does not own");
    }

    #[test]
    fn bindings_are_unique_and_stable() {
        let keymap = us();
        let mut codes: Vec<u32> = keymap.entries.iter().map(|entry| entry.evdev).collect();
        codes.sort_unstable();
        let count = codes.len();
        codes.dedup();
        assert_eq!(codes.len(), count, "one row per evdev keycode");
        assert!(
            keymap
                .entries
                .windows(2)
                .all(|pair| pair[0].evdev < pair[1].evdev),
            "the table is sorted by evdev keycode"
        );
        assert_eq!(keymap.binding(15, true).as_deref(), Some("shift+tab"));
        assert_eq!(keymap.binding(28, false).as_deref(), Some("enter"));
        assert_eq!(
            keymap.binding(133, false),
            None,
            "Super alone is a modifier"
        );
    }

    #[test]
    fn the_builtin_table_matches_the_parsed_us_keymap() {
        // The fallback is only used when xkbcommon has no data; when it has, it
        // must agree with the real parser key for key.
        let Some(parsed) = layout("us", "") else {
            return;
        };
        let builtin = Keymap::builtin_us();
        assert_eq!(parsed.entries, builtin.entries);
    }

    #[test]
    fn the_de_layout_produces_the_keysym_the_user_typed() {
        let Some(de) = layout("de", "") else {
            return;
        };
        // Super+q on a German keyboard: KEY_Q is still 'q' (0x71), so the
        // shortcut reaches `handle_shortcut("super+q")`.
        assert_eq!(de.keysym(16, false), Some(0x0071));
        assert_eq!(de.keysym(16, true), Some(0x0051));
        assert_eq!(de.binding(16, false).as_deref(), Some("q"));
        // Layout-dependent: German swaps Y and Z in the symbol tables, so the
        // row follows the label, not the us position.
        assert_eq!(de.keysym(21, false), Some(0x007a), "de: KEY_Y is 'z'");
        assert_eq!(de.keysym(44, false), Some(0x0079), "de: KEY_Z is 'y'");
        assert_eq!(de.binding(21, false).as_deref(), Some("z"));
        assert_eq!(us().keysym(21, false), Some(0x0079), "us: KEY_Y is 'y'");
        assert_eq!(us().keysym(44, false), Some(0x007a), "us: KEY_Z is 'z'");
        assert_eq!(de.layout, "de");
        assert_eq!(de.source, KeymapSource::File);
    }

    #[test]
    fn the_fr_layout_moves_the_letters_to_the_azerty_rows() {
        let Some(fr) = layout("fr", "") else {
            return;
        };
        // AZERTY: the key labelled A sits where us has Q and vice versa.
        assert_eq!(fr.keysym(16, false), Some(0x0061), "fr: KEY_Q is 'a'");
        assert_eq!(fr.binding(16, false).as_deref(), Some("a"));
        assert_eq!(fr.keysym(30, false), Some(0x0071), "fr: KEY_A is 'q'");
        assert_eq!(fr.binding(30, false).as_deref(), Some("q"));
        assert_eq!(fr.keysym(44, false), Some(0x0077), "fr: KEY_Z is 'w'");
        // The non-alpha keys are layout independent.
        assert_eq!(fr.keysym(15, false), Some(XKB_TAB));
        assert_eq!(fr.keysym(28, false), Some(XKB_RETURN));
        assert_eq!(fr.keysym(103, false), Some(XKB_UP));
    }

    #[test]
    fn an_invalid_layout_falls_back_to_us_with_a_warning() {
        let (keymap, warnings) = resolve("nonsense-layout", "", KeymapSource::Env);
        assert_eq!(keymap.layout, "us", "the fallback is the us layout");
        assert_eq!(keymap.source, KeymapSource::Default);
        assert_eq!(keymap.keysym(16, false), Some(0x0071));
        let warning = warnings.join("\n");
        assert!(
            warning.contains("AETHER_SHELL_KEYMAP_WARNING:"),
            "a fallback is logged, never silent: {warning}"
        );
        assert!(warning.contains("layout=nonsense-layout"), "{warning}");
        assert!(warning.contains("source=env"), "{warning}");
        assert!(warning.contains("fallback=us"), "{warning}");
        assert_eq!(
            keymap.line(),
            "AETHER_SHELL_KEYMAP: layout=us variant=none source=default"
        );
    }

    #[test]
    fn the_layout_request_prefers_the_environment_then_the_image_file() {
        assert_eq!(
            request_from(Some("de nodeadkeys"), None),
            (
                "de".to_string(),
                "nodeadkeys".to_string(),
                KeymapSource::Env
            )
        );
        assert_eq!(
            request_from(Some("fr"), None),
            ("fr".to_string(), String::new(), KeymapSource::Env)
        );
        assert_eq!(
            request_from(None, Some("XKBLAYOUT=\"de\"\nXKBVARIANT=\"\"\n")),
            ("de".to_string(), String::new(), KeymapSource::File)
        );
        assert_eq!(
            request_from(
                None,
                Some("# keyboard\nXKBLAYOUT=\"us,de\"\nXKBVARIANT=\"intl\"\n")
            ),
            ("us".to_string(), "intl".to_string(), KeymapSource::File)
        );
        assert_eq!(
            request_from(None, Some("XKBLAYOUT='fr'\n")),
            ("fr".to_string(), String::new(), KeymapSource::File)
        );
        assert_eq!(
            request_from(Some("   "), Some("XKBLAYOUT=\"de\"\n")),
            ("de".to_string(), String::new(), KeymapSource::File),
            "an empty override leaves the file in charge"
        );
        assert_eq!(
            request_from(None, None),
            ("us".to_string(), String::new(), KeymapSource::Default)
        );
        // The environment wins over the file.
        assert_eq!(
            request_from(Some("de"), Some("XKBLAYOUT=\"fr\"\n")),
            ("de".to_string(), String::new(), KeymapSource::Env)
        );
    }

    #[test]
    fn a_key_event_line_names_the_surface_and_the_ring() {
        let event = KeyEvent {
            evdev: 15,
            keysym: Some(XKB_TAB),
            binding: Some("tab".into()),
            handled: true,
            surface: Some("aether-shell-launcher"),
            ring: Surface::ControlCenter,
            target: "shell",
        };
        assert_eq!(
            event.line(),
            "AETHER_SHELL_KEY: evdev=15 keysym=0xff09 binding=tab handled=true \
             focus=aether-shell-launcher ring=control-center target=shell"
        );
        let unowned = KeyEvent {
            evdev: 113,
            keysym: None,
            binding: None,
            handled: false,
            surface: None,
            ring: Surface::Menubar,
            target: "app",
        };
        assert!(unowned
            .line()
            .contains("keysym=none binding=none handled=false focus=none"));
    }
}
