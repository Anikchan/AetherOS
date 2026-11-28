//! Battery analytics store (P5-T16, F14 section 2.1, BAT-01..BAT-05/08/09).
//!
//! Everything is local. Missing hardware values are reported as
//! "Not reported by this battery"; derived values are labelled "Estimate"
//! (F14 section 4 honesty rules).

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::types::{BatteryStatus, PowerSource};

/// Seconds in one local day bucket (UTC day; the UI may offset for display).
pub const DAY_SECS: u64 = 86_400;

/// Core keeps charge and discharge sessions for 30 days (F14 BAT-04).
pub const CORE_SESSION_RETENTION_DAYS: u32 = 30;
/// Pack F keeps sessions for the 2-year window in F14 section 3.
pub const PACK_F_SESSION_RETENTION_DAYS: u32 = 730;
/// Daily health/temperature records are kept for 5 years (F14 section 3).
pub const DAILY_RETENTION_DAYS: u32 = 5 * 365;

fn default_session_retention_days() -> u32 {
    CORE_SESSION_RETENTION_DAYS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatterySample {
    pub at: u64,
    pub percent: f32,
    pub charging: bool,
    pub source: PowerSource,
    pub rate_w: Option<f32>,
    pub temp_c: Option<f32>,
    pub health_pct: Option<f32>,
    pub cycle_count: Option<u32>,
    pub energy_now_wh: Option<f32>,
    pub energy_full_wh: Option<f32>,
    /// Smoothed time-left estimate at this sample (BAT-07 accuracy).
    #[serde(default)]
    pub remaining_est_secs: Option<u64>,
    /// Charge limit in force at this sample (BAT-06), when one is configured.
    #[serde(default)]
    pub charge_limit: Option<u8>,
}

impl BatterySample {
    pub fn from_status(status: &BatteryStatus, at: u64) -> Self {
        Self {
            at,
            percent: status.percent,
            charging: status.charging,
            source: status.source,
            rate_w: status.energy_rate_w,
            temp_c: status.temperature_c,
            health_pct: status.health_percent,
            cycle_count: status.cycle_count,
            energy_now_wh: status.energy_now_wh,
            energy_full_wh: status.energy_full_wh,
            remaining_est_secs: status.time_to_empty.map(|left| left.as_secs()),
            charge_limit: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Discharge,
    Charge,
}

/// One charge or discharge session (BAT-04).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub kind: SessionKind,
    pub start: u64,
    pub end: u64,
    pub start_pct: f32,
    pub end_pct: f32,
    pub energy_wh: f64,
    pub avg_power_w: f64,
    /// Time-left estimate when the session started (BAT-07, may be absent on
    /// stores written before the estimate was recorded).
    #[serde(default)]
    pub start_estimate_secs: Option<u64>,
}

/// Daily aggregation (BAT-02, BAT-05, BAT-06, BAT-09).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DailyBattery {
    pub day: i64,
    pub health_pct: Option<f32>,
    pub temp_min: Option<f32>,
    pub temp_max: Option<f32>,
    pub temp_sum: f32,
    pub temp_count: u32,
    pub standby_wh: f64,
    pub standby_percent: f32,
    pub minutes_above_80: u32,
    pub charged_to_full: u32,
    /// True when a charge limit was in force at any sample that day (BAT-06).
    #[serde(default)]
    pub charge_limit_applied: bool,
    /// Lowest charge limit seen that day.
    #[serde(default)]
    pub charge_limit_min: Option<u8>,
}

impl DailyBattery {
    pub fn temp_avg(&self) -> Option<f32> {
        if self.temp_count == 0 {
            None
        } else {
            Some(self.temp_sum / self.temp_count as f32)
        }
    }
}

/// Per-app energy entry (BAT-08).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppEnergy {
    pub at: u64,
    pub app: String,
    pub energy_wh: f64,
}

