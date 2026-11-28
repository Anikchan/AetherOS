//! Codec policy and media discovery for the Player (P4-T14, DA-AC-06).
//!
//! The codec **policy** itself lives in `aether-media` so the Player and the
//! Browser share one decision table (P4-T18a): the public image ships
//! GStreamer (`gst-plugins-base`/`good`) but **not** H.264/AAC (P0-T03); those
//! stay in the optional codec bundle. This module adds the Player side:
//! `gst-discoverer-1.0` probing and the "needs the optional codec bundle"
//! message.
//!
//! * duration from the discoverer replaces the playlist's estimate,
//! * a restricted codec is reported as "needs the optional codec bundle"
//!   instead of failing silently in the pipeline,
//! * a missing discoverer is not an error — playback proceeds and the engine
//!   reports any real failure.
//!
//! Parsing is pure Rust over the discoverer's text output, so the tests use a
//! fabricated `PATH` and never need GStreamer installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::engine::{find_program, EngineCommand, EngineError};
pub use aether_media::{codec_policy, restricted_codec, CodecPolicy, RESTRICTED_CODECS};

/// What discovery found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaInfo {
    pub duration: Option<Duration>,
    /// Caps lines the discoverer reported, e.g. `audio/x-vorbis` or
    /// `video/x-h264`.
    pub audio: Vec<String>,
    pub video: Vec<String>,
    /// True when the discoverer reported an error for the stream.
    pub analysis_failed: bool,
}

impl MediaInfo {
    /// Which restricted codecs the file carries.
    pub fn restricted_codecs(&self) -> Vec<String> {
        aether_media::restricted_codecs(self.audio.iter().chain(self.video.iter()))
    }

    pub fn codec_policy(&self) -> CodecPolicy {
        aether_media::codec_policy(&self.restricted_codecs())
    }

    /// Message the player shows for a blocked file.
    pub fn blocked_message(&self) -> Option<String> {
        aether_media::blocked_message(&self.restricted_codecs())
    }
}

/// Parse `gst-discoverer-1.0` output (plain or `-v`).
///
/// Duration line: `Duration: 0:03:12.345000000`; stream lines carry the caps
/// after a colon: `audio: audio/x-vorbis` (the fake scripts in the tests) or
/// `audio #0: audio/x-vorbis` — the indexed form **every real
/// `gst-discoverer-1.0 -v` prints**, found missing by `tests/real_tools.rs`.
/// Whitespace and section headers are tolerated.
pub fn parse_discoverer(output: &str) -> MediaInfo {
    let mut info = MediaInfo::default();
    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Duration:") {
            info.duration = parse_gst_duration(value.trim());
            continue;
        }
        if let Some(caps) = stream_caps(line, "audio") {
            if !caps.is_empty() {
                info.audio.push(caps);
            }
            continue;
        }
        if let Some(caps) = stream_caps(line, "video") {
            if !caps.is_empty() {
                info.video.push(caps);
            }
            continue;
        }
        if line.contains("Could not") || line.starts_with("Error:") {
            info.analysis_failed = true;
        }
    }
    info
}

/// Caps of a `gst-discoverer-1.0 -v` stream line, in both shapes it prints:
/// `audio: audio/x-wav` and `audio #0: audio/x-wav, rate=44100`.
///
/// Returns `None` for a tag line such as `audio codec: Uncompressed 16-bit PCM
/// audio`, which is a property of the stream, not a stream caps line.
fn stream_caps(line: &str, kind: &str) -> Option<String> {
    let rest = line.strip_prefix(kind)?.trim_start();
    let rest = match rest.strip_prefix('#') {
        // `#0:` / `#1:` — the stream index the real tool prints.
        Some(indexed) => indexed.split_once(':')?.1,
        None => rest.strip_prefix(':')?,
    };
    let caps = rest.trim();
    // `streamheader=(buffer)< … >` is the codec's raw header (4 KB for Theora
    // in one line). It says nothing about the codec family, so it is dropped
    // before the caps reach the policy, the UI or a log line.
    let caps = match caps.find("streamheader=") {
        Some(index) => caps[..index].trim_end_matches([',', ' ']),
        None => caps,
    };
    Some(caps.to_string())
}

/// Parse GStreamer's `H:MM:SS.nnnnnnnnn` duration (hours may exceed 24).
pub fn parse_gst_duration(value: &str) -> Option<Duration> {
    // `gst-discoverer` omits the hour field for clips under an hour in some
    // versions (`00:03.500000000`); accept both forms.
    let negative = value.starts_with('-');
    let value = value.trim_start_matches('-');
    let parts: Vec<&str> = value.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (h.parse::<u64>().ok()?, m.parse::<u64>().ok()?, *s),
        [m, s] => (0, m.parse::<u64>().ok()?, *s),
        _ => return None,
    };
    let (whole, fraction) = match seconds.split_once('.') {
        Some((whole, fraction)) => (whole.parse::<u64>().ok()?, fraction),
        None => (seconds.parse::<u64>().ok()?, ""),
    };
    let nanos = {
        let digits: String = fraction.chars().take(9).collect();
        if digits.is_empty() {
            0
        } else {
            let value = digits.parse::<u64>().ok()?;
            value * 10u64.pow(9 - digits.len() as u32)
        }
    };
    let total = Duration::from_secs(hours * 3600 + minutes * 60 + whole) + Duration::from_nanos(nanos);
    if negative {
        None
    } else {
        Some(total)
    }
}

