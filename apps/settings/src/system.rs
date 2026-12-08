//! System page data: hostname, OS release, kernel, uptime, storage, memory.
//!
//! Every value is read from the running machine with the plainest available
//! source (`/etc/os-release`, `/proc`, `uname`, `df`). When a source is missing
//! the page says so instead of inventing a value.

use std::process::Command;

/// One System page snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemInfo {
    pub hostname: String,
    pub os_version: String,
    pub kernel: String,
    pub uptime: String,
    pub storage: String,
    pub memory: String,
}

impl SystemInfo {
    /// The state the `--render` screenshot shows (the device values).
    pub fn demo() -> SystemInfo {
        SystemInfo {
            hostname: "kuttu".to_string(),
            os_version: "Kuttu-OS 0.1.0 (2026.12)".to_string(),
            kernel: "6.12.9-kuttu".to_string(),
            uptime: "up 2 days, 4 h 12 min".to_string(),
            storage: "14.8 GiB used of 57.3 GiB".to_string(),
            memory: "2.4 GiB of 7.7 GiB in use".to_string(),
        }
    }
}

/// `/etc/os-release` as key/value pairs, in file order.
pub fn parse_os_release(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        pairs.push((key.to_string(), unquote(value.trim())));
    }
    pairs
}

/// One `os-release` value, for example `PRETTY_NAME`.
pub fn os_release_value(text: &str, key: &str) -> Option<String> {
    parse_os_release(text)
        .into_iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn unquote(value: &str) -> String {
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        return inner.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return inner.to_string();
    }
    value.to_string()
}

/// `up 2 days, 4 h 12 min` from `/proc/uptime` seconds.
pub fn format_uptime(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let minutes = (total % 3_600) / 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days} day{}", if days == 1 { "" } else { "s" }));
    }
    if hours > 0 {
        parts.push(format!("{hours} h"));
    }
    if minutes > 0 && days == 0 {
        parts.push(format!("{minutes} min"));
    }
    if parts.is_empty() {
        parts.push("less than a minute".to_string());
    }
    format!("up {}", parts.join(", "))
}

/// `MemTotal` and `MemAvailable` in kB from `/proc/meminfo`.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("MemTotal:") => total = fields.next().and_then(|value| value.parse().ok()),
            Some("MemAvailable:") => available = fields.next().and_then(|value| value.parse().ok()),
            _ => {}
        }
    }
    total.zip(available)
}

/// KiB to a one-decimal GiB label.
pub fn format_kib(kib: u64) -> String {
    format!("{:.1} GiB", kib as f64 / 1024.0 / 1024.0)
}

/// Used and total KiB from the last line of `df -k /` output.
pub fn parse_df(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 3 {
        return None;
    }
    let total = fields[1].parse::<u64>().ok()?;
    let used = fields[2].parse::<u64>().ok()?;
    Some((used, total))
}

/// Read the live System page.
pub fn collect() -> SystemInfo {
    SystemInfo {
        hostname: hostname(),
        os_version: os_version(),
        kernel: kernel(),
        uptime: uptime(),
        storage: storage(),
        memory: memory(),
    }
}

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn hostname() -> String {
    read_trimmed("/etc/hostname")
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .filter(|name| !name.is_empty())
        })
        .or_else(|| {
            Command::new("hostname")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn os_version() -> String {
    for path in ["/etc/os-release", "/usr/lib/os-release"] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if let Some(pretty) = os_release_value(&text, "PRETTY_NAME") {
            return pretty;
        }
        if let Some(name) = os_release_value(&text, "NAME") {
            return name;
        }
    }
    "unavailable (no /etc/os-release)".to_string()
}

fn kernel() -> String {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|release| !release.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn uptime() -> String {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| {
            text.split_whitespace()
                .next()
                .and_then(|value| value.parse::<f64>().ok())
        })
        .map(format_uptime)
        .unwrap_or_else(|| "unavailable (no /proc/uptime)".to_string())
}

fn storage() -> String {
    let output = Command::new("df").arg("-k").arg("/").output();
    output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| parse_df(&String::from_utf8_lossy(&output.stdout)))
        .map(|(used, total)| format!("{} used of {}", format_kib(used), format_kib(total)))
        .unwrap_or_else(|| "unavailable (df failed)".to_string())
}

fn memory() -> String {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| parse_meminfo(&text))
        .map(|(total, available)| {
            format!(
                "{} of {} in use",
                format_kib(total.saturating_sub(available)),
                format_kib(total)
            )
        })
        .unwrap_or_else(|| "unavailable (no /proc/meminfo)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OS_RELEASE: &str = r#"# Kuttu-OS
NAME="Kuttu-OS"
VERSION="0.1.0 (2026.12)"
PRETTY_NAME="Kuttu-OS 0.1.0 (2026.12)"
ID=kuttuos
EMPTY=
"#;

    #[test]
    fn parses_quoted_os_release_values() {
        assert_eq!(
            os_release_value(OS_RELEASE, "PRETTY_NAME").as_deref(),
            Some("Kuttu-OS 0.1.0 (2026.12)")
        );
        assert_eq!(
            os_release_value(OS_RELEASE, "ID").as_deref(),
            Some("kuttuos")
        );
        assert_eq!(os_release_value(OS_RELEASE, "EMPTY").as_deref(), Some(""));
        assert_eq!(os_release_value(OS_RELEASE, "VERSION_ID"), None);
        // The comment line is not a key.
        let pairs = parse_os_release(OS_RELEASE);
        assert_eq!(pairs.len(), 5);
    }

    #[test]
    fn formats_uptime_in_days_hours_minutes() {
        assert_eq!(format_uptime(0.0), "up less than a minute");
        assert_eq!(format_uptime(59.9), "up less than a minute");
        assert_eq!(format_uptime(90.0), "up 1 min");
        assert_eq!(format_uptime(3_900.0), "up 1 h, 5 min");
        assert_eq!(format_uptime(90_000.0), "up 1 day, 1 h");
        assert_eq!(format_uptime(180_000.0), "up 2 days, 2 h");
    }

    #[test]
    fn parses_meminfo_and_formats_gib() {
        let text = "MemTotal:       16316304 kB\nMemFree:  100 kB\nMemAvailable:    8123456 kB\n";
        let (total, available) = parse_meminfo(text).expect("both fields");
        assert_eq!(total, 16_316_304);
        assert_eq!(available, 8_123_456);
        assert_eq!(format_kib(total), "15.6 GiB");
        assert_eq!(parse_meminfo("MemFree: 1 kB\n"), None);
    }

    #[test]
    fn parses_the_last_df_line() {
        let text = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n\
                    /dev/sda2         60000000  15550000  41400000      28% /\n";
        let (used, total) = parse_df(text).expect("df row");
        assert_eq!(used, 15_550_000);
        assert_eq!(total, 60_000_000);
        assert_eq!(parse_df(""), None);
        assert_eq!(parse_df("garbage"), None);
    }
}