/// Battery history store, persisted as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatteryAnalytics {
    pub samples: Vec<BatterySample>,
    pub sessions: Vec<Session>,
    pub daily: BTreeMap<i64, DailyBattery>,
    #[serde(default)]
    pub app_energy: VecDeque<AppEnergy>,
    #[serde(default)]
    discharged_wh_total: f64,
    #[serde(skip)]
    last: Option<BatterySample>,
    #[serde(skip)]
    open_session: Option<Session>,
    #[serde(default)]
    max_samples: usize,
    /// Session retention window; 30 days in core, 730 with Pack F (F14 BAT-04).
    #[serde(default = "default_session_retention_days")]
    session_retention_days: u32,
}

impl Default for BatteryAnalytics {
    fn default() -> Self {
        Self {
            samples: Vec::new(),
            sessions: Vec::new(),
            daily: BTreeMap::new(),
            app_energy: VecDeque::new(),
            discharged_wh_total: 0.0,
            last: None,
            open_session: None,
            max_samples: CORE_SESSION_RETENTION_DAYS as usize * 24 * 60,
            session_retention_days: CORE_SESSION_RETENTION_DAYS,
        }
    }
}

impl BatteryAnalytics {
    pub fn new(max_samples: usize) -> Self {
        Self {
            max_samples: max_samples.max(1),
            ..Default::default()
        }
    }

    /// Session retention window in days (30 in core, 730 with Pack F).
    pub fn session_retention_days(&self) -> u32 {
        self.session_retention_days.max(1)
    }

    /// True when the Pack F long-history window is in force.
    pub fn long_history(&self) -> bool {
        self.session_retention_days() > CORE_SESSION_RETENTION_DAYS
    }

    pub fn set_session_retention_days(&mut self, days: u32) {
        self.session_retention_days = days.max(1);
    }

    /// Apply the retention policy. Sessions and daily records older than the
    /// window are dropped; the open session is never dropped. Returns the
    /// number of sessions removed so the caller can log it honestly.
    pub fn prune(&mut self, now: u64) -> usize {
        let session_cutoff = now.saturating_sub(self.session_retention_days() as u64 * DAY_SECS);
        let sessions_before = self.sessions.len();
        self.sessions
            .retain(|session| session.end >= session_cutoff);
        let daily_cutoff =
            (now.saturating_sub(DAILY_RETENTION_DAYS as u64 * DAY_SECS) / DAY_SECS) as i64;
        self.daily.retain(|day, _| *day >= daily_cutoff);
        sessions_before - self.sessions.len()
    }

    /// Record one sample plus the screen state (for standby drain).
    pub fn observe(&mut self, sample: BatterySample, screen_on: bool) {
        let day = (sample.at / DAY_SECS) as i64;

        // Session and energy accounting first: it needs `&mut self` but not
        // the daily map, so the two borrows never overlap.
        let mut minutes_above_80 = 0u32;
        let mut standby_wh = 0.0f64;
        let mut standby_percent = 0.0f32;
        let mut charged_to_full = 0u32;

        if let Some(previous) = self.last.clone() {
            let dt = sample.at.saturating_sub(previous.at).min(300) as f64;
            if dt > 0.0 {
                if sample.percent > 80.0 {
                    minutes_above_80 = (dt / 60.0).round() as u32;
                }
                if sample.source == PowerSource::Battery && !sample.charging {
                    let power = sample
                        .rate_w
                        .map(|p| p as f64)
                        .or_else(|| match (previous.energy_now_wh, sample.energy_now_wh) {
                            (Some(before), Some(after)) if after < before => {
                                Some((before - after) as f64 / (dt / 3600.0))
                            }
                            _ => None,
                        })
                        .unwrap_or(0.0);
                    let energy = power * dt / 3600.0;
                    self.discharged_wh_total += energy;
                    self.accumulate_session(&previous, &sample, energy);
                    if !screen_on {
                        standby_wh = energy;
                        standby_percent = (previous.percent - sample.percent).max(0.0);
                    }
                } else if sample.charging {
                    self.accumulate_session(&previous, &sample, 0.0);
                    if sample.percent >= 99.5 && previous.percent < 99.5 {
                        charged_to_full = 1;
                    }
                } else {
                    self.close_session(sample.at);
                }
            }
        }

        let daily = self.daily.entry(day).or_insert_with(|| DailyBattery {
            day,
            ..Default::default()
        });
        if let Some(health) = sample.health_pct {
            // One health point per day (BAT-02).
            daily.health_pct.get_or_insert(health);
        }
        if let Some(limit) = sample.charge_limit {
            // BAT-06: record that a charge limit was in use that day.
            daily.charge_limit_applied = true;
            daily.charge_limit_min = Some(daily.charge_limit_min.map_or(limit, |v| v.min(limit)));
        }
        if let Some(temp) = sample.temp_c {
            daily.temp_min = Some(daily.temp_min.map_or(temp, |v| v.min(temp)));
            daily.temp_max = Some(daily.temp_max.map_or(temp, |v| v.max(temp)));
            daily.temp_sum += temp;
            daily.temp_count += 1;
        }
        daily.minutes_above_80 += minutes_above_80;
        daily.standby_wh += standby_wh;
        daily.standby_percent += standby_percent;
        daily.charged_to_full += charged_to_full;

        self.last = Some(sample.clone());
        self.samples.push(sample);
        if self.samples.len() > self.max_samples {
            let excess = self.samples.len() - self.max_samples;
            self.samples.drain(0..excess);
        }
    }

