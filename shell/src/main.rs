//! AetherOS desktop shell entry point (P4, S3).
//!
//! Today the shell runs headlessly: it composes every surface, applies the
//! presentation logic, can render each surface to a PNG, and can verify the
//! layer-shell host contract and the compositor's effect/frame markers against
//! a compositor log. The interactive host (a layer-shell `Platform` over the
//! VRAM/software renderer, proven by spike S1) arrives with the on-device
//! image. Until then this binary is the reproducible way to inspect and verify
//! the shell:
//!
//! ```text
//! aether-shell --render docs/2026/11/23/results/screenshots
//! aether-shell --status
//! aether-shell --interactive --journal /var/log/aether-compositor.log
//! aether-shell --host-check /var/log/aether-compositor.log
//! aether-shell --effects-tier
//! eval "$(aether-shell --effects-env)"
//! aether-shell --effects-check /var/log/aether-compositor.log
//! aether-shell --nohang-check /var/log/aether-compositor.log
//! aether-shell --start-begin
//! ```

use std::path::PathBuf;

use aether_shell::config::SettingsStore;
use aether_shell::effects::{self, EffectSettings};
use aether_shell::nohang::{self, StartLedger};
use aether_shell::render;
use aether_shell::runtime::{FileJournal, HostConfig, ShellHost, DEFAULT_JOURNAL};
use aether_shell::services::CommandServices;
use aether_shell::{Overlay, ShellController, ShellRoot};

fn usage() {
    println!(
        "aether-shell — AetherOS desktop shell (P4)\n\
         \n\
         Usage:\n\
         \x20 aether-shell --render <dir>          render every surface to PNG\n\
         \x20 aether-shell --render-a11y <dir>     render the 150 %/200 % and focus-ring evidence\n\
         \x20 aether-shell --status                print shell state as JSON-ish text\n\
         \x20 aether-shell --interactive [--journal <log>] [--frames <n>] [--frames-out <dir>]\n\
         \x20                            [--act wait|force-quit]\n\
         \x20                                    run the shell host (journal in, surfaces out)\n\
         \x20 aether-shell --host-check <log|->    verify the layer-shell host contract\n\
         \x20 aether-shell --host-plan             print the layer-surface request plan\n\
         \x20 aether-shell --connect [--hold-ms <ms>] [--frames-out <dir>] [--act <panel>]\n\
         \x20                            [--journal <compositor.log>]\n\
         \x20                                    paint the layer surfaces on $WAYLAND_DISPLAY\n\
         \x20                                    (reconnects with bounded backoff, keeps an\n\
         \x20                                    idle desktop committing for the watchdog;\n\
         \x20                                    --journal feeds the right-click markers)\n\
         \x20 aether-shell --keymap <layout> [variant]\n\
         \x20                                    run the shell with this XKB layout instead of\n\
         \x20                                    AETHER_SHELL_KEYMAP / /etc/default/keyboard\n\
         \x20 aether-shell --keymap-check         print the resolved layout and every owned key\n\
         \x20 aether-shell --launch <id>          start a launcher app through the registry argv\n\
         \x20 aether-shell --effects-tier          print the effective glass tier\n\
         \x20 aether-shell --effects-env           print the compositor tier export\n\
         \x20 aether-shell --effects-check <log|-> verify the compositor's effect/frame markers\n\
         \x20 aether-shell --a11y-status           printing accessibility + keyboard plan\n\
         \x20 aether-shell --a11y-env              print the app accessibility exports\n\
         \x20 aether-shell --nohang-check <log|->  verify the no-hang markers and the G-NH2 bound\n\
         \x20 aether-shell --start-begin [log]     count a start (safe mode after 3 failed)\n\
         \x20 aether-shell --start-confirm         record that the session is ready\n\
         \x20 aether-shell --safe-mode-reset       leave safe mode\n\
         \x20 aether-shell --help                  this message"
    );
}

/// How long `--connect` holds the surfaces when `--hold-ms` is not given: one
/// day, the same value `aether-shell-host` passes.
const DEFAULT_HOLD_MS: u64 = 86_400_000;

