//! Shell state and rules (P4, S3).
//!
//! Everything the shell decides lives here as plain Rust so it can be unit
//! tested without a display server: dock ordering, unread badges, Focus
//! suppression, power modes, launcher ranking and lock-screen verification.
//! `crate::app` is the only place that touches Slint properties.

use crate::IconKind;

/// Failed unlock attempts before the lock screen rate-limits (SHL-AC-08).
pub const MAX_UNLOCK_ATTEMPTS: u32 = 5;

/// Overlay surfaces. Codes are shared with the `.slint` side (`overlay`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Launcher,
    ControlCenter,
    Notifications,
    Overview,
    Settings,
    Lock,
}

impl Overlay {
    pub const ALL: [Overlay; 7] = [
        Overlay::None,
        Overlay::Launcher,
        Overlay::ControlCenter,
        Overlay::Notifications,
        Overlay::Overview,
        Overlay::Settings,
        Overlay::Lock,
    ];

    pub fn code(self) -> i32 {
        match self {
            Overlay::None => 0,
            Overlay::Launcher => 1,
            Overlay::ControlCenter => 2,
            Overlay::Notifications => 3,
            Overlay::Overview => 4,
            Overlay::Settings => 5,
            Overlay::Lock => 6,
        }
    }

    pub fn from_code(code: i32) -> Overlay {
        *Overlay::ALL
            .iter()
            .find(|overlay| overlay.code() == code)
            .unwrap_or(&Overlay::None)
    }

    /// Clicking the same trigger again closes the surface (toggle behavior).
    pub fn toggle(self, requested: Overlay) -> Overlay {
        if self == requested {
            Overlay::None
        } else {
            requested
        }
    }

    /// True when the surface is a panel anchored under the menu bar.
    pub fn is_anchored_panel(self) -> bool {
        matches!(
            self,
            Overlay::ControlCenter | Overlay::Notifications
        )
    }
}

/// Which network list the control centre is showing (2026-12-01 owner report:
/// the Wi-Fi and Bluetooth tray items only flipped a switch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPanel {
    #[default]
    None,
    Wifi,
    Bluetooth,
}

impl NetworkPanel {
    /// `network-kind` in the `.slint` scene.
    pub fn label(self) -> &'static str {
        match self {
            NetworkPanel::None => "",
            NetworkPanel::Wifi => "wifi",
            NetworkPanel::Bluetooth => "bluetooth",
        }
    }
}

/// One row of a menu-bar dropdown.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub shortcut: String,
    /// A disabled row renders dimmed and never activates. Separators are
    /// disabled rows with an empty label.
    pub enabled: bool,
}

/// One menu-bar menu (the dropdown under a title).
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

/// What a menu item does when it is activated.
///
/// Resolved from the item's label so the click handler, the keyboard handler
/// and the tests agree on the meaning of a row (2026-12-01 owner report: the
/// menu bar looked interactive but nothing happened).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    OpenSettings,
    LockScreen,
    NewWindow,
    CloseWindow,
    Copy,
    Paste,
    Undo,
    ToggleFullscreen,
    Minimize,
    Maximize,
    /// Session power actions (systemd-logind through `systemctl`).
    Sleep,
    Restart,
    PowerOff,
    /// Nothing the shell owns (a row that only logs).
    Log,
}

impl MenuAction {
    /// The `action=` value in `AETHER_SHELL_MENU`.
    pub fn verb(self) -> &'static str {
        match self {
            MenuAction::OpenSettings => "settings",
            MenuAction::LockScreen => "lock",
            MenuAction::NewWindow => "new-window",
            MenuAction::CloseWindow => "close-window",
            MenuAction::Copy => "copy",
            MenuAction::Paste => "paste",
            MenuAction::Undo => "undo",
            MenuAction::ToggleFullscreen => "fullscreen",
            MenuAction::Minimize => "minimize",
            MenuAction::Maximize => "maximize",
            MenuAction::Sleep => "sleep",
            MenuAction::Restart => "restart",
            MenuAction::PowerOff => "power-off",
            MenuAction::Log => "log",
        }
    }

    /// The action a row label performs.
    pub fn resolve(label: &str) -> MenuAction {
        match label {
            "About AetherOS" | "Settings…" => MenuAction::OpenSettings,
            "Lock Screen" => MenuAction::LockScreen,
            "Sleep" => MenuAction::Sleep,
            "Restart…" | "Restart" => MenuAction::Restart,
            "Shut Down…" | "Shut Down" | "Power Off" => MenuAction::PowerOff,
            "New Window" => MenuAction::NewWindow,
            // `Close Window` is the File menu's row; `Close` is Window's.
            "Close Window" | "Close" => MenuAction::CloseWindow,
            "Copy" => MenuAction::Copy,
            "Paste" => MenuAction::Paste,
            "Undo" => MenuAction::Undo,
            "Toggle Fullscreen" => MenuAction::ToggleFullscreen,
            "Minimize" => MenuAction::Minimize,
            "Maximize" => MenuAction::Maximize,
            _ => MenuAction::Log,
        }
    }
}

/// The menu bar's menus, in bar order: the AetherOS menu, then the app menus.
///
/// Only rows the shell can act on are enabled: an inert row is dimmed instead
/// of looking clickable (owner report, 2026-12-01). Session power actions
/// (Sleep / Restart / Shut Down) belong to the session manager, which the shell
/// does not drive yet, so they stay visibly disabled.
pub fn menus() -> Vec<Menu> {
    let item = |label: &str, shortcut: &str, enabled: bool| MenuItem {
        label: label.to_string(),
        shortcut: shortcut.to_string(),
        enabled,
    };
    let separator = || item("", "", false);
    vec![
        Menu {
            title: "AetherOS".to_string(),
            items: vec![
                item("About AetherOS", "", true),
                item("Settings…", "⌘,", true),
                separator(),
                item("Lock Screen", "⌃⌘Q", true),
                item("Sleep", "", true),
                item("Restart…", "", true),
                item("Shut Down…", "", true),
            ],
        },
        Menu {
            title: "File".to_string(),
            items: vec![item("New Window", "⌘N", true), item("Close Window", "⌘W", true)],
        },
        Menu {
            title: "Edit".to_string(),
            items: vec![
                item("Undo", "⌘Z", true),
                item("Copy", "⌘C", true),
                item("Paste", "⌘V", true),
            ],
        },
        Menu {
            title: "View".to_string(),
            items: vec![item("Toggle Fullscreen", "⌃⌘F", true)],
        },
        Menu {
            title: "Window".to_string(),
            items: vec![
                item("Minimize", "⌘M", true),
                item("Maximize", "", true),
                item("Close", "⌘W", true),
            ],
        },
    ]
}

