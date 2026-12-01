//! Wi-Fi and Bluetooth for the control centre (2026-12-01 owner report:
//! "Wifi button does not provide option to select wifi ssid to connect. Same
//! for bt. Those two just gets turned on and off.").
//!
//! The image has **no NetworkManager**: Wi-Fi is `wlan0` driven by `iw` for
//! scanning/association and `wpa_supplicant` for joining, Bluetooth is BlueZ
//! through `bluetoothctl`. Both are best-effort: every function reports what the
//! image actually has instead of pretending, so the panel can say "no
//! supplicant" or "no backend" honestly.
//!
//! Everything that spawns a command is bounded (`run_bounded`): a stalled `iw
//! scan` must never freeze the shell's paint loop, which is also why the join
//! sequence runs detached in its own `sh` script — the panel only reads the
//! outcome back from `iw dev <iface> link` on the next refresh.
//!
//! Test/ops seams (all optional, all read at call time):
//! * `AETHER_SHELL_WIFI_IFACE` — interface name (default: a `wlan*` in
//!   `/sys/class/net`).
//! * `AETHER_SHELL_WIFI_SCAN_FILE` — file with `iw dev <iface> scan` output.
//! * `AETHER_SHELL_WIFI_LINK_FILE` — file with `iw dev <iface> link` output.
//! * `AETHER_SHELL_BT_DEVICES_FILE` — file with `bluetoothctl devices` output.
//! * `AETHER_SHELL_WIFI_BACKEND` — `none`, `wpa_supplicant` or `iwd`, to force
//!   the backend instead of probing `PATH`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Scan timeout: ath10k answers a fresh scan in 1–3 s; anything past this is a
/// driver problem, and the panel says so instead of hanging the click.
pub const SCAN_TIMEOUT: Duration = Duration::from_millis(2500);
/// `bluetoothctl devices` is a local query, not a radio scan.
pub const LIST_TIMEOUT: Duration = Duration::from_millis(2000);
/// `bluetoothctl --timeout N scan on` plus the follow-up listing.
pub const BT_SCAN_TIMEOUT: Duration = Duration::from_millis(6000);

// ------------------------------------------------------------------- Wi-Fi ---

/// One SSID from `iw ... scan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0–100, from the dBm level (`2 * (dBm + 100)`).
    pub signal: u8,
    /// RSN/WPA/WEP/Privacy: the panel asks for a passphrase.
    pub secure: bool,
}

/// Which supplicant the image has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiBackend {
    WpaSupplicant,
    Iwd,
    None,
}

impl WifiBackend {
    pub fn name(self) -> &'static str {
        match self {
            WifiBackend::WpaSupplicant => "wpa_supplicant",
            WifiBackend::Iwd => "iwd",
            WifiBackend::None => "none",
        }
    }

    /// True when the panel can actually join a network.
    pub fn can_connect(self) -> bool {
        self != WifiBackend::None
    }
}

/// Association state, read back from `iw dev <iface> link`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiLink {
    Connected { ssid: String, signal: u8 },
    Disconnected,
    Unknown,
}

/// Everything the Wi-Fi section of the panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiSnapshot {
    pub networks: Vec<WifiNetwork>,
    /// "Connected to X (74%)" / "Disconnected" / "No wireless interface".
    pub state: String,
    /// SSID currently associated, so its row can read as connected.
    pub connected: Option<String>,
    /// Empty when the section is fully backed; otherwise what is missing.
    pub note: String,
    pub backend: WifiBackend,
}

/// `true` when `name` is an executable on `PATH`.
pub fn in_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

/// The supplicant this image has. `PATH` is the only source of truth: a
/// packaged-but-absent binary has to read as "no backend" on the device.
pub fn wifi_backend() -> WifiBackend {
    if let Ok(forced) = std::env::var("AETHER_SHELL_WIFI_BACKEND") {
        return match forced.trim() {
            "none" | "" => WifiBackend::None,
            "iwd" => WifiBackend::Iwd,
            _ => WifiBackend::WpaSupplicant,
        };
    }
    if in_path("wpa_supplicant") {
        WifiBackend::WpaSupplicant
    } else if in_path("iwctl") || in_path("iwd") {
        WifiBackend::Iwd
    } else {
        WifiBackend::None
    }
}

