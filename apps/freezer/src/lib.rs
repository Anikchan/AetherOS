//! Kuttu-OS app freezer (`kuttu-freezer`, P1 process management).
//!
//! iOS suspends an app that is open but not in use: its state stays in RAM (so
//! returning to it is instant) while its CPU time drops to zero. This crate is
//! the Linux equivalent on the cgroup v2 hierarchy the kernel already exposes
//! (P1-T01):
//!
//! ```text
//! /sys/fs/cgroup/kuttu-apps/<app-id>/cgroup.procs   (the app's pids)
//! /sys/fs/cgroup/kuttu-apps/<app-id>/cgroup.freeze   (1 = frozen, 0 = running)
//! ```
//!
//! The shell adopts each child it starts (`kuttu-freezer adopt <id> <pid>`),
//! tells the daemon which app the user is looking at (`kuttu-freezer active
//! <id>`), and the daemon freezes an app once it has been neither focused nor
//! active for [`Config::idle_secs`] (120 s by default). Focusing an app thaws
//! it before anything else happens, so resume is immediate.
//!
//! Policy rules, all enforced here so they are unit-testable:
//!
//! * [`PROTECTED_IDS`] (shell, compositor, greeter, session, the daemon) are
//!   never adopted into a freezer cgroup and never frozen.
//! * The focused app is never frozen, not even manually.
//! * An unwritable cgroup is reported once and the app is marked
//!   `unfreezable`; the tick loop never retries it. A focus or manual command
//!   clears that mark so an operator can retry after fixing permissions.
//! * Every state change is one marker line:
//!   `KUTTU_FREEZER: app=<id> pid=<n> state=frozen|thawed reason=idle|focus|manual`.
//!
//! The clock is a plain `now` in seconds handed in by the caller, so tests
//! drive a whole idle window without sleeping.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

/// Prefix of every marker line the daemon prints.
pub const LOG_PREFIX: &str = "KUTTU_FREEZER";
/// Default cgroup subtree for adopted apps.
pub const DEFAULT_ROOT: &str = "/sys/fs/cgroup/kuttu-apps";
/// Idle window before a background app is frozen (owner requirement, 120 s).
pub const DEFAULT_IDLE_SECS: u64 = 120;
/// How often the daemon re-evaluates the idle policy.
pub const DEFAULT_TICK_MS: u64 = 500;
/// Control socket; `/run` is tmpfs and owned by the freezer unit.
pub const DEFAULT_SOCKET: &str = "/run/kuttu-freezer/freezer.sock";
/// Compositor journal the focus markers are read from (kuttu-session.service).
pub const DEFAULT_JOURNAL: &str = "/var/log/kuttu/compositor.log";

/// Opt-out for hosts and tests that have no cgroup v2 (read by both sides).
pub const DISABLE_ENV: &str = "KUTTU_FREEZER_DISABLE";
pub const ROOT_ENV: &str = "KUTTU_FREEZER_CGROUP_ROOT";
pub const IDLE_ENV: &str = "KUTTU_FREEZER_IDLE_SECS";
pub const TICK_ENV: &str = "KUTTU_FREEZER_TICK_MS";
pub const SOCKET_ENV: &str = "KUTTU_FREEZER_SOCKET";
pub const JOURNAL_ENV: &str = "KUTTU_FREEZER_JOURNAL";
/// Pseudo-filesystem root for pid liveness (tests/CLI); `/proc` by default.
pub const PROC_ENV: &str = "KUTTU_FREEZER_PROC";

/// Ids that must never enter a freezer cgroup: the desktop itself, its login
/// path and the daemon. Matched exactly, like launcher ids.
pub const PROTECTED_IDS: &[&str] = &[
    "kuttu-shell",
    "kuttu-shell-host",
    "kuttu-compositor",
    "kuttu-greeter",
    "kuttu-session",
    "kuttu-session-rescue",
    "kuttu-session-failsafe",
    "kuttu-freezer",
];

/// Runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Directory the per-app cgroup dirs live in (`cgroup.freeze` siblings).
    pub root: PathBuf,
    /// Idle window before a non-focused app is frozen.
    pub idle_secs: u64,
    /// Control socket for the shell and the Activity Manager CLI.
    pub socket: PathBuf,
    /// Compositor journal carrying `KUTTU_COMPOSITOR_SEAT_FOCUS` markers.
    pub journal: PathBuf,
    /// Policy re-evaluation interval.
    pub tick: Duration,
    /// Pseudo-filesystem root used for process liveness (`/proc` on the
    /// device). Tests point it at a temp dir so fake pids stay deterministic
    /// and `prune_dead` does not accidentally see real CI processes.
    pub proc_root: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: PathBuf::from(DEFAULT_ROOT),
            idle_secs: DEFAULT_IDLE_SECS,
            socket: PathBuf::from(DEFAULT_SOCKET),
            journal: PathBuf::from(DEFAULT_JOURNAL),
            tick: Duration::from_millis(DEFAULT_TICK_MS),
            proc_root: PathBuf::from("/proc"),
        }
    }
}

