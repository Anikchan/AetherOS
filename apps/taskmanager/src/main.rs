//! `aether-taskmanager` — Activity Manager core CLI (P5-T07, F13).
//!
//! The Slint window is a thin binding over this CLI: every metric, action and
//! export below is the same code the window calls.
//!
//! Usage:
//!   aether-taskmanager --once [--json] [--limit N] [--sort cpu|memory] [--sample-window SECS]
//!   aether-taskmanager --tui [--interval SECS]
//!   aether-taskmanager --accuracy-contract
//!   aether-taskmanager --spike-s7 [--sys-root PATH] [--report PATH]
//!   aether-taskmanager --end-task PID [--force] [--yes]
//!   aether-taskmanager --efficiency PID on|off [--yes]
//!   aether-taskmanager --export PATH [--format csv|json|text]
//!   aether-taskmanager --startup-list | --startup-disable FILE | --startup-enable FILE
//!   aether-taskmanager --services | --users
//!   aether-taskmanager --energy-contract
//!   aether-taskmanager --service-actions
//!   aether-taskmanager --service-action UNIT start|stop|restart [--yes]
//!   aether-taskmanager --polkit-policy
//!   aether-taskmanager --pack-d-contract
//!   aether-taskmanager --shortcut [--windows-profile]
//!   aether-taskmanager --tab processes|performance|battery|sensors
//!   aether-taskmanager --render DIR
//!
//! `--yes` is required for real signals and nice changes; without it actions
//! run in dry-run mode and print what they would do.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aether_lifecycled::daemon::MetricsSnapshot;
use aether_powerd::analytics::BatteryAnalytics;

use aether_taskmanager::collect::ProcFs;
use aether_taskmanager::launch::{
    launch_mode, refresh_marker, reduce_motion, LaunchMode, REFRESH_INTERVAL,
};
use aether_taskmanager::manager::{ActivityManager, EndTaskOutcome};
use aether_taskmanager::model::{
    BatteryView, ExportFormat, PerformanceHistory, ProcessRow, SensorReading, ServiceRow,
    StartupItem, SystemSample, Tab, UserSession,
};
use aether_taskmanager::pack_d::{AppCpuTime, AppNetworkHistory};
use aether_taskmanager::s7;
use aether_taskmanager::window::{ActivityManagerWindow, RENDER_HEIGHT, RENDER_WIDTH};

#[derive(Default)]
struct Args {
    once: bool,
    json: bool,
    tui: bool,
    spike_s7: bool,
    energy_contract: bool,
    accuracy_contract: bool,
    sample_window: f64,
    sort: Option<String>,
    service_actions: bool,
    service_action: Option<(String, String)>,
    polkit_policy: bool,
    pack_d_contract: bool,
    pack_d_history: Option<PathBuf>,
    shortcut: bool,
    windows_profile: bool,
    tab: Option<String>,
    limit: Option<usize>,
    interval: u64,
    end_task: Option<u32>,
    efficiency: Option<(u32, bool)>,
    force: bool,
    yes: bool,
    export: Option<PathBuf>,
    format: Option<String>,
    startup_list: bool,
    startup_disable: Option<String>,
    startup_enable: Option<String>,
    services: bool,
    users: bool,
    sys_root: Option<PathBuf>,
    proc_root: Option<PathBuf>,
    report: Option<PathBuf>,
    lifecycle_status: Option<PathBuf>,
    battery_status: Option<PathBuf>,
    power_history: Option<PathBuf>,
    render: Option<PathBuf>,
}

