//! `--connect` supervision: reconnect policy, keepalive cadence and the host
//! failure markers (on-device robustness, 2026-11-29).
//!
//! The socket path lives in [`crate::wayland`]. Everything that decides *what
//! to do* about it lives here, as pure logic over `Duration`s and `Instant`s
//! handed in by the caller, so it is unit-tested without a compositor:
//!
//! * [`ReconnectPolicy`] — bounded exponential backoff after the compositor
//!   goes away, with the budget reset once a session has been healthy for
//!   [`DEFAULT_HEALTHY_AFTER`], so a reconnected shell is not killed by the
//!   failures that preceded the reconnect;
//! * [`KeepaliveClock`] — when an idle shell must re-commit its current buffers
//!   so the compositor's commit-freshness watchdog (`SHELL_WATCHDOG`) sees
//!   activity instead of reporting the desktop as stalled;
//! * [`disconnected`] / [`protocol_error`] / [`loss_of`] — the error classes the
//!   host error strings carry, and [`reconnect_line`] / [`error_line`] — the
//!   `AETHER_SHELL_RECONNECT` / `AETHER_SHELL_HOST_ERROR` markers the journal
//!   and the failsafe log are grepped for.

use std::time::{Duration, Instant};

/// How long the shell may stay idle before it re-commits its current buffers.
///
/// The compositor's `AETHER_COMPOSITOR_SHELL_WATCHDOG_MS` defaults to 5 s, so a
/// 2 s cadence leaves room for one late frame without a false stall.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);

/// How often the keepalive counter is logged (the marker itself is per-minute,
/// the commits are every [`KEEPALIVE_INTERVAL`]).
pub const KEEPALIVE_LOG_INTERVAL: Duration = Duration::from_secs(60);

/// Marker a host that cannot continue prints before exiting non-zero.
pub const HOST_ERROR_MARKER: &str = "AETHER_SHELL_HOST_ERROR";

/// Prefix of an error string that means "the compositor went away" (retry).
pub const DISCONNECTED: &str = "disconnected";

/// Prefix of an error string that means "this client broke the protocol"
/// (report and exit: reconnecting repeats the bug).
pub const PROTOCOL_ERROR: &str = "protocol error";

/// A session that lived this long is treated as healthy: the reconnect budget
/// starts again at zero for the next disconnect.
pub const DEFAULT_HEALTHY_AFTER: Duration = Duration::from_secs(60);

/// Bounded reconnect policy for a lost compositor connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Failed attempts before the host gives up and exits non-zero.
    pub max_attempts: u32,
    /// Delay before the first retry; doubles per attempt.
    pub base_delay: Duration,
    /// Upper bound on a single backoff delay.
    pub max_delay: Duration,
    /// How long a session must live to reset the attempt budget.
    pub healthy_after: Duration,
}

impl Default for ReconnectPolicy {
    /// Four attempts at 300 ms → 4 s (4.5 s of backoff in total), then exit so
    /// `aether-shell.service` (`StartLimitBurst=3`) takes over instead of the
    /// host spinning against a dead compositor.
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_millis(300),
            max_delay: Duration::from_secs(4),
            healthy_after: DEFAULT_HEALTHY_AFTER,
        }
    }
}

/// What to do after the host lost its connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reconnect {
    /// Try again as attempt `attempt` (1-based) after `after`.
    Retry { attempt: u32, after: Duration },
    /// The budget is spent: stop retrying.
    GiveUp { attempts: u32 },
}

impl ReconnectPolicy {
    /// Backoff before `attempt` (1-based): `base * 2^(attempt-1)`, capped.
    pub fn delay(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(16);
        self.base_delay
            .saturating_mul(1u32 << shift)
            .min(self.max_delay)
    }

    /// Decide what follows `failed` consecutive failures when the last session
    /// lived for `lived`. A session that reached `healthy_after` zeroes the
    /// budget first, so a compositor restart after hours of uptime reconnects
    /// with attempt 1 instead of inheriting ancient failures.
    pub fn decide(&self, failed: u32, lived: Duration) -> Reconnect {
        let failed = if lived >= self.healthy_after {
            0
        } else {
            failed
        };
        let attempt = failed.saturating_add(1);
        if attempt > self.max_attempts {
            Reconnect::GiveUp { attempts: failed }
        } else {
            Reconnect::Retry {
                attempt,
                after: self.delay(attempt),
            }
        }
    }
}

