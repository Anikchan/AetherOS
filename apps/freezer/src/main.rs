//! `kuttu-freezer` CLI and daemon.
//!
//! ```text
//! kuttu-freezer daemon                     run the policy loop (systemd unit)
//! kuttu-freezer adopt <id> <pid>           shell: this child is app <id>
//! kuttu-freezer active <id>                shell: the user returned to <id>
//! kuttu-freezer status [--json]            Activity Manager view
//! kuttu-freezer freeze <id> | thaw <id>    manual control
//! ```
//!
//! The shell and the CLI speak a newline protocol over a Unix socket
//! (`KUTTU_FREEZER_SOCKET`, default `/run/kuttu-freezer/freezer.sock`), so
//! the shell never duplicates cgroup logic. The daemon is the only writer; the
//! CLI falls back to reading the cgroup tree directly when the daemon is down,
//! which keeps `status` useful on a broken boot.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use kuttu_freezer::{
    error_marker, is_protected, is_valid_id, marker_clears_app_focus, render_json, render_text,
    scan_root, set_frozen, Config, Freezer, Reason, DEFAULT_IDLE_SECS, DEFAULT_JOURNAL,
    DEFAULT_ROOT, DEFAULT_SOCKET, LOG_PREFIX,
};

/// One protocol command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Adopt { id: String, pid: u32 },
    Active(String),
    Freeze(String),
    Thaw(String),
    Status { json: bool },
    Ping,
    Shutdown,
}

/// Parse one request line. Unknown or malformed lines are errors, never
/// guesses: the shell must not be able to freeze the wrong thing by typo.
pub fn parse_command(line: &str) -> Result<Command, String> {
    let mut parts = line.split_whitespace();
    match parts.next() {
        Some("adopt") => {
            let id = parts.next().ok_or("adopt needs <id> <pid>")?;
            let pid: u32 = parts
                .next()
                .ok_or("adopt needs <id> <pid>")?
                .parse()
                .map_err(|_| "adopt pid must be a number")?;
            Ok(Command::Adopt {
                id: id.to_string(),
                pid,
            })
        }
        Some("active") => Ok(Command::Active(
            parts.next().ok_or("active needs <id>")?.to_string(),
        )),
        Some("freeze") => Ok(Command::Freeze(
            parts.next().ok_or("freeze needs <id>")?.to_string(),
        )),
        Some("thaw") => Ok(Command::Thaw(
            parts.next().ok_or("thaw needs <id>")?.to_string(),
        )),
        Some("status") => {
            let json = matches!(parts.next(), Some("--json"));
            Ok(Command::Status { json })
        }
        Some("status-json") => Ok(Command::Status { json: true }),
        Some("ping") => Ok(Command::Ping),
        Some("shutdown") => Ok(Command::Shutdown),
        Some(other) => Err(format!("unknown command '{other}'")),
        None => Err("empty command".to_string()),
    }
}

/// Apply one command; returns the reply line and whether the daemon should stop.
pub fn execute(command: Command, freezer: &mut Freezer, now: u64) -> (String, bool) {
    match command {
        Command::Adopt { id, pid } => match freezer.adopt(&id, pid, now) {
            Ok(line) => (line, false),
            Err(error) => (
                error_marker(&id, pid, "adopt-failed", &error.to_string()),
                false,
            ),
        },
        Command::Active(id) => match freezer.activate(&id, now) {
            Ok(Some(line)) => (line, false),
            Ok(None) => ("ok active".to_string(), false),
            Err(error) => (format!("error: {error}"), false),
        },
        Command::Freeze(id) => match freezer.freeze(&id, now, Reason::Manual) {
            Ok(line) => (line, false),
            Err(error) => (format!("error: {error}"), false),
        },
        Command::Thaw(id) => match freezer.thaw(&id, now, Reason::Manual) {
            Ok(line) => (line, false),
            Err(error) => (format!("error: {error}"), false),
        },
        Command::Status { json } => {
            let apps = freezer.status(now);
            if json {
                (
                    render_json(&apps, freezer.config(), freezer.focused()),
                    false,
                )
            } else {
                (
                    render_text(&apps, freezer.config(), freezer.focused()),
                    false,
                )
            }
        }
        Command::Ping => ("pong".to_string(), false),
        Command::Shutdown => ("ok shutdown".to_string(), true),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("kuttu-freezer: {error}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<i32, String> {
    let config = Config::from_env();
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") => {
            print_help();
            Ok(0)
        }
        Some("daemon") => {
            run_daemon(&config)?;
            Ok(0)
        }
        Some("status") => {
            let json = args.iter().any(|arg| arg == "--json");
            status(&config, json)
        }
        Some("freeze") => manual(&config, args.get(1), true),
        Some("thaw") => manual(&config, args.get(1), false),
        Some("adopt") => {
            let id = args.get(1).ok_or("adopt needs <id> <pid>")?;
            let pid: u32 = args
                .get(2)
                .ok_or("adopt needs <id> <pid>")?
                .parse()
                .map_err(|_| "adopt pid must be a number")?;
            let reply = send(&config, &format!("adopt {id} {pid}"))
                .map_err(|error| format!("no freezer daemon: {error}"))?;
            println!("{reply}");
            Ok(0)
        }
        Some("active") => {
            let id = args.get(1).ok_or("active needs <id>")?;
            let reply = send(&config, &format!("active {id}"))
                .map_err(|error| format!("no freezer daemon: {error}"))?;
            println!("{reply}");
            Ok(0)
        }
        Some(other) => Err(format!("unknown command '{other}' (try --help)")),
    }
}

