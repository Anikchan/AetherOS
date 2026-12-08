//! Users page: `/etc/passwd` parsing, username/password validation and the
//! `useradd`/`chpasswd`/`usermod`/`userdel` backend.
//!
//! The app passes every value as its own argv entry through
//! [`std::process::Command`]; no shell string is ever built, so a full name or
//! password cannot be interpreted by a shell.

use std::io::Write;
use std::process::{Command, Stdio};

/// Groups that grant administrator rights on the images this app targets.
pub const ADMIN_GROUPS: [&str; 2] = ["wheel", "sudo"];

/// One local account row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAccount {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub full_name: String,
    pub home: String,
    pub shell: String,
    pub admin: bool,
}

/// `^[a-z_][a-z0-9_-]{0,31}$`, the only names `useradd` accepts here.
pub fn validate_username(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a username is required".to_string());
    }
    if name.len() > 32 {
        return Err("usernames are at most 32 characters".to_string());
    }
    let first = name.as_bytes()[0];
    if !(first.is_ascii_lowercase() || first == b'_') {
        return Err("usernames start with a lowercase letter or '_'".to_string());
    }
    if !name.as_bytes()[1..].iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-'
    }) {
        return Err("usernames use lowercase letters, digits, '_' and '-'".to_string());
    }
    Ok(())
}

/// The single `chpasswd` line for an account, ending in a newline.
///
/// A line break in the password would add a second `user:password` entry, so it
/// is rejected instead of escaped.
pub fn password_line(username: &str, password: &str) -> Result<String, String> {
    validate_username(username)?;
    if password.is_empty() {
        return Err("a password is required".to_string());
    }
    if password.contains(['\n', '\r']) {
        return Err("passwords cannot contain line breaks".to_string());
    }
    Ok(format!("{username}:{password}\n"))
}

/// Human accounts: `root` plus the UID range distros use for people.
pub fn parse_passwd(text: &str) -> Vec<UserAccount> {
    let mut users = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 7 {
            continue;
        }
        let Ok(uid) = fields[2].parse::<u32>() else {
            continue;
        };
        let name = fields[0];
        // `nobody` and other high-UID service accounts are not people.
        if name != "root" && !(1000..65534).contains(&uid) {
            continue;
        }
        users.push(UserAccount {
            name: name.to_string(),
            uid,
            gid: fields[3].parse::<u32>().unwrap_or(0),
            full_name: fields[4].split(',').next().unwrap_or("").to_string(),
            home: fields[5].to_string(),
            shell: fields[6].to_string(),
            admin: name == "root",
        });
    }
    users.sort_by_key(|user| user.uid);
    users
}

/// Members of the admin groups from `/etc/group` text.
pub fn admin_members(group_text: &str) -> Vec<String> {
    let mut members = Vec::new();
    for line in group_text.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 4 || !ADMIN_GROUPS.contains(&fields[0]) {
            continue;
        }
        for member in fields[3].split(',') {
            let member = member.trim();
            if !member.is_empty() {
                members.push(member.to_string());
            }
        }
    }
    members
}

/// Read `/etc/passwd` and mark the admin-group members.
pub fn local_users() -> Vec<UserAccount> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let mut users = parse_passwd(&passwd);
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    let admins = admin_members(&groups);
    for user in &mut users {
        if admins.contains(&user.name) {
            user.admin = true;
        }
    }
    users
}

/// True when the process runs with UID 0 (on the Kuttu-OS session it does).
pub fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "0"
        })
        .unwrap_or(false)
}

/// The account-management commands, one call per operation.
#[derive(Debug, Clone, Copy, Default)]
pub struct UserBackend;

/// Resolve a command in `/usr/sbin` first: the desktop session's PATH need not
/// include it, and `useradd`/`chpasswd`/`usermod`/`userdel` live there on the
/// image. Falls back to a PATH lookup when the absolute path is absent.
fn tool(name: &str) -> Command {
    let absolute = std::path::Path::new("/usr/sbin").join(name);
    if absolute.is_file() {
        Command::new(absolute)
    } else {
        Command::new(name)
    }
}

impl UserBackend {
    /// `useradd -m -s /bin/sh -c <full name> <username>`, then the password and
    /// the admin group. A failed password step removes the half-made account.
    pub fn add_user(
        &self,
        username: &str,
        full_name: &str,
        password: &str,
        admin: bool,
    ) -> Result<(), String> {
        validate_username(username)?;
        password_line(username, password)?;
        let status = tool("useradd")
            .arg("-m")
            .arg("-s")
            .arg("/bin/sh")
            .arg("-c")
            .arg(full_name.trim())
            .arg(username)
            .status()
            .map_err(|error| format!("cannot run useradd: {error}"))?;
        if !status.success() {
            return Err(format!(
                "useradd failed for '{username}' ({status}); the account was not created"
            ));
        }
        if let Err(error) = self.set_password(username, password) {
            let _ = tool("userdel").arg("-r").arg(username).status();
            return Err(error);
        }
        if admin {
            self.grant_admin(username)?;
        }
        Ok(())
    }

