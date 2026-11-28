//! `aether-power-report` — Pack F text battery report (F14 BAT-10).
//!
//! Usage: aether-power-report [--state PATH] [--days N | --from EPOCH --to EPOCH]
//!                             [--json]

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aether_powerd::analytics::BatteryAnalytics;
use aether_powerd::report::{render, ReportPeriod};

fn default_state() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/var/lib"))
        .join("aether/powerd/battery-history.json")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn usage() -> ! {
    eprintln!(
        "usage: aether-power-report [--state PATH] [--days N | --from EPOCH [--to EPOCH]] [--json]\n\
         \n\
         --days N      report the last N days (default: all retained history)\n\
         --from EPOCH  start of the period (Unix seconds); --to defaults to now\n\
         --to EPOCH    end of the period (Unix seconds)\n\
         --json        dump the raw analytics store instead of the text report"
    );
    std::process::exit(2);
}

fn main() {
    let mut path = default_state();
    let mut json = false;
    let mut days: Option<u64> = None;
    let mut from: Option<u64> = None;
    let mut to: Option<u64> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--state" => {
                path = PathBuf::from(args.next().unwrap_or_else(|| usage()));
            }
            "--json" => json = true,
            "--days" => {
                let value = args.next().unwrap_or_else(|| usage());
                days = Some(value.parse().unwrap_or_else(|_| {
                    eprintln!("--days needs a whole number of days");
                    std::process::exit(2);
                }));
            }
            "--from" => {
                let value = args.next().unwrap_or_else(|| usage());
                from = Some(value.parse().unwrap_or_else(|_| {
                    eprintln!("--from needs Unix seconds");
                    std::process::exit(2);
                }));
            }
            "--to" => {
                let value = args.next().unwrap_or_else(|| usage());
                to = Some(value.parse().unwrap_or_else(|_| {
                    eprintln!("--to needs Unix seconds");
                    std::process::exit(2);
                }));
            }
            "-h" | "--help" => {
                println!(
                    "usage: aether-power-report [--state PATH] [--days N | --from EPOCH [--to EPOCH]] [--json]"
                );
                return;
            }
            other => {
                eprintln!("unknown argument: {other}");
                usage();
            }
        }
    }

    if days.is_some() && from.is_some() {
        eprintln!("--days and --from are mutually exclusive");
        std::process::exit(2);
    }

    let analytics = match BatteryAnalytics::load(&path) {
        Ok(analytics) => analytics,
        Err(error) => {
            eprintln!("no battery history at {}: {error}", path.display());
            eprintln!("Run aether-powerd first; missing history is reported, not invented.");
            std::process::exit(1);
        }
    };

    let now = now();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&analytics).unwrap_or_else(|_| "{}".into())
        );
        return;
    }

    let period = match (days, from, to) {
        (Some(days), _, _) => ReportPeriod::last_days(now, days),
        (_, Some(from), end) => ReportPeriod::new(from, end.unwrap_or(now)),
        (_, None, Some(end)) => ReportPeriod::new(0, end),
        (None, None, None) => ReportPeriod::all(now),
    };
    print!("{}", render(&analytics, period, now));
}