/// Power profile (F7 / power-profiles-daemon names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMode {
    Saver,
    Balanced,
    Performance,
}

impl PowerMode {
    pub const ALL: [PowerMode; 3] = [PowerMode::Saver, PowerMode::Balanced, PowerMode::Performance];

    pub fn as_str(self) -> &'static str {
        match self {
            PowerMode::Saver => "saver",
            PowerMode::Balanced => "balanced",
            PowerMode::Performance => "performance",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PowerMode::Saver => "Power saver",
            PowerMode::Balanced => "Balanced",
            PowerMode::Performance => "Performance",
        }
    }

    pub fn parse(value: &str) -> Option<PowerMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "saver" | "power-saver" | "power_saver" => Some(PowerMode::Saver),
            "balanced" | "default" => Some(PowerMode::Balanced),
            "performance" => Some(PowerMode::Performance),
            _ => None,
        }
    }

    pub fn next(self) -> PowerMode {
        match self {
            PowerMode::Saver => PowerMode::Balanced,
            PowerMode::Balanced => PowerMode::Performance,
            PowerMode::Performance => PowerMode::Saver,
        }
    }
}

impl Default for PowerMode {
    fn default() -> Self {
        PowerMode::Balanced
    }
}

/// A launchable app (from a `.desktop` entry or a built-in default app).
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub icon: IconKind,
    pub exec: String,
    pub running: bool,
    pub pinned: bool,
    pub badge: u32,
}

/// One notification card.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub id: String,
    pub app: String,
    pub title: String,
    pub body: String,
    pub time: String,
    pub icon: IconKind,
    pub unread: bool,
}

/// One window in the overview.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: String,
    pub title: String,
    pub app: String,
    pub icon: IconKind,
    pub workspace: usize,
}

/// Result of a launcher query.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: IconKind,
    pub kind: SearchKind,
    pub score: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    App,
    Settings,
    Calculation,
    File,
}

impl SearchKind {
    pub fn label(self) -> &'static str {
        match self {
            SearchKind::App => "App",
            SearchKind::Settings => "Settings",
            SearchKind::Calculation => "= 1 + 1",
            SearchKind::File => "File",
        }
    }
}

/// Lock-screen credential check. The password is not stored in clear text in
/// the shipped config; this prototype keeps a salted hash in the shell state
/// and compares it in constant time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    salt: String,
    digest: String,
}

impl Credential {
    pub fn new(salt: &str, password: &str) -> Credential {
        Credential {
            salt: salt.to_string(),
            digest: hash(salt, password),
        }
    }

    pub fn verify(&self, password: &str) -> bool {
        constant_time_eq(&hash(&self.salt, password), &self.digest)
    }
}

/// FNV-1a based digest. Real authentication moves to PAM/greetd (P4-T06b); this
/// keeps the prototype dependency-free while never comparing in variable time.
fn hash(salt: &str, password: &str) -> String {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in salt.bytes().chain([b':']).chain(password.bytes()) {
        state ^= byte as u64;
        state = state.wrapping_mul(0x100_0000_01b3);
    }
    format!("{state:016x}")
}

pub fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.bytes().zip(right.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// A daily Focus window (F1 SHL-05). Minutes are since midnight; a window that
/// wraps past midnight (for example 22:00 to 07:00) is supported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusSchedule {
    pub start_minute: u16,
    pub end_minute: u16,
}

impl FocusSchedule {
    pub fn new(start_minute: u16, end_minute: u16) -> FocusSchedule {
        FocusSchedule {
            start_minute: start_minute % 1440,
            end_minute: end_minute % 1440,
        }
    }

    pub fn active_at(&self, minute_of_day: u16) -> bool {
        let now = minute_of_day % 1440;
        if self.start_minute == self.end_minute {
            return false;
        }
        if self.start_minute < self.end_minute {
            (self.start_minute..self.end_minute).contains(&now)
        } else {
            now >= self.start_minute || now < self.end_minute
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{:02}:{:02}–{:02}:{:02}",
            self.start_minute / 60,
            self.start_minute % 60,
            self.end_minute / 60,
            self.end_minute % 60
        )
    }
}

/// Parse a `HH:MM` clock string into minutes since midnight.
pub fn parse_hhmm(text: &str) -> Option<u16> {
    let (hour, minute) = text.trim().split_once(':')?;
    let hour: u16 = hour.trim().parse().ok()?;
    let minute: u16 = minute.trim().parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(hour * 60 + minute)
}

