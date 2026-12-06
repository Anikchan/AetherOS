//! Runtime control channel for the on-device test agent.
//!
//! Injection used to be env-at-boot only ([`crate::inject`]), which cannot
//! drive a live desktop: the agent process that runs *on* Kuttu-OS (see
//! `docs/2026/12/02/results/agent-control-channel.md`) needs to move the
//! pointer, click, type and take a screenshot **after** the shell has mapped.
//! This module is that channel.
//!
//! With `KUTTU_COMPOSITOR_AGENT=1` the compositor creates (or reuses) the
//! FIFO at `KUTTU_COMPOSITOR_AGENT_FIFO` (default `/run/kuttu/agent.fifo`),
//! opens it read/write and non-blocking, and inserts it into the calloop event
//! loop. Complete newline-balanced lines are dispatched one command at a time;
//! a partial line stays buffered, a write that is not yet there returns
//! `EAGAIN` and the loop is never blocked.
//!
//! Protocol, one command per line, arguments whitespace separated:
//!
//! ```text
//! move <x> <y>            absolute output-logical pointer move
//! click <1|2|3>           press+release of BTN_LEFT|BTN_MIDDLE|BTN_RIGHT
//! key <evdev>             press+release of one evdev keycode
//! keydown <evdev>         key press only
//! keyup <evdev>           key release only
//! dump <path>             one-shot composed-frame PPM on the next frame
//! ping                    replies `KUTTU_COMPOSITOR_AGENT: state=ready focus=<label|none>`
//! sleep <ms>              acknowledged after the delay (queued, never blocking)
//! activate <app-id>       raises and focuses the topmost window for that app
//! ```
//!
//! Every accepted command logs exactly one marker:
//! `KUTTU_COMPOSITOR_AGENT: cmd=<verb> args=<...> state=ok`.
//! `ping` additionally replies `KUTTU_COMPOSITOR_AGENT: state=ready
//! focus=<label|none>` (two lines: the command marker the on-device runner
//! gates its channel check on, and the reply that names the focused surface);
//! `sleep` is acknowledged by the event-loop tick, after the delay.
//! A rejected command logs `… state=error error=<reason>`; a malformed line
//! never panics and never stops the compositor. Coordinates are clamped to the
//! logical layout of the outputs before they are applied and logged.
//!
//! The channel is inert when the environment variable is unset: no FIFO is
//! created and nothing is registered with the event loop.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::io::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};

use crate::backend::frame_dump::FrameDump;
use crate::KuttuCompositor;

/// Set to `1` (or `true`/`yes`/`on`) to enable the runtime control channel.
pub const ENABLE_ENV: &str = "KUTTU_COMPOSITOR_AGENT";
/// Overrides the FIFO path (tests, or a non-root agent).
pub const FIFO_ENV: &str = "KUTTU_COMPOSITOR_AGENT_FIFO";
/// Default FIFO path: `/run/kuttu` is where the agent process looks.
pub const DEFAULT_FIFO: &str = "/run/kuttu/agent.fifo";

/// Largest evdev keycode accepted (`KEY_MAX` is `0x2ff`).
const MAX_EVDEV: u32 = 0x2ff;
/// A line longer than this is dropped instead of growing the buffer forever.
const MAX_LINE: usize = 64 * 1024;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// True when the channel was requested in the environment.
pub fn enabled() -> bool {
    std::env::var(ENABLE_ENV)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// Configured FIFO path (the default when the override is unset).
pub fn fifo_path() -> PathBuf {
    std::env::var(FIFO_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_FIFO))
}

/// One parsed agent command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Move { x: i32, y: i32 },
    Click { button: u32 },
    Key { evdev: u32 },
    KeyDown { evdev: u32 },
    KeyUp { evdev: u32 },
    Dump { path: String },
    Ping,
    Sleep { ms: u64 },
    Activate { app: String },
}