pub trait MediaProbe {
    fn name(&self) -> &'static str;
    fn probe(&self, uri: &str) -> Result<MediaInfo, EngineError>;
}

/// `gst-discoverer-1.0 -v <uri>` adapter.
pub struct GstDiscoverer {
    program: PathBuf,
}

impl GstDiscoverer {
    pub fn detect() -> Result<GstDiscoverer, EngineError> {
        GstDiscoverer::detect_in(&std::env::var("PATH").unwrap_or_default())
    }

    pub fn detect_in(path_var: &str) -> Result<GstDiscoverer, EngineError> {
        let program = find_program(path_var, "gst-discoverer-1.0").ok_or_else(|| {
            EngineError::NotAvailable("gst-discoverer-1.0 (GStreamer tools)".to_string())
        })?;
        Ok(GstDiscoverer { program })
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn probe_command(&self, uri: &str) -> EngineCommand {
        EngineCommand {
            program: self.program.clone(),
            args: vec!["-v".to_string(), uri.to_string()],
        }
    }
}

impl MediaProbe for GstDiscoverer {
    fn name(&self) -> &'static str {
        "gst-discoverer-1.0"
    }

    fn probe(&self, uri: &str) -> Result<MediaInfo, EngineError> {
        let command = self.probe_command(uri);
        let output = Command::new(&command.program)
            .args(&command.args)
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    EngineError::NotAvailable(command.program.display().to_string())
                } else {
                    EngineError::Failed(format!("{}: {error}", command.command_line()))
                }
            })?;
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() && text.trim().is_empty() {
            return Err(EngineError::Failed(format!(
                "{} exited with {}",
                command.command_line(),
                output.status
            )));
        }
        Ok(parse_discoverer(&text))
    }
}

/// Probe used when no discoverer is installed: playback proceeds and the
/// engine reports failures.
pub struct NoProbe;

impl MediaProbe for NoProbe {
    fn name(&self) -> &'static str {
        "none"
    }

    fn probe(&self, _uri: &str) -> Result<MediaInfo, EngineError> {
        Err(EngineError::NotAvailable(
            "gst-discoverer-1.0 (GStreamer tools)".to_string(),
        ))
    }
}

/// Scripted probe for tests and the headless renderer.
#[derive(Debug, Default)]
pub struct MockProbe {
    info: MediaInfo,
    available: bool,
    calls: Vec<String>,
}

impl MockProbe {
    pub fn new(info: MediaInfo) -> Self {
        MockProbe {
            info,
            available: true,
            calls: Vec::new(),
        }
    }

    pub fn unavailable() -> Self {
        MockProbe {
            info: MediaInfo::default(),
            available: false,
            calls: Vec::new(),
        }
    }

    pub fn calls(&self) -> &[String] {
        &self.calls
    }
}