impl Config {
    /// Defaults with the environment overrides the unit and the tests set.
    pub fn from_env() -> Config {
        let defaults = Config::default();
        Config {
            root: std::env::var_os(ROOT_ENV)
                .map(PathBuf::from)
                .unwrap_or(defaults.root),
            idle_secs: parse_env_secs(IDLE_ENV).unwrap_or(defaults.idle_secs),
            socket: std::env::var_os(SOCKET_ENV)
                .map(PathBuf::from)
                .unwrap_or(defaults.socket),
            journal: std::env::var_os(JOURNAL_ENV)
                .map(PathBuf::from)
                .unwrap_or(defaults.journal),
            tick: parse_env_secs(TICK_ENV)
                .map(Duration::from_millis)
                .unwrap_or(defaults.tick),
            proc_root: std::env::var_os(PROC_ENV)
                .map(PathBuf::from)
                .unwrap_or(defaults.proc_root),
        }
    }

    /// Test/CLI convenience: the same defaults under a fake cgroup root.
    pub fn at_root(root: impl Into<PathBuf>) -> Config {
        Config {
            root: root.into(),
            ..Config::default()
        }
    }
}

fn parse_env_secs(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Why a freeze or thaw happened (the `reason=` marker field).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Idle,
    Focus,
    Manual,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Idle => "idle",
            Reason::Focus => "focus",
            Reason::Manual => "manual",
        }
    }
}

/// What the Activity Manager shows for one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStatus {
    pub id: String,
    pub pids: Vec<u32>,
    /// `frozen`, `active` or `unfreezable` (cgroup writes failed).
    pub state: &'static str,
    pub focused: bool,
    /// Seconds since the last activity signal (0 for a frozen app).
    pub idle_secs: u64,
}

#[derive(Debug)]
struct AppRecord {
    pids: Vec<u32>,
    last_activity: u64,
    frozen: bool,
    unfreezable: bool,
    /// Last `/proc/<pid>/stat` CPU total per pid, for the activity check.
    cpu: BTreeMap<u32, u64>,
}

impl AppRecord {
    fn new(pid: u32, now: u64) -> Self {
        Self {
            pids: vec![pid],
            last_activity: now,
            frozen: false,
            unfreezable: false,
            cpu: BTreeMap::new(),
        }
    }