/// The whole shell model. Only `crate::app` mutates it in response to UI
/// callbacks; tests drive it directly.
#[derive(Debug, Clone)]
pub struct ShellState {
    pub active_app: String,
    pub clock: String,
    pub date_label: String,
    pub wifi: bool,
    pub bluetooth: bool,
    pub focus_schedule: Option<FocusSchedule>,
    /// Minutes since midnight; refreshed by the host's minute timer.
    pub now_minute: u16,
    pub night_light: bool,
    pub volume: f32,
    pub brightness: f32,
    pub battery: u8,
    pub charging: bool,
    pub power_mode: PowerMode,
    pub apps: Vec<App>,
    /// Apps the shell has actually started in this session. `App::running` is
    /// a demo seed (`RUNNING_IDS`) and cannot answer "is a process running?",
    /// so the dock uses this set to focus instead of spawning a duplicate
    /// (2026-12-05: 144 windows in 176 cycles).
    pub launched: Vec<String>,
    pub notifications: Vec<Notification>,
    pub windows: Vec<Window>,
    pub overlay: Overlay,
    /// Index into [`menus`] of the open dropdown, or `None`.
    pub menu_open: Option<usize>,
    /// Highlighted row inside the open dropdown (keyboard Up/Down).
    pub menu_selected: usize,
    pub search_query: String,
    pub search_selected: usize,
    pub search_results: Vec<SearchHit>,
    pub workspace: usize,
    pub settings_page: usize,
    pub settings_rows: Vec<crate::config::SettingRow>,
    pub lock_error: String,
    pub unlocking: bool,
    /// Consecutive failed unlock attempts (rate limit, SHL-AC-08).
    pub unlock_failures: u32,
    /// When set, the lock screen refuses attempts until this minute tick.
    pub lockout_until_minute: Option<u16>,
    pub dock_auto_hide: bool,
    pub credential: Credential,
    /// Which network list the control centre shows.
    pub network_panel: NetworkPanel,
    /// SSIDs from the last scan, strongest first.
    pub wifi_networks: Vec<crate::network::WifiNetwork>,
    /// "Connected to X · 74%" / "Disconnected" / "No wireless interface".
    pub wifi_state: String,
    /// SSID currently associated, so its row reads as connected.
    pub wifi_connected: Option<String>,
    /// Bluetooth devices from the last listing.
    pub bt_devices: Vec<crate::network::BtDevice>,
    /// What is missing (no supplicant, no Bluetooth backend, scan failed).
    pub network_note: String,
    /// SSID whose passphrase the panel is asking for.
    pub password_for: Option<String>,
    /// Typed passphrase (never persisted, never logged).
    pub password: String,
    /// False when the panel has no `/sys/class/backlight` node: the slider is
    /// drawn disabled instead of pretending to work.
    pub brightness_available: bool,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            active_app: "AetherOS".to_string(),
            clock: "09:41".to_string(),
            date_label: "Monday, 23 November".to_string(),
            wifi: true,
            bluetooth: true,
            focus_schedule: None,
            now_minute: 9 * 60 + 41,
            night_light: false,
            volume: 0.62,
            brightness: 0.8,
            battery: 84,
            charging: false,
            power_mode: PowerMode::Balanced,
            apps: Vec::new(),
            launched: Vec::new(),
            notifications: Vec::new(),
            windows: Vec::new(),
            overlay: Overlay::None,
            menu_open: None,
            menu_selected: 0,
            search_query: String::new(),
            search_selected: 0,
            search_results: Vec::new(),
            workspace: 0,
            settings_page: 0,
            settings_rows: Vec::new(),
            lock_error: String::new(),
            unlocking: false,
            unlock_failures: 0,
            lockout_until_minute: None,
            dock_auto_hide: false,
            credential: Credential::new("aether-demo", "aether"),
            network_panel: NetworkPanel::None,
            wifi_networks: Vec::new(),
            wifi_state: "Disconnected".to_string(),
            wifi_connected: None,
            bt_devices: Vec::new(),
            network_note: String::new(),
            password_for: None,
            password: String::new(),
            brightness_available: false,
        }
    }
}

impl ShellState {
    /// Apps shown in the dock: pinned first (config order), then running apps
    /// in launch order, without duplicates (F1 SHL-02).
    pub fn dock_apps(&self) -> Vec<&App> {
        let mut ordered: Vec<&App> = Vec::new();
        for app in &self.apps {
            if app.pinned {
                ordered.push(app);
            }
        }
        for app in &self.apps {
            if app.running && !app.pinned {
                ordered.push(app);
            }
        }
        ordered
    }

    /// Notification centres collapse when Focus is scheduled (F1 SHL-05).
    pub fn visible_notifications(&self) -> Vec<&Notification> {
        if self.focus_active() {
            Vec::new()
        } else {
            self.notifications.iter().collect()
        }
    }

    /// Focus is on when the daily window contains the current minute, so a
    /// manual Focus (a two-hour window) expires on its own at the next tick.
    pub fn focus_active(&self) -> bool {
        self.focus_schedule
            .is_some_and(|schedule| schedule.active_at(self.now_minute))
    }

    /// Label for the Focus banner: the active window, for example "09:00–17:00".
    pub fn focus_label(&self) -> Option<String> {
        self.focus_schedule.map(|schedule| schedule.label())
    }

    /// Manually start or stop a Focus session. Starting one without a
    /// configured window uses two hours from now.
    pub fn set_focus(&mut self, on: bool) {
        if !on {
            self.focus_schedule = None;
            return;
        }
        if self.focus_active() {
            return;
        }
        let end = (self.now_minute + 120) % 1440;
        self.focus_schedule = Some(FocusSchedule::new(self.now_minute, end));
    }

    /// Test helper: is Focus active at a given minute without mutating state.
    pub fn focus_active_at(&self, minute_of_day: u16) -> bool {
        self.focus_schedule
            .is_some_and(|schedule| schedule.active_at(minute_of_day))
    }

    /// Called by the host's minute timer: expires a finished Focus window.
    /// Returns `true` when the active state changed (the caller must resync).
    pub fn refresh_time(&mut self, minute_of_day: u16) -> bool {
        let before = self.focus_active();
        self.now_minute = minute_of_day % 1440;
        before != self.focus_active()
    }

    pub fn unread_count(&self) -> usize {
        if self.focus_active() {
            0
        } else {
            self.notifications.iter().filter(|n| n.unread).count()
        }
    }

    /// Menu-bar badge text ("" hides the badge, "9+" caps large counts).
    pub fn unread_badge(&self) -> String {
        match self.unread_count() {
            0 => String::new(),
            1..=9 => self.unread_count().to_string(),
            _ => "9+".to_string(),
        }
    }

    pub fn battery_label(&self) -> String {
        if self.charging {
            format!("{}% · charging", self.battery)
        } else {
            format!("{}%", self.battery)
        }
    }

    pub fn battery_is_low(&self) -> bool {
        self.battery < 20 && !self.charging
    }

    /// Dock visibility: auto-hide keeps a 6 px reveal strip.
    pub fn dock_visible(&self, hovered: bool) -> bool {
        !self.dock_auto_hide || hovered
    }

