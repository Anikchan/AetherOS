//! What "accurate" means for the Activity Manager numbers (F13 TM-01, D10).
//!
//! The Processes tab promises accurate resource utilisation, so every number
//! states where it comes from and how it is computed. This module owns the one
//! definition of that: the CPU formula (ticks / `CLK_TCK` / window), the memory
//! sources (VmRSS, Pss, meminfo, cgroup) and the footer sentence the window,
//! the text export and the `--json` payload all print. `--accuracy-contract`
//! publishes the same text as JSON so the shell binds to it instead of
//! hard-coding a caption.
//!
//! Convention, stated once: a process that keeps one core busy reads 100 %, so
//! 200 % means two full cores. It is the share of *one* core, not of the
//! machine, which is why the sum of the column can exceed 100 %.

use serde::{Deserialize, Serialize};

/// The window the one-shot paths (`--once`, `--json`, `--export`) measure over.
pub const SAMPLE_WINDOW_SECS: f64 = 1.0;

/// The stated convention, used verbatim in the UI footer and the contract.
pub const CPU_CONVENTION: &str =
    "share of one core: one busy core reads 100 %, two cores 200 %";

/// `sysconf(_SC_CLK_TCK)`, the ticks per second `/proc/<pid>/stat` counts in.
pub fn clock_ticks_per_second() -> u32 {
    #[cfg(unix)]
    unsafe {
        let value = libc::sysconf(libc::_SC_CLK_TCK);
        if value > 0 {
            return value as u32;
        }
    }
    100
}

/// The CPU formula and the values it is applied with.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CpuFormula {
    /// `CLK_TCK`: the kernel's tick rate for `utime`/`stime`.
    pub clock_ticks_per_second: u32,
    /// Seconds the counters were measured over.
    pub window_secs: f64,
}

impl Default for CpuFormula {
    fn default() -> Self {
        Self {
            clock_ticks_per_second: clock_ticks_per_second(),
            window_secs: SAMPLE_WINDOW_SECS,
        }
    }
}

impl CpuFormula {
    pub fn current() -> Self {
        Self::default()
    }

    /// `delta_ticks / CLK_TCK / window × 100`, clamped at zero.
    ///
    /// `delta_ticks` is `(utime + stime)` now minus the previous sample, both
    /// read from `/proc/<pid>/stat` fields 14 and 15. A window of zero (the
    /// first sample after start) has no measurement and reports 0.
    pub fn percent(&self, delta_ticks: u64, window_secs: f64) -> f32 {
        if window_secs <= 0.0 || self.clock_ticks_per_second == 0 {
            return 0.0;
        }
        (delta_ticks as f64 / f64::from(self.clock_ticks_per_second) / window_secs * 100.0) as f32
    }

    /// The literal formula, with the tick rate and window filled in.
    pub fn expression(&self) -> String {
        format!(
            "cpu% = \u{0394}(utime+stime) \u{00f7} {} Hz \u{00f7} {:.1} s \u{00d7} 100",
            self.clock_ticks_per_second, self.window_secs
        )
    }
}

/// The footer sentence: the formula plus the memory sources, so the window is
/// honest about what "accurate" means without a separate help page.
pub fn footer_note(formula: &CpuFormula) -> String {
    format!(
        "{} \u{00b7} {} \u{00b7} Mem = RSS + PSS (smaps_rollup) \u{00b7} window {:.1} s",
        formula.expression(),
        CPU_CONVENTION,
        formula.window_secs
    )
}

/// Machine-readable binding for the Processes tab accuracy caption
/// (`aether-taskmanager --accuracy-contract`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccuracyContract {
    pub sample_window_secs: f64,
    pub clock_ticks_per_second: u32,
    pub cpu_formula: String,
    pub cpu_convention: String,
    pub cpu_source: String,
    pub system_cpu_source: String,
    pub memory_process: String,
    pub memory_system: String,
    pub memory_cgroup: String,
    pub frozen_source: String,
    pub process_columns: Vec<String>,
    pub sort_keys: Vec<String>,
    pub limits: Vec<String>,
}

