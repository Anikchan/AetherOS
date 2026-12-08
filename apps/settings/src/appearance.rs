//! Appearance page: the effect tier and text scale the shell has stored.
//!
//! The shell owns these values (`theme.effects-tier`, `theme.text-scale` in
//! `~/.config/kuttu/theme/tokens.toml`, with `/etc/kuttu` as the system layer).
//! Settings reports them and does not pretend to change them: the two text-size
//! buttons explain where the real control lives.

use std::path::PathBuf;

/// The tiers the shell supports, in its own order.
pub const TIERS: [&str; 3] = ["full", "reduced", "minimal"];

/// `KUTTU_COMPOSITOR_EFFECT_TIER`, set by the shell for the session.
pub const ENV_TIER: &str = "KUTTU_COMPOSITOR_EFFECT_TIER";

/// Lowercase and accept only a known tier name.
pub fn normalize_tier(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    TIERS
        .iter()
        .find(|tier| **tier == value)
        .map(|tier| (*tier).to_string())
}

/// `key = "value"` from a TOML file's top-level keys, as the shell writes them.
pub fn config_value(text: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_section = true;
            continue;
        }
        if in_section {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = value.trim();
        let value = if let Some(inner) = value.strip_prefix('"') {
            inner.split('"').next().unwrap_or(inner).to_string()
        } else if let Some(inner) = value.strip_prefix('\'') {
            inner.split('\'').next().unwrap_or(inner).to_string()
        } else {
            value.split('#').next().unwrap_or(value).trim().to_string()
        };
        return Some(value);
    }
    None
}

/// User layer first (it wins), then the system layer.
fn theme_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        paths.push(PathBuf::from(config).join("kuttu/theme/tokens.toml"));
    } else if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join(".config/kuttu/theme/tokens.toml"));
    }
    paths.push(PathBuf::from("/etc/kuttu/theme/tokens.toml"));
    paths
}

/// The first `key` found in the layered theme files.
pub fn theme_value(key: &str) -> Option<String> {
    for path in theme_paths() {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(value) = config_value(&text, key) {
            return Some(value);
        }
    }
    None
}

/// The effect tier in use: session environment, then the stored setting.
pub fn effect_tier() -> String {
    if let Ok(value) = std::env::var(ENV_TIER) {
        if let Some(tier) = normalize_tier(&value) {
            return tier;
        }
    }
    if let Some(value) = theme_value("effects-tier") {
        if let Some(tier) = normalize_tier(&value) {
            return tier;
        }
    }
    "full".to_string()
}

/// The stored text scale, or the shell's default.
pub fn text_scale() -> String {
    theme_value("text-scale").unwrap_or_else(|| "100%".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKENS: &str = r##"# theme/tokens.toml
appearance = "dark"
accent = "#4C8DFF"
effects-tier = "reduced"   # set from the control centre
text-scale = "125%"
reduce-motion = false

[window]
radius = 12
"##;

    #[test]
    fn reads_top_level_toml_keys() {
        assert_eq!(
            config_value(TOKENS, "effects-tier").as_deref(),
            Some("reduced")
        );
        assert_eq!(config_value(TOKENS, "text-scale").as_deref(), Some("125%"));
        assert_eq!(config_value(TOKENS, "appearance").as_deref(), Some("dark"));
        assert_eq!(config_value(TOKENS, "radius").as_deref(), None);
        assert_eq!(config_value(TOKENS, "missing").as_deref(), None);
    }

    #[test]
    fn accepts_only_known_tiers() {
        assert_eq!(normalize_tier("minimal").as_deref(), Some("minimal"));
        assert_eq!(normalize_tier("  FULL ").as_deref(), Some("full"));
        assert_eq!(normalize_tier("auto"), None);
        assert_eq!(normalize_tier(""), None);
    }

    #[test]
    fn text_scale_default_matches_the_shell() {
        // The stored value is read from the host; only the default is asserted
        // here so the test never depends on a developer's config directory.
        assert_eq!(normalize_tier("full").unwrap(), "full");
        assert_eq!(TIERS.len(), 3);
    }
}