/// The wireless interface: an explicit override first, then a `wlan*` entry in
/// `/sys/class/net` (the `iw dev` order is not stable, sysfs is).
pub fn wifi_interface() -> Option<String> {
    if let Ok(name) = std::env::var("AETHER_SHELL_WIFI_IFACE") {
        if !name.trim().is_empty() {
            return Some(name.trim().to_string());
        }
    }
    let mut fallback = None;
    for entry in std::fs::read_dir("/sys/class/net").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.path().join("wireless").exists() || name.starts_with("wlan") {
            if name.starts_with("wlan") {
                return Some(name);
            }
            fallback = Some(name);
        }
    }
    fallback
}

/// dBm → 0–100. -50 dBm or better is a full bar, -100 dBm is none.
pub fn signal_percent(dbm: f32) -> u8 {
    let percent = (dbm + 100.0) * 2.0;
    percent.clamp(0.0, 100.0).round() as u8
}

/// Parse `iw dev <iface> scan` into one entry per SSID (best signal wins,
/// hidden SSIDs skipped).
pub fn parse_iw_scan(text: &str) -> Vec<WifiNetwork> {
    let mut seen: Vec<WifiNetwork> = Vec::new();
    let mut ssid: Option<String> = None;
    let mut signal: Option<u8> = None;
    let mut secure = false;

    let flush = |ssid: &mut Option<String>,
                     signal: &mut Option<u8>,
                     secure: &mut bool,
                     seen: &mut Vec<WifiNetwork>| {
        if let Some(name) = ssid.take() {
            if !name.is_empty() {
                let network = WifiNetwork {
                    ssid: name,
                    signal: signal.unwrap_or(0),
                    secure: *secure,
                };
                match seen.iter_mut().find(|entry| entry.ssid == network.ssid) {
                    Some(existing) => {
                        if network.signal > existing.signal {
                            *existing = network;
                        }
                    }
                    None => seen.push(network),
                }
            }
        }
        *signal = None;
        *secure = false;
    };

    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("BSS ") {
            flush(&mut ssid, &mut signal, &mut secure, &mut seen);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("SSID:") {
            ssid = Some(rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("signal:") {
            let dbm = rest
                .trim()
                .trim_end_matches("dBm")
                .trim()
                .parse::<f32>()
                .ok();
            signal = dbm.map(signal_percent);
        } else if trimmed.starts_with("RSN:")
            || trimmed.starts_with("WPA:")
            || trimmed.starts_with("WEP:")
            || trimmed.contains("capability: ESS Privacy")
        {
            secure = true;
        }
    }
    flush(&mut ssid, &mut signal, &mut secure, &mut seen);
    // Strongest first, then alphabetical so the order is stable.
    seen.sort_by(|a, b| b.signal.cmp(&a.signal).then_with(|| a.ssid.cmp(&b.ssid)));
    seen
}

/// Parse `iw dev <iface> link`.
pub fn parse_iw_link(text: &str) -> WifiLink {
    if !text.contains("Connected to") {
        return if text.contains("Not connected") {
            WifiLink::Disconnected
        } else {
            WifiLink::Unknown
        };
    }
    let mut ssid = String::new();
    let mut signal = 0;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("SSID:") {
            ssid = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("signal:") {
            if let Ok(dbm) = rest
                .trim()
                .trim_end_matches("dBm")
                .trim()
                .parse::<f32>()
            {
                signal = signal_percent(dbm);
            }
        }
    }
    WifiLink::Connected { ssid, signal }
}

/// Connection line under the network list.
pub fn link_label(link: &WifiLink) -> String {
    match link {
        WifiLink::Connected { ssid, signal } => {
            if ssid.is_empty() {
                format!("Connected · {signal}%")
            } else {
                format!("Connected to {ssid} · {signal}%")
            }
        }
        WifiLink::Disconnected => "Disconnected".to_string(),
        WifiLink::Unknown => "Disconnected".to_string(),
    }
}

fn override_text(variable: &str) -> Option<String> {
    let path = std::env::var_os(variable)?;
    std::fs::read_to_string(PathBuf::from(path)).ok()
}

/// Association state for the panel.
pub fn wifi_link(iface: Option<&str>) -> WifiLink {
    if let Some(text) = override_text("AETHER_SHELL_WIFI_LINK_FILE") {
        return parse_iw_link(&text);
    }
    let Some(iface) = iface else {
        return WifiLink::Unknown;
    };
    match run_bounded(&["iw", "dev", iface, "link"], LIST_TIMEOUT) {
        Ok((stdout, false)) => parse_iw_link(&stdout),
        _ => WifiLink::Unknown,
    }
}

/// List SSIDs. The cached scan (`scan dump`) is instant and is what the panel
/// shows when it opens; only an empty cache pays for a fresh scan.
pub fn scan_wifi(iface: &str) -> Result<Vec<WifiNetwork>, String> {
    if let Some(text) = override_text("AETHER_SHELL_WIFI_SCAN_FILE") {
        return Ok(parse_iw_scan(&text));
    }
    if let Ok((stdout, false)) = run_bounded(&["iw", "dev", iface, "scan", "dump"], LIST_TIMEOUT) {
        let cached = parse_iw_scan(&stdout);
        if !cached.is_empty() {
            return Ok(cached);
        }
    }
    // Bring the radio up first: a scan on a downed interface fails with
    // "Network is down" (the on-device test script does the same).
    let _ = run_bounded(&["ip", "link", "set", iface, "up"], LIST_TIMEOUT);
    match run_bounded(&["iw", "dev", iface, "scan"], SCAN_TIMEOUT)? {
        (stdout, false) => Ok(parse_iw_scan(&stdout)),
        (stdout, true) => {
            let partial = parse_iw_scan(&stdout);
            if partial.is_empty() {
                Err("scan timed out".to_string())
            } else {
                Ok(partial)
            }
        }
    }
}

/// Bring the wireless interface up or down (`ip link`).
///
/// The image has no NetworkManager, so `nmcli radio wifi on` cannot enable the
/// radio; `ip link set <iface> up` is what actually does it before a scan.
pub fn set_radio(on: bool) -> Result<String, String> {
    let iface = wifi_interface().ok_or_else(|| "no wireless interface".to_string())?;
    run_bounded(
        &["ip", "link", "set", &iface, if on { "up" } else { "down" }],
        LIST_TIMEOUT,
    )?;
    Ok(iface)
}

/// Everything the control centre needs for the Wi-Fi section.
pub fn wifi_snapshot() -> WifiSnapshot {
    let backend = wifi_backend();
    let iface = wifi_interface();
    let link = wifi_link(iface.as_deref());
    let state = match &iface {
        None => "No wireless interface".to_string(),
        Some(_) => link_label(&link),
    };
    let connected = match &link {
        WifiLink::Connected { ssid, .. } if !ssid.is_empty() => Some(ssid.clone()),
        _ => None,
    };
    let (networks, scan_note) = match iface.as_deref() {
        None => (Vec::new(), String::new()),
        Some(iface) => match scan_wifi(iface) {
            Ok(networks) => (networks, String::new()),
            Err(error) => (Vec::new(), format!("Scan failed: {error}")),
        },
    };
    let note = if !backend.can_connect() {
        "No Wi-Fi supplicant on this image: networks can be listed but not joined."
            .to_string()
    } else if !scan_note.is_empty() {
        scan_note
    } else if networks.is_empty() && iface.is_some() {
        "No networks in range.".to_string()
    } else {
        String::new()
    };
    WifiSnapshot {
        networks,
        state,
        connected,
        note,
        backend,
    }
}

// -------------------------------------------------------------- Wi-Fi join ---

/// Escape a value for a quoted `wpa_supplicant` string.
pub fn wpa_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The `wpa_supplicant` configuration for one network.
pub fn wpa_conf(ssid: &str, psk: &str) -> String {
    let mut out = String::from("ctrl_interface=/run/wpa_supplicant\n");
    out.push_str(&format!(
        "# AetherOS control-centre network (rewritten on every join)\n\
         network={{\n    ssid=\"{}\"\n",
        wpa_escape(ssid)
    ));
    if psk.trim().is_empty() {
        out.push_str("    key_mgmt=NONE\n");
    } else {
        out.push_str(&format!("    psk=\"{}\"\n", wpa_escape(psk)));
    }
    out.push_str("}\n");
    out
}

/// Single-quote a value for `sh`.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The detached join sequence: stop a stale supplicant, start this one, wait
/// for the association, then ask `udhcpc` for a lease. It runs off the paint
/// thread and writes everything to `log`; the passphrase never appears here
/// (it lives in the 0600 config file).
pub fn connect_script(iface: &str, conf: &Path, log: &Path) -> String {
    let iface_raw = iface;
    let iface = sh_quote(iface);
    let conf = sh_quote(&conf.to_string_lossy());
    let log = sh_quote(&log.to_string_lossy());
    format!(
        "exec >>{log} 2>&1\n\
         echo \"AETHER_SHELL_NET_CONNECT: start iface={iface_raw}\"\n\
         for pid in $(pidof wpa_supplicant 2>/dev/null); do kill \"$pid\" 2>/dev/null; done\n\
         sleep 1\n\
         if wpa_supplicant -B -i {iface} -c {conf} -D nl80211; then :; else \
         wpa_supplicant -B -i {iface} -c {conf} -D wext; fi\n\
         i=0\n\
         while [ \"$i\" -lt 20 ]; do\n\
         \x20 if iw dev {iface} link 2>/dev/null | grep -q 'Connected to'; then break; fi\n\
         \x20 i=$((i + 1))\n\
         \x20 sleep 1\n\
         done\n\
         if command -v udhcpc >/dev/null 2>&1; then udhcpc -i {iface} -t 8 -T 3 -q -n; fi\n\
         echo \"AETHER_SHELL_NET_CONNECT: done i=$i\"\n"
    )
}

/// Join a network. Returns the backend that took the job, or the reason the
/// image cannot join at all.
pub fn connect(workdir: &Path, ssid: &str, psk: &str) -> Result<WifiBackend, String> {
    let backend = wifi_backend();
    if backend == WifiBackend::None {
        return Err("no Wi-Fi supplicant on this image".to_string());
    }
    let iface = wifi_interface().ok_or_else(|| "no wireless interface".to_string())?;
    let conf = workdir.join("wifi.conf");
    let log = workdir.join("wifi.log");
    let _ = std::fs::create_dir_all(workdir);
    std::fs::write(&conf, wpa_conf(ssid, psk))
        .map_err(|error| format!("{}: {error}", conf.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o600));
    }
    match backend {
        WifiBackend::WpaSupplicant => {
            let script = connect_script(&iface, &conf, &log);
            Command::new("sh")
                .arg("-c")
                .arg(script)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| format!("sh: {error}"))?;
        }
        WifiBackend::Iwd => {
            // `iwctl` asks for the passphrase on stdin; keeping it out of argv
            // keeps it out of `ps` and out of the journal.
            let mut child = Command::new("iwctl")
                .args(["station", &iface, "connect", ssid])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|error| format!("iwctl: {error}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let line = format!("{psk}\n");
                std::thread::spawn(move || {
                    let _ = stdin.write_all(line.as_bytes());
                    let _ = stdin.flush();
                });
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        WifiBackend::None => unreachable!("handled above"),
    }
    Ok(backend)
}

// --------------------------------------------------------------- Bluetooth ---

/// One device from `bluetoothctl devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDevice {
    /// `AA:BB:CC:DD:EE:FF`.
    pub mac: String,
    pub name: String,
}

/// Everything the Bluetooth section of the panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtSnapshot {
    pub devices: Vec<BtDevice>,
    /// Empty when the backend is there; otherwise why the list is empty.
    pub note: String,
    pub available: bool,
}