/// Print the host failure marker on a panic, so the journal / failsafe log
/// shows why the shell died instead of a silent restart loop. The panic still
/// unwinds and the process still exits non-zero (101).
fn install_host_error_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        eprintln!("{}", aether_shell::supervise::panic_line(&info.to_string()));
        previous(info);
    }));
}

/// Value of `--flag <value>` in the argument list (the last occurrence wins).
fn flag(args: &[String], name: &str) -> Option<String> {
    let mut value = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == name {
            value = iter.next().cloned();
        }
    }
    value
}

/// The compositor journal the `--connect` host follows for right-click markers
/// (`--journal`, then `AETHER_COMPOSITOR_LOG`, then the image's `LogsDirectory`
/// path and the historical one).
fn context_journal_path(args: &[String]) -> PathBuf {
    if let Some(path) = flag(args, "--journal") {
        return PathBuf::from(path);
    }
    if let Some(path) = std::env::var_os("AETHER_COMPOSITOR_LOG") {
        return PathBuf::from(path);
    }
    for candidate in ["/var/log/aether/compositor.log", DEFAULT_JOURNAL] {
        if PathBuf::from(candidate).exists() {
            return PathBuf::from(candidate);
        }
    }
    PathBuf::from("/var/log/aether/compositor.log")
}

/// Read a log path, or stdin for `-`.
fn read_source(source: &str) -> Result<String, Box<dyn std::error::Error>> {
    if source == "-" {
        use std::io::Read;
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        Ok(buffer)
    } else {
        std::fs::read_to_string(source)
            .map_err(|error| format!("cannot read compositor log {source}: {error}").into())
    }
}

/// Effective tier from the user's settings, for the session launcher:
/// `AETHER_COMPOSITOR_EFFECT_TIER=$(aether-shell --effects-tier) aether-compositor`.
fn effects_tier() -> EffectSettings {
    EffectSettings::load(&SettingsStore::at_default_location())
}

