//! Display backlight through sysfs (2026-12-01 owner report: "Brightness
//! slider does not work.").
//!
//! The image has no `brightnessctl` guarantee, but every kernel that drives a
//! panel exposes `/sys/class/backlight/<device>/{brightness,max_brightness}` and
//! the shell runs as root, so writing the raw value is the reliable path.
//!
//! `AETHER_SHELL_BACKLIGHT_ROOT` points the reader/writer at a fake sysfs tree
//! (tests, and an ops dry run on a host without a panel).

use std::path::{Path, PathBuf};

/// Environment override for the sysfs root (tests and dry runs).
pub const ROOT_OVERRIDE: &str = "AETHER_SHELL_BACKLIGHT_ROOT";

/// One backlight device: where to write, and the range it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlight {
    pub device: String,
    pub dir: PathBuf,
    pub max: u32,
    pub current: u32,
}

pub fn root() -> PathBuf {
    match std::env::var_os(ROOT_OVERRIDE) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from("/sys/class/backlight"),
    }
}

/// The first usable backlight device, or `None` when the panel has no sysfs
/// node (the slider is then shown disabled instead of pretending to work).
pub fn find() -> Option<Backlight> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(root())
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for dir in entries {
        let max = read_number(&dir.join("max_brightness"));
        let current = read_number(&dir.join("brightness"));
        if let (Some(max), Some(current)) = (max, current) {
            if max == 0 {
                continue;
            }
            return Some(Backlight {
                device: dir
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default(),
                dir,
                max,
                current,
            });
        }
    }
    None
}

fn read_number(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
}

/// The device's brightness as a 0.0–1.0 fraction.
pub fn read() -> Option<f32> {
    let device = find()?;
    Some(fraction(device.current, device.max))
}

/// Write `value` (0.0–1.0) as a raw sysfs value. Returns the value the kernel
/// ended up with, so the slider reflects the hardware and not the request.
pub fn write(value: f32) -> Result<f32, String> {
    let device = find().ok_or_else(|| format!("no backlight under {}", root().display()))?;
    let clamped = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        1.0
    };
    // Level 0 is a black panel with no way back on some drivers; 1 is the floor
    // the design's "0 %" means in practice.
    let raw = ((clamped * device.max as f32).round() as u32).max(1);
    let path = device.dir.join("brightness");
    std::fs::write(&path, format!("{raw}\n"))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let written = read_number(&path).unwrap_or(raw);
    Ok(fraction(written, device.max))
}

/// Raw sysfs value → 0.0–1.0.
pub fn fraction(current: u32, max: u32) -> f32 {
    if max == 0 {
        return 0.0;
    }
    (current as f32 / max as f32).clamp(0.0, 1.0)
}

/// `AETHER_SHELL_BRIGHTNESS` payload: `value=<pct> raw=<n>/<max> device=<name>`.
pub fn marker_line(value: f32, device: Option<&Backlight>) -> String {
    match device {
        Some(device) => format!(
            "AETHER_SHELL_BRIGHTNESS: value={} raw={}/{} device={}",
            percent(value),
            device.current,
            device.max,
            device.device
        ),
        None => format!("AETHER_SHELL_BRIGHTNESS: value={} result=no-backlight", percent(value)),
    }
}

fn percent(value: f32) -> u32 {
    (value.clamp(0.0, 1.0) * 100.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aether-backlight-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let device = dir.join("intel_backlight");
        std::fs::create_dir_all(&device).unwrap();
        std::fs::write(device.join("max_brightness"), "1000\n").unwrap();
        std::fs::write(device.join("brightness"), "800\n").unwrap();
        dir
    }

    // One test function: `AETHER_SHELL_BACKLIGHT_ROOT` is process-wide, so two
    // tests setting it would race wherever they run in parallel.
    #[test]
    fn read_write_and_the_missing_node() {
        let root = fake_root("rw");
        std::env::set_var(ROOT_OVERRIDE, &root);
        assert_eq!(read(), Some(0.8));
        let written = write(0.4).expect("write");
        assert!((written - 0.4).abs() < 0.01, "the kernel value comes back: {written}");
        assert_eq!(read(), Some(0.4));
        let device = find().expect("device");
        assert_eq!(device.device, "intel_backlight");
        assert!(marker_line(written, Some(&device)).contains("raw=400/1000"));
        // 0 % is clamped to one step, never a black panel with no way back.
        let written = write(0.0).expect("write");
        assert!(written > 0.0);

        // A panel with no sysfs node is reported, not invented.
        let missing = std::env::temp_dir().join(format!("aether-backlight-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        std::fs::create_dir_all(&missing).unwrap();
        std::env::set_var(ROOT_OVERRIDE, &missing);
        assert_eq!(find(), None);
        assert_eq!(read(), None);
        assert!(write(0.5).unwrap_err().contains("no backlight"));
        assert!(marker_line(0.5, None).contains("result=no-backlight"));

        std::env::remove_var(ROOT_OVERRIDE);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(missing);
    }
}