/// True when BlueZ's `bluetoothctl` is on this image.
pub fn bluetooth_backend() -> bool {
    in_path("bluetoothctl")
}

/// Parse `bluetoothctl devices`: `Device AA:BB:CC:DD:EE:FF Name`.
pub fn parse_bluetoothctl_devices(text: &str) -> Vec<BtDevice> {
    let mut devices: Vec<BtDevice> = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        let Some(rest) = trimmed.strip_prefix("Device ") else {
            continue;
        };
        let mut parts = rest.splitn(2, ' ');
        let Some(mac) = parts.next() else { continue };
        let name = parts.next().unwrap_or("").trim();
        if !mac.contains(':') {
            continue;
        }
        let name = if name.is_empty() {
            mac.to_string()
        } else {
            name.to_string()
        };
        if !devices.iter().any(|device| device.mac == mac) {
            devices.push(BtDevice {
                mac: mac.to_string(),
                name,
            });
        }
    }
    devices
}

/// Known devices from `bluetoothctl devices`.
pub fn bluetooth_devices() -> Result<Vec<BtDevice>, String> {
    if let Some(text) = override_text("AETHER_SHELL_BT_DEVICES_FILE") {
        return Ok(parse_bluetoothctl_devices(&text));
    }
    if !bluetooth_backend() {
        return Err("bluetoothctl is not installed".to_string());
    }
    match run_bounded(&["bluetoothctl", "devices"], LIST_TIMEOUT)? {
        (stdout, _) => Ok(parse_bluetoothctl_devices(&stdout)),
    }
}