fn status(config: &Config, json: bool) -> Result<i32, String> {
    match send(config, if json { "status --json" } else { "status" }) {
        Ok(reply) => {
            println!("{reply}");
            Ok(0)
        }
        Err(_) => {
            // No daemon: read the cgroup tree so a broken boot still explains
            // itself. Focus and idle ages are only known to the daemon.
            let apps = scan_root(&config.root);
            if json {
                println!("{}", render_json(&apps, config, None));
            } else {
                print!("{}", render_text(&apps, config, None));
            }
            eprintln!(
                "kuttu-freezer: daemon not running; state read from {}",
                config.root.display()
            );
            Ok(0)
        }
    }
}

fn manual(config: &Config, id: Option<&String>, freeze: bool) -> Result<i32, String> {
    let id = id.ok_or(if freeze {
        "freeze needs <id>"
    } else {
        "thaw needs <id>"
    })?;
    let verb = if freeze { "freeze" } else { "thaw" };
    match send(config, &format!("{verb} {id}")) {
        Ok(reply) => {
            println!("{reply}");
            Ok(0)
        }
        Err(_) => {
            // Offline fallback for manual device checks. Note the limitation:
            // without the daemon there is no focus tracking, so the CLI cannot
            // refuse a focused app here (the daemon does).
            let line = set_frozen(&config.root, id, freeze).map_err(|error| error.to_string())?;
            eprintln!(
                "kuttu-freezer: daemon not running; wrote {} directly (focus protection is daemon-only)",
                config.root.join(id).display()
            );
            println!("{line}");
            Ok(0)
        }
    }
}

fn print_help() {
    println!(
        "kuttu-freezer — iOS-style app freezing on cgroup v2\n\
         \n\
         usage:\n\
         \x20 kuttu-freezer daemon             run the idle-freeze policy (kuttu-freezer.service)\n\
         \x20 kuttu-freezer adopt <id> <pid>   place a shell-spawned child in its cgroup\n\
         \x20 kuttu-freezer active <id>        the user returned to <id> (thaw + focus)\n\
         \x20 kuttu-freezer status [--json]    Activity Manager view\n\
         \x20 kuttu-freezer freeze <id>        freeze now (refused for the focused app)\n\
         \x20 kuttu-freezer thaw <id>          thaw now\n\
         \n\
         env: KUTTU_FREEZER_CGROUP_ROOT (default {DEFAULT_ROOT})\n\
         \x20    KUTTU_FREEZER_IDLE_SECS (default {DEFAULT_IDLE_SECS})\n\
         \x20    KUTTU_FREEZER_SOCKET (default {DEFAULT_SOCKET})\n\
         \x20    KUTTU_FREEZER_JOURNAL (default {DEFAULT_JOURNAL})\n\
         \x20    KUTTU_FREEZER_TICK_MS\n\
         \x20    KUTTU_FREEZER_DISABLE=1 (shell opt-out: never adopt)\n\
         \n\
         markers: {LOG_PREFIX}: app=<id> pid=<n> state=frozen|thawed reason=idle|focus|manual"
    );
}

fn run_daemon(config: &Config) -> Result<(), String> {
    if let Some(parent) = config.socket.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    // A socket left by a killed daemon is stale; binding over it fails.
    let _ = std::fs::remove_file(&config.socket);
    let listener = UnixListener::bind(&config.socket)
        .map_err(|error| format!("cannot bind {}: {error}", config.socket.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("cannot make the socket non-blocking: {error}"))?;

    match std::fs::create_dir_all(&config.root) {
        Ok(()) => println!(
            "KUTTU_FREEZER_DAEMON: ready root={} idle_secs={} socket={} journal={}",
            config.root.display(),
            config.idle_secs,
            config.socket.display(),
            config.journal.display()
        ),
        Err(error) => println!(
            "KUTTU_FREEZER_DAEMON: warning root-unwritable root={} error={}",
            config.root.display(),
            error
        ),
    }

    let start = Instant::now();
    let mut freezer = Freezer::new(config.clone());
    let mut tail = JournalTail::new(config.journal.clone());
    loop {
        let now = start.elapsed().as_secs();
        let mut shutdown = false;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if handle(stream, &mut freezer, now) {
                        shutdown = true;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    println!("KUTTU_FREEZER_DAEMON: warning accept-failed error={error}");
                    break;
                }
            }
        }
        // A layer surface (dock, launcher, menu bar) or nothing taking the
        // keyboard means no app window is on screen any more.
        for line in tail.poll() {
            if marker_clears_app_focus(&line) && freezer.clear_focus() {
                println!("KUTTU_FREEZER_FOCUS: state=none source=compositor");
            }
        }
        for line in freezer.tick(now) {
            println!("{line}");
        }
        if shutdown {
            println!("KUTTU_FREEZER_DAEMON: stopped");
            return Ok(());
        }
        std::thread::sleep(config.tick);
    }
}