/// What the keepalive clock wants the host to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keepalive {
    /// The shell committed recently: nothing to do.
    Idle,
    /// Re-commit the mapped surfaces. `log` is the marker to print, present at
    /// most once per [`KEEPALIVE_LOG_INTERVAL`].
    Send { count: u64, log: Option<String> },
}

/// Decides when an idle shell must feed the compositor's shell watchdog.
///
/// The host calls [`KeepaliveClock::note_activity`] for every frame it really
/// painted, so a busy desktop never sends a keepalive; only an idle one does,
/// [`KEEPALIVE_INTERVAL`] after its last commit.
#[derive(Debug, Clone)]
pub struct KeepaliveClock {
    interval: Duration,
    log_interval: Duration,
    last_activity: Option<Instant>,
    last_log: Option<Instant>,
    sent: u64,
}

impl KeepaliveClock {
    pub fn new(interval: Duration, log_interval: Duration) -> Self {
        Self {
            interval,
            log_interval,
            last_activity: None,
            last_log: None,
            sent: 0,
        }
    }

    /// The shell committed at `now`: the watchdog is fed, no keepalive is owed.
    pub fn note_activity(&mut self, now: Instant) {
        self.last_activity = Some(now);
    }

    /// Keepalives sent so far.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Ask whether a keepalive is due at `now`.
    pub fn poll(&mut self, now: Instant) -> Keepalive {
        let Some(last) = self.last_activity else {
            // Nothing is mapped yet; the first paint supplies the activity.
            return Keepalive::Idle;
        };
        if now.saturating_duration_since(last) < self.interval {
            return Keepalive::Idle;
        }
        self.last_activity = Some(now);
        self.sent += 1;
        let log = match self.last_log {
            Some(at) if now.saturating_duration_since(at) < self.log_interval => None,
            _ => {
                self.last_log = Some(now);
                Some(format!("AETHER_SHELL_KEEPALIVE: n={}", self.sent))
            }
        };
        Keepalive::Send {
            count: self.sent,
            log,
        }
    }
}

/// Class of a host error string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostLoss {
    /// The compositor's socket went away: reconnect with backoff.
    Disconnected,
    /// The client broke the protocol: report and exit non-zero.
    Protocol,
    /// Anything else (a missing global, an unconfigured surface, …): report and
    /// exit non-zero; the unit's restart policy decides what happens next.
    Fatal,
}

/// An error string that means the compositor went away.
pub fn disconnected(detail: impl std::fmt::Display) -> String {
    format!("{DISCONNECTED}: {detail}")
}

/// An error string that means the client broke the protocol.
pub fn protocol_error(detail: impl std::fmt::Display) -> String {
    format!("{PROTOCOL_ERROR}: {detail}")
}

/// Classify a host error string by the prefix [`disconnected`] /
/// [`protocol_error`] put on it.
pub fn loss_of(message: &str) -> HostLoss {
    if message.starts_with(DISCONNECTED) {
        HostLoss::Disconnected
    } else if message.starts_with(PROTOCOL_ERROR) {
        HostLoss::Protocol
    } else {
        HostLoss::Fatal
    }
}

/// The `AETHER_SHELL_RECONNECT` line printed before each backoff sleep.
pub fn reconnect_line(attempt: u32, after: Duration, reason: &str) -> String {
    format!(
        "AETHER_SHELL_RECONNECT: attempt={attempt} after_ms={} reason={}",
        after.as_millis(),
        reason.replace('\n', " ")
    )
}

/// The `AETHER_SHELL_HOST_ERROR` line printed before a non-zero exit.
pub fn error_line(reason: &str) -> String {
    format!("{HOST_ERROR_MARKER}: {}", reason.replace('\n', " ").trim())
}

/// The `AETHER_SHELL_HOST_ERROR` line a panicking host prints before it
/// unwinds (exit 101), so the journal shows why instead of a silent restart.
pub fn panic_line(info: &str) -> String {
    format!(
        "{HOST_ERROR_MARKER}: panic: {}",
        info.replace('\n', " ").trim()
    )
}