impl Command {
    /// The protocol verb, as logged.
    pub fn verb(&self) -> &'static str {
        match self {
            Command::Move { .. } => "move",
            Command::Click { .. } => "click",
            Command::Key { .. } => "key",
            Command::KeyDown { .. } => "keydown",
            Command::KeyUp { .. } => "keyup",
            Command::Dump { .. } => "dump",
            Command::Ping => "ping",
            Command::Sleep { .. } => "sleep",
            Command::Activate { .. } => "activate",
        }
    }

    /// Canonical argument text, as logged (`args=…`, no spaces).
    pub fn args(&self) -> String {
        match self {
            Command::Move { x, y } => format!("x={x},y={y}"),
            Command::Click { button } => {
                // Log the protocol number the agent asked for (`1|2|3`), not
                // the evdev code the seat receives.
                let number = match *button {
                    BTN_LEFT => 1,
                    BTN_MIDDLE => 2,
                    _ => 3,
                };
                format!("button={number}")
            }
            Command::Key { evdev } | Command::KeyDown { evdev } | Command::KeyUp { evdev } => {
                format!("evdev={evdev}")
            }
            Command::Dump { path } => format!("path={path}"),
            Command::Ping => String::new(),
            Command::Sleep { ms } => format!("ms={ms}"),
            Command::Activate { app } => format!("app={app}"),
        }
    }
}

/// Parse one whitespace-separated command line.
///
/// Errors are descriptive strings (they are logged with `state=error`), never
/// panics: a malformed FIFO line must not take the desktop down.
pub fn parse(line: &str) -> Result<Command, String> {
    let mut fields = line.split_whitespace();
    let Some(verb) = fields.next() else {
        return Err("empty command".to_string());
    };
    let args: Vec<&str> = fields.collect();
    match verb {
        "move" => {
            if args.len() != 2 {
                return Err("usage: move <x> <y>".to_string());
            }
            let x = parse_i32(args[0], "x")?;
            let y = parse_i32(args[1], "y")?;
            Ok(Command::Move { x, y })
        }
        "click" => {
            let [button] = args[..] else {
                return Err("usage: click <1|2|3>".to_string());
            };
            let code = match button {
                "1" => BTN_LEFT,
                "2" => BTN_MIDDLE,
                "3" => BTN_RIGHT,
                other => return Err(format!("unknown button {other:?} (expected 1, 2 or 3)")),
            };
            Ok(Command::Click { button: code })
        }
        "key" | "keydown" | "keyup" => {
            let [raw] = args[..] else {
                return Err(format!("usage: {verb} <evdev>"));
            };
            let evdev = raw
                .parse::<u32>()
                .ok()
                .filter(|code| *code > 0 && *code <= MAX_EVDEV)
                .ok_or_else(|| format!("evdev code {raw:?} is not in 1..={MAX_EVDEV}"))?;
            Ok(match verb {
                "key" => Command::Key { evdev },
                "keydown" => Command::KeyDown { evdev },
                _ => Command::KeyUp { evdev },
            })
        }
        "dump" => {
            if args.is_empty() {
                return Err("usage: dump <path>".to_string());
            }
            // A path with spaces is spelled as one argument; anything after it
            // is joined back so a space in the filename still works.
            Ok(Command::Dump {
                path: args.join(" "),
            })
        }
        "ping" => {
            if !args.is_empty() {
                return Err("usage: ping".to_string());
            }
            Ok(Command::Ping)
        }
        "sleep" => {
            let [raw] = args[..] else {
                return Err("usage: sleep <ms>".to_string());
            };
            let ms = raw
                .parse::<u64>()
                .map_err(|_| format!("sleep duration {raw:?} is not a number of milliseconds"))?;
            Ok(Command::Sleep { ms })
        }
        "activate" => {
            let [app] = args[..] else {
                return Err("usage: activate <app-id>".to_string());
            };
            Ok(Command::Activate {
                app: app.to_string(),
            })
        }
        other => Err(format!("unknown verb {other:?}")),
    }
}