/// Follows the compositor journal by byte offset. A truncated or rotated file
/// restarts from the beginning; a missing file is "nothing new yet". Only whole
/// lines are handed out, so a half-written marker waits for its newline.
struct JournalTail {
    path: PathBuf,
    offset: u64,
}

impl JournalTail {
    fn new(path: PathBuf) -> Self {
        Self { path, offset: 0 }
    }

    fn poll(&mut self) -> Vec<String> {
        let Ok(mut file) = File::open(&self.path) else {
            return Vec::new();
        };
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            return Vec::new();
        }
        let Some(end) = text.rfind('\n') else {
            return Vec::new();
        };
        self.offset += end as u64 + 1;
        text.truncate(end);
        text.lines().map(str::to_string).collect()
    }
}

/// Serve one request. Returns true when the client asked the daemon to stop.
fn handle(stream: UnixStream, freezer: &mut Freezer, now: u64) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(read_half) = stream.try_clone() else {
        return false;
    };
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return false;
    }
    let (reply, shutdown) = match parse_command(line.trim()) {
        Ok(command) => execute(command, freezer, now),
        Err(error) => (format!("error: {error}"), false),
    };
    let mut write_half = stream;
    let _ = write_half.write_all(format!("{reply}\n").as_bytes());
    let _ = write_half.flush();
    shutdown
}

fn send(config: &Config, request: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(&config.socket)
        .map_err(|error| format!("cannot reach {} ({error})", config.socket.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|error| format!("cannot arm the socket timeout: {error}"))?;
    stream
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|error| format!("cannot send '{request}': {error}"))?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|error| format!("no reply: {error}"))?;
    Ok(reply.trim_end().to_string())
}

/// Kept public for the daemon tests: a request line is only ever one line.
pub fn request_is_sane(line: &str) -> bool {
    !line.contains('\n') && line.len() <= 256
}

