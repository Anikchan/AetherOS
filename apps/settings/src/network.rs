//! Network page data: interfaces from `/sys/class/net` and the IPv4 addresses
//! `ip -4 addr show` reports.
//!
//! Wi-Fi joining is owned by the control centre; this page only reports what
//! the kernel currently has.

use std::process::Command;

/// One interface row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Interface {
    pub name: String,
    pub state: String,
    /// `addr/prefix`, or `—` when the interface has no IPv4 address.
    pub ipv4: String,
}

/// `(interface, addr/prefix)` pairs from `ip -4 addr show` output.
///
/// The header line of an interface is `<index>: <name>: <flags>`; its addresses
/// follow as `    inet <addr/prefix> ...`.
pub fn parse_ip_addrs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        let head = line.trim_start();
        if let Some((index, rest)) = head.split_once(':') {
            if !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()) {
                current = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches(':')
                    .to_string();
                continue;
            }
        }
        let Some(rest) = head.trim().strip_prefix("inet ") else {
            continue;
        };
        if current.is_empty() {
            continue;
        }
        if let Some(address) = rest.split_whitespace().next() {
            pairs.push((current.clone(), address.to_string()));
        }
    }
    pairs
}

/// Read the live interface list, sorted by name.
pub fn collect() -> Vec<Interface> {
    let output = Command::new("ip").args(["-4", "addr", "show"]).output();
    let table = output
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let addresses = parse_ip_addrs(&table);

    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();

    names
        .into_iter()
        .map(|name| {
            let state = std::fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
                .map(|text| text.trim().to_string())
                .ok()
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            let ipv4 = addresses
                .iter()
                .find(|(iface, _)| *iface == name)
                .map(|(_, address)| address.clone())
                .unwrap_or_else(|| "—".to_string());
            Interface { name, state, ipv4 }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP_ADDR: &str = "\
1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN group default qlen 1000
    inet 127.0.0.1/8 scope host lo
       valid_lft forever preferred_lft forever
2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP group default qlen 1000
    inet 192.168.68.150/24 brd 192.168.68.255 scope global dynamic eth0
       valid_lft 86390sec preferred_lft 86390sec
3: wlan0: <BROADCAST,MULTICAST> mtu 1500 qdisc noop state DOWN group default qlen 1000
";

    #[test]
    fn pairs_each_inet_line_with_its_interface() {
        let pairs = parse_ip_addrs(IP_ADDR);
        assert_eq!(
            pairs,
            vec![
                ("lo".to_string(), "127.0.0.1/8".to_string()),
                ("eth0".to_string(), "192.168.68.150/24".to_string()),
            ]
        );
    }

    #[test]
    fn ignores_inet6_valid_lft_and_empty_output() {
        let text = "2: eth0: <UP>\n    inet6 fe80::1/64 scope link\n    inet 10.0.0.2/8 scope global eth0\n";
        assert_eq!(
            parse_ip_addrs(text),
            vec![("eth0".to_string(), "10.0.0.2/8".to_string())]
        );
        assert!(parse_ip_addrs("").is_empty());
        assert!(parse_ip_addrs("    inet 10.0.0.2/8 scope global eth0\n").is_empty());
    }
}
