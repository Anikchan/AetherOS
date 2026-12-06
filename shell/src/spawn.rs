//! The process seam for the launcher (P4 launch path).
//!
//! `kuttu-launcher-registry` owns the apps-side contract: which id maps to which
//! executable and the argv the shell must start ([`registry::launch_argv`]).
//! [`crate::app::ShellController`] decides *when* to start an app; this module
//! decides *how*, behind the [`Spawner`] seam, so a test or a host can observe
//! or replace the process start without a GUI and without the app binaries
//! being installed.
//!
//! Registry ids always get the registry argv (`<exec> --launch <id>`), which is
//! what every app's `handle_launch_arg` handshake expects. Anything the registry
//! does not own (an installed `.desktop` entry, a shell-owned surface) keeps its
//! `Exec` line, run through `sh -c "exec …"` so quoted arguments still work.

use kuttu_launcher_registry as registry;

/// Where a launcher argv came from, for the host log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `kuttu_launcher_registry::launch_argv`: `<exec> --launch <id>`.
    Registry,
    /// The app's own `Exec` line, for ids the registry does not own.
    Exec,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Registry => "registry",
            Source::Exec => "exec",
        }
    }
}

/// The argv the shell starts for `id`, whose launcher record has `exec`.
pub fn launch_argv(id: &str, exec: &str) -> (Vec<String>, Source) {
    match registry::launch_argv(id) {
        Some(argv) => (argv, Source::Registry),
        None => (
            vec!["sh".to_string(), "-c".to_string(), format!("exec {exec}")],
            Source::Exec,
        ),
    }
}

/// Starts one launcher argv. The default [`ProcessSpawner`] really spawns;
/// tests install a recording spawner through
/// `ShellController::set_spawner`.
pub trait Spawner {
    /// Start the argv. Returns once the child exists (`spawn`, never `wait`);
    /// the message is what the shell log shows when the start failed.
    fn spawn(&self, argv: &[String]) -> Result<(), String>;

    /// Id-aware start used by the launcher: the default keeps the plain seam
    /// behaviour, so recording spawners in tests need no change. The real
    /// spawner overrides it to hand the child to the app freezer.
    fn spawn_for(&self, _id: &str, argv: &[String]) -> Result<(), String> {
        self.spawn(argv)
    }

    /// True when a start may block (fork/exec, freezer socket) and must run on
    /// a worker instead of the paint thread. Tests and recording spawners keep
    /// the synchronous default so assertions stay deterministic.
    fn defers(&self) -> bool {
        false
    }
}

/// Runs the argv as a child process of the shell.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessSpawner;

impl ProcessSpawner {
    fn start_with_env(
        &self,
        argv: &[String],
        id: Option<&str>,
    ) -> Result<std::process::Child, String> {
        let (program, rest) = argv.split_first().ok_or("empty launch argv")?;
        let mut command = std::process::Command::new(program);
        command.args(rest);
        // The compositor reads /proc/<client>/environ to identify the app when
        // a dock click asks it to raise the window (R25). The env is inherited
        // by an external engine the app may spawn (Cog/NetSurf).
        if let Some(id) = id {
            command.env("KUTTU_APP_ID", id);
        }
        command
            .spawn()
            .map_err(|error| format!("cannot start {program}: {error}"))
    }

    fn start(&self, argv: &[String]) -> Result<std::process::Child, String> {
        self.start_with_env(argv, None)
    }
}

impl Spawner for ProcessSpawner {
    fn spawn(&self, argv: &[String]) -> Result<(), String> {
        self.start(argv).map(|_| ())
    }

    fn defers(&self) -> bool {
        // `Command::spawn` and the freezer socket may wait; the launcher must
        // not hold the paint loop (2026-12-02 owner report: a dock click froze
        // the desktop for about a second).
        true
    }

    fn spawn_for(&self, id: &str, argv: &[String]) -> Result<(), String> {
        let child = self.start_with_env(argv, Some(id))?;
        // Best effort: on a host without cgroup v2 (or with the daemon absent)
        // the app simply runs unfrozen, and the launcher is unaffected.
        let _ = freezer::adopt(id, child.id());
        let _ = freezer::activate(id);
        Ok(())
    }
}

/// Client for the `kuttu-freezer` daemon (`apps/freezer`).
///
/// The shell must not duplicate cgroup logic, so it only speaks this tiny
/// newline protocol: `adopt <id> <pid>` once a launcher child exists, and
/// `active <id>` when the user returns to an app. Every failure is ignored by
/// the caller on purpose (a missing daemon or no cgroup v2 must never break
/// the launcher). `KUTTU_FREEZER_DISABLE=1` opts out entirely, so tests and
/// islands without cgroups never touch a socket.
pub mod freezer {
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::Duration;