    fn first_pid(&self) -> u32 {
        self.pids.first().copied().unwrap_or(0)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FreezeError {
    #[error("invalid app id '{0}'")]
    InvalidId(String),
    #[error("'{0}' is protected and is never frozen")]
    Protected(String),
    #[error("unknown app '{0}'")]
    Unknown(String),
    #[error("'{0}' has focus and cannot be frozen")]
    Focused(String),
    #[error("cgroup {action} for '{id}' failed: {source}")]
    Cgroup {
        id: String,
        action: &'static str,
        #[source]
        source: io::Error,
    },
}

/// `KUTTU_FREEZER: app=<id> pid=<n> state=<state> reason=<reason>`.
pub fn marker(id: &str, pid: u32, state: &str, reason: &str) -> String {
    format!("{LOG_PREFIX}: app={id} pid={pid} state={state} reason={reason}")
}

/// Error marker for an app the daemon could not manage.
pub fn error_marker(id: &str, pid: u32, reason: &str, error: &str) -> String {
    format!("{LOG_PREFIX}: app={id} pid={pid} state=error reason={reason} error={error}")
}

/// Launcher ids are `kuttu-files` style: no separators that could escape the
/// cgroup subtree or the line protocol.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn is_protected(id: &str) -> bool {
    PROTECTED_IDS.contains(&id)
}

/// The in-memory policy plus the cgroup writes. One instance lives in the
/// daemon; tests drive it directly.
#[derive(Debug)]
pub struct Freezer {
    config: Config,
    apps: BTreeMap<String, AppRecord>,
    focused: Option<String>,
}

impl Freezer {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            apps: BTreeMap::new(),
            focused: None,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn focused(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    fn app_dir(&self, id: &str) -> PathBuf {
        self.config.root.join(id)
    }

    /// Place a freshly spawned app process in its cgroup and mark it active.
    ///
    /// Adoption is only cgroup membership. The shell follows every adopt with
    /// [`Freezer::activate`], because launching or raising an app is also the
    /// focus signal; keeping the two separate means a failed adopt cannot rob
    /// the focused app of its protection.
    pub fn adopt(&mut self, id: &str, pid: u32, now: u64) -> Result<String, FreezeError> {
        validate(id)?;
        if is_protected(id) {
            return Err(FreezeError::Protected(id.to_string()));
        }
        let dir = self.app_dir(id);
        fs::create_dir_all(&dir).map_err(|source| FreezeError::Cgroup {
            id: id.to_string(),
            action: "mkdir",
            source,
        })?;
        fs::write(dir.join("cgroup.procs"), format!("{pid}\n")).map_err(|source| {
            FreezeError::Cgroup {
                id: id.to_string(),
                action: "adopt",
                source,
            }
        })?;
        let record = self
            .apps
            .entry(id.to_string())
            .or_insert_with(|| AppRecord::new(pid, now));
        if !record.pids.contains(&pid) {
            record.pids.push(pid);
        }
        record.last_activity = now;
        record.unfreezable = false;
        Ok(marker(id, pid, "adopted", "spawn"))
    }

    /// The user returned to `id`: take focus, thaw it if it was frozen, and
    /// reset its idle clock. Unknown ids are remembered as focus so a later
    /// adopt does not immediately hand focus elsewhere.
    pub fn activate(&mut self, id: &str, now: u64) -> Result<Option<String>, FreezeError> {
        validate(id)?;
        if is_protected(id) {
            // Focusing the shell/compositor is normal; nothing to manage.
            return Ok(None);
        }
        self.focused = Some(id.to_string());
        let dir = self.app_dir(id);
        let Some(record) = self.apps.get_mut(id) else {
            return Ok(None);
        };
        record.last_activity = now;
        record.unfreezable = false;
        if !record.frozen {
            return Ok(None);
        }
        let pid = record.first_pid();
        write_freeze(&dir, false).map_err(|source| FreezeError::Cgroup {
            id: id.to_string(),
            action: "thaw",
            source,
        })?;
        record.frozen = false;
        Ok(Some(marker(id, pid, "thawed", Reason::Focus.as_str())))
    }

    /// Freeze one app now (Activity Manager or the idle policy). Returns the
    /// marker line; a focused app is refused, not silently frozen.
    pub fn freeze(&mut self, id: &str, now: u64, reason: Reason) -> Result<String, FreezeError> {
        validate(id)?;
        if is_protected(id) {
            return Err(FreezeError::Protected(id.to_string()));
        }
        if self.focused.as_deref() == Some(id) {
            return Err(FreezeError::Focused(id.to_string()));
        }
        let dir = self.app_dir(id);
        let Some(record) = self.apps.get_mut(id) else {
            return Err(FreezeError::Unknown(id.to_string()));
        };
        let pid = record.first_pid();
        if record.frozen {
            return Ok(marker(id, pid, "frozen", reason.as_str()));
        }
        write_freeze(&dir, true).map_err(|source| FreezeError::Cgroup {
            id: id.to_string(),
            action: "freeze",
            source,
        })?;
        record.frozen = true;
        record.unfreezable = false;
        record.last_activity = now;
        Ok(marker(id, pid, "frozen", reason.as_str()))
    }

    /// Thaw one app now. Thawing an app that is not frozen is a no-op marker,
    /// so the Activity Manager button is idempotent.
    pub fn thaw(&mut self, id: &str, now: u64, reason: Reason) -> Result<String, FreezeError> {
        validate(id)?;
        if is_protected(id) {
            return Err(FreezeError::Protected(id.to_string()));
        }
        let dir = self.app_dir(id);
        let Some(record) = self.apps.get_mut(id) else {
            return Err(FreezeError::Unknown(id.to_string()));
        };
        let pid = record.first_pid();
        record.last_activity = now;
        record.unfreezable = false;
        if !record.frozen {
            return Ok(marker(id, pid, "thawed", reason.as_str()));
        }
        write_freeze(&dir, false).map_err(|source| FreezeError::Cgroup {
            id: id.to_string(),
            action: "thaw",
            source,
        })?;
        record.frozen = false;
        Ok(marker(id, pid, "thawed", reason.as_str()))
    }

    /// Re-evaluate the idle policy. Returns the marker lines to print; the
    /// caller only decides when (and how often) to run it.
    pub fn tick(&mut self, now: u64) -> Vec<String> {
        let mut events = Vec::new();
        self.observe_cpu(now);
        let root = self.config.root.clone();
        let idle = self.config.idle_secs;
        let focused = self.focused.clone();
        for (id, record) in self.apps.iter_mut() {
            if record.frozen || record.unfreezable {
                continue;
            }
            if focused.as_deref() == Some(id.as_str()) {
                continue;
            }
            if now.saturating_sub(record.last_activity) < idle {
                continue;
            }
            let pid = record.first_pid();
            match write_freeze(&root.join(id), true) {
                Ok(()) => {
                    record.frozen = true;
                    events.push(marker(id, pid, "frozen", Reason::Idle.as_str()));
                }
                Err(error) => {
                    // Report once, then leave the app alone: a read-only or
                    // missing cgroup must not become a per-tick error loop.
                    record.unfreezable = true;
                    events.push(error_marker(
                        id,
                        pid,
                        "unwritable-cgroup",
                        &error.to_string(),
                    ));
                }
            }
        }
        self.prune_dead(&mut events);
        events
    }

    /// Treat CPU time growth as activity, so a background app that is really
    /// working (a download, a render queue) is not frozen out from under the
    /// user. Linux-only: elsewhere `/proc` does not exist and this is a no-op.
    fn observe_cpu(&mut self, now: u64) {
        for record in self.apps.values_mut() {
            if record.frozen {
                continue;
            }
            let mut busy = false;
            for pid in &record.pids {
                let Some(total) = cpu_ticks(*pid) else {
                    continue;
                };
                if let Some(previous) = record.cpu.insert(*pid, total) {
                    if total > previous {
                        busy = true;
                    }
                }
            }
            if busy {
                record.last_activity = now;
            }
        }
    }

    /// Drop apps whose processes are gone (closed windows), so a frozen cgroup
    /// never outlives its app and stale focus cannot pin the old app forever.
    fn prune_dead(&mut self, events: &mut Vec<String>) {
        if !proc_available(&self.config.proc_root) {
            return;
        }
        let root = self.config.root.clone();
        let proc_root = self.config.proc_root.clone();
        let mut dead = Vec::new();
        for (id, record) in self.apps.iter_mut() {
            record.pids.retain(|pid| pid_alive(&proc_root, *pid));
            if record.pids.is_empty() {
                dead.push(id.clone());
            }
        }
        for id in dead {
            self.apps.remove(&id);
            let _ = fs::remove_dir(root.join(&id));
            if self.focused.as_deref() == Some(id.as_str()) {
                self.focused = None;
                events.push(error_marker(&id, 0, "exited", "process gone"));
            }
        }
    }

    /// Daemon state for the CLI (focused flag and idle age included).
    pub fn status(&self, now: u64) -> Vec<AppStatus> {
        self.apps
            .iter()
            .map(|(id, record)| AppStatus {
                id: id.clone(),
                pids: record.pids.clone(),
                state: if record.frozen {
                    "frozen"
                } else if record.unfreezable {
                    "unfreezable"
                } else {
                    "active"
                },
                focused: self.focused.as_deref() == Some(id.as_str()),
                idle_secs: if record.frozen {
                    0
                } else {
                    now.saturating_sub(record.last_activity)
                },
            })
            .collect()
    }
}

impl Freezer {
    /// The compositor reported that no application window has the keyboard
    /// (a layer surface such as the dock, the launcher or the menu bar took
    /// focus, or focus went to nothing). The app is no longer on screen, so
    /// the idle window starts counting for it again.
    ///
    /// Returns true when that changed anything. Activity timestamps are left
    /// alone: clearing focus must not look like user activity.
    pub fn clear_focus(&mut self) -> bool {
        self.focused.take().is_some()
    }
}

/// True when a compositor journal line says no app window is focused.
///
/// `SeatHandler::focus_changed` prints `KUTTU_COMPOSITOR_SEAT_FOCUS:` with
/// `surface=exclusive|on_demand layer=<namespace>` for a layer surface,
/// `surface=none` when nothing has focus, and `surface=yes` when an
/// application toplevel has it. Only the first two mean "no app is on screen";
/// `surface=yes` keeps the app the shell last activated.
pub fn marker_clears_app_focus(line: &str) -> bool {
    let Some(rest) = line.trim().strip_prefix("KUTTU_COMPOSITOR_SEAT_FOCUS:") else {
        return false;
    };
    let rest = rest.trim_start();
    rest.starts_with("surface=exclusive")
        || rest.starts_with("surface=on_demand")
        || rest.starts_with("surface=none")
}

fn validate(id: &str) -> Result<(), FreezeError> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(FreezeError::InvalidId(id.to_string()))
    }
}

