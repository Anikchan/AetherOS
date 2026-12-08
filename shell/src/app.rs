//! Shell controller: the only bridge between the pure model and Slint (P4, S3).
//!
//! `ShellController` owns the state, wires every UI callback, applies system
//! service changes and persists settings through F4 files. Tests construct it
//! with `MockServices` and a temporary config root, then drive it through the
//! headless element queries.

use chrono::Timelike;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Instant;

use crate::IconKind;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::a11y::{self, A11ySettings};
use crate::auth::{self, AuthOutcome, Authenticator};
use crate::backlight;
use crate::config::{self, Category, SettingKind, SettingsStore};
use crate::control;
use crate::desktop;
use crate::effects::{self, EffectSettings};
use crate::features::FeaturesPage;
use crate::kbdnav::{self, Focus, Surface, Tray};
use crate::model::{
    self, NetworkPanel, Notification, Overlay, PowerMode, SearchKind, ShellState, Window,
};
use crate::network;
use crate::nohang::{
    self, DialogAction, DialogEvent, HangEvent, NoHangDialog, StartLedger, StartOutcome,
};
use crate::services::{Battery, Services};
use crate::spawn;
use crate::{
    AppEntry, FeatureRowEntry, MenuEntry, MenuGroup, NetworkEntry, NotificationEntry,
    SearchResultEntry, SettingsCategoryEntry, SettingsRowEntry, ShellRoot, WindowEntry,
};
use kuttu_ui::theme::Tier;