    pub const DISABLE_ENV: &str = "KUTTU_FREEZER_DISABLE";
    pub const SOCKET_ENV: &str = "KUTTU_FREEZER_SOCKET";
    pub const DEFAULT_SOCKET: &str = "/run/kuttu-freezer/freezer.sock";

    /// True when `KUTTU_FREEZER_DISABLE` is set to anything but "0"/empty.
    pub fn disabled() -> bool {
        match std::env::var(DISABLE_ENV) {
            Ok(value) => !value.is_empty() && value != "0",
            Err(_) => false,
        }
    }

    pub fn socket_path() -> PathBuf {
        std::env::var_os(SOCKET_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET))
    }

    /// The same id grammar the daemon enforces: launcher ids only, never a
    /// path and never a second protocol line.
    pub fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 64
            && !id.starts_with('.')
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    }

    /// Tell the freezer a child belongs to app `id`.
    pub fn adopt(id: &str, pid: u32) -> Result<(), String> {
        // Validate the id here, not only in `send`: an empty id would make the
        // request line `adopt  1` and `send` would read `1` as the id.
        if !valid_id(id) {
            return Err(format!("invalid app id '{id}'"));
        }
        send(&format!("adopt {id} {pid}"))
    }

    /// Tell the freezer the user is looking at (or returning to) app `id`;
    /// the daemon thaws it before the request returns.
    pub fn activate(id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err(format!("invalid app id '{id}'"));
        }
        send(&format!("active {id}"))
    }

    fn send(request: &str) -> Result<(), String> {
        if disabled() {
            return Err("app freezer disabled".to_string());
        }
        let id = request.split_whitespace().nth(1).unwrap_or("");
        if !valid_id(id) {
            return Err(format!("invalid app id '{id}'"));
        }
        let mut stream = std::os::unix::net::UnixStream::connect(socket_path())
            .map_err(|error| format!("no freezer daemon: {error}"))?;
        // Never let a wedged daemon stall a launch: the write is fire and
        // forget with a short timeout.
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        stream
            .write_all(format!("{request}\n").as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|error| format!("cannot talk to the freezer: {error}"))
    }
}