/// Write `1`/`0` to the app's `cgroup.freeze` and read it back. The read-back
/// is what proves the kernel accepted the state; a write that "succeeds" on a
/// read-only layer must not be reported as frozen.
fn write_freeze(dir: &Path, freeze: bool) -> io::Result<()> {
    let path = dir.join("cgroup.freeze");
    let want = if freeze { "1" } else { "0" };
    fs::write(&path, format!("{want}\n"))?;
    let got = fs::read_to_string(&path)?;
    if got.trim() != want {
        return Err(io::Error::other(format!(
            "{} reads back '{}' after writing '{want}'",
            path.display(),
            got.trim()
        )));
    }
    Ok(())
}

fn proc_available(root: &Path) -> bool {
    root.join("self").exists()
}

fn pid_alive(root: &Path, pid: u32) -> bool {
    root.join(pid.to_string()).exists()
}

/// utime + stime from `/proc/<pid>/stat`, in clock ticks.
#[cfg(target_os = "linux")]
fn cpu_ticks(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is parenthesised and may contain spaces: split after
    // the last ')' so the remaining fields are positional from field 3.
    let rest = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

#[cfg(not(target_os = "linux"))]
fn cpu_ticks(_pid: u32) -> Option<u64> {
    None
}

/// Direct cgroup write for the CLI's offline fallback (daemon not running, or
/// a manual device check). The daemon path enforces focus protection; this one
/// cannot, which the CLI prints. Returns the marker line.
pub fn set_frozen(root: &Path, id: &str, freeze: bool) -> Result<String, FreezeError> {
    validate(id)?;
    if is_protected(id) {
        return Err(FreezeError::Protected(id.to_string()));
    }
    let dir = root.join(id);
    if !dir.is_dir() {
        return Err(FreezeError::Unknown(id.to_string()));
    }
    let pid = fs::read_to_string(dir.join("cgroup.procs"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.trim().parse::<u32>().ok())
        })
        .unwrap_or(0);
    write_freeze(&dir, freeze).map_err(|source| FreezeError::Cgroup {
        id: id.to_string(),
        action: if freeze { "freeze" } else { "thaw" },
        source,
    })?;
    Ok(marker(
        id,
        pid,
        if freeze { "frozen" } else { "thawed" },
        Reason::Manual.as_str(),
    ))
}

