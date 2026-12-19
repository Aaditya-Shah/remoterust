//! Auto sudo: notices when the remote shell asks for a sudo (or su) password and answers it with
//! the password saved for that device.
//!
//! Rules, chosen so it never loops or guesses:
//! * it only answers a prompt that is the last thing on screen, right after output arrived;
//! * `sudo` prompts get the device's sudo password (falling back to its login password);
//!   a bare `Password:` prompt only counts after the person ran `su`/`sudo` themselves;
//! * it answers each command at most once. If the server says the password was wrong
//!   ("Sorry, try again", "Authentication failure"), it stops and reports it, so a wrong saved
//!   password can never lock the account.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    Sudo,
    Root,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Type this secret followed by Enter.
    Fill(Secret),
    /// The saved password was rejected; auto sudo paused for this command.
    Rejected,
}

#[derive(Default)]
pub struct Watcher {
    pub enabled: bool,
    /// The visible text of the current (last) output line, escapes removed.
    line: String,
    esc: EscState,
    typed: String,
    last_cmd: String,
    /// Fills done for the current command.
    fills: u32,
    /// Set once a rejection was reported for the current command.
    stopped: bool,
    has_root_password: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum EscState {
    #[default]
    Text,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

impl Watcher {
    pub fn new(enabled: bool, has_root_password: bool) -> Self {
        Self {
            enabled,
            has_root_password,
            ..Default::default()
        }
    }

    /// Feed bytes the person typed (what we send to the server).
    pub fn on_input(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match b {
                b'\r' | b'\n' => {
                    let cmd = std::mem::take(&mut self.typed);
                    if !cmd.trim().is_empty() {
                        self.last_cmd = cmd;
                        self.fills = 0;
                        self.stopped = false;
                    }
                }
                0x7f | 0x08 => {
                    self.typed.pop();
                }
                0x03 | 0x15 => self.typed.clear(), // ^C, ^U
                0x1b => {}
                b if b >= 0x20 => self.typed.push(b as char),
                _ => {}
            }
        }
    }

    /// Note that the app itself typed a command (for example `sudo -i` on connect).
    pub fn note_command(&mut self, cmd: &str) {
        self.last_cmd = cmd.to_string();
        self.fills = 0;
        self.stopped = false;
    }

    /// Feed bytes from the server. Returns what to do, if anything.
    pub fn on_output(&mut self, bytes: &[u8]) -> Option<Action> {
        let text = String::from_utf8_lossy(bytes);
        let mut rejected = false;
        for ch in text.chars() {
            match self.esc {
                EscState::Text => match ch {
                    '\x1b' => self.esc = EscState::Esc,
                    '\n' => {
                        if is_rejection(&self.line) {
                            rejected = true;
                        }
                        self.line.clear();
                    }
                    '\r' => {
                        if is_rejection(&self.line) {
                            rejected = true;
                        }
                        // Carriage return without newline: the next text overwrites the line.
                        self.line.clear();
                    }
                    '\x07' | '\x08' => {}
                    c if !c.is_control() => {
                        if self.line.len() < 512 {
                            self.line.push(c);
                        }
                    }
                    _ => {}
                },
                EscState::Esc => {
                    self.esc = match ch {
                        '[' => EscState::Csi,
                        ']' => EscState::Osc,
                        _ => EscState::Text,
                    }
                }
                EscState::Csi => {
                    if ('@'..='~').contains(&ch) {
                        self.esc = EscState::Text;
                    }
                }
                EscState::Osc => match ch {
                    '\x07' => self.esc = EscState::Text,
                    '\x1b' => self.esc = EscState::OscEsc,
                    _ => {}
                },
                EscState::OscEsc => self.esc = EscState::Text,
            }
        }
        if is_rejection(&self.line) {
            rejected = true;
        }

        if !self.enabled {
            return None;
        }
        if rejected && self.fills > 0 && !self.stopped {
            self.stopped = true;
            return Some(Action::Rejected);
        }
        if self.stopped {
            return None;
        }
        let secret = self.prompt_kind()?;
        if self.fills > 0 {
            // A second prompt for the same command means the first answer did not work.
            self.stopped = true;
            return Some(Action::Rejected);
        }
        self.fills += 1;
        self.line.clear();
        Some(Action::Fill(secret))
    }

    fn prompt_kind(&self) -> Option<Secret> {
        let l = self.line.trim();
        if l.is_empty() || !l.ends_with(':') {
            return None;
        }
        let lower = l.to_lowercase();
        if lower.starts_with("[sudo") && lower.contains("password") {
            return Some(Secret::Sudo);
        }
        if lower.starts_with("[sudo: authenticate]") {
            return Some(Secret::Sudo);
        }
        let cmd = self.last_cmd.trim_start();
        let first = cmd.split_whitespace().next().unwrap_or("");
        if lower == "password:" {
            if first == "su" && self.has_root_password {
                return Some(Secret::Root);
            }
            if cmd.contains("sudo") {
                return Some(Secret::Sudo);
            }
        }
        if lower.starts_with("password for ") && cmd.contains("sudo") {
            return Some(Secret::Sudo);
        }
        None
    }
}

fn is_rejection(line: &str) -> bool {
    let l = line.to_lowercase();
    l.contains("sorry, try again")
        || l.contains("authentication failure")
        || l.contains("incorrect password attempt")
        || l.contains("su: authentication")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_sudo_prompt_once() {
        let mut w = Watcher::new(true, false);
        w.on_input(b"sudo apt update\r");
        assert_eq!(w.on_output(b"\r\n[sudo] password for alex: "), Some(Action::Fill(Secret::Sudo)));
        // The server echoes nothing for the password; then output continues.
        assert_eq!(w.on_output(b"\r\nHit:1 http://archive.ubuntu.com\r\n"), None);
    }

    #[test]
    fn stops_when_password_rejected() {
        let mut w = Watcher::new(true, false);
        w.on_input(b"sudo -i\r");
        assert_eq!(w.on_output(b"[sudo] password for admin: "), Some(Action::Fill(Secret::Sudo)));
        assert_eq!(w.on_output(b"\r\nSorry, try again.\r\n"), Some(Action::Rejected));
        assert_eq!(w.on_output(b"[sudo] password for admin: "), None, "must not retry a wrong password");
        // A new command arms it again.
        w.on_input(b"sudo ls\r");
        assert_eq!(w.on_output(b"[sudo] password for admin: "), Some(Action::Fill(Secret::Sudo)));
    }

    #[test]
    fn ignores_when_disabled_or_not_prompt() {
        let mut w = Watcher::new(false, false);
        w.on_input(b"sudo ls\r");
        assert_eq!(w.on_output(b"[sudo] password for admin: "), None);
        let mut w = Watcher::new(true, false);
        w.on_input(b"cat notes.txt\r");
        assert_eq!(w.on_output(b"Password: "), None, "bare Password: without sudo/su is left alone");
        assert_eq!(w.on_output(b"the [sudo] password for x: was in a file\r\n"), None);
    }

    #[test]
    fn su_uses_root_password_only_when_saved() {
        let mut w = Watcher::new(true, true);
        w.on_input(b"su -\r");
        assert_eq!(w.on_output(b"Password: "), Some(Action::Fill(Secret::Root)));
        let mut w = Watcher::new(true, false);
        w.on_input(b"su -\r");
        assert_eq!(w.on_output(b"Password: "), None);
    }

    #[test]
    fn handles_colour_codes_and_backspace() {
        let mut w = Watcher::new(true, false);
        w.on_input(b"sudp\x7fo systemctl restart xrdp\r");
        assert_eq!(
            w.on_output(b"\x1b[0m\x1b]0;title\x07[sudo] password for me: "),
            Some(Action::Fill(Secret::Sudo))
        );
    }

    #[test]
    fn sudo_rs_prompt() {
        let mut w = Watcher::new(true, false);
        w.on_input(b"sudo true\r");
        assert_eq!(w.on_output(b"[sudo: authenticate] Password: "), Some(Action::Fill(Secret::Sudo)));
    }
}