    pub fn set_overlay(&mut self, overlay: Overlay) {
        // The lock screen is modal: nothing may replace it except a successful
        // unlock (which writes `overlay` directly).
        if self.overlay == Overlay::Lock && overlay != Overlay::Lock {
            return;
        }
        // A dropdown and a panel are never on screen together.
        self.close_menu();
        if overlay == Overlay::Launcher {
            self.search_selected = 0;
        }
        self.overlay = overlay;
    }

    pub fn toggle_overlay(&mut self, requested: Overlay) {
        if self.overlay == Overlay::Lock {
            // Lock never toggles off (P4-T06): only the password does that.
            return;
        }
        if requested == Overlay::Lock {
            self.overlay = Overlay::Lock;
            return;
        }
        self.overlay = self.overlay.toggle(requested);
    }

    pub fn set_search_query(&mut self, query: &str, settings: &[crate::config::SettingDef]) {
        self.search_query = query.to_string();
        self.search_results = crate::search::search(query, &self.apps, settings);
        self.search_selected = 0;
    }

    /// Type one character into the launcher's search field. Returns `false`
    /// when the launcher is not open, so the key stays with the app.
    pub fn type_search(
        &mut self,
        text: &str,
        settings: &[crate::config::SettingDef],
    ) -> bool {
        if self.overlay != Overlay::Launcher {
            return false;
        }
        let mut query = self.search_query.clone();
        query.push_str(text);
        self.set_search_query(&query, settings);
        true
    }

    /// Backspace in the launcher's search field.
    pub fn backspace_search(&mut self, settings: &[crate::config::SettingDef]) -> bool {
        if self.overlay != Overlay::Launcher {
            return false;
        }
        let mut query = self.search_query.clone();
        query.pop();
        self.set_search_query(&query, settings);
        true
    }

    // ---------------------------------------------------------- menu bar ---