    /// Write `user:password` to `chpasswd` on stdin.
    pub fn set_password(&self, username: &str, password: &str) -> Result<(), String> {
        let line = password_line(username, password)?;
        let mut child = tool("chpasswd")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run chpasswd: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(line.as_bytes())
                .map_err(|error| format!("cannot write to chpasswd: {error}"))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|error| format!("cannot wait for chpasswd: {error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "chpasswd failed for '{username}' ({}): {}",
                output.status,
                stderr.trim()
            ));
        }
        Ok(())
    }

    /// `usermod -aG wheel`, falling back to `sudo` when there is no wheel group.
    pub fn grant_admin(&self, username: &str) -> Result<(), String> {
        for group in ADMIN_GROUPS {
            let status = tool("usermod")
                .args(["-aG", group])
                .arg(username)
                .status()
                .map_err(|error| format!("cannot run usermod: {error}"))?;
            if status.success() {
                return Ok(());
            }
        }
        Err(format!(
            "'{username}' was created but is not an administrator: neither the wheel nor the sudo group could be joined"
        ))
    }

    /// `userdel -r <username>`; `root` is refused here as well as in the UI.
    pub fn delete_user(&self, username: &str, remove_home: bool) -> Result<(), String> {
        validate_username(username)?;
        if username == "root" {
            return Err("the root account cannot be deleted from Settings".to_string());
        }
        let mut command = tool("userdel");
        if remove_home {
            command.arg("-r");
        }
        let status = command
            .arg(username)
            .status()
            .map_err(|error| format!("cannot run userdel: {error}"))?;
        if !status.success() {
            return Err(format!("userdel failed for '{username}' ({status})"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_documented_username_shape() {
        for name in ["anik", "_svc", "a", "user_1", "user-1", &"a".repeat(32)] {
            assert!(validate_username(name).is_ok(), "{name} should be valid");
        }
        for name in [
            "",
            "Anik",
            "1anik",
            "-anik",
            "an ik",
            "an.ik",
            "anik!",
            "anik$home",
            &"a".repeat(33),
        ] {
            assert!(
                validate_username(name).is_err(),
                "{name} should be rejected"
            );
        }
        assert!(validate_username("Anik")
            .expect_err("uppercase")
            .contains("lowercase letter"));
    }

    #[test]
    fn password_lines_reject_line_breaks_and_empty_passwords() {
        assert_eq!(password_line("anik", "hunter2").unwrap(), "anik:hunter2\n");
        assert_eq!(
            password_line("anik", "with:colon").unwrap(),
            "anik:with:colon\n"
        );
        assert!(password_line("anik", "").is_err());
        assert!(password_line("anik", "two\nlines").is_err());
        assert!(password_line("anik", "carriage\rreturn").is_err());
        assert!(password_line("Anik", "hunter2").is_err());
    }

    #[test]
    fn parses_people_and_root_but_not_service_accounts() {
        let text = "\
root:x:0:0:root:/root:/bin/bash
daemon:x:2:2:daemon:/sbin:/sbin/nologin
anik:x:1000:1000:Anik Chan:/home/anik:/bin/bash
maya:x:1001:1001:Maya Iyer,Room 4:/home/maya:/bin/sh
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
broken
";
        let users = parse_passwd(text);
        let names: Vec<&str> = users.iter().map(|user| user.name.as_str()).collect();
        assert_eq!(names, vec!["root", "anik", "maya"]);
        assert!(users[0].admin, "root is an administrator");
        assert!(!users[1].admin, "group membership comes from /etc/group");
        assert_eq!(users[2].full_name, "Maya Iyer", "GECOS room part dropped");
        assert_eq!(users[2].uid, 1001);
        assert_eq!(users[2].gid, 1001);
        assert_eq!(users[1].home, "/home/anik");
        assert_eq!(users[1].shell, "/bin/bash");
    }

    #[test]
    fn admin_members_come_from_wheel_and_sudo() {
        let group_text = "\
root:x:0:
wheel:x:10:anik,maya
sudo:x:27:anik
users:x:100:
";
        assert_eq!(admin_members(group_text), vec!["anik", "maya", "anik"]);
        assert!(admin_members("users:x:100:").is_empty());
    }
}