fn parse_i32(raw: &str, name: &str) -> Result<i32, String> {
    raw.parse::<i32>()
        .map_err(|_| format!("{name}={raw:?} is not an integer"))
}

/// Queued agent work: commands that must not run inline in the FIFO callback.
#[derive(Default)]
pub struct AgentState {
    /// A `dump <path>` waiting for the next presented frame.
    pending_dump: Option<FrameDump>,
    /// `sleep <ms>` acknowledgements, each with the instant it becomes due.
    sleeps: Vec<(Instant, u64)>,
    /// Button releases owed to a `click`: `(due, evdev button)`.
    ///
    /// A press and its release sent in the same call are delivered as one
    /// burst; the client saw the press and never the release, so no `clicked`
    /// ever fired (2026-12-02). The release is applied on the next tick, which
    /// is a separate frame for every client.
    releases: Vec<(Instant, u32)>,
}

impl AgentState {
    /// Take the pending dump request, if an agent asked for one.
    pub fn take_dump(&mut self) -> Option<FrameDump> {
        self.pending_dump.take()
    }

    /// Queue a one-shot dump (replaces an older, not yet served request).
    pub fn queue_dump(&mut self, dump: FrameDump) {
        self.pending_dump = Some(dump);
    }

    /// Queue a `sleep` acknowledgement. Never sleeps the caller.
    pub fn queue_sleep(&mut self, ms: u64) {
        self.sleeps
            .push((Instant::now() + Duration::from_millis(ms), ms));
    }

    /// Queue the release half of a click (applied by [`Self::take_release`]).
    pub fn queue_click_release(&mut self, button: u32) {
        self.releases
            .push((Instant::now() + Duration::from_millis(20), button));
    }

    /// The button whose release is due now, if any.
    pub fn take_release(&mut self, now: Instant) -> Option<u32> {
        if let Some(index) = self.releases.iter().position(|(due, _)| *due <= now) {
            return Some(self.releases.remove(index).1);
        }
        None
    }

    /// Emit the acknowledgements that are due. Called once per event-loop tick.
    pub fn tick(&mut self, now: Instant) {
        let mut index = 0;
        while index < self.sleeps.len() {
            if self.sleeps[index].0 <= now {
                let (_, ms) = self.sleeps.remove(index);
                println!("KUTTU_COMPOSITOR_AGENT: cmd=sleep args=ms={ms} state=ok");
            } else {
                index += 1;
            }
        }
    }
}

/// The read end of the agent FIFO plus the partial line being assembled.
///
/// calloop's `Generic` source only hands its callback a shared reference (it
/// must not be able to move the I/O object out of the poller), so the line
/// accumulator is behind a `RefCell`.
pub struct AgentFifo {
    file: File,
    pending: RefCell<Vec<u8>>,
}

impl std::fmt::Debug for AgentFifo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentFifo")
            .field("pending_bytes", &self.pending.borrow().len())
            .finish()
    }
}

