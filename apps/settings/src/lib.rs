//! Kuttu-OS Settings app: system, users, network and appearance.
//!
//! * [`system`] — `/etc/os-release`, `uname`, `/proc/uptime`, `df`, `/proc/meminfo`.
//! * [`users`] — `/etc/passwd` parsing, username/password validation and the
//!   `useradd`/`chpasswd`/`usermod`/`userdel` backend (no shell strings).
//! * [`network`] — `/sys/class/net` plus the IPv4 table from `ip -4 addr`.
//! * [`appearance`] — the shell's stored effect tier and text scale.
//! * [`SettingsController`] — the only place that mutates Slint properties.
//!
//! Every value the pages show is read from the machine. The only fabricated
//! state is [`SettingsController::with_demo`], used by `--render`.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

pub mod appearance;
pub mod network;
pub mod system;
pub mod users;

pub use appearance::{effect_tier, text_scale};
pub use network::Interface;
pub use system::SystemInfo;
pub use users::{UserAccount, UserBackend};

slint::include_modules!();

struct State {
    page: i32,
    /// True when the process runs as root and may change accounts.
    admin: bool,
    system: SystemInfo,
    users: Vec<UserAccount>,
    interfaces: Vec<Interface>,
    effect_tier: String,
    text_scale: String,
    message: String,
    error: bool,
    /// Account waiting for the delete confirmation.
    delete_target: Option<String>,
}

/// Owns the Settings state and mirrors it into the window.
pub struct SettingsController {
    ui: SettingsApp,
    state: RefCell<State>,
}

impl SettingsController {
    /// Live state: real system data, `/etc/passwd` accounts and interfaces.
    pub fn new(ui: SettingsApp) -> Rc<SettingsController> {
        let controller = Rc::new(SettingsController {
            ui,
            state: RefCell::new(State {
                page: 0,
                admin: users::is_root(),
                system: system::collect(),
                users: users::local_users(),
                interfaces: network::collect(),
                effect_tier: appearance::effect_tier(),
                text_scale: appearance::text_scale(),
                message: String::new(),
                error: false,
                delete_target: None,
            }),
        });
        controller.wire();
        controller.sync();
        controller
    }

    /// The state the `--render` screenshot shows: the Users page on a device
    /// session, where the app runs as root so the forms are enabled.
    pub fn with_demo(ui: SettingsApp) -> Rc<SettingsController> {
        let controller = SettingsController::new(ui);
        {
            let mut state = controller.state.borrow_mut();
            state.page = 1;
            state.admin = true;
            state.system = SystemInfo::demo();
            state.users = vec![
                UserAccount {
                    name: "root".to_string(),
                    uid: 0,
                    gid: 0,
                    full_name: "root".to_string(),
                    home: "/root".to_string(),
                    shell: "/bin/sh".to_string(),
                    admin: true,
                },
                UserAccount {
                    name: "anik".to_string(),
                    uid: 1000,
                    gid: 1000,
                    full_name: "Anik Chan".to_string(),
                    home: "/home/anik".to_string(),
                    shell: "/bin/bash".to_string(),
                    admin: true,
                },
                UserAccount {
                    name: "maya".to_string(),
                    uid: 1001,
                    gid: 1001,
                    full_name: "Maya Iyer".to_string(),
                    home: "/home/maya".to_string(),
                    shell: "/bin/sh".to_string(),
                    admin: false,
                },
                UserAccount {
                    name: "guest".to_string(),
                    uid: 1002,
                    gid: 1002,
                    full_name: "Guest".to_string(),
                    home: "/home/guest".to_string(),
                    shell: "/bin/sh".to_string(),
                    admin: false,
                },
            ];
            state.interfaces = vec![
                Interface {
                    name: "eth0".to_string(),
                    state: "up".to_string(),
                    ipv4: "192.168.68.150/24".to_string(),
                },
                Interface {
                    name: "wlan0".to_string(),
                    state: "down".to_string(),
                    ipv4: "—".to_string(),
                },
            ];
            state.effect_tier = "full".to_string();
            state.text_scale = "100%".to_string();
            state.message = String::new();
            state.error = false;
        }
        controller.sync();
        controller
    }