    /// Rows a pointer or the keyboard can land on: enabled, not a separator.
    fn selectable(items: &[MenuItem]) -> Vec<usize> {
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.enabled && !item.label.is_empty())
            .map(|(index, _)| index)
            .collect()
    }

    /// Open a menu, or close it when it is already open (title click). Returns
    /// `true` when a dropdown is on screen afterwards. Only one menu is open at
    /// a time, exactly like the menu bar of a desktop.
    pub fn toggle_menu(&mut self, index: usize) -> bool {
        if self.menu_open == Some(index) {
            self.close_menu();
            return false;
        }
        let menus = menus();
        match menus.get(index) {
            Some(menu) => {
                self.menu_open = Some(index);
                self.menu_selected = Self::selectable(&menu.items).first().copied().unwrap_or(0);
                true
            }
            None => self.menu_open.is_some(),
        }
    }

    /// Close the open dropdown; `true` when one was open.
    pub fn close_menu(&mut self) -> bool {
        self.menu_selected = 0;
        self.menu_open.take().is_some()
    }

    /// Title of the open dropdown (`AETHER_SHELL_MENU: menu=<title>`).
    pub fn menu_title(&self) -> Option<String> {
        self.menu_open
            .and_then(|index| menus().get(index).map(|menu| menu.title.clone()))
    }

    /// The item set of the open dropdown, for painting and for `Enter`.
    pub fn open_menu_items(&self) -> Vec<MenuItem> {
        self.menu_open
            .and_then(|index| menus().get(index).map(|menu| menu.items.clone()))
            .unwrap_or_default()
    }

    /// Move the highlight, wrapping and skipping separators and disabled rows.
    pub fn move_menu_selection(&mut self, delta: i32) {
        let Some(index) = self.menu_open else { return };
        let menus = menus();
        let Some(menu) = menus.get(index) else { return };
        let selectable = Self::selectable(&menu.items);
        if selectable.is_empty() {
            return;
        }
        let current = selectable
            .iter()
            .position(|row| *row == self.menu_selected)
            .unwrap_or(0) as i32;
        let next = (current + delta).rem_euclid(selectable.len() as i32);
        self.menu_selected = selectable[next as usize];
    }

    /// Enter/Space on the highlight: returns `(menu title, item label)` and
    /// closes the dropdown. `None` when the row cannot activate.
    pub fn activate_menu_selection(&mut self) -> Option<(String, String)> {
        let index = self.menu_open?;
        let menus = menus();
        let menu = menus.get(index)?;
        let item = menu.items.get(self.menu_selected)?;
        if !item.enabled || item.label.is_empty() {
            return None;
        }
        let result = (menu.title.clone(), item.label.clone());
        self.close_menu();
        Some(result)
    }

    pub fn move_selection(&mut self, delta: i32) {
        if self.search_results.is_empty() {
            self.search_selected = 0;
            return;
        }
        let len = self.search_results.len() as i32;
        let next = (self.search_selected as i32 + delta).rem_euclid(len);
        self.search_selected = next as usize;
    }

    /// App id at the current launcher selection, if any.
    pub fn selected_result(&self) -> Option<&SearchHit> {
        self.search_results.get(self.search_selected)
    }

    pub fn launch(&mut self, id: &str) {
        if !self.launched.iter().any(|launched| launched == id) {
            self.launched.push(id.to_string());
        }
        let app = self.apps.iter_mut().find(|app| app.id == id);
        if let Some(app) = app {
            app.running = true;
            self.active_app = app.name.clone();
        }
        self.set_search_query("", &[]);
        self.close_menu();
        self.overlay = Overlay::None;
    }

    pub fn close_app(&mut self, id: &str) {
        self.launched.retain(|launched| launched != id);
        let closed_name = self
            .apps
            .iter()
            .find(|app| app.id == id)
            .map(|app| app.name.clone());
        if let Some(app) = self.apps.iter_mut().find(|app| app.id == id) {
            app.running = false;
            app.badge = 0;
        }
        self.windows.retain(|window| window.app != id);

        // Focus moves to the next open window (or app) when the active app is
        // the one being closed, so the menu bar never names a dead app.
        let active_was_closed = closed_name
            .as_deref()
            .map(|name| name == self.active_app)
            .unwrap_or(false);
        if active_was_closed {
            let next = self
                .windows
                .first()
                .and_then(|window| {
                    self.apps
                        .iter()
                        .find(|app| app.id == window.app)
                        .map(|app| app.name.clone())
                })
                .or_else(|| {
                    self.apps
                        .iter()
                        .find(|app| app.running)
                        .map(|app| app.name.clone())
                });
            self.active_app = next.unwrap_or_else(|| "AetherOS".to_string());
        }
    }

    /// Clicking a dock icon launches the app or focuses an existing window.
    ///
    /// Returns `true` when an existing window was focused, `false` when this
    /// click launched a new instance. The caller must not spawn a process for
    /// the focused case: repeated dock clicks used to start another instance
    /// every time (the five-minute soak opened 52 windows and the compositor
    /// RSS doubled, 2026-12-05).
    pub fn activate_from_dock(&mut self, id: &str) -> bool {
        if let Some(window) = self.windows.iter().find(|window| window.app == id) {
            let workspace = window.workspace;
            self.workspace = workspace;
            if let Some(app) = self.apps.iter_mut().find(|app| app.id == id) {
                app.running = true;
                self.active_app = app.name.clone();
            }
            return true;
        }
        // `windows` is empty at runtime (the compositor owns the toplevel list)
        // and `App::running` is a demo seed, so the only trustworthy evidence
        // is the set of apps this shell actually started. Without it every
        // dock click spawned another instance (144 windows in 176 cycles).
        if self.launched.iter().any(|launched| launched == id) {
            if let Some(app) = self.apps.iter_mut().find(|app| app.id == id) {
                self.active_app = app.name.clone();
            }
            return true;
        }
        self.launch(id);
        false
    }

    pub fn dismiss_notification(&mut self, id: &str) {
        self.notifications.retain(|notification| notification.id != id);
    }

    /// Keyboard activation marks a card read instead of deleting it (the
    /// dismiss button stays the explicit path for removal).
    pub fn mark_read(&mut self, id: &str) {
        if let Some(notification) = self
            .notifications
            .iter_mut()
            .find(|notification| notification.id == id)
        {
            notification.unread = false;
        }
    }

    pub fn clear_notifications(&mut self) {
        self.notifications.clear();
    }

    /// Quick-toggle handler used by the menu bar and the control centre.
    pub fn set_toggle(&mut self, id: &str, value: bool) {
        match id {
            "wifi" => self.wifi = value,
            "bluetooth" => self.bluetooth = value,
            "focus" => self.set_focus(value),
            "night-light" => self.night_light = value,
            _ => {}
        }
    }

    pub fn set_volume(&mut self, value: f32) {
        self.volume = clamp_unit(value);
    }

    pub fn set_brightness(&mut self, value: f32) {
        self.brightness = clamp_unit(value);
    }

    /// Lock screen: wrong passwords are rejected and cleared (F1 SHL-AC-08).
    ///
    /// Kept for the local prototype; the live shell goes through
    /// [`ShellState::unlock_allowed`] / [`ShellState::unlock_denied`] so an
    /// authenticator (PAM) decides.
    pub fn submit_unlock(&mut self, password: &str) -> bool {
        if self.credential.verify(password) {
            self.unlock_allowed();
            true
        } else {
            self.unlock_denied("Incorrect password — try again");
            false
        }
    }

    /// Authenticated: leave the lock screen and clear the failure budget.
    pub fn unlock_allowed(&mut self) {
        self.unlocking = true;
        self.lock_error.clear();
        self.unlock_failures = 0;
        self.lockout_until_minute = None;
        self.overlay = Overlay::None;
    }

    /// Failed attempt: show why, and rate-limit after
    /// [`MAX_UNLOCK_ATTEMPTS`] failures. The lockout lapses on the next minute
    /// tick (`now_minute`), so there is no wall-clock dependency in tests.
    pub fn unlock_denied(&mut self, message: &str) {
        self.unlocking = false;
        self.unlock_failures = self.unlock_failures.saturating_add(1);
        if self.unlock_failures >= MAX_UNLOCK_ATTEMPTS {
            self.lockout_until_minute = Some(self.now_minute.saturating_add(1));
            self.lock_error =
                "Too many attempts — try again in a minute".to_string();
        } else {
            self.lock_error = message.to_string();
        }
    }

    /// True while the lock screen refuses further attempts (SHL-AC-08).
    pub fn lockout_active(&self) -> bool {
        match self.lockout_until_minute {
            Some(until) => self.now_minute < until,
            None => false,
        }
    }
}

pub fn clamp_unit(value: f32) -> f32 {
    if value.is_nan() {
        return 0.0;
    }
    value.clamp(0.0, 1.0)
}

/// Clock and date strings for the menu bar and lock screen.
pub fn format_clock(now: &chrono::DateTime<chrono::Local>) -> String {
    now.format("%H:%M").to_string()
}