/// `--keymap <layout> [variant]`: remove the flag from the argument list and make
/// it the process keymap (the strongest source, logged as `source=flag`), so the
/// acceptance harness can test a layout on the Dell without editing
/// `/etc/default/keyboard`.
fn apply_keymap_flag(args: &mut Vec<String>) {
    let Some(index) = args.iter().position(|arg| arg == "--keymap") else {
        return;
    };
    let Some(layout) = args.get(index + 1).cloned() else {
        eprintln!("--keymap needs a layout and an optional variant");
        std::process::exit(2);
    };
    // The variant is optional and must not swallow the next flag.
    let has_variant = args
        .get(index + 2)
        .is_some_and(|arg| !arg.starts_with("--"));
    let variant = if has_variant {
        args[index + 2].clone()
    } else {
        String::new()
    };
    args.drain(index..index + if has_variant { 3 } else { 2 });
    aether_shell::keys::override_keymap(&layout, &variant);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `--keymap` may appear anywhere on the command line; it is read first so
    // every arm below runs on the layout the harness asked for.
    apply_keymap_flag(&mut args);
    match args.first().map(String::as_str) {
        Some("--render") => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("screenshots"));
            for (name, path) in render::render_all(&dir)? {
                println!("AETHER_SHELL_RENDERED {name} -> {path}");
            }
            println!("AETHER_SHELL_RENDER_DONE");
        }
        Some("--render-a11y") => {
            // F1 SHL-18 evidence: 150 % text and the focus ring.
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("screenshots"));
            for (name, path) in render::render_a11y(&dir)? {
                println!("AETHER_SHELL_RENDERED {name} -> {path}");
            }
            println!("AETHER_SHELL_RENDER_A11Y_DONE");
        }
        Some("--interactive") => {
            // G-NH2 / P4: the real shell host. The compositor journal is the
            // only input, so the same loop runs on the image and in the harness
            // (point it at a fixture journal with `--frames`).
            let journal_path = flag(&args, "--journal")
                .or_else(|| std::env::var("AETHER_COMPOSITOR_LOG").ok())
                .unwrap_or_else(|| DEFAULT_JOURNAL.to_string());
            let frames: u64 = flag(&args, "--frames")
                .map(|value| value.parse())
                .transpose()
                .map_err(|error| format!("--frames needs a count: {error}"))?
                .unwrap_or(0);
            let step_ms: u64 = flag(&args, "--step-ms")
                .map(|value| value.parse())
                .transpose()
                .map_err(|error| format!("--step-ms needs milliseconds: {error}"))?
                .unwrap_or(HostConfig::default().step.as_millis() as u64);
            let frames_out = flag(&args, "--frames-out").map(PathBuf::from);
            let act = match flag(&args, "--act").as_deref() {
                None => None,
                Some("wait") => Some(aether_shell::DialogAction::Wait),
                Some("force-quit") | Some("force_quit") => {
                    Some(aether_shell::DialogAction::ForceQuit)
                }
                Some(other) => {
                    eprintln!("--act needs wait or force-quit, not {other}");
                    std::process::exit(2);
                }
            };

            // Resolve the keyboard layout now, so `AETHER_SHELL_KEYMAP` is the
            // first marker in the journal rather than a side effect of the
            // first key press.
            aether_shell::keys::init_keymap();
            aether_ui::render::init()?;
            let ui = ShellRoot::new()?;
            let controller = ShellController::new(
                ui,
                Box::new(CommandServices::new()),
                SettingsStore::at_default_location(),
            );
            // The interactive host launches apps for real; the renderer and
            // `--status` do not.
            controller.set_spawn_apps(true);
            let mut host = ShellHost::new(
                controller,
                Box::new(FileJournal::new(&journal_path)),
                HostConfig {
                    step: std::time::Duration::from_millis(step_ms.max(1)),
                    ..HostConfig::default()
                },
            );
            host.set_auto_action(act);
            println!(
                "AETHER_SHELL_HOST_JOURNAL: path={journal_path} step_ms={step_ms} frames={}",
                if frames == 0 {
                    "until-stopped".to_string()
                } else {
                    frames.to_string()
                }
            );
            let run = host.run_for(frames, frames_out.as_deref(), |lines| {
                for line in lines {
                    println!("{line}");
                }
            })?;
            println!("{}", run.summary_line());
            let terminations = host.take_terminations();
            if !terminations.is_empty() {
                // The intents were published above; the service manager /
                // compositor consumes them from the journal.
                println!(
                    "AETHER_SHELL_HOST_TERMINATIONS_PUBLISHED: count={}",
                    terminations.len()
                );
            }
        }
        Some("--connect") => {
            // P3-T02 → P4: the real layer-shell host. Connects to
            // `$WAYLAND_DISPLAY`, creates the five shell surfaces, paints the
            // Slint scene into them, and reports what the compositor
            // configured and what the shell drew.
            //
            // On-device robustness (2026-11-29): a compositor restart closes
            // the socket, so the host reconnects with bounded backoff instead
            // of repainting the whole desktop from a systemd restart; an idle
            // desktop keeps committing so the compositor's shell watchdog never
            // reports it as stalled; and a failure that cannot be retried
            // leaves an `AETHER_SHELL_HOST_ERROR` marker before the non-zero
            // exit.
            use aether_shell::supervise::{self, HostLoss, Reconnect, ReconnectPolicy};
            use aether_shell::wayland::LayerHost;

            install_host_error_hook();

            // The wrapper (`aether-shell-host`) passes 24 h; the same default
            // applies when the host is started by hand.
            let hold_ms: u64 = flag(&args, "--hold-ms")
                .map(|value| value.parse())
                .transpose()
                .map_err(|error| format!("--hold-ms needs milliseconds: {error}"))?
                .unwrap_or(DEFAULT_HOLD_MS);
            let frames_out = flag(&args, "--frames-out").map(PathBuf::from);
            // Scripted harness action: open a panel before painting, the same
            // way `--interactive --act` presses a dialog button.
            let act = match flag(&args, "--act").as_deref() {
                None => None,
                Some("launcher") => Some(Overlay::Launcher),
                Some("notifications") => Some(Overlay::Notifications),
                Some("control-center") | Some("control-centre") => Some(Overlay::ControlCenter),
                Some("settings") => Some(Overlay::Settings),
                Some("overview") => Some(Overlay::Overview),
                Some("lock") => Some(Overlay::Lock),
                Some(other) => {
                    eprintln!(
                        "--act needs launcher, notifications, control-center, settings, \
                         overview or lock, not {other}"
                    );
                    std::process::exit(2);
                }
            };
            // Which layout the session is about to translate keys with, logged
            // once before the first `AETHER_SHELL_KEY` can appear.
            aether_shell::keys::init_keymap();
            // Right clicks on app windows never arrive on the shell's own
            // `wl_pointer` (the compositor forwards them to the app), so the
            // compositor publishes `AETHER_COMPOSITOR_CONTEXT` in its journal
            // and the host follows it, exactly like the interactive host.
            let context_journal = context_journal_path(&args);
            aether_ui::render::init()?;
            let ui = ShellRoot::new()?;
            let controller = ShellController::new(
                ui,
                Box::new(CommandServices::new()),
                SettingsStore::at_default_location(),
            );
            controller.set_spawn_apps(true);
            if let Some(overlay) = act {
                controller.open(overlay);
            }
            // One host session: connect, create the surfaces, paint and hold.
            // Any error is classified by the supervisor below.
            let policy = ReconnectPolicy::default();
            let mut failures = 0u32;
            loop {
                let started = std::time::Instant::now();
                let session = (|| -> Result<_, String> {
                    let mut host = LayerHost::connect()?;
                    host.watch_journal(Box::new(FileJournal::new(&context_journal)));
                    host.set_frames_out(frames_out.clone());
                    host.create_surfaces(controller.a11y().text_scale)?;
                    let stats = host.run(
                        &controller,
                        std::time::Duration::from_millis(hold_ms),
                        |event| println!("{}", event.line()),
                        |line| println!("{line}"),
                        |line| println!("{line}"),
                    )?;
                    Ok((stats, host.report(), host.last_paint_ms()))
                })();
                let lived = started.elapsed();
                let (stats, report, paint_ms) = match session {
                    Ok(session) => session,
                    Err(why) => {
                        let retry = match supervise::loss_of(&why) {
                            HostLoss::Disconnected => policy.decide(failures, lived),
                            // A protocol error is this client's bug and any
                            // other failure is a contract break: reconnecting
                            // would only repeat it, so surface it and exit.
                            HostLoss::Protocol | HostLoss::Fatal => {
                                Reconnect::GiveUp { attempts: failures }
                            }
                        };
                        match retry {
                            Reconnect::Retry { attempt, after } => {
                                println!("{}", supervise::reconnect_line(attempt, after, &why));
                                std::thread::sleep(after);
                                failures = attempt;
                                continue;
                            }
                            Reconnect::GiveUp { attempts } => {
                                let reason = if supervise::loss_of(&why) == HostLoss::Disconnected {
                                    format!("{why} (gave up after {attempts} reconnect attempts)")
                                } else {
                                    why
                                };
                                eprintln!("{}", supervise::error_line(&reason));
                                // Non-zero: the failsafe journal keeps the
                                // marker and systemd's start limit applies.
                                std::process::exit(1);
                            }
                        }
                    }
                };
                print!("{}", report.summary());
                println!(
                    "{} elapsed_ms={} paint_ms={paint_ms:.3}",
                    stats.summary_line(),
                    lived.as_millis()
                );
                if !report.is_ok() {
                    std::process::exit(1);
                }
                return Ok(());
            }
        }
        Some("--launch") => {
            // P4 launch path: a file manager, the session launcher or the
            // acceptance harness starts an app with `aether-shell --launch
            // <id>`. The registry owns the argv, so the shell never guesses.
            use aether_shell::Spawner;
            let Some(id) = args.get(1) else {
                eprintln!("--launch needs an app id (for example aether-files)");
                std::process::exit(2);
            };
            if aether_shell::desktop::SHELL_OWNED_IDS.contains(&id.as_str()) {
                // Settings and friends are shell surfaces, not processes.
                println!("AETHER_SHELL_LAUNCH: id={id} handled=shell");
                return Ok(());
            }
            let Some(argv) = aether_launcher_registry::launch_argv(id) else {
                eprintln!(
                    "aether-shell: unknown app id '{id}'; it is not in the launcher registry \
                     (see apps/launcher-registry)"
                );
                std::process::exit(2);
            };
            match aether_shell::ProcessSpawner.spawn(&argv) {
                Ok(()) => println!(
                    "AETHER_SHELL_LAUNCH: id={id} source=registry exec={} argv={}",
                    argv[0],
                    argv[1..].join(" ")
                ),
                Err(error) => {
                    eprintln!("aether-shell: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some("--host-check") => {
            // P3-T02: the compositor log proves every shell surface bound and
            // was configured at the size the shell draws.
            let Some(source) = args.get(1) else {
                eprintln!("--host-check needs a compositor log path (or - for stdin)");
                std::process::exit(2);
            };
            let text = read_source(source)?;
            let report = aether_shell::BindingReport::scan(&text);
            print!("{}", report.summary());
            if !report.is_complete() {
                std::process::exit(1);
            }
        }
        Some("--host-plan") => {
            for request in aether_shell::layer_plan() {
                println!(
                    "LAYER_REQUEST name={} namespace={} layer={} anchors={} size={}x{} exclusive_zone={} keyboard={}",
                    request.name,
                    request.namespace,
                    request.layer_name,
                    request.anchors,
                    request.width,
                    request.height,
                    request.exclusive_zone,
                    request.keyboard_interactivity
                );
            }
            println!("AETHER_SHELL_LAYER_PLAN_OK");
        }
        Some("--effects-tier") => {
            println!("{}", effects_tier().effective().as_str());
        }
        Some("--effects-env") => {
            // Sourced by the session launcher before the compositor starts.
            let settings = effects_tier();
            println!(
                "# effects: requested={} reduce-transparency={}",
                settings.requested.as_str(),
                settings.reduce_transparency
            );
            println!("export {}", settings.env_line());
        }
        Some("--effects-check") => {
            // P4-T04 ↔ P3-T05: the compositor's own markers must agree with the
            // persisted tier and prove the frame/idle pipeline (P3-T06).
            let Some(source) = args.get(1) else {
                eprintln!("--effects-check needs a compositor log path (or - for stdin)");
                std::process::exit(2);
            };
            let expected = effects_tier().effective();
            let text = read_source(source)?;
            let report = effects::EffectsReport::scan(&text);
            print!("{}", report.summary(expected));
            if !report.is_complete(expected) {
                std::process::exit(1);
            }
        }
        Some("--nohang-check") => {
            // G-NH2: the compositor's own no-hang markers must show a hang
            // inside the 6 s bound and a shell that is still committing.
            let Some(source) = args.get(1) else {
                eprintln!("--nohang-check needs a compositor log path (or - for stdin)");
                std::process::exit(2);
            };
            let store = SettingsStore::at_default_location();
            let ledger = StartLedger::load(&StartLedger::path(&store));
            let text = read_source(source)?;
            let report = nohang::NoHangReport::scan(&text);
            print!("{}", report.summary(&ledger));
            if !report.is_complete() {
                std::process::exit(1);
            }
        }
        Some("--start-begin") => {
            // Session launcher: count this start before the surfaces bind. The
            // optional argument is the compositor journal, so a shell that was
            // watchdog-restarted three times also enters safe mode.
            let store = SettingsStore::at_default_location();
            let path = StartLedger::path(&store);
            let mut ledger = StartLedger::load(&path);
            if let Some(source) = args.get(1) {
                let text = read_source(source)?;
                ledger.observe_watchdog(&nohang::WatchdogReport::scan(&text));
            }
            let outcome = ledger.begin_start();
            print!("{}", ledger.start_line(&outcome));
            if outcome.safe_mode {
                print!("{}", ledger.safe_mode_line());
            }
            ledger.save(&path)?;
        }
        Some("--start-confirm") => {
            // The session bound every surface: the start is good.
            let store = SettingsStore::at_default_location();
            let path = StartLedger::path(&store);
            let mut ledger = StartLedger::load(&path);
            ledger.confirm_start();
            ledger.save(&path)?;
            println!("AETHER_SHELL_START_CONFIRMED: attempts={}", ledger.attempts);
        }
        Some("--safe-mode-reset") => {
            let store = SettingsStore::at_default_location();
            let path = StartLedger::path(&store);
            let mut ledger = StartLedger::load(&path);
            ledger.reset();
            ledger.save(&path)?;
            println!(
                "AETHER_SHELL_SAFE_MODE_RESET: attempts={} safe_mode=false",
                ledger.attempts
            );
        }
        Some("--a11y-status") => {
            // F1 SHL-18: resolved accessibility switches, the focus indicator
            // contract and the keyboard plan for every shell surface.
            aether_ui::render::init()?;
            let ui = ShellRoot::new()?;
            let controller = ShellController::new(
                ui,
                Box::new(CommandServices::new()),
                SettingsStore::at_default_location(),
            );
            print!("{}", controller.a11y_summary());
        }
        Some("--a11y-env") => {
            // Sourced by the session launcher so apps follow the shell.
            aether_ui::render::init()?;
            let ui = ShellRoot::new()?;
            let controller = ShellController::new(
                ui,
                Box::new(CommandServices::new()),
                SettingsStore::at_default_location(),
            );
            let settings = controller.a11y();
            println!(
                "# a11y: reduce-motion={} text-scale={}%",
                settings.reduce_motion,
                settings.text_scale_percent()
            );
            for line in controller.a11y_env_lines() {
                println!("export {line}");
            }
        }
        Some("--keymap-check") => {
            // The acceptance harness's view of the keymap without a compositor:
            // the resolved layout marker plus one row per key the shell owns,
            // printed from the same table `dispatch` uses.
            let keymap = aether_shell::keys::init_keymap();
            print!("{}", keymap.rows());
        }
        Some("--status") => {
            aether_ui::render::init()?;
            let ui = ShellRoot::new()?;
            let store = SettingsStore::at_default_location();
            let controller = ShellController::with_demo_content(
                ui,
                Box::new(CommandServices::new()),
                store,
            );
            controller.open(Overlay::None);
            let state = controller.state();
            println!("active-app: {}", state.active_app);
            println!("clock: {}", state.clock);
            println!("battery: {}", state.battery_label());
            println!("power-mode: {}", state.power_mode.as_str());
            println!("wifi: {}", state.wifi);
            println!("bluetooth: {}", state.bluetooth);
            println!("focus: {}", state.focus_active());
            println!("notifications: {}", state.notifications.len());
            println!("dock: {}", state.dock_apps().len());
            println!("windows: {}", state.windows.len());
            println!("effects-tier: {}", controller.effect_settings().requested.as_str());
            println!("effects-effective: {}", controller.effect_tier().as_str());
            println!("effects-env: {}", controller.effect_env_line());
            println!("a11y-reduce-motion: {}", controller.a11y().reduce_motion);
            println!("a11y-reduce-transparency: {}", controller.a11y().reduce_transparency);
            println!("a11y-text-scale: {}%", controller.a11y().text_scale_percent());
            println!("a11y-motion-ms: {}", controller.a11y().motion_ms());
            println!("keyboard-focus: {}", controller.focus().line());
            println!("safe-mode: {}", controller.safe_mode());
            println!("start-attempts: {}", controller.startup().attempts);
            let nohang = controller
                .nohang()
                .current()
                .map(|app| format!("not-responding {}", app.id))
                .unwrap_or_else(|| "idle".to_string());
            println!("nohang: {nohang}");
            println!("settings-root: {}", controller.store().root().display());
            println!("AETHER_SHELL_STATUS_OK");
        }
        Some("--help") | None => usage(),
        Some(other) => {
            eprintln!("unknown argument: {other}");
            usage();
            std::process::exit(2);
        }
    }
    Ok(())
}