    fn accumulate_session(&mut self, previous: &BatterySample, sample: &BatterySample, energy_wh: f64) {
        let kind = if sample.charging {
            SessionKind::Charge
        } else {
            SessionKind::Discharge
        };
        match self.open_session.as_mut() {
            Some(session) if session.kind == kind => {
                session.end = sample.at;
                session.end_pct = sample.percent;
                session.energy_wh += energy_wh;
                let seconds = session.end.saturating_sub(session.start).max(1) as f64;
                session.avg_power_w = session.energy_wh / (seconds / 3600.0);
            }
            _ => {
                self.close_session(previous.at);
                self.open_session = Some(Session {
                    kind,
                    start: previous.at,
                    end: sample.at,
                    start_pct: previous.percent,
                    end_pct: sample.percent,
                    energy_wh,
                    avg_power_w: 0.0,
                    start_estimate_secs: previous.remaining_est_secs,
                });
            }
        }
    }

    fn close_session(&mut self, at: u64) {
        if let Some(mut session) = self.open_session.take() {
            session.end = at;
            let seconds = session.end.saturating_sub(session.start).max(1) as f64;
            session.avg_power_w = session.energy_wh / (seconds / 3600.0);
            if session.end > session.start {
                self.sessions.push(session);
            }
        }
    }

    /// Close an open session (daemon shutdown or display off).
    pub fn finish(&mut self) {
        if let Some(last) = &self.last {
            let at = last.at;
            self.close_session(at);
        }
    }

    /// Add energy used by one app (D10 sampling; 1-minute to 1-day rollup).
    pub fn record_app_energy(&mut self, at: u64, app: impl Into<String>, energy_wh: f64) {
        self.app_energy.push_back(AppEnergy {
            at,
            app: app.into(),
            energy_wh,
        });
        let cutoff = at.saturating_sub(7 * DAY_SECS);
        while self
            .app_energy
            .front()
            .map(|entry| entry.at < cutoff)
            .unwrap_or(false)
        {
            self.app_energy.pop_front();
        }
    }

    /// Timestamp of the most recent sample, if any.
    pub fn last_sample_at(&self) -> Option<u64> {
        self.samples.last().map(|sample| sample.at)
    }

    /// Most recent timestamp from samples or per-app energy entries.
    pub fn latest_activity_at(&self) -> Option<u64> {
        let sample = self.samples.last().map(|sample| sample.at).unwrap_or(0);
        let app = self.app_energy.back().map(|entry| entry.at).unwrap_or(0);
        let latest = sample.max(app);
        (latest > 0).then_some(latest)
    }

    pub fn cycle_count(&self) -> Option<u32> {
        self.samples.iter().rev().find_map(|s| s.cycle_count)
    }

    pub fn health_percent(&self) -> Option<f32> {
        self.samples.iter().rev().find_map(|s| s.health_pct)
    }

    /// BAT-03: total discharged energy divided by full capacity, labelled
    /// "Estimate" by the caller.
    pub fn estimated_cycles(&self) -> Option<f64> {
        let full = self
            .samples
            .iter()
            .rev()
            .find_map(|s| s.energy_full_wh)
            .filter(|full| *full > 0.0)?;
        Some(self.discharged_wh_total / full as f64)
    }

