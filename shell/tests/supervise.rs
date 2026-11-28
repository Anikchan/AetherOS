//! Supervision logic for the on-device `--connect` host (2026-11-29):
//! reconnect decision, keepalive cadence and the host failure markers.
//!
//! Pure logic only — no socket, no compositor. The socket path itself is
//! covered end to end by `shell/tests/compositor_handshake.rs`.

use std::time::{Duration, Instant};

use aether_shell::supervise::{
    disconnected, error_line, loss_of, panic_line, protocol_error, reconnect_line, HostLoss,
    Keepalive, KeepaliveClock, Reconnect, ReconnectPolicy, HOST_ERROR_MARKER, KEEPALIVE_INTERVAL,
    KEEPALIVE_LOG_INTERVAL,
};

#[test]
fn reconnect_delays_double_up_to_the_cap() {
    let policy = ReconnectPolicy {
        max_attempts: 6,
        base_delay: Duration::from_millis(300),
        max_delay: Duration::from_secs(2),
        healthy_after: Duration::from_secs(60),
    };
    let delays: Vec<u64> = (1..=6)
        .map(|attempt| policy.delay(attempt).as_millis() as u64)
        .collect();
    assert_eq!(delays, vec![300, 600, 1200, 2000, 2000, 2000]);
}

#[test]
fn reconnect_retries_then_gives_up_after_the_bounded_attempts() {
    let policy = ReconnectPolicy::default();
    let mut failures = 0;
    let mut attempts = Vec::new();
    for _ in 0..policy.max_attempts {
        match policy.decide(failures, Duration::from_secs(3)) {
            Reconnect::Retry { attempt, after } => {
                assert_eq!(attempt, failures + 1, "attempts are 1-based and in order");
                assert!(
                    after <= policy.max_delay,
                    "attempt {attempt} waits {after:?}, above the cap"
                );
                attempts.push(attempt);
                failures = attempt;
            }
            Reconnect::GiveUp { .. } => panic!("gave up inside the budget"),
        }
    }
    assert_eq!(
        attempts.len(),
        policy.max_attempts as usize,
        "every attempt inside the budget retries"
    );
    assert_eq!(
        policy.decide(failures, Duration::from_secs(3)),
        Reconnect::GiveUp {
            attempts: policy.max_attempts
        },
        "the failure after the last attempt ends the retries"
    );
}

#[test]
fn a_healthy_session_resets_the_reconnect_budget() {
    let policy = ReconnectPolicy::default();
    // Three failures in a row would leave one attempt; a session that then
    // lived past the health threshold starts again at attempt 1 instead of
    // being given up on by the next disconnect.
    assert_eq!(
        policy.decide(3, policy.healthy_after - Duration::from_millis(1)),
        Reconnect::Retry {
            attempt: 4,
            after: policy.delay(4)
        }
    );
    assert_eq!(
        policy.decide(3, policy.healthy_after),
        Reconnect::Retry {
            attempt: 1,
            after: policy.delay(1)
        }
    );
}

#[test]
fn a_fresh_failure_after_a_long_session_starts_at_attempt_one() {
    let policy = ReconnectPolicy::default();
    assert_eq!(
        policy.decide(0, Duration::from_secs(60 * 60)),
        Reconnect::Retry {
            attempt: 1,
            after: policy.base_delay
        }
    );
}

#[test]
fn keepalive_is_quiet_while_the_shell_commits() {
    let base = Instant::now();
    let mut clock = KeepaliveClock::new(KEEPALIVE_INTERVAL, KEEPALIVE_LOG_INTERVAL);
    // Nothing mapped yet: no keepalive until the first real paint.
    assert_eq!(clock.poll(base), Keepalive::Idle);

    clock.note_activity(base);
    assert_eq!(
        clock.poll(base + Duration::from_millis(1_999)),
        Keepalive::Idle
    );
    // A repaint inside the window resets the clock: the watchdog is fed.
    clock.note_activity(base + Duration::from_millis(1_900));
    assert_eq!(
        clock.poll(base + Duration::from_millis(2_100)),
        Keepalive::Idle,
        "an activity 200 ms ago means the compositor already saw a commit"
    );
    assert_eq!(clock.sent(), 0);
}