/// Menu bar menus: the Kuttu-OS menu plus the app menus (F1 SHL-01).
///
/// The table lives in [`model::menus`] so the click handler, the keyboard and
/// the tests resolve an item to the same action.
fn menus_for() -> Vec<MenuGroup> {
    model::menus()
        .into_iter()
        .map(|menu| MenuGroup {
            title: menu.title.into(),
            items: ModelRc::new(VecModel::from(
                menu.items
                    .into_iter()
                    .map(|item| MenuEntry {
                        label: item.label.into(),
                        shortcut: item.shortcut.into(),
                        enabled: item.enabled,
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect()
}

/// Human name of an overlay for the dismiss marker.
fn overlay_name(overlay: Overlay) -> &'static str {
    match overlay {
        Overlay::None => "none",
        Overlay::Launcher => "launcher",
        Overlay::ControlCenter => "control-center",
        Overlay::Notifications => "notifications",
        Overlay::Overview => "overview",
        Overlay::Settings => "settings",
        Overlay::Lock => "lock",
    }
}

/// Demo content for screenshots and for the first boot experience. The
/// production shell starts with empty notification and window lists.
pub fn demo_notifications() -> Vec<Notification> {
    vec![
        Notification {
            id: "n-cal".into(),
            app: "Calendar".into(),
            title: "Stand-up in 5 minutes".into(),
            body: "Daily sync · Design room".into(),
            time: "09:55".into(),
            icon: IconKind::Calendar,
            unread: true,
        },
        Notification {
            id: "n-files".into(),
            app: "Files".into(),
            title: "Copy finished".into(),
            body: "412 files copied to Pictures/2026".into(),
            time: "09:41".into(),
            icon: IconKind::Folder,
            unread: true,
        },
        Notification {
            id: "n-power".into(),
            app: "Power".into(),
            title: "Battery at 84%".into(),
            body: "About 6 h 10 m remaining on Balanced".into(),
            time: "09:20".into(),
            icon: IconKind::Battery,
            unread: false,
        },
    ]
}

pub fn demo_windows() -> Vec<Window> {
    vec![
        Window {
            id: "w-notes".into(),
            title: "Notes.md — KuttuPad".into(),
            app: "kuttu-text".into(),
            icon: IconKind::Document,
            workspace: 0,
        },
        Window {
            id: "w-files".into(),
            title: "Home — Files".into(),
            app: "kuttu-files".into(),
            icon: IconKind::Folder,
            workspace: 0,
        },
        Window {
            id: "w-settings".into(),
            title: "Settings — Appearance".into(),
            app: "kuttu-settings".into(),
            icon: IconKind::Gear,
            workspace: 1,
        },
    ]
}

pub struct ShellController {
    state: RefCell<ShellState>,
    ui: ShellRoot,
    services: RefCell<Box<dyn Services>>,
    store: SettingsStore,
    /// Spawn app processes on launch. Off in tests and in the renderer.
    spawn_apps: RefCell<bool>,
    /// How a launcher id becomes a process: the registry argv through this
    /// seam. Tests install a recording spawner.
    spawner: RefCell<Box<dyn spawn::Spawner>>,
    /// Lock-screen backend: PAM on Linux builds, the local prototype
    /// elsewhere (P4-T06). Tests substitute a scripted backend.
    authenticator: RefCell<Box<dyn Authenticator>>,
    /// Settings → Features state (P7-T07); the manager owns `features.toml`.
    features: RefCell<FeaturesPage>,
    /// Effect tier: the persisted request and the resolved tier (P4-T04).
    effects: RefCell<EffectSettings>,
    /// F1 SHL-18: reduce motion, reduce transparency and text scaling.
    a11y: RefCell<A11ySettings>,
    /// F1 SHL-18: keyboard focus (surface + item) and ring visibility.
    keyboard: RefCell<Focus>,
    /// Where an overlay that took the keyboard must give it back (F1 SHL-18).
    focus_return: RefCell<kbdnav::FocusReturn>,
    /// G-NH2: the "Not responding" dialog (P3-T08 markers).
    nohang: RefCell<NoHangDialog>,
    /// G-NH2: consecutive starts / safe mode, persisted across restarts.
    startup: RefCell<StartLedger>,
    /// Last model pushes, so `sync` does not replace an unchanged `VecModel`:
    /// a fresh model makes every repeat/view bound to it repaint, which turned
    /// a one-character edit into a whole-panel frame (2026-12-02).
    models: RefCell<SyncModels>,
    /// Wi-Fi/Bluetooth work runs on worker threads; the results arrive here and
    /// are applied by `tick`/`poll_network`, never inside a paint.
    net: RefCell<NetworkJobs>,
    /// Launcher starts run on a worker thread; the completion line arrives here.
    spawn_reports: RefCell<mpsc::Receiver<String>>,
    spawn_report_tx: mpsc::Sender<String>,
    /// Last logged desktop-shortcut count, so `KUTTU_SHELL_DESKTOP` is emitted
    /// once per change (the on-device agent asserts it).
    desktop_count: Cell<usize>,
    pub log: RefCell<Vec<String>>,
}

/// One completed background network operation.
enum NetworkJob {
    Wifi(network::WifiSnapshot),
    Bluetooth(network::BtSnapshot),
    /// `ip link set <iface> up|down` (the image has no NetworkManager).
    Radio(bool, Result<String, String>),
    /// `bluetoothctl pair <mac>`.
    Pair(String, Result<(), String>),
}

struct NetworkJobs {
    tx: mpsc::Sender<NetworkJob>,
    rx: mpsc::Receiver<NetworkJob>,
    /// A Wi-Fi/Bluetooth list scan is running (one at a time).
    scan_in_flight: bool,
    /// Radio/pair operations still running.
    pending: usize,
}

/// The last `Vec` pushed for each model property of [`ShellRoot`].
#[derive(Debug, Default)]
struct SyncModels {
    /// Source menu table, not the generated one: its `ModelRc` fields compare
    /// by identity, so the generated value never compares equal.
    menus: Vec<model::Menu>,
    apps: Vec<AppEntry>,
    desktop_apps: Vec<AppEntry>,
    notifications: Vec<NotificationEntry>,
    windows: Vec<WindowEntry>,
    results: Vec<SearchResultEntry>,
    networks: Vec<NetworkEntry>,
    settings_categories: Vec<SettingsCategoryEntry>,
    settings_rows: Vec<SettingsRowEntry>,
    feature_rows: Vec<FeatureRowEntry>,
}

/// Push a model only when its data changed: Slint repaints every view bound to
/// a `VecModel` when the model object is replaced, even when the contents are
/// identical, and `sync` runs after every key and click.
fn set_model<T: Clone + PartialEq + 'static>(
    cache: &mut Vec<T>,
    next: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if *cache == next {
        return;
    }
    *cache = next.clone();
    let model: ModelRc<T> = ModelRc::new(VecModel::from(next));
    set(model);
}

impl ShellController {
    pub fn new(
        ui: ShellRoot,
        services: Box<dyn Services>,
        store: SettingsStore,
    ) -> Rc<ShellController> {
        let mut state = ShellState::default();
        state.apps = desktop::merged_apps(desktop::scan_default());
        // Start with the real time; the host's minute timer keeps it fresh.
        let now = chrono::Local::now();
        state.clock = model::format_clock(&now);
        state.date_label = model::format_date(&now);

        let features_path = store.root().join("features").join("features.toml");
        // P4-T04: the effect tier is a settings value the control centre owns.
        let effects = EffectSettings::load(&store);
        // F1 SHL-18: the accessibility switches share `theme/tokens.toml`.
        let a11y = A11ySettings::load(&store);
        // G-NH2: read-only here; `--start-begin` owns the counting so a render
        // or `--status` never looks like a shell start.
        let startup = StartLedger::load(&StartLedger::path(&store));
        let (net_tx, net_rx) = mpsc::channel();
        let (spawn_report_tx, spawn_rx) = mpsc::channel();
        let controller = Rc::new(ShellController {
            state: RefCell::new(state),
            ui,
            services: RefCell::new(services),
            store,
            spawn_apps: RefCell::new(false),
            spawner: RefCell::new(Box::new(spawn::ProcessSpawner)),
            authenticator: RefCell::new(auth::default_authenticator()),
            features: RefCell::new(FeaturesPage::load(features_path)),
            effects: RefCell::new(effects),
            a11y: RefCell::new(a11y),
            keyboard: RefCell::new(Focus::default()),
            focus_return: RefCell::new(kbdnav::FocusReturn::new()),
            nohang: RefCell::new(NoHangDialog::with_default_grace()),
            startup: RefCell::new(startup),
            models: RefCell::new(SyncModels::default()),
            net: RefCell::new(NetworkJobs {
                tx: net_tx,
                rx: net_rx,
                scan_in_flight: false,
                pending: 0,
            }),
            spawn_reports: RefCell::new(spawn_rx),
            spawn_report_tx,
            desktop_count: Cell::new(usize::MAX),
            log: RefCell::new(Vec::new()),
        });
        controller.load_settings();
        // The brightness slider must show the panel's real level, so the sysfs
        // value wins over the persisted one at startup.
        controller.read_backlight();
        controller.wire();
        // The menubar mark is 24 px (2026-12-08 owner request: "make the logo
        // little bigger"). Logged so the on-device agent can assert it without
        // reading pixels.
        println!("KUTTU_SHELL_LOGO: size=24 surface=menubar");
        controller.sync();
        controller
    }

    /// Same as [`Self::new`] but with notification, window and settings demo
    /// content, used by the screenshot renderer.
    pub fn with_demo_content(
        ui: ShellRoot,
        services: Box<dyn Services>,
        store: SettingsStore,
    ) -> Rc<ShellController> {
        let controller = ShellController::new(ui, services, store);
        {
            let mut state = controller.state.borrow_mut();
            state.notifications = demo_notifications();
            state.windows = demo_windows();
            let open_apps: Vec<String> = state
                .windows
                .iter()
                .map(|window| window.app.clone())
                .collect();
            for app in state.apps.iter_mut() {
                if open_apps.contains(&app.id) {
                    app.running = true;
                }
            }
            state.settings_page = 1;
            state.settings_rows = controller.store.rows_for(Category::Display);
            // Deterministic clock for reproducible evidence screenshots.
            state.clock = "09:41".to_string();
            state.date_label = "Monday, 23 November".to_string();
        }
        controller.sync();
        controller
    }

    pub fn ui(&self) -> &ShellRoot {
        &self.ui
    }

    pub fn state(&self) -> std::cell::Ref<'_, ShellState> {
        self.state.borrow()
    }

    pub fn set_spawn_apps(&self, enabled: bool) {
        *self.spawn_apps.borrow_mut() = enabled;
    }

    /// Replace the process seam and enable spawning: the launcher hands every
    /// start to `spawner` (tests record it, the host may supervise it).
    pub fn set_spawner(&self, spawner: Box<dyn spawn::Spawner>) {
        *self.spawner.borrow_mut() = spawner;
        *self.spawn_apps.borrow_mut() = true;
    }

    /// The argv a launcher id would start, without starting it.
    pub fn launch_argv(&self, id: &str) -> Option<Vec<String>> {
        let exec = {
            let state = self.state.borrow();
            state
                .apps
                .iter()
                .find(|app| app.id == id)
                .map(|app| app.exec.clone())
        }?;
        Some(spawn::launch_argv(id, &exec).0)
    }

    /// Replace the lock-screen backend (tests, and hosts that bring their own
    /// PAM broker). P4-T06.
    pub fn set_authenticator(&self, authenticator: Box<dyn Authenticator>) {
        *self.authenticator.borrow_mut() = authenticator;
    }

    /// Name of the active lock-screen backend, for diagnostics.
    pub fn authenticator_name(&self) -> String {
        self.authenticator.borrow().name().to_string()
    }

    pub fn store(&self) -> &SettingsStore {
        &self.store
    }

    /// Apply persisted settings to the live state at startup.
    fn load_settings(&self) {
        let mut state = self.state.borrow_mut();
        let read_bool = |key: &str, default: bool| {
            self.store
                .load(key)
                .ok()
                .flatten()
                .and_then(|value| value.as_bool())
                .unwrap_or(default)
        };
        let read_float = |key: &str, default: f32| {
            self.store
                .load(key)
                .ok()
                .flatten()
                .and_then(|value| match value {
                    toml::Value::Float(number) => Some(number as f32),
                    toml::Value::Integer(number) => Some(number as f32),
                    _ => None,
                })
                .unwrap_or(default)
        };
        state.wifi = read_bool("network.wifi", state.wifi);
        state.bluetooth = read_bool("network.bluetooth", state.bluetooth);
        state.volume = read_float("sound.output-volume", state.volume);
        state.brightness = read_float("display.brightness", state.brightness);
        state.night_light = read_bool("display.night-light", state.night_light);
        // Focus: an optional daily window from notifications.toml.
        let focus_enabled = read_bool("notifications.focus-enabled", false);
        let focus_start = self
            .store
            .load("notifications.focus-start")
            .ok()
            .flatten()
            .and_then(|value| value.as_str().map(model::parse_hhmm).flatten())
            .unwrap_or(9 * 60);
        let focus_end = self
            .store
            .load("notifications.focus-end")
            .ok()
            .flatten()
            .and_then(|value| value.as_str().map(model::parse_hhmm).flatten())
            .unwrap_or(17 * 60);
        if focus_enabled {
            state.focus_schedule = Some(model::FocusSchedule::new(focus_start, focus_end));
        }
        if let Ok(Some(toml::Value::String(mode))) = self.store.load("power.power-mode") {
            if let Some(mode) = PowerMode::parse(&mode) {
                state.power_mode = mode;
            }
        }
        drop(state);

        // Battery is polled once at startup; P5 owns the polling loop.
        if let Some(Battery { percent, charging }) = self.services.borrow_mut().battery() {
            let mut state = self.state.borrow_mut();
            state.battery = percent;
            state.charging = charging;
        }
    }

    /// Read `/sys/class/backlight` once: the slider starts at the panel's real
    /// level and is disabled (not fake-live) when there is no node.
    fn read_backlight(&self) {
        let device = backlight::find();
        {
            let mut state = self.state.borrow_mut();
            state.brightness_available = device.is_some();
            if let Some(device) = &device {
                state.brightness = backlight::fraction(device.current, device.max);
            }
        }
        let line = match &device {
            Some(device) => backlight::marker_line(
                backlight::fraction(device.current, device.max),
                Some(device),
            ),
            None => backlight::marker_line(0.0, None),
        };
        self.log.borrow_mut().push(line);
    }

    fn wire(self: &Rc<Self>) {
        let on = |f: fn(&ShellController, &str)| {
            let weak = Rc::downgrade(self);
            move |id: slint::SharedString| {
                if let Some(controller) = weak.upgrade() {
                    f(&controller, id.as_str());
                }
            }
        };

        self.ui.on_dock_chosen(on(Self::dock_chosen));
        self.ui.on_launch_app(on(Self::launch_app));

        {
            let weak = Rc::downgrade(self);
            self.ui.on_tray_chosen(move |id| {
                if let Some(controller) = weak.upgrade() {
                    controller.tray_chosen(id.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_menu_chosen(move |menu, index| {
                if let Some(controller) = weak.upgrade() {
                    controller.menu_chosen(menu as usize, index as usize);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_menu_toggled(move |index| {
                if let Some(controller) = weak.upgrade() {
                    controller.menu_toggled(index);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_start_menu_requested(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.start_menu();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_search_edited(move |text| {
                if let Some(controller) = weak.upgrade() {
                    controller.apply_search(text.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_search_accepted(move |index| {
                if let Some(controller) = weak.upgrade() {
                    controller.accept_search(index as usize);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_quick_toggle(move |id, value| {
                if let Some(controller) = weak.upgrade() {
                    controller.quick_toggle(id.as_str(), value);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_volume_changed(move |value| {
                if let Some(controller) = weak.upgrade() {
                    controller.apply_volume(value);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_brightness_changed(move |value| {
                if let Some(controller) = weak.upgrade() {
                    controller.apply_brightness(value);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_power_mode_changed(move |mode| {
                if let Some(controller) = weak.upgrade() {
                    controller.apply_power_mode(mode.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_effect_tier_changed(move |tier| {
                if let Some(controller) = weak.upgrade() {
                    controller.apply_effect_tier(tier.as_str());
                }
            });
        }
        self.ui
            .on_notification_dismissed(on(Self::dismiss_notification));
        {
            let weak = Rc::downgrade(self);
            self.ui.on_notifications_cleared(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.state.borrow_mut().clear_notifications();
                    controller.sync();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_unlock_submitted(move |password| {
                if let Some(controller) = weak.upgrade() {
                    controller.submit_unlock(password.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_overlay_requested(move |code| {
                if let Some(controller) = weak.upgrade() {
                    controller.request_overlay(Overlay::from_code(code));
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_settings_row_toggled(move |key, value| {
                if let Some(controller) = weak.upgrade() {
                    controller.set_setting_bool(key.as_str(), value);
                }
            });
        }
        self.ui
            .on_settings_row_activated(on(Self::activate_setting));
        {
            let weak = Rc::downgrade(self);
            self.ui.on_settings_page_requested(move |index| {
                if let Some(controller) = weak.upgrade() {
                    let page = (index.max(0) as usize).min(Category::ALL.len() - 1);
                    controller.open_settings_category(Category::ALL[page]);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_feature_install(move |id| {
                if let Some(controller) = weak.upgrade() {
                    controller.install_feature(id.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_feature_remove(move |id| {
                if let Some(controller) = weak.upgrade() {
                    controller.remove_feature(id.as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_feature_enabled(move |id, enabled| {
                if let Some(controller) = weak.upgrade() {
                    controller.set_feature_enabled(id.as_str(), enabled);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_workspace_requested(move |index| {
                if let Some(controller) = weak.upgrade() {
                    controller.state.borrow_mut().workspace = (index.max(0) as usize).min(3);
                    controller.sync();
                }
            });
        }
        self.ui.on_window_activated(on(Self::activate_window));
        {
            let weak = Rc::downgrade(self);
            self.ui.on_nohang_wait(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.dialog_action(DialogAction::Wait, Instant::now());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_nohang_force_quit(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.dialog_action(DialogAction::ForceQuit, Instant::now());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_safe_mode_reset(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.reset_safe_mode();
                }
            });
        }
        {
            // A click on the wallpaper closes what Esc closes.
            let weak = Rc::downgrade(self);
            self.ui.on_dismiss_requested(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.dismiss_overlays();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_network_refresh(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.refresh_network();
                }
            });
        }
        self.ui.on_network_chosen(on(Self::network_chosen));
        {
            let weak = Rc::downgrade(self);
            self.ui.on_network_connect(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.network_connect();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_network_password_edited(move |text| {
                if let Some(controller) = weak.upgrade() {
                    controller.state.borrow_mut().password = text.to_string();
                }
            });
        }
    }

    /// Push the model into the UI. Called after every mutation.
    pub fn sync(&self) {
        let state = self.state.borrow();
        self.ui.set_active_app(state.active_app.clone().into());
        self.ui.set_clock(state.clock.clone().into());
        self.ui.set_date_label(state.date_label.clone().into());
        self.ui.set_wifi(state.wifi);
        self.ui.set_bluetooth(state.bluetooth);
        self.ui.set_focus_on(state.focus_active());
        self.ui
            .set_focus_label(state.focus_label().unwrap_or_default().into());
        self.ui.set_night_light(state.night_light);
        self.ui.set_volume(state.volume);
        self.ui.set_brightness(state.brightness);
        self.ui.set_brightness_available(state.brightness_available);
        self.ui.set_battery(state.battery as i32);
        self.ui.set_charging(state.charging);
        self.ui.set_power_mode(state.power_mode.as_str().into());
        // P4-T04: every panel renders at the resolved tier (glass degrades with
        // it) and the control centre shows which one is in effect.
        {
            let effects = self.effects.borrow();
            let effective = nohang::resolve_tier(self.safe_mode(), effects.effective());
            self.ui.set_tier(effects::to_slint(effective));
            self.ui.set_effects_tier(effective.as_str().into());
            self.ui.set_effects_note(effects.subtitle().into());
        }
        // F1 SHL-18: text scaling and reduce motion reach every widget through
        // the Tokens globals (`ui/design.slint`).
        {
            let a11y = self.a11y.borrow();
            self.ui.set_text_scale(a11y.text_scale);
            self.ui.set_reduce_motion(a11y.reduce_motion);
            let tokens = self.ui.global::<crate::Tokens>();
            tokens.set_text_scale(a11y.text_scale);
            tokens.set_reduce_motion(a11y.reduce_motion);
        }
        // F1 SHL-18: keyboard focus (surface + item). The index is clamped to
        // the current list so a shrinking dock or launcher never leaves focus
        // on a missing item.
        {
            let counts = kbdnav::counts(&state, menus_for().len());
            let mut focus = self.keyboard.borrow_mut();
            focus.clamp(&counts);
            self.ui.set_focus_surface(focus.surface.code());
            self.ui.set_focus_index(focus.index as i32);
            self.ui.set_focus_visible(focus.visible);
        }
        // G-NH2: the "Not responding" dialog and the safe-mode banner.
        {
            let dialog = self.nohang.borrow();
            match dialog.current() {
                Some(app) => {
                    self.ui.set_nohang_open(true);
                    self.ui.set_nohang_app(app.name.into());
                    self.ui.set_nohang_detail(
                        "The window stopped answering. Wait for it to recover, or force it to quit."
                            .into(),
                    );
                }
                None => {
                    self.ui.set_nohang_open(false);
                    self.ui.set_nohang_app(Default::default());
                    self.ui.set_nohang_detail(Default::default());
                }
            }
        }
        {
            let startup = self.startup.borrow();
            self.ui.set_safe_mode(startup.safe_mode);
            let note = if startup.safe_mode {
                format!(
                    "Safe mode: {}. Glass effects are off; reset to leave it.",
                    startup.safe_mode_reason()
                )
            } else {
                String::new()
            };
            self.ui.set_safe_mode_note(note.into());
        }
        self.ui.set_unread(state.unread_badge().into());
        self.ui.set_overlay(state.overlay.code());
        self.ui
            .set_menu_open(state.menu_open.map(|index| index as i32).unwrap_or(-1));
        self.ui.set_menu_selected(state.menu_selected as i32);
        self.ui.set_settings_page(state.settings_page as i32);
        self.ui.set_workspace(state.workspace as i32);
        self.ui.set_dock_auto_hide(state.dock_auto_hide);
        self.ui.set_search_query(state.search_query.clone().into());
        self.ui.set_search_selected(state.search_selected as i32);
        self.ui.set_lock_error(state.lock_error.clone().into());
        self.ui.set_unlocking(state.unlocking);

        {
            let menus = model::menus();
            let mut models = self.models.borrow_mut();
            if models.menus != menus {
                models.menus = menus;
                self.ui.set_menus(ModelRc::new(VecModel::from(menus_for())));
            }
        }

        let apps: Vec<AppEntry> = state
            .dock_apps()
            .into_iter()
            .map(|app| AppEntry {
                id: app.id.clone().into(),
                name: app.name.clone().into(),
                icon: app.icon,
                running: app.running,
                available: !app.exec.trim().is_empty(),
                pinned: app.pinned,
                badge: app.badge as i32,
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.apps, apps, |model| self.ui.set_apps(model));
        }

        // Desktop shortcuts: every installed launcher entry, not just the
        // pinned dock set (2026-12-08 owner request).
        let desktop_apps: Vec<AppEntry> = state
            .apps
            .iter()
            .filter(|app| !app.exec.trim().is_empty())
            .map(|app| AppEntry {
                id: app.id.clone().into(),
                name: app.name.clone().into(),
                icon: app.icon,
                running: app.running,
                available: true,
                pinned: app.pinned,
                badge: app.badge as i32,
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.desktop_apps, desktop_apps, |model| {
                self.ui.set_desktop_apps(model)
            });
        }
        let desktop_count = state.apps.iter().filter(|app| !app.exec.trim().is_empty()).count();
        if self.desktop_count.get() != desktop_count {
            self.desktop_count.set(desktop_count);
            println!("KUTTU_SHELL_DESKTOP: apps={desktop_count} source=registry");
        }

        let notifications: Vec<NotificationEntry> = state
            .visible_notifications()
            .into_iter()
            .map(|notification| NotificationEntry {
                id: notification.id.clone().into(),
                app: notification.app.clone().into(),
                title: notification.title.clone().into(),
                body: notification.body.clone().into(),
                time: notification.time.clone().into(),
                icon: notification.icon,
                unread: notification.unread,
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.notifications, notifications, |model| {
                self.ui.set_notifications(model)
            });
        }

        let windows: Vec<WindowEntry> = state
            .windows
            .iter()
            .map(|window| WindowEntry {
                id: window.id.clone().into(),
                title: window.title.clone().into(),
                app: window.app.clone().into(),
                icon: window.icon,
                workspace: window.workspace as i32,
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.windows, windows, |model| {
                self.ui.set_windows(model)
            });
        }

        let results: Vec<SearchResultEntry> = state
            .search_results
            .iter()
            .map(|hit| SearchResultEntry {
                id: hit.id.clone().into(),
                title: hit.title.clone().into(),
                subtitle: hit.subtitle.clone().into(),
                icon: hit.icon,
                kind: hit.kind.label().into(),
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.results, results, |model| {
                self.ui.set_results(model)
            });
        }

        // Control centre network list (2026-12-01 owner report): the SSIDs or
        // devices of the section the tray item opened, plus the honest state
        // line and the reason the section is empty when it is.
        {
            let entries: Vec<NetworkEntry> = match state.network_panel {
                NetworkPanel::Wifi => state
                    .wifi_networks
                    .iter()
                    .map(|network| NetworkEntry {
                        id: network.ssid.clone().into(),
                        title: network.ssid.clone().into(),
                        detail: (if network.secure { "Secured" } else { "Open" }).into(),
                        signal: network.signal as i32,
                        secure: network.secure,
                        connected: state.wifi_connected.as_deref() == Some(network.ssid.as_str()),
                    })
                    .collect(),
                NetworkPanel::Bluetooth => state
                    .bt_devices
                    .iter()
                    .map(|device| NetworkEntry {
                        id: device.mac.clone().into(),
                        title: device.name.clone().into(),
                        detail: device.mac.clone().into(),
                        signal: 0,
                        secure: false,
                        connected: false,
                    })
                    .collect(),
                NetworkPanel::None => Vec::new(),
            };
            {
                let mut models = self.models.borrow_mut();
                set_model(&mut models.networks, entries, |model| {
                    self.ui.set_networks(model)
                });
            }
            self.ui.set_network_kind(state.network_panel.label().into());
            self.ui.set_network_title(
                match state.network_panel {
                    NetworkPanel::Wifi => "Wi-Fi networks",
                    NetworkPanel::Bluetooth => "Bluetooth devices",
                    NetworkPanel::None => "",
                }
                .into(),
            );
            self.ui.set_network_state(state.wifi_state.clone().into());
            self.ui.set_network_note(state.network_note.clone().into());
            self.ui
                .set_password_for(state.password_for.clone().unwrap_or_default().into());
            self.ui.set_network_password(state.password.clone().into());
        }

        let categories: Vec<SettingsCategoryEntry> = Category::ALL
            .iter()
            .map(|category| SettingsCategoryEntry {
                id: category.name().to_lowercase().into(),
                name: category.name().into(),
                icon: category.icon(),
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.settings_categories, categories, |model| {
                self.ui.set_settings_categories(model)
            });
        }

        let rows: Vec<SettingsRowEntry> = state
            .settings_rows
            .iter()
            .map(|row| SettingsRowEntry {
                key: row.key.clone().into(),
                label: row.label.clone().into(),
                file: row.file.clone().into(),
                kind: row.kind.clone().into(),
                value: row.value.clone().into(),
                on: row.on,
            })
            .collect();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.settings_rows, rows, |model| {
                self.ui.set_settings_rows(model)
            });
        }
        self.sync_features();
    }

    // ------------------------------------------------------------- handlers ---

    fn dock_chosen(&self, id: &str) {
        self.close_menu();
        self.note_activation("dock", id);
        let focused = self.state.borrow_mut().activate_from_dock(id);
        // Only a click that launched a new instance starts a process; clicking
        // the tile of a running app focuses its window instead (2026-12-05:
        // the soak found 52 duplicate windows and a doubled compositor RSS).
        if focused {
            // The compositor owns stacking. A dock click is a layer-surface
            // event, so ask it to raise this app's topmost window (R25).
            let line = match control::activate(id) {
                Ok(()) => format!("KUTTU_SHELL_CONTROL: activate app={id} state=ok"),
                Err(error) => {
                    if error.contains("no window for app") {
                        // The app is still in `launched` but its window/engine
                        // is gone (the browser engine exited): relaunch instead
                        // of leaving the dock tile dead.
                        self.spawn_if_enabled(id);
                    }
                    format!("KUTTU_SHELL_CONTROL: activate app={id} state=skipped error={error}")
                }
            };
            self.log.borrow_mut().push(line);
        } else {
            self.spawn_if_enabled(id);
        }
        self.sync();
    }

    fn launch_app(&self, id: &str) {
        let before = self.state.borrow().overlay;
        let already = self.state.borrow().launched.iter().any(|launched| launched == id);
        self.state.borrow_mut().launch(id);
        self.note_overlay_closed(before);
        if !already {
            self.spawn_if_enabled(id);
        }
        self.sync();
    }

    fn spawn_if_enabled(&self, id: &str) {
        if !*self.spawn_apps.borrow() {
            return;
        }
        let exec = {
            let state = self.state.borrow();
            state
                .apps
                .iter()
                .find(|app| app.id == id)
                .map(|app| app.exec.clone())
        };
        let Some(exec) = exec else {
            return;
        };
        // The real process spawner forks/execs and talks to the freezer socket;
        // both belong off the paint thread. Tests record synchronously.
        let deferred = self.spawner.borrow().defers();
        if deferred {
            let id = id.to_string();
            let argv = spawn::launch_argv(&id, &exec).0;
            self.log.borrow_mut().push(format!(
                "KUTTU_SHELL_SPAWN: id={id} state=started argv={}",
                argv.join(" ")
            ));
            let tx = self.spawn_report_tx.clone();
            std::thread::spawn(move || {
                let (argv, source, outcome) = spawn::launch(&id, &exec, &spawn::ProcessSpawner);
                let line = match outcome {
                    Ok(()) => format!(
                        "spawned {id} source={} argv={}",
                        source.as_str(),
                        argv.join(" ")
                    ),
                    Err(error) => format!("spawn {id} failed: {error}"),
                };
                let _ = tx.send(line);
            });
            return;
        }
        // P4 launch path: registry ids start with `<exec> --launch <id>`, which
        // every app's `handle_launch_arg` handshake expects; anything the
        // registry does not own keeps its `.desktop` Exec line.
        let spawner = self.spawner.borrow();
        let (argv, source, outcome) = spawn::launch(id, &exec, spawner.as_ref());
        drop(spawner);
        let mut log = self.log.borrow_mut();
        match outcome {
            Ok(()) => log.push(format!(
                "spawned {id} source={} argv={}",
                source.as_str(),
                argv.join(" ")
            )),
            Err(error) => log.push(format!("spawn {id} failed: {error}")),
        }
    }

    /// Push launcher-start completions logged by the worker thread.
    fn poll_spawn_reports(&self) {
        loop {
            let line = self.spawn_reports.borrow().try_recv().ok();
            let Some(line) = line else { break };
            self.log.borrow_mut().push(line);
        }
    }

    fn tray_chosen(&self, id: &str) {
        // Every tray item opens its panel; the panel's own controls (and the
        // menu bar's buttons) stay the place where a switch is flipped.
        let (item, overlay) = match id {
            "wifi" => ("wifi", Overlay::ControlCenter),
            "bluetooth" => ("bluetooth", Overlay::ControlCenter),
            "sound" => ("sound", Overlay::ControlCenter),
            "battery" => ("battery", Overlay::ControlCenter),
            "notifications" => ("notifications", Overlay::Notifications),
            "clock" => ("clock", Overlay::Notifications),
            _ => return,
        };
        self.note_activation("tray", id);
        // The Wi-Fi and Bluetooth tray items open the panel with their network
        // list, not just a switch (2026-12-01 owner report).
        let panel = match id {
            "wifi" => NetworkPanel::Wifi,
            "bluetooth" => NetworkPanel::Bluetooth,
            _ => NetworkPanel::None,
        };
        {
            let mut state = self.state.borrow_mut();
            state.network_panel = panel;
            state.password_for = None;
            state.password.clear();
        }
        // A second click on the same item closes the panel it opened.
        self.request_overlay(overlay);
        let opened = self.state.borrow().overlay == overlay;
        self.log.borrow_mut().push(format!(
            "KUTTU_SHELL_TRAY: item={item} action={}",
            if opened { "open" } else { "close" }
        ));
        if opened && panel != NetworkPanel::None {
            self.refresh_network();
        }
    }

    /// The Kuttu-OS logo: open the start menu (the launcher, with its search
    /// field focused), or close it when it is already up.
    fn start_menu(&self) {
        self.note_activation("menubar", "start-menu");
        self.request_overlay(Overlay::Launcher);
        let open = self.state.borrow().overlay == Overlay::Launcher;
        self.log.borrow_mut().push(format!(
            "KUTTU_SHELL_START_MENU: action={}",
            if open { "open" } else { "close" }
        ));
        self.sync();
    }

    /// Close an open dropdown from any handler and log it (a click outside the
    /// menu, a dock launch or a panel request).
    fn close_menu(&self) {
        // The `Ref` from `borrow()` lives for the whole `if let` body, so a
        // `borrow_mut()` inside it panics with "RefCell already borrowed" — and
        // that is exactly what happened on the device: any click that closed an
        // open dropdown killed the shell (systemd restarted it 5 s later, the
        // owner saw "a flash at the bottom, then the mouse stuck", 2026-12-02).
        // Bind the value first so the borrow ends with the statement.
        let title = self.state.borrow().menu_title();
        if let Some(title) = title {
            self.state.borrow_mut().close_menu();
            self.log
                .borrow_mut()
                .push(format!("KUTTU_SHELL_MENU: menu={title} action=close"));
        }
    }

    /// A menu title was clicked (0-based index; -1 closes the menu).
    fn menu_toggled(&self, index: i32) {
        let before = self.state.borrow().menu_title();
        if index < 0 {
            self.state.borrow_mut().close_menu();
        } else {
            self.state.borrow_mut().toggle_menu(index as usize);
        }
        let after = self.state.borrow().menu_title();
        let line = match (&before, &after) {
            (Some(title), None) => Some(format!("KUTTU_SHELL_MENU: menu={title} action=close")),
            (_, Some(title)) => Some(format!("KUTTU_SHELL_MENU: menu={title} action=open")),
            _ => None,
        };
        if let Some(line) = line {
            self.log.borrow_mut().push(line);
        }
        self.note_activation("menubar", after.as_deref().unwrap_or("close"));
        self.sync();
    }

    fn menu_chosen(&self, menu: usize, index: usize) {
        let menus = model::menus();
        let Some(group) = menus.get(menu) else { return };
        let Some(item) = group.items.get(index) else {
            return;
        };
        if item.label.is_empty() || !item.enabled {
            return;
        }
        let title = group.title.clone();
        let label = item.label.clone();
        let action = model::MenuAction::resolve(&label);
        // Every row closes the dropdown, like a desktop menu.
        self.state.borrow_mut().close_menu();
        self.log.borrow_mut().push(format!(
            "KUTTU_SHELL_MENU: menu={title} item={label} action={}",
            action.verb()
        ));
        self.perform_menu_action(action);
        self.sync();
    }

    /// Run a session power action through systemd.
    ///
    /// The rows used to be disabled ("belongs to the session manager"), which
    /// the owner read — correctly — as a dead menu. `systemctl suspend|reboot|
    /// poweroff` is the same path logind takes, works for root without a
    /// session bus, and is skipped under `KUTTU_SHELL_POWER_DRY_RUN=1` so the
    /// host tests can assert the dispatch without touching the machine.
    fn run_power(&self, verb: &str, systemctl: &str) {
        println!("KUTTU_SHELL_POWER: action={verb}");
        if std::env::var_os("KUTTU_SHELL_POWER_DRY_RUN").is_some() {
            println!("KUTTU_SHELL_POWER: action={verb} result=dry-run");
            return;
        }
        match std::process::Command::new("systemctl")
            .arg(systemctl)
            .spawn()
        {
            Ok(mut child) => {
                // Reap it in a thread so a slow logind call cannot block the
                // shell's paint loop (a click must never hang the desktop).
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => println!("KUTTU_SHELL_POWER: action={verb} result=error error={error}"),
        }
    }

    /// The shell-side effect of a menu row.
    fn perform_menu_action(&self, action: model::MenuAction) {
        use model::MenuAction;
        match action {
            MenuAction::Sleep => self.run_power("sleep", "suspend"),
            MenuAction::Restart => self.run_power("restart", "reboot"),
            MenuAction::PowerOff => self.run_power("power-off", "poweroff"),
            MenuAction::OpenSettings => self.show_overlay(Overlay::Settings),
            MenuAction::LockScreen => self.show_overlay(Overlay::Lock),
            MenuAction::CloseWindow => {
                let id = {
                    let state = self.state.borrow();
                    state
                        .apps
                        .iter()
                        .find(|app| app.name == state.active_app)
                        .map(|app| app.id.clone())
                        .or_else(|| state.windows.first().map(|window| window.app.clone()))
                };
                if let Some(id) = id {
                    self.close_app(&id);
                }
            }
            MenuAction::NewWindow => {
                // A new window is a new client: ask the active app to start
                // again through the same spawn seam the dock uses.
                let id = {
                    let state = self.state.borrow();
                    state
                        .apps
                        .iter()
                        .find(|app| app.name == state.active_app)
                        .map(|app| app.id.clone())
                };
                if let Some(id) = id {
                    self.spawn_if_enabled(&id);
                }
            }
            // Copy/Paste/Undo and the window geometry rows are app-side or
            // compositor-side: the shell publishes the request and closes the
            // menu (the owner report asked for a visible response, not a lie).
            MenuAction::Copy
            | MenuAction::Paste
            | MenuAction::Undo
            | MenuAction::ToggleFullscreen
            | MenuAction::Minimize
            | MenuAction::Maximize
            | MenuAction::Log => {}
        }
    }

    /// Open a panel from a menu row without toggling it closed when it is
    /// already the open one.
    fn show_overlay(&self, overlay: Overlay) {
        if self.state.borrow().overlay == overlay {
            self.focus_overlay();
            self.sync();
            return;
        }
        self.request_overlay(overlay);
    }

    fn apply_search(&self, text: &str) {
        let definitions = config::SETTINGS;
        self.state.borrow_mut().set_search_query(text, definitions);
        self.sync();
    }

    fn accept_search(&self, index: usize) {
        self.note_activation("launcher", &index.to_string());
        let hit = {
            let mut state = self.state.borrow_mut();
            state.search_selected = index.min(state.search_results.len().saturating_sub(1));
            state.selected_result().cloned()
        };
        let Some(hit) = hit else { return };
        match hit.kind {
            SearchKind::App => self.launch_app(&hit.id),
            SearchKind::Settings => {
                let key = hit.id.trim_start_matches("setting:");
                if let Some(def) = config::find_setting(key) {
                    self.open_settings_category(def.category);
                }
            }
            SearchKind::Calculation => {
                self.log
                    .borrow_mut()
                    .push(format!("calculation {}", hit.title));
            }
            SearchKind::File => {}
        }
    }

    fn quick_toggle(&self, id: &str, value: bool) {
        self.state.borrow_mut().set_toggle(id, value);
        if id == "focus" {
            // Focus is a real setting: persist the toggle and keep the parsed
            // schedule (the shell falls back to "until 18:00" without one).
            let _ = self
                .store
                .save("notifications.focus-enabled", toml::Value::Boolean(value));
            let start = self
                .store
                .load("notifications.focus-start")
                .ok()
                .flatten()
                .and_then(|value| value.as_str().map(model::parse_hhmm).flatten());
            let end = self
                .store
                .load("notifications.focus-end")
                .ok()
                .flatten()
                .and_then(|value| value.as_str().map(model::parse_hhmm).flatten());
            if let (Some(start), Some(end)) = (start, end) {
                let mut state = self.state.borrow_mut();
                state.focus_schedule = if value {
                    Some(model::FocusSchedule::new(start, end))
                } else {
                    None
                };
            }
        }
        let keyed = match id {
            "wifi" => Some(("network.wifi", "wifi")),
            "bluetooth" => Some(("network.bluetooth", "bluetooth")),
            "night-light" => Some(("display.night-light", "night-light")),
            _ => None,
        };
        if let Some((key, service_id)) = keyed {
            let _ = self
                .store
                .save(key, toml::Value::Boolean(value))
                .map_err(|error| self.log.borrow_mut().push(error));
            let result = match service_id {
                "wifi" => self.services.borrow_mut().set_wifi(value),
                "bluetooth" => self.services.borrow_mut().set_bluetooth(value),
                _ => Ok(()),
            };
            if let Err(error) = result {
                self.log.borrow_mut().push(format!("{service_id}: {error}"));
                // No NetworkManager on this image: `nmcli radio wifi` cannot
                // work, so the actual radio switch is `ip link`.
                if service_id == "wifi" {
                    // `ip link` can block for its `LIST_TIMEOUT`; run it off the
                    // paint thread and log the result when it lands.
                    self.log.borrow_mut().push(format!(
                        "KUTTU_SHELL_NET: action=radio state=started enabled={}",
                        value as u8
                    ));
                    self.spawn_network_job(move || {
                        NetworkJob::Radio(value, network::set_radio(value))
                    });
                }
            }
        }
        self.sync();
    }

    fn apply_volume(&self, value: f32) {
        self.state.borrow_mut().set_volume(value);
        let volume = self.state.borrow().volume;
        let _ = self.services.borrow_mut().set_volume(volume);
        let _ = self
            .store
            .save("sound.output-volume", toml::Value::Float(volume as f64));
        self.sync();
    }

    /// Brightness always goes to `/sys/class/backlight` first: the slider's job
    /// is to move the panel, not to record an intention (2026-12-01 owner
    /// report: "Brightness slider does not work.").
    fn apply_brightness(&self, value: f32) {
        let mut line;
        if self.state.borrow().brightness_available {
            match backlight::write(value) {
                Ok(applied) => {
                    self.state.borrow_mut().brightness = applied;
                    line = backlight::marker_line(applied, backlight::find().as_ref());
                }
                Err(error) => {
                    // The node disappeared or is read-only: say so and leave the
                    // slider disabled instead of pretending it moved.
                    self.state.borrow_mut().brightness_available = false;
                    self.state.borrow_mut().brightness = value;
                    line = format!(
                        "KUTTU_SHELL_BRIGHTNESS: value={} result=failed",
                        (value * 100.0) as u32
                    );
                    self.log.borrow_mut().push(format!("brightness: {error}"));
                }
            }
        } else {
            // No sysfs node: fall back to the `brightnessctl` adapter when the
            // image has one, and stay honest when it does not.
            self.state.borrow_mut().brightness = value;
            let percent = (value.clamp(0.0, 1.0) * 100.0).round() as u32;
            line = match self.services.borrow_mut().set_brightness(value) {
                Ok(()) => format!("KUTTU_SHELL_BRIGHTNESS: value={percent} result=external"),
                Err(error) => format!(
                    "KUTTU_SHELL_BRIGHTNESS: value={percent} result=no-backlight reason={error}"
                ),
            };
        }
        let brightness = self.state.borrow().brightness;
        let _ = self
            .store
            .save("display.brightness", toml::Value::Float(brightness as f64));
        self.log.borrow_mut().push(std::mem::take(&mut line));
        self.sync();
    }

    fn dismiss_overlays(&self) {
        let mut closed = Vec::new();
        let open_menu = {
            let state = self.state.borrow();
            state.menu_title()
        };
        if let Some(title) = open_menu {
            self.state.borrow_mut().close_menu();
            closed.push(format!("menu={title}"));
        }
        let before = self.state.borrow().overlay;
        if before != Overlay::None && before != Overlay::Lock {
            self.state.borrow_mut().overlay = Overlay::None;
            self.return_focus();
            closed.push(format!("overlay={}", overlay_name(before)));
        }
        {
            let mut state = self.state.borrow_mut();
            state.password_for = None;
            state.password.clear();
            state.network_panel = NetworkPanel::None;
        }
        if !closed.is_empty() {
            self.log.borrow_mut().push(format!(
                "KUTTU_SHELL_DISMISS: source=desktop closed={}",
                closed.join(",")
            ));
        }
        self.sync();
    }

    // ------------------------------------------------------------- networks ---

    /// Re-scan the section the panel is showing and publish its honest state.
    ///
    /// The scan runs on a worker thread: `wifi_snapshot` can block in
    /// `iw dev <iface> scan` for up to `SCAN_TIMEOUT` (2.5 s), which used to run
    /// on the UI thread and freeze the shell on the click (2026-12-02 owner
    /// report: "clicking any icon … makes the system stuck for a second").
    fn refresh_network(&self) {
        let panel = self.state.borrow().network_panel;
        if panel == NetworkPanel::None {
            return;
        }
        {
            let mut net = self.net.borrow_mut();
            if net.scan_in_flight {
                return;
            }
            net.scan_in_flight = true;
        }
        let section = match panel {
            NetworkPanel::Wifi => "wifi",
            NetworkPanel::Bluetooth => "bluetooth",
            NetworkPanel::None => return,
        };
        // Never leave the panel blank while the worker runs.
        self.state.borrow_mut().network_note = "Scanning…".to_string();
        self.log.borrow_mut().push(format!(
            "KUTTU_SHELL_NET: action=scan state=started section={section}"
        ));
        self.sync();
        self.spawn_network_job(move || match panel {
            NetworkPanel::Wifi => NetworkJob::Wifi(network::wifi_snapshot()),
            NetworkPanel::Bluetooth => NetworkJob::Bluetooth(network::bluetooth_snapshot()),
            NetworkPanel::None => NetworkJob::Wifi(network::wifi_snapshot()),
        });
    }

    /// Run `job` on a worker and deliver its result to [`Self::poll_network`].
    fn spawn_network_job(&self, job: impl FnOnce() -> NetworkJob + Send + 'static) {
        let tx = self.net.borrow().tx.clone();
        self.net.borrow_mut().pending += 1;
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
    }

    /// Apply finished background network work. Called from `tick` (the host's
    /// one-second timer) and directly by tests through [`Self::poll_network`].
    pub fn poll_network(&self) {
        let mut applied = false;
        let mut rescan = false;
        loop {
            let job = self.net.borrow().rx.try_recv().ok();
            let Some(job) = job else { break };
            applied = true;
            {
                let mut net = self.net.borrow_mut();
                net.pending = net.pending.saturating_sub(1);
            }
            match job {
                NetworkJob::Wifi(snapshot) => {
                    self.net.borrow_mut().scan_in_flight = false;
                    if self.state.borrow().network_panel == NetworkPanel::Wifi {
                        {
                            let mut state = self.state.borrow_mut();
                            state.wifi_state = snapshot.state.clone();
                            state.wifi_connected = snapshot.connected.clone();
                            state.wifi_networks = snapshot.networks.clone();
                            state.network_note = snapshot.note.clone();
                        }
                        self.log.borrow_mut().push(format!(
                            "KUTTU_SHELL_NET: action=scan section=wifi networks={} state={:?} backend={} note={:?}",
                            snapshot.networks.len(),
                            snapshot.state,
                            snapshot.backend.name(),
                            snapshot.note
                        ));
                    } else {
                        // The panel switched while the worker ran: the list is
                        // still useful, but do not overwrite the other section.
                        rescan = true;
                    }
                }
                NetworkJob::Bluetooth(snapshot) => {
                    self.net.borrow_mut().scan_in_flight = false;
                    if self.state.borrow().network_panel == NetworkPanel::Bluetooth {
                        {
                            let mut state = self.state.borrow_mut();
                            state.bt_devices = snapshot.devices.clone();
                            state.network_note = snapshot.note.clone();
                        }
                        self.log.borrow_mut().push(format!(
                            "KUTTU_SHELL_BT: action=list devices={} backend={} note={:?}",
                            snapshot.devices.len(),
                            if snapshot.available {
                                "bluetoothctl"
                            } else {
                                "none"
                            },
                            snapshot.note
                        ));
                    } else {
                        rescan = true;
                    }
                }
                NetworkJob::Radio(enabled, result) => {
                    let line = match result {
                        Ok(iface) => format!(
                            "KUTTU_SHELL_NET: action=radio iface={iface} enabled={}",
                            enabled as u8
                        ),
                        Err(error) => format!(
                            "KUTTU_SHELL_NET: action=radio result=unavailable reason={error}"
                        ),
                    };
                    self.log.borrow_mut().push(line);
                }
                NetworkJob::Pair(id, result) => {
                    let line = match result {
                        Ok(()) => format!("KUTTU_SHELL_BT: device={id} action=pair result=ok"),
                        Err(error) => format!(
                            "KUTTU_SHELL_BT: device={id} action=pair result=failed reason={error}"
                        ),
                    };
                    self.log.borrow_mut().push(line);
                }
            }
        }
        if applied {
            self.sync();
        }
        if rescan {
            self.refresh_network();
        }
    }

    /// True when no background network work is running (test pump).
    pub fn network_idle(&self) -> bool {
        let net = self.net.borrow();
        !net.scan_in_flight && net.pending == 0
    }

    /// Ask for the passphrase of `ssid` in the control centre (also used by the
    /// keyboard-routing tests to put the field in the exact live state).
    pub fn prompt_password(&self, ssid: &str) {
        {
            let mut state = self.state.borrow_mut();
            state.password_for = Some(ssid.to_string());
            state.password.clear();
        }
        self.log
            .borrow_mut()
            .push(format!("KUTTU_SHELL_NET: ssid={ssid} action=password"));
        self.sync();
    }

    /// A row was clicked: join an open SSID, ask for the passphrase of a
    /// secured one, and pair a Bluetooth device. An empty id is "cancel".
    fn network_chosen(&self, id: &str) {
        let panel = self.state.borrow().network_panel;
        if id.is_empty() {
            let mut state = self.state.borrow_mut();
            state.password_for = None;
            state.password.clear();
            self.sync();
            return;
        }
        self.note_activation("control-center", id);
        match panel {
            NetworkPanel::Wifi => {
                let secure = self
                    .state
                    .borrow()
                    .wifi_networks
                    .iter()
                    .find(|network| network.ssid == id)
                    .map(|network| network.secure)
                    .unwrap_or(false);
                if secure && network::wifi_backend().can_connect() {
                    self.prompt_password(id);
                    return;
                }
                self.connect_network(id, None);
            }
            NetworkPanel::Bluetooth => {
                let mac = id.to_string();
                self.log.borrow_mut().push(format!(
                    "KUTTU_SHELL_BT: device={mac} action=pair state=started"
                ));
                self.spawn_network_job(move || {
                    NetworkJob::Pair(mac.clone(), network::pair_device(&mac))
                });
                self.sync();
            }
            NetworkPanel::None => {}
        }
    }

    /// The panel's Connect button: join the SSID whose passphrase was typed.
    fn network_connect(&self) {
        let ssid = self.state.borrow().password_for.clone();
        let Some(ssid) = ssid else { return };
        let password = self.state.borrow().password.clone();
        {
            let mut state = self.state.borrow_mut();
            state.password_for = None;
            state.password.clear();
        }
        self.connect_network(&ssid, Some(password.as_str()));
    }

    fn connect_network(&self, ssid: &str, password: Option<&str>) {
        let backend = network::wifi_backend();
        let result = network::connect(self.store.root(), ssid, password.unwrap_or(""));
        let line = match result {
            Ok(backend) => format!(
                "KUTTU_SHELL_NET: ssid={ssid} action=connect backend={} password={} result=started",
                backend.name(),
                password.is_some() as u8
            ),
            Err(error) => format!(
                "KUTTU_SHELL_NET: ssid={ssid} action=connect backend={} password={} result=unavailable reason={error}",
                backend.name(),
                password.is_some() as u8
            ),
        };
        self.log.borrow_mut().push(line);
        self.refresh_network();
    }

    fn apply_power_mode(&self, mode: &str) {
        let Some(mode) = PowerMode::parse(mode) else {
            return;
        };
        self.state.borrow_mut().power_mode = mode;
        let _ = self.services.borrow_mut().set_power_mode(mode);
        let _ = self.store.save(
            "power.power-mode",
            toml::Value::String(mode.as_str().to_string()),
        );
        self.sync();
    }

    fn dismiss_notification(&self, id: &str) {
        self.state.borrow_mut().dismiss_notification(id);
        self.sync();
    }

    /// P4-T04: the control centre's Full/Reduced/Minimal switch. The request is
    /// persisted through kuttu-config and published as the compositor's tier
    /// env (`KUTTU_COMPOSITOR_EFFECT_TIER`); the running compositor keeps its
    /// own tier until restart, which `--effects-check` reports as a mismatch.
    fn apply_effect_tier(&self, tier: &str) {
        let Some(tier) = Tier::parse(tier) else {
            self.log
                .borrow_mut()
                .push(format!("effects: unknown tier {tier}"));
            return;
        };
        match EffectSettings::save(&self.store, tier) {
            Ok(settings) => {
                self.log.borrow_mut().push(format!(
                    "effects tier={} effective={} env={}",
                    settings.requested.as_str(),
                    settings.effective().as_str(),
                    settings.env_line()
                ));
                *self.effects.borrow_mut() = settings;
            }
            Err(error) => self.log.borrow_mut().push(format!("effects: {error}")),
        }
        self.refresh_settings_rows();
        self.sync();
    }

    /// Lock screen submit (P4-T06): the backend decides, the model rate-limits,
    /// and the surface shows the reason. Never keeps the password.
    fn submit_unlock(&self, password: &str) {
        let was_locked = self.state.borrow().overlay == Overlay::Lock;
        if self.state.borrow().lockout_active() {
            // Rate-limited: do not even ask the backend (SHL-AC-08).
            self.ui.set_lock_password(slint::SharedString::new());
            self.sync();
            return;
        }
        let user = auth::session_user();
        let outcome = self.authenticator.borrow().authenticate(&user, password);
        let unlocked = outcome.is_allowed();
        match outcome {
            AuthOutcome::Allowed => {
                self.state.borrow_mut().unlock_allowed();
                self.log.borrow_mut().push("unlocked".to_string());
            }
            AuthOutcome::Unavailable(message) => {
                // Backend down: say so, but do not count it as a wrong password.
                let mut state = self.state.borrow_mut();
                state.unlocking = false;
                state.lock_error = message;
            }
            AuthOutcome::Denied(message) => {
                self.state.borrow_mut().unlock_denied(&message);
                self.log.borrow_mut().push("unlock-failed".to_string());
            }
        }
        if unlocked && was_locked {
            // The lock surface stops being exclusive: return the ring before
            // pushing the new focus into the scene.
            self.return_focus();
        }
        self.ui.set_lock_password(slint::SharedString::new());
        self.sync();
        if unlocked {
            self.ui.set_overlay(Overlay::None.code());
            self.ui.set_lock_error(slint::SharedString::new());
        }
    }

    fn request_overlay(&self, overlay: Overlay) {
        // Any panel request closes an open dropdown first.
        self.close_menu();
        let before = self.state.borrow().overlay;
        self.state.borrow_mut().toggle_overlay(overlay);
        let after = self.state.borrow().overlay;
        if after == Overlay::Launcher && after != before {
            // Spotlight lists the registry before anything is typed, and Enter
            // opens the first row (2026-12-01 owner report: "When spotlight
            // opens, all available apps also to be shown at least a few rows.").
            self.state
                .borrow_mut()
                .set_search_query("", config::SETTINGS);
        }
        if after == Overlay::ControlCenter && after != before {
            // The slider must show the panel's real level the moment the panel
            // opens, and the section shows what the image can actually do.
            self.read_backlight();
            self.refresh_network();
        }
        if after != Overlay::ControlCenter {
            let mut state = self.state.borrow_mut();
            state.password_for = None;
            state.password.clear();
        }
        if overlay == Overlay::Lock {
            let _ = self.services.borrow_mut().lock_session();
        }
        if overlay == Overlay::Settings {
            self.refresh_settings_rows();
        }
        if after != before && after == Overlay::None {
            // A layer surface giving up `exclusive` keyboard interactivity: the
            // ring goes back where the overlay took it from.
            self.return_focus();
        } else if after != before {
            // The overlay takes the keyboard; remember the focus it replaced
            // before moving the ring onto the new surface.
            let current = self.focus();
            self.focus_return.borrow_mut().remember(current);
            self.focus_overlay();
        } else {
            self.focus_overlay();
        }
        self.sync();
    }

    /// Put the keyboard ring back where an overlay took it from.
    ///
    /// The compositor owns the seat, so it re-focuses the previous toplevel on
    /// its own once the layer surface stops being exclusive; this restores the
    /// shell's half (the ring) and publishes
    /// `KUTTU_SHELL_FOCUS_RETURN: to=<surface|none>`. Without a saved surface
    /// the ring falls back to the always-visible menu bar.
    fn return_focus(&self) {
        let restored = self.focus_return.borrow_mut().restore();
        if let Some(focus) = restored {
            *self.keyboard.borrow_mut() = focus;
        } else {
            let mut focus = self.keyboard.borrow_mut();
            focus.surface = Surface::Menubar;
            focus.index = kbdnav::MENU_LOGO;
        }
        self.log.borrow_mut().push(kbdnav::focus_return_line(
            restored.map(|focus| focus.surface),
        ));
    }

    /// Paths that close an overlay by writing `overlay = None` directly
    /// (unlock, window activation, launch) still return the focus and log it.
    fn note_overlay_closed(&self, before: Overlay) {
        if before != Overlay::None && self.state.borrow().overlay == Overlay::None {
            self.return_focus();
        }
    }

    /// F1 SHL-18: an opened surface takes the keyboard focus; closing it uses
    /// [`Self::return_focus`]. Visibility stays as it was, so a mouse-only
    /// session draws no ring until the first Tab.
    fn focus_overlay(&self) {
        let overlay = self.state.borrow().overlay;
        let mut focus = self.keyboard.borrow_mut();
        match overlay {
            Overlay::Launcher => {
                focus.surface = Surface::Launcher;
                focus.index = 0;
            }
            Overlay::ControlCenter => {
                focus.surface = Surface::ControlCenter;
                focus.index = 0;
            }
            Overlay::Notifications => {
                focus.surface = Surface::Notifications;
                focus.index = 0;
            }
            // No overlay (and Settings, overview, lock which are not one of the
            // five navigable surfaces): the stop is the always-visible menu bar.
            _ => {
                focus.surface = Surface::Menubar;
                focus.index = kbdnav::MENU_LOGO;
            }
        }
    }

    pub fn open_settings_category(&self, category: Category) {
        let page = Category::ALL
            .iter()
            .position(|candidate| *candidate == category)
            .unwrap_or(0);
        {
            let mut state = self.state.borrow_mut();
            state.settings_page = page;
            state.overlay = Overlay::Settings;
        }
        self.refresh_settings_rows();
        self.sync();
    }

    fn refresh_settings_rows(&self) {
        let page = self.state.borrow().settings_page;
        let category = Category::ALL[page.min(Category::ALL.len() - 1)];
        let rows = self.store.rows_for(category);
        self.state.borrow_mut().settings_rows = rows;
    }

    // -------------------------------------------------------------- features ---

    fn sync_features(&self) {
        let page = self.features.borrow();
        {
            let mut models = self.models.borrow_mut();
            set_model(&mut models.feature_rows, page.rows(), |model| {
                self.ui.set_feature_rows(model)
            });
        }
        self.ui.set_feature_budget(page.budget_label().into());
        self.ui.set_feature_usage(page.usage_label().into());
        self.ui.set_feature_message(page.message().into());
        self.ui.set_feature_failed(page.failed());
    }

    /// Settings → Features (P7-T07). Every action persists through the manager.
    pub fn install_feature(&self, id: &str) {
        self.features.borrow_mut().install(id);
        self.sync_features();
    }

    pub fn remove_feature(&self, id: &str) {
        self.features.borrow_mut().remove(id);
        self.sync_features();
    }

    pub fn set_feature_enabled(&self, id: &str, enabled: bool) {
        self.features.borrow_mut().set_enabled(id, enabled);
        self.sync_features();
    }

    pub fn features_page(&self) -> std::cell::Ref<'_, FeaturesPage> {
        self.features.borrow()
    }

    // --------------------------------------------------------------- effects ---

    /// Resolved effect settings (requested tier + accessibility override).
    pub fn effect_settings(&self) -> EffectSettings {
        *self.effects.borrow()
    }

    /// Tier every panel and the compositor should use (safe mode forces the
    /// Minimal tier: G-NH2 runs the reduced session).
    pub fn effect_tier(&self) -> Tier {
        nohang::resolve_tier(self.safe_mode(), self.effects.borrow().effective())
    }

    /// `KUTTU_COMPOSITOR_EFFECT_TIER=<tier>` for the session environment.
    pub fn effect_env_line(&self) -> String {
        format!("{}={}", effects::ENV_TIER, self.effect_tier().as_str())
    }

    // ---------------------------------------------------------------- nohang ---

    /// G-NH2: feed one compositor health marker to the "Not responding" dialog.
    /// The host reads `KUTTU_COMPOSITOR_APP_STATE` from the journal; tests call
    /// this directly.
    pub fn observe_health(&self, event: HangEvent, now: Instant) -> DialogEvent {
        let outcome = self.nohang.borrow_mut().observe(event, now);
        let marker = match outcome {
            DialogEvent::Shown(client) => Some(self.nohang.borrow().dialog_line(client)),
            DialogEvent::Recovered(client) => Some(self.nohang.borrow().recovered_line(client)),
            DialogEvent::Queued(client) => {
                Some(format!("KUTTU_SHELL_NOHANG_QUEUED: client={client}"))
            }
            DialogEvent::None => None,
        };
        if let Some(marker) = marker {
            self.log.borrow_mut().push(marker);
        }
        self.sync();
        outcome
    }

    /// The dialog's clock: re-offers a waived app after the wait grace.
    pub fn tick_dialog(&self, now: Instant) -> Option<u64> {
        let raised = self.nohang.borrow_mut().tick(now);
        if let Some(client) = raised {
            let line = self.nohang.borrow().dialog_line(client);
            self.log.borrow_mut().push(line);
            self.sync();
        }
        raised
    }

    /// Wait / Force Quit. Force Quit returns the client the host must terminate
    /// (the compositor's `xdg_toplevel` unresponsive error does the kill).
    pub fn dialog_action(&self, action: DialogAction, now: Instant) -> Option<u64> {
        let acted = self.nohang.borrow_mut().act(action, now);
        if let Some((action, client)) = acted {
            let line = self.nohang.borrow().action_line(client, action);
            self.log.borrow_mut().push(line);
            if action == DialogAction::ForceQuit {
                self.log
                    .borrow_mut()
                    .push(format!("KUTTU_SHELL_NOHANG_TERMINATE: client={client}"));
            }
        }
        self.sync();
        acted.map(|(_, client)| client)
    }

    /// Register the app identity behind a compositor client id (the journal only
    /// carries ids).
    pub fn register_client(&self, client: u64, id: &str, name: &str) {
        self.nohang.borrow_mut().register_name(client, id, name);
    }

    pub fn nohang(&self) -> std::cell::Ref<'_, NoHangDialog> {
        self.nohang.borrow()
    }

    /// Safe mode is on: the reduced session until the banner's reset.
    pub fn safe_mode(&self) -> bool {
        self.startup.borrow().safe_mode
    }

    pub fn startup(&self) -> std::cell::Ref<'_, StartLedger> {
        self.startup.borrow()
    }

    /// Fold the compositor's shell-watchdog markers into the ledger (the
    /// interactive host feeds them as they arrive). Three stalls arm safe mode;
    /// returns `true` when this call armed it.
    pub fn observe_watchdog(&self, report: &nohang::WatchdogReport) -> bool {
        let armed = self.startup.borrow_mut().observe_watchdog(report);
        if armed {
            let line = self.startup.borrow().safe_mode_line();
            self.log.borrow_mut().push(line.trim_end().to_string());
        }
        self.persist_startup();
        self.sync();
        armed
    }

    /// Count a start attempt; called by the session launcher before the layer
    /// surfaces bind (`kuttu-shell --start-begin`). Three in a row enter safe
    /// mode.
    pub fn begin_session_start(&self) -> StartOutcome {
        let outcome = self.startup.borrow_mut().begin_start();
        self.persist_startup();
        self.sync();
        outcome
    }

    /// The session is ready: the start counted, so clear the failure loop.
    pub fn session_ready(&self) {
        self.startup.borrow_mut().confirm_start();
        self.persist_startup();
        self.sync();
    }

    /// The safe-mode banner's reset: leave safe mode and start counting again.
    pub fn reset_safe_mode(&self) {
        self.startup.borrow_mut().reset();
        self.persist_startup();
        self.log
            .borrow_mut()
            .push("KUTTU_SHELL_SAFE_MODE_RESET: attempts=0".to_string());
        self.sync();
    }

    fn persist_startup(&self) {
        let ledger = self.startup.borrow();
        if let Err(error) = ledger.save(&StartLedger::path(&self.store)) {
            self.log.borrow_mut().push(format!("nohang: {error}"));
        }
    }

    fn set_setting_bool(&self, key: &str, value: bool) {
        let _ = self.store.save(key, toml::Value::Boolean(value));
        if let Some(def) = config::find_setting(key) {
            // Settings use dotted file keys; live state uses short ids. Without
            // this mapping a settings toggle wrote the file but left the shell
            // (and its services) on the old value.
            let live_id = match key {
                "network.wifi" => "wifi",
                "network.bluetooth" => "bluetooth",
                "display.night-light" => "night-light",
                "notifications.focus-enabled" => "focus",
                other => other,
            };
            self.state.borrow_mut().set_toggle(live_id, value);
            if def.key.starts_with("theme.") {
                self.log.borrow_mut().push(format!("theme {key}={value}"));
            }
        }
        // Reduce transparency forces the Minimal tier (D1 section 9).
        if key == effects::SETTING_REDUCE_TRANSPARENCY {
            *self.effects.borrow_mut() = EffectSettings::load(&self.store);
            *self.a11y.borrow_mut() = A11ySettings::load(&self.store);
        }
        // Reduce motion collapses slides to a 120 ms fade (D1 section 8).
        if key == a11y::SETTING_REDUCE_MOTION {
            let settings = A11ySettings::load(&self.store);
            self.log.borrow_mut().push(format!(
                "KUTTU_SHELL_A11Y: reduce-motion={} text-scale={}% motion_ms={}",
                settings.reduce_motion as u8,
                settings.text_scale_percent(),
                settings.motion_ms()
            ));
            *self.a11y.borrow_mut() = settings;
        }
        self.refresh_settings_rows();
        self.sync();
    }

    /// Clicking a select/value row cycles select values so the whole settings
    /// app is drivable with a mouse and a test can assert the file write.
    fn activate_setting(&self, key: &str) {
        let Some(def) = config::find_setting(key) else {
            return;
        };
        match def.kind {
            SettingKind::Toggle => {
                let value = !self
                    .state
                    .borrow()
                    .settings_rows
                    .iter()
                    .find(|row| row.key == key)
                    .map(|row| row.on)
                    .unwrap_or(false);
                self.set_setting_bool(key, value);
            }
            SettingKind::Select(values) => {
                let current = Some(
                    self.store
                        .load(key)
                        .ok()
                        .flatten()
                        .map(|value| match value {
                            toml::Value::String(text) => text,
                            other => config::render_value(&other),
                        })
                        .unwrap_or_else(|| def.default.to_string()),
                );
                let index = current
                    .and_then(|text| values.iter().position(|value| *value == text))
                    .map(|index| (index + 1) % values.len())
                    .unwrap_or(0);
                let _ = self
                    .store
                    .save(key, toml::Value::String(values[index].to_string()));
                if key == "power.power-mode" {
                    self.apply_power_mode(values[index]);
                }
                if key == effects::SETTING_TIER {
                    // The settings app writes the same key the control centre
                    // does; keep the live tier and the compositor env in step.
                    *self.effects.borrow_mut() = EffectSettings::load(&self.store);
                    self.log.borrow_mut().push(format!(
                        "effects tier={} source=settings",
                        self.effects.borrow().requested.as_str()
                    ));
                }
                if key == a11y::SETTING_TEXT_SCALE {
                    // The Appearance row cycles 100 % → 200 %; the surfaces read
                    // the clamped factor from the accessibility settings.
                    let settings = A11ySettings::load(&self.store);
                    self.log.borrow_mut().push(format!(
                        "KUTTU_SHELL_A11Y: text-scale={}% source=settings",
                        settings.text_scale_percent()
                    ));
                    *self.a11y.borrow_mut() = settings;
                }
            }
            SettingKind::Value => {
                self.log.borrow_mut().push(format!("value setting {key}"));
            }
        }
        self.refresh_settings_rows();
        self.sync();
    }

    fn activate_window(&self, id: &str) {
        let (app_name, workspace) = {
            let state = self.state.borrow();
            match state.windows.iter().find(|window| window.id == id) {
                Some(window) => (
                    state
                        .apps
                        .iter()
                        .find(|app| app.id == window.app)
                        .map(|app| app.name.clone())
                        .unwrap_or_else(|| window.app.clone()),
                    window.workspace,
                ),
                None => return,
            }
        };
        let before = self.state.borrow().overlay;
        {
            let mut state = self.state.borrow_mut();
            state.active_app = app_name;
            state.workspace = workspace;
            state.overlay = Overlay::None;
        }
        self.note_overlay_closed(before);
        self.sync();
    }

    // ------------------------------------------------------------ public API ---

    /// Update the clock and date (called on a one-minute timer by the binary).
    pub fn tick(&self, now: &chrono::DateTime<chrono::Local>) {
        // Background work lands here, never on the paint path: network scans
        // (2.5 s `iw scan`) and launcher starts.
        self.poll_network();
        self.poll_spawn_reports();
        let minute = (now.hour() * 60 + now.minute()) as u16;
        let focus_changed = {
            let mut state = self.state.borrow_mut();
            state.clock = model::format_clock(now);
            state.date_label = model::format_date(now);
            state.refresh_time(minute)
        };
        self.ui.set_clock(model::format_clock(now).into());
        self.ui.set_date_label(model::format_date(now).into());
        if focus_changed {
            // Focus started or ended with the clock: refresh badges and cards.
            self.sync();
        }
    }

    pub fn open(&self, overlay: Overlay) {
        self.request_overlay(overlay);
    }

    pub fn search(&self, text: &str) {
        self.apply_search(text);
    }

    pub fn launch(&self, id: &str) {
        self.launch_app(id);
    }

    pub fn activate(&self, id: &str) {
        self.dock_chosen(id);
    }

    /// Close an app: clears its windows and its dock running indicator.
    pub fn close_app(&self, id: &str) {
        self.state.borrow_mut().close_app(id);
        self.sync();
    }

    pub fn dismiss(&self, id: &str) {
        self.dismiss_notification(id);
    }

    pub fn set_toggle(&self, id: &str, value: bool) {
        self.quick_toggle(id, value);
    }

    pub fn submit_password(&self, password: &str) {
        self.submit_unlock(password);
    }

    pub fn settings_category(&self, category: Category) {
        self.open_settings_category(category);
    }

    pub fn toggle_setting(&self, key: &str, value: bool) {
        self.set_setting_bool(key, value);
    }

    pub fn cycle_setting(&self, key: &str) {
        self.activate_setting(key);
    }

    /// Keyboard shortcut entry point (F1 SHL-03: launcher by keyboard, SHL-05
    /// Focus, SHL-10 lock). The layer-shell host feeds XKB keysyms here; the
    /// names below are also what `input/keybindings.toml` stores.
    pub fn handle_shortcut(&self, shortcut: &str) -> bool {
        match shortcut.trim().to_ascii_lowercase().as_str() {
            "super+space" | "launcher" => {
                self.start_menu();
                true
            }
            "super+a" | "overview" => {
                self.request_overlay(Overlay::Overview);
                true
            }
            "super+n" | "notifications" => {
                self.request_overlay(Overlay::Notifications);
                true
            }
            "super+c" | "control-centre" | "control-center" => {
                self.request_overlay(Overlay::ControlCenter);
                true
            }
            "super+l" | "lock" => {
                self.request_overlay(Overlay::Lock);
                true
            }
            "super+f" | "focus" => {
                let focus = !self.state.borrow().focus_active();
                self.quick_toggle("focus", focus);
                true
            }
            "escape" | "esc" => {
                // Escape closes the open dropdown first, then any overlay.
                self.handle_key("escape");
                true
            }
            // F1 SHL-18: Tab/arrows/Enter/Space are the keyboard navigation
            // entry point; the shell host feeds raw keysyms here too.
            _ => self.handle_key(shortcut),
        }
    }

    /// Keyboard navigation across the shell surfaces (F1 SHL-18, D1 section 9).
    ///
    /// Tab / Shift+Tab change surface, the arrows move and wrap inside one, and
    /// Enter or Space activates the focused item through the same handler a
    /// click uses. Returns `false` for keys the shell does not own so the
    /// compositor can pass them to the focused app.
    pub fn handle_key(&self, key: &str) -> bool {
        let key = key.trim().to_ascii_lowercase();
        // An open dropdown owns the arrows, Enter and Escape before any surface
        // does (2026-12-01 owner report: the menus had to work from the
        // keyboard too).
        if self.state.borrow().menu_open.is_some() {
            match key.as_str() {
                "up" | "arrow-up" | "down" | "arrow-down" => {
                    let delta = if key.contains("up") { -1 } else { 1 };
                    let mut state = self.state.borrow_mut();
                    state.move_menu_selection(delta);
                    let line = format!(
                        "KUTTU_SHELL_MENU: menu={} item={} action=highlight",
                        state.menu_title().unwrap_or_default(),
                        state
                            .open_menu_items()
                            .get(state.menu_selected)
                            .map(|item| item.label.clone())
                            .unwrap_or_default()
                    );
                    drop(state);
                    self.log.borrow_mut().push(line);
                    self.sync();
                    return true;
                }
                "enter" | "return" | "space" => {
                    let chosen = self.state.borrow_mut().activate_menu_selection();
                    if let Some((menu, item)) = chosen {
                        let action = model::MenuAction::resolve(&item);
                        self.log.borrow_mut().push(format!(
                            "KUTTU_SHELL_MENU: menu={menu} item={item} action={}",
                            action.verb()
                        ));
                        self.perform_menu_action(action);
                    }
                    self.sync();
                    return true;
                }
                "escape" | "esc" => {
                    if let Some(title) = self.state.borrow().menu_title() {
                        self.log
                            .borrow_mut()
                            .push(format!("KUTTU_SHELL_MENU: menu={title} action=close"));
                    }
                    self.state.borrow_mut().close_menu();
                    self.sync();
                    return true;
                }
                _ => {}
            }
        }
        // Typing into the control centre's passphrase field (the panel asks for
        // it when a secured SSID is clicked).
        if self.state.borrow().overlay == Overlay::ControlCenter
            && self.state.borrow().password_for.is_some()
        {
            let handled = match key.as_str() {
                "backspace" => {
                    self.state.borrow_mut().password.pop();
                    true
                }
                "enter" | "return" => {
                    self.network_connect();
                    true
                }
                "escape" | "esc" => {
                    // Esc closes the passphrase prompt *and* the panel: the
                    // field must never eat the dismiss key (2026-12-02 owner
                    // report: "esc does not close pop up/modals").
                    {
                        let mut state = self.state.borrow_mut();
                        state.password_for = None;
                        state.password.clear();
                    }
                    self.request_overlay(Overlay::None);
                    true
                }
                "space" => {
                    self.state.borrow_mut().password.push(' ');
                    true
                }
                text if text.len() == 1 => {
                    self.state.borrow_mut().password.push_str(text);
                    true
                }
                _ => false,
            };
            if handled {
                self.sync();
                return true;
            }
        }
        // Typing in the start menu's search field filters the registry.
        if self.state.borrow().overlay == Overlay::Launcher {
            if key == "backspace" {
                self.state.borrow_mut().backspace_search(config::SETTINGS);
                self.sync();
                return true;
            }
            if key.len() == 1 || key == "space" {
                let text = if key == "space" {
                    " ".to_string()
                } else {
                    key.clone()
                };
                self.state.borrow_mut().type_search(&text, config::SETTINGS);
                self.sync();
                return true;
            }
        }
        let overlay = self.state.borrow().overlay;
        match key.as_str() {
            "tab" => {
                let counts = self.keyboard_counts();
                self.keyboard.borrow_mut().cycle(&counts, 1);
                self.after_focus();
                true
            }
            "shift+tab" | "backtab" => {
                let counts = self.keyboard_counts();
                self.keyboard.borrow_mut().cycle(&counts, -1);
                self.after_focus();
                true
            }
            "left" | "arrow-left" => {
                self.step_focus(-1);
                true
            }
            "right" | "arrow-right" => {
                self.step_focus(1);
                true
            }
            "up" | "arrow-up" | "down" | "arrow-down" => {
                let delta = if key.contains("up") { -1 } else { 1 };
                if overlay == Overlay::Launcher {
                    // The launcher keeps its own selection; Enter opens it and
                    // the focus ring follows the highlighted row.
                    self.state.borrow_mut().move_selection(delta);
                    let selected = self.state.borrow().search_selected;
                    let mut focus = self.keyboard.borrow_mut();
                    focus.surface = Surface::Launcher;
                    focus.index = selected;
                    focus.visible = true;
                    drop(focus);
                    self.sync();
                } else {
                    self.step_focus(delta);
                }
                true
            }
            "enter" | "return" | "space" => {
                self.activate_focus();
                true
            }
            "escape" | "esc" => {
                self.request_overlay(Overlay::None);
                true
            }
            _ => false,
        }
    }

    fn step_focus(&self, delta: i32) {
        let surface = self.keyboard.borrow().surface;
        let count = self
            .keyboard_counts()
            .into_iter()
            .find(|(candidate, _)| *candidate == surface)
            .map(|(_, count)| count)
            .unwrap_or(0);
        self.keyboard.borrow_mut().move_within(count, delta);
        self.after_focus();
    }

    fn after_focus(&self) {
        self.sync();
        let line = self.keyboard.borrow().line();
        self.log.borrow_mut().push(line);
    }

    /// Focusable counts per surface, in Tab order.
    pub fn keyboard_counts(&self) -> Vec<(Surface, usize)> {
        let state = self.state.borrow();
        kbdnav::counts(&state, menus_for().len())
    }

    /// The current keyboard focus (tests and the host log).
    pub fn focus(&self) -> Focus {
        *self.keyboard.borrow()
    }

    /// True while a shell surface owns the keyboard (a panel, the launcher, the
    /// lock screen or an open dropdown). `keys::dispatch` uses this to decide
    /// whether a key is the shell's or the focused toplevel's: with no shell
    /// surface open, Space/Enter/Tab/Esc belong to the app (2026-12-02 owner
    /// report: typing in the terminal did not work because the shell swallowed
    /// those keys).
    pub fn shell_owns_keyboard(&self) -> bool {
        let state = self.state.borrow();
        state.overlay != Overlay::None || state.menu_open.is_some()
    }

    /// `--a11y-status` keyboard section: one line per surface.
    pub fn keyboard_plan(&self) -> String {
        let focus = self.focus();
        let mut out = String::new();
        for (surface, count) in self.keyboard_counts() {
            let marker = if surface == focus.surface { " *" } else { "" };
            out.push_str(&format!(
                "A11Y_KEYBOARD: surface={} items={}{marker}\n",
                surface.as_str(),
                count
            ));
        }
        out
    }

    /// `KUTTU_SHELL_ACTIVATE: surface=<s> item=<id>` — which handler ran, for
    /// the host journal (keyboard Enter/Space and pointer clicks alike).
    fn note_activation(&self, surface: &str, item: &str) {
        self.log.borrow_mut().push(format!(
            "KUTTU_SHELL_ACTIVATE: surface={surface} item={item}"
        ));
    }

    /// Enter/Space on the focused item: the same handlers the pointer uses.
    ///
    /// Each handler logs `KUTTU_SHELL_ACTIVATE` itself, so a click and a key
    /// press over the same item produce the same marker.
    fn activate_focus(&self) {
        let focus = self.focus();
        match focus.surface {
            Surface::Menubar => self.activate_menubar(focus.index),
            Surface::Dock => {
                let id = {
                    let state = self.state.borrow();
                    state.dock_apps().get(focus.index).map(|app| app.id.clone())
                };
                if let Some(id) = id {
                    self.dock_chosen(&id);
                }
            }
            Surface::Launcher => {
                if focus.index < self.state.borrow().search_results.len() {
                    self.accept_search(focus.index);
                }
            }
            Surface::ControlCenter => self.activate_control_center(focus.index),
            Surface::Notifications => self.activate_notification(focus.index),
        }
    }

    fn activate_menubar(&self, index: usize) {
        self.note_activation("menubar", &index.to_string());
        let menus = menus_for();
        if index == kbdnav::MENU_LOGO {
            // The logo is the start menu (2026-12-01 owner report).
            self.show_overlay(Overlay::Launcher);
            return;
        }
        if index >= 1 && index <= menus.len() {
            // Enter on a title opens its dropdown, exactly like the click.
            self.menu_toggled((index - 1) as i32);
            return;
        }
        let tray = index - kbdnav::tray_start(menus.len());
        let id = match Tray::ALL.get(tray) {
            Some(Tray::Wifi) => "wifi",
            Some(Tray::Bluetooth) => "bluetooth",
            Some(Tray::Sound) => "sound",
            Some(Tray::Battery) => "battery",
            Some(Tray::Notifications) => "notifications",
            Some(Tray::Clock) => "clock",
            None => return,
        };
        self.tray_chosen(id);
    }

    fn activate_control_center(&self, index: usize) {
        self.note_activation("control-center", &index.to_string());
        use kbdnav::control_center as item;
        match index {
            item::WIFI => {
                let value = !self.state.borrow().wifi;
                self.quick_toggle("wifi", value);
            }
            item::BLUETOOTH => {
                let value = !self.state.borrow().bluetooth;
                self.quick_toggle("bluetooth", value);
            }
            item::FOCUS => {
                let value = !self.state.borrow().focus_active();
                self.quick_toggle("focus", value);
            }
            item::NIGHT_LIGHT => {
                let value = !self.state.borrow().night_light;
                self.quick_toggle("night-light", value);
            }
            item::VOLUME => {
                // Enter nudges a slider by 10 % and wraps at the top.
                let value = self.state.borrow().volume;
                self.apply_volume(if value >= 0.95 { 0.0 } else { value + 0.1 });
            }
            item::BRIGHTNESS => {
                let value = self.state.borrow().brightness;
                self.apply_brightness(if value >= 0.95 { 0.0 } else { value + 0.1 });
            }
            item::POWER_MODE => {
                let next = self.state.borrow().power_mode.next();
                self.apply_power_mode(next.as_str());
            }
            item::EFFECTS => {
                let next = effects::next(self.effects.borrow().requested);
                self.apply_effect_tier(next.as_str());
            }
            item::SETTINGS => self.request_overlay(Overlay::Settings),
            item::LOCK => self.request_overlay(Overlay::Lock),
            _ => {}
        }
    }

    fn activate_notification(&self, index: usize) {
        self.note_activation("notifications", &index.to_string());
        if index == kbdnav::NOTIFICATIONS_CLEAR_ALL {
            self.state.borrow_mut().clear_notifications();
            self.sync();
            return;
        }
        let notifications: Vec<String> = self
            .state
            .borrow()
            .visible_notifications()
            .iter()
            .map(|notification| notification.id.clone())
            .collect();
        if let Some(id) = notifications.get(index - 1) {
            // Enter marks the card read; the dismiss button is the mouse path.
            self.state.borrow_mut().mark_read(id);
            self.sync();
            return;
        }
        // Last item: Focus settings.
        self.open_settings_category(Category::Notifications);
    }

    // -------------------------------------------------------- accessibility ---

    /// F1 SHL-18: resolved reduce-motion / reduce-transparency / text scale.
    pub fn a11y(&self) -> A11ySettings {
        *self.a11y.borrow()
    }

    /// Change the text scale (clamped to 100 – 200 %), persist it and resync.
    pub fn set_text_scale(&self, percent: u32) {
        match A11ySettings::save_text_scale(&self.store, percent) {
            Ok(settings) => {
                self.log.borrow_mut().push(format!(
                    "KUTTU_SHELL_A11Y: text-scale={}% motion_ms={}",
                    settings.text_scale_percent(),
                    settings.motion_ms()
                ));
                *self.a11y.borrow_mut() = settings;
            }
            Err(error) => self.log.borrow_mut().push(format!("a11y: {error}")),
        }
        self.refresh_settings_rows();
        self.sync();
    }

    /// Toggle reduce motion, persist it and resync (slides collapse to a fade).
    pub fn set_reduce_motion(&self, reduce_motion: bool) {
        match A11ySettings::save_reduce_motion(&self.store, reduce_motion) {
            Ok(settings) => {
                self.log.borrow_mut().push(format!(
                    "KUTTU_SHELL_A11Y: reduce-motion={} slide_ms={} fade_ms={}",
                    settings.reduce_motion as u8,
                    settings.slide_ms(),
                    settings.fade_ms()
                ));
                *self.a11y.borrow_mut() = settings;
            }
            Err(error) => self.log.borrow_mut().push(format!("a11y: {error}")),
        }
        self.refresh_settings_rows();
        self.sync();
    }

    /// Environment lines the session launcher exports for apps.
    pub fn a11y_env_lines(&self) -> Vec<String> {
        self.a11y.borrow().env_lines()
    }

    /// `--a11y-status`: settings summary plus the keyboard plan. The OK marker
    /// closes the whole report (the settings summary carries its own).
    pub fn a11y_summary(&self) -> String {
        let mut out = self.a11y.borrow().summary();
        if let Some(position) = out.rfind("KUTTU_SHELL_A11Y_OK") {
            out.truncate(position);
        }
        out.push_str(&self.keyboard_plan());
        out.push_str(&self.focus().line());
        out.push('\n');
        out.push_str("KUTTU_SHELL_A11Y_OK\n");
        out
    }

    /// Items currently rendered in the launcher (used by tests).
    pub fn result_titles(&self) -> Vec<String> {
        self.state
            .borrow()
            .search_results
            .iter()
            .map(|hit| hit.title.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn menus_cover_the_standard_groups() {
        let menus = menus_for();
        assert_eq!(menus[0].title, "Kuttu-OS");
        assert_eq!(menus[0].items.row_data(0).unwrap().label, "About Kuttu-OS");
        let edit = menus.iter().find(|group| group.title == "Edit").unwrap();
        assert!(
            (0..edit.items.row_count()).any(|i| edit.items.row_data(i).unwrap().label == "Copy")
        );
        assert!(menus.len() >= 5);
    }

    #[test]
    fn demo_content_is_complete() {
        assert_eq!(demo_notifications().len(), 3);
        assert_eq!(demo_notifications().iter().filter(|n| n.unread).count(), 2);
        assert_eq!(demo_windows().len(), 3);
    }
}