impl AccuracyContract {
    /// The shipped contract, with this host's `CLK_TCK`.
    pub fn published() -> Self {
        let formula = CpuFormula::current();
        Self {
            sample_window_secs: SAMPLE_WINDOW_SECS,
            clock_ticks_per_second: formula.clock_ticks_per_second,
            cpu_formula: formula.expression(),
            cpu_convention: CPU_CONVENTION.into(),
            cpu_source:
                "/proc/<pid>/stat fields 14 and 15 (utime, stime), delta between two samples"
                    .into(),
            system_cpu_source:
                "/proc/stat cpu line: busy = total \u{2212} (idle + iowait) over the same window"
                    .into(),
            memory_process:
                "VmRSS from /proc/<pid>/status; Pss from /proc/<pid>/smaps_rollup, falling back to VmRSS when smaps_rollup is missing or unreadable"
                    .into(),
            memory_system: "/proc/meminfo MemTotal and MemAvailable".into(),
            memory_cgroup:
                "/sys/fs/cgroup/memory.current and memory.max (the file reads \"max\" when there is no limit)"
                    .into(),
            frozen_source:
                "/sys/fs/cgroup/<cgroup>/cgroup.freeze for the process's own cgroup (\"1\" = frozen)".into(),
            process_columns: [
                "pid",
                "name",
                "cpu_percent",
                "memory_rss_bytes",
                "memory_pss_bytes",
                "memory_bytes",
                "state",
                "cgroup",
                "cgroup_frozen",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            sort_keys: ["cpu", "memory"].into_iter().map(str::to_string).collect(),
            limits: [
                "the first sample after start has no window and reports 0 %",
                "a process in a frozen cgroup keeps its last counters; its CPU share reads 0 %",
                "Pss needs root to be exact for every process a user does not own; the row then falls back to VmRSS and says so",
                "the reference-tool comparison (G-TM2) and measured overhead (G-TM1) need the Dell",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_busy_core_reads_one_hundred_percent() {
        let formula = CpuFormula {
            clock_ticks_per_second: 100,
            window_secs: 1.0,
        };
        // 100 ticks in 100 Hz = 1.0 s of CPU time inside a 1.0 s window.
        assert!((formula.percent(100, 1.0) - 100.0).abs() < 1e-4);
        // Two cores fully busy.
        assert!((formula.percent(200, 1.0) - 200.0).abs() < 1e-4);
        // A quarter of a core.
        assert!((formula.percent(25, 1.0) - 25.0).abs() < 1e-4);
        // Half a second of work inside a 2 s window is 25 % of one core.
        assert!((formula.percent(50, 2.0) - 25.0).abs() < 1e-4);
        // No window, no measurement.
        assert_eq!(formula.percent(500, 0.0), 0.0);
    }

    #[test]
    fn the_formula_states_the_tick_rate_and_the_window() {
        let formula = CpuFormula {
            clock_ticks_per_second: 250,
            window_secs: 1.0,
        };
        let expression = formula.expression();
        assert!(expression.contains("250 Hz"), "{expression}");
        assert!(expression.contains("1.0 s"), "{expression}");
        let note = footer_note(&formula);
        assert!(note.contains(CPU_CONVENTION), "{note}");
        assert!(note.contains("smaps_rollup"), "{note}");
    }

    #[test]
    fn the_contract_names_every_source_and_every_column() {
        let contract = AccuracyContract::published();
        assert_eq!(contract.sample_window_secs, SAMPLE_WINDOW_SECS);
        assert!(contract.clock_ticks_per_second > 0);
        assert!(contract.cpu_formula.contains("utime+stime"));
        for column in [
            "pid",
            "name",
            "cpu_percent",
            "memory_rss_bytes",
            "memory_pss_bytes",
            "state",
            "cgroup",
            "cgroup_frozen",
        ] {
            assert!(
                contract.process_columns.iter().any(|c| c == column),
                "contract lists {column}"
            );
        }
        assert_eq!(contract.sort_keys, vec!["cpu", "memory"]);
        assert!(contract.frozen_source.contains("cgroup.freeze"));
        assert!(contract.memory_cgroup.contains("memory.current"));
        assert!(!contract.limits.is_empty());
        // Round-trips through the JSON the shell reads.
        let json = serde_json::to_string(&contract).unwrap();
        assert_eq!(
            serde_json::from_str::<AccuracyContract>(&json).unwrap(),
            contract
        );
    }
}