impl MediaProbe for MockProbe {
    fn name(&self) -> &'static str {
        "mock probe"
    }

    fn probe(&self, uri: &str) -> Result<MediaInfo, EngineError> {
        if !self.available {
            return Err(EngineError::NotAvailable("mock probe".to_string()));
        }
        let _ = uri;
        Ok(self.info.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_discoverer(tag: &str, output: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "aether-discoverer-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("gst-discoverer-1.0");
        let script = format!("#!/bin/sh\ncat <<'EOF'\n{output}EOF\n");
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&path, permissions).unwrap();
        }
        base
    }

    #[test]
    fn durations_parse_with_and_without_hours() {
        assert_eq!(
            parse_gst_duration("0:03:12.345000000"),
            Some(Duration::from_secs(192) + Duration::from_millis(345))
        );
        assert_eq!(
            parse_gst_duration("1:02:03.5"),
            Some(Duration::from_secs(3723) + Duration::from_millis(500))
        );
        assert_eq!(
            parse_gst_duration("00:03.250000000"),
            Some(Duration::from_millis(3250))
        );
        assert_eq!(parse_gst_duration("0:00:00.000000000"), Some(Duration::ZERO));
        assert_eq!(parse_gst_duration("n/a"), None);
        assert_eq!(parse_gst_duration("-0:00:01.0"), None);
    }

    #[test]
    fn discoverer_output_is_parsed() {
        let info = parse_discoverer(
            "Analyzing file:///music/glass.flac\n\
             Done discovering file:///music/glass.flac\n\
             \n\
             Properties:\n\
               Duration: 0:03:52.000000000\n\
               Seekable: yes\n\
             audio: audio/x-vorbis, channels=(int)2, rate=(int)44100\n",
        );
        assert_eq!(info.duration, Some(Duration::from_secs(232)));
        assert_eq!(info.audio, vec!["audio/x-vorbis, channels=(int)2, rate=(int)44100"]);
        assert!(info.video.is_empty());
        assert_eq!(info.codec_policy(), CodecPolicy::Allowed);
        assert!(info.blocked_message().is_none());
        assert!(!info.analysis_failed);
    }

    /// The shape `gst-discoverer-1.0 -v` really prints (GStreamer 1.28): stream
    /// lines carry a `#N` index and the codec is also repeated under
    /// `Codec:`. Found by `tests/real_tools.rs`: the parser used to return no
    /// caps at all for a real file, so a restricted H.264/AAC file would never
    /// have shown the "optional codec bundle" message (DA-AC-06).
    #[test]
    fn real_gst_discoverer_indexed_stream_lines_are_parsed() {
        let output = "Analyzing file:///tmp/clip.mp4\n\
             Done discovering file:///tmp/clip.mp4\n\
             \n\
             Properties:\n\
               Duration: 0:00:02.500000000\n\
               Seekable: yes\n\
               Live: no\n\
               Tags: \n\
                   container format: Quicktime\n\
                   audio codec: MPEG-4 AAC\n\
               audio #0: audio/mpeg, mpegversion=(int)4\n\
                 Tags:\n\
                   audio codec: MPEG-4 AAC\n\
                 Codec:\n\
                   audio/mpeg, mpegversion=(int)4\n\
               video #0: video/x-h264, profile=(string)high\n\
                 Codec:\n\
                   video/x-h264, profile=(string)high\n";
        let info = parse_discoverer(output);
        assert_eq!(info.duration, Some(Duration::from_millis(2500)));
        assert_eq!(info.audio, vec!["audio/mpeg, mpegversion=(int)4"]);
        assert_eq!(info.video, vec!["video/x-h264, profile=(string)high"]);
        // The `audio codec:` tag lines are not stream lines.
        assert_eq!(info.audio.len(), 1);
        // A codec header blob is not a codec family: it is trimmed, so a
        // 4 KB Theora header cannot reach the UI or a log line.
        let with_header = parse_discoverer(
            "video #0: video/x-theora, width=(int)320, streamheader=(buffer)< 8074deadbeef >\n",
        );
        assert_eq!(with_header.video, vec!["video/x-theora, width=(int)320"]);
        let codecs = info.restricted_codecs();
        assert!(codecs.contains(&"H.264".to_string()), "codecs: {codecs:?}");
        assert!(codecs.contains(&"AAC".to_string()), "codecs: {codecs:?}");
        assert!(!info.analysis_failed);
    }

    #[test]
    fn restricted_codecs_are_identified() {
        assert_eq!(restricted_codec("video/x-h264, profile=(string)high"), Some("H.264".into()));
        assert_eq!(restricted_codec("video/x-h265"), Some("H.265/HEVC".into()));
        assert_eq!(
            restricted_codec("audio/mpeg, mpegversion=(int)4, framed=(boolean)true"),
            Some("AAC".into())
        );
        assert_eq!(
            restricted_codec("audio/mpeg, mpegversion=(int)1, layer=(int)3"),
            None,
            "MP3 is not restricted"
        );
        assert_eq!(restricted_codec("audio/x-opus"), None);

        let info = parse_discoverer(
            "Duration: 0:00:10.000000000\n\
             audio: audio/mpeg, mpegversion=(int)4\n\
             video: video/x-h264, width=(int)1920\n",
        );
        let codecs = info.restricted_codecs();
        assert!(codecs.contains(&"H.264".to_string()));
        assert!(codecs.contains(&"AAC".to_string()));
        let message = info.blocked_message().unwrap();
        assert!(message.contains("H.264"));
        assert!(message.contains("AAC"));
        assert!(message.contains("codec bundle"));
    }

    #[test]
    fn discoverer_detection_uses_path() {
        let empty = fake_discoverer("empty", "");
        // Remove the program: detection must fail without panicking.
        std::fs::remove_file(empty.join("gst-discoverer-1.0")).unwrap();
        assert!(GstDiscoverer::detect_in(&empty.display().to_string()).is_err());

        let bin = fake_discoverer(
            "full",
            "Duration: 0:00:05.000000000\naudio: audio/x-vorbis\n",
        );
        let discoverer = GstDiscoverer::detect_in(&format!("/nonexistent:{}", bin.display()))
            .unwrap();
        assert!(discoverer.program().ends_with("gst-discoverer-1.0"));
        let command = discoverer.probe_command("file:///a.flac");
        assert_eq!(command.args, vec!["-v", "file:///a.flac"]);
        assert_eq!(discoverer.name(), "gst-discoverer-1.0");

        let info = discoverer.probe("file:///a.flac").unwrap();
        assert_eq!(info.duration, Some(Duration::from_secs(5)));
        assert_eq!(info.codec_policy(), CodecPolicy::Allowed);

        let _ = std::fs::remove_dir_all(empty);
        let _ = std::fs::remove_dir_all(bin);
    }

    #[test]
    fn no_probe_reports_not_available() {
        let probe = NoProbe;
        let error = probe.probe("file:///a.flac").unwrap_err();
        assert!(error.is_not_available());
        assert_eq!(probe.name(), "none");

        let mock = MockProbe::unavailable();
        assert!(mock.probe("file:///a.flac").is_err());
    }
}