/// Read `cgroup.freeze` / `cgroup.procs` from every app dir under `root`. This
/// is the CLI's view when the daemon is not running (and after a daemon
/// restart), so a frozen app is never invisible.
pub fn scan_root(root: &Path) -> Vec<AppStatus> {
    let mut apps = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return apps;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if !is_valid_id(&id) {
            continue;
        }
        let dir = entry.path();
        let frozen = fs::read_to_string(dir.join("cgroup.freeze"))
            .map(|value| value.trim() == "1")
            .unwrap_or(false);
        let pids = fs::read_to_string(dir.join("cgroup.procs"))
            .map(|text| {
                text.lines()
                    .filter_map(|line| line.trim().parse::<u32>().ok())
                    .collect()
            })
            .unwrap_or_default();
        apps.push(AppStatus {
            id,
            pids,
            state: if frozen { "frozen" } else { "active" },
            focused: false,
            idle_secs: 0,
        });
    }
    apps.sort_by(|a, b| a.id.cmp(&b.id));
    apps
}

/// `KUTTU_FREEZER` status JSON for the Activity Manager.
pub fn render_json(apps: &[AppStatus], config: &Config, focused: Option<&str>) -> String {
    let apps: Vec<_> = apps
        .iter()
        .map(|app| {
            json!({
                "id": app.id,
                "pids": app.pids,
                "state": app.state,
                "focused": app.focused,
                "idle_secs": app.idle_secs,
            })
        })
        .collect();
    json!({
        "root": config.root.display().to_string(),
        "idle_secs": config.idle_secs,
        "focused": focused,
        "apps": apps,
    })
    .to_string()
}

