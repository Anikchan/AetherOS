//! DA-AC-06 against **real GStreamer**: the Player plays one file per base codec.
//!
//! `tests/codec.rs`, `tests/transport_edges.rs` and the engine's unit tests use
//! fabricated `gst-play-1.0` / `gst-discoverer-1.0` scripts on a temporary
//! `PATH`, so the parsing and transport logic is proven everywhere. This test is
//! the other half: it needs GStreamer installed (`brew install gstreamer`,
//! `apt-get install gstreamer1.0-tools gstreamer1.0-plugins-base
//! gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly`) and then, for every
//! codec family the base image ships (`aether_media::BASE_AUDIO_CODECS` /
//! `BASE_VIDEO_CODECS`):
//!
//! 1. builds a real fixture file with `gst-launch-1.0` (encode side),
//! 2. probes it with the real `gst-discoverer-1.0` through
//!    [`aether_player::GstDiscoverer`] and asserts the duration/codec it
//!    reports, and that the file is **not** blocked by the codec policy,
//! 3. plays it with the real `gst-play-1.0` through
//!    [`aether_player::GStreamerEngine`] and asserts the pipeline exits 0.
//!
//! The only substitution is the audio/video sink: the test `PATH` carries a
//! two-line wrapper that adds `--audiosink=fakesink --videosink=fakesink` and
//! records the exit status, because a dev host or a CI runner has no audio
//! device. The decoder, demuxer and pipeline are the real ones — a missing
//! codec makes `gst-play-1.0` exit non-zero and the test fails.
//!
//! When GStreamer is missing the test prints a `SKIP` line and passes.
//!
//! ```text
//! cargo test -p aether-player --test real_tools -- --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use aether_player::codec::{GstDiscoverer, MediaProbe};
use aether_player::engine::Engine;
use aether_player::{EngineError, GStreamerEngine};

/// One fixture to generate, probe and play.
struct Format {
    /// Name used in the file name and the failure messages.
    name: &'static str,
    /// Fixture file name (the extension matters for GStreamer's typefinder).
    file: &'static str,
    /// `gst-launch-1.0` pipeline that writes the file (`$OUT` is the location).
    pipeline: &'static str,
    /// Caps fragment the discoverer must report for the audio or video stream.
    expect_caps: &'static str,
}

