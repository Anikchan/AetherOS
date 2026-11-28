//! Battery report export (Pack F, P7-PK-T03, F14 BAT-10).
//!
//! Renders BAT-01 to BAT-09 for a chosen period as plain text. Honesty rules
//! from F14 section 4 apply: missing hardware values say so, derived values are
//! labelled "Estimate", and periods without samples are shown as gaps instead
//! of zero use. Long session history comes from the store's retention window,
//! which is 30 days in core and 730 days with Pack F installed.

use crate::analytics::{
    BatteryAnalytics, DailyBattery, Session, SessionKind, CORE_SESSION_RETENTION_DAYS, DAY_SECS,
};

/// Reporting window. `from == 0` means "all retained history".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportPeriod {
    pub from: u64,
    pub to: u64,
}

impl ReportPeriod {
    /// Clamp `from` to `to`, so a reversed range cannot produce an empty
    /// report by accident.
    pub fn new(from: u64, to: u64) -> Self {
        Self {
            from: from.min(to),
            to,
        }
    }

    pub fn last_days(now: u64, days: u64) -> Self {
        Self::new(now.saturating_sub(days.saturating_mul(DAY_SECS)), now)
    }

    /// Everything the store still holds, up to `now`.
    pub fn all(now: u64) -> Self {
        Self { from: 0, to: now }
    }

    /// Number of whole days the window covers, at least one.
    pub fn days(&self) -> u64 {
        (self.to.saturating_sub(self.from) / DAY_SECS).max(1)
    }

    pub fn contains(&self, at: u64) -> bool {
        at >= self.from && at <= self.to
    }
}

/// `YYYY-MM-DD` for a day number (days since the Unix epoch, UTC).
pub fn format_day(day: i64) -> String {
    let (year, month, date) = civil_from_days(day);
    format!("{year:04}-{month:02}-{date:02}")
}