/// Human-readable status (one line per app), used when `--json` is absent.
pub fn render_text(apps: &[AppStatus], config: &Config, focused: Option<&str>) -> String {
    let mut out = format!(
        "root={} idle={}s focused={}\n",
        config.root.display(),
        config.idle_secs,
        focused.unwrap_or("none")
    );
    if apps.is_empty() {
        out.push_str("no apps\n");
        return out;
    }
    for app in apps {
        let pids = app
            .pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&format!(
            "{} state={} focused={} idle={}s pids={}\n",
            app.id,
            app.state,
            app.focused,
            app.idle_secs,
            if pids.is_empty() { "none" } else { &pids }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuttu-freezer-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp cgroup root");
        dir
    }

    fn config(root: &Path) -> Config {
        Config {
            root: root.to_path_buf(),
            idle_secs: 120,
            socket: root.join("freezer.sock"),
            journal: root.join("compositor.log"),
            tick: Duration::from_millis(10),
            // No `proc/self` under the temp root, so `prune_dead` is inert and
            // the fake pids below stay deterministic on every host. The prune
            // path has its own test with a fake proc root.
            proc_root: root.join("proc"),
        }
    }

    fn read_freeze(root: &Path, id: &str) -> String {
        fs::read_to_string(root.join(id).join("cgroup.freeze"))
            .expect("cgroup.freeze written")
            .trim()
            .to_string()
    }

    #[test]
    fn idle_app_freezes_after_the_window_and_focus_thaws_it() {
        let root = temp_root("idle");
        let mut freezer = Freezer::new(config(&root));
        let adopted = freezer.adopt("kuttu-files", 4242, 0).unwrap();
        assert_eq!(
            adopted,
            "KUTTU_FREEZER: app=kuttu-files pid=4242 state=adopted reason=spawn"
        );
        assert_eq!(freezer.activate("kuttu-files", 0).unwrap(), None);
        assert!(freezer.tick(60).is_empty(), "inside the window");
        assert!(!root.join("kuttu-files/cgroup.freeze").exists());
        assert_eq!(freezer.tick(100).len(), 0, "still focused: never frozen");
        // The user moved to another app; 120 s later the first one freezes.
        freezer.activate("kuttu-terminal", 100).unwrap();
        let events = freezer.tick(220);
        assert_eq!(
            events,
            vec!["KUTTU_FREEZER: app=kuttu-files pid=4242 state=frozen reason=idle"]
        );
        assert_eq!(read_freeze(&root, "kuttu-files"), "1");
        // Returning to it thaws before anything else happens.
        let thawed = freezer.activate("kuttu-files", 230).unwrap();
        assert_eq!(
            thawed.as_deref(),
            Some("KUTTU_FREEZER: app=kuttu-files pid=4242 state=thawed reason=focus")
        );
        assert_eq!(read_freeze(&root, "kuttu-files"), "0");
        assert!(
            freezer.tick(1000).is_empty(),
            "a focused app is never frozen, however long it idles"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn shell_compositor_and_greeter_are_never_adopted_or_frozen() {
        let root = temp_root("protected");
        let mut freezer = Freezer::new(config(&root));
        for id in [
            "kuttu-shell",
            "kuttu-compositor",
            "kuttu-greeter",
            "kuttu-session",
        ] {
            assert!(matches!(
                freezer.adopt(id, 7, 0),
                Err(FreezeError::Protected(_))
            ));
            assert!(!root.join(id).exists(), "{id} must not get a cgroup");
            assert!(matches!(
                freezer.freeze(id, 0, Reason::Manual),
                Err(FreezeError::Protected(_))
            ));
        }
        // The focused app cannot be frozen by the manual path either.
        freezer.adopt("kuttu-text", 8, 0).unwrap();
        freezer.activate("kuttu-text", 0).unwrap();
        assert!(matches!(
            freezer.freeze("kuttu-text", 0, Reason::Manual),
            Err(FreezeError::Focused(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_new_activation_moves_focus_and_freezes_the_previous_app() {
        let root = temp_root("switch");
        let mut freezer = Freezer::new(config(&root));
        freezer.adopt("kuttu-files", 11, 0).unwrap();
        freezer.activate("kuttu-files", 0).unwrap();
        freezer.adopt("kuttu-text", 12, 0).unwrap();
        freezer.activate("kuttu-text", 0).unwrap();
        assert_eq!(freezer.focused(), Some("kuttu-text"));
        let frozen = freezer.tick(500);
        assert_eq!(
            frozen,
            vec!["KUTTU_FREEZER: app=kuttu-files pid=11 state=frozen reason=idle"]
        );
        assert!(
            !root.join("kuttu-text/cgroup.freeze").exists(),
            "the focused app was never frozen, so it was never written"
        );
        freezer.activate("kuttu-text", 600).unwrap();
        freezer.activate("kuttu-files", 610).unwrap();
        let second = freezer.tick(800);
        assert_eq!(
            second,
            vec!["KUTTU_FREEZER: app=kuttu-text pid=12 state=frozen reason=idle"]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dead_apps_are_pruned_when_the_pid_disappears() {
        let root = temp_root("prune");
        let mut config = config(&root);
        // A fake proc root makes the liveness check deterministic: 41 is
        // alive, 42 is gone.
        let proc_root = root.join("proc");
        fs::create_dir_all(proc_root.join("self")).unwrap();
        fs::create_dir_all(proc_root.join("41")).unwrap();
        config.proc_root = proc_root;
        let mut freezer = Freezer::new(config);
        freezer.adopt("kuttu-files", 41, 0).unwrap();
        freezer.adopt("kuttu-text", 42, 0).unwrap();
        freezer.activate("kuttu-files", 0).unwrap();
        freezer.activate("kuttu-text", 0).unwrap();
        // One second: prune runs, but the idle window has not elapsed.
        let events = freezer.tick(1);
        assert_eq!(
            events,
            vec!["KUTTU_FREEZER: app=kuttu-text pid=0 state=error reason=exited error=process gone"]
        );
        let ids: Vec<String> = freezer.status(1).into_iter().map(|app| app.id).collect();
        assert!(ids.contains(&"kuttu-files".to_string()));
        assert!(!ids.contains(&"kuttu-text".to_string()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_freeze_and_thaw_log_the_manual_reason_and_are_idempotent() {
        let root = temp_root("manual");
        let mut freezer = Freezer::new(config(&root));
        freezer.adopt("kuttu-calculator", 21, 0).unwrap();
        freezer.activate("other", 0).unwrap(); // move focus away
        assert_eq!(
            freezer
                .freeze("kuttu-calculator", 1, Reason::Manual)
                .unwrap(),
            "KUTTU_FREEZER: app=kuttu-calculator pid=21 state=frozen reason=manual"
        );
        assert_eq!(read_freeze(&root, "kuttu-calculator"), "1");
        assert_eq!(
            freezer
                .freeze("kuttu-calculator", 2, Reason::Manual)
                .unwrap(),
            "KUTTU_FREEZER: app=kuttu-calculator pid=21 state=frozen reason=manual",
            "freezing twice is a no-op marker, not an error"
        );
        assert_eq!(
            freezer
                .thaw("kuttu-calculator", 3, Reason::Manual)
                .unwrap(),
            "KUTTU_FREEZER: app=kuttu-calculator pid=21 state=thawed reason=manual"
        );
        assert_eq!(read_freeze(&root, "kuttu-calculator"), "0");
        assert!(matches!(
            freezer.freeze("kuttu-missing", 4, Reason::Manual),
            Err(FreezeError::Unknown(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unwritable_cgroup_is_reported_once_and_never_retried() {
        let root = temp_root("unwritable");
        let mut freezer = Freezer::new(config(&root));
        freezer.adopt("kuttu-browser", 31, 0).unwrap();
        freezer.activate("kuttu-text", 0).unwrap();
        // Make the freeze write fail deterministically: the path is a dir.
        fs::create_dir_all(root.join("kuttu-browser/cgroup.freeze")).unwrap();
        let first = freezer.tick(200);
        assert_eq!(first.len(), 1, "one error marker: {first:?}");
        assert!(first[0].contains("state=error reason=unwritable-cgroup"));
        assert!(first[0].contains("app=kuttu-browser"));
        assert!(freezer.tick(400).is_empty(), "not retried every tick");
        let status = freezer.status(400);
        assert_eq!(status[0].state, "unfreezable");
        // A manual thaw clears the mark so an operator can retry.
        freezer.thaw("kuttu-browser", 500, Reason::Manual).unwrap();
        assert_eq!(freezer.status(500)[0].state, "active");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_idle_window_is_configurable_and_activity_postpones_it() {
        let root = temp_root("window");
        let mut freezer = Freezer::new(Config {
            idle_secs: 10,
            ..config(&root)
        });
        freezer.adopt("kuttu-images", 41, 0).unwrap();
        freezer.activate("other", 0).unwrap();
        assert!(freezer.tick(9).is_empty());
        freezer.activate("kuttu-images", 9).unwrap();
        freezer.activate("other", 9).unwrap();
        assert!(freezer.tick(18).is_empty(), "activity reset the clock");
        assert_eq!(freezer.tick(19).len(), 1, "10 s after the last activity");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_round_trips_through_json_for_the_activity_manager() {
        let root = temp_root("json");
        let mut freezer = Freezer::new(config(&root));
        freezer.adopt("kuttu-files", 51, 0).unwrap();
        freezer.activate("kuttu-files", 0).unwrap();
        freezer.adopt("kuttu-terminal", 52, 0).unwrap();
        freezer.activate("kuttu-terminal", 0).unwrap();
        freezer.tick(200);
        let apps = freezer.status(200);
        let config = freezer.config().clone();
        let json = render_json(&apps, &config, freezer.focused());
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["idle_secs"], 120);
        assert_eq!(parsed["focused"], "kuttu-terminal");
        let states: Vec<&str> = parsed["apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|app| app["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, vec!["frozen", "active"]);
        let text = render_text(&apps, &config, freezer.focused());
        assert!(text.contains("kuttu-files state=frozen"));
        assert!(text.contains("focused=kuttu-terminal"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_root_reads_cgroups_left_by_a_previous_daemon() {
        let root = temp_root("scan");
        fs::create_dir_all(root.join("kuttu-files")).unwrap();
        fs::write(root.join("kuttu-files/cgroup.freeze"), "1\n").unwrap();
        fs::write(root.join("kuttu-files/cgroup.procs"), "61\n").unwrap();
        fs::create_dir_all(root.join("kuttu-text")).unwrap();
        fs::write(root.join("kuttu-text/cgroup.freeze"), "0\n").unwrap();
        let apps = scan_root(&root);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].id, "kuttu-files");
        assert_eq!(apps[0].state, "frozen");
        assert_eq!(apps[0].pids, vec![61]);
        assert_eq!(apps[1].id, "kuttu-text");
        assert_eq!(apps[1].state, "active");
        // A missing root is "no apps", not an error (the CLI stays usable).
        assert!(scan_root(&root.join("missing")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_ids_cannot_escape_the_cgroup_subtree() {
        let root = temp_root("ids");
        let mut freezer = Freezer::new(config(&root));
        for id in ["", "../etc", "kuttu files", ".hidden", "a/b"] {
            assert!(
                matches!(freezer.adopt(id, 1, 0), Err(FreezeError::InvalidId(_))),
                "{id:?} must be rejected"
            );
        }
        assert!(is_valid_id("kuttu-files"));
        assert!(is_valid_id("org.gnome.Nautilus"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_defaults_match_the_unit_contract() {
        // The env override path is exercised by the selftest script with a
        // fake root; here the defaults the unit relies on are asserted without
        // mutating process-global state in a parallel test run.
        let defaults = Config::default();
        assert_eq!(defaults.root, PathBuf::from(DEFAULT_ROOT));
        assert_eq!(defaults.idle_secs, 120);
        assert_eq!(defaults.socket, PathBuf::from(DEFAULT_SOCKET));
        assert_eq!(defaults.journal, PathBuf::from(DEFAULT_JOURNAL));
        let custom = Config::at_root("/tmp/fake-root");
        assert_eq!(custom.root, PathBuf::from("/tmp/fake-root"));
        assert_eq!(custom.idle_secs, DEFAULT_IDLE_SECS);
    }

    #[test]
    fn a_read_only_temp_root_fails_adoption_with_a_reported_error() {
        // Root can bypass mode bits, so this only asserts the happy path on a
        // writable root and the error mapping when the directory path is a
        // file (deterministic for any uid).
        let root = temp_root("adopt-fail");
        let blocked = root.join("kuttu-files");
        fs::write(&blocked, "not a directory").unwrap();
        let mut freezer = Freezer::new(config(&root));
        let error = freezer.adopt("kuttu-files", 71, 0).unwrap_err();
        assert!(matches!(error, FreezeError::Cgroup { .. }), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compositor_focus_markers_clear_app_focus_only_for_layer_or_none() {
        assert!(marker_clears_app_focus(
            "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=exclusive layer=launcher"
        ));
        assert!(marker_clears_app_focus(
            "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=on_demand layer=dock"
        ));
        assert!(marker_clears_app_focus(
            "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=none"
        ));
        assert!(!marker_clears_app_focus(
            "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=yes"
        ));
        assert!(!marker_clears_app_focus(
            "KUTTU_COMPOSITOR_POINTER: surface=window-0 x=10 y=10 event=button"
        ));
        assert!(!marker_clears_app_focus("KUTTU_COMPOSITOR_SEAT_FOCUS:"));
        assert!(!marker_clears_app_focus("unrelated line"));
    }

    #[test]
    fn losing_focus_to_the_dock_lets_the_last_app_freeze() {
        let root = temp_root("dock-focus");
        let mut freezer = Freezer::new(config(&root));
        freezer.adopt("kuttu-files", 81, 0).unwrap();
        freezer.activate("kuttu-files", 0).unwrap();
        assert!(freezer.tick(120).is_empty(), "the app is on screen");
        assert!(freezer.clear_focus(), "the dock took focus");
        assert_eq!(freezer.focused(), None);
        assert!(
            !freezer.clear_focus(),
            "clearing an empty focus is not a change"
        );
        assert_eq!(
            freezer.tick(121),
            vec!["KUTTU_FREEZER: app=kuttu-files pid=81 state=frozen reason=idle"]
        );
        assert_eq!(read_freeze(&root, "kuttu-files"), "1");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn markers_use_the_documented_grammar() {
        assert_eq!(
            marker("kuttu-files", 5, "frozen", "idle"),
            "KUTTU_FREEZER: app=kuttu-files pid=5 state=frozen reason=idle"
        );
        assert_eq!(
            error_marker("kuttu-files", 5, "unwritable-cgroup", "denied"),
            "KUTTU_FREEZER: app=kuttu-files pid=5 state=error reason=unwritable-cgroup error=denied"
        );
        assert_eq!(Reason::Focus.as_str(), "focus");
        assert_eq!(Reason::Manual.as_str(), "manual");
    }
}
