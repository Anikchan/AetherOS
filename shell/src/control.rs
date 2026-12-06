//! Shell → compositor control channel.
//!
//! The compositor owns window stacking, but a dock click is a layer-surface
//! event: the compositor receives the press on the dock surface, not on the
//! app's tile, so it cannot tell which app the user meant. The shell does know
//! the tile id and writes one line to the compositor's runtime FIFO (the same
//! channel the on-image agent uses):
//!
//! ```text
//! activate <app-id>
//! ```
//!
//! The compositor raises and focuses that app's topmost window (R25,
//! 2026-12-06). Every failure is reported to the shell log and ignored: a
//! missing compositor must never make a click fail.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Overrides the FIFO path (tests, or a non-root shell).
pub const FIFO_ENV: &str = "KUTTU_AGENT_FIFO";
/// Default path written by `kuttu-session.service` (`RuntimeDirectory=kuttu`).
pub const DEFAULT_FIFO: &str = "/run/kuttu/agent.fifo";

pub fn fifo_path() -> PathBuf {
    std::env::var_os(FIFO_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_FIFO))
}

/// Ask the compositor to bring the running app `id` to the front.
pub fn activate(id: &str) -> Result<(), String> {
    activate_at(&fifo_path(), id)
}

/// The testable form: write the command to `path` instead of the live FIFO.
pub fn activate_at(path: &Path, id: &str) -> Result<(), String> {
    let id = id.trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("invalid app id {id:?}"));
    }
    // O_NONBLOCK: a missing or reader-less FIFO must not stall the paint
    // thread. The compositor opens the FIFO read/write, so a reader is always
    // there while it is running.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| format!("no compositor control channel: {error}"))?;
    file.write_all(format!("activate {id}\n").as_bytes())
        .and_then(|()| file.flush())
        .map_err(|error| format!("cannot write control command: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_activate_line_and_rejects_bad_ids() {
        let path = std::env::temp_dir().join(format!(
            "kuttu-control-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::File::create(&path).unwrap();
        activate_at(&path, "kuttu-terminal").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "activate kuttu-terminal\n"
        );
        assert!(activate_at(&path, "").is_err());
        assert!(activate_at(&path, "bad id").is_err());
        assert!(activate_at(&path, "x".repeat(65).as_str()).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