impl AsFd for AgentFifo {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl AgentFifo {
    /// Create the FIFO (when missing) and open it read/write and non-blocking.
    ///
    /// `O_RDWR` is what makes the open non-blocking: a read-only FIFO open
    /// waits for a writer, and the compositor would freeze at start-up until
    /// the agent connected. Read/write also means the compositor itself counts
    /// as a writer, so an empty FIFO reports `EAGAIN` instead of EOF.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| format!("create {}: {err}", parent.display()))?;
            }
        }
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !metadata.file_type().is_fifo() {
                    return Err(format!("{} exists and is not a FIFO", path.display()));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
                    .map_err(|_| format!("{} contains a NUL byte", path.display()))?;
                // SAFETY: `c_path` is a valid NUL-terminated C string for the
                // duration of the call.
                let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o666) };
                if rc != 0 {
                    return Err(format!(
                        "mkfifo {}: {}",
                        path.display(),
                        io::Error::last_os_error()
                    ));
                }
            }
            Err(err) => return Err(format!("stat {}: {err}", path.display())),
        }
        // The agent may run as a different user in the session; the FIFO lives
        // under XDG_RUNTIME_DIR (mode 0700), so the file mode is not the access
        // boundary. Without this a umask of 022 would make the FIFO read-only,
        // and the agent's read/write open (`<>`) would fail.
        if let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
            // SAFETY: `c_path` is a valid NUL-terminated path for this call.
            unsafe {
                libc::chmod(c_path.as_ptr(), 0o666);
            }
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .map_err(|err| format!("open {}: {err}", path.display()))?;
        Ok(Self {
            file,
            pending: RefCell::new(Vec::new()),
        })
    }

    /// Drain everything currently readable and return the complete lines.
    ///
    /// Never blocks: the descriptor is `O_NONBLOCK`, and `WouldBlock` is the
    /// normal "the agent has not written a command yet" answer.
    pub fn read_lines(&self) -> io::Result<Vec<String>> {
        let mut chunk = [0u8; 8192];
        let mut pending = self.pending.borrow_mut();
        // `Read` is implemented for `&File`, which is the only access calloop's
        // shared-reference callback allows.
        let mut file = &self.file;
        loop {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => pending.extend_from_slice(&chunk[..read]),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        let mut lines = Vec::new();
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=newline).collect();
            let text = String::from_utf8_lossy(&line[..line.len().saturating_sub(1)]);
            let text = text.trim_end_matches('\r').trim().to_string();
            if !text.is_empty() {
                lines.push(text);
            }
        }
        if pending.len() > MAX_LINE {
            let dropped = pending.len();
            pending.clear();
            println!(
                "KUTTU_COMPOSITOR_AGENT: cmd=? args=bytes={dropped} state=error error=line-too-long no-newline"
            );
        }
        Ok(lines)
    }
}