#[test]
fn keepalive_fires_after_the_interval_and_logs_at_most_once_a_minute() {
    let base = Instant::now();
    let mut clock = KeepaliveClock::new(KEEPALIVE_INTERVAL, KEEPALIVE_LOG_INTERVAL);
    clock.note_activity(base);

    // First idle keepalive, exactly one interval after the last commit.
    assert_eq!(
        clock.poll(base + KEEPALIVE_INTERVAL),
        Keepalive::Send {
            count: 1,
            log: Some("AETHER_SHELL_KEEPALIVE: n=1".to_string())
        }
    );

    // The next minute of idle keepalives keeps counting but stays quiet.
    let mut sends = 1;
    let mut logs = 1;
    for step in 2..=30 {
        let at = base + KEEPALIVE_INTERVAL * step;
        match clock.poll(at) {
            Keepalive::Idle => panic!("keepalive {step} was not due at {at:?}"),
            Keepalive::Send { count, log } => {
                assert_eq!(count, sends + 1, "the counter is monotonic");
                sends += 1;
                if log.is_some() {
                    logs += 1;
                }
            }
        }
    }
    assert_eq!(sends, 30, "one keepalive every two seconds");
    assert_eq!(logs, 1, "only the first keepalive of the minute is logged");

    // Once the minute is up the next keepalive logs again.
    assert_eq!(
        clock.poll(base + KEEPALIVE_INTERVAL * 31),
        Keepalive::Send {
            count: 31,
            log: Some("AETHER_SHELL_KEEPALIVE: n=31".to_string())
        }
    );
    assert_eq!(clock.sent(), 31);
}

#[test]
fn error_strings_are_classified_for_the_supervisor() {
    let lost = disconnected("cannot connect to wayland-0: socket missing");
    assert_eq!(loss_of(&lost), HostLoss::Disconnected);
    assert!(
        lost.contains("cannot connect to wayland-0"),
        "the detail survives for the journal: {lost}"
    );

    let broken = protocol_error("zwlr_layer_surface_v1#12: invalid anchor");
    assert_eq!(loss_of(&broken), HostLoss::Protocol);

    assert_eq!(
        loss_of("the compositor never configured: dock"),
        HostLoss::Fatal,
        "contract breaks are not reconnectable"
    );
}

#[test]
fn the_markers_carry_the_bounded_attempt_and_the_reason() {
    let line = reconnect_line(
        2,
        Duration::from_millis(600),
        "disconnected: Wayland roundtrip failed: I/O error: Broken pipe",
    );
    assert_eq!(
        line,
        "AETHER_SHELL_RECONNECT: attempt=2 after_ms=600 \
         reason=disconnected: Wayland roundtrip failed: I/O error: Broken pipe"
    );

    let failure = error_line("protocol error: bad argument");
    assert!(failure.starts_with(HOST_ERROR_MARKER), "{failure}");
    assert!(
        failure.contains("protocol error: bad argument"),
        "{failure}"
    );

    // Multi-line errors stay on one marker line so a journal grep keeps them.
    assert!(!error_line("first\nsecond").contains('\n'));
    assert!(!reconnect_line(1, Duration::from_millis(1), "a\nb").contains('\n'));

    // A panicking host prints the same marker with the panic message.
    let panicked = panic_line(
        "called `Option::unwrap()` on a `None` value\nnote: run with `RUST_BACKTRACE=1`",
    );
    assert!(panicked.starts_with(HOST_ERROR_MARKER), "{panicked}");
    assert!(
        panicked.contains("panic: called `Option::unwrap()` on a `None` value"),
        "{panicked}"
    );
    assert!(!panicked.contains('\n'), "one journal line: {panicked}");
}