fn parse_args(argv: Vec<String>) -> Args {
    let mut args = Args {
        interval: 1,
        // One-shot listings measure over a real window so the CPU column is a
        // measurement, not a zero from the first sample.
        sample_window: 1.0,
        ..Default::default()
    };
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next().unwrap_or_else(|| {
                eprintln!("{name} needs a value");
                std::process::exit(2);
            })
        };
        match arg.as_str() {
            "--once" => args.once = true,
            "--json" => args.json = true,
            "--tui" => args.tui = true,
            "--spike-s7" => args.spike_s7 = true,
            "--energy-contract" => args.energy_contract = true,
            "--accuracy-contract" => args.accuracy_contract = true,
            "--sample-window" => {
                args.sample_window = value("--sample-window").parse().unwrap_or(1.0)
            }
            "--sort" => args.sort = Some(value("--sort")),
            "--service-actions" => args.service_actions = true,
            "--service-action" => {
                let unit = value("--service-action");
                let action = value("--service-action");
                args.service_action = Some((unit, action));
            }
            "--pack-d-contract" => args.pack_d_contract = true,
            "--polkit-policy" => args.polkit_policy = true,
            "--pack-d-history" => {
                args.pack_d_history = Some(PathBuf::from(value("--pack-d-history")))
            }
            "--shortcut" => args.shortcut = true,
            "--windows-profile" => args.windows_profile = true,
            "--tab" => args.tab = Some(value("--tab")),
            "--limit" => args.limit = value("--limit").parse().ok(),
            "--interval" => args.interval = value("--interval").parse().unwrap_or(1),
            "--end-task" => args.end_task = value("--end-task").parse().ok(),
            "--efficiency" => {
                let pid = value("--efficiency").parse().unwrap_or(0);
                let mode = value("--efficiency");
                args.efficiency = Some((pid, mode == "on"));
            }
            "--force" => args.force = true,
            "--dry-run" => args.yes = false,
            "--yes" => args.yes = true,
            "--export" => args.export = Some(PathBuf::from(value("--export"))),
            "--format" => args.format = Some(value("--format")),
            "--startup-list" => args.startup_list = true,
            "--startup-disable" => args.startup_disable = Some(value("--startup-disable")),
            "--startup-enable" => args.startup_enable = Some(value("--startup-enable")),
            "--services" => args.services = true,
            "--users" => args.users = true,
            "--sys-root" => args.sys_root = Some(PathBuf::from(value("--sys-root"))),
            // Fixture trees for verification (os-build/test/taskmanager-accuracy-selftest.sh):
            // the sampler reads exactly these roots, so a host without /proc can
            // still exercise the shipped measurement path.
            "--proc-root" => args.proc_root = Some(PathBuf::from(value("--proc-root"))),
            "--report" => args.report = Some(PathBuf::from(value("--report"))),
            "--lifecycle-status" => {
                args.lifecycle_status = Some(PathBuf::from(value("--lifecycle-status")))
            }
            "--battery-status" => {
                args.battery_status = Some(PathBuf::from(value("--battery-status")))
            }
            "--power-history" => {
                args.power_history = Some(PathBuf::from(value("--power-history")))
            }
            "--render" => args.render = Some(PathBuf::from(value("--render"))),
            "-h" | "--help" => {
                println!("usage: aether-taskmanager [--once|--tui|--spike-s7|--end-task PID|--efficiency PID on|off|--render DIR] [--json] [--limit N] [--sort cpu|memory] [--sample-window SECS] [--proc-root DIR] [--dry-run]");
                println!("       aether-taskmanager --energy-contract | --accuracy-contract | --service-actions | --service-action UNIT start|stop|restart [--yes] | --polkit-policy | --pack-d-contract");
                println!("       aether-taskmanager --pack-d-history PATH --tab app-history");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    args
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One snapshot with a measured CPU window (`--sample-window`, default 1 s).
///
/// The window is what makes the CPU column a measurement: the sampler needs a
/// first pass to seed the per-PID `(utime + stime)` counters, so a single pass
/// would report 0 % for every process.
fn take_snapshot(
    manager: &mut ActivityManager,
    args: &Args,
) -> std::io::Result<aether_taskmanager::Snapshot> {
    let window = Duration::from_secs_f64(args.sample_window.max(0.0));
    if window.is_zero() {
        manager.refresh(epoch_ms())
    } else {
        manager.refresh_windowed(epoch_ms(), window)
    }
}

/// Sort the Processes list by the requested key (`--sort cpu|memory`).
fn sort_rows(rows: &mut [ProcessRow], key: Option<&str>) {
    use std::cmp::Ordering;
    match key.unwrap_or("cpu") {
        "memory" => rows.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes)),
        _ => rows.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(Ordering::Equal)
        }),
    }
}

/// The accuracy footer the text modes print: the same sentence the window's
/// footer shows, so the CLI cannot describe the numbers differently.
fn accuracy_footer(manager: &ActivityManager) -> String {
    aether_taskmanager::footer_note(&manager.cpu_formula())
}