/// Re-exported for the selftest script's greps and for callers that want the
/// same id grammar the daemon enforces.
pub fn valid_id(id: &str) -> bool {
    is_valid_id(id) && !is_protected(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn temp_config(tag: &str) -> Config {
        let root =
            std::env::temp_dir().join(format!("kuttu-freezer-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let proc_root = root.join("proc");
        Config {
            root,
            idle_secs: 120,
            socket: PathBuf::from("/nonexistent/kuttu-freezer.sock"),
            journal: PathBuf::from("/nonexistent/kuttu-compositor.log"),
            tick: Duration::from_millis(10),
            // No fake proc root: pruning stays inert in these CLI tests.
            proc_root,
        }
    }

    #[test]
    fn protocol_lines_parse_or_fail_loudly() {
        assert_eq!(
            parse_command("adopt kuttu-files 123").unwrap(),
            Command::Adopt {
                id: "kuttu-files".to_string(),
                pid: 123
            }
        );
        assert_eq!(
            parse_command("active kuttu-text").unwrap(),
            Command::Active("kuttu-text".to_string())
        );
        assert_eq!(
            parse_command("status --json").unwrap(),
            Command::Status { json: true }
        );
        assert_eq!(
            parse_command("status").unwrap(),
            Command::Status { json: false }
        );
        assert_eq!(parse_command("ping").unwrap(), Command::Ping);
        assert_eq!(parse_command("shutdown").unwrap(), Command::Shutdown);
        assert!(parse_command("adopt kuttu-files").is_err());
        assert!(parse_command("adopt kuttu-files abc").is_err());
        assert!(parse_command("freeze").is_err());
        assert!(parse_command("reboot now").is_err());
        assert!(parse_command("").is_err());
        assert!(request_is_sane("freeze kuttu-files"));
        assert!(!request_is_sane("freeze kuttu-files\nshutdown"));
    }

    #[test]
    fn adopt_then_status_and_manual_commands_work_through_execute() {
        let config = temp_config("execute");
        let mut freezer = Freezer::new(config.clone());
        let (reply, stop) = execute(
            Command::Adopt {
                id: "kuttu-files".to_string(),
                pid: 77,
            },
            &mut freezer,
            0,
        );
        assert!(!stop);
        assert_eq!(
            reply,
            "KUTTU_FREEZER: app=kuttu-files pid=77 state=adopted reason=spawn"
        );
        // Launching is also the focus signal.
        execute(Command::Active("kuttu-files".to_string()), &mut freezer, 0);
        // Freezing the focused app is refused.
        let (reply, _) = execute(Command::Freeze("kuttu-files".to_string()), &mut freezer, 0);
        assert!(reply.starts_with("error:"), "{reply}");
        assert!(reply.contains("focus"));
        // Moving focus away lets the idle policy freeze it, then status sees it.
        execute(Command::Active("kuttu-text".to_string()), &mut freezer, 0);
        freezer.tick(200);
        let (reply, _) = execute(Command::Status { json: true }, &mut freezer, 200);
        let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["apps"][0]["id"], "kuttu-files");
        assert_eq!(parsed["apps"][0]["state"], "frozen");
        let (reply, _) = execute(Command::Thaw("kuttu-files".to_string()), &mut freezer, 201);
        assert!(reply.contains("state=thawed reason=manual"), "{reply}");
        let (reply, stop) = execute(Command::Shutdown, &mut freezer, 201);
        assert_eq!(reply, "ok shutdown");
        assert!(stop);
        let _ = std::fs::remove_dir_all(&config.root);
    }

    #[test]
    fn protected_apps_are_refused_and_ids_are_validated_by_the_protocol() {
        let config = temp_config("protected");
        let mut freezer = Freezer::new(config.clone());
        for id in ["kuttu-shell", "kuttu-compositor", "kuttu-greeter"] {
            let (reply, _) = execute(
                Command::Adopt {
                    id: id.to_string(),
                    pid: 1,
                },
                &mut freezer,
                0,
            );
            assert!(reply.contains("state=error reason=adopt-failed"), "{reply}");
            let (reply, _) = execute(Command::Freeze(id.to_string()), &mut freezer, 0);
            assert!(reply.starts_with("error:"), "{reply}");
            assert!(!config.root.join(id).exists());
        }
        let (reply, _) = execute(
            Command::Adopt {
                id: "../x".to_string(),
                pid: 2,
            },
            &mut freezer,
            0,
        );
        assert!(reply.contains("state=error"), "{reply}");
        assert!(valid_id("kuttu-files"));
        assert!(!valid_id("kuttu-shell"));
        assert!(!valid_id("../etc"));
        let _ = std::fs::remove_dir_all(&config.root);
    }

    #[test]
    fn the_journal_tail_hands_out_whole_new_lines_only() {
        let dir =
            std::env::temp_dir().join(format!("kuttu-freezer-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compositor.log");
        let mut tail = JournalTail::new(path.clone());
        assert!(tail.poll().is_empty(), "a missing journal is not an error");

        std::fs::write(&path, "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=yes\nPART").unwrap();
        assert_eq!(
            tail.poll(),
            vec!["KUTTU_COMPOSITOR_SEAT_FOCUS: surface=yes".to_string()]
        );
        // The partial line is still buffered, then completed.
        std::fs::write(&path, "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=yes\nPART\n").unwrap();
        assert_eq!(tail.poll(), vec!["PART".to_string()]);
        assert!(tail.poll().is_empty(), "nothing new");
        // Truncation (rotation) restarts from the beginning.
        std::fs::write(&path, "KUTTU_COMPOSITOR_SEAT_FOCUS: surface=none\n").unwrap();
        assert_eq!(
            tail.poll(),
            vec!["KUTTU_COMPOSITOR_SEAT_FOCUS: surface=none".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_offline_cli_fallback_reads_and_writes_the_cgroup_tree() {
        let config = temp_config("offline");
        // No daemon: a manual freeze creates nothing for an unknown app.
        let error = set_frozen(&config.root, "kuttu-files", true).unwrap_err();
        assert!(error.to_string().contains("unknown app"), "{error}");
        std::fs::create_dir_all(config.root.join("kuttu-files")).unwrap();
        std::fs::write(config.root.join("kuttu-files/cgroup.procs"), "91\n").unwrap();
        let line = set_frozen(&config.root, "kuttu-files", true).unwrap();
        assert_eq!(
            line,
            "KUTTU_FREEZER: app=kuttu-files pid=91 state=frozen reason=manual"
        );
        let apps = scan_root(&config.root);
        assert_eq!(apps[0].state, "frozen");
        let line = set_frozen(&config.root, "kuttu-files", false).unwrap();
        assert!(line.contains("state=thawed"));
        // Protected ids are refused even offline.
        assert!(set_frozen(&config.root, "kuttu-shell", true).is_err());
        let _ = std::fs::remove_dir_all(&config.root);
    }
}