pub fn format_date(now: &chrono::DateTime<chrono::Local>) -> String {
    now.format("%A, %-d %B").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, running: bool, pinned: bool) -> App {
        App {
            id: id.to_string(),
            name: name.to_string(),
            icon: IconKind::Folder,
            exec: format!("/usr/bin/{id}"),
            running,
            pinned,
            badge: 0,
        }
    }

    #[test]
    fn dock_lists_pinned_then_running_without_duplicates() {
        let mut state = ShellState::default();
        state.apps = vec![
            app("terminal", "Terminal", true, true),
            app("notes", "Notes", false, false),
            app("files", "Files", true, false),
        ];
        let ids: Vec<&str> = state.dock_apps().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["terminal", "files"]);
    }

    #[test]
    fn focus_suppresses_notifications_and_badge() {
        let mut state = ShellState::default();
        state.notifications.push(Notification {
            id: "n1".into(),
            app: "Calendar".into(),
            title: "Stand-up in 5 minutes".into(),
            body: "Daily sync".into(),
            time: "09:55".into(),
            icon: IconKind::Calendar,
            unread: true,
        });
        assert_eq!(state.unread_badge(), "1");
        state.set_toggle("focus", true);
        assert_eq!(state.unread_badge(), "");
        assert!(state.visible_notifications().is_empty());
        state.set_toggle("focus", false);
        assert_eq!(state.visible_notifications().len(), 1);
        assert_eq!(state.notifications.len(), 1, "focus hides, never deletes");
    }

    #[test]
    fn keyboard_activation_marks_a_notification_read_without_deleting_it() {
        let mut state = ShellState::default();
        state.notifications.push(Notification {
            id: "n1".into(),
            app: "Mail".into(),
            title: "Hello".into(),
            body: String::new(),
            time: "now".into(),
            icon: IconKind::Bell,
            unread: true,
        });
        assert_eq!(state.unread_badge(), "1");
        state.mark_read("n1");
        assert_eq!(state.notifications.len(), 1, "mark read never deletes");
        assert!(!state.notifications[0].unread);
        assert_eq!(state.unread_badge(), "");
        state.mark_read("missing");
        assert_eq!(state.notifications.len(), 1);
    }

    #[test]
    fn badge_caps_at_nine_plus() {
        let mut state = ShellState::default();
        for index in 0..12 {
            state.notifications.push(Notification {
                id: format!("n{index}"),
                app: "Mail".into(),
                title: "New message".into(),
                body: String::new(),
                time: "now".into(),
                icon: IconKind::Bell,
                unread: true,
            });
        }
        assert_eq!(state.unread_badge(), "9+");
    }

    #[test]
    fn focus_schedule_handles_daytime_and_overnight_windows() {
        let work = FocusSchedule::new(9 * 60, 17 * 60);
        assert!(work.active_at(12 * 60));
        assert!(!work.active_at(8 * 60 + 59));
        assert!(!work.active_at(17 * 60));
        let night = FocusSchedule::new(22 * 60, 7 * 60);
        assert!(night.active_at(23 * 60));
        assert!(night.active_at(6 * 60));
        assert!(!night.active_at(12 * 60));
        assert!(!FocusSchedule::new(60, 60).active_at(60), "empty window is never active");
        assert_eq!(work.label(), "09:00–17:00");
    }

    #[test]
    fn manual_focus_expires_and_reports_the_change() {
        let mut state = ShellState::default();
        state.now_minute = 10 * 60;
        state.set_focus(true);
        assert!(state.focus_active());
        assert_eq!(state.focus_label().as_deref(), Some("10:00–12:00"));
        assert!(!state.refresh_time(11 * 60), "still inside the window");
        assert!(state.refresh_time(12 * 60), "the window ended");
        assert!(!state.focus_active());
        state.set_focus(false);
        assert!(state.focus_label().is_none());
    }

    #[test]
    fn overnight_manual_focus_wraps_midnight() {
        let mut state = ShellState::default();
        state.now_minute = 23 * 60 + 30;
        state.set_focus(true);
        assert!(state.focus_active());
        assert_eq!(state.focus_label().as_deref(), Some("23:30–01:30"));
        assert!(state.focus_active_at(0), "after midnight the window is still open");
        assert!(!state.focus_active_at(1 * 60 + 31));
    }

    #[test]
    fn scheduled_focus_suppresses_without_a_manual_toggle() {
        let mut state = ShellState::default();
        state.notifications.push(Notification {
            id: "n1".into(),
            app: "Mail".into(),
            title: "Hello".into(),
            body: String::new(),
            time: "now".into(),
            icon: IconKind::Bell,
            unread: true,
        });
        state.now_minute = 10 * 60;
        state.focus_schedule = Some(FocusSchedule::new(9 * 60, 12 * 60));
        assert!(state.focus_active());
        assert!(state.visible_notifications().is_empty());
        assert_eq!(state.unread_badge(), "");
        assert_eq!(state.focus_label().as_deref(), Some("09:00–12:00"));
        state.now_minute = 12 * 60;
        assert!(!state.focus_active());
        assert_eq!(state.visible_notifications().len(), 1);
    }

    #[test]
    fn dock_auto_hide_keeps_reveal_strip() {
        let mut state = ShellState::default();
        assert!(state.dock_visible(false));
        state.dock_auto_hide = true;
        assert!(!state.dock_visible(false));
        assert!(state.dock_visible(true));
    }

    #[test]
    fn lock_screen_cannot_be_dismissed_without_a_password() {
        let mut state = ShellState::default();
        state.overlay = Overlay::Lock;
        // Every dismiss path must be ignored while locked.
        state.toggle_overlay(Overlay::None);
        assert_eq!(state.overlay, Overlay::Lock);
        state.set_overlay(Overlay::None);
        assert_eq!(state.overlay, Overlay::Lock);
        state.toggle_overlay(Overlay::Launcher);
        assert_eq!(state.overlay, Overlay::Lock);
        state.toggle_overlay(Overlay::Lock);
        assert_eq!(state.overlay, Overlay::Lock, "Lock never toggles off");
        // Only the password leaves the lock screen.
        assert!(!state.submit_unlock("wrong"));
        assert_eq!(state.overlay, Overlay::Lock);
        assert!(state.submit_unlock("aether"));
        assert_eq!(state.overlay, Overlay::None);
    }

    #[test]
    fn overlay_toggle_closes_the_same_surface() {
        let mut state = ShellState::default();
        state.toggle_overlay(Overlay::Launcher);
        assert_eq!(state.overlay, Overlay::Launcher);
        state.toggle_overlay(Overlay::Launcher);
        assert_eq!(state.overlay, Overlay::None);
        state.toggle_overlay(Overlay::ControlCenter);
        state.toggle_overlay(Overlay::Notifications);
        assert_eq!(state.overlay, Overlay::Notifications);
    }

    #[test]
    fn launching_marks_running_and_focuses_name() {
        let mut state = ShellState::default();
        state.apps = vec![app("notes", "AetherPad", false, false)];
        state.launch("notes");
        assert!(state.apps[0].running);
        assert_eq!(state.active_app, "AetherPad");
        assert_eq!(state.overlay, Overlay::None);
    }

    #[test]
    fn closing_the_active_app_moves_focus_to_a_running_app() {
        let mut state = ShellState::default();
        state.apps = vec![
            app("notes", "AetherPad", true, false),
            app("files", "Files", true, false),
        ];
        state.active_app = "AetherPad".to_string();
        state.close_app("notes");
        assert_eq!(state.active_app, "Files", "focus moves to the other running app");
        state.close_app("files");
        assert_eq!(state.active_app, "AetherOS");
    }

    #[test]
    fn closing_the_last_app_resets_the_menu_bar_title() {
        let mut state = ShellState::default();
        state.apps = vec![app("notes", "AetherPad", true, false)];
        state.windows.push(Window {
            id: "w1".into(),
            title: "Notes".into(),
            app: "notes".into(),
            icon: IconKind::Document,
            workspace: 0,
        });
        state.close_app("notes");
        assert!(!state.apps[0].running);
        assert!(state.windows.is_empty());
        assert_eq!(state.active_app, "AetherOS");
    }

    #[test]
    fn dock_activation_focuses_existing_window_workspace() {
        let mut state = ShellState::default();
        state.apps = vec![app("notes", "AetherPad", true, false)];
        state.windows.push(Window {
            id: "w1".into(),
            title: "Notes".into(),
            app: "notes".into(),
            icon: IconKind::Document,
            workspace: 2,
        });
        assert!(
            state.activate_from_dock("notes"),
            "an existing window is focused, not relaunched"
        );
        assert_eq!(state.workspace, 2);
        assert_eq!(state.active_app, "AetherPad");
    }

    #[test]
    fn dock_activation_does_not_relaunch_a_started_app() {
        let mut state = ShellState::default();
        // `windows` is empty at runtime (the compositor owns it); the launched
        // set is the shell's evidence.
        state.apps = vec![app("notes", "AetherPad", false, false)];
        state.launched.push("notes".to_string());
        assert!(
            state.activate_from_dock("notes"),
            "a started app is focused, not spawned again"
        );
        assert_eq!(state.active_app, "AetherPad");
    }

    #[test]
    fn a_demo_running_app_still_launches_from_the_dock() {
        let mut state = ShellState::default();
        // `RUNNING_IDS` seeds the dock indicator on a fresh session; it must not
        // stop the first click from starting the app.
        state.apps = vec![app("notes", "AetherPad", true, false)];
        assert!(
            !state.activate_from_dock("notes"),
            "a demo-running app with no launch is started"
        );
        assert!(state.launched.iter().any(|id| id == "notes"));
    }

    #[test]
    fn wrong_password_is_rejected_and_cleared_state_recovers() {
        let mut state = ShellState::default();
        state.overlay = Overlay::Lock;
        assert!(!state.submit_unlock("nope"));
        assert!(state.lock_error.contains("Incorrect"));
        assert_eq!(state.overlay, Overlay::Lock);
        assert!(state.submit_unlock("aether"));
        assert!(state.unlocking);
        assert!(state.lock_error.is_empty());
        assert_eq!(state.overlay, Overlay::None);
    }

    #[test]
    fn credentials_are_salted() {
        let a = Credential::new("salt-a", "aether");
        let b = Credential::new("salt-b", "aether");
        assert_ne!(a, b);
        assert!(a.verify("aether"));
        assert!(!b.verify("aether "));
    }

    #[test]
    fn sliders_clamp_to_unit_interval() {
        let mut state = ShellState::default();
        state.set_volume(1.7);
        assert_eq!(state.volume, 1.0);
        state.set_brightness(-3.0);
        assert_eq!(state.brightness, 0.0);
        state.set_brightness(f32::NAN);
        assert_eq!(state.brightness, 0.0);
    }

    #[test]
    fn hhmm_parsing_is_strict() {
        assert_eq!(parse_hhmm("09:00"), Some(540));
        assert_eq!(parse_hhmm("23:59"), Some(1439));
        assert_eq!(parse_hhmm(" 7:5 "), Some(425));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("9"), None);
        assert_eq!(parse_hhmm("nine:zero"), None);
        assert_eq!(parse_hhmm("12:60"), None);
    }

    #[test]
    fn power_modes_round_trip_and_cycle() {
        for mode in PowerMode::ALL {
            assert_eq!(PowerMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(PowerMode::Balanced.next(), PowerMode::Performance);
        assert_eq!(PowerMode::Performance.next(), PowerMode::Saver);
        assert_eq!(PowerMode::parse("unknown"), None);
    }

    #[test]
    fn the_menu_table_matches_the_required_actions() {
        let menus = menus();
        let titles: Vec<&str> = menus.iter().map(|menu| menu.title.as_str()).collect();
        assert_eq!(titles, vec!["AetherOS", "File", "Edit", "View", "Window"]);
        let labels = |title: &str| -> Vec<String> {
            menus
                .iter()
                .find(|menu| menu.title == title)
                .unwrap()
                .items
                .iter()
                .filter(|item| !item.label.is_empty())
                .map(|item| item.label.clone())
                .collect()
        };
        assert_eq!(labels("File"), vec!["New Window", "Close Window"]);
        assert_eq!(labels("Edit"), vec!["Undo", "Copy", "Paste"]);
        assert_eq!(labels("View"), vec!["Toggle Fullscreen"]);
        assert_eq!(labels("Window"), vec!["Minimize", "Maximize", "Close"]);
        // Power rows are wired to systemd now (owner: "restart, shut down
        // option clicked but does not work"), so they must be enabled and
        // resolve to their action.
        let aether = menus.iter().find(|menu| menu.title == "AetherOS").unwrap();
        for (label, action) in [
            ("Sleep", MenuAction::Sleep),
            ("Restart…", MenuAction::Restart),
            ("Shut Down…", MenuAction::PowerOff),
        ] {
            assert!(
                aether.items.iter().find(|item| item.label == label).unwrap().enabled,
                "{label} must be enabled"
            );
            assert_eq!(MenuAction::resolve(label), action, "{label}");
        }
        // The actions the click handler runs.
        assert_eq!(MenuAction::resolve("New Window"), MenuAction::NewWindow);
        assert_eq!(MenuAction::resolve("Close Window"), MenuAction::CloseWindow);
        assert_eq!(MenuAction::resolve("Close"), MenuAction::CloseWindow);
        assert_eq!(MenuAction::resolve("Toggle Fullscreen"), MenuAction::ToggleFullscreen);
        assert_eq!(MenuAction::resolve("Lock Screen"), MenuAction::LockScreen);
        assert_eq!(MenuAction::resolve("Copy").verb(), "copy");
        assert_eq!(MenuAction::resolve("Minimize").verb(), "minimize");
    }

    #[test]
    fn menus_toggle_close_and_skip_the_disabled_rows() {
        let mut state = ShellState::default();
        // The File menu is index 1.
        assert!(state.toggle_menu(1));
        assert_eq!(state.menu_title().as_deref(), Some("File"));
        assert_eq!(state.menu_selected, 0, "the first row is highlighted");
        state.move_menu_selection(-1);
        assert_eq!(state.menu_selected, 1, "Up from the first row wraps");
        state.move_menu_selection(1);
        assert_eq!(state.menu_selected, 0);
        // Clicking the open title again closes it.
        assert!(!state.toggle_menu(1));
        assert!(state.menu_title().is_none());
        // Switching menus never needs two clicks.
        assert!(state.toggle_menu(0));
        assert!(state.toggle_menu(2));
        assert_eq!(state.menu_title().as_deref(), Some("Edit"));
        assert!(state.close_menu());
        assert!(!state.close_menu(), "closing twice is quiet");
        // The AetherOS menu's separators and disabled session rows are skipped.
        assert!(state.toggle_menu(0));
        assert_eq!(state.open_menu_items()[state.menu_selected].label, "About AetherOS");
        for _ in 0..2 {
            state.move_menu_selection(1);
        }
        assert_eq!(
            state.open_menu_items()[state.menu_selected].label,
            "Lock Screen",
            "the separator and the disabled rows are skipped"
        );
        state.move_menu_selection(1);
        assert_eq!(
            state.open_menu_items()[state.menu_selected].label,
            "Sleep",
            "the separator is skipped and the power rows are selectable"
        );
        // Enter reports the selected row (Sleep, the first power row) and
        // closes the dropdown.
        let chosen = state.activate_menu_selection();
        assert_eq!(chosen, Some(("AetherOS".to_string(), "Sleep".to_string())));
        assert!(state.menu_title().is_none());
        assert_eq!(state.activate_menu_selection(), None, "nothing is open");
    }

    #[test]
    fn typing_filters_only_while_the_launcher_is_open() {
        let mut state = ShellState::default();
        let settings = crate::config::SETTINGS;
        assert!(!state.type_search("c", settings), "no launcher, no typing");
        assert!(state.search_query.is_empty());
        state.set_overlay(Overlay::Launcher);
        assert!(state.type_search("c", settings));
        assert!(state.type_search("a", settings));
        assert_eq!(state.search_query, "ca");
        assert!(state.backspace_search(settings));
        assert_eq!(state.search_query, "c");
        assert!(state.backspace_search(settings));
        assert!(state.backspace_search(settings), "backspace on empty is safe");
        assert!(state.search_query.is_empty());
        // Opening a panel closes an open menu in the same step.
        state.toggle_menu(1);
        state.set_overlay(Overlay::ControlCenter);
        assert!(state.menu_title().is_none());
    }

    #[test]
    fn overlay_codes_round_trip() {
        for overlay in Overlay::ALL {
            assert_eq!(Overlay::from_code(overlay.code()), overlay);
        }
        assert_eq!(Overlay::from_code(99), Overlay::None);
    }

    #[test]
    fn clock_and_date_format() {
        use chrono::TimeZone;
        let now = chrono::Local.with_ymd_and_hms(2026, 11, 23, 9, 5, 0).unwrap();
        assert_eq!(format_clock(&now), "09:05");
        assert_eq!(format_date(&now), "Monday, 23 November");
    }

    #[test]
    fn launcher_selection_wraps() {
        let mut state = ShellState::default();
        state.search_results.push(SearchHit {
            id: "a".into(),
            title: "A".into(),
            subtitle: String::new(),
            icon: IconKind::Folder,
            kind: SearchKind::App,
            score: 0,
        });
        state.move_selection(-1);
        assert_eq!(state.search_selected, 0);
        state.search_results.push(SearchHit {
            id: "b".into(),
            title: "B".into(),
            subtitle: String::new(),
            icon: IconKind::Folder,
            kind: SearchKind::App,
            score: 1,
        });
        state.move_selection(1);
        assert_eq!(state.search_selected, 1);
        state.move_selection(1);
        assert_eq!(state.search_selected, 0);
    }

    #[test]
    fn repeated_wrong_passwords_rate_limit_the_lock_screen() {
        let mut state = ShellState::default();
        state.overlay = Overlay::Lock;
        for attempt in 1..MAX_UNLOCK_ATTEMPTS {
            assert!(!state.submit_unlock("wrong"));
            assert_eq!(state.unlock_failures, attempt);
            assert!(!state.lockout_active());
            assert!(state.lock_error.contains("Incorrect"));
        }
        // The fifth failure locks the screen for the next minute ...
        assert!(!state.submit_unlock("wrong"));
        assert_eq!(state.unlock_failures, MAX_UNLOCK_ATTEMPTS);
        assert!(state.lockout_active());
        assert!(state.lock_error.contains("Too many attempts"));
        assert_eq!(state.overlay, Overlay::Lock);

        // ... and the minute tick clears it, without unlocking on its own.
        let until = state.lockout_until_minute.unwrap();
        state.now_minute = until;
        assert!(!state.lockout_active());
        assert_eq!(state.overlay, Overlay::Lock);

        // The right password unlocks, resets the budget and clears the message.
        assert!(state.submit_unlock("aether"));
        assert_eq!(state.overlay, Overlay::None);
        assert!(state.unlocking);
        assert_eq!(state.unlock_failures, 0);
        assert!(state.lock_error.is_empty());
        assert!(!state.lockout_active());
    }
}