    /// One health point per day (BAT-02), oldest first.
    pub fn health_trend(&self) -> Vec<(i64, f32)> {
        self.daily
            .values()
            .filter_map(|d| d.health_pct.map(|h| (d.day, h)))
            .collect()
    }

    pub fn temperature_history(&self) -> Vec<(i64, f32, f32, f32)> {
        self.daily
            .values()
            .filter_map(|d| {
                Some((
                    d.day,
                    d.temp_min?,
                    d.temp_max?,
                    d.temp_avg()?,
                ))
            })
            .collect()
    }

    pub fn standby_drain(&self, day: i64) -> Option<&DailyBattery> {
        self.daily.get(&day)
    }

    /// App energy over the last `days`, highest first (BAT-08).
    pub fn energy_by_app(&self, now: u64, days: u64) -> Vec<(String, f64)> {
        self.energy_by_app_between(now.saturating_sub(days * DAY_SECS), now)
    }

    /// App energy inside a closed period, highest first (BAT-08, BAT-10).
    pub fn energy_by_app_between(&self, from: u64, to: u64) -> Vec<(String, f64)> {
        let mut totals: BTreeMap<String, f64> = BTreeMap::new();
        for entry in &self.app_energy {
            if entry.at >= from && entry.at <= to {
                *totals.entry(entry.app.clone()).or_insert(0.0) += entry.energy_wh;
            }
        }
        let mut rows: Vec<(String, f64)> = totals.into_iter().collect();
        rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        rows
    }

    /// Closed sessions that overlap [from, to], oldest first (BAT-04).
    pub fn sessions_between(&self, from: u64, to: u64) -> Vec<&Session> {
        self.sessions
            .iter()
            .filter(|session| session.end >= from && session.start <= to)
            .collect()
    }

    /// Daily aggregates inside [from, to], oldest first (BAT-02/05/06/09).
    pub fn daily_between(&self, from: u64, to: u64) -> Vec<&DailyBattery> {
        let first = (from / DAY_SECS) as i64;
        let last = (to / DAY_SECS) as i64;
        self.daily
            .range(first..=last)
            .map(|(_, daily)| daily)
            .collect()
    }

    /// Oldest timestamp the store still holds (samples, sessions or daily).
    pub fn earliest_activity_at(&self) -> Option<u64> {
        let sample = self.samples.first().map(|sample| sample.at);
        let session = self.sessions.first().map(|session| session.start);
        let daily = self.daily.keys().next().map(|day| *day as u64 * DAY_SECS);
        [sample, session, daily].into_iter().flatten().min()
    }

    /// Most recent recorded sample.
    pub fn latest_sample(&self) -> Option<&BatterySample> {
        self.samples.last()
    }