fn main() {
    let startup = aether_launcher_registry::handle_launch_arg(
        "aether-taskmanager",
        std::env::args().skip(1),
    );
    if let Some(code) = startup.exit {
        std::process::exit(code);
    }
    // A bare launch (the shell spawns `<exec> --launch <id>` and the registry
    // strips the flags) opens the window; any flag keeps the CLI contract.
    let mode = launch_mode(&startup.rest);
    let args = parse_args(startup.rest);
    if args.energy_contract {
        let contract = aether_taskmanager::EnergyImpact::contract();
        println!("{}", serde_json::to_string_pretty(&contract).unwrap_or_default());
        return;
    }
    if args.accuracy_contract {
        let contract = aether_taskmanager::AccuracyContract::published();
        println!("{}", serde_json::to_string_pretty(&contract).unwrap_or_default());
        return;
    }
    if args.service_actions {
        let contract = aether_taskmanager::ServiceActionContract::default();
        println!("{}", serde_json::to_string_pretty(&contract).unwrap_or_default());
        return;
    }
    if let Some((unit, action_key)) = &args.service_action {
        let Some(action) = aether_taskmanager::ServiceAction::from_key(action_key) else {
            eprintln!("unknown service action: {action_key} (start, stop, restart)");
            std::process::exit(2);
        };
        let mut prompt = aether_taskmanager::ServiceActionPrompt::new();
        match prompt.request(unit, action) {
            aether_taskmanager::ServiceActionRequest::Confirm { plan } => {
                println!("{}", plan.prompt.title);
                println!("{}", plan.prompt.message);
                println!("{}", plan.prompt.detail);
                println!("command: {}", plan.command_line());
                println!(
                    "bus: {}",
                    aether_taskmanager::systemd_argv(&plan).join(" ")
                );
                if args.yes {
                    // The explicit confirm: only now does the plan reach the
                    // systemd D-Bus executor (hardware-gated on AetherOS).
                    let executor = aether_taskmanager::SystemdDbusExecutor::system();
                    match prompt.confirm(&executor) {
                        aether_taskmanager::ServiceActionOutcome::Executed { output, .. } => {
                            println!("{output}");
                            println!("SERVICE_ACTION_EXECUTED");
                        }
                        aether_taskmanager::ServiceActionOutcome::Failed { reason, .. } => {
                            eprintln!("failed: {reason}");
                            println!("SERVICE_ACTION_FAILED");
                            std::process::exit(1);
                        }
                        other => {
                            eprintln!("unexpected outcome: {other:?}");
                            println!("SERVICE_ACTION_FAILED");
                            std::process::exit(1);
                        }
                    }
                } else {
                    println!("No command is run: the plan waits for the permission prompt.");
                    println!("Pass --yes to confirm it.");
                    println!("SERVICE_ACTION_PLAN_OK");
                }
            }
            aether_taskmanager::ServiceActionRequest::Refused { reason, .. } => {
                eprintln!("refused: {reason}");
                println!("SERVICE_ACTION_REFUSED");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.polkit_policy {
        print!(
            "{}",
            aether_taskmanager::polkit_policy_xml(
                &aether_taskmanager::ServiceActionContract::default()
            )
        );
        return;
    }
    if args.pack_d_contract {
        let contract = aether_taskmanager::PackDContract::published();
        println!("{}", serde_json::to_string_pretty(&contract).unwrap_or_default());
        return;
    }
    if args.shortcut {
        let binding = aether_taskmanager::ShortcutBinding::default();
        let mut payload = serde_json::to_value(&binding).unwrap_or_default();
        if let Some(object) = payload.as_object_mut() {
            object.insert(
                "active_accel".into(),
                serde_json::Value::String(binding.accel(args.windows_profile).to_string()),
            );
            object.insert(
                "profile".into(),
                serde_json::Value::String(
                    if args.windows_profile { "windows" } else { "default" }.into(),
                ),
            );
        }
        println!("{}", serde_json::to_string_pretty(&payload).unwrap_or_default());
        return;
    }
    let mut roots = ProcFs::system();
    if let Some(root) = &args.proc_root {
        roots.proc_root = root.clone();
    }
    if let Some(root) = &args.sys_root {
        roots.sys_root = root.clone();
    }
    let mut manager = ActivityManager::new(roots.clone(), !args.yes);

    if let Some(dir) = &args.render {
        render_window(dir, &args, &mut manager);
        return;
    }

    if mode == LaunchMode::Window {
        if let Err(error) = run_window(&args, manager) {
            eprintln!("cannot open the Activity Manager window: {error}");
            std::process::exit(1);
        }
        return;
    }

    if args.spike_s7 {
        let report = s7::run(args.sys_root.clone().unwrap_or(roots.sys_root.clone()));
        let markdown = s7::to_markdown(&report);
        if let Some(path) = &args.report {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, &markdown);
            println!("spike report: {}", path.display());
        } else {
            print!("{markdown}");
        }
        println!("SPIKE_S7_{:?}", report.verdict);
        return;
    }

    if let Some(pid) = args.end_task {
        let outcome = manager.end_task(pid, args.force);
        match outcome {
            EndTaskOutcome::Signalled { pid, force } => println!(
                "Sent {} to {pid}. Unsaved work may be lost; apps using the lifecycle SDK saved state first.",
                if force { "SIGKILL" } else { "SIGTERM" }
            ),
            EndTaskOutcome::DryRun { pid, force } => println!(
                "Dry run: would send {} to {pid} (pass --yes to act)",
                if force { "SIGKILL" } else { "SIGTERM" }
            ),
            EndTaskOutcome::Refused { pid, reason } => {
                eprintln!("Refused to end {pid}: {reason}");
                std::process::exit(1);
            }
        }
        return;
    }

    if let Some((pid, enabled)) = args.efficiency {
        match manager.set_efficiency(pid, enabled) {
            Ok(()) => println!(
                "Efficiency mode {} for {pid}{}",
                if enabled { "enabled" } else { "disabled" },
                if args.yes { "" } else { " (dry run)" }
            ),
            Err(error) => {
                eprintln!("efficiency mode failed: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    if args.startup_list {
        for item in manager.startup_items() {
            println!(
                "{} {} {} {}",
                if item.enabled { "enabled " } else { "disabled" },
                match item.scope {
                    aether_taskmanager::model::StartupScope::User => "user  ",
                    aether_taskmanager::model::StartupScope::System => "system",
                },
                item.name,
                item.desktop_file
            );
        }
        return;
    }

    if let Some(file) = args.startup_disable.as_deref() {
        manager.set_startup_enabled(file, false).unwrap_or_else(|error| {
            eprintln!("startup disable failed: {error}");
            std::process::exit(1);
        });
        println!("disabled startup item: {file}");
        return;
    }

    if let Some(file) = args.startup_enable.as_deref() {
        manager.set_startup_enabled(file, true).unwrap_or_else(|error| {
            eprintln!("startup enable failed: {error}");
            std::process::exit(1);
        });
        println!("enabled startup item: {file}");
        return;
    }

    if args.services {
        for service in manager.services() {
            println!(
                "{} {} {} {}",
                service.unit, service.load, service.active, service.description
            );
        }
        return;
    }

    if args.users {
        for user in manager.users() {
            println!("{} {} {}", user.uid, user.user, user.seat.unwrap_or_default());
        }
        return;
    }

    let lifecycle = args.lifecycle_status.as_ref().and_then(|path| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<MetricsSnapshot>(&text).ok())
    });
    let analytics = args.power_history.as_ref().and_then(|path| {
        BatteryAnalytics::load(path).ok()
    });
    // The Pack D hourly buckets written by aether-powerd, so the App history
    // network column shows history the daemon recorded while the window was shut.
    let pack_d_network = args
        .pack_d_history
        .as_ref()
        .and_then(|path| aether_powerd::pack_d::load_history(path).ok());

    let apply_context = |manager: &mut ActivityManager, rows: &mut Vec<_>| {
        if let Some(metrics) = &lifecycle {
            manager.merge_lifecycle(rows, metrics);
        }
        if let Some(analytics) = &analytics {
            manager.apply_energy_impact(rows, analytics);
        }
    };

    if let Some(name) = args.tab.as_deref() {
        let tab = aether_taskmanager::model::Tab::from_key(name).unwrap_or_else(|| {
            eprintln!(
                "unknown tab: {name} (processes, performance, battery, sensors, app-history, startup-apps, users, details, services)"
            );
            std::process::exit(2);
        });
        // On hosts without /proc (the macOS dev host) the tab still prints its
        // explicit "Not reported" fallbacks instead of failing.
        let (mut rows, system, history) = match take_snapshot(&mut manager, &args) {
            Ok(snapshot) => (snapshot.rows, snapshot.system, snapshot.history),
            Err(error) => {
                eprintln!("sampling unavailable ({error}); printing tab fallbacks");
                (
                    Vec::new(),
                    aether_taskmanager::SystemSample::default(),
                    aether_taskmanager::PerformanceHistory::default(),
                )
            }
        };
        apply_context(&mut manager, &mut rows);
        match tab {
            aether_taskmanager::model::Tab::Processes => {
                sort_rows(&mut rows, args.sort.as_deref());
                print!("{}", ActivityManager::performance_text(&system));
                println!();
                print!("{}", ActivityManager::export(&rows, ExportFormat::Text));
                println!("{}", accuracy_footer(&manager));
            }
            aether_taskmanager::model::Tab::Performance => {
                print!(
                    "{}",
                    aether_taskmanager::performance_report(
                        &aether_taskmanager::performance_view(&system, &history)
                    )
                );
            }
            aether_taskmanager::model::Tab::Battery => {
                let status = args
                    .battery_status
                    .as_ref()
                    .and_then(|path| manager.battery_view(path));
                let view = aether_taskmanager::battery_view(
                    status.as_ref().or(system.battery.as_ref()),
                    analytics.as_ref(),
                    epoch_ms() / 1000,
                );
                print!("{}", aether_taskmanager::battery_report(&view));
            }
            aether_taskmanager::model::Tab::Sensors => {
                let sensors =
                    aether_taskmanager::collect::read_sensors(&roots.sys_root);
                let view = aether_taskmanager::sensors_view(&sensors, &system);
                print!("{}", aether_taskmanager::sensors_report(&view));
            }
            other => {
                let view = table_for(
                    &manager,
                    other,
                    &rows,
                    analytics.as_ref(),
                    pack_d_network.as_ref(),
                );
                print!("{}", aether_taskmanager::table_report(&view));
            }
        }
        return;
    }

    if args.tui {
        loop {
            let snapshot = match take_snapshot(&mut manager, &args) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    eprintln!("sampling failed: {error}");
                    std::process::exit(1);
                }
            };
            let mut rows = snapshot.rows.clone();
            apply_context(&mut manager, &mut rows);
            rows.sort_by(|a, b| {
                b.cpu_percent
                    .partial_cmp(&a.cpu_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            print!("\x1b[2J\x1b[H");
            println!("Activity Manager — Processes (Ctrl+C to exit)\n");
            print!("{}", ActivityManager::performance_text(&snapshot.system));
            println!();
            println!(
                "{:<28} {:>7} {:>5} {:>8} {:>10} {:>8}",
                "Name", "PID", "State", "CPU %", "Memory", "Energy"
            );
            for row in rows.iter().take(args.limit.unwrap_or(40)) {
                println!(
                    "{:<28} {:>7} {:>5} {:>8.1} {:>10} {:>8}",
                    truncate(&row.name, 28),
                    row.pid,
                    row.state,
                    row.cpu_percent,
                    aether_taskmanager::manager::human_bytes(row.memory_bytes),
                    row.energy.label()
                );
            }
            let _ = std::io::stdout().flush();
            std::thread::sleep(Duration::from_secs(args.interval.max(1)));
        }
    }

    // Default / --once.
    if let Some(path) = &args.export {
        let mut rows = match take_snapshot(&mut manager, &args) {
            Ok(snapshot) => snapshot.rows,
            Err(error) => {
                eprintln!("sampling failed: {error}");
                std::process::exit(1);
            }
        };
        apply_context(&mut manager, &mut rows);
        let format = match args.format.as_deref().unwrap_or("csv") {
            "json" => ExportFormat::Json,
            "text" => ExportFormat::Text,
            _ => ExportFormat::Csv,
        };
        let content = ActivityManager::export(&rows, format);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, &content).unwrap_or_else(|error| {
            eprintln!("export failed: {error}");
            std::process::exit(1);
        });
        println!("exported {} rows to {}", rows.len(), path.display());
        return;
    }

    let snapshot = match take_snapshot(&mut manager, &args) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("sampling failed: {error}");
            std::process::exit(1);
        }
    };
    let mut rows = snapshot.rows.clone();
    apply_context(&mut manager, &mut rows);
    sort_rows(&mut rows, args.sort.as_deref());
    if args.limit.is_some() {
        rows.truncate(args.limit.unwrap_or(rows.len()));
    }

    if args.json {
        // The shell reads this: the rows plus the formula that produced them, so
        // a percentage can never be shown without the window it was measured
        // over.
        let formula = manager.cpu_formula();
        let payload = serde_json::json!({
            "system": snapshot.system,
            "rows": rows,
            "accuracy": {
                "cpu_formula": formula.expression(),
                "clock_ticks_per_second": formula.clock_ticks_per_second,
                "window_secs": manager.sampler_window_secs(),
                "convention": aether_taskmanager::CPU_CONVENTION,
                "footer": aether_taskmanager::footer_note(&formula),
            },
            "cgroup_memory": snapshot.system.cgroup_memory,
            "battery": args.battery_status.as_ref().and_then(|path| manager.battery_view(path)),
            "tabs": manager.tabs().iter().map(|tab| tab.label()).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap_or_default());
    } else {
        println!("Activity Manager — Processes\n");
        print!("{}", ActivityManager::performance_text(&snapshot.system));
        println!();
        print!("{}", ActivityManager::export(&rows, ExportFormat::Text));
        println!("{}", accuracy_footer(&manager));
    }
}

/// Logged-in UID, used to mark "This session" in the Users tab.
fn current_uid() -> u32 {
    #[cfg(unix)]
    unsafe {
        libc::geteuid() as u32
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Build the generic table behind App history, Startup apps, Users, Details and
/// Services from the data the Activity Manager already collects.
fn table_for(
    manager: &ActivityManager,
    tab: aether_taskmanager::model::Tab,
    rows: &[aether_taskmanager::ProcessRow],
    analytics: Option<&BatteryAnalytics>,
    network: Option<&aether_taskmanager::AppNetworkHistory>,
) -> aether_taskmanager::TableView {
    use aether_taskmanager::model::Tab;
    match tab {
        Tab::AppHistory => {
            aether_taskmanager::app_history_view(analytics, None, network, epoch_ms() / 1000)
        }
        Tab::StartupApps => aether_taskmanager::startup_view(&manager.startup_items()),
        Tab::Users => aether_taskmanager::users_view(&manager.users(), current_uid()),
        Tab::Details => aether_taskmanager::details_view(rows),
        Tab::Services => aether_taskmanager::services_view(&manager.services()),
        _ => aether_taskmanager::TableView::default(),
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    value.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
}

/// Everything the window binds: live values plus the same demo fallbacks the
/// evidence render uses on hosts without `/proc`, so one model feeds both the
/// timer refresh and `--render`.
struct WindowData {
    tabs: Vec<Tab>,
    rows: Vec<ProcessRow>,
    system: SystemSample,
    history: PerformanceHistory,
    analytics: Option<BatteryAnalytics>,
    status: Option<BatteryView>,
    sensors: Vec<SensorReading>,
    startup: Vec<StartupItem>,
    pack_d_cpu: AppCpuTime,
    pack_d_network: AppNetworkHistory,
    services: Vec<ServiceRow>,
    users: Vec<UserSession>,
    users_current_uid: u32,
    query: String,
}

/// Build the model once. `manager` supplies live samples; the demo values stand
/// in only where this host has nothing to report.
fn window_data(args: &Args, manager: &mut ActivityManager) -> WindowData {
    let snapshot = manager.refresh(epoch_ms()).ok();
    let (mut rows, system, mut history) = match snapshot {
        Some(snapshot) => (snapshot.rows, Some(snapshot.system), snapshot.history),
        None => (
            aether_taskmanager::demo_rows(),
            Some(aether_taskmanager::demo_system()),
            aether_taskmanager::PerformanceHistory::default(),
        ),
    };
    let analytics = args
        .power_history
        .as_ref()
        .and_then(|path| BatteryAnalytics::load(path).ok())
        .or_else(|| {
            // Evidence render without a history file: three demo apps so the
            // Battery tab shows the contract-driven energy table.
            let now = epoch_ms() / 1000;
            let mut analytics = BatteryAnalytics::new(64);
            analytics.record_app_energy(now - 600, "org.aether.Browser", 18.4);
            analytics.record_app_energy(now - 900, "org.aether.Player", 4.1);
            analytics.record_app_energy(now - 1_200, "org.aether.Files", 0.6);
            Some(analytics)
        });
    if let Some(analytics) = &analytics {
        manager.apply_energy_impact(&mut rows, analytics);
    }

    let tabs = manager.tabs();
    let sample_system = system.clone().unwrap_or_default();
    if history.cpu.is_empty() {
        // Evidence render on a host without /proc: draw the demo series.
        history = aether_taskmanager::demo_history(&sample_system);
    }
    let status = args
        .battery_status
        .as_ref()
        .and_then(|path| manager.battery_view(path))
        .or_else(|| sample_system.battery.clone())
        .or(Some(aether_taskmanager::BatteryView {
            percent: 79.0,
            charging: false,
            power_w: Some(9.8),
            time_remaining_secs: Some(3_780),
            cycle_count: Some(120),
            health_percent: Some(88.5),
            temperature_c: Some(30.5),
        }));
    let sensors = {
        let live = aether_taskmanager::collect::read_sensors(&ProcFs::system().sys_root);
        if live.is_empty() {
            aether_taskmanager::demo_sensors()
        } else {
            live
        }
    };

    let startup = {
        let live = manager.startup_items();
        if live.is_empty() {
            aether_taskmanager::demo_startup()
        } else {
            live
        }
    };
    // Pack D history for the App history render: the buckets aether-powerd
    // wrote when given, otherwise demo data built by the real integrators so
    // the screenshot shows the contract's CPU/network columns.
    let recorded_network = args
        .pack_d_history
        .as_ref()
        .and_then(|path| aether_powerd::pack_d::load_history(path).ok());
    let (pack_d_cpu, pack_d_network) = match recorded_network {
        Some(network) => (aether_taskmanager::demo_pack_d().0, network),
        None => aether_taskmanager::demo_pack_d(),
    };
    let services = {
        let live = manager.services();
        if live.is_empty() {
            aether_taskmanager::demo_services()
        } else {
            live
        }
    };
    let (users, users_current_uid) = {
        let live = manager.users();
        if live.is_empty() {
            let demo = aether_taskmanager::demo_users();
            // Mark the demo's first session as the current one so the evidence
            // render shows that state.
            let uid = demo.first().map(|session| session.uid).unwrap_or(0);
            (demo, uid)
        } else {
            (live, current_uid())
        }
    };

    WindowData {
        tabs,
        rows,
        system: sample_system,
        history,
        analytics,
        status,
        sensors,
        startup,
        pack_d_cpu,
        pack_d_network,
        services,
        users,
        users_current_uid,
        query: String::new(),
    }
}

/// Bind one tab from the model. The Processes tab is the live default; the
/// other tabs use the same contract-driven views the CLI prints.
fn bind_window(window: &ActivityManagerWindow, tab: Tab, data: &WindowData, windows_profile: bool) {
    window.bind_tabs(&data.tabs, tab);
    window.bind_shortcut(
        &aether_taskmanager::ShortcutBinding::default(),
        windows_profile,
    );
    window.bind(&data.rows, Some(&data.system), &data.query);
    match tab {
        Tab::Performance => {
            window.bind_performance(&aether_taskmanager::performance_view(
                &data.system,
                &data.history,
            ));
        }
        Tab::Battery => {
            window.bind_battery(&aether_taskmanager::battery_view(
                data.status.as_ref().or(data.system.battery.as_ref()),
                data.analytics.as_ref(),
                epoch_ms() / 1000,
            ));
        }
        Tab::Sensors => {
            window.bind_sensors(&aether_taskmanager::sensors_view(
                &data.sensors,
                &data.system,
            ));
        }
        other => {
            let view = match other {
                Tab::AppHistory => aether_taskmanager::app_history_view(
                    data.analytics.as_ref(),
                    Some(&data.pack_d_cpu),
                    Some(&data.pack_d_network),
                    epoch_ms() / 1000,
                ),
                Tab::StartupApps => aether_taskmanager::startup_view(&data.startup),
                Tab::Users => aether_taskmanager::users_view(&data.users, data.users_current_uid),
                Tab::Details => aether_taskmanager::details_view(&data.rows),
                Tab::Services => aether_taskmanager::services_view(&data.services),
                _ => aether_taskmanager::TableView::default(),
            };
            window.bind_table(&view);
        }
    }
}

/// Draw the Activity Manager window to `<dir>/activity-manager-<tab>.png` for
/// every rendered tab through the shared headless renderer (P5 evidence).
///
/// The rows come from the live sampler where `/proc` exists and from
/// [`aether_taskmanager::demo_rows`] on the dev host; the Energy column is
/// always resolved through the contract, so the screenshot proves the binding.
fn render_window(dir: &Path, args: &Args, manager: &mut ActivityManager) {
    if let Err(error) = aether_ui::render::init() {
        eprintln!("cannot initialise the renderer: {error}");
        std::process::exit(1);
    }
    if let Err(error) = std::fs::create_dir_all(dir) {
        eprintln!("cannot create {}: {error}", dir.display());
        std::process::exit(1);
    }
    let data = window_data(args, manager);

    let mut rendered = Vec::new();
    for tab in [
        Tab::Processes,
        Tab::Performance,
        Tab::Battery,
        Tab::Sensors,
        Tab::AppHistory,
        Tab::StartupApps,
        Tab::Users,
        Tab::Details,
        Tab::Services,
    ] {
        let window = match ActivityManagerWindow::new() {
            Ok(window) => window,
            Err(error) => {
                eprintln!("cannot build the window: {error}");
                std::process::exit(1);
            }
        };
        bind_window(&window, tab, &data, args.windows_profile);

        let path = dir.join(format!("activity-manager-{}.png", tab.key()));
        match aether_ui::render::render_png(window.ui(), RENDER_WIDTH, RENDER_HEIGHT, &path) {
            Ok(frame) => {
                println!(
                    "AETHER_ACTIVITY_MANAGER_RENDERED {} ({}x{}) [{}]",
                    path.display(),
                    frame.width,
                    frame.height,
                    tab.label()
                );
                rendered.push(path);
            }
            Err(error) => {
                eprintln!("render failed: {error}");
                std::process::exit(1);
            }
        }
    }
    if rendered.is_empty() {
        eprintln!("nothing rendered");
        std::process::exit(1);
    }
}

/// State shared by the event-loop timer and the window's callbacks.
struct LiveWindow {
    manager: ActivityManager,
    data: WindowData,
    tab: Tab,
    tick: u64,
    /// `theme.reduce-motion` pauses the automatic refresh (the Refresh button
    /// still works because the user asked for it).
    paused: bool,
    windows_profile: bool,
}

/// One live refresh: sample through the manager, bind the active tab and return
/// the visible row count. Reuses the same providers as the CLI and `--render`.
fn refresh_live(window: &ActivityManagerWindow, live: &mut LiveWindow) -> usize {
    let refresh =
        window.refresh_processes(&mut live.manager, live.data.analytics.as_ref(), epoch_ms());
    live.data.rows = refresh.rows;
    if !refresh.history.cpu.is_empty() {
        live.data.history = refresh.history;
    }
    live.data.system = refresh.system;
    bind_window(window, live.tab, &live.data, live.windows_profile);
    refresh.visible
}

/// Open the Activity Manager window on the Processes tab and run its loop.
///
/// A bare launch reaches this path (the shell spawns `aether-taskmanager
/// --launch aether-taskmanager`); any CLI flag keeps the text behaviour. The
/// timer refreshes once a second while the window is visible and reduce-motion
/// is off, logging `AETHER_TM_WINDOW: refresh=<n> rows=<n>` per tick.
fn run_window(args: &Args, manager: ActivityManager) -> Result<(), slint::PlatformError> {
    use slint::ComponentHandle;

    let mut manager = manager;
    let data = window_data(args, &mut manager);
    let window = Rc::new(ActivityManagerWindow::new()?);
    window.bind_shortcut(
        &aether_taskmanager::ShortcutBinding::default(),
        args.windows_profile,
    );
    bind_window(&window, Tab::Processes, &data, args.windows_profile);

    let state = Rc::new(RefCell::new(LiveWindow {
        manager,
        data,
        tab: Tab::Processes,
        tick: 0,
        paused: reduce_motion(),
        windows_profile: args.windows_profile,
    }));

    {
        // The toolbar's Refresh button asks for a sample even when the timer is
        // paused by reduce-motion.
        let state = Rc::clone(&state);
        let ui = Rc::clone(&window);
        window.ui().on_refresh(move || {
            let Ok(mut live) = state.try_borrow_mut() else {
                return;
            };
            live.tick += 1;
            let rows = refresh_live(&ui, &mut live);
            println!("{}", refresh_marker(live.tick, rows));
            let _ = std::io::stdout().flush();
        });
    }
    {
        // Switching tabs rebinds that tab from the same model.
        let tabs = {
            let live = state.borrow();
            live.data.tabs.clone()
        };
        let state = Rc::clone(&state);
        let ui = Rc::clone(&window);
        window.ui().on_tab_selected(move |index| {
            let Ok(mut live) = state.try_borrow_mut() else {
                return;
            };
            let Some(tab) = tabs.get(index.max(0) as usize).copied() else {
                return;
            };
            live.tab = tab;
            bind_window(&ui, tab, &live.data, live.windows_profile);
        });
    }
    {
        // The search box filters the Processes list live.
        let state = Rc::clone(&state);
        let ui = Rc::clone(&window);
        window.ui().on_search_edited(move |text| {
            let Ok(mut live) = state.try_borrow_mut() else {
                return;
            };
            live.data.query = text.to_string();
            bind_window(&ui, live.tab, &live.data, live.windows_profile);
        });
    }

    let timer = slint::Timer::default();
    {
        let state = Rc::clone(&state);
        let window = Rc::clone(&window);
        timer.start(slint::TimerMode::Repeated, REFRESH_INTERVAL, move || {
            // Paused when reduce-motion is on or the window is hidden.
            if !window.ui().window().is_visible() {
                return;
            }
            let Ok(mut live) = state.try_borrow_mut() else {
                return;
            };
            if live.paused {
                return;
            }
            live.tick += 1;
            let rows = refresh_live(&window, &mut live);
            println!("{}", refresh_marker(live.tick, rows));
            let _ = std::io::stdout().flush();
        });
    }

    window.ui().show()?;
    slint::run_event_loop()?;
    timer.stop();
    Ok(())
}