/// Discover nearby devices (`bluetoothctl --timeout 4 scan on`), then list.
pub fn scan_bluetooth() -> Result<(), String> {
    if !bluetooth_backend() {
        return Err("bluetoothctl is not installed".to_string());
    }
    run_bounded(&["bluetoothctl", "--timeout", "4", "scan", "on"], BT_SCAN_TIMEOUT)?;
    Ok(())
}

/// Pair with a device.
pub fn pair_device(mac: &str) -> Result<(), String> {
    if !bluetooth_backend() {
        return Err("bluetoothctl is not installed".to_string());
    }
    match run_bounded(&["bluetoothctl", "pair", mac], Duration::from_millis(4000))? {
        (stdout, false) => {
            if stdout.contains("Failed") || stdout.contains("not available") {
                Err(stdout.trim().to_string())
            } else {
                Ok(())
            }
        }
        (_, true) => Err("pair timed out".to_string()),
    }
}

/// Everything the control centre needs for the Bluetooth section.
pub fn bluetooth_snapshot() -> BtSnapshot {
    let available = bluetooth_backend() || std::env::var_os("AETHER_SHELL_BT_DEVICES_FILE").is_some();
    if !available {
        return BtSnapshot {
            devices: Vec::new(),
            note: "No Bluetooth backend on this image: bluetoothctl is not installed.".to_string(),
            available,
        };
    }
    match bluetooth_devices() {
        Ok(devices) => BtSnapshot {
            note: if devices.is_empty() {
                "No devices yet: Scan looks for nearby devices.".to_string()
            } else {
                String::new()
            },
            devices,
            available,
        },
        Err(error) => BtSnapshot {
            devices: Vec::new(),
            note: error,
            available,
        },
    }
}