/// Insert the FIFO into the event loop when the channel is enabled.
///
/// A failure (no permission for `/run/kuttu`, a path that is not a FIFO) is
/// reported and returns; it must not stop the compositor from starting.
pub fn insert_source(handle: &LoopHandle<'_, KuttuCompositor>) -> Result<(), String> {
    if !enabled() {
        return Ok(());
    }
    let path = fifo_path();
    let fifo = AgentFifo::open(&path)?;
    println!(
        "KUTTU_COMPOSITOR_AGENT: state=listening path={}",
        path.display()
    );
    handle
        .insert_source(
            Generic::new(fifo, Interest::READ, Mode::Level),
            |_, fifo, state| {
                match fifo.read_lines() {
                    Ok(lines) => {
                        for line in lines {
                            state.handle_agent_line(&line);
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    Err(err) => eprintln!("kuttu-compositor: agent fifo read: {err}"),
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| format!("insert agent fifo source: {err:?}"))?;
    Ok(())
}

impl KuttuCompositor {
    /// Dispatch one FIFO line and log exactly one marker for it.
    pub(crate) fn handle_agent_line(&mut self, line: &str) {
        let command = match parse(line) {
            Ok(command) => command,
            Err(err) => {
                let mut fields = line.split_whitespace();
                let verb = fields.next().unwrap_or("?");
                let args: Vec<&str> = fields.collect();
                println!(
                    "KUTTU_COMPOSITOR_AGENT: cmd={verb} args={} state=error error={err}",
                    args.join(" ")
                );
                return;
            }
        };
        // Two verbs own their marker instead of the generic `state=ok`:
        // `ping` replies `state=ready`, and `sleep` is acknowledged by the
        // event-loop tick once the delay has elapsed (never inline).
        match command {
            Command::Ping => {
                // Two lines: the per-command marker every verb emits (the
                // on-device agent gates its channel check on `cmd=ping`) and the
                // `state=ready` reply, which names the focused surface so the
                // agent can assert typing landed.
                println!("KUTTU_COMPOSITOR_AGENT: cmd=ping args= state=ok");
                match self.focused_label() {
                    Some(label) => println!("KUTTU_COMPOSITOR_AGENT: state=ready focus={label}"),
                    None => println!("KUTTU_COMPOSITOR_AGENT: state=ready focus=none"),
                }
                return;
            }
            Command::Sleep { ms } => {
                self.agent.queue_sleep(ms);
                return;
            }
            _ => {}
        }
        // Clamp before logging so the marker states the position actually
        // applied, not the one the agent asked for.
        let command = match command {
            Command::Move { x, y } => {
                let (x, y) = self.clamp_to_output(x, y);
                Command::Move { x, y }
            }
            other => other,
        };
        let verb = command.verb();
        let args = command.args();
        match self.run_agent_command(command) {
            Ok(()) => println!("KUTTU_COMPOSITOR_AGENT: cmd={verb} args={args} state=ok"),
            Err(err) => {
                println!("KUTTU_COMPOSITOR_AGENT: cmd={verb} args={args} state=error error={err}")
            }
        }
    }

    fn run_agent_command(&mut self, command: Command) -> Result<(), String> {
        let time = self.started.elapsed().as_millis() as u32;
        match command {
            Command::Move { x, y } => {
                self.pointer_move_to(smithay::utils::Point::from((x as f64, y as f64)), time);
                // A move without damage never reaches the panel: the pointer
                // position changed but no frame was due, so the agent's motion
                // produced no presents and the cursor appeared frozen (R01 read
                // presents=3 for 40 moves, 2026-12-02).
                self.damage_pointer();
            }
            Command::Click { button } => {
                // A release still queued from the previous click must land
                // before this press, or the client pairs a right press with a
                // left release and no `clicked` fires (2026-12-02).
                let now = Instant::now();
                while let Some(pending) = self.agent.take_release(now) {
                    let release_time = self.started.elapsed().as_millis() as u32;
                    self.pointer_button_at(pending, false, release_time);
                }
                self.pointer_button_at(button, true, time);
                // The release is queued for the next tick: sent in the same
                // call as the press, the client saw the press and never the
                // release (no `state=release` in the shell, so no `clicked`).
                self.agent.queue_click_release(button);
            }
            Command::Key { evdev } => {
                self.send_key(evdev, true);
                self.send_key(evdev, false);
            }
            Command::KeyDown { evdev } => self.send_key(evdev, true),
            Command::KeyUp { evdev } => self.send_key(evdev, false),
            Command::Dump { path } => {
                if path.trim().is_empty() {
                    return Err("dump path is empty".to_string());
                }
                self.agent
                    .queue_dump(FrameDump::one_shot(PathBuf::from(path)));
                // The dump is served on the next presented frame. With the
                // hardware cursor a pointer move no longer damages the primary,
                // so an idle desktop presented nothing and the dump timed out
                // (2026-12-05, R09). Force one full frame for the readback.
                self.damage_whole_output();
            }
            Command::Activate { app } => {
                self.activate_app(&app)?;
            }
            // Dispatched by `handle_agent_line` before it reaches here (their
            // marker is the `ping` reply / the delayed `sleep` acknowledgement).
            Command::Sleep { .. } | Command::Ping => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_verb() {
        assert_eq!(
            parse("move 100 200").unwrap(),
            Command::Move { x: 100, y: 200 }
        );
        assert_eq!(parse("move -5 7").unwrap(), Command::Move { x: -5, y: 7 });
        assert_eq!(
            parse("click 1").unwrap(),
            Command::Click { button: BTN_LEFT }
        );
        assert_eq!(
            parse("click 2").unwrap(),
            Command::Click { button: BTN_MIDDLE }
        );
        assert_eq!(
            parse("click 3").unwrap(),
            Command::Click { button: BTN_RIGHT }
        );
        assert_eq!(parse("key 30").unwrap(), Command::Key { evdev: 30 });
        assert_eq!(parse("keydown 30").unwrap(), Command::KeyDown { evdev: 30 });
        assert_eq!(parse("keyup 30").unwrap(), Command::KeyUp { evdev: 30 });
        assert_eq!(
            parse("dump /tmp/a b.ppm").unwrap(),
            Command::Dump {
                path: "/tmp/a b.ppm".to_string()
            }
        );
        assert_eq!(parse("ping").unwrap(), Command::Ping);
        assert_eq!(parse("sleep 250").unwrap(), Command::Sleep { ms: 250 });
        assert_eq!(
            parse("activate kuttu-terminal").unwrap(),
            Command::Activate {
                app: "kuttu-terminal".to_string()
            }
        );
        // Extra whitespace around and between fields is tolerated.
        assert_eq!(
            parse("  move   1   2  ").unwrap(),
            Command::Move { x: 1, y: 2 }
        );
    }

    #[test]
    fn rejects_malformed_lines_without_panicking() {
        assert!(parse("").is_err());
        assert!(parse("move 1").is_err());
        assert!(parse("move one two").is_err());
        assert!(parse("move 1 2 3").is_err());
        assert!(parse("click 4").is_err());
        assert!(parse("click").is_err());
        assert!(parse("key 0").is_err());
        assert!(parse("key 99999").is_err());
        assert!(parse("key nope").is_err());
        assert!(parse("dump").is_err());
        assert!(parse("ping now").is_err());
        assert!(parse("sleep soon").is_err());
        assert!(parse("teleport 1 2").is_err());
        assert!(parse("activate").is_err());
        assert!(parse("activate a b").is_err());
        // The error text names the unknown verb so the log is actionable.
        assert!(parse("teleport 1 2").unwrap_err().contains("teleport"));
    }

    #[test]
    fn marker_args_are_space_free() {
        assert_eq!(Command::Move { x: 1, y: 2 }.args(), "x=1,y=2");
        assert_eq!(Command::Click { button: BTN_RIGHT }.args(), "button=3");
        assert_eq!(Command::Key { evdev: 57 }.args(), "evdev=57");
        assert_eq!(Command::Sleep { ms: 40 }.args(), "ms=40");
        assert_eq!(Command::Ping.args(), "");
        assert_eq!(
            Command::Activate {
                app: "kuttu-files".to_string()
            }
            .args(),
            "app=kuttu-files"
        );
        assert_eq!(Command::Move { x: 1, y: 2 }.verb(), "move");
        assert_eq!(
            Command::Activate {
                app: "a".to_string()
            }
            .verb(),
            "activate"
        );
    }

    #[test]
    fn a_sleep_is_queued_and_only_acked_when_due() {
        let mut agent = AgentState::default();
        agent.queue_sleep(0);
        // Nothing is printed at queue time; `tick` prints once the instant is
        // due. `now + 0` is due immediately.
        agent.tick(Instant::now() + Duration::from_millis(1));
        assert!(agent.sleeps.is_empty());
    }

    #[test]
    fn complete_lines_are_split_and_a_partial_line_is_kept() {
        use std::io::Write;

        // A real FIFO under the temp dir: `open` also covers the mkfifo path.
        let path = std::env::temp_dir().join(format!(
            "kuttu-agent-fifo-test-{}.fifo",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let fifo = AgentFifo::open(&path).expect("create FIFO");
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open FIFO for writing");
        writer.write_all(b"move 1 2\npin").expect("write commands");
        writer.flush().expect("flush commands");

        let lines = fifo.read_lines().expect("read");
        assert_eq!(lines, vec!["move 1 2".to_string()]);
        // The incomplete tail is still buffered, not executed or dropped.
        assert_eq!(fifo.pending.borrow().as_slice(), b"pin");
        let _ = std::fs::remove_file(&path);
    }
}