    pub fn ui(&self) -> &SettingsApp {
        &self.ui
    }

    /// Page currently shown (0 System, 1 Users, 2 Network, 3 Appearance).
    pub fn page(&self) -> i32 {
        self.state.borrow().page
    }

    /// True when account changes are possible in this session.
    pub fn admin(&self) -> bool {
        self.state.borrow().admin
    }

    pub fn users(&self) -> Vec<UserAccount> {
        self.state.borrow().users.clone()
    }

    pub fn interfaces(&self) -> Vec<Interface> {
        self.state.borrow().interfaces.clone()
    }

    pub fn system(&self) -> SystemInfo {
        self.state.borrow().system.clone()
    }

    pub fn message(&self) -> String {
        self.state.borrow().message.clone()
    }

    pub fn select_page(&self, page: i32) {
        {
            let mut state = self.state.borrow_mut();
            state.page = page.clamp(0, 3);
        }
        self.sync();
    }

    /// Re-read every live page from disk.
    pub fn refresh(&self) {
        self.refresh_data();
        self.notify("System information refreshed.", false);
    }

    /// Add the account from the Add-user form.
    pub fn add_user(&self) {
        let (username, full_name, password, admin) = {
            let ui = &self.ui;
            (
                ui.get_new_username().to_string(),
                ui.get_new_full_name().to_string(),
                ui.get_new_password().to_string(),
                ui.get_new_admin(),
            )
        };
        if let Err(error) = users::validate_username(&username) {
            self.notify(error, true);
            return;
        }
        if let Err(error) = users::password_line(&username, &password) {
            self.notify(error, true);
            return;
        }
        if !self.state.borrow().admin {
            self.notify(admin_required(), true);
            return;
        }
        match UserBackend.add_user(&username, &full_name, &password, admin) {
            Ok(()) => {
                self.ui.set_new_username(SharedString::new());
                self.ui.set_new_full_name(SharedString::new());
                self.ui.set_new_password(SharedString::new());
                self.ui.set_new_admin(false);
                self.refresh_data();
                let role = if admin {
                    "an administrator"
                } else {
                    "a normal user"
                };
                self.notify(format!("Created '{username}' as {role}."), false);
            }
            Err(error) => self.notify(error, true),
        }
    }

    /// Choose the account the Change-password form applies to.
    pub fn choose_user(&self, username: &str) {
        self.ui.set_password_user(SharedString::from(username));
        self.ui.set_password_value(SharedString::new());
        self.notify(format!("Password form targets '{username}'."), false);
    }

    /// Apply the Change-password form.
    pub fn change_password(&self) {
        let username = self.ui.get_password_user().to_string();
        let password = self.ui.get_password_value().to_string();
        if username.is_empty() {
            self.notify("Choose an account row first.", true);
            return;
        }
        if let Err(error) = users::password_line(&username, &password) {
            self.notify(error, true);
            return;
        }
        if !self.state.borrow().admin {
            self.notify(admin_required(), true);
            return;
        }
        match UserBackend.set_password(&username, &password) {
            Ok(()) => {
                self.ui.set_password_value(SharedString::new());
                self.notify(format!("Password changed for '{username}'."), false);
            }
            Err(error) => self.notify(error, true),
        }
    }

    /// Open the delete confirmation for one account.
    pub fn request_delete(&self, username: &str) {
        if username == "root" {
            self.notify("The root account cannot be deleted from Settings.", true);
            return;
        }
        if !self.state.borrow().admin {
            self.notify(admin_required(), true);
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.delete_target = Some(username.to_string());
        }
        self.sync();
    }

    /// Delete the account named by the confirmation panel.
    pub fn confirm_delete(&self) {
        let target = self.state.borrow_mut().delete_target.take();
        let Some(username) = target else {
            return;
        };
        if !self.state.borrow().admin {
            self.notify(admin_required(), true);
            return;
        }
        match UserBackend.delete_user(&username, true) {
            Ok(()) => {
                self.refresh_data();
                self.notify(
                    format!("Deleted '{username}' and its home directory."),
                    false,
                );
            }
            Err(error) => self.notify(error, true),
        }
    }