/// The base image's audio codecs (`aether_media::BASE_AUDIO_CODECS`) and a
/// representative of every base video codec (`BASE_VIDEO_CODECS`).
const FORMATS: &[Format] = &[
    Format {
        name: "wav/pcm",
        file: "tone.wav",
        pipeline: "audiotestsrc num-buffers=40 ! wavenc ! filesink location=$OUT",
        expect_caps: "audio/x-wav",
    },
    Format {
        name: "flac",
        file: "tone.flac",
        pipeline: "audiotestsrc num-buffers=40 ! flacenc ! filesink location=$OUT",
        expect_caps: "audio/x-flac",
    },
    Format {
        name: "vorbis/ogg",
        file: "tone-vorbis.ogg",
        pipeline: "audiotestsrc num-buffers=40 ! vorbisenc ! oggmux ! filesink location=$OUT",
        expect_caps: "audio/x-vorbis",
    },
    Format {
        name: "opus/ogg",
        file: "tone-opus.ogg",
        pipeline: "audiotestsrc num-buffers=40 ! opusenc ! oggmux ! filesink location=$OUT",
        expect_caps: "audio/x-opus",
    },
    Format {
        name: "mp3",
        file: "tone.mp3",
        pipeline: "audiotestsrc num-buffers=40 ! lamemp3enc ! filesink location=$OUT",
        expect_caps: "audio/mpeg",
    },
    Format {
        name: "vp8/webm",
        file: "clip-vp8.webm",
        pipeline: "videotestsrc num-buffers=20 ! vp8enc ! webmmux ! filesink location=$OUT",
        expect_caps: "video/x-vp8",
    },
    Format {
        name: "theora/ogg",
        file: "clip-theora.ogv",
        pipeline: "videotestsrc num-buffers=20 ! theoraenc ! oggmux ! filesink location=$OUT",
        expect_caps: "video/x-theora",
    },
];

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-player-realtools-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// `gst-launch-1.0` pipeline → `out`. Returns its stderr when it fails, so a
/// missing encoder is reported as a codec gap instead of a mysterious failure.
///
/// `gst-launch-1.0` takes the elements as separate arguments (`audiotestsrc
/// num-buffers=40 ! wavenc ! filesink location=…`), so the pipeline string is
/// split on whitespace — quoting the whole pipeline as one argument is a
/// syntax error.
fn generate(gst_launch: &Path, pipeline: &str, out: &Path) -> Result<(), String> {
    let pipeline = pipeline.replace("$OUT", &out.display().to_string());
    let mut command = Command::new(gst_launch);
    command.arg("-q");
    command.args(pipeline.split_whitespace());
    let output = command.output().map_err(|error| error.to_string())?;
    if out.is_file() && std::fs::metadata(out).map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(());
    }
    Err(format!(
        "gst-launch-1.0 could not build {} ({}): {}",
        out.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// A `gst-play-1.0` wrapper that adds a null sink and records the exit status.
///
/// `AETHER_GST_PLAY_LOG` is baked in, so the real adapter still runs the real
/// player binary; only the audio/video device is replaced.
fn write_play_wrapper(dir: &Path, real: &Path, log: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join("gst-play-1.0");
    let script = format!(
        "#!/bin/sh\n\
         # Test shim: real gst-play-1.0 with a null audio/video sink (no device here).\n\
         '{}' --audiosink=fakesink --videosink=fakesink \"$@\" > '{}' 2>&1\n\
         printf '%s' \"$?\" > '{}.status'\n",
        real.display(),
        log.display(),
        log.display()
    );
    std::fs::write(&wrapper, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    wrapper
}

#[test]
fn the_player_plays_one_file_per_base_codec_with_real_gstreamer() {
    let (Some(gst_play), Some(gst_launch)) = (
        find_on_path("gst-play-1.0"),
        find_on_path("gst-launch-1.0"),
    ) else {
        println!(
            "SKIP the_player_plays_one_file_per_base_codec_with_real_gstreamer: \
             GStreamer is not on PATH (gst-play-1.0/gst-launch-1.0); install it to run \
             DA-AC-06 against the real tools"
        );
        return;
    };

    let dir = temp_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("gst-play.log");
    let wrapper = write_play_wrapper(&dir, &gst_play, &log);
    // Only the wrapper's directory: the discoverer and gst-launch-1.0 are
    // still resolved from the real PATH, and gst-play-1.0 resolves to the shim.
    let shim_path = format!(
        "{}:{}",
        wrapper.parent().unwrap().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut engine = GStreamerEngine::detect_in(&shim_path).expect("the wrapper is on PATH");
    let discoverer = GstDiscoverer::detect_in(&shim_path).expect("gst-discoverer-1.0 is on PATH");

    let mut played: Vec<&str> = Vec::new();
    let mut unsupported: Vec<String> = Vec::new();

    for format in FORMATS {
        let file = dir.join(format.file);
        if let Err(reason) = generate(&gst_launch, format.pipeline, &file) {
            // The encoder is missing on this host: record it, do not fail the
            // whole acceptance on an optional plugin set.
            println!("SKIP format {} — {reason}", format.name);
            unsupported.push(format.name.to_string());
            continue;
        }
        let uri = format!("file://{}", file.display());

        // --- discovery: duration, codec family, codec policy ---------------
        let info = discoverer
            .probe(&uri)
            .unwrap_or_else(|error| panic!("{}: discoverer failed: {error:?}", format.name));
        println!(
            "discovered {}: duration={:?} audio={:?} video={:?}",
            format.name, info.duration, info.audio, info.video
        );
        assert!(
            !info.analysis_failed,
            "{}: the discoverer reported a broken stream",
            format.name
        );
        let duration = info
            .duration
            .unwrap_or_else(|| panic!("{}: no duration reported", format.name));
        assert!(
            duration >= Duration::from_millis(500),
            "{}: duration {duration:?} looks empty",
            format.name
        );
        let caps = info.audio.iter().chain(info.video.iter()).cloned().collect::<Vec<_>>();
        assert!(
            caps.iter().any(|caps| caps.contains(format.expect_caps)),
            "{}: expected caps like {} in {:?}",
            format.name,
            format.expect_caps,
            caps
        );
        assert_eq!(
            info.restricted_codecs(),
            Vec::<String>::new(),
            "{}: a base-image codec must not be restricted",
            format.name
        );
        assert!(
            info.blocked_message().is_none(),
            "{}: the codec policy blocked a base-image format",
            format.name
        );

        // --- playback: the real pipeline must exit 0 ------------------------
        let _ = std::fs::remove_file(format!("{}.status", log.display()));
        engine
            .play(&uri)
            .unwrap_or_else(|error| panic!("{}: play failed: {error:?}", format.name));
        assert_eq!(engine.current_uri(), Some(uri.as_str()));
        let status_file = PathBuf::from(format!("{}.status", log.display()));
        let deadline = Instant::now() + Duration::from_secs(30);
        while !status_file.exists() {
            assert!(
                Instant::now() < deadline,
                "{}: gst-play-1.0 did not finish within 30 s\n--- log ---\n{}",
                format.name,
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = std::fs::read_to_string(&status_file).unwrap_or_default();
        let output = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(
            status.trim(),
            "0",
            "{}: gst-play-1.0 exited {} — the pipeline could not decode/play the file\n--- log ---\n{output}",
            format.name,
            status.trim()
        );
        assert!(
            !output.to_lowercase().contains("no element"),
            "{}: a decoder is missing:\n{output}",
            format.name
        );
        engine.stop().expect("stop");
        played.push(format.name);
    }

    println!(
        "PLAYED {} formats with real GStreamer: {:?}; not encodable on this host: {:?}",
        played.len(),
        played,
        unsupported
    );
    assert!(
        played.len() >= 5,
        "only {} of {} base formats could be generated and played: {:?}",
        played.len(),
        FORMATS.len(),
        played
    );

    std::fs::remove_dir_all(&dir).ok();
    // A missing engine is reported, never a panic (the UI shows it).
    let missing = GStreamerEngine::detect_in(&dir.join("nope").display().to_string());
    assert!(matches!(missing, Err(EngineError::NotAvailable(_))));
}