// ------------------------------------------------------------- bounded exec ---

/// Run a command with a hard timeout. Returns `(stdout, timed_out)`: a timed-out
/// call is killed, so a `iw scan` stuck on a dead radio cannot freeze the shell.
pub fn run_bounded(argv: &[&str], timeout: Duration) -> Result<(String, bool), String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("empty command".to_string());
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    // Drain stdout on its own thread: a full pipe buffer would deadlock the
    // wait below on a chatty scan.
    let mut pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buffer = String::new();
        if let Some(pipe) = pipe.as_mut() {
            let mut bytes = Vec::new();
            if pipe.read_to_end(&mut bytes).is_ok() {
                buffer = String::from_utf8_lossy(&bytes).to_string();
            }
        }
        buffer
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    timed_out = true;
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                return Err(format!("{program}: {error}"));
            }
        }
    }
    let stdout = reader.join().unwrap_or_default();
    Ok((stdout, timed_out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCAN: &str = "\
BSS 04:a1:51:12:34:56 (on wlan0)
\tlast seen: 120.4s ago
\tfreq: 5180
\tsignal: -52.00 dBm
\tSSID: Home-5G
\tRSN:\t * Version: 1
\t\t * Group cipher: CCMP
BSS 04:a1:51:12:34:57 (on wlan0)
\tsignal: -71.00 dBm
\tSSID: Home-5G
\tRSN:\t * Version: 1
BSS 04:a1:51:12:34:58 (on wlan0)
\tsignal: -88.00 dBm
\tSSID: Cafe Guest
\tcapability: ESS Privacy ShortSlotTime (0x0411)
BSS 04:a1:51:12:34:59 (on wlan0)
\tsignal: -40.00 dBm
\tSSID: Open Lobby
\tcapability: ESS ShortSlotTime (0x0401)
";

    #[test]
    fn scan_parsing_keeps_the_best_bss_per_ssid() {
        let networks = parse_iw_scan(SCAN);
        assert_eq!(networks.len(), 3);
        assert_eq!(
            networks.iter().map(|n| n.ssid.as_str()).collect::<Vec<_>>(),
            ["Open Lobby", "Home-5G", "Cafe Guest"],
            "strongest first"
        );
        let home = networks.iter().find(|n| n.ssid == "Home-5G").unwrap();
        assert_eq!(home.signal, 96, "-52 dBm is 96 %");
        assert!(home.secure, "RSN is a secured network");
        assert!(
            networks
                .iter()
                .find(|n| n.ssid == "Cafe Guest")
                .unwrap()
                .secure,
            "the Privacy capability is secured too"
        );
        assert!(
            !networks
                .iter()
                .find(|n| n.ssid == "Open Lobby")
                .unwrap()
                .secure,
            "an open network asks for no passphrase"
        );
    }

    #[test]
    fn signal_percent_maps_the_dbm_range() {
        assert_eq!(signal_percent(-30.0), 100);
        assert_eq!(signal_percent(-50.0), 100);
        assert_eq!(signal_percent(-75.0), 50);
        assert_eq!(signal_percent(-100.0), 0);
    }

    #[test]
    fn link_parsing_reads_connected_and_disconnected() {
        let connected = parse_iw_link(
            "Connected to 04:a1:51:12:34:56 (on wlan0)\n\tSSID: Home-5G\n\tsignal: -52 dBm\n",
        );
        assert_eq!(
            connected,
            WifiLink::Connected {
                ssid: "Home-5G".to_string(),
                signal: 96
            }
        );
        assert_eq!(link_label(&connected), "Connected to Home-5G · 96%");
        let down = parse_iw_link("Not connected.\n");
        assert_eq!(down, WifiLink::Disconnected);
        assert_eq!(link_label(&down), "Disconnected");
        assert_eq!(parse_iw_link(""), WifiLink::Unknown);
    }

    #[test]
    fn the_config_quotes_the_passphrase() {
        let conf = wpa_conf("Home \"5G\"", "pa\\ss");
        assert!(conf.contains("ssid=\"Home \\\"5G\\\"\""));
        assert!(conf.contains("psk=\"pa\\\\ss\""));
        assert!(conf.contains("ctrl_interface=/run/wpa_supplicant"));
        assert!(wpa_conf("Open", "").contains("key_mgmt=NONE"));
    }

    #[test]
    fn the_connect_script_keeps_the_passphrase_out() {
        let script = connect_script("wlan0", Path::new("/var/lib/aether/wifi.conf"), Path::new("/var/lib/aether/wifi.log"));
        assert!(script.contains("wpa_supplicant -B -i 'wlan0' -c '/var/lib/aether/wifi.conf'"));
        assert!(script.contains("udhcpc"));
        assert!(!script.contains("psk"), "no passphrase in the script: {script}");
    }

    #[test]
    fn bluetoothctl_devices_parse() {
        let devices = parse_bluetoothctl_devices(
            "Device 00:11:22:33:44:55 WH-1000XM4\nDevice AA:BB:CC:DD:EE:FF\nNot a device\n",
        );
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "WH-1000XM4");
        assert_eq!(devices[1].name, "AA:BB:CC:DD:EE:FF", "a nameless device shows its address");
    }
}