    pub fn cancel_delete(&self) {
        self.state.borrow_mut().delete_target = None;
        self.notify("Deletion cancelled.", false);
    }

    /// The two text-size buttons write nothing: they explain where text scale
    /// actually lives.
    pub fn appearance_note(&self) {
        self.notify(
            "Text scale is owned by the shell (theme.text-scale); change it in the control centre.",
            false,
        );
    }

    fn refresh_data(&self) {
        let (system, users, interfaces, tier, scale) = (
            system::collect(),
            users::local_users(),
            network::collect(),
            appearance::effect_tier(),
            appearance::text_scale(),
        );
        {
            let mut state = self.state.borrow_mut();
            state.system = system;
            state.users = users;
            state.interfaces = interfaces;
            state.effect_tier = tier;
            state.text_scale = scale;
        }
        self.sync();
    }

    fn notify(&self, message: impl Into<String>, error: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.message = message.into();
            state.error = error;
        }
        self.sync();
    }

    fn wire(self: &Rc<Self>) {
        {
            let weak = Rc::downgrade(self);
            self.ui.on_select_page(move |page| {
                if let Some(controller) = weak.upgrade() {
                    controller.select_page(page);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_refresh(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.refresh();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_add_user(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.add_user();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_choose_user(move |username| {
                if let Some(controller) = weak.upgrade() {
                    controller.choose_user(&username);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_change_password(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.change_password();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_request_delete(move |username| {
                if let Some(controller) = weak.upgrade() {
                    controller.request_delete(&username);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_confirm_delete(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.confirm_delete();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_cancel_delete(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.cancel_delete();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.ui.on_appearance_note(move || {
                if let Some(controller) = weak.upgrade() {
                    controller.appearance_note();
                }
            });
        }
    }

    fn sync(&self) {
        let state = self.state.borrow();
        let ui = &self.ui;
        ui.set_page(state.page);
        ui.set_admin(state.admin);
        ui.set_hostname(SharedString::from(state.system.hostname.clone()));
        ui.set_os_version(SharedString::from(state.system.os_version.clone()));
        ui.set_kernel(SharedString::from(state.system.kernel.clone()));
        ui.set_uptime(SharedString::from(state.system.uptime.clone()));
        ui.set_storage(SharedString::from(state.system.storage.clone()));
        ui.set_memory(SharedString::from(state.system.memory.clone()));
        ui.set_effect_tier(SharedString::from(state.effect_tier.clone()));
        ui.set_text_scale(SharedString::from(state.text_scale.clone()));
        ui.set_message(SharedString::from(state.message.clone()));
        ui.set_message_error(state.error);
        ui.set_delete_target(SharedString::from(
            state.delete_target.clone().unwrap_or_default(),
        ));

        let rows: Vec<UserRow> = state
            .users
            .iter()
            .map(|user| UserRow {
                name: user.name.clone().into(),
                uid: user.uid.to_string().into(),
                full_name: user.full_name.clone().into(),
                home: user.home.clone().into(),
                shell: user.shell.clone().into(),
                admin: user.admin,
                protected: user.name == "root",
            })
            .collect();
        ui.set_users(ModelRc::new(VecModel::from(rows)));

        let interfaces: Vec<IfaceRow> = state
            .interfaces
            .iter()
            .map(|iface| IfaceRow {
                name: iface.name.clone().into(),
                state: iface.state.clone().into(),
                ipv4: iface.ipv4.clone().into(),
            })
            .collect();
        ui.set_interfaces(ModelRc::new(VecModel::from(interfaces)));
    }
}

fn admin_required() -> &'static str {
    "Administrator access is required to change accounts: Settings is not running as root in this session."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_required_message_is_explicit() {
        let message = admin_required();
        assert!(message.contains("Administrator access is required"));
        assert!(message.contains("root"));
    }
}