    /// Text report for export (BAT-10 style); missing values are explicit.
    pub fn report(&self) -> String {
        let mut out = String::from("AetherOS battery report\n======================\n");
        match self.cycle_count() {
            Some(cycles) => out.push_str(&format!("Cycle count: {cycles} (reported by battery)\n")),
            None => out.push_str("Cycle count: Not reported by this battery\n"),
        }
        if let Some(cycles) = self.estimated_cycles() {
            out.push_str(&format!("Estimated cycles: {cycles:.1} (Estimate)\n"));
        }
        match self.health_percent() {
            Some(health) => out.push_str(&format!("Battery health: {health:.1}%\n")),
            None => out.push_str("Battery health: Not reported by this battery\n"),
        }
        out.push_str(&format!("Recorded sessions: {}\n", self.sessions.len()));
        out.push_str(&format!("Days of history: {}\n", self.daily.len()));
        let top = self.energy_by_app(
            self.samples.last().map(|s| s.at).unwrap_or(0),
            7,
        );
        if top.is_empty() {
            out.push_str("Energy by app: no samples yet\n");
        } else {
            out.push_str("Energy by app (last 7 days):\n");
            for (app, wh) in top.iter().take(10) {
                out.push_str(&format!("  {app}: {wh:.2} Wh\n"));
            }
        }
        out
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, text)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: u64, percent: f32, charging: bool, rate: f32, energy: f32) -> BatterySample {
        BatterySample {
            at,
            percent,
            charging,
            source: if charging {
                PowerSource::Ac
            } else {
                PowerSource::Battery
            },
            rate_w: Some(rate),
            temp_c: Some(30.0),
            health_pct: Some(88.0),
            cycle_count: Some(120),
            energy_now_wh: Some(energy),
            energy_full_wh: Some(53.2),
            remaining_est_secs: Some(4 * 3600),
            charge_limit: None,
        }
    }

    #[test]
    fn cycle_count_is_reported() {
        let mut store = BatteryAnalytics::new(100);
        store.observe(sample(1000, 80.0, false, 10.0, 42.0), true);
        assert_eq!(store.cycle_count(), Some(120));
    }

    #[test]
    fn health_has_one_point_per_day() {
        let mut store = BatteryAnalytics::new(100);
        for hour in 0..5u64 {
            store.observe(sample(hour * 3600, 80.0, false, 10.0, 42.0), true);
        }
        let trend = store.health_trend();
        assert_eq!(trend.len(), 1);
        assert!((trend[0].1 - 88.0).abs() < 1e-4);
    }

    #[test]
    fn discharge_session_tracks_percentage() {
        let mut store = BatteryAnalytics::new(100);
        let start = 10_000;
        for minute in 0..60u64 {
            let percent = 80.0 - minute as f32 * 0.5;
            store.observe(
                sample(start + minute * 60, percent, false, 10.0, 42.0),
                true,
            );
        }
        store.finish();
        let session = store.session().expect("session");
        assert_eq!(session.kind, SessionKind::Discharge);
        assert!((session.start_pct - 80.0).abs() < 0.6);
        assert!((session.end_pct - 50.5).abs() < 0.6);
        assert!(session.energy_wh > 8.0 && session.energy_wh < 10.0);
    }

    #[test]
    fn standby_drain_accumulates_when_screen_off() {
        let mut store = BatteryAnalytics::new(200);
        let start = 1_000_000;
        // Sample every 5 minutes for 8 hours (real cadence; gaps stay gaps).
        for step in 0..96u64 {
            let percent = 80.0 - (step as f32) / 12.0;
            store.observe(
                sample(start + step * 300, percent, false, 5.0, 42.0),
                false,
            );
        }
        let day = (start / DAY_SECS) as i64;
        let daily = store.standby_drain(day).expect("daily");
        assert!((daily.standby_percent - 7.0).abs() < 1.0);
        assert!(daily.standby_wh > 30.0);
    }

    #[test]
    fn energy_by_app_ranks_the_top_consumer() {
        let mut store = BatteryAnalytics::new(10);
        let now = 500_000;
        store.record_app_energy(now, "org.example.Browser", 12.0);
        store.record_app_energy(now, "org.example.Mail", 3.0);
        store.record_app_energy(now, "org.example.Browser", 6.0);
        let rows = store.energy_by_app(now, 1);
        assert_eq!(rows[0].0, "org.example.Browser");
        assert!((rows[0].1 - 18.0).abs() < 1e-6);
    }

    #[test]
    fn estimated_cycles_uses_discharged_energy() {
        let mut store = BatteryAnalytics::new(100);
        let start = 10_000;
        for minute in 0..120u64 {
            store.observe(
                sample(start + minute * 60, 80.0 - minute as f32 * 0.1, false, 10.0, 42.0),
                true,
            );
        }
        let estimate = store.estimated_cycles().expect("estimate");
        assert!(estimate > 0.0);
    }

    #[test]
    fn temperature_history_has_daily_min_max_avg() {
        let mut store = BatteryAnalytics::new(100);
        let mut first = sample(1000, 80.0, false, 10.0, 42.0);
        first.temp_c = Some(28.0);
        let mut second = sample(2000, 79.0, false, 10.0, 41.0);
        second.temp_c = Some(32.0);
        store.observe(first, true);
        store.observe(second, true);
        let history = store.temperature_history();
        assert_eq!(history.len(), 1);
        assert!((history[0].1 - 28.0).abs() < 1e-4);
        assert!((history[0].2 - 32.0).abs() < 1e-4);
        assert!((history[0].3 - 30.0).abs() < 1e-4);
    }

    #[test]
    fn report_labels_missing_and_estimates() {
        let store = BatteryAnalytics::new(10);
        let report = store.report();
        assert!(report.contains("Not reported by this battery"));
        let mut store = BatteryAnalytics::new(10);
        store.observe(sample(1000, 80.0, false, 10.0, 42.0), true);
        let report = store.report();
        assert!(report.contains("Cycle count: 120"));
        assert!(report.contains("(Estimate)"));
    }

    #[test]
    fn save_and_load_round_trip() {
        let mut store = BatteryAnalytics::new(100);
        store.observe(sample(1000, 80.0, false, 10.0, 42.0), true);
        let dir = std::env::temp_dir().join(format!("aether-analytics-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("battery.json");
        store.save(&path).unwrap();
        let loaded = BatteryAnalytics::load(&path).unwrap();
        assert_eq!(loaded.samples.len(), 1);
        assert_eq!(loaded.cycle_count(), Some(120));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_store_without_the_new_fields_still_loads() {
        // A store written before BAT-06/BAT-07 fields and retention existed.
        let json = r#"{
            "samples": [{
                "at": 1000, "percent": 80.0, "charging": false, "source": "battery",
                "rate_w": 10.0, "temp_c": 31.0, "health_pct": 88.0, "cycle_count": 120,
                "energy_now_wh": 42.0, "energy_full_wh": 53.2
            }],
            "sessions": [{
                "kind": "discharge", "start": 1000, "end": 2000, "start_pct": 80.0,
                "end_pct": 70.0, "energy_wh": 10.0, "avg_power_w": 36.0
            }],
            "daily": {"0": {"day": 0, "health_pct": null, "temp_min": null,
                "temp_max": null, "temp_sum": 31.0, "temp_count": 1,
                "standby_wh": 0.0, "standby_percent": 0.0,
                "minutes_above_80": 0, "charged_to_full": 0}},
            "app_energy": [],
            "discharged_wh_total": 10.0,
            "max_samples": 10
        }"#;
        let dir = std::env::temp_dir().join(format!("aether-analytics-old-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("battery.json");
        fs::write(&path, json).unwrap();
        let loaded = BatteryAnalytics::load(&path).unwrap();
        assert_eq!(loaded.session_retention_days(), CORE_SESSION_RETENTION_DAYS);
        assert_eq!(loaded.samples[0].remaining_est_secs, None);
        assert_eq!(loaded.samples[0].charge_limit, None);
        assert_eq!(loaded.sessions[0].start_estimate_secs, None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_applies_the_configured_window() {
        let now = 200 * DAY_SECS;
        let mut store = BatteryAnalytics::new(10);
        for age in [40u64, 10] {
            let start = now - age * DAY_SECS;
            store.sessions.push(Session {
                kind: SessionKind::Discharge,
                start,
                end: start + 3600,
                start_pct: 80.0,
                end_pct: 60.0,
                energy_wh: 20.0,
                avg_power_w: 20.0,
                start_estimate_secs: None,
            });
        }
        assert_eq!(store.prune(now), 1);
        assert_eq!(store.sessions.len(), 1);

        // With Pack F the 40-day session would have survived.
        let mut store = BatteryAnalytics::new(10);
        store.set_session_retention_days(PACK_F_SESSION_RETENTION_DAYS);
        let start = now - 40 * DAY_SECS;
        store.sessions.push(Session {
            kind: SessionKind::Discharge,
            start,
            end: start + 3600,
            start_pct: 80.0,
            end_pct: 60.0,
            energy_wh: 20.0,
            avg_power_w: 20.0,
            start_estimate_secs: None,
        });
        assert_eq!(store.prune(now), 0);
        assert_eq!(store.sessions.len(), 1);
    }
}

impl BatteryAnalytics {
    /// Convenience for tests/UI: the most recent closed session.
    pub fn session(&self) -> Option<&Session> {
        self.sessions.last()
    }
}