/// Spawn one launcher id through `spawner`; returns the argv used, where it came
/// from, and the spawn result.
pub fn launch(
    id: &str,
    exec: &str,
    spawner: &dyn Spawner,
) -> (Vec<String>, Source, Result<(), String>) {
    let (argv, source) = launch_argv(id, exec);
    let outcome = spawner.spawn_for(id, &argv);
    (argv, source, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_ids_use_the_launch_handshake() {
        let (argv, source) = launch_argv("kuttu-files", "kuttu-files");
        assert_eq!(
            argv,
            vec![
                "kuttu-files".to_string(),
                "--launch".to_string(),
                "kuttu-files".to_string()
            ]
        );
        assert_eq!(source, Source::Registry);
        assert_eq!(
            launch_argv("kuttu-taskmanager", "kuttu-taskmanager").1,
            Source::Registry
        );
    }

    #[test]
    fn unowned_ids_keep_their_exec_line() {
        let (argv, source) = launch_argv("org.gnome.Nautilus", "nautilus --new-window");
        assert_eq!(argv, vec!["sh", "-c", "exec nautilus --new-window"]);
        assert_eq!(source, Source::Exec);
        assert_eq!(source.as_str(), "exec");
        assert_eq!(Source::Registry.as_str(), "registry");
    }

    #[test]
    fn only_the_real_process_spawner_defers_to_a_worker() {
        // The controller runs a start on a worker only when the spawner says it
        // may block; a recording spawner stays synchronous for deterministic
        // assertions (2026-12-02 app-launch freeze).
        assert!(ProcessSpawner.defers());
        use std::cell::RefCell;
        #[derive(Default)]
        struct Recording(RefCell<Vec<Vec<String>>>);
        impl Spawner for Recording {
            fn spawn(&self, argv: &[String]) -> Result<(), String> {
                self.0.borrow_mut().push(argv.to_vec());
                Ok(())
            }
        }
        assert!(!Recording::default().defers());
    }

    #[test]
    fn a_recording_spawner_sees_the_argv_once() {
        use std::cell::RefCell;

        #[derive(Default)]
        struct Recording(RefCell<Vec<Vec<String>>>);
        impl Spawner for Recording {
            fn spawn(&self, argv: &[String]) -> Result<(), String> {
                self.0.borrow_mut().push(argv.to_vec());
                Ok(())
            }
        }

        let spawner = Recording::default();
        let (argv, source, outcome) = launch("kuttu-text", "kuttu-text", &spawner);
        assert!(outcome.is_ok());
        assert_eq!(source, Source::Registry);
        assert_eq!(
            argv,
            vec!["kuttu-text", "--launch", "kuttu-text"],
            "the argv handed back is the one that was started"
        );
        let calls = spawner.0.borrow();
        assert_eq!(calls.len(), 1, "exactly one start per launch");
        assert_eq!(calls[0], argv);
    }

    #[test]
    fn the_process_spawner_runs_a_harmless_argv() {
        // No GUI and no Kuttu-OS app binary: `true` proves the real process
        // seam is wired and that arguments are passed verbatim.
        let true_bin = ["/bin/true", "/usr/bin/true"]
            .into_iter()
            .find(|path| std::path::Path::new(path).exists())
            .expect("a `true` binary for the harness");
        let spawner = ProcessSpawner;
        spawner
            .spawn(&[true_bin.into(), "--launch".into(), "x".into()])
            .expect("the process seam starts true");
        // A missing program is an error (logged by the shell), not a panic.
        let error = spawner
            .spawn(&["kuttu-shell-does-not-exist".into()])
            .expect_err("missing programs report an error");
        assert!(error.contains("cannot start kuttu-shell-does-not-exist"));
        let empty = spawner.spawn(&[]).expect_err("an empty argv cannot start");
        assert_eq!(empty, "empty launch argv");
    }

    /// Serializes the two tests that touch the process environment.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn true_binary() -> String {
        ["/bin/true", "/usr/bin/true"]
            .into_iter()
            .find(|path| std::path::Path::new(path).exists())
            .expect("a `true` binary for the harness")
            .to_string()
    }

    #[test]
    fn the_real_spawner_adopts_the_child_and_signals_focus() {
        use std::io::BufRead;

        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("kuttu-freezer-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("freezer.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::env::set_var(freezer::SOCKET_ENV, &socket);
        std::env::remove_var(freezer::DISABLE_ENV);

        let argv = vec![
            true_binary(),
            "--launch".to_string(),
            "kuttu-files".to_string(),
        ];
        let outcome = ProcessSpawner.spawn_for("kuttu-files", &argv);
        let requests: Vec<String> = (0..2)
            .map(|_| {
                let (stream, _) = listener.accept().expect("a freezer request");
                let mut line = String::new();
                std::io::BufReader::new(stream)
                    .read_line(&mut line)
                    .expect("a complete request line");
                line.trim().to_string()
            })
            .collect();

        std::env::remove_var(freezer::SOCKET_ENV);
        let _ = std::fs::remove_dir_all(&dir);

        outcome.expect("the app itself started");
        assert!(
            requests[0].starts_with("adopt kuttu-files "),
            "the child pid is adopted: {requests:?}"
        );
        let pid: u32 = requests[0]
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .expect("a numeric pid");
        assert!(pid > 0);
        assert_eq!(requests[1], "active kuttu-files");
    }

    #[test]
    fn the_freezer_client_can_be_opted_out_and_rejects_bad_ids() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::remove_var(freezer::SOCKET_ENV);
        std::env::set_var(freezer::DISABLE_ENV, "1");
        let error = freezer::adopt("kuttu-files", 1).unwrap_err();
        assert!(error.contains("disabled"), "{error}");
        std::env::remove_var(freezer::DISABLE_ENV);

        for id in ["", "../etc", "kuttu files", ".hidden", "a/b"] {
            let error = freezer::adopt(id, 1).unwrap_err();
            assert!(error.contains("invalid app id"), "{id:?}: {error}");
        }
        assert!(freezer::valid_id("kuttu-files"));
        assert!(!freezer::valid_id("Kuttu/Files"));
        // No daemon: a valid request is reported, never panics or blocks.
        std::env::set_var(
            freezer::SOCKET_ENV,
            std::env::temp_dir().join("kuttu-freezer-no-daemon.sock"),
        );
        let error = freezer::activate("kuttu-files").unwrap_err();
        assert!(error.contains("no freezer daemon"), "{error}");
        std::env::remove_var(freezer::SOCKET_ENV);
    }
}
