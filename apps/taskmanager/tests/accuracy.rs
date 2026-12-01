//! Accuracy acceptance for the Processes tab (F13 TM-01, D10).
//!
//! The owner asked for "accurate resource utilization details", so the numbers
//! are measured against a synthetic child instead of being asserted against
//! themselves:
//!
//!   * a busy-loop child that spins one core must read 100 % ± 10 points,
//!   * the memory column must agree with the child's own VmRSS within 5 %.
//!
//! The live cases need `/proc` (Linux). On a host without it they print a skip
//! line — the same wording as the other host-gated suites, so a silent skip can
//! never pass for a measurement — and the fixture tests in `collect` still pin
//! the parsing. The Ubuntu CI runner and the Dell run the live assertions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use aether_taskmanager::collect::{ProcFs, ProcessSampler};
use aether_taskmanager::ProcessRow;

fn proc_available() -> bool {
    Path::new("/proc/self/stat").exists()
}

fn find(rows: &[ProcessRow], pid: u32) -> Option<&ProcessRow> {
    rows.iter().find(|row| row.pid == pid)
}

fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-tm-accuracy-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

/// `while :; do :; done`: a single-threaded spin that pins one core.
fn busy_child() -> Child {
    Command::new("/bin/sh")
        .arg("-c")
        .arg("while :; do :; done")
        .spawn()
        .expect("spawn the busy-loop child")
}

#[test]
fn a_busy_child_reads_one_full_core_within_ten_points() {
    if !proc_available() {
        eprintln!(
            "skipped: no /proc on this host (needs Linux; ubuntu-latest CI and the Dell run this)"
        );
        return;
    }

    let mut child = busy_child();
    let pid = child.id();
    let mut sampler = ProcessSampler::new(ProcFs::system());
    // First pass seeds `(utime + stime)`; the second one measures the window.
    sampler.sample().expect("seed pass");

    let window = Duration::from_millis(1_500);
    std::thread::sleep(window);
    let rows = sampler.sample().expect("measured pass");
    let reported = find(&rows, pid)
        .unwrap_or_else(|| panic!("the sampler lost the child pid {pid}"))
        .cpu_percent;
    let measured_window = sampler.window_secs();

    let _ = child.kill();
    let _ = child.wait();

    // One busy thread on one core is the convention's 100 %; the tolerance is
    // the owner's ±10 points, which absorbs scheduler jitter on a loaded host.
    assert!(
        (reported - 100.0).abs() <= 10.0,
        "busy child {pid} reported {reported:.1} % over {measured_window:.2} s, expected 100 % ± 10"
    );
    assert!(
        measured_window >= 1.4,
        "the window was {measured_window:.2} s, shorter than the 1.5 s sleep"
    );
}

#[test]
fn the_memory_column_matches_the_childs_own_rss_within_five_percent() {
    if !proc_available() {
        eprintln!(
            "skipped: no /proc on this host (needs Linux; ubuntu-latest CI and the Dell run this)"
        );
        return;
    }

    // The child holds ~8 MiB in a shell variable, records its own VmRSS and then
    // waits, so the sampler sees the same process state the child reported.
    let report = scratch("rss.txt");
    let _ = fs::remove_file(&report);
    let script = format!(
        "v=$(head -c 8388608 /dev/zero | tr '\\0' 'a'); \
         grep VmRSS /proc/$$/status > {}; sleep 20",
        report.display()
    );
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .spawn()
        .expect("spawn the memory child");
    let pid = child.id();

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut own_rss = None;
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(&report) {
            own_rss = text
                .split_whitespace()
                .nth(1)
                .and_then(|kb| kb.parse::<u64>().ok())
                .map(|kb| kb * 1024);
            if own_rss.is_some() {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut sampler = ProcessSampler::new(ProcFs::system());
    let rows = sampler.sample().expect("sample pass");
    let sampled = find(&rows, pid).map(|row| row.memory_rss_bytes);

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_file(&report);

    let own_rss = own_rss.expect("the child reported its own VmRSS");
    let sampled = sampled.unwrap_or_else(|| panic!("the sampler lost the child pid {pid}"));
    assert!(
        own_rss > 4 * 1024 * 1024,
        "the child held {own_rss} bytes, too little for a meaningful 5 % tolerance"
    );
    let delta = (sampled as f64 - own_rss as f64).abs() / own_rss as f64 * 100.0;
    assert!(
        delta <= 5.0,
        "sampler RSS {sampled} vs the child's own {own_rss} is {delta:.1} % off (limit 5 %)"
    );
}