/// `YYYY-MM-DD HH:MM` in UTC, without a timezone database.
pub fn format_epoch(epoch: u64) -> String {
    let day = (epoch / DAY_SECS) as i64;
    let secs = epoch % DAY_SECS;
    format!(
        "{} {:02}:{:02}",
        format_day(day),
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// Compact duration such as `4h 05m` (BAT-07).
pub fn format_duration(secs: u64) -> String {
    let minutes = secs / 60;
    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

/// Howard Hinnant's civil-from-days algorithm (proleptic Gregorian, UTC).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let date = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, date)
}

/// Render the report. `now` decides the generated timestamp and the retention
/// cutoff; passing it in keeps the output deterministic for tests.
pub fn render(analytics: &BatteryAnalytics, period: ReportPeriod, now: u64) -> String {
    let period = ReportPeriod::new(period.from, period.to.min(now.max(period.from)));
    let mut out = String::new();
    out.push_str("AetherOS battery report (F14 BAT-10)\n");
    out.push_str("====================================\n");
    out.push_str(&format!("Generated: {} UTC\n", format_epoch(now)));
    match period.from {
        0 => out.push_str(&format!(
            "Period: all retained history up to {} UTC\n",
            format_epoch(period.to)
        )),
        from => out.push_str(&format!(
            "Period: {} to {} UTC ({} days)\n",
            format_epoch(from),
            format_epoch(period.to),
            period.days()
        )),
    }

    let retention_days = analytics.session_retention_days();
    if retention_days > CORE_SESSION_RETENTION_DAYS {
        out.push_str(&format!(
            "Retention: sessions kept {retention_days} days (Pack F long history)\n"
        ));
    } else {
        out.push_str(&format!(
            "Retention: sessions kept {retention_days} days (core); install Pack F for up to 2 years\n"
        ));
    }

    let Some(earliest) = analytics.earliest_activity_at() else {
        out.push_str("\nNo battery history recorded; nothing to report.\n");
        out.push_str("Run aether-powerd first. Missing history is reported, not invented.\n");
        return out;
    };
    out.push_str(&format!("History starts: {} UTC\n", format_epoch(earliest)));

    // BAT-02/BAT-09 need the day rows in the window.
    let daily = analytics.daily_between(period.from, period.to);
    push_gaps(&mut out, &daily, &period, now);

    push_battery_identity(&mut out, analytics);
    push_health_trend(&mut out, &daily);
    push_sessions(&mut out, analytics, &period, now, retention_days);
    push_charging_habits(&mut out, &daily);
    push_temperature(&mut out, &daily);
    push_standby(&mut out, &daily);
    push_energy_by_app(&mut out, analytics, &period);

    out
}

/// BAT-01/BAT-02/BAT-03: cycle count, health, estimated cycles.
fn push_battery_identity(out: &mut String, analytics: &BatteryAnalytics) {
    out.push_str("\nBattery (BAT-01 to BAT-03)\n");
    match analytics.cycle_count() {
        Some(cycles) => out.push_str(&format!(
            "  Cycle count: {cycles} (reported by the battery)\n"
        )),
        None => out.push_str("  Cycle count: Not reported by this battery\n"),
    }
    match analytics.estimated_cycles() {
        Some(cycles) => out.push_str(&format!(
            "  Estimated cycles: {cycles:.1} (Estimate, total discharged energy / full capacity)\n"
        )),
        None => out.push_str("  Estimated cycles: not available (no full capacity reading)\n"),
    }
    match analytics.health_percent() {
        Some(health) => out.push_str(&format!("  Battery health: {health:.1}% (latest report)\n")),
        None => out.push_str("  Battery health: Not reported by this battery\n"),
    }
}

fn push_health_trend(out: &mut String, daily: &[&DailyBattery]) {
    out.push_str("\nHealth trend (BAT-02, one point per day)\n");
    let mut points = 0;
    for day in daily {
        if let Some(health) = day.health_pct {
            out.push_str(&format!("  {}  {health:.1}%\n", format_day(day.day)));
            points += 1;
        }
    }
    if points == 0 {
        out.push_str("  Not reported by this battery in this period\n");
    }
}

fn push_sessions(
    out: &mut String,
    analytics: &BatteryAnalytics,
    period: &ReportPeriod,
    now: u64,
    retention_days: u32,
) {
    out.push_str("\nCharge and discharge sessions (BAT-04, BAT-07)\n");
    let retained_from = now.saturating_sub(retention_days as u64 * DAY_SECS);
    if period.from < retained_from && !analytics.long_history() {
        out.push_str(&format!(
            "  Note: the window starts before retained session history ({} UTC); earlier sessions are not kept in core. Install Pack F for up to 2 years.\n",
            format_epoch(retained_from)
        ));
    }

    let sessions = analytics.sessions_between(period.from, period.to);
    if sessions.is_empty() {
        out.push_str("  No charge or discharge sessions in this period\n");
        return;
    }

    let mut discharge_wh = 0.0f64;
    let mut estimated = 0u32;
    let mut error_sum = 0.0f64;
    for session in &sessions {
        out.push_str(&format!("  {}\n", session_line(session)));
        if session.kind == SessionKind::Discharge {
            discharge_wh += session.energy_wh;
        }
        if let Some(accuracy) = session_accuracy(session) {
            estimated += 1;
            error_sum += accuracy;
        }
    }
    out.push_str(&format!(
        "  Discharged in period: {discharge_wh:.2} Wh across {} discharge session(s)\n",
        sessions
            .iter()
            .filter(|session| session.kind == SessionKind::Discharge)
            .count()
    ));
    if estimated > 0 {
        out.push_str(&format!(
            "  Time-remaining accuracy: {estimated} session(s) with an estimate, mean error {:.1}% (Estimate)\n",
            error_sum / estimated as f64
        ));
    } else {
        out.push_str("  Time-remaining accuracy: no session recorded an estimate\n");
    }
}

fn session_line(session: &Session) -> String {
    let kind = match session.kind {
        SessionKind::Discharge => "Discharge",
        SessionKind::Charge => "Charge   ",
    };
    let base = format!(
        "{kind} {} -> {}  start {:.1}% end {:.1}%  avg {:.1} W  energy {:.2} Wh",
        format_epoch(session.start),
        format_epoch(session.end),
        session.start_pct,
        session.end_pct,
        session.avg_power_w,
        session.energy_wh
    );
    match session_accuracy(session) {
        Some(accuracy) => format!(
            "{base}  estimate at start {}, actual {}, error {accuracy:.1}%",
            format_duration(session.start_estimate_secs.unwrap_or(0)),
            format_duration(session.end.saturating_sub(session.start))
        ),
        None => base,
    }
}

/// BAT-07: absolute percentage error between the estimate at session start and
/// the discharge session's real duration. Charge sessions are excluded.
fn session_accuracy(session: &Session) -> Option<f64> {
    if session.kind != SessionKind::Discharge {
        return None;
    }
    let estimate = session.start_estimate_secs? as f64;
    let actual = session.end.saturating_sub(session.start) as f64;
    if estimate <= 0.0 || actual <= 0.0 {
        return None;
    }
    Some((estimate - actual).abs() / actual * 100.0)
}

fn push_charging_habits(out: &mut String, daily: &[&DailyBattery]) {
    out.push_str("\nCharging habits (BAT-06)\n");
    if daily.is_empty() {
        out.push_str("  No days recorded in this period\n");
        return;
    }
    let above_80: u32 = daily.iter().map(|day| day.minutes_above_80).sum();
    let to_full: u32 = daily.iter().map(|day| day.charged_to_full).sum();
    let limit_days = daily.iter().filter(|day| day.charge_limit_applied).count();
    out.push_str(&format!("  Time above 80%: {above_80} min\n"));
    out.push_str(&format!("  Charged to 100%: {to_full} time(s)\n"));
    if limit_days > 0 {
        let lowest = daily
            .iter()
            .filter_map(|day| day.charge_limit_min)
            .min()
            .unwrap_or(0);
        out.push_str(&format!(
            "  Charge limit in use: {limit_days} day(s), lowest {lowest}%\n"
        ));
    } else {
        out.push_str("  Charge limit in use: no (not configured in this period)\n");
    }
}

fn push_temperature(out: &mut String, daily: &[&DailyBattery]) {
    out.push_str("\nTemperature (BAT-05, daily min/max/average)\n");
    let mut rows = 0;
    for day in daily {
        if let (Some(min), Some(max), Some(avg)) = (day.temp_min, day.temp_max, day.temp_avg()) {
            out.push_str(&format!(
                "  {}  min {min:.1} °C  max {max:.1} °C  avg {avg:.1} °C\n",
                format_day(day.day)
            ));
            rows += 1;
        }
    }
    if rows == 0 {
        out.push_str("  Not reported by this battery in this period\n");
    }
}

fn push_standby(out: &mut String, daily: &[&DailyBattery]) {
    out.push_str("\nStandby drain (BAT-09, screen off)\n");
    let mut total_percent = 0.0f32;
    let mut total_wh = 0.0f64;
    let mut rows = 0;
    for day in daily {
        if day.standby_percent > 0.0 || day.standby_wh > 0.0 {
            total_percent += day.standby_percent;
            total_wh += day.standby_wh;
            out.push_str(&format!(
                "  {}  {:.1}% / {:.2} Wh\n",
                format_day(day.day),
                day.standby_percent,
                day.standby_wh
            ));
            rows += 1;
        }
    }
    if rows == 0 {
        out.push_str("  No screen-off discharge recorded in this period\n");
    } else {
        out.push_str(&format!(
            "  Total: {total_percent:.1}% / {total_wh:.2} Wh\n"
        ));
    }
}

fn push_energy_by_app(out: &mut String, analytics: &BatteryAnalytics, period: &ReportPeriod) {
    out.push_str("\nEnergy by app (BAT-08)\n");
    let rows = analytics.energy_by_app_between(period.from, period.to);
    if rows.is_empty() {
        out.push_str("  No per-app energy recorded in this period\n");
        return;
    }
    for (app, wh) in rows.iter().take(10) {
        out.push_str(&format!("  {app}: {wh:.2} Wh\n"));
    }
    if rows.len() > 10 {
        out.push_str(&format!("  ...and {} more\n", rows.len() - 10));
    }
}

/// BAT-02/ST-03 honesty: list days in the window with no sample row. A day
/// without data is a gap, never zero use.
fn push_gaps(out: &mut String, daily: &[&DailyBattery], period: &ReportPeriod, now: u64) {
    let present: std::collections::BTreeSet<i64> = daily.iter().map(|day| day.day).collect();
    let first = (period.from / DAY_SECS) as i64;
    // A window that ends exactly at midnight does not include that day.
    let last_day = if period.to % DAY_SECS == 0 {
        (period.to / DAY_SECS).saturating_sub(1)
    } else {
        period.to / DAY_SECS
    };
    let last = last_day.min(now / DAY_SECS) as i64;
    let mut gaps = Vec::new();
    for day in first..=last {
        if !present.contains(&day) {
            gaps.push(day);
        }
    }
    if gaps.is_empty() {
        out.push_str("Data gaps: none (every day in the period has samples)\n");
        return;
    }
    let shown: Vec<String> = gaps.iter().take(10).map(|day| format_day(*day)).collect();
    out.push_str(&format!(
        "Data gaps: {} day(s) without samples: {}",
        gaps.len(),
        shown.join(", ")
    ));
    if gaps.len() > shown.len() {
        out.push_str(&format!(" ...and {} more", gaps.len() - shown.len()));
    }
    out.push('\n');
    out.push_str("  Gaps are shown as gaps, not as zero use (F14 section 4).\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::BatterySample;
    use crate::types::PowerSource;

    const DAY: u64 = DAY_SECS;
    // 2026-11-22 00:00 UTC.
    const D0: u64 = 20779 * DAY;

    fn sample(at: u64, percent: f32, charging: bool) -> BatterySample {
        BatterySample {
            at,
            percent,
            charging,
            source: if charging {
                PowerSource::Ac
            } else {
                PowerSource::Battery
            },
            rate_w: Some(10.0),
            temp_c: Some(31.0),
            health_pct: Some(88.0),
            cycle_count: Some(120),
            energy_now_wh: Some(42.0),
            energy_full_wh: Some(53.2),
            remaining_est_secs: Some(4 * 3600),
            charge_limit: None,
        }
    }

    /// A closed session written straight into the store, so period tests do not
    /// depend on how `observe` stitches sessions across gaps.
    fn session(store: &mut BatteryAnalytics, from: u64, to: u64) {
        store.sessions.push(Session {
            kind: SessionKind::Discharge,
            start: from,
            end: to,
            start_pct: 80.0,
            end_pct: 70.0,
            energy_wh: 10.0,
            avg_power_w: 10.0,
            start_estimate_secs: Some(to - from),
        });
    }

    #[test]
    fn format_day_matches_known_dates() {
        assert_eq!(format_day(0), "1970-01-01");
        assert_eq!(format_day(20786), "2026-11-29");
        assert_eq!(format_day(11016), "2000-02-29");
        assert_eq!(format_day(20088), "2024-12-31");
    }

    #[test]
    fn format_epoch_prints_utc_time() {
        assert_eq!(format_epoch(D0 + 10 * 3600 + 5 * 60), "2026-11-22 10:05");
        assert_eq!(format_duration(4 * 3600 + 5 * 60), "4h 05m");
    }

    #[test]
    fn report_covers_bat_01_to_bat_09() {
        let mut store = BatteryAnalytics::new(1000);
        for day in 0..3u64 {
            let start = D0 + day * DAY + 9 * 3600;
            session(&mut store, start, start + 3600);
            store.observe(sample(start, 80.0, false), true);
        }
        store.record_app_energy(D0 + 3600, "org.example.Browser", 12.0);
        store.record_app_energy(D0 + 7200, "org.example.Mail", 2.0);
        let report = render(
            &store,
            ReportPeriod::last_days(D0 + 3 * DAY, 3),
            D0 + 3 * DAY,
        );
        for needle in [
            "BAT-01 to BAT-03",
            "Cycle count: 120 (reported by the battery)",
            "Health trend (BAT-02",
            "Charge and discharge sessions (BAT-04, BAT-07)",
            "Temperature (BAT-05",
            "Charging habits (BAT-06)",
            "Standby drain (BAT-09",
            "Energy by app (BAT-08)",
            "org.example.Browser: 12.00 Wh",
            "(Estimate",
        ] {
            assert!(report.contains(needle), "missing {needle:?} in:\n{report}");
        }
    }

    #[test]
    fn period_excludes_sessions_outside_it() {
        let mut store = BatteryAnalytics::new(1000);
        let early = D0 + 9 * 3600;
        session(&mut store, early, early + 1200);
        let late = D0 + 4 * DAY + 9 * 3600;
        session(&mut store, late, late + 1200);

        let report = render(
            &store,
            ReportPeriod::new(D0 + 4 * DAY, D0 + 5 * DAY),
            D0 + 5 * DAY,
        );
        assert_eq!(report.matches("Discharge ").count(), 1, "{report}");
        assert!(report.contains(&format_epoch(late)));
        assert!(!report.contains(&format!("Discharge {}", format_epoch(early))));
    }

    #[test]
    fn gaps_are_reported_not_zero() {
        let mut store = BatteryAnalytics::new(1000);
        // Day 0 and day 2 have samples, day 1 is a gap (machine was off).
        store.observe(sample(D0 + 9 * 3600, 80.0, false), true);
        store.observe(sample(D0 + 2 * DAY + 9 * 3600, 70.0, false), true);
        let report = render(
            &store,
            ReportPeriod::last_days(D0 + 3 * DAY, 3),
            D0 + 3 * DAY,
        );
        assert!(
            report.contains("Data gaps: 1 day(s) without samples: 2026-11-23"),
            "{report}"
        );
        assert!(report.contains("not as zero use"));
    }

    #[test]
    fn missing_hardware_values_say_not_reported() {
        let mut store = BatteryAnalytics::new(10);
        let mut bare = sample(D0 + 3600, 50.0, false);
        bare.cycle_count = None;
        bare.health_pct = None;
        bare.temp_c = None;
        bare.energy_full_wh = None;
        store.observe(bare, true);
        let report = render(&store, ReportPeriod::all(D0 + 2 * 3600), D0 + 2 * 3600);
        assert!(report.contains("Cycle count: Not reported by this battery"));
        assert!(report.contains("Battery health: Not reported by this battery"));
        assert!(report.contains("Not reported by this battery in this period"));
        assert!(!report.contains("Cycle count: 0"));
    }

    #[test]
    fn time_remaining_accuracy_uses_the_estimate_at_session_start() {
        let mut store = BatteryAnalytics::new(100);
        let start = D0 + 9 * 3600;
        let mut at = start;
        let mut percent = 80.0f32;
        // 2 hours of discharge; the recorded estimate was 4 hours.
        while at <= start + 2 * 3600 {
            let mut entry = sample(at, percent, false);
            entry.remaining_est_secs = Some(4 * 3600);
            store.observe(entry, true);
            at += 300;
            percent -= 0.5;
        }
        store.finish();
        // The estimate at session start comes from the first observed sample.
        assert_eq!(store.session().unwrap().start_estimate_secs, Some(4 * 3600));
        let report = render(
            &store,
            ReportPeriod::last_days(start + 3 * 3600, 1),
            start + 3 * 3600,
        );
        assert!(report.contains("estimate at start 4h 00m"), "{report}");
        assert!(report.contains("mean error 100.0%"), "{report}");
    }

    #[test]
    fn charge_limit_use_is_counted_per_day() {
        let mut store = BatteryAnalytics::new(100);
        let mut entry = sample(D0 + 3600, 60.0, true);
        entry.charge_limit = Some(80);
        store.observe(entry, true);
        let report = render(&store, ReportPeriod::all(D0 + 2 * 3600), D0 + 2 * 3600);
        assert!(
            report.contains("Charge limit in use: 1 day(s), lowest 80%"),
            "{report}"
        );
    }

    #[test]
    fn core_retention_adds_the_long_history_note() {
        let mut store = BatteryAnalytics::new(100);
        session(&mut store, D0 + 3600, D0 + 4200);
        // A window that starts before the retained history triggers the note.
        let report = render(&store, ReportPeriod::all(D0 + DAY), D0 + DAY);
        assert!(report.contains("sessions kept 30 days (core)"));
        assert!(
            report.contains("earlier sessions are not kept in core"),
            "{report}"
        );
        assert!(report.contains("Install Pack F"), "{report}");

        store.set_session_retention_days(crate::analytics::PACK_F_SESSION_RETENTION_DAYS);
        let report = render(&store, ReportPeriod::all(D0 + DAY), D0 + DAY);
        assert!(report.contains("sessions kept 730 days (Pack F long history)"));
        assert!(!report.contains("Install Pack F"));
    }

    #[test]
    fn empty_store_reports_nothing_rather_than_zero() {
        let store = BatteryAnalytics::new(10);
        let report = render(&store, ReportPeriod::last_days(1000, 7), 1000);
        assert!(report.contains("No battery history recorded"));
        assert!(!report.contains("0.0%"));
    }
}
